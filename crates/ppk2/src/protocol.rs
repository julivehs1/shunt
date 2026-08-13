//! Wire protocol: opcodes and the source-voltage encoding.

/// Serial command opcodes understood by the PPK2 firmware.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
#[allow(dead_code)]
pub enum Command {
    NoOp = 0x00,
    TriggerSet = 0x01,
    AvgNumSet = 0x02,
    TriggerWindowSet = 0x03,
    TriggerIntervalSet = 0x04,
    TriggerSingleSet = 0x05,
    AverageStart = 0x06,
    AverageStop = 0x07,
    RangeSet = 0x08,
    LcdSet = 0x09,
    TriggerStop = 0x0a,
    DeviceRunningSet = 0x0c,
    RegulatorSet = 0x0d,
    SwitchPointDown = 0x0e,
    SwitchPointUp = 0x0f,
    /// 0x11 is overloaded: `SetPowerMode` in continuous mode, `TriggerExtToggle` otherwise.
    SetPowerMode = 0x11,
    ResUserSet = 0x12,
    SpikeFilteringOn = 0x15,
    SpikeFilteringOff = 0x16,
    GetMetaData = 0x19,
    Reset = 0x20,
    SetUserGains = 0x25,
}

impl Command {
    pub const fn byte(self) -> u8 {
        self as u8
    }
}

/// Measurement mode. In [`Mode::Ampere`] the PPK2 only measures current flowing
/// through VIN/VOUT; in [`Mode::Source`] it also supplies the DUT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Ampere,
    Source,
}

impl Mode {
    pub const ALL: [Mode; 2] = [Mode::Ampere, Mode::Source];

    /// State the DUT switch is left in when this mode is selected.
    ///
    /// Not a preference. In [`Mode::Ampere`] the shunt only lies in the DUT's
    /// current path once the switch is closed, so an Ampere capture taken with
    /// it open is not a reading of nothing — it is a reading of whatever finds
    /// its way past, which looks like a plausible current and is not one.
    pub const fn dut_power(self) -> bool {
        matches!(self, Mode::Ampere)
    }
}

impl std::fmt::Display for Mode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Mode::Ampere => "Ampere meter",
            Mode::Source => "Source meter",
        })
    }
}

pub const VDD_MIN_MV: u16 = 800;
pub const VDD_MAX_MV: u16 = 5000;

/// Encode a supply voltage into the two payload bytes of `RegulatorSet`.
///
/// The firmware takes the voltage as an offset from an 800 mV baseline, split
/// across two bytes whose bases are 3 and 32. The 32 is folded into the offset
/// here, which is why byte 2's base reads as 0.
pub fn encode_source_voltage(mv: u16) -> (u8, u8) {
    let mv = mv.clamp(VDD_MIN_MV, VDD_MAX_MV);

    const OFFSET: u16 = 32;
    let diff_to_baseline = mv - VDD_MIN_MV + OFFSET;

    let ratio = (diff_to_baseline / 256) as u8;
    let remainder = (diff_to_baseline % 256) as u8;

    (3 + ratio, remainder)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values cross-checked against ppk2-api-python's `_convert_source_voltage`.
    #[test]
    fn voltage_encoding_matches_reference() {
        assert_eq!(encode_source_voltage(800), (3, 32));
        assert_eq!(encode_source_voltage(1024), (4, 0));
        assert_eq!(encode_source_voltage(3300), (12, 228));
        assert_eq!(encode_source_voltage(5000), (19, 136));
    }

    #[test]
    fn voltage_is_clamped_to_hardware_limits() {
        assert_eq!(encode_source_voltage(0), encode_source_voltage(VDD_MIN_MV));
        assert_eq!(
            encode_source_voltage(9000),
            encode_source_voltage(VDD_MAX_MV)
        );
    }
}
