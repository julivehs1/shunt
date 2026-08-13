//! Device discovery, connection and command surface.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use serialport::{SerialPort, SerialPortType};

use crate::calibration::Calibration;
use crate::decode::Decoder;
use crate::protocol::{encode_source_voltage, Command, Mode};
use crate::stream::Stream;
use crate::{Error, Result};

const NORDIC_VID: u16 = 0x1915;
const PPK2_PID: u16 = 0xc00a;

/// The PPK2 is a CDC ACM device, so this baud rate is nominal — the firmware
/// ignores it — but the port still has to be opened with one.
const BAUD: u32 = 9600;

pub struct Ppk2 {
    port: Box<dyn SerialPort>,
    calibration: Calibration,
    mode: Option<Mode>,
    vdd_mv: Option<u16>,
}

/// Written by hand because `Box<dyn SerialPort>` is not `Debug`. The port is
/// named rather than dumped — a handle prints as nothing useful, and the path
/// is the part anyone debugging a connection actually wants.
impl std::fmt::Debug for Ppk2 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Ppk2")
            .field("port", &self.port.name())
            .field("mode", &self.mode)
            .field("vdd_mv", &self.vdd_mv)
            .field("calibrated", &self.calibration.calibrated)
            .finish()
    }
}

/// Whether a failure to open was the operating system refusing access.
///
/// `serialport` reports this as an I/O error nested one level inside its own
/// error kind, and an `open` that never reaches our code returns it wrapped in
/// [`Error::Serial`] rather than [`Error::Io`] — so both shapes have to be
/// recognised or the case is silently missed on one path.
fn is_permission_denied(error: &Error) -> bool {
    match error {
        Error::Io(e) => e.kind() == std::io::ErrorKind::PermissionDenied,
        Error::Serial(e) => matches!(
            e.kind(),
            serialport::ErrorKind::Io(std::io::ErrorKind::PermissionDenied)
        ),
        _ => false,
    }
}

/// What `GetMetaData` reports: the calibration, plus the mode and supply the
/// device is *already* in.
///
/// Reading that state matters as much as the calibration does. Without it the
/// only way to satisfy [`Ppk2::start_measuring`] is to command a mode and a
/// voltage, which means every connection silently overwrites how the device was
/// set up — and a tool meant to observe a suspect measurement instead destroys
/// the conditions that produced it.
struct Metadata {
    calibration: Calibration,
    vdd_mv: Option<u16>,
    mode: Option<Mode>,
}

impl Metadata {
    fn from_blob(calibration: Calibration, blob: &str) -> Self {
        let field = |name: &str| {
            blob.lines()
                .filter_map(|line| line.trim().split_once(": "))
                .find(|(key, _)| key.trim() == name)
                .map(|(_, value)| value.trim().to_owned())
        };

        Self {
            calibration,
            vdd_mv: field("VDD").and_then(|v| v.parse().ok()),
            // Same selector `SetPowerMode` takes. An unknown value stays `None`
            // rather than guessing: a wrong guess here would have the decoder
            // apply the wrong supply to the calibration polynomial.
            mode: match field("mode").as_deref() {
                Some("1") => Some(Mode::Ampere),
                Some("2") => Some(Mode::Source),
                _ => None,
            },
        }
    }
}

impl Ppk2 {
    /// Serial paths that could be a PPK2, by USB VID/PID.
    ///
    /// A single PPK2 exposes *two* CDC ACM interfaces and only one of them
    /// answers commands, so every entry here is a candidate rather than a
    /// device. Use [`Ppk2::open_first`] to probe them.
    pub fn candidates() -> Result<Vec<String>> {
        let ports = serialport::available_ports()?;
        Ok(ports
            .into_iter()
            .filter(|p| match &p.port_type {
                SerialPortType::UsbPort(usb) => usb.vid == NORDIC_VID && usb.pid == PPK2_PID,
                _ => false,
            })
            .map(|p| p.port_name)
            .collect())
    }

    /// Open a specific serial path and read its calibration.
    ///
    /// Fails if the path is the PPK2's second, non-responding CDC interface.
    pub fn open(path: &str) -> Result<Self> {
        let port = serialport::new(path, BAUD)
            .timeout(Duration::from_millis(200))
            .open()?;

        let mut device = Self {
            port,
            calibration: Calibration::default(),
            mode: None,
            vdd_mv: None,
        };
        device.quiesce();

        let metadata = device.read_metadata()?;
        device.calibration = metadata.calibration;
        device.vdd_mv = metadata.vdd_mv;
        device.mode = metadata.mode;

        Ok(device)
    }

    /// Stop whatever the device was doing and throw away what it already sent.
    ///
    /// A PPK2 keeps streaming after its host goes away — closing the port does
    /// not stop the firmware. Reconnecting to a device left mid-capture means
    /// the first thing on the wire is sample data, not the metadata reply, and
    /// binary samples can contain the bytes `END` by chance. That is enough to
    /// end the metadata read early, hand `Calibration::parse` a blob of noise,
    /// and leave the rest of the samples in the buffer to be read as the head of
    /// the next stream — at whatever byte offset they happen to land on.
    ///
    /// Errors are ignored on purpose: this runs before the device has proven
    /// itself to be a PPK2 at all, and the wrong CDC interface failing here must
    /// still fall through to `read_metadata` for the real verdict.
    fn quiesce(&mut self) {
        let _ = self.write(&[Command::AverageStop.byte()]);

        // The stop takes effect at the device, but bytes already in flight keep
        // arriving. Read until the port goes quiet rather than clearing once and
        // racing whatever is still on its way.
        let mut buf = [0u8; 1024];
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            match self.port.read(&mut buf) {
                Ok(0) => break,
                Ok(_) => continue,
                Err(_) => break,
            }
        }
        let _ = self.port.clear(serialport::ClearBuffer::All);
    }

    /// Probe every candidate path and return the first that answers.
    ///
    /// A candidate that fails because it is the PPK2's silent second CDC
    /// interface is expected and says nothing; a candidate that fails because
    /// the process may not open it is a different matter, and that distinction
    /// has to survive the search. Discarding it — as a plain `find_map(..ok())`
    /// does — turns every cause into "no PPK2 found", including the one the
    /// user could fix in a single command.
    pub fn open_first() -> Result<Self> {
        let candidates = Ppk2::candidates()?;
        if candidates.is_empty() {
            return Err(Error::NotFound);
        }

        let mut denied: Option<String> = None;

        for path in &candidates {
            match Ppk2::open(path) {
                Ok(device) => return Ok(device),
                // Remembered rather than returned straight away: with two
                // interfaces enumerated, the other one may still open, and a
                // working device beats a tidy error.
                Err(e) if is_permission_denied(&e) => denied = Some(path.clone()),
                Err(_) => {}
            }
        }

        match denied {
            Some(path) => Err(Error::PermissionDenied(path)),
            None => Err(Error::NotFound),
        }
    }

    pub fn calibration(&self) -> &Calibration {
        &self.calibration
    }

    pub fn mode(&self) -> Option<Mode> {
        self.mode
    }

    pub fn vdd_mv(&self) -> Option<u16> {
        self.vdd_mv
    }

    pub fn port_name(&self) -> Option<String> {
        self.port.name()
    }

    /// Set the supply voltage, in millivolts. Clamped to 800..=5000.
    ///
    /// Required even in [`Mode::Ampere`], where the PPK2 supplies nothing: the
    /// value is an input to the calibration polynomial.
    pub fn set_source_voltage(&mut self, mv: u16) -> Result<()> {
        let (b1, b2) = encode_source_voltage(mv);
        self.write(&[Command::RegulatorSet.byte(), b1, b2])?;
        self.vdd_mv = Some(mv);
        Ok(())
    }

    /// Select the measurement mode, together with the DUT switch it implies.
    ///
    /// The two are one operation. Selecting a mode without moving the switch
    /// leaves the device in a combination that reads plausibly and measures
    /// nothing meaningful — see [`Mode::dut_power`] — so the coupling lives here
    /// rather than in each caller, where it can be forgotten once and then be
    /// invisible for the rest of a capture.
    ///
    /// The order is not incidental either, and matches `setPowerMode` in
    /// Nordic's `pc-nrfconnect-ppk` (`src/actions/deviceActions.ts`): entering
    /// [`Mode::Source`] opens the switch *before* the mode changes, so a rail is
    /// never presented to somebody's board while the regulator is still being
    /// handed control of it. Entering [`Mode::Ampere`] closes it after.
    pub fn set_mode(&mut self, mode: Mode) -> Result<()> {
        let selector = match mode {
            Mode::Ampere => 1,
            Mode::Source => 2,
        };
        let switch_mode =
            |device: &mut Self| device.write(&[Command::SetPowerMode.byte(), selector]);

        if mode.dut_power() {
            switch_mode(self)?;
            self.set_dut_power(true)?;
        } else {
            self.set_dut_power(false)?;
            switch_mode(self)?;
        }

        self.mode = Some(mode);
        Ok(())
    }

    /// Switch the DUT output on or off.
    ///
    /// Applies in *both* modes: in [`Mode::Source`] it decides whether the
    /// regulator reaches the DUT, and in [`Mode::Ampere`] whether the shunt is
    /// in the DUT's current path at all. Callers changing mode should use
    /// [`set_mode`](Self::set_mode), which already carries the right state.
    pub fn set_dut_power(&mut self, on: bool) -> Result<()> {
        self.write(&[Command::DeviceRunningSet.byte(), u8::from(on)])
    }

    /// Begin streaming samples.
    ///
    /// Spawns a reader thread that drains the serial port continuously. At
    /// 100 kHz × 4 bytes the device produces 400 kB/s; falling behind means the
    /// kernel buffer overruns and samples are lost silently, which is why this
    /// does not hand back a "call me when you feel like it" iterator.
    pub fn start_measuring(&mut self) -> Result<Stream> {
        let vdd = self.vdd_mv.ok_or(Error::VoltageNotSet)?;
        if self.mode.is_none() {
            return Err(Error::ModeNotSet);
        }

        // Samples are a bare stream of 4-byte words with no framing, so the
        // first byte the reader sees defines the word boundary for the entire
        // capture. Anything left over from a metadata reply or an earlier
        // capture shifts that boundary, and a stream decoded at the wrong offset
        // does not look broken — it looks like a plausible, smoothly varying
        // trace with the wrong values on it.
        self.port.clear(serialport::ClearBuffer::All)?;

        let reader = self.port.try_clone()?;
        let decoder = Decoder::new(self.calibration.clone(), vdd);

        self.write(&[Command::AverageStart.byte()])?;
        Ok(Stream::spawn(reader, decoder)?)
    }

    pub fn stop_measuring(&mut self) -> Result<()> {
        self.write(&[Command::AverageStop.byte()])
    }

    fn write(&mut self, bytes: &[u8]) -> Result<()> {
        self.port.write_all(bytes)?;
        self.port.flush()?;
        Ok(())
    }

    /// Ask the device for its calibration blob.
    ///
    /// The device answers with text terminated by a line reading `END`. Reading
    /// until that marker (rather than sleeping and hoping, as the Python
    /// reference does) is also what makes this a reliable probe for telling the
    /// command interface apart from the PPK2's second CDC interface.
    fn read_metadata(&mut self) -> Result<Metadata> {
        self.write(&[Command::GetMetaData.byte()])?;

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut blob = String::new();
        let mut buf = [0u8; 512];

        while Instant::now() < deadline {
            match self.port.read(&mut buf) {
                Ok(0) => continue,
                Ok(n) => {
                    blob.push_str(&String::from_utf8_lossy(&buf[..n]));
                    // `END` is a line of its own, and a substring match accepts
                    // it anywhere — including inside binary sample data, where
                    // those three bytes turn up by chance. Requiring the blob to
                    // parse as well means noise keeps the loop running instead
                    // of being accepted as this device's calibration.
                    if blob.lines().any(|line| line.trim() == "END") {
                        if let Ok(calibration) = Calibration::parse(&blob) {
                            return Ok(Metadata::from_blob(calibration, &blob));
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::TimedOut => continue,
                Err(e) => return Err(e.into()),
            }
        }

        Err(Error::Metadata(
            "device did not return metadata (wrong CDC interface?)".into(),
        ))
    }
}
