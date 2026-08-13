//! Per-range calibration constants, read from the device's own memory.
//!
//! The PPK2 stores factory calibration in flash and hands it out as a plain
//! text blob in response to `GetMetaData`. Accuracy lives in these numbers, not
//! in our arithmetic — so a device that fails to hand them over is a hard error
//! rather than something to paper over with defaults.

use crate::Error;

/// Number of hardware current ranges the PPK2 auto-switches between.
pub const RANGE_COUNT: usize = 5;

/// Calibration coefficients, one set per measurement range.
#[derive(Debug, Clone)]
pub struct Calibration {
    /// Shunt resistance per range.
    pub r: [f64; RANGE_COUNT],
    /// Gain slope / intercept.
    pub gs: [f64; RANGE_COUNT],
    pub gi: [f64; RANGE_COUNT],
    /// ADC offset.
    pub o: [f64; RANGE_COUNT],
    /// Supply-dependent offset slope / intercept.
    pub s: [f64; RANGE_COUNT],
    pub i: [f64; RANGE_COUNT],
    /// User gain, settable via `SetUserGains`.
    pub ug: [f64; RANGE_COUNT],
    pub calibrated: Option<String>,
    pub hw: Option<String>,
    pub ia: Option<String>,
}

impl Default for Calibration {
    /// Uncalibrated fallback. Nominal shunt values, unity gain, zero offsets.
    fn default() -> Self {
        Self {
            r: [1031.64, 101.65, 10.15, 0.94, 0.043],
            gs: [1.0; RANGE_COUNT],
            gi: [1.0; RANGE_COUNT],
            o: [0.0; RANGE_COUNT],
            s: [0.0; RANGE_COUNT],
            i: [0.0; RANGE_COUNT],
            ug: [1.0; RANGE_COUNT],
            calibrated: None,
            hw: None,
            ia: None,
        }
    }
}

impl Calibration {
    /// Parse the metadata blob returned by `GetMetaData`.
    ///
    /// Format is `KEY: value` lines terminated by a line reading `END`, where
    /// per-range keys carry the range index as a suffix (`R0`..`R4`).
    pub fn parse(blob: &str) -> Result<Self, Error> {
        let mut cal = Calibration::default();
        let mut saw_any_range = false;

        for line in blob.lines() {
            let line = line.trim();
            let Some((key, value)) = line.split_once(": ") else {
                continue;
            };
            let (key, value) = (key.trim(), value.trim());

            match key {
                "Calibrated" => cal.calibrated = Some(value.to_owned()),
                "HW" => cal.hw = Some(value.to_owned()),
                "IA" => cal.ia = Some(value.to_owned()),
                _ => {
                    let Some((name, index)) = split_indexed_key(key) else {
                        continue;
                    };
                    let Ok(parsed) = value.parse::<f64>() else {
                        continue;
                    };

                    let slot = match name {
                        "R" => &mut cal.r,
                        "GS" => &mut cal.gs,
                        "GI" => &mut cal.gi,
                        "O" => &mut cal.o,
                        "S" => &mut cal.s,
                        "I" => &mut cal.i,
                        "UG" => &mut cal.ug,
                        _ => continue,
                    };

                    // Some PPK2 units ship with a zeroed shunt value for a
                    // range. Keeping the nominal default is what the reference
                    // implementations do; a zero here would divide by zero.
                    if name == "R" && parsed == 0.0 {
                        continue;
                    }

                    slot[index] = parsed;
                    saw_any_range = true;
                }
            }
        }

        if !saw_any_range {
            return Err(Error::Metadata(
                "no per-range calibration values found in metadata".into(),
            ));
        }

        Ok(cal)
    }
}

/// Split `"GS3"` into `("GS", 3)`, rejecting out-of-range indices.
fn split_indexed_key(key: &str) -> Option<(&str, usize)> {
    let (name, digit) = key.split_at(key.len().checked_sub(1)?);
    let index: usize = digit.parse().ok()?;
    (index < RANGE_COUNT).then_some((name, index))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_indexed_keys() {
        let blob = "Calibrated: 1\nR0: 1003.0\nGS2: 0.5\nUG4: 2.0\nHW: 42\nEND\n";
        let cal = Calibration::parse(blob).unwrap();
        assert_eq!(cal.r[0], 1003.0);
        assert_eq!(cal.gs[2], 0.5);
        assert_eq!(cal.ug[4], 2.0);
        assert_eq!(cal.calibrated.as_deref(), Some("1"));
        assert_eq!(cal.hw.as_deref(), Some("42"));
        // Untouched entries keep their defaults.
        assert_eq!(cal.gs[0], 1.0);
    }

    #[test]
    fn zero_shunt_falls_back_to_default() {
        let cal = Calibration::parse("R0: 0.0\nR1: 99.0\nEND\n").unwrap();
        assert_eq!(cal.r[0], Calibration::default().r[0]);
        assert_eq!(cal.r[1], 99.0);
    }

    #[test]
    fn metadata_without_ranges_is_an_error() {
        assert!(Calibration::parse("Calibrated: 1\nEND\n").is_err());
    }
}
