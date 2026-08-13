//! Saving and loading a capture.
//!
//! A session is the retained bucket window written verbatim, so a reloaded
//! capture yields exactly the statistics and plot it had when saved. Like the
//! CSV export this stores 1 ms aggregates, not raw samples — but unlike CSV it
//! round-trips losslessly, which is the point of having both.
//!
//! The format is deliberately dull: a magic string, a version, a bucket count,
//! then fixed-size little-endian records. It is versioned so a future change
//! can refuse an old file rather than misreading it.

use std::io::{Read, Write};
use std::path::Path;

use crate::trace::{Bucket, Trace};

const MAGIC: &[u8; 8] = b"OPPKSESS";
const VERSION: u32 = 2;
/// Magic + version + bucket count.
const HEADER_LEN: usize = 8 + 4 + 8;
/// Bucket record size, owned by [`Bucket`] along with the reading and writing.
const RECORD_LEN: usize = Bucket::RECORD_LEN;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Io(#[from] std::io::Error),

    #[error("not a shunt session file")]
    NotASession,

    #[error("session version {0} is newer than this build supports")]
    UnsupportedVersion(u32),

    #[error("session file is truncated")]
    Truncated,
}

pub fn save(path: &Path, trace: &Trace) -> Result<usize, Error> {
    // The in-progress bucket is included, otherwise up to a millisecond of
    // samples is silently lost off the tail of every saved capture.
    let buckets: Vec<_> = trace
        .buckets()
        .iter()
        .chain(trace.partial_bucket())
        .collect();

    let mut out = Vec::with_capacity(HEADER_LEN + buckets.len() * RECORD_LEN);
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&VERSION.to_le_bytes());
    out.extend_from_slice(&(buckets.len() as u64).to_le_bytes());

    for bucket in &buckets {
        bucket.write_to(&mut out);
    }

    std::fs::File::create(path)?.write_all(&out)?;
    Ok(buckets.len())
}

pub fn load(path: &Path) -> Result<Trace, Error> {
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.read_to_end(&mut bytes)?;

    let Some((header, body)) = bytes.split_at_checked(HEADER_LEN) else {
        return Err(Error::NotASession);
    };
    if &header[..8] != MAGIC {
        return Err(Error::NotASession);
    }

    let version = u32::from_le_bytes([header[8], header[9], header[10], header[11]]);
    if version != VERSION {
        return Err(Error::UnsupportedVersion(version));
    }

    let count = u64::from_le_bytes([
        header[12], header[13], header[14], header[15], header[16], header[17], header[18],
        header[19],
    ]);

    // `checked_mul` on a length that came out of the file. A hostile or corrupt
    // count multiplied by the record size wraps, and a wrapped product can come
    // out *smaller* than the body — which turns the truncation check into a
    // check that passes. Overflow here means the file claims more buckets than
    // any file could hold, which is exactly the truncated case.
    let claimed = usize::try_from(count)
        .ok()
        .and_then(|count| count.checked_mul(RECORD_LEN))
        .ok_or(Error::Truncated)?;
    if body.len() < claimed {
        return Err(Error::Truncated);
    }

    // Fixed-size chunks, so each record reaches `Bucket::read_from` as an array
    // whose length is known at compile time and never has to be re-checked.
    let (records, _) = body.as_chunks::<RECORD_LEN>();
    let buckets = records
        .iter()
        .take(count as usize)
        .map(Bucket::read_from)
        .collect();

    Ok(Trace::from_buckets(buckets))
}

pub fn suggested_name() -> String {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("shunt-{stamp}.ppk2")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ppk2::Sample;

    use crate::testing::partial_bucket;
    use crate::trace::{Logic, SAMPLES_PER_BUCKET};

    fn populated() -> Trace {
        let mut trace = Trace::new(100);
        for (index, digital) in [(0u8), (1u8), (0u8)].into_iter().enumerate() {
            let samples: Vec<_> = (0..SAMPLES_PER_BUCKET)
                .map(|i| Sample {
                    current_ua: 100.0 + index as f64 * 10.0 + i as f64 * 0.01,
                    digital,
                    ..Sample::default()
                })
                .collect();
            trace.extend(&samples);
        }
        trace
    }

    fn temp(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(name)
    }

    #[test]
    fn round_trips_losslessly() {
        let path = temp("shunt-session-roundtrip.ppk2");
        let original = populated();

        save(&path, &original).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(&path).ok();

        let (a, b) = (original.stats(), loaded.stats());
        assert_eq!(a.mean_ua, b.mean_ua);
        assert_eq!(a.min_ua, b.min_ua);
        assert_eq!(a.max_ua, b.max_ua);
        assert_eq!(a.charge_uah, b.charge_uah);
        assert_eq!(a.duration_s, b.duration_s);
        assert_eq!(original.total_samples(), loaded.total_samples());
        assert_eq!(original.buckets().len(), loaded.buckets().len());
    }

    #[test]
    fn digital_state_survives_the_round_trip() {
        let path = temp("shunt-session-logic.ppk2");
        save(&path, &populated()).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(&path).ok();

        let columns = loaded.columns(3);
        assert_eq!(columns[0].unwrap().logic(0), Logic::Low);
        assert_eq!(columns[1].unwrap().logic(0), Logic::High);
        assert_eq!(columns[2].unwrap().logic(0), Logic::Low);
    }

    #[test]
    fn a_foreign_file_is_rejected_not_misread() {
        let path = temp("shunt-session-foreign.bin");
        std::fs::write(&path, b"this is definitely not a session file").unwrap();

        let result = load(&path);
        std::fs::remove_file(&path).ok();
        assert!(matches!(result, Err(Error::NotASession)));
    }

    #[test]
    fn a_future_version_is_refused() {
        let path = temp("shunt-session-future.ppk2");
        let mut bytes = MAGIC.to_vec();
        bytes.extend_from_slice(&999u32.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        std::fs::write(&path, &bytes).unwrap();

        let result = load(&path);
        std::fs::remove_file(&path).ok();
        assert!(matches!(result, Err(Error::UnsupportedVersion(999))));
    }

    #[test]
    fn a_truncated_file_is_refused() {
        let path = temp("shunt-session-truncated.ppk2");
        let full = temp("shunt-session-truncated-src.ppk2");
        save(&full, &populated()).unwrap();

        let bytes = std::fs::read(&full).unwrap();
        std::fs::write(&path, &bytes[..bytes.len() - 5]).unwrap();

        let result = load(&path);
        std::fs::remove_file(&path).ok();
        std::fs::remove_file(&full).ok();
        assert!(matches!(result, Err(Error::Truncated)));
    }

    #[test]
    fn a_partial_bucket_is_not_lost() {
        // Half a bucket's worth: never completed, so it lives outside
        // `buckets()` and would vanish if save() only walked that.
        let mut trace = Trace::new(10);
        trace.extend(&partial_bucket(42.0, 0.5));
        assert_eq!(trace.buckets().len(), 0, "nothing completed yet");

        let path = temp("shunt-session-partial.ppk2");
        save(&path, &trace).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(&path).ok();

        assert_eq!(loaded.total_samples(), trace.total_samples());
        assert_eq!(loaded.stats().mean_ua, 42.0);
    }

    #[test]
    fn an_empty_trace_round_trips() {
        let path = temp("shunt-session-empty.ppk2");
        save(&path, &Trace::new(10)).unwrap();
        let loaded = load(&path).unwrap();
        std::fs::remove_file(&path).ok();
        assert_eq!(loaded.buckets().len(), 0);
    }
}
