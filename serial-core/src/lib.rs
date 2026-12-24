//! TAC G05: isolated bounded serial engine preparation.
//! Physical UART, USB line behavior and platform validation remain separate gates.

mod actor;
mod codec;
mod config;
mod device;
mod error;

pub use actor::{
    DataChunk, DataStream, LineStatus, Pacing, ReceiptStatus, SendReceipt, SendSubmission, SendCancellation,
    SerialManager, SerialSession, SessionPhase, SessionSnapshot, Signal, SignalResult,
    SignalSubmission, WorkerLimits, MAX_READ_BYTES, MAX_SEND_BYTES,
};
pub use codec::{decode_hex, encode_ascii, render_rows, LineEnding, RenderRow};
pub use config::{
    DataBits, DtrOnOpen, FlowControl, OpenConsent, Parity, PortSettings, RtsOnOpen, StopBits,
};
#[cfg(not(feature="mock-ui"))]
pub use device::list_devices;
pub use device::{ DeviceKind, DeviceInfo, DeviceSelection, IdentityStrength};
pub use error::{ErrorCode, SerialError, SerialResult};
