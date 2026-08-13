//! Lossless sample streaming.
//!
//! A dedicated thread drains the serial port and decodes as it goes, so the
//! consumer's frame rate is decoupled from the device's 400 kB/s. Decoded
//! samples go out over a channel in chunks; the consumer decides what to do
//! with them.

use std::io::Read;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, TrySendError};
use std::sync::Arc;
use std::thread::JoinHandle;

use serialport::SerialPort;

use crate::decode::{Decoder, Sample};

/// Serial read buffer. Large enough that a 100 kHz stream needs only a few
/// hundred reads per second.
const READ_BUF: usize = 16 * 1024;

/// Samples one full read decodes into.
const SAMPLES_PER_CHUNK: usize = READ_BUF / 4;

/// How much undelivered backlog the channel may hold, in seconds of capture.
///
/// An unbounded channel has no failure mode short of exhausting memory: a
/// consumer that stops draining — a minimised window whose subscription iced has
/// paused, a stalled compositor — leaves the reader decoding 100 000 samples a
/// second into a queue nobody empties, at roughly 2.4 MB/s and no ceiling.
///
/// Public because the number is the consumer's half of the bargain, not an
/// implementation detail: it is exactly how long a caller may stop calling
/// [`Stream::next_chunk`] before the trace starts losing samples that the
/// device's own numbering cannot reveal.
pub const BACKLOG_S: usize = 10;

/// Chunks the channel holds before the reader starts discarding.
const BACKLOG_CHUNKS: usize = (BACKLOG_S * crate::SAMPLE_RATE_HZ as usize) / SAMPLES_PER_CHUNK;

#[derive(Debug)]
pub struct Stream {
    rx: Receiver<Vec<Sample>>,
    running: Arc<AtomicBool>,
    received: Arc<AtomicU64>,
    missing: Arc<AtomicU64>,
    dropped: Arc<AtomicU64>,
    handle: Option<JoinHandle<()>>,
}

impl Stream {
    /// Start the reader thread.
    ///
    /// Returns the spawn failure rather than panicking on it: the caller is
    /// [`Ppk2::start_measuring`](crate::Ppk2::start_measuring), which already
    /// returns a `Result`, and a process out of threads is a condition the UI
    /// can report and recover from. Panicking here would take the whole
    /// application — and any capture already on screen — with it.
    pub(crate) fn spawn(
        mut port: Box<dyn SerialPort>,
        mut decoder: Decoder,
    ) -> std::io::Result<Self> {
        // Bounded, and never blocked on. `send` on a full `sync_channel` would
        // park the reader, which is the one thing it must not do: the serial
        // port keeps filling, the kernel buffer overruns, and the loss lands
        // *inside the device link* where nothing on this side can count it.
        // Discarding a chunk here keeps the loss visible and countable.
        let (tx, rx) = mpsc::sync_channel(BACKLOG_CHUNKS);
        let running = Arc::new(AtomicBool::new(true));
        let received = Arc::new(AtomicU64::new(0));
        let missing = Arc::new(AtomicU64::new(0));
        let dropped = Arc::new(AtomicU64::new(0));

        let thread_running = Arc::clone(&running);
        let thread_received = Arc::clone(&received);
        let thread_missing = Arc::clone(&missing);
        let thread_dropped = Arc::clone(&dropped);

        let handle = std::thread::Builder::new()
            .name("ppk2-reader".into())
            .spawn(move || {
                let mut buf = [0u8; READ_BUF];
                // A read can end mid-sample, so leftover bytes stay here and
                // get consumed at the head of the next round.
                let mut pending: Vec<u8> = Vec::with_capacity(READ_BUF + 4);

                while thread_running.load(Ordering::Relaxed) {
                    let n = match port.read(&mut buf) {
                        Ok(n) => n,
                        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
                        Err(_) => break,
                    };
                    if n == 0 {
                        continue;
                    }
                    pending.extend_from_slice(&buf[..n]);

                    let usable = pending.len() - pending.len() % 4;
                    let mut samples = Vec::with_capacity(usable / 4);
                    for word in pending[..usable].chunks_exact(4) {
                        let word = u32::from_le_bytes([word[0], word[1], word[2], word[3]]);
                        samples.push(decoder.decode(word));
                    }
                    pending.drain(..usable);

                    if !samples.is_empty() {
                        thread_received.fetch_add(samples.len() as u64, Ordering::Relaxed);
                        thread_missing.store(decoder.missing_samples(), Ordering::Relaxed);

                        match tx.try_send(samples) {
                            Ok(()) => {}
                            // The consumer is not keeping up. The newest data is
                            // the data worth having, but the queue holds the
                            // oldest and there is no way to evict from this end,
                            // so this chunk goes instead — counted, not hidden.
                            Err(TrySendError::Full(chunk)) => {
                                thread_dropped.fetch_add(chunk.len() as u64, Ordering::Relaxed);
                            }
                            Err(TrySendError::Disconnected(_)) => break,
                        }
                    }
                }
            })?;

        Ok(Self {
            rx,
            running,
            received,
            missing,
            dropped,
            handle: Some(handle),
        })
    }

    /// Take every chunk decoded since the last call, without blocking.
    pub fn drain(&self) -> Vec<Sample> {
        let mut out = Vec::new();
        while let Ok(chunk) = self.rx.try_recv() {
            out.extend(chunk);
        }
        out
    }

    /// Block until the next chunk arrives, or return `None` once the reader
    /// thread has stopped.
    pub fn next_chunk(&self) -> Option<Vec<Sample>> {
        self.rx.recv().ok()
    }

    /// Total samples decoded since the stream started.
    pub fn samples_received(&self) -> u64 {
        self.received.load(Ordering::Relaxed)
    }

    /// Samples the device numbered but never delivered. See
    /// [`Decoder::missing_samples`](crate::Decoder::missing_samples) — this is a
    /// lower bound.
    pub fn samples_missing(&self) -> u64 {
        self.missing.load(Ordering::Relaxed)
    }

    /// Samples that were decoded and then discarded because the consumer let
    /// the backlog reach its limit.
    ///
    /// Distinct from [`samples_missing`](Self::samples_missing): those never
    /// arrived from the device, these arrived and were thrown away here. Zero in
    /// any run where the consumer drains at a sane rate — a nonzero value means
    /// the consumer stalled for more than [`BACKLOG_S`] seconds, and the trace
    /// has a hole that the device's own sample numbering will not account for.
    pub fn samples_dropped(&self) -> u64 {
        self.dropped.load(Ordering::Relaxed)
    }

    pub fn stop(&mut self) {
        self.running.store(false, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        self.stop();
    }
}
