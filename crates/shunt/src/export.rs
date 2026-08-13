//! CSV export of the retained window.
//!
//! **This exports buckets, not raw samples.** The application keeps 1 ms
//! aggregates rather than the full 100 kHz stream, so that is the finest
//! resolution it can honestly write. Each row carries the mean, the extremes
//! and the digital state over its millisecond — the extremes matter, because a
//! row's mean alone would hide exactly the spikes worth exporting.
//!
//! The header says so in the file itself, so a CSV that outlives this
//! conversation cannot be mistaken for a raw capture.

use std::fmt::Write as _;

use crate::trace::{Logic, Trace};

/// One exported row: a bucket's worth of aggregated samples.
#[derive(Debug)]
pub struct Row {
    pub t_s: f64,
    pub mean_ua: f64,
    pub min_ua: f32,
    pub max_ua: f32,
    /// Per-channel state, low to high bit.
    pub logic: [Logic; 8],
}

/// Snapshot the trace into rows.
///
/// Taken at the moment the user asks to export, so a capture that keeps
/// running does not change what gets written after the file dialog closes.
pub fn snapshot(trace: &Trace) -> Vec<Row> {
    let step = Trace::bucket_duration_s();

    // Reuse the column folding at 1:1 so a Row sees the same accessors the
    // plot does, rather than a second path into the bucket internals.
    //
    // The count includes the bucket still being filled. Sizing this to
    // `buckets()` alone gave the folding one column too few, so the newest
    // millisecond shared a column with the one before it — the same tail the
    // session writer takes explicit care to keep.
    let bucket_count = trace.buckets().len() + usize::from(trace.partial_bucket().is_some());
    let columns = trace.columns(bucket_count.max(1));

    columns
        .iter()
        .enumerate()
        .filter_map(|(index, column)| {
            let column = (*column)?;
            Some(Row {
                t_s: index as f64 * step,
                mean_ua: column.mean() as f64,
                min_ua: column.min,
                max_ua: column.max,
                logic: std::array::from_fn(|channel| column.logic(channel as u8)),
            })
        })
        .collect()
}

/// Render rows as CSV text.
pub fn to_csv(rows: &[Row]) -> String {
    let mut out = String::with_capacity(rows.len() * 96 + 512);

    out.push_str("# shunt export\n");
    out.push_str("# resolution: 1 ms aggregates, NOT raw 100 kHz samples\n");
    out.push_str("# current in microamps; t_s counts from the oldest retained sample\n");
    out.push_str("# d0..d7: 0 = low, 1 = high, 2 = toggled within the interval\n");
    out.push_str("t_s,mean_ua,min_ua,max_ua,d0,d1,d2,d3,d4,d5,d6,d7\n");

    for row in rows {
        let _ = write!(
            out,
            "{:.4},{:.4},{:.4},{:.4}",
            row.t_s, row.mean_ua, row.min_ua, row.max_ua
        );
        for logic in row.logic {
            let _ = write!(
                out,
                ",{}",
                match logic {
                    Logic::Low => 0,
                    Logic::High => 1,
                    Logic::Toggling => 2,
                }
            );
        }
        out.push('\n');
    }

    out
}

/// Default file name for the save dialog.
pub fn suggested_name() -> String {
    // Seconds since the epoch keeps successive exports ordered and unique
    // without pulling in a date-formatting dependency.
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    format!("shunt-{stamp}.csv")
}

#[cfg(test)]
mod tests {
    use super::*;
    use ppk2::Sample;

    use crate::testing::partial_bucket;
    use crate::trace::SAMPLES_PER_BUCKET;

    fn filled_trace() -> Trace {
        let mut trace = Trace::new(10);
        for level in [0u8, 0b0000_0001] {
            let samples: Vec<_> = (0..SAMPLES_PER_BUCKET)
                .map(|_| Sample {
                    current_ua: 12.5,
                    digital: level,
                    ..Sample::default()
                })
                .collect();
            trace.extend(&samples);
        }
        trace
    }

    #[test]
    fn header_states_the_resolution() {
        let csv = to_csv(&snapshot(&filled_trace()));
        assert!(
            csv.contains("NOT raw"),
            "the file must not let itself be mistaken for a raw capture"
        );
    }

    #[test]
    fn one_row_per_bucket_with_a_full_header() {
        let trace = filled_trace();
        let rows = snapshot(&trace);
        assert_eq!(rows.len(), 2);

        let csv = to_csv(&rows);
        let data: Vec<_> = csv
            .lines()
            .filter(|l| !l.starts_with('#') && !l.starts_with("t_s"))
            .collect();
        assert_eq!(data.len(), 2);
        assert_eq!(data[0].split(',').count(), 12);
    }

    /// The in-progress bucket is data too, and a capture stopped mid-bucket is
    /// the normal case rather than an edge one. Dropping it made the CSV
    /// disagree with both the session file and the readout.
    #[test]
    fn the_in_progress_bucket_gets_its_own_row() {
        let mut trace = filled_trace();
        // Half a bucket at a level nothing else in the trace reaches.
        trace.extend(&partial_bucket(900.0, 0.5));

        let rows = snapshot(&trace);
        assert_eq!(rows.len(), 3, "the partial bucket did not get a row");
        assert!(
            (rows[2].mean_ua - 900.0).abs() < 1e-9,
            "last row reads {}",
            rows[2].mean_ua
        );
    }

    /// A capture too short to complete a bucket must still export.
    #[test]
    fn a_capture_shorter_than_one_bucket_still_exports() {
        let mut trace = Trace::new(10);
        trace.extend(&partial_bucket(7.0, 0.1));

        let rows = snapshot(&trace);
        assert_eq!(
            rows.len(),
            1,
            "nothing exported from a partial-only capture"
        );
        assert!((rows[0].mean_ua - 7.0).abs() < 1e-9);
    }

    #[test]
    fn timestamps_advance_by_one_bucket() {
        let rows = snapshot(&filled_trace());
        let step = Trace::bucket_duration_s();
        assert!((rows[0].t_s - 0.0).abs() < 1e-9);
        assert!((rows[1].t_s - step).abs() < 1e-9);
    }

    #[test]
    fn round_trips_through_a_real_file() {
        // The GUI does exactly this after the dialog returns a path, so the
        // write itself is covered rather than assumed.
        let path = std::env::temp_dir().join("shunt-export-test.csv");
        let csv = to_csv(&snapshot(&filled_trace()));
        std::fs::write(&path, &csv).unwrap();

        let read_back = std::fs::read_to_string(&path).unwrap();
        std::fs::remove_file(&path).ok();

        assert_eq!(read_back, csv);
        assert_eq!(
            read_back.lines().filter(|l| !l.starts_with('#')).count(),
            3,
            "one header row plus one row per bucket"
        );
    }

    #[test]
    fn logic_states_reach_the_file() {
        let rows = snapshot(&filled_trace());
        assert_eq!(rows[0].logic[0], Logic::Low);
        assert_eq!(rows[1].logic[0], Logic::High);

        let csv = to_csv(&rows);
        let last = csv.lines().last().unwrap();
        assert!(last.ends_with(",1,0,0,0,0,0,0,0"), "got {last}");
    }
}
