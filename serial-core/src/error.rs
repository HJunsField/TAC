use std::{fmt, io};
use serialport::ErrorKind as DriverError;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ErrorCode {
    InvalidSettings,
    UnsupportedCapability,
    InvalidDevice,
    DeviceChanged,
    BusyOrUnavailable,
    PermissionDenied,
    OpeningConsentRequired,
    SignalConsentRequired,
    QueueFull,
    NotOpen,
    Cancelled,
    TimedOut,
    Disconnected,
    Backpressure,
    InvalidPayload,
    TooLarge,
    Io,
    WorkerFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SerialError {
    pub code: ErrorCode,
    pub message: &'static str,
}
pub type SerialResult<T> = Result<T, SerialError>;

impl SerialError {
    pub const fn new(code: ErrorCode, message: &'static str) -> Self {
        Self { code, message }
    }
}
impl fmt::Display for SerialError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.message)
    }
}
impl std::error::Error for SerialError {}

// Driver descriptions may contain user paths or device-identifying metadata.
// Only a stable, sanitized category is propagated outside the native adapter.
pub(crate) fn driver_open_error(err: serialport::Error) -> SerialError {
    use ErrorCode::*;
    match err.kind() {
        DriverError::NoDevice => SerialError::new(BusyOrUnavailable, "Port unavailable, occupied or removed."),
        DriverError::InvalidInput => SerialError::new(InvalidSettings, "Driver rejected the exact serial configuration."),
        DriverError::Io(io::ErrorKind::PermissionDenied) => SerialError::new(PermissionDenied, "Port permission denied or occupied."),
        DriverError::Io(io::ErrorKind::NotFound) => SerialError::new(BusyOrUnavailable, "Port is no longer available."),
        _ => SerialError::new(Io, "Serial driver rejected the open or configuration operation."),
    }
}
pub(crate) fn driver_control_error(err: serialport::Error) -> SerialError {
    use ErrorCode::*;
    match err.kind() {
        DriverError::NoDevice => SerialError::new(Disconnected, "Serial device is no longer available."),
        DriverError::InvalidInput => SerialError::new(UnsupportedCapability, "Driver does not support the requested line control."),
        DriverError::Io(io::ErrorKind::PermissionDenied) => SerialError::new(PermissionDenied, "Line control permission denied."),
        DriverError::Io(io::ErrorKind::TimedOut) => SerialError::new(TimedOut, "Serial control did not complete in time."),
        _ => SerialError::new(Io, "Driver could not perform the selected line operation."),
    }
}
pub(crate) fn io_fault(err: &io::Error) -> SerialError {
    use ErrorCode::*;
    match err.kind() {
        io::ErrorKind::PermissionDenied => SerialError::new(PermissionDenied, "Serial I/O permission denied."),
        io::ErrorKind::NotFound | io::ErrorKind::BrokenPipe | io::ErrorKind::UnexpectedEof |
        io::ErrorKind::ConnectionAborted | io::ErrorKind::ConnectionReset | io::ErrorKind::NotConnected =>
            SerialError::new(Disconnected, "Serial device became unavailable."),
        _ => SerialError::new(Io, "Serial I/O failed; the connection was stopped."),
    }
}
pub(crate) fn temporary_io(err: &io::Error) -> bool {
    matches!(err.kind(), io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted)
}
