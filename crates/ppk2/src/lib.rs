//! A driver for Nordic Semiconductor's Power Profiler Kit II.
//!
//! Ported from [`ppk2-api-python`], which in turn was derived from Nordic's own
//! [`pc-nrfconnect-ppk`]. The measurement accuracy comes from calibration
//! constants stored in the device, so a faithful port measures exactly as well
//! as the official application does.
//!
//! [`ppk2-api-python`]: https://github.com/IRNAS/ppk2-api-python
//! [`pc-nrfconnect-ppk`]: https://github.com/NordicSemiconductor/pc-nrfconnect-ppk

pub mod calibration;
pub mod decode;
pub mod device;
pub mod protocol;
pub mod stream;

pub use calibration::Calibration;
pub use decode::{Decoder, Sample};
pub use device::Ppk2;
pub use protocol::Mode;
pub use stream::Stream;

/// The PPK2 samples at a fixed 100 kHz. This is not configurable in hardware.
pub const SAMPLE_RATE_HZ: u32 = 100_000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("serial port error: {0}")]
    Serial(#[from] serialport::Error),

    #[error("io error: {0}")]
    Io(#[from] std::io::Error),

    #[error("no PPK2 found")]
    NotFound,

    /// A candidate port was there and refused to open.
    ///
    /// Kept apart from [`Error::NotFound`] because it is the one failure the
    /// user can act on, and the two are indistinguishable from the outside: a
    /// PPK2 the process may not open looks exactly like no PPK2 at all. Saying
    /// "not found" there sends people to check their cable over a problem that
    /// is entirely about permissions.
    #[error(
        "{0} could not be opened: permission denied — install the udev rule \
         (`sudo make install-udev`) or add your user to the `dialout` group"
    )]
    PermissionDenied(String),

    #[error("device metadata: {0}")]
    Metadata(String),

    #[error("supply voltage must be set before measuring")]
    VoltageNotSet,

    #[error("measurement mode must be set before measuring")]
    ModeNotSet,
}

pub type Result<T> = std::result::Result<T, Error>;
