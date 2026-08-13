//! Capture from a real PPK2, save a session, reload it, compare.
//!
//! The unit tests round-trip synthetic buckets; this proves the same holds for
//! data that came off the device, including the digital channels.
//!
//! Run with: `cargo run --release -p shunt --bin roundtrip`

use std::time::{Duration, Instant};

use ppk2::{Mode, Ppk2};

// The same modules the UI runs, not a second copy of them. Pulling these in
// through `#[path]` compiled them again into this binary, which meant the
// round-trip was proved against types that merely looked like the application's
// — and it buried the crate's real dead-code warnings under a dozen spurious
// ones, because nothing here uses the whole of any module.
use shunt::session;
use shunt::trace::{self, Trace};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut ppk = Ppk2::open_first()?;
    ppk.set_source_voltage(3300)?;
    ppk.set_mode(Mode::Ampere)?;

    let stream = ppk.start_measuring()?;
    let mut captured = Trace::default();

    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(2) {
        captured.extend(&stream.drain());
        std::thread::sleep(Duration::from_millis(10));
    }
    captured.extend(&stream.drain());
    drop(stream);
    ppk.stop_measuring()?;

    let path = std::env::temp_dir().join("shunt-hw-roundtrip.ppk2");
    let written = session::save(&path, &captured)?;
    let reloaded = session::load(&path)?;

    let before = captured.stats();
    let after = reloaded.stats();

    println!(
        "captured : {} buckets written, {} samples",
        written,
        captured.total_samples()
    );
    println!(
        "before   : mean {:.6} uA  min {:.6}  max {:.6}  charge {:.9} uAh",
        before.mean_ua, before.min_ua, before.max_ua, before.charge_uah
    );
    println!(
        "after    : mean {:.6} uA  min {:.6}  max {:.6}  charge {:.9} uAh",
        after.mean_ua, after.min_ua, after.max_ua, after.charge_uah
    );

    // Bit-exact comparison: printed decimals would hide a low-bit drift.
    let stats_identical = before.mean_ua.to_bits() == after.mean_ua.to_bits()
        && before.min_ua.to_bits() == after.min_ua.to_bits()
        && before.max_ua.to_bits() == after.max_ua.to_bits()
        && before.charge_uah.to_bits() == after.charge_uah.to_bits()
        && before.duration_s.to_bits() == after.duration_s.to_bits();
    let samples_identical = captured.total_samples() == reloaded.total_samples();

    // Re-serializing the reloaded trace must reproduce the file byte for byte.
    // This is the real losslessness proof: comparing rendered columns would
    // instead compare two different bucket groupings, because saving commits
    // the in-progress bucket that the live trace still holds separately.
    let again = std::env::temp_dir().join("shunt-hw-roundtrip-2.ppk2");
    session::save(&again, &reloaded)?;
    let bytes_identical = std::fs::read(&path)? == std::fs::read(&again)?;
    std::fs::remove_file(&again).ok();

    // Digital channels, compared on the reloaded trace's own grouping.
    let columns = reloaded.columns(600);
    let logic_seen: Vec<_> = (0..8)
        .map(|c| {
            columns
                .iter()
                .flatten()
                .any(|col| col.logic(c) != trace::Logic::Low)
        })
        .collect();

    let ok = stats_identical && samples_identical && bytes_identical;

    println!(
        "stats    : {}",
        if stats_identical {
            "bit-identical"
        } else {
            "DIFFER"
        }
    );
    println!(
        "samples  : {}",
        if samples_identical {
            "identical"
        } else {
            "DIFFER"
        }
    );
    println!(
        "re-save  : {}",
        if bytes_identical {
            "byte-identical"
        } else {
            "DIFFER"
        }
    );
    println!("logic    : channels non-low after reload: {logic_seen:?}");

    let file_size = std::fs::metadata(&path)?.len();
    std::fs::remove_file(&path).ok();

    println!("file     : {file_size} bytes");
    println!("result   : {}", if ok { "IDENTICAL" } else { "MISMATCH" });

    if !ok {
        std::process::exit(1);
    }
    Ok(())
}
