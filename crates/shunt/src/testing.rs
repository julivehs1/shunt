//! Sample fixtures shared by the tests.
//!
//! Every module that touches a [`Trace`](crate::trace::Trace) needs the same
//! thing to feed it — a run of samples at a known current, or with a known
//! digital state — and each had grown its own copy of the same three-line
//! `map(..).collect()`. That is not merely repetition: `SAMPLES_PER_BUCKET` is
//! the number that decides whether a fixture completes a bucket or leaves a
//! partial one behind, and a test that spells it out inline states its intent in
//! the same breath as its arithmetic. Naming the two cases separates them.

use ppk2::Sample;

use crate::trace::SAMPLES_PER_BUCKET;

/// One sample at a given current, with every digital channel low.
pub fn sample(current_ua: f64) -> Sample {
    Sample {
        current_ua,
        digital: 0,
        ..Sample::default()
    }
}

/// One sample carrying a digital state, at a current no test reads.
pub fn digital_sample(digital: u8) -> Sample {
    Sample {
        current_ua: 1.0,
        digital,
        ..Sample::default()
    }
}

/// Exactly one bucket's worth of samples at a constant current.
///
/// Feeding this to `Trace::extend` completes a bucket and leaves no partial
/// behind, which is what a test that wants to count buckets depends on.
pub fn full_bucket(current_ua: f64) -> Vec<Sample> {
    (0..SAMPLES_PER_BUCKET)
        .map(|_| sample(current_ua))
        .collect()
}

/// One bucket's worth of samples at a constant digital state.
pub fn full_bucket_digital(digital: u8) -> Vec<Sample> {
    (0..SAMPLES_PER_BUCKET)
        .map(|_| digital_sample(digital))
        .collect()
}

/// Fewer samples than a bucket holds, so the trace is left with a partial one.
///
/// `fraction` is of a whole bucket; anything at or above 1.0 would complete it
/// and is therefore not what this is for.
pub fn partial_bucket(current_ua: f64, fraction: f64) -> Vec<Sample> {
    debug_assert!(
        (0.0..1.0).contains(&fraction),
        "a partial bucket is by definition shorter than a whole one"
    );
    let count = (f64::from(SAMPLES_PER_BUCKET) * fraction) as u32;
    (0..count).map(|_| sample(current_ua)).collect()
}
