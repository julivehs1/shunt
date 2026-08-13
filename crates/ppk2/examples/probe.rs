//! Connect to a PPK2, measure for a second, print statistics.
//!
//! Run with: `cargo run -p ppk2 --example probe`

use std::time::{Duration, Instant};

use ppk2::{Ppk2, SAMPLE_RATE_HZ};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("candidates: {:?}", Ppk2::candidates()?);

    let mut ppk = Ppk2::open_first()?;
    println!("connected on {:?}", ppk.port_name());
    let cal = ppk.calibration();
    println!(
        "calibrated={:?} hw={:?}  R = {:?}",
        cal.calibrated, cal.hw, cal.r
    );

    // Mode and supply are read from the device, never commanded. This example
    // exists to look at a setup, and commanding either would change the thing
    // being looked at — switching a sourcing PPK2 to Ampere mode cuts the DUT's
    // supply, and the resulting "0 mA" says nothing about what was wrong.
    println!("mode={:?}  vdd={:?} mV", ppk.mode(), ppk.vdd_mv());

    let stream = ppk.start_measuring()?;

    let start = Instant::now();
    let mut samples = Vec::new();
    while start.elapsed() < Duration::from_secs(1) {
        samples.extend(stream.drain());
        std::thread::sleep(Duration::from_millis(10));
    }
    let elapsed = start.elapsed();
    samples.extend(stream.drain());

    drop(stream);
    ppk.stop_measuring()?;

    if samples.is_empty() {
        println!("no samples received");
        return Ok(());
    }

    let sum: f64 = samples.iter().map(|s| s.current_ua).sum();
    let mean = sum / samples.len() as f64;
    let min = samples
        .iter()
        .map(|s| s.current_ua)
        .fold(f64::INFINITY, f64::min);
    let max = samples
        .iter()
        .map(|s| s.current_ua)
        .fold(f64::NEG_INFINITY, f64::max);

    let expected = SAMPLE_RATE_HZ as f64 * elapsed.as_secs_f64();
    println!(
        "{} samples in {:.3} s -> {:.1} kHz ({:.1} % of expected)",
        samples.len(),
        elapsed.as_secs_f64(),
        samples.len() as f64 / elapsed.as_secs_f64() / 1000.0,
        samples.len() as f64 / expected * 100.0
    );

    // Against the device's own numbering rather than against wall clock, so a
    // slow host and genuinely lost samples are told apart.
    let missing: u32 = samples.iter().map(|s| s.missing_before).sum();
    println!(
        "{missing} samples missing per the device counter ({:.2} % lost)",
        missing as f64 / (samples.len() + missing as usize) as f64 * 100.0
    );
    println!("mean {mean:.3} uA   min {min:.3} uA   max {max:.3} uA");

    Ok(())
}
