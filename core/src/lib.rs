#![forbid(unsafe_code)]
pub mod auth;
pub mod credentials;
#[cfg(test)]
mod fixture_remote_tests;
#[cfg(not(test))]
pub mod forward;
#[cfg(test)]
#[path = "forward_fixture.rs"]
pub mod forward;
pub mod known_hosts;
pub mod logging;
mod log_tail;
pub use log_tail::RecentRecording;
#[cfg(test)]
mod log_tail_tests;
#[cfg(all(test,windows,feature="private-log-probe"))]
mod log_rotation_secure_fixture;
pub mod proxy;
pub use proxy::{ProxyConfig, ProxyKind};
pub mod session;
pub mod trust;

pub use auth::{
    export_encrypted_openssh, generate_key, import_encrypted_openssh, import_key_file,
    public_key_view, AgentAuth, AuthPrompt, EncryptedKeyError, KeyImportError, KeyKind,
    KeyboardAuth, PromptRequest, PublicKeyView,
};
pub use forward::{ForwardError, ForwardInfo, ForwardSpec};
pub use session::{
    AlgorithmPolicy, AuthMaterial, ConnectionDiagnostic, CredentialRef, Endpoint, Failure, JumpHop,
    LogMode, NegotiatedAlgorithms, OpenResult, OutputChunk, SecretProvider, SessionConfig,
    SessionHandle, SessionKey, SessionManager, SessionOrigin, SessionState, Stage,
};
pub use trust::{
    BatchConfirmation, ConfirmedKnownHost, ImportConfirmation, KnownHost, KnownHostsExportError,
    TrustChallenge, TrustDecision, TrustError, TrustStore,
};
