//! Decode a deterministic word sequence and print the result.
//!
//! Companion to `xcheck.py`: both run the same words through their respective
//! implementations so the outputs can be diffed. Used to verify that this port
//! reproduces ppk2-api-python bit for bit.
//!
//! Run with: `cargo run -p ppk2 --example xcheck -- <metadata.txt>`

// Diagnostic tool, not part of the shipped binary: an `unwrap` here fails the
// investigation it is run for, which is the intended outcome. The workspace ban
// exists to keep panics out of a running capture, and nothing here runs one.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use ppk2::{Calibration, Decoder};

/// Must match the generator in `xcheck.py`.
fn words(count: usize) -> Vec<u32> {
    let mut state: u64 = 12345;
    (0..count)
        .map(|_| {
            state = (state.wrapping_mul(1103515245).wrapping_add(12345)) & 0x7FFF_FFFF;
            let adc = (state & 0x3FFF) as u32;
            let range = ((state >> 14) % 5) as u32;
            let logic = ((state >> 20) & 0xFF) as u32;
            adc | (range << 14) | (logic << 24)
        })
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = std::env::args()
        .nth(1)
        .expect("usage: xcheck <metadata.txt>");
    let blob = std::fs::read_to_string(path)?;
    let mut decoder = Decoder::new(Calibration::parse(&blob)?, 3300);

    for word in words(2000) {
        let sample = decoder.decode(word);
        println!("{:.9} {}", sample.current_ua, sample.digital);
    }
    Ok(())
}
