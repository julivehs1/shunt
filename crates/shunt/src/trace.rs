//! Bounded, spike-preserving storage for a 100 kHz sample stream.
//!
//! Keeping raw samples around is neither necessary nor drawable: a ten second
//! window is a million points for a plot a thousand pixels wide. Instead
//! samples are folded into fixed-duration buckets as they arrive, each keeping
//! the extremes as well as the mean.
//!
//! Holding min *and* max per bucket is the whole point. Averaging alone would
//! erase exactly the short current spikes a power profiler exists to find; a
//! 20 µs radio burst inside a 1 ms bucket survives here as that bucket's max.

use std::collections::VecDeque;

use crate::viewport::Span;

use ppk2::{Sample, SAMPLE_RATE_HZ};

/// Samples folded into one bucket. 100 samples = 1 ms at the PPK2's fixed rate.
pub const SAMPLES_PER_BUCKET: u32 = 100;

/// Retained history, in buckets. 30 000 × 1 ms = 30 s.
pub const DEFAULT_CAPACITY: usize = 30_000;

#[derive(Debug, Clone, Copy)]
pub struct Bucket {
    pub min: f32,
    pub max: f32,
    sum: f64,
    count: u32,
    /// Samples the device took during this bucket that never reached us.
    ///
    /// Held apart from `count` because the two answer different questions: the
    /// mean must be weighted by samples actually measured, while elapsed time
    /// has to include the ones that were lost. Folding them together would
    /// either poison the average with data we do not have or shrink the time
    /// axis by however much was dropped.
    missing: u32,
    /// Digital channels that were high for at least one sample.
    any_high: u8,
    /// Digital channels that were high for every sample.
    all_high: u8,
}

impl Bucket {
    const fn empty() -> Self {
        Self {
            min: f32::INFINITY,
            max: f32::NEG_INFINITY,
            sum: 0.0,
            count: 0,
            missing: 0,
            any_high: 0x00,
            // AND identity: every channel counts as high until one sample
            // says otherwise.
            all_high: 0xff,
        }
    }

    /// Fold in one delivered sample.
    ///
    /// Deliberately does *not* account for `sample.missing_before`: a gap can be
    /// wider than the room left in this bucket, so charging it here would let a
    /// bucket cover more than its millisecond. [`Trace::absorb_missing`] spreads
    /// it across buckets instead.
    fn push(&mut self, sample: &Sample) {
        let v = sample.current_ua as f32;
        self.min = self.min.min(v);
        self.max = self.max.max(v);
        self.sum += sample.current_ua;
        self.count += 1;
        self.any_high |= sample.digital;
        self.all_high &= sample.digital;
    }

    /// Samples' worth of time this bucket covers — measured plus lost.
    ///
    /// A completed bucket always totals exactly [`SAMPLES_PER_BUCKET`], which is
    /// what makes [`Trace::bucket_duration_s`] a fact rather than an assumption.
    const fn elapsed(&self) -> u32 {
        self.count + self.missing
    }

    /// Whether this bucket holds nothing at all — no samples *and* no gap.
    ///
    /// A bucket that is only a gap is not empty. It is time the capture covers,
    /// and discarding it would shorten the axis by exactly what was lost.
    pub fn is_empty(&self) -> bool {
        self.elapsed() == 0
    }

    /// Bytes one bucket occupies in a session file:
    /// min + max (f32) + sum (f64) + count (u32) + missing (u32) + any/all (u8).
    pub const RECORD_LEN: usize = 4 + 4 + 8 + 4 + 4 + 1 + 1;

    /// Append this bucket's record to `out`.
    ///
    /// Reading and writing live here, next to each other and next to the fields,
    /// rather than in the session writer. The previous shape — a seven-element
    /// tuple handed out through `parts()` and taken back through `from_parts()`
    /// — put nothing between the two but positional agreement, and the types do
    /// not help: `count` and `missing` are both `u32`, `any_high` and `all_high`
    /// are both `u8`. Transposing either pair compiles cleanly and surfaces only
    /// as a wrong average in a capture reloaded weeks later.
    pub fn write_to(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.min.to_le_bytes());
        out.extend_from_slice(&self.max.to_le_bytes());
        out.extend_from_slice(&self.sum.to_le_bytes());
        out.extend_from_slice(&self.count.to_le_bytes());
        out.extend_from_slice(&self.missing.to_le_bytes());
        out.push(self.any_high);
        out.push(self.all_high);
    }

    /// Read one record back.
    ///
    /// Takes a fixed-size array rather than a slice, so every field is carved
    /// out at a compile-time offset and there is no length check left to fail —
    /// the `try_into().unwrap()` per field that a slice would need was seven
    /// panics that could never fire, sitting in the one path that parses a file
    /// this program did not write.
    pub fn read_from(r: &[u8; Self::RECORD_LEN]) -> Self {
        Self {
            min: f32::from_le_bytes([r[0], r[1], r[2], r[3]]),
            max: f32::from_le_bytes([r[4], r[5], r[6], r[7]]),
            sum: f64::from_le_bytes([r[8], r[9], r[10], r[11], r[12], r[13], r[14], r[15]]),
            count: u32::from_le_bytes([r[16], r[17], r[18], r[19]]),
            missing: u32::from_le_bytes([r[20], r[21], r[22], r[23]]),
            any_high: r[24],
            all_high: r[25],
        }
    }
}

/// One pixel column's worth of folded buckets.
#[derive(Debug, Clone, Copy)]
pub struct Column {
    pub min: f32,
    pub max: f32,
    sum: f64,
    count: u64,
    any_high: u8,
    all_high: u8,
}

/// What a digital channel did over the span a column covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Logic {
    Low,
    High,
    /// Both levels occurred — the column is narrower than the edge it contains.
    Toggling,
}

impl Column {
    /// Sample-weighted mean, so merging unequal buckets stays correct.
    pub fn mean(&self) -> f32 {
        if self.count == 0 {
            0.0
        } else {
            (self.sum / self.count as f64) as f32
        }
    }

    /// State of digital channel `channel` (0..8) over this column.
    pub fn logic(&self, channel: u8) -> Logic {
        let mask = 1u8 << channel;
        match (self.all_high & mask != 0, self.any_high & mask != 0) {
            (true, _) => Logic::High,
            (false, true) => Logic::Toggling,
            (false, false) => Logic::Low,
        }
    }
}

#[cfg(test)]
impl Column {
    /// Build a column directly, for tests that need a known shape.
    pub fn for_test(min: f32, max: f32, mean: f32) -> Self {
        Self {
            min,
            max,
            sum: mean as f64,
            count: 1,
            any_high: 0,
            all_high: 0,
        }
    }
}

/// Summary statistics over the retained window.
#[derive(Debug, Clone, Copy, Default)]
pub struct Stats {
    pub min_ua: f64,
    pub max_ua: f64,
    pub mean_ua: f64,
    /// Elapsed time covered by the window.
    pub duration_s: f64,
    /// Charge accumulated over the window.
    pub charge_uah: f64,
    /// Samples the window is derived from. Carried here rather than read off
    /// the trace so a zoomed readout can report the count behind *its* numbers
    /// instead of the whole capture's.
    pub samples: u64,
    /// Samples the device took over this window that never arrived. A lower
    /// bound — see [`ppk2::Decoder::missing_samples`].
    pub missing: u64,
}

#[derive(Debug)]
pub struct Trace {
    buckets: VecDeque<Bucket>,
    partial: Bucket,
    capacity: usize,
    total_samples: u64,
    /// Monotonic count of completed buckets, including those already rolled
    /// out of the window. Positions a trigger marker that must stay put as the
    /// window scrolls past it.
    buckets_produced: u64,
}

impl Trace {
    pub fn new(capacity: usize) -> Self {
        Self {
            buckets: VecDeque::with_capacity(capacity),
            partial: Bucket::empty(),
            capacity,
            total_samples: 0,
            buckets_produced: 0,
        }
    }

    /// Resize the retained window.
    ///
    /// Shrinking drops the oldest buckets immediately rather than waiting for
    /// the next sample to push them out — the retained window is what the
    /// readout reports over, and it should agree with the setting as soon as the
    /// setting changes, not one capture later.
    pub fn set_capacity(&mut self, capacity: usize) {
        let capacity = capacity.max(1);
        self.capacity = capacity;

        while self.buckets.len() > capacity {
            self.buckets.pop_front();
        }
    }

    /// Wall-clock duration one completed bucket covers.
    ///
    /// Exact, not nominal: [`extend`](Self::extend) closes a bucket on samples
    /// *elapsed* rather than samples received, so measured and lost together
    /// always come to [`SAMPLES_PER_BUCKET`]. Every consumer that lays buckets
    /// on a time axis — the plot, the CSV export, the span readouts — depends on
    /// that, and none of them can see how much a bucket lost.
    pub fn bucket_duration_s() -> f64 {
        SAMPLES_PER_BUCKET as f64 / SAMPLE_RATE_HZ as f64
    }

    pub fn clear(&mut self) {
        self.buckets.clear();
        self.partial = Bucket::empty();
        self.total_samples = 0;
        self.buckets_produced = 0;
    }

    /// Every sample ever pushed, including those in buckets the ring buffer has
    /// since dropped.
    ///
    /// Deliberately *not* the same as `stats().samples`, which counts only what
    /// is still retained. The two diverge the moment the buffer wraps, and the
    /// readout wants the retained figure — this one is what a round-trip check
    /// compares, so the GUI itself no longer calls it.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn total_samples(&self) -> u64 {
        self.total_samples
    }

    pub fn buckets_produced(&self) -> u64 {
        self.buckets_produced
    }

    pub fn buckets(&self) -> &VecDeque<Bucket> {
        &self.buckets
    }

    /// The bucket still being filled, if it has any samples.
    ///
    /// Saving has to include this or it silently drops up to one bucket's
    /// worth of samples off the tail. Bucket counts are stored per record, so
    /// a short final bucket is representable and keeps the count-weighted
    /// statistics exact.
    pub fn partial_bucket(&self) -> Option<&Bucket> {
        (!self.partial.is_empty()).then_some(&self.partial)
    }

    /// Rebuild a trace from stored buckets.
    ///
    /// Sample and bucket counters are derived from the buckets themselves, so
    /// a loaded session reports the same statistics it did when saved.
    pub fn from_buckets(buckets: Vec<Bucket>) -> Self {
        let total_samples = buckets.iter().map(|b| b.count as u64).sum();
        let buckets_produced = buckets.len() as u64;
        let capacity = buckets.len().max(DEFAULT_CAPACITY);

        Self {
            buckets: buckets.into(),
            partial: Bucket::empty(),
            capacity,
            total_samples,
            buckets_produced,
        }
    }

    pub fn extend(&mut self, samples: &[Sample]) {
        for sample in samples {
            // Time the device measured but never delivered still has to elapse
            // on the axis, and it elapsed *before* this sample. Charging it
            // first is what keeps a bucket to one millisecond: closing on
            // delivered samples alone let a lossy bucket cover two or three
            // while the axis went on drawing it as one, so a capture that lost
            // data drew compressed against a clock that had not slowed down.
            self.absorb_missing(sample.missing_before);

            self.partial.push(sample);
            self.total_samples += 1;

            if self.partial.elapsed() >= SAMPLES_PER_BUCKET {
                self.close_partial();
            }
        }
    }

    /// Charge `missing` samples of elapsed-but-undelivered time to the timeline.
    ///
    /// Spills across bucket boundaries rather than piling into the current one:
    /// a gap can be wider than the room left, and a bucket absorbing more than
    /// its millisecond is the drift this exists to prevent. A gap wide enough to
    /// leave a bucket with no samples at all is kept as such — that is a hole in
    /// the capture, and it is drawn as one rather than closed over.
    fn absorb_missing(&mut self, missing: u32) {
        let mut missing = missing;
        while missing > 0 {
            // Never zero: every path out of this loop leaves the partial short
            // of a full bucket, so there is always room for at least one.
            let room = SAMPLES_PER_BUCKET - self.partial.elapsed();
            let take = missing.min(room);

            self.partial.missing += take;
            missing -= take;

            if self.partial.elapsed() >= SAMPLES_PER_BUCKET {
                self.close_partial();
            }
        }
    }

    /// Retire the bucket being filled, dropping the oldest if the ring is full.
    fn close_partial(&mut self) {
        if self.buckets.len() == self.capacity {
            self.buckets.pop_front();
        }
        self.buckets
            .push_back(std::mem::replace(&mut self.partial, Bucket::empty()));
        self.buckets_produced += 1;
    }

    /// The oldest absolute bucket index still retained.
    ///
    /// Together with [`buckets_produced`](Self::buckets_produced) this is the
    /// range of absolute indices a view is allowed to name; anything older has
    /// been dropped out of the ring buffer and cannot be brought back.
    pub fn oldest_bucket(&self) -> u64 {
        self.buckets_produced
            .saturating_sub(self.buckets.len() as u64)
    }

    /// Iterate the retained buckets whose absolute index falls in `span`,
    /// yielding each with that index.
    ///
    /// The in-progress bucket is included when the span reaches the live end.
    /// Leaving it out there would make a fully zoomed-out view disagree with
    /// [`stats`](Self::stats) by up to one bucket, which reads as a bug in the
    /// readout rather than as the one-millisecond rounding it is.
    fn buckets_in(&self, span: Span) -> impl Iterator<Item = (u64, &Bucket)> {
        let oldest = self.oldest_bucket();
        let produced = self.buckets_produced;

        let skip = span.start.saturating_sub(oldest) as usize;
        let take = span.end.saturating_sub(span.start.max(oldest)) as usize;

        self.buckets
            .iter()
            .enumerate()
            .skip(skip)
            .take(take)
            .map(move |(index, bucket)| (oldest + index as u64, bucket))
            .chain(
                self.partial_bucket()
                    .filter(move |_| span.end >= produced)
                    .map(move |bucket| (produced, bucket)),
            )
            .filter(|(_, bucket)| !bucket.is_empty())
    }

    /// Everything the trace holds, the bucket still being filled included.
    ///
    /// One past `buckets_produced` while a partial exists, because a span is
    /// half-open and that bucket's absolute index *is* `buckets_produced`. The
    /// visible window ([`crate::viewport::View`]) deliberately stops at
    /// `buckets_produced` instead — it names a range the user can pan within,
    /// and the in-progress bucket is not a place to pan to. Folding is the one
    /// consumer that needs the wider span, so that each bucket gets a column of
    /// its own rather than sharing the last one.
    pub fn full_span(&self) -> Span {
        Span {
            start: self.oldest_bucket(),
            end: self.buckets_produced + u64::from(self.partial_bucket().is_some()),
        }
    }

    pub fn stats(&self) -> Stats {
        self.stats_in(Span {
            start: self.oldest_bucket(),
            end: self.buckets_produced,
        })
    }

    /// Statistics over one span of the timeline.
    ///
    /// Everything is count-weighted rather than bucket-weighted, so a short
    /// final bucket at the edge of a selection does not pull the average.
    pub fn stats_in(&self, span: Span) -> Stats {
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut sum = 0.0;
        let mut count = 0u64;
        let mut missing = 0u64;

        for (_, bucket) in self.buckets_in(span) {
            min = min.min(bucket.min as f64);
            max = max.max(bucket.max as f64);
            sum += bucket.sum;
            count += bucket.count as u64;
            missing += bucket.missing as u64;
        }

        if count == 0 {
            return Stats::default();
        }

        let mean = sum / count as f64;
        // Time is samples the device *took*, so lost ones still have to elapse.
        // Dividing only by what arrived would quietly shorten every window that
        // dropped data, and the charge computed from it with it.
        let duration_s = (count + missing) as f64 / SAMPLE_RATE_HZ as f64;

        Stats {
            min_ua: min,
            max_ua: max,
            mean_ua: mean,
            duration_s,
            // µA × s → µAh
            charge_uah: mean * duration_s / 3600.0,
            samples: count,
            missing,
        }
    }

    /// Fold the retained buckets down to `columns` pixel columns.
    ///
    /// Returns one entry per column, `None` where no data covers that column.
    /// Merging by min/max rather than resampling is what keeps spikes visible
    /// no matter how far the view is zoomed out.
    pub fn columns(&self, columns: usize) -> Vec<Option<Column>> {
        self.columns_in(self.full_span(), columns)
    }

    /// Fold one span of the timeline down to `columns` pixel columns.
    ///
    /// Each bucket covers the whole *range* of columns its millisecond occupies,
    /// not a single one. Zoomed out that range is narrower than a column and
    /// several buckets merge into one, as before. Zoomed in it is many columns
    /// wide and the bucket fills all of them, which is what a 1 ms slice
    /// magnified past pixel resolution actually looks like.
    ///
    /// Mapping each bucket to one column instead leaves every other column empty
    /// once the span is shorter than the width — and an empty column is drawn as
    /// missing data, so the trace breaks into isolated points and then vanishes
    /// entirely, exactly in the regime zooming exists for. Consecutive buckets
    /// are contiguous in time; there is never a real gap between them to show.
    pub fn columns_in(&self, span: Span, columns: usize) -> Vec<Option<Column>> {
        let columns = columns.max(1);
        let mut out: Vec<Option<Column>> = vec![None; columns];

        // A zero-length span is not necessarily an empty one. Before the first
        // bucket completes, `oldest_bucket()` and `buckets_produced` are both
        // zero — yet `buckets_in` still yields the bucket being filled, because
        // it sits at `buckets_produced`. Returning early on `len() == 0` threw
        // that away, so a capture younger than one millisecond drew as "No data
        // yet" and exported as no rows at all, while `stats()` reported it.
        //
        // Flooring the width at one bucket is what that single bucket covers,
        // and an actually empty trace still folds to nothing: `buckets_in`
        // yields no bucket for it, so every column stays `None`.
        let n = span.len().max(1);

        for (index, bucket) in self.buckets_in(span) {
            // A bucket that is only a gap covers time but measured nothing, so
            // it holds the column it occupies and leaves it `None` — which is
            // drawn as missing data. Folding it in would put a mean of zero
            // where the capture has no reading at all.
            if bucket.count == 0 {
                continue;
            }

            // Buckets are laid out oldest-to-newest across the full width.
            let offset = index.saturating_sub(span.start);
            // Clamped because `buckets_in` yields one bucket that sits *on*
            // `span.end` rather than inside it: the one still being filled, at
            // absolute index `buckets_produced`. Its offset equals the span
            // length, so the unclamped mapping puts it one column past the end
            // and `skip(first)` silently drops it — the plot, and every CSV
            // export taken from the same folding, lost the newest millisecond
            // while `stats()` (which reads `buckets_in` directly) counted it.
            // Folding it into the last column is where it belongs in time, and
            // no completed bucket can reach this clamp.
            let first = ((offset * columns as u64 / n) as usize).min(columns - 1);
            // At least one column, so a bucket narrower than a pixel still lands
            // somewhere rather than being skipped.
            let last = (((offset + 1) * columns as u64 / n) as usize).max(first + 1);

            for slot in out.iter_mut().take(last.min(columns)).skip(first) {
                match slot {
                    None => {
                        *slot = Some(Column {
                            min: bucket.min,
                            max: bucket.max,
                            sum: bucket.sum,
                            count: bucket.count as u64,
                            any_high: bucket.any_high,
                            all_high: bucket.all_high,
                        });
                    }
                    Some(existing) => {
                        existing.min = existing.min.min(bucket.min);
                        existing.max = existing.max.max(bucket.max);
                        existing.sum += bucket.sum;
                        existing.count += bucket.count as u64;
                        existing.any_high |= bucket.any_high;
                        existing.all_high &= bucket.all_high;
                    }
                }
            }
        }

        out
    }
}

impl Default for Trace {
    fn default() -> Self {
        Self::new(DEFAULT_CAPACITY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use crate::testing::{
        digital_sample, full_bucket, full_bucket_digital, partial_bucket, sample,
    };

    #[test]
    fn logic_levels_survive_bucketing() {
        let mut trace = Trace::new(10);
        // D0 high throughout, D1 low throughout, D2 high for one sample only.
        let mut samples = full_bucket_digital(0b0000_0001);
        samples[7] = digital_sample(0b0000_0101);
        trace.extend(&samples);

        let column = trace.columns(1)[0].unwrap();
        assert_eq!(column.logic(0), Logic::High);
        assert_eq!(column.logic(1), Logic::Low);
        assert_eq!(
            column.logic(2),
            Logic::Toggling,
            "a single edge inside the column must not read as steady"
        );
    }

    #[test]
    fn merging_columns_preserves_toggling() {
        let mut trace = Trace::new(10);
        // One bucket entirely low, the next entirely high. Folded into a
        // single column that has to report the edge between them.
        for level in [0b0000_0000u8, 0b0000_0001u8] {
            trace.extend(&full_bucket_digital(level));
        }

        assert_eq!(trace.buckets().len(), 2);
        assert_eq!(trace.columns(1)[0].unwrap().logic(0), Logic::Toggling);
    }

    #[test]
    fn an_all_low_channel_never_reads_high() {
        let mut trace = Trace::new(10);
        trace.extend(&full_bucket_digital(0x00));

        let column = trace.columns(1)[0].unwrap();
        for channel in 0..8 {
            assert_eq!(column.logic(channel), Logic::Low);
        }
    }

    #[test]
    fn folds_samples_into_buckets() {
        let mut trace = Trace::new(10);
        trace.extend(&full_bucket(5.0));

        assert_eq!(trace.buckets().len(), 1);
        assert_eq!(trace.columns(1)[0].unwrap().mean(), 5.0);
        assert_eq!(trace.total_samples(), SAMPLES_PER_BUCKET as u64);
    }

    #[test]
    fn a_spike_survives_bucketing() {
        let mut trace = Trace::new(10);
        let mut samples = full_bucket(1.0);
        samples[42] = sample(900.0);
        trace.extend(&samples);

        let bucket = trace.buckets()[0];
        assert_eq!(bucket.max, 900.0, "spike must survive as the bucket max");
        let mean = trace.columns(1)[0].unwrap().mean();
        assert!(mean < 20.0, "but must not dominate the mean");
    }

    #[test]
    fn a_spike_survives_column_folding() {
        let mut trace = Trace::new(1000);
        for i in 0..1000 {
            trace.extend(&full_bucket(if i == 500 { 900.0 } else { 1.0 }));
        }

        // 1000 buckets squeezed into 100 columns: the spike must still be there.
        let columns = trace.columns(100);
        let peak = columns
            .iter()
            .flatten()
            .map(|column| column.max)
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(peak, 900.0);
    }

    /// Zoomed in past pixel resolution, every column between the first and last
    /// bucket must carry data. Leaving them empty is read downstream as missing
    /// data, and the trace disappears exactly where the zoom was aimed.
    #[test]
    fn a_span_narrower_than_the_plot_leaves_no_empty_columns() {
        let mut trace = Trace::default();
        let samples = full_bucket(5.0);
        for _ in 0..20 {
            trace.extend(&samples);
        }

        // 20 buckets over 400 columns: twenty times more columns than data.
        let columns = trace.columns_in(Span { start: 0, end: 20 }, 400);

        assert_eq!(columns.len(), 400);
        assert!(
            columns.iter().all(Option::is_some),
            "{} of 400 columns were empty",
            columns.iter().filter(|c| c.is_none()).count()
        );
    }

    /// The wide-span behaviour must not change: more buckets than columns still
    /// means several buckets merged per column, extremes preserved.
    #[test]
    fn a_span_wider_than_the_plot_still_merges_into_single_columns() {
        let mut trace = Trace::default();
        let quiet = full_bucket(1.0);
        let spike = full_bucket(900.0);

        for i in 0..100 {
            trace.extend(if i == 50 { &spike } else { &quiet });
        }

        let columns = trace.columns_in(Span { start: 0, end: 100 }, 10);
        assert_eq!(columns.len(), 10);
        assert!(columns.iter().all(Option::is_some));

        let peak = columns
            .iter()
            .flatten()
            .map(|c| c.max)
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(peak, 900.0, "the spike did not survive merging");
    }

    /// A selection covering part of the trace must measure only that part.
    #[test]
    fn stats_in_measures_only_the_named_span() {
        let mut trace = Trace::default();
        let low = full_bucket(10.0);
        let high = full_bucket(30.0);

        for _ in 0..50 {
            trace.extend(&low);
        }
        for _ in 0..50 {
            trace.extend(&high);
        }

        let whole = trace.stats();
        assert!((whole.mean_ua - 20.0).abs() < 1e-9, "{}", whole.mean_ua);

        let second_half = trace.stats_in(Span {
            start: 50,
            end: 100,
        });
        assert!(
            (second_half.mean_ua - 30.0).abs() < 1e-9,
            "{}",
            second_half.mean_ua
        );
        assert_eq!(second_half.samples, 50 * SAMPLES_PER_BUCKET as u64);
        // Half the buckets means half the elapsed time.
        assert!((second_half.duration_s - whole.duration_s / 2.0).abs() < 1e-9);
    }

    /// Lost samples are time that elapsed, so they have to lengthen the window
    /// without touching the average. A capture that dropped half its data covers
    /// the same wall-clock span as one that dropped none.
    #[test]
    fn lost_samples_lengthen_the_window_but_not_the_average() {
        let mut intact = Trace::new(10);
        let mut lossy = Trace::new(10);

        intact.extend(&full_bucket(8.0));

        // Half as many samples arrived, each preceded by one that did not.
        let dropped: Vec<_> = (0..SAMPLES_PER_BUCKET / 2)
            .map(|_| Sample {
                current_ua: 8.0,
                missing_before: 1,
                ..Sample::default()
            })
            .collect();
        lossy.extend(&dropped);

        let (a, b) = (intact.stats(), lossy.stats());
        assert_eq!(b.missing, 50);
        assert_eq!(b.samples, 50, "only what arrived counts toward the mean");
        assert!(
            (a.mean_ua - b.mean_ua).abs() < 1e-9,
            "the average must not move"
        );
        assert!(
            (a.duration_s - b.duration_s).abs() < 1e-9,
            "{} s vs {} s — lost samples did not cost time",
            a.duration_s,
            b.duration_s
        );
    }

    /// Every completed bucket covers exactly one `bucket_duration_s`, whatever
    /// was lost inside it. The plot's time axis has no other way to know.
    #[test]
    fn a_completed_bucket_always_covers_a_whole_bucket_of_time() {
        for gap in [0, 1, 7, 63] {
            let mut trace = Trace::new(100);
            let lossy: Vec<_> = (0..SAMPLES_PER_BUCKET * 4)
                .map(|_| Sample {
                    current_ua: 5.0,
                    missing_before: gap,
                    ..Sample::default()
                })
                .collect();
            trace.extend(&lossy);

            for bucket in trace.buckets() {
                assert_eq!(
                    bucket.elapsed(),
                    SAMPLES_PER_BUCKET,
                    "gap {gap}: bucket covers {} samples of time, not {SAMPLES_PER_BUCKET}",
                    bucket.elapsed()
                );
            }
        }
    }

    /// The whole point: a capture that lost half its samples still spans the
    /// time the device spent taking them, on the axis as well as in `stats`.
    #[test]
    fn a_lossy_capture_spans_the_time_it_actually_took() {
        let mut trace = Trace::new(1000);
        // 200 delivered samples, each preceded by one that was not: 400
        // samples' worth of time, so four buckets.
        let lossy: Vec<_> = (0..SAMPLES_PER_BUCKET * 2)
            .map(|_| Sample {
                current_ua: 5.0,
                missing_before: 1,
                ..Sample::default()
            })
            .collect();
        trace.extend(&lossy);

        assert_eq!(trace.buckets_produced(), 4, "400 samples of time is 4 ms");

        let stats = trace.stats();
        let axis = trace.full_span().len() as f64 * Trace::bucket_duration_s();
        assert!(
            (stats.duration_s - axis).abs() < 1e-9,
            "axis says {axis} s, stats say {} s",
            stats.duration_s
        );
    }

    /// A gap wide enough to leave a bucket with no samples is a hole, not a
    /// zero: it must hold its place on the axis and fold to no column.
    ///
    /// The live decoder cannot report a gap this wide — its counter is six bits,
    /// so `missing_before` never exceeds 63 and some sample always lands in
    /// every bucket. A loaded session is not bound by that, and neither is the
    /// arithmetic: `absorb_missing` spills across bucket boundaries, and the
    /// case where it spills across *several* is the one worth pinning down.
    #[test]
    fn a_bucket_that_is_only_a_gap_is_a_hole_in_the_plot() {
        let mut trace = Trace::new(100);
        trace.extend(&full_bucket(9.0));
        trace.extend(&[Sample {
            current_ua: 9.0,
            missing_before: SAMPLES_PER_BUCKET * 2 + 50,
            ..Sample::default()
        }]);

        assert_eq!(
            trace.buckets().iter().filter(|b| b.count == 0).count(),
            2,
            "250 lost samples are two whole buckets of nothing plus a remainder"
        );

        let columns = trace.columns(trace.full_span().len() as usize);
        assert!(
            columns.iter().any(Option::is_none),
            "the hole must fold to no column, not to a reading of zero"
        );
    }

    /// The readout divides `samples` by `samples + missing`. That ratio has to
    /// be able to read below 100 %, which the previous derivation could not.
    #[test]
    fn the_captured_ratio_can_fall_below_full() {
        let mut trace = Trace::new(10);
        trace.extend(
            &(0..SAMPLES_PER_BUCKET)
                .map(|_| Sample {
                    current_ua: 1.0,
                    missing_before: 3,
                    ..Sample::default()
                })
                .collect::<Vec<_>>(),
        );

        let stats = trace.stats();
        let captured = stats.samples as f64 / (stats.samples + stats.missing) as f64;
        assert!((captured - 0.25).abs() < 1e-9, "read {captured}");
    }

    /// The bucket still being filled has to survive column folding.
    ///
    /// `stats()` counts it, and the session writer goes out of its way to store
    /// it. The folding used to drop it, so the plot and the CSV export
    /// disagreed with the readout by the newest millisecond — and on a capture
    /// short enough to be all partial, showed nothing at all.
    #[test]
    fn the_in_progress_bucket_reaches_the_columns() {
        let mut trace = Trace::new(10);
        // One complete bucket at 10 µA, then half a bucket at 900 µA.
        trace.extend(&full_bucket(10.0));
        trace.extend(&partial_bucket(900.0, 0.5));
        assert_eq!(trace.buckets().len(), 1, "only one bucket completed");

        let peak = trace
            .columns(2)
            .iter()
            .flatten()
            .map(|c| c.max)
            .fold(f32::NEG_INFINITY, f32::max);
        assert_eq!(peak, 900.0, "the in-progress bucket was dropped");
    }

    /// A capture too young to have completed a single bucket must still draw.
    #[test]
    fn a_trace_that_is_only_a_partial_bucket_still_folds() {
        let mut trace = Trace::new(10);
        trace.extend(&partial_bucket(42.0, 0.1));

        let columns = trace.columns(100);
        assert!(
            columns.iter().any(Option::is_some),
            "a partial-only trace folded to nothing"
        );
    }

    #[test]
    fn capacity_is_bounded() {
        let mut trace = Trace::new(5);
        for _ in 0..20 {
            trace.extend(&full_bucket(1.0));
        }
        assert_eq!(trace.buckets().len(), 5);
    }

    #[test]
    fn charge_matches_a_known_constant_draw() {
        let mut trace = Trace::new(100_000);
        // 1 mA for exactly one second.
        let samples: Vec<_> = (0..SAMPLE_RATE_HZ).map(|_| sample(1000.0)).collect();
        trace.extend(&samples);

        let stats = trace.stats();
        assert!((stats.duration_s - 1.0).abs() < 1e-9);
        // 1000 µA for 1 s = 1000 µA·s = 0.2777… µAh
        assert!((stats.charge_uah - 1000.0 / 3600.0).abs() < 1e-9);
    }
}
