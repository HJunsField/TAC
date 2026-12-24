#![forbid(unsafe_code)]
mod connection;
mod paths;
mod transfer;
mod queue;
mod mutation;
mod resume;
mod local_listing;

pub use connection::{ConnectConfig, ReadOnlySftp, DirectoryCursor, RemoteEntry, SftpConnection, ServerCapabilities};
pub use paths::{LocalPath, RemotePath};
#[cfg(feature="held-transfer-probe")] pub use transfer::HeldSource;
pub use transfer::{CollisionPolicy, CommitPolicy, Direction, Receipt, Task, TaskError, TempArtifact, TransferProgress, TransferStage};
pub use local_listing::{LocalDirectoryCursor, LocalEntry, MAX_LOCAL_PAGE};
pub use resume::{ResumeReview, PausedDownload, ConfirmedDownload};
pub use mutation::{MutationAction, MutationMetadata, MutationPlan, MutationReview, ConfirmedMutation};
pub use queue::{QueueError, SftpQueue, TaskHandle, TaskState};

use russh_sftp::protocol::StatusCode;
use tac_ssh_core::TrustDecision;
use thiserror::Error;

pub const CHUNK: usize = 16 * 1024;
pub const MAX_PACKET: u32 = 128 * 1024;
pub const MAX_PAGE_ENTRIES: usize = 512;
pub const QUEUE_CAPACITY: usize = 32;

#[derive(Debug, Clone, PartialEq, Error)]
pub enum Error {
    #[error("invalid or unsupported configuration")] InvalidConfig,
    #[error("invalid or unsupported path")] InvalidPath,
    #[error("host key is not trusted")] HostTrust(TrustDecision),
    #[error("transport failed")] Transport,
    #[error("authentication failed")] Authentication,
    #[error("this authentication method is not implemented in the SFTP preparation")] AuthUnsupported,
    #[error("SFTP subsystem or protocol negotiation failed")] Subsystem,
    #[error("request timed out")] Timeout,
    #[error("server returned status {0}")] Status(StatusCode),
    #[error("server packet or advertised limits cannot be handled safely")] Protocol,
    #[error("connection is closed or requires reconnect")] Closed,
    #[error("not a regular file or safe directory")] FileType,
    #[error("metadata required for safe transfer is unavailable")] Metadata,
    #[error("destination already exists")] Collision,
    #[error("explicit safe commit policy required or operation unavailable")] CommitUnsupported,
    #[error("commit acknowledgement lost: destination state must be inspected, do not retry blindly")] CommitUnknown,
    #[error("source changed during transfer")] SourceChanged,
    #[error("transfer verification mismatch")] Integrity,
    #[error("directory reply exceeds bounded page policy")] PageLimit,
    #[error("cancelled before commit")] Cancelled,
    #[error("local I/O failed: {0:?}")] Local(std::io::ErrorKind),
    #[error("cleanup must be inspected explicitly")] Cleanup,
    #[error("synthetic fixture mutation capability is not enabled")] MutationDisabled,
    #[error("exact fresh mutation review confirmation required")] ConfirmationRequired,
}
impl From<russh_sftp::client::error::Error> for Error {
    fn from(e:russh_sftp::client::error::Error)->Self {
        use russh_sftp::client::error::Error as S;
        match e {
            S::Status(s) if matches!(s.status_code,StatusCode::NoConnection|StatusCode::ConnectionLost)=>Self::Transport,
            S::Status(s)=>Self::Status(s.status_code),
            S::Timeout=>Self::Timeout,
            // Do not expose server-controlled error text, paths, or request bytes.
            S::IO(_)=>Self::Transport,
            _=>Self::Protocol,
        }
    }
}
impl From<std::io::Error> for Error {
    fn from(e:std::io::Error)->Self { Self::Local(e.kind()) }
}
impl Error {
    pub(crate) fn uncertain(&self)->bool {
        matches!(self,Self::Transport|Self::Protocol|Self::Timeout|Self::Closed)
    }
}
