//! Turning raw 32-bit samples into calibrated microamps.
//!
//! Each sample the PPK2 streams is four bytes carrying the ADC reading, the
//! range the hardware was in when it took the reading, and the state of the
//! eight digital input pins. Range switching is done in hardware and is not
//! configurable — we only decode which range was used and apply that range's
//! calibration.

use crate::calibration::Calibration;

/// Bit layout of a raw sample word. Matches `generateMask` in Nordic's
/// `pc-nrfconnect-ppk` (`src/device/serialDevice.ts`).
const ADC_MASK: u32 = (1 << 14) - 1;
const RANGE_SHIFT: u32 = 14;
const RANGE_MASK: u32 = ((1 << 3) - 1) << RANGE_SHIFT;
const COUNTER_SHIFT: u32 = 18;
const COUNTER_BITS: u32 = 6;
const COUNTER_MODULO: u32 = 1 << COUNTER_BITS;
const COUNTER_MASK: u32 = (COUNTER_MODULO - 1) << COUNTER_SHIFT;
const LOGIC_SHIFT: u32 = 24;
const LOGIC_MASK: u32 = ((1 << 8) - 1) << LOGIC_SHIFT;

/// ADC reference scaling: 1.8 V reference over a 14-bit range, pre-multiplied
/// by 4 on the sample side.
const ADC_MULT: f64 = 1.8 / 163840.0;

/// One decoded sample.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Sample {
    /// Current in microamps.
    pub current_ua: f64,
    /// Raw state of the eight digital channels, one per bit.
    pub digital: u8,
    /// Samples the device numbered between the previous one and this one that
    /// never arrived.
    ///
    /// Carried per sample rather than as a running total so the gap keeps its
    /// place on the timeline: elapsed time is samples *taken*, not samples
    /// *received*, and without this a capture that lost data is silently
    /// compressed instead of showing the hole.
    pub missing_before: u32,
}

impl Sample {
    /// State of digital channel `channel` (0..8).
    pub fn digital_channel(&self, channel: u8) -> bool {
        debug_assert!(channel < 8);
        self.digital & (1 << channel) != 0
    }
}

/// Stateful decoder. Holds the spike-filter history, so a single decoder must
/// be driven with the samples of one stream in order.
#[derive(Debug, Clone)]
pub struct Decoder {
    calibration: Calibration,
    vdd_mv: u16,
    spike: SpikeFilter,
    /// Counter value the next word should carry, once one has been seen.
    expected_counter: Option<u32>,
    missing: u64,
}

impl Decoder {
    pub fn new(calibration: Calibration, vdd_mv: u16) -> Self {
        Self {
            calibration,
            vdd_mv,
            spike: SpikeFilter::default(),
            expected_counter: None,
            missing: 0,
        }
    }

    /// Samples the device numbered but never delivered, over this stream.
    ///
    /// A lower bound, not a count. The counter is six bits, so it repeats every
    /// 64 samples — 640 µs at the PPK2's rate. A loss of exactly 64 samples is
    /// indistinguishable from none, and a longer one is only visible modulo 64.
    /// Under-reporting is the right failure direction: a nonzero value here is
    /// always real data loss, never an artefact of the wrap.
    pub fn missing_samples(&self) -> u64 {
        self.missing
    }

    /// Supply voltage feeds into the calibration polynomial, so it has to be
    /// kept in sync with whatever was last commanded.
    pub fn set_vdd_mv(&mut self, vdd_mv: u16) {
        self.vdd_mv = vdd_mv;
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }

    /// Decode one little-endian sample word.
    pub fn decode(&mut self, word: u32) -> Sample {
        // Ranges above 4 are not physical; the reference clamps rather than
        // rejecting, so a glitched range bit degrades instead of panicking.
        let range = (((word & RANGE_MASK) >> RANGE_SHIFT) as usize).min(4);
        let adc = ((word & ADC_MASK) * 4) as f64;
        let digital = ((word & LOGIC_MASK) >> LOGIC_SHIFT) as u8;

        // The device numbers its samples, so a gap in the numbering is data that
        // was taken and lost rather than time that did not happen. The first
        // word establishes the sequence; nothing is missing before it.
        let counter = (word & COUNTER_MASK) >> COUNTER_SHIFT;
        let missing_before = match self.expected_counter {
            None => 0,
            Some(expected) => (counter + COUNTER_MODULO - expected) % COUNTER_MODULO,
        };
        self.expected_counter = Some((counter + 1) % COUNTER_MODULO);
        self.missing += missing_before as u64;

        let raw_ua = self.apply_calibration(range, adc) * 1e6;
        let current_ua = self.spike.filter(range, raw_ua);

        Sample {
            current_ua,
            digital,
            missing_before,
        }
    }

    /// The calibration polynomial, in amps.
    fn apply_calibration(&self, range: usize, adc: f64) -> f64 {
        let cal = &self.calibration;

        let without_gain = (adc - cal.o[range]) * (ADC_MULT / cal.r[range]);

        cal.ug[range]
            * (without_gain * (cal.gs[range] * without_gain + cal.gi[range])
                + (cal.s[range] * (self.vdd_mv as f64 / 1000.0) + cal.i[range]))
    }
}

/// Suppresses the transient the analog frontend produces when the hardware
/// switches range.
///
/// For a few samples after a switch the raw reading is not trustworthy, so a
/// rolling average is substituted. Range 4 (the highest current range) settles
/// differently and gets its own, slower average.
#[derive(Debug, Clone, Default)]
struct SpikeFilter {
    rolling: Option<f64>,
    rolling_high: Option<f64>,
    prev_range: Option<usize>,
    consecutive_range_samples: u32,
    remaining: i32,
}

impl SpikeFilter {
    const ALPHA: f64 = 0.18;
    const ALPHA_HIGH: f64 = 0.06;
    const SAMPLES: i32 = 3;

    fn filter(&mut self, range: usize, value: f64) -> f64 {
        let prev_rolling = self.rolling;
        let prev_rolling_high = self.rolling_high;

        self.rolling = Some(match self.rolling {
            None => value,
            Some(avg) => Self::ALPHA * value + (1.0 - Self::ALPHA) * avg,
        });
        self.rolling_high = Some(match self.rolling_high {
            None => value,
            Some(avg) => Self::ALPHA_HIGH * value + (1.0 - Self::ALPHA_HIGH) * avg,
        });

        let prev_range = *self.prev_range.get_or_insert(range);
        let switched = prev_range != range;
        self.prev_range = Some(range);

        if !switched && self.remaining <= 0 {
            return value;
        }

        if switched {
            self.consecutive_range_samples = 0;
            self.remaining = Self::SAMPLES;
        } else {
            self.consecutive_range_samples += 1;
        }

        let filtered = if range == 4 {
            // Right after entering range 4 even the averages are contaminated,
            // so roll them back a step before using them.
            if self.consecutive_range_samples < 2 {
                self.rolling = prev_rolling;
                self.rolling_high = prev_rolling_high;
            }
            self.rolling_high
        } else {
            self.rolling
        };

        self.remaining -= 1;
        filtered.unwrap_or(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoder() -> Decoder {
        Decoder::new(Calibration::default(), 3300)
    }

    #[test]
    fn extracts_bit_fields() {
        // range 2, adc 0x1234, digital 0b1010_0101
        let word = 0x1234 | (2 << RANGE_SHIFT) | (0b1010_0101 << LOGIC_SHIFT);
        let sample = decoder().decode(word);
        assert_eq!(sample.digital, 0b1010_0101);
        assert!(sample.digital_channel(0));
        assert!(!sample.digital_channel(1));
        assert!(sample.digital_channel(7));
    }

    #[test]
    fn steady_state_passes_values_through_unfiltered() {
        let mut dec = decoder();
        let word = 0x1000 | (1 << RANGE_SHIFT);
        let first = dec.decode(word).current_ua;
        let second = dec.decode(word).current_ua;
        assert_eq!(first, second, "no range switch means no filtering");
    }

    /// Build a sample word with an explicit sequence counter.
    fn word(adc: u32, range: u32, counter: u32) -> u32 {
        adc | (range << RANGE_SHIFT) | (counter << COUNTER_SHIFT)
    }

    #[test]
    fn an_unbroken_sequence_reports_nothing_missing() {
        let mut dec = decoder();
        for counter in 0..20 {
            assert_eq!(dec.decode(word(0x100, 1, counter)).missing_before, 0);
        }
        assert_eq!(dec.missing_samples(), 0);
    }

    #[test]
    fn a_gap_in_the_sequence_is_counted() {
        let mut dec = decoder();
        dec.decode(word(0x100, 1, 0));
        dec.decode(word(0x100, 1, 1));
        // Counters 2, 3 and 4 never arrived.
        assert_eq!(dec.decode(word(0x100, 1, 5)).missing_before, 3);
        assert_eq!(dec.missing_samples(), 3);
    }

    #[test]
    fn the_counter_wrapping_is_not_a_gap() {
        let mut dec = decoder();
        for counter in [61, 62, 63, 0, 1, 2] {
            assert_eq!(
                dec.decode(word(0x100, 1, counter)).missing_before,
                0,
                "counter {counter} read as a gap"
            );
        }
    }

    /// The first word only establishes the sequence — there is no earlier
    /// sample for anything to be missing between.
    #[test]
    fn the_first_sample_never_reports_a_gap() {
        for counter in [0, 17, 63] {
            assert_eq!(decoder().decode(word(0x100, 1, counter)).missing_before, 0);
        }
    }

    #[test]
    fn range_switch_engages_the_filter() {
        let mut dec = decoder();
        for _ in 0..10 {
            dec.decode(0x0100 | (1 << RANGE_SHIFT));
        }
        // Jumping range with a wildly different ADC value must not produce the
        // raw value directly.
        let raw = decoder().decode(0x3F00 | (2 << RANGE_SHIFT)).current_ua;
        let filtered = dec.decode(0x3F00 | (2 << RANGE_SHIFT)).current_ua;
        assert_ne!(raw, filtered);
    }
}
