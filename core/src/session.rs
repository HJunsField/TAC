use crate::auth::{
    AgentAuth, AuthPrompt, KeyboardAuth, PromptRequest, MAX_AUTH_BYTES, MAX_AUTH_ROUNDS,
    MAX_PROMPTS_PER_ROUND,
};
#[cfg(test)]
use crate::forward::RemoteRoutes;
use crate::forward::{ForwardError, ForwardInfo, ForwardRegistry, ForwardSpec};
use crate::{
    logging::{RedactingLog,LogFactory},
    log_tail::{RecordingTail,RecentRecording},
    trust::{TrustChallenge, TrustDecision, TrustStore},
};
use russh::{
    client,
    keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate},
    ChannelMsg, Disconnect,
};
use std::{
    collections::HashMap,
    net::IpAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use thiserror::Error;
use tokio::sync::{mpsc, watch};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
pub const CHUNK: usize = 16 * 1024;
pub const QUEUE_CAPACITY: usize = 16;
pub const LOG_QUEUE_CAPACITY: usize = 8;
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Endpoint {
    host: String,
    port: u16,
}
impl Endpoint {
    pub fn new(host: &str, port: u16) -> Result<Self, Failure> {
        let host = if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            if !matches!(inner.parse::<IpAddr>(), Ok(IpAddr::V6(_))) {
                return Err(Failure::InvalidConfig);
            }
            inner
        } else {
            host
        };
        let normalized = if let Ok(ip) = host.parse::<IpAddr>() {
            ip.to_string()
        } else {
            let host = host.trim_end_matches('.').to_ascii_lowercase();
            if host.is_empty()
                || host.len() > 253
                || host.split('.').any(|l| {
                    l.is_empty()
                        || l.len() > 63
                        || l.starts_with('-')
                        || l.ends_with('-')
                        || !l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                })
            {
                return Err(Failure::InvalidConfig);
            }
            host
        };
        if port == 0 {
            return Err(Failure::InvalidConfig);
        }
        Ok(Self {
            host: normalized,
            port,
        })
    }
    pub fn host(&self) -> &str {
        &self.host
    }
    pub fn port(&self) -> u16 {
        self.port
    }
}
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct SessionKey {
    pub endpoint: Endpoint,
    pub username: String,
}
/// Explicit password per selected hop; never reuse target auth material.
pub struct JumpHop {
    pub key: SessionKey,
    pub password: Zeroizing<String>,
}
/// Closed, modern transport policy presets. No arbitrary legacy algorithms,
/// certificate trust toggles, or disabling authentication. Default keeps the
/// existing vetted russh preferences (minus RSA/SHA-1 signatures).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AlgorithmPolicy {
    #[default]
    Modern,
    Curve25519Ed25519Aead,
    Curve25519Ed25519CtrSha2,
}
#[derive(Debug, Clone)]
pub struct SessionConfig {
    pub key: SessionKey,
    pub term: String,
    pub cols: u32,
    pub rows: u32,
    pub connect_timeout: Duration,
    pub keepalive: Option<Duration>,
    pub inactivity_timeout: Option<Duration>,
    /// Explicit session-only, non-secret environment variables. Never inherit local env.
    pub environment: Vec<(String, String)>,
    /// One-time explicit challenge; consumed atomically on matching server key.
    pub trust_once: Option<TrustChallenge>,
    pub proxy: Option<crate::proxy::ProxyConfig>,
}
impl SessionConfig {
    pub fn validate(&self) -> Result<(), Failure> {
        if self
            .proxy
            .as_ref()
            .is_some_and(|p| p.target(&self.key.endpoint).is_err())
            || self.environment.len() > 16
            || self.environment.iter().enumerate().any(|(i, (n, v))| {
                !(n == "LANG" || n == "LANGUAGE" || (n.starts_with("LC_") && n.len() > 3))
                    || n.len() > 64
                    || !n.bytes().all(|b| b.is_ascii_uppercase() || b == b'_')
                    || v.len() > 256
                    || v.chars().any(char::is_control)
                    || self.environment[..i].iter().any(|(other, _)| other == n)
            })
            || self
                .trust_once
                .as_ref()
                .is_some_and(|c| c.endpoint != self.key.endpoint)
            || self.key.username.is_empty()
            || self.key.username.len() > 256
            || self.key.username.chars().any(char::is_control)
            || !matches!(
                self.term.as_str(),
                "xterm-256color" | "xterm" | "vt100" | "vt220" | "linux"
            )
            || self.cols == 0
            || self.rows == 0
            || self.cols > 1000
            || self.rows > 1000
            || self.connect_timeout.is_zero()
            || self.connect_timeout > Duration::from_secs(300)
            || self.keepalive == Some(Duration::ZERO)
            || self.inactivity_timeout == Some(Duration::ZERO)
        {
            Err(Failure::InvalidConfig)
        } else {
            Ok(())
        }
    }
}
/// Opaque persisted reference, never a password or key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialRef(pub uuid::Uuid);
pub trait SecretProvider: Send + Sync {
    fn password(&self, reference: &CredentialRef) -> Result<Zeroizing<String>, Failure>;
}
pub enum AuthMaterial {
    Password(Zeroizing<String>),
    PrivateKey(Arc<PrivateKey>),
    KeyboardInteractive(KeyboardAuth),
    Agent(AgentAuth),
}
impl AuthMaterial {
    pub fn from_provider(
        provider: &dyn SecretProvider,
        reference: &CredentialRef,
    ) -> Result<Self, Failure> {
        Ok(Self::Password(provider.password(reference)?))
    }
    fn redaction(&self) -> Zeroizing<Vec<u8>> {
        match self {
            Self::Password(p) => Zeroizing::new(p.as_bytes().to_vec()),
            Self::PrivateKey(_) | Self::KeyboardInteractive(_) | Self::Agent(_) => {
                Zeroizing::new(Vec::new())
            }
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Stage {
    Connecting,
    JumpConnecting(Endpoint),
    JumpAuthenticating(Endpoint),
    Authenticating,
    OpeningChannel,
    Environment,
    Pty,
    Shell,
    Active,
}
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Failure {
    #[error("invalid session configuration")]
    InvalidConfig,
    #[error("connection timed out")]
    Timeout,
    #[error("explicit proxy connection or negotiation failed")]
    Proxy,
    #[error("existing active session has a different transport route")]
    RouteConflict,
    #[error("jump channel setup failed")]
    JumpChannel,
    #[error("jump transport cleanup unconfirmed")]
    JumpCleanup,
    #[error("selected session does not match this manager, route or profile")]
    SessionMismatch,
    #[error("clone requires an active selected session")]
    CloneRequiresActive,
    #[error("explicit clone session limit reached")]
    CloneLimit,
    #[error("reconnect requires a terminal primary session")]
    ReconnectRequiresTerminal,
    #[error("host approval or key review must be resolved before a new connection")]
    ReconnectNeedsTrust,
    #[error("another primary session is already active")]
    ReconnectConflict,
    #[error("SSH keepalive response timeout")]
    KeepaliveTimeout,
    #[error("connection transport failed")]
    Transport,
    #[error("no common SSH algorithm under the selected policy")]
    AlgorithmMismatch,
    #[error("existing active session uses a different algorithm policy")]
    AlgorithmPolicyConflict,
    #[error("authentication rejected or failed")]
    Authentication,
    #[error("agent unavailable or refused secure session binding")]
    Agent,
    #[error("SSH inactivity timeout")]
    IdleTimeout,
    #[error("SSH forwarding cleanup unconfirmed; connection closed")]
    ForwardCleanup,
    #[error("server refused explicit session environment")]
    EnvironmentRejected,
    #[error("channel setup refused or failed")]
    Channel,
    #[error("host trust store unavailable")]
    Trust,
    #[error("terminal output consumer disconnected")]
    OutputConsumer,
    #[error("local log failure")]
    Log,
    #[error("command queue full")]
    QueueFull,
    #[error("session is closed")]
    Closed,
    #[error("secret unavailable")]
    SecretUnavailable,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionState {
    Stage(Stage),
    HostKeyApprovalRequired(TrustChallenge),
    HostKeyChanged {
        endpoint: Endpoint,
        previous: String,
        presented: String,
    },
    Failed(Failure),
    Cancelled,
    Closed,
}
impl SessionState {
    fn terminal(&self) -> bool {
        matches!(
            self,
            Self::HostKeyApprovalRequired(_)
                | Self::HostKeyChanged { .. }
                | Self::Failed(_)
                | Self::Cancelled
                | Self::Closed
        )
    }
}
#[derive(Debug)]
pub struct OutputChunk {
    pub sequence: u64,
    pub bytes: Arc<[u8]>,
}
/// Actual library-reported selected algorithms, never preference lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NegotiatedAlgorithms {
    pub kex: String,
    pub host_key: String,
    pub client_cipher: String,
    pub server_cipher: String,
    pub client_mac: String,
    pub server_mac: String,
    pub strict_kex: bool,
}
/// In-memory per-transport snapshot. Timing includes transport setup and initial KEX, not RTT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConnectionDiagnostic {
    pub endpoint: Endpoint,
    pub algorithms: NegotiatedAlgorithms,
    pub initial_setup_elapsed: Duration,
    pub kex_count: u64,
    /// Untrusted server text, sanitized and bounded, never stored in terminal logs.
    pub auth_banner: Option<String>,
}
type Diagnostics = Arc<Mutex<Vec<ConnectionDiagnostic>>>;
fn sanitize_banner(banner: &str) -> String {
    let mut text = String::new();
    for ch in banner.chars().take(4096) {
        // Prevent terminal escape/control codes and Unicode bidi overrides.
        if (ch.is_control() && ch != '\n' && ch != '\t')
            || matches!(ch,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')
        {
            continue;
        }
        if text.len() + ch.len_utf8() > 1024 {
            break;
        }
        text.push(ch);
    }
    text
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LogMode {
    Recording,
    Paused,
}
enum Command {
    SetLogMode(LogMode, tokio::sync::oneshot::Sender<Result<(), Failure>>),
    Input(Zeroizing<Vec<u8>>),
    Resize(u32, u32),
    StartForward(
        ForwardSpec,
        tokio::sync::oneshot::Sender<Result<ForwardInfo, ForwardError>>,
    ),
    StopForward(
        uuid::Uuid,
        tokio::sync::oneshot::Sender<Result<(), ForwardError>>,
    ),
    ListForwards(tokio::sync::oneshot::Sender<Vec<ForwardInfo>>),
    EditForward(
        uuid::Uuid,
        ForwardSpec,
        ForwardSpec,
        tokio::sync::oneshot::Sender<Result<ForwardInfo, ForwardError>>,
    ),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SessionOrigin {
    Primary,
    Clone { source_id: uuid::Uuid },
    Reconnect { previous_id: uuid::Uuid },
}
struct Shared {
    id: uuid::Uuid,
    owner: uuid::Uuid,
    key: SessionKey,
    profile_scope: Option<uuid::Uuid>,
    origin: SessionOrigin,
    state: watch::Receiver<SessionState>,
    commands: mpsc::Sender<Command>,
    cancel: CancellationToken,
    output: Mutex<Option<mpsc::Receiver<OutputChunk>>>,
    log: PathBuf,
    proxy: Option<crate::proxy::ProxyConfig>,
    jump_route: Vec<SessionKey>,
    diagnostics: Diagnostics,
    algorithm_policy: AlgorithmPolicy,
    log_mode: watch::Receiver<LogMode>,
    recent_recording: RecordingTail,
}
#[derive(Clone)]
pub struct SessionHandle {
    inner: Arc<Shared>,
}
impl SessionHandle {
    pub fn id(&self) -> uuid::Uuid {
        self.inner.id
    }
    pub fn profile_scope(&self) -> Option<uuid::Uuid> { self.inner.profile_scope }
    pub fn origin(&self) -> SessionOrigin {
        self.inner.origin.clone()
    }
    pub fn state(&self) -> SessionState {
        self.inner.state.borrow().clone()
    }
    pub fn states(&self) -> watch::Receiver<SessionState> {
        self.inner.state.clone()
    }
    pub fn log_mode(&self) -> LogMode {
        *self.inner.log_mode.borrow()
    }
    /// Acknowledged worker boundary, not immediate keypress; status stays observable.
    pub async fn set_log_mode(&self, mode: LogMode) -> Result<(), Failure> {
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(Failure::Closed);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(12),
            self.inner.commands.send(Command::SetLogMode(mode, tx)),
        )
        .await
        .map_err(|_| Failure::Timeout)?
        .map_err(|_| Failure::Closed)?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| Failure::Timeout)?
            .map_err(|_| Failure::Closed)?
    }
    pub fn algorithm_policy(&self) -> AlgorithmPolicy {
        self.inner.algorithm_policy
    }
    pub fn diagnostics(&self) -> Result<Vec<ConnectionDiagnostic>, Failure> {
        self.inner
            .diagnostics
            .lock()
            .map(|d| d.clone())
            .map_err(|_| Failure::Closed)
    }
    pub fn take_output(&self) -> Option<mpsc::Receiver<OutputChunk>> {
        self.inner.output.lock().ok()?.take()
    }
    pub fn recent_recording(&self)->Option<RecentRecording>{self.inner.recent_recording.snapshot()}
    pub fn discard_recent_recording(&self){self.inner.recent_recording.discard()}
    /// Legacy plain-file recorder path. Custom log factory returns an empty path, never a renderer-visible path.
    pub fn log_path(&self) -> &Path {
        &self.inner.log
    }
    pub fn input(&self, bytes: Vec<u8>) -> Result<(), Failure> {
        if bytes.is_empty() || bytes.len() > CHUNK {
            return Err(Failure::InvalidConfig);
        }
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(Failure::Closed);
        }
        self.inner
            .commands
            .try_send(Command::Input(Zeroizing::new(bytes)))
            .map_err(|e| {
                if matches!(e, mpsc::error::TrySendError::Full(_)) {
                    Failure::QueueFull
                } else {
                    Failure::Closed
                }
            })
    }
    pub fn resize(&self, cols: u32, rows: u32) -> Result<(), Failure> {
        if cols == 0 || rows == 0 || cols > 1000 || rows > 1000 {
            return Err(Failure::InvalidConfig);
        }
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(Failure::Closed);
        }
        self.inner
            .commands
            .try_send(Command::Resize(cols, rows))
            .map_err(|e| {
                if matches!(e, mpsc::error::TrySendError::Full(_)) {
                    Failure::QueueFull
                } else {
                    Failure::Closed
                }
            })
    }
    pub async fn start_forward(&self, spec: ForwardSpec) -> Result<ForwardInfo, ForwardError> {
        spec.validate()?;
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(ForwardError::Closed);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(12),
            self.inner.commands.send(Command::StartForward(spec, tx)),
        )
        .await
        .map_err(|_| ForwardError::Timeout)?
        .map_err(|_| ForwardError::Closed)?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| ForwardError::Timeout)?
            .map_err(|_| ForwardError::Closed)?
    }
    pub async fn stop_forward(&self, id: uuid::Uuid) -> Result<(), ForwardError> {
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(ForwardError::Closed);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(12),
            self.inner.commands.send(Command::StopForward(id, tx)),
        )
        .await
        .map_err(|_| ForwardError::Timeout)?
        .map_err(|_| ForwardError::Closed)?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| ForwardError::Timeout)?
            .map_err(|_| ForwardError::Closed)?
    }
    /// Explicit compare-and-edit. Successful replacement gets a new ID.
    pub async fn edit_forward(
        &self,
        id: uuid::Uuid,
        expected: ForwardSpec,
        replacement: ForwardSpec,
    ) -> Result<ForwardInfo, ForwardError> {
        replacement.validate()?;
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(ForwardError::Closed);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(12),
            self.inner
                .commands
                .send(Command::EditForward(id, expected, replacement, tx)),
        )
        .await
        .map_err(|_| ForwardError::Timeout)?
        .map_err(|_| ForwardError::Closed)?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| ForwardError::Timeout)?
            .map_err(|_| ForwardError::Closed)?
    }
    pub async fn forwards(&self) -> Result<Vec<ForwardInfo>, ForwardError> {
        if self.state() != SessionState::Stage(Stage::Active) {
            return Err(ForwardError::Closed);
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        tokio::time::timeout(
            Duration::from_secs(12),
            self.inner.commands.send(Command::ListForwards(tx)),
        )
        .await
        .map_err(|_| ForwardError::Timeout)?
        .map_err(|_| ForwardError::Closed)?;
        tokio::time::timeout(Duration::from_secs(12), rx)
            .await
            .map_err(|_| ForwardError::Timeout)?
            .map_err(|_| ForwardError::Closed)
    }
    pub fn disconnect(&self) {
        self.inner.cancel.cancel()
    }
}
pub enum OpenResult {
    New(SessionHandle),
    Existing(SessionHandle),
}
impl OpenResult {
    pub fn handle(self) -> SessionHandle {
        match self {
            Self::New(h) | Self::Existing(h) => h,
        }
    }
}
enum OpenIntent {
    Primary(Option<uuid::Uuid>),
    Clone(SessionHandle),
    Reconnect(SessionHandle),
}
pub struct SessionManager {
    owner: uuid::Uuid,
    trust: TrustStore,
    log_dir: PathBuf,
    log_factory: Option<Arc<dyn LogFactory>>,
    sessions: Mutex<HashMap<(SessionKey,Option<uuid::Uuid>), SessionHandle>>,
    clones: Mutex<HashMap<uuid::Uuid, SessionHandle>>,
    #[cfg(test)]
    fixture_remote: bool,
}
impl SessionManager {
    pub fn new(trust: TrustStore, log_dir: impl Into<PathBuf>) -> Result<Self, Failure> {
        let log_dir = log_dir.into();
        std::fs::create_dir_all(&log_dir).map_err(|_| Failure::Log)?;
        Ok(Self {
            owner: uuid::Uuid::new_v4(),
            trust,
            log_dir,
            log_factory:None,
            sessions: Mutex::new(HashMap::new()),
            clones: Mutex::new(HashMap::new()),
            #[cfg(test)]
            fixture_remote: false,
        })
    }
    /// Custom host-owned recording sink; no fallback and no path consumed by the logger.
    pub fn with_log_factory(trust:TrustStore,factory:Arc<dyn LogFactory>)->Self{
        Self{owner:uuid::Uuid::new_v4(),trust,log_dir:PathBuf::new(),log_factory:Some(factory),sessions:Mutex::new(HashMap::new()),clones:Mutex::new(HashMap::new()),#[cfg(test)]fixture_remote:false}
    }
    #[cfg(test)]
    pub(crate) fn new_fixture_remote(
        trust: TrustStore,
        log_dir: impl Into<PathBuf>,
    ) -> Result<Self, Failure> {
        let mut m = Self::new(trust, log_dir)?;
        m.fixture_remote = true;
        Ok(m)
    }
    pub fn open(&self, cfg: SessionConfig, auth: AuthMaterial) -> Result<OpenResult, Failure> {
        self.open_via_jumps(cfg, auth, Vec::new())
    }
    pub fn open_via_jumps(
        &self,
        cfg: SessionConfig,
        auth: AuthMaterial,
        hops: Vec<JumpHop>,
    ) -> Result<OpenResult, Failure> {
        self.open_via_jumps_with_policy(cfg, auth, hops, AlgorithmPolicy::Modern)
    }
    /// Explicit selected policy, applied to this transport and every selected hop.
    /// A different policy never silently reuses an existing primary.
    pub fn open_with_policy(
        &self,
        cfg: SessionConfig,
        auth: AuthMaterial,
        policy: AlgorithmPolicy,
    ) -> Result<OpenResult, Failure> {
        self.open_via_jumps_with_policy(cfg, auth, Vec::new(), policy)
    }
    /// Native caller must validate saved profile identity before assigning scope.
    /// None retains historical unsaved endpoint identity.
    pub fn open_with_profile_scope(&self,cfg:SessionConfig,auth:AuthMaterial,policy:AlgorithmPolicy,scope:Option<uuid::Uuid>)->Result<OpenResult,Failure>{
        self.open_intent(cfg,auth,Vec::new(),OpenIntent::Primary(scope),policy)
    }
    pub fn open_via_jumps_with_policy(
        &self,
        cfg: SessionConfig,
        auth: AuthMaterial,
        hops: Vec<JumpHop>,
        policy: AlgorithmPolicy,
    ) -> Result<OpenResult, Failure> {
        self.open_intent(cfg, auth, hops, OpenIntent::Primary(None), policy)
    }
    /// Explicit independent tab transport with fresh caller-provided auth. Same
    /// selected endpoint/user/route only; no process or output replay.
    pub fn clone_session(
        &self,
        source: &SessionHandle,
        cfg: SessionConfig,
        auth: AuthMaterial,
    ) -> Result<OpenResult, Failure> {
        self.open_intent(
            cfg,
            auth,
            Vec::new(),
            OpenIntent::Clone(source.clone()),
            source.algorithm_policy(),
        )
    }
    /// Explicit manual retry after primary closure; fresh credentials required.
    /// No background retry, no silent credential reuse, no trust bypass.
    pub fn reconnect(
        &self,
        previous: &SessionHandle,
        cfg: SessionConfig,
        auth: AuthMaterial,
    ) -> Result<OpenResult, Failure> {
        self.open_intent(
            cfg,
            auth,
            Vec::new(),
            OpenIntent::Reconnect(previous.clone()),
            previous.algorithm_policy(),
        )
    }
    fn open_intent(
        &self,
        cfg: SessionConfig,
        auth: AuthMaterial,
        hops: Vec<JumpHop>,
        intent: OpenIntent,
        policy: AlgorithmPolicy,
    ) -> Result<OpenResult, Failure> {
        cfg.validate()?;
        #[cfg(test)]
        if self.fixture_remote
            && (!hops.is_empty()
                || cfg.proxy.is_some()
                || !cfg
                    .key
                    .endpoint
                    .host()
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback()))
        {
            return Err(Failure::InvalidConfig);
        }
        if !hops.is_empty() {
            if hops.len() > 3
                || cfg.proxy.is_some()
                || !cfg
                    .key
                    .endpoint
                    .host()
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
            {
                return Err(Failure::InvalidConfig);
            }
            for (i, hop) in hops.iter().enumerate() {
                if !hop
                    .key
                    .endpoint
                    .host()
                    .parse::<IpAddr>()
                    .is_ok_and(|ip| ip.is_loopback())
                    || hop.key.endpoint == cfg.key.endpoint
                    || hops[..i].iter().any(|h| h.key.endpoint == hop.key.endpoint)
                    || hop.key.username.is_empty()
                    || hop.key.username.len() > 256
                    || hop.key.username.chars().any(char::is_control)
                    || hop.password.is_empty()
                    || hop.password.len() > 4096
                {
                    return Err(Failure::InvalidConfig);
                }
            }
        }
        let jump_route: Vec<_> = hops.iter().map(|h| h.key.clone()).collect();
        let runtime = tokio::runtime::Handle::try_current().map_err(|_| Failure::InvalidConfig)?;
        if matches!(&auth,AuthMaterial::Password(p) if p.is_empty()||p.len()>4096) {
            return Err(Failure::InvalidConfig);
        }
        let mut sessions = self.sessions.lock().map_err(|_| Failure::Closed)?;
        let mut clones = self.clones.lock().map_err(|_| Failure::Closed)?;
        sessions.retain(|_, h| !h.state().terminal());
        clones.retain(|_, h| !h.state().terminal());
        let profile_scope=match &intent {OpenIntent::Primary(scope)=>*scope,OpenIntent::Clone(h)|OpenIntent::Reconnect(h)=>h.inner.profile_scope};
        let registry_key=(cfg.key.clone(),profile_scope);
        let origin = match intent {
            OpenIntent::Primary(_) => {
                if let Some(h) = sessions.get(&registry_key) {
                    if h.inner.proxy != cfg.proxy || h.inner.jump_route != jump_route {
                        return Err(Failure::RouteConflict);
                    }
                    if h.inner.algorithm_policy != policy {
                        return Err(Failure::AlgorithmPolicyConflict);
                    }
                    return Ok(OpenResult::Existing(h.clone()));
                }
                SessionOrigin::Primary
            }
            OpenIntent::Clone(source) => {
                if source.inner.owner != self.owner
                    || source.inner.key != cfg.key
                    || source.inner.proxy != cfg.proxy
                    || !source.inner.jump_route.is_empty()
                    || cfg.trust_once.is_some()
                {
                    return Err(Failure::SessionMismatch);
                }
                if source.state() != SessionState::Stage(Stage::Active) {
                    return Err(Failure::CloneRequiresActive);
                }
                if !sessions
                    .get(&registry_key)
                    .is_some_and(|h| h.id() == source.id())
                    && !clones.contains_key(&source.id())
                {
                    return Err(Failure::SessionMismatch);
                }
                if clones.len() >= 16 {
                    return Err(Failure::CloneLimit);
                }
                SessionOrigin::Clone {
                    source_id: source.id(),
                }
            }
            OpenIntent::Reconnect(previous) => {
                if previous.inner.owner != self.owner
                    || previous.inner.key != cfg.key
                    || previous.inner.proxy != cfg.proxy
                    || !previous.inner.jump_route.is_empty()
                    || cfg.trust_once.is_some()
                    || matches!(previous.inner.origin, SessionOrigin::Clone { .. })
                {
                    return Err(Failure::SessionMismatch);
                }
                match previous.state() {
                    SessionState::HostKeyApprovalRequired(_)
                    | SessionState::HostKeyChanged { .. }
                    | SessionState::Failed(Failure::Trust) => {
                        return Err(Failure::ReconnectNeedsTrust)
                    }
                    SessionState::Closed | SessionState::Cancelled | SessionState::Failed(_) => {}
                    _ => return Err(Failure::ReconnectRequiresTerminal),
                }
                if sessions.contains_key(&registry_key) {
                    return Err(Failure::ReconnectConflict);
                }
                SessionOrigin::Reconnect {
                    previous_id: previous.id(),
                }
            }
        };
        let id = uuid::Uuid::new_v4();
        let (log,logger)=if let Some(factory)=self.log_factory.as_ref(){
            (PathBuf::new(),RedactingLog::custom(factory.create(id).map_err(|_|Failure::Log)?,auth.redaction()).map_err(|_|Failure::Log)?)
        }else{let p=self.log_dir.join(format!("{id}.log"));let logger=RedactingLog::create(&p,auth.redaction()).map_err(|_|Failure::Log)?;(p,logger)};
        let recent_recording=logger.recording_tail();
        let (state_tx, state) = watch::channel(SessionState::Stage(Stage::Connecting));
        let (command_tx, command_rx) = mpsc::channel(QUEUE_CAPACITY);
        let (out_tx, out_rx) = mpsc::channel(QUEUE_CAPACITY);
        let cancel = CancellationToken::new();
        let diagnostics = Arc::new(Mutex::new(Vec::with_capacity(4)));
        let (log_mode_tx, log_mode_rx) = watch::channel(LogMode::Recording);
        let handle = SessionHandle {
            inner: Arc::new(Shared {
                id,
                owner: self.owner,
                key: cfg.key.clone(),
                profile_scope,
                origin: origin.clone(),
                state,
                commands: command_tx,
                cancel: cancel.clone(),
                output: Mutex::new(Some(out_rx)),
                log,
                proxy: cfg.proxy.clone(),
                jump_route,
                diagnostics: diagnostics.clone(),
                algorithm_policy: policy,
                log_mode: log_mode_rx,
                recent_recording,
            }),
        };
        if matches!(origin, SessionOrigin::Clone { .. }) {
            clones.insert(id, handle.clone());
        } else {
            sessions.insert(registry_key, handle.clone());
        }
        let trust = self.trust.clone();
        #[cfg(test)]
        let fixture_remote = self.fixture_remote;
        runtime.spawn(async move {
            run(
                cfg,
                auth,
                hops,
                trust,
                logger,
                ActorIo {
                    state: state_tx,
                    commands: command_rx,
                    out: out_tx,
                    cancel,
                    diagnostics,
                    algorithm_policy: policy,
                    log_mode: log_mode_tx,
                    #[cfg(test)]
                    fixture_remote,
                },
            )
            .await;
        });
        Ok(OpenResult::New(handle))
    }
}
impl Drop for SessionManager {
    fn drop(&mut self) {
        if let Ok(map) = self.sessions.lock() {
            for h in map.values() {
                h.disconnect();
            }
        }
        if let Ok(map) = self.clones.lock() {
            for h in map.values() {
                h.disconnect();
            }
        }
    }
}
struct Handler {
    trust: TrustStore,
    endpoint: Endpoint,
    decision: Arc<Mutex<Option<TrustDecision>>>,
    trust_once: Option<TrustChallenge>,
    accepted_once: Option<russh::keys::PublicKey>,
    diagnostics: Diagnostics,
    started: Instant,
    #[cfg(test)]
    remote: RemoteRoutes,
}
impl client::Handler for Handler {
    type Error = russh::Error;
    async fn kex_done(
        &mut self,
        _: Option<&[u8]>,
        names: &russh::Names,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        // The shared-secret argument is deliberately ignored, not copied or logged.
        let algorithms = NegotiatedAlgorithms {
            kex: names.kex.as_ref().to_owned(),
            host_key: names.key.to_string(),
            client_cipher: names.client_cipher.as_ref().to_owned(),
            server_cipher: names.server_cipher.as_ref().to_owned(),
            client_mac: names.client_mac.as_ref().to_owned(),
            server_mac: names.server_mac.as_ref().to_owned(),
            strict_kex: names.strict_kex(),
        };
        if let Ok(mut data) = self.diagnostics.lock() {
            if let Some(previous) = data.iter_mut().find(|d| d.endpoint == self.endpoint) {
                previous.algorithms = algorithms;
                previous.kex_count = previous.kex_count.saturating_add(1);
            } else if data.len() < 4 {
                data.push(ConnectionDiagnostic {
                    endpoint: self.endpoint.clone(),
                    algorithms,
                    initial_setup_elapsed: self.started.elapsed(),
                    kex_count: 1,
                    auth_banner: None,
                });
            }
        }
        Ok(())
    }
    async fn auth_banner(
        &mut self,
        banner: &str,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        if let Ok(mut data) = self.diagnostics.lock() {
            if let Some(d) = data.iter_mut().find(|d| d.endpoint == self.endpoint) {
                d.auth_banner = Some(sanitize_banner(banner))
            }
        }
        Ok(())
    }
    async fn check_server_key(
        &mut self,
        key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let decision = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => {
                if let Some(accepted) = &self.accepted_once {
                    if accepted == key {
                        TrustDecision::Known
                    } else {
                        TrustDecision::Blocked
                    }
                } else if let Some(challenge) = self.trust_once.take() {
                    match self.trust.consume_once(&challenge, key) {
                        Ok(()) => {
                            self.accepted_once = Some(key.clone());
                            TrustDecision::Known
                        }
                        Err(_) => TrustDecision::Blocked,
                    }
                } else {
                    self.trust
                        .inspect(&self.endpoint, key)
                        .unwrap_or(TrustDecision::Blocked)
                }
            }
            _ => TrustDecision::Blocked,
        };
        let ok = decision == TrustDecision::Known;
        if let Ok(mut state) = self.decision.lock() {
            *state = Some(decision)
        } else {
            return Ok(false);
        }
        Ok(ok)
    }
    #[cfg(not(test))]
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: &str,
        _: u32,
        _: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        reply
            .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
            .await;
        Ok(())
    }
    #[cfg(test)]
    async fn server_channel_open_forwarded_tcpip(
        &mut self,
        channel: russh::Channel<client::Msg>,
        address: &str,
        port: u32,
        origin: &str,
        _: u32,
        reply: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        self.remote
            .incoming(channel, address, port, origin, reply)
            .await;
        Ok(())
    }
    async fn server_channel_open_forwarded_streamlocal(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: &str,
        _: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn server_channel_open_agent_forward(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn server_channel_open_session(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn server_channel_open_direct_tcpip(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: &str,
        _: u32,
        _: &str,
        _: u32,
        _: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn server_channel_open_direct_streamlocal(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: &str,
        _: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
    async fn server_channel_open_x11(
        &mut self,
        _: russh::Channel<client::Msg>,
        _: &str,
        _: u32,
        _: client::ChannelOpenHandle,
        _: &mut client::Session,
    ) -> Result<(), Self::Error> {
        Ok(())
    }
}
fn transport_state(
    decision: &Arc<Mutex<Option<TrustDecision>>>,
    endpoint: &Endpoint,
) -> SessionState {
    match decision.lock().ok().and_then(|x| x.clone()) {
        Some(TrustDecision::Unknown(c)) => SessionState::HostKeyApprovalRequired(c),
        Some(TrustDecision::Changed {
            previous,
            presented,
        }) => SessionState::HostKeyChanged {
            endpoint: endpoint.clone(),
            previous,
            presented,
        },
        Some(TrustDecision::Blocked) => SessionState::Failed(Failure::Trust),
        _ => SessionState::Failed(Failure::Transport),
    }
}
fn handshake_state(
    error: russh::Error,
    decision: &Arc<Mutex<Option<TrustDecision>>>,
    endpoint: &Endpoint,
) -> SessionState {
    if matches!(error, russh::Error::NoCommonAlgo { .. }) {
        // Do not surface untrusted peer-supplied algorithm names in logs.
        return SessionState::Failed(Failure::AlgorithmMismatch);
    }
    transport_state(decision, endpoint)
}
fn modern_ssh_config(cfg: &SessionConfig, policy: AlgorithmPolicy) -> client::Config {
    let mut conf = client::Config {
        keepalive_interval: cfg.keepalive,
        inactivity_timeout: cfg.inactivity_timeout,
        ..Default::default()
    };
    // The library default includes legacy RSA/SHA-1 host-signature fallback.
    // Keep the vetted safe KEX/MAC defaults but remove this specific fallback.
    conf.preferred
        .key
        .to_mut()
        .retain(|alg| !matches!(alg, russh::keys::Algorithm::Rsa { hash: None }));
    if policy != AlgorithmPolicy::Modern {
        // Keep the strict-KEX and extension signalling entries; do not replace
        // with a list that inadvertently suppresses strict negotiation.
        conf.preferred.kex.to_mut().retain(|alg| {
            matches!(
                *alg,
                russh::kex::CURVE25519
                    | russh::kex::CURVE25519_PRE_RFC_8731
                    | russh::kex::EXTENSION_SUPPORT_AS_CLIENT
                    | russh::kex::EXTENSION_SUPPORT_AS_SERVER
                    | russh::kex::EXTENSION_OPENSSH_STRICT_KEX_AS_CLIENT
                    | russh::kex::EXTENSION_OPENSSH_STRICT_KEX_AS_SERVER
            )
        });
        conf.preferred
            .key
            .to_mut()
            .retain(|alg| *alg == russh::keys::Algorithm::Ed25519);
        conf.preferred.cipher.to_mut().retain(|alg| match policy {
            AlgorithmPolicy::Curve25519Ed25519Aead => matches!(
                *alg,
                russh::cipher::CHACHA20_POLY1305 | russh::cipher::AES_256_GCM
            ),
            AlgorithmPolicy::Curve25519Ed25519CtrSha2 => matches!(
                *alg,
                russh::cipher::AES_256_CTR
                    | russh::cipher::AES_192_CTR
                    | russh::cipher::AES_128_CTR
            ),
            AlgorithmPolicy::Modern => true,
        });
        // Default MAC order contains SHA2 only; AEAD integrity is inherent.
    }
    conf
}
enum LogEvent {
    Data(Arc<[u8]>),
    Secret(Zeroizing<Vec<u8>>),
    Mode(LogMode, tokio::sync::oneshot::Sender<Result<(), Failure>>),
}
struct ActorIo {
    state: watch::Sender<SessionState>,
    commands: mpsc::Receiver<Command>,
    out: mpsc::Sender<OutputChunk>,
    cancel: CancellationToken,
    diagnostics: Diagnostics,
    algorithm_policy: AlgorithmPolicy,
    log_mode: watch::Sender<LogMode>,
    #[cfg(test)]
    fixture_remote: bool,
}
async fn run(
    cfg: SessionConfig,
    auth: AuthMaterial,
    hops: Vec<JumpHop>,
    trust: TrustStore,
    mut log: RedactingLog,
    io: ActorIo,
) {
    let state = io.state.clone();
    let cancel = io.cancel.clone();
    let (log_tx, mut log_rx) = mpsc::channel::<LogEvent>(LOG_QUEUE_CAPACITY);
    let writer = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        while let Some(event) = log_rx.blocking_recv() {
            match event {
                LogEvent::Data(bytes) => log.output(&bytes)?,
                LogEvent::Secret(secret) => log.add_secret(secret)?,
                LogEvent::Mode(mode, reply) => {
                    let r = log.set_paused(mode == LogMode::Paused);
                    let _ = reply.send(r.as_ref().map(|_| ()).map_err(|_| Failure::Log));
                    r?;
                }
            }
        }
        log.finish()
    });
    let decision = Arc::new(Mutex::new(None));
    #[cfg(test)]
    let remote = RemoteRoutes::fixture(io.fixture_remote);
    let mut handler = Handler {
        trust: trust.clone(),
        endpoint: cfg.key.endpoint.clone(),
        decision: decision.clone(),
        trust_once: cfg.trust_once.clone(),
        accepted_once: None,
        diagnostics: io.diagnostics.clone(),
        started: Instant::now(),
        #[cfg(test)]
        remote: remote.clone(),
    };
    let conf = Arc::new(modern_ssh_config(&cfg, io.algorithm_policy));
    let mut parents: Vec<client::Handle<Handler>> = Vec::with_capacity(hops.len());
    let mut bridges = Vec::with_capacity(hops.len());
    let connect = async {
        for hop in hops {
            state.send_replace(SessionState::Stage(Stage::JumpConnecting(
                hop.key.endpoint.clone(),
            )));
            let hop_decision = Arc::new(Mutex::new(None));
            let hop_handler = Handler {
                trust: trust.clone(),
                endpoint: hop.key.endpoint.clone(),
                decision: hop_decision.clone(),
                trust_once: None,
                accepted_once: None,
                diagnostics: io.diagnostics.clone(),
                started: Instant::now(),
                #[cfg(test)]
                remote: RemoteRoutes::default(),
            };
            let result = if let Some(parent) = parents.last() {
                let channel = parent
                    .channel_open_direct_tcpip(
                        hop.key.endpoint.host(),
                        u32::from(hop.key.endpoint.port()),
                        "127.0.0.1",
                        0,
                    )
                    .await
                    .map_err(|_| SessionState::Failed(Failure::JumpChannel))?;
                client::connect_stream(
                    conf.clone(),
                    jump_bridge(channel, &mut bridges),
                    hop_handler,
                )
                .await
            } else {
                client::connect(
                    conf.clone(),
                    (hop.key.endpoint.host(), hop.key.endpoint.port()),
                    hop_handler,
                )
                .await
            };
            let handle =
                result.map_err(|e| handshake_state(e, &hop_decision, &hop.key.endpoint))?;
            parents.push(handle);
            state.send_replace(SessionState::Stage(Stage::JumpAuthenticating(
                hop.key.endpoint.clone(),
            )));
            let authenticated = parents
                .last_mut()
                .expect("just pushed")
                .authenticate_password(&hop.key.username, hop.password.as_str())
                .await
                .map_err(|_| SessionState::Failed(Failure::Authentication))?;
            if !authenticated.success() {
                return Err(SessionState::Failed(Failure::Authentication));
            }
        }
        if !parents.is_empty() {
            state.send_replace(SessionState::Stage(Stage::Connecting));
        }
        handler.started = Instant::now();
        let result = if let Some(parent) = parents.last() {
            let channel = parent
                .channel_open_direct_tcpip(
                    cfg.key.endpoint.host(),
                    u32::from(cfg.key.endpoint.port()),
                    "127.0.0.1",
                    0,
                )
                .await
                .map_err(|_| SessionState::Failed(Failure::JumpChannel))?;
            client::connect_stream(conf, jump_bridge(channel, &mut bridges), handler).await
        } else if let Some(proxy) = &cfg.proxy {
            let stream = proxy
                .connect(&cfg.key.endpoint)
                .await
                .map_err(SessionState::Failed)?;
            client::connect_stream(conf, stream, handler).await
        } else {
            client::connect(
                conf,
                (cfg.key.endpoint.host(), cfg.key.endpoint.port()),
                handler,
            )
            .await
        };
        result.map_err(|e| handshake_state(e, &decision, &cfg.key.endpoint))
    };
    let mut result = tokio::select! {
     biased;
     _=cancel.cancelled()=>SessionState::Cancelled,
     r=tokio::time::timeout(cfg.connect_timeout,connect)=>{
       match r{Err(_)=>SessionState::Failed(Failure::Timeout),Ok(Err(failure))=>failure,
         Ok(Ok(mut connection))=>{
           let mut result=connected(&cfg,auth,&mut connection,&log_tx,io,#[cfg(test)] remote).await;
           let mut ended=false;
           if result==SessionState::Failed(Failure::Transport){
             match tokio::time::timeout(Duration::from_millis(500),&mut connection).await{
               Ok(Err(russh::Error::InactivityTimeout))=>{result=SessionState::Failed(Failure::IdleTimeout);ended=true},
               Ok(Err(russh::Error::KeepaliveTimeout))=>{result=SessionState::Failed(Failure::KeepaliveTimeout);ended=true},
               Ok(_)=>{ended=true},
               Err(_)=>{}
             }
           }
           if !ended { let _=tokio::time::timeout(Duration::from_secs(2),connection.disconnect(Disconnect::ByApplication,"session closed","en")).await; }
           result
         }}
     }
    };
    for task in bridges {
        task.abort();
        let _ = task.await;
    }
    // Tear down from destination outwards; joined parent transports prove local termination.
    while let Some(mut parent) = parents.pop() {
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            parent.disconnect(Disconnect::ByApplication, "jump session closed", "en"),
        )
        .await;
        if tokio::time::timeout(Duration::from_secs(2), &mut parent)
            .await
            .is_err()
        {
            result = SessionState::Failed(Failure::JumpCleanup)
        }
    }
    drop(log_tx);
    if !matches!(writer.await, Ok(Ok(()))) {
        result = SessionState::Failed(Failure::Log)
    }
    state.send_replace(result);
}
async fn connected(
    cfg: &SessionConfig,
    auth: AuthMaterial,
    connection: &mut client::Handle<Handler>,
    log: &mpsc::Sender<LogEvent>,
    io: ActorIo,
    #[cfg(test)] remote: RemoteRoutes,
) -> SessionState {
    let ActorIo {
        state,
        mut commands,
        out,
        cancel,
        diagnostics: _,
        algorithm_policy: _,
        log_mode,
        #[cfg(test)]
            fixture_remote: _,
    } = io;
    state.send_replace(SessionState::Stage(Stage::Authenticating));
    let authenticate = async {
        match auth {
            AuthMaterial::Password(p) => connection
                .authenticate_password(&cfg.key.username, p.as_str())
                .await
                .map(|r| r.success())
                .map_err(|_| Failure::Authentication),
            AuthMaterial::PrivateKey(k) => {
                let hash = if matches!(k.algorithm(), russh::keys::Algorithm::Rsa { .. }) {
                    // No silent ssh-rsa/SHA-1 fallback if the server cannot negotiate RSA SHA-2.
                    Some(
                        connection
                            .best_supported_rsa_hash()
                            .await
                            .map_err(|_| Failure::Authentication)?
                            .flatten()
                            .ok_or(Failure::Authentication)?,
                    )
                } else {
                    None
                };
                connection
                    .authenticate_publickey(&cfg.key.username, PrivateKeyWithHashAlg::new(k, hash))
                    .await
                    .map(|r| r.success())
                    .map_err(|_| Failure::Authentication)
            }
            AuthMaterial::KeyboardInteractive(k) => {
                authenticate_keyboard(connection, &cfg.key.username, k, log).await
            }
            AuthMaterial::Agent(agent) => {
                authenticate_agent(connection, &cfg.key.username, agent).await
            }
        }
    };
    let auth = tokio::select! {biased;_=cancel.cancelled()=>return SessionState::Cancelled,r=tokio::time::timeout(cfg.connect_timeout,authenticate)=>r};
    match auth {
        Ok(Ok(true)) => {}
        Err(_) => return SessionState::Failed(Failure::Timeout),
        Ok(Err(failure)) => return SessionState::Failed(failure),
        _ => return SessionState::Failed(Failure::Authentication),
    }
    state.send_replace(SessionState::Stage(Stage::OpeningChannel));
    let mut channel = match tokio::select! {biased;_=cancel.cancelled()=>return SessionState::Cancelled,r=tokio::time::timeout(cfg.connect_timeout,connection.channel_open_session())=>r}
    {
        Ok(Ok(c)) => c,
        Err(_) => return SessionState::Failed(Failure::Timeout),
        _ => return SessionState::Failed(Failure::Channel),
    };
    let mut early_env = Vec::new();
    if !cfg.environment.is_empty() {
        state.send_replace(SessionState::Stage(Stage::Environment));
        for (name, value) in &cfg.environment {
            let request = async {
                channel
                    .set_env(true, name.clone(), value.clone())
                    .await
                    .map_err(|_| Failure::EnvironmentRejected)?;
                wait_reply(&mut channel).await
            };
            match tokio::select! {biased;_=cancel.cancelled()=>return SessionState::Cancelled,r=tokio::time::timeout(cfg.connect_timeout,request)=>r}
            {
                Ok(Ok(bytes)) if early_env.len() + bytes.len() <= CHUNK * QUEUE_CAPACITY => {
                    early_env.extend(bytes)
                }
                Err(_) => return SessionState::Failed(Failure::Timeout),
                _ => return SessionState::Failed(Failure::EnvironmentRejected),
            }
        }
    }
    state.send_replace(SessionState::Stage(Stage::Pty));
    let pty = async {
        channel
            .request_pty(true, &cfg.term, cfg.cols, cfg.rows, 0, 0, &[])
            .await
            .map_err(|_| Failure::Channel)?;
        wait_reply(&mut channel).await
    };
    let mut early = match tokio::select! {biased;_=cancel.cancelled()=>return SessionState::Cancelled,r=tokio::time::timeout(cfg.connect_timeout,pty)=>r}
    {
        Ok(Ok(bytes)) if early_env.len() + bytes.len() <= CHUNK * QUEUE_CAPACITY => {
            early_env.extend(bytes);
            early_env
        }
        Err(_) => return SessionState::Failed(Failure::Timeout),
        _ => return SessionState::Failed(Failure::Channel),
    };
    state.send_replace(SessionState::Stage(Stage::Shell));
    let shell = async {
        channel
            .request_shell(true)
            .await
            .map_err(|_| Failure::Channel)?;
        wait_reply(&mut channel).await
    };
    match tokio::select! {biased;_=cancel.cancelled()=>return SessionState::Cancelled,r=tokio::time::timeout(cfg.connect_timeout,shell)=>r}
    {
        Ok(Ok(bytes)) => {
            if early.len() + bytes.len() > CHUNK * QUEUE_CAPACITY {
                return SessionState::Failed(Failure::Channel);
            }
            early.extend(bytes)
        }
        Err(_) => return SessionState::Failed(Failure::Timeout),
        _ => return SessionState::Failed(Failure::Channel),
    }
    state.send_replace(SessionState::Stage(Stage::Active));
    #[cfg(not(test))]
    let (mut registry, mut relays) = ForwardRegistry::new(cancel.clone());
    #[cfg(test)]
    let (mut registry, mut relays) = ForwardRegistry::new(remote, cancel.clone());
    let mut sequence = 0u64;
    let result=async{
     if let Err(end)=forward(&early,&mut sequence,log,&out,&cancel).await{return end}
     loop {
      tokio::select! {
       _=cancel.cancelled()=>return SessionState::Closed,
       request=relays.recv()=>{
         if let Some(r)=request{registry.open_relay(connection,r).await}
       }
       command=commands.recv()=>{
        let Some(command)=command else{return SessionState::Closed};
        match command {
         Command::SetLogMode(mode,reply)=>{
           if reply.is_closed(){continue}
           let (ack_tx,ack_rx)=tokio::sync::oneshot::channel();
           let send=tokio::select!{biased;_=cancel.cancelled()=>return SessionState::Closed,r=tokio::time::timeout(Duration::from_secs(5),log.send(LogEvent::Mode(mode,ack_tx)))=>r};
           if !matches!(send,Ok(Ok(()))){let _=reply.send(Err(Failure::Log));return SessionState::Failed(Failure::Log)}
           match tokio::select!{biased;_=cancel.cancelled()=>return SessionState::Closed,r=tokio::time::timeout(Duration::from_secs(5),ack_rx)=>r}{
             Ok(Ok(Ok(())))=>{log_mode.send_replace(mode);let _=reply.send(Ok(()));}
             _=>{let _=reply.send(Err(Failure::Log));return SessionState::Failed(Failure::Log)}
           }
         }
         Command::StartForward(spec,reply)=>{
           if reply.is_closed(){continue}
           let result=registry.start(connection,spec).await;
           let id=result.as_ref().ok().map(|f|f.id);
           let fatal=result.as_ref().err().is_some_and(ForwardError::fatal);
           if reply.send(result).is_err(){if let Some(id)=id{if registry.stop(connection,id).await.is_err(){return SessionState::Failed(Failure::ForwardCleanup)}}}
           if fatal{return SessionState::Failed(Failure::ForwardCleanup)}
         }
         Command::StopForward(id,reply)=>{
           let result=registry.stop(connection,id).await;
           let fatal=result.as_ref().err().is_some_and(ForwardError::fatal);
           let _=reply.send(result);
           if fatal{return SessionState::Failed(Failure::ForwardCleanup)}
         }
         Command::ListForwards(reply)=>{let _=reply.send(registry.list());}
         Command::EditForward(id,expected,replacement,reply)=>{
           if reply.is_closed(){continue}
           let result=registry.edit(connection,id,expected,replacement).await;
           let staged=result.as_ref().ok().map(|f|f.id).filter(|new|*new!=id);
           let fatal=result.as_ref().err().is_some_and(ForwardError::fatal);
           if reply.send(result).is_err(){if let Some(new)=staged{if registry.stop(connection,new).await.is_err(){return SessionState::Failed(Failure::ForwardCleanup)}}}
           if fatal{return SessionState::Failed(Failure::ForwardCleanup)}
         }
         Command::Input(bytes)=>{
           if tokio::select!{biased;_=cancel.cancelled()=>return SessionState::Closed,r=channel.data(&bytes[..])=>r}.is_err(){return SessionState::Failed(Failure::Transport)}
         }
         Command::Resize(cols,rows)=>{
           if tokio::select!{biased;_=cancel.cancelled()=>return SessionState::Closed,r=channel.window_change(cols,rows,0,0)=>r}.is_err(){return SessionState::Failed(Failure::Transport)}
         }
        }
       }
       msg=channel.wait()=>{
        let data=match msg{
         Some(ChannelMsg::Data{data})|Some(ChannelMsg::ExtendedData{data,..})=>data,
         Some(ChannelMsg::Close)|Some(ChannelMsg::Eof)=>return SessionState::Closed,
         None=>return SessionState::Failed(Failure::Transport),
         _=>continue
        };
        if let Err(end)=forward(&data,&mut sequence,log,&out,&cancel).await{return end}
       }
      }
     }
    }.await;
    if registry.shutdown(connection).await.is_err() {
        return SessionState::Failed(Failure::ForwardCleanup);
    }
    result
}
async fn authenticate_keyboard(
    connection: &mut client::Handle<Handler>,
    user: &str,
    k: KeyboardAuth,
    log: &mpsc::Sender<LogEvent>,
) -> Result<bool, Failure> {
    use client::KeyboardInteractiveAuthResponse as R;
    let mut response = connection
        .authenticate_keyboard_interactive_start(user, None::<String>)
        .await
        .map_err(|_| Failure::Authentication)?;
    let mut bytes = 0usize;
    for round in 1..=MAX_AUTH_ROUNDS {
        match response {
            R::Success => return Ok(true),
            R::Failure { .. } => return Ok(false),
            R::InfoRequest {
                name,
                instructions,
                prompts,
            } => {
                if name.len() > 4096
                    || instructions.len() > 4096
                    || prompts.len() > MAX_PROMPTS_PER_ROUND
                    || prompts.iter().any(|p| p.prompt.len() > 4096)
                {
                    return Err(Failure::Authentication);
                }
                let count = prompts.len();
                let prompts = prompts
                    .into_iter()
                    .map(|p| AuthPrompt {
                        text: p.prompt,
                        echo: p.echo,
                    })
                    .collect();
                let (tx, rx) = tokio::sync::oneshot::channel();
                k.prompts
                    .send(PromptRequest {
                        name,
                        instructions,
                        prompts,
                        round,
                        response: tx,
                    })
                    .await
                    .map_err(|_| Failure::Authentication)?;
                let mut answers = rx.await.map_err(|_| Failure::Authentication)?;
                if answers.len() != count {
                    return Err(Failure::Authentication);
                }
                for answer in &answers {
                    bytes = bytes
                        .checked_add(answer.len())
                        .ok_or(Failure::Authentication)?;
                    if bytes > MAX_AUTH_BYTES {
                        return Err(Failure::Authentication);
                    }
                    log.send(LogEvent::Secret(Zeroizing::new(answer.as_bytes().to_vec())))
                        .await
                        .map_err(|_| Failure::Log)?;
                }
                // russh owns String copies during protocol send; source answers zeroized on drop.
                let responses = answers
                    .iter_mut()
                    .map(|a| a.to_string())
                    .collect::<Vec<_>>();
                response = connection
                    .authenticate_keyboard_interactive_respond(responses)
                    .await
                    .map_err(|_| Failure::Authentication)?;
            }
        }
    }
    Ok(matches!(response, R::Success))
}
async fn authenticate_agent(
    connection: &mut client::Handle<Handler>,
    user: &str,
    mut auth: AgentAuth,
) -> Result<bool, Failure> {
    use russh::keys::agent::AgentIdentity;
    let binding = connection
        .agent_session_binding()
        .ok_or(Failure::Agent)?
        .clone();
    auth.agent
        .bind_session(&binding, false)
        .await
        .map_err(|_| Failure::Agent)?;
    let identities = auth
        .agent
        .request_identities()
        .await
        .map_err(|_| Failure::Agent)?;
    if !identities
        .iter()
        .any(|id| matches!(id,AgentIdentity::PublicKey{key,..} if key==&auth.selected))
    {
        return Err(Failure::Agent);
    }
    let hash = if matches!(
        auth.selected.algorithm(),
        russh::keys::Algorithm::Rsa { .. }
    ) {
        Some(
            connection
                .best_supported_rsa_hash()
                .await
                .map_err(|_| Failure::Authentication)?
                .flatten()
                .ok_or(Failure::Authentication)?,
        )
    } else {
        None
    };
    connection
        .authenticate_publickey_with(user, auth.selected, hash, &mut auth.agent)
        .await
        .map(|r| r.success())
        .map_err(|_| Failure::Agent)
}
async fn forward(
    data: &[u8],
    sequence: &mut u64,
    log: &mpsc::Sender<LogEvent>,
    out: &mpsc::Sender<OutputChunk>,
    cancel: &CancellationToken,
) -> Result<(), SessionState> {
    for bytes in data.chunks(CHUNK) {
        let bytes = Arc::<[u8]>::from(bytes);
        // Shared payload between two bounded consumers; never clone full unbounded stream.
        match tokio::select! {biased;_=cancel.cancelled()=>return Err(SessionState::Closed),r=log.send(LogEvent::Data(bytes.clone()))=>r}
        {
            Ok(()) => {}
            Err(_) => return Err(SessionState::Failed(Failure::Log)),
        }
        let item = OutputChunk {
            sequence: *sequence,
            bytes,
        };
        *sequence += 1;
        match tokio::select! {biased;_=cancel.cancelled()=>return Err(SessionState::Closed),r=out.send(item)=>r}
        {
            Ok(()) => {}
            Err(_) => return Err(SessionState::Failed(Failure::OutputConsumer)),
        }
    }
    Ok(())
}
async fn wait_reply(channel: &mut russh::Channel<client::Msg>) -> Result<Vec<u8>, Failure> {
    let mut early = Vec::new();
    loop {
        match channel.wait().await {
            Some(ChannelMsg::Success) => return Ok(early),
            Some(ChannelMsg::Failure) | Some(ChannelMsg::Close) | Some(ChannelMsg::Eof) | None => {
                return Err(Failure::Channel)
            }
            Some(ChannelMsg::Data { data }) | Some(ChannelMsg::ExtendedData { data, .. }) => {
                if early.len() + data.len() > CHUNK * QUEUE_CAPACITY {
                    return Err(Failure::Channel);
                }
                early.extend_from_slice(&data);
            }
            _ => {}
        }
    }
}

fn jump_bridge(
    channel: russh::Channel<client::Msg>,
    tasks: &mut Vec<tokio::task::JoinHandle<()>>,
) -> tokio::io::DuplexStream {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let (local, remote) = tokio::io::duplex(CHUNK);
    let (mut r, mut w) = tokio::io::split(remote);
    let (mut reader, writer) = channel.split();
    tasks.push(tokio::spawn(async move {
        let send = async {
            let mut bytes = [0u8; CHUNK];
            loop {
                let n = r.read(&mut bytes).await?;
                if n == 0 {
                    break;
                }
                writer
                    .data_bytes(bytes[..n].to_vec())
                    .await
                    .map_err(std::io::Error::other)?;
            }
            Ok::<(), std::io::Error>(())
        };
        let receive = async {
            while let Some(message) = reader.wait().await {
                match message {
                    ChannelMsg::Data { data } => w.write_all(&data).await?,
                    ChannelMsg::Eof | ChannelMsg::Close => break,
                    _ => {}
                }
            }
            Ok::<(), std::io::Error>(())
        };
        let _ = tokio::select! {r=send=>r,r=receive=>r};
        let _ = tokio::time::timeout(Duration::from_secs(1), writer.close()).await;
    }));
    local
}

#[cfg(test)]
mod policy_tests {
    use super::*;
    #[test]
    fn no_legacy_rsa_sha1_host_algorithm() {
        let c = SessionConfig {
            key: SessionKey {
                endpoint: Endpoint::new("127.0.0.1", 22).unwrap(),
                username: "fixture".to_string(),
            },
            term: "xterm".to_string(),
            cols: 80,
            rows: 24,
            connect_timeout: Duration::from_secs(3),
            keepalive: None,
            inactivity_timeout: None,
            environment: Vec::new(),
            trust_once: None,
            proxy: None,
        };
        let policy = modern_ssh_config(&c, AlgorithmPolicy::Modern);
        assert!(!policy
            .preferred
            .key
            .iter()
            .any(|a| matches!(a, russh::keys::Algorithm::Rsa { hash: None })));
        assert!(policy
            .preferred
            .key
            .iter()
            .any(|a| matches!(a, russh::keys::Algorithm::Ed25519)));
    }
}
