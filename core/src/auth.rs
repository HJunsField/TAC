use crate::session::Failure;
use russh::keys::{
    self,
    agent::client::{AgentClient, AgentStream},
    PrivateKey, PublicKey,
};
use std::{io::Read, path::Path, sync::Arc, time::Duration};
use thiserror::Error;
use tokio::sync::{mpsc, oneshot};
use zeroize::Zeroizing;

pub const MAX_KEY_FILE: usize = 1024 * 1024;
pub const MAX_AUTH_BYTES: usize = 16 * 1024;
pub const MAX_AUTH_ROUNDS: usize = 8;
pub const MAX_PROMPTS_PER_ROUND: usize = 8;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum KeyImportError {
    #[error("selected key file cannot be read")]
    Read,
    #[error("selected key file exceeds limit")]
    TooLarge,
    #[error("unsupported, malformed, or encrypted key/passphrase incorrect")]
    Decode,
}
/// Explicit user-selected path only. No directory search, no password guessing, no persistence.
pub fn import_key_file(
    path: &Path,
    passphrase: Option<Zeroizing<String>>,
) -> Result<Arc<PrivateKey>, KeyImportError> {
    // Reject non-regular selected paths before opening (e.g. FIFO, directory).
    // Recheck the opened descriptor below; the application must also scope user-selected paths.
    let before = std::fs::metadata(path).map_err(|_| KeyImportError::Read)?;
    if !before.is_file() {
        return Err(KeyImportError::Read);
    }
    if before.len() > MAX_KEY_FILE as u64 {
        return Err(KeyImportError::TooLarge);
    }
    let file = std::fs::File::open(path).map_err(|_| KeyImportError::Read)?;
    let metadata = file.metadata().map_err(|_| KeyImportError::Read)?;
    if !metadata.is_file() {
        return Err(KeyImportError::Read);
    }
    if metadata.len() > MAX_KEY_FILE as u64 {
        return Err(KeyImportError::TooLarge);
    }
    let mut buf = Zeroizing::new(Vec::new());
    file.take((MAX_KEY_FILE + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|_| KeyImportError::Read)?;
    if buf.len() > MAX_KEY_FILE {
        return Err(KeyImportError::TooLarge);
    }
    let text = std::str::from_utf8(&buf).map_err(|_| KeyImportError::Decode)?;
    let key = keys::decode_secret_key(text, passphrase.as_ref().map(|p| p.as_str()))
        .map_err(|_| KeyImportError::Decode)?;
    Ok(Arc::new(key))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthPrompt {
    pub text: String,
    pub echo: bool,
}
/// Represents one server prompt round. No automatic response; dropping it rejects the round.
pub struct PromptRequest {
    pub name: String,
    pub instructions: String,
    pub prompts: Vec<AuthPrompt>,
    pub round: usize,
    pub(crate) response: oneshot::Sender<Vec<Zeroizing<String>>>,
}
impl PromptRequest {
    pub fn answer(self, answers: Vec<Zeroizing<String>>) -> Result<(), Failure> {
        if answers.len() != self.prompts.len()
            || answers
                .iter()
                .try_fold(0usize, |a, b| a.checked_add(b.len()))
                .is_none_or(|n| n > MAX_AUTH_BYTES)
            || answers.iter().any(|x| x.len() > 4096)
        {
            return Err(Failure::InvalidConfig);
        }
        self.response.send(answers).map_err(|_| Failure::Closed)
    }
}
pub struct KeyboardAuth {
    pub(crate) prompts: mpsc::Sender<PromptRequest>,
}
impl KeyboardAuth {
    pub fn channel() -> (Self, mpsc::Receiver<PromptRequest>) {
        let (tx, rx) = mpsc::channel(1);
        (Self { prompts: tx }, rx)
    }
}

/// Authenticates only one explicitly selected agent key; never imports private material from agent.
/// Production authentication requires session-bind support with the already-verified SSH host.
pub struct AgentAuth {
    pub(crate) agent: AgentClient<Box<dyn AgentStream + Send + Unpin + 'static>>,
    pub(crate) selected: PublicKey,
}
impl AgentAuth {
    pub fn from_stream<S: AgentStream + Send + Unpin + 'static>(
        stream: S,
        selected: PublicKey,
    ) -> Self {
        Self {
            agent: AgentClient::connect(stream).dynamic(),
            selected,
        }
    }
    #[cfg(unix)]
    pub async fn connect_unix_socket(path: &Path, selected: PublicKey) -> Result<Self, Failure> {
        let agent = tokio::time::timeout(Duration::from_secs(5), AgentClient::connect_uds(path))
            .await
            .map_err(|_| Failure::Agent)?
            .map_err(|_| Failure::Agent)?;
        Ok(Self {
            agent: agent.dynamic(),
            selected,
        })
    }
    #[cfg(windows)]
    pub async fn connect_windows_named_pipe(
        path: &std::ffi::OsStr,
        selected: PublicKey,
    ) -> Result<Self, Failure> {
        let agent = tokio::time::timeout(
            Duration::from_secs(5),
            AgentClient::connect_named_pipe(path),
        )
        .await
        .map_err(|_| Failure::Agent)?
        .map_err(|_| Failure::Agent)?;
        Ok(Self {
            agent: agent.dynamic(),
            selected,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyKind {
    Ed25519,
    EcdsaP256,
    Rsa,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PublicKeyView {
    pub algorithm: String,
    pub fingerprint: String,
    pub openssh: String,
}
/// CSPRNG generated in memory. No private export or automatic file write.
pub fn generate_key(kind: KeyKind) -> Result<Arc<PrivateKey>, KeyImportError> {
    use russh::keys::{Algorithm, EcdsaCurve};
    let algorithm = match kind {
        KeyKind::Ed25519 => Algorithm::Ed25519,
        KeyKind::EcdsaP256 => Algorithm::Ecdsa {
            curve: EcdsaCurve::NistP256,
        },
        KeyKind::Rsa => Algorithm::Rsa { hash: None },
    };
    PrivateKey::random(&mut rand::rng(), algorithm)
        .map(Arc::new)
        .map_err(|_| KeyImportError::Decode)
}
pub fn public_key_view(key: &PrivateKey) -> Result<PublicKeyView, KeyImportError> {
    let public = key.public_key();
    Ok(PublicKeyView {
        algorithm: public.algorithm().to_string(),
        fingerprint: public.fingerprint(russh::keys::HashAlg::Sha256).to_string(),
        openssh: public.to_openssh().map_err(|_| KeyImportError::Decode)?,
    })
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum EncryptedKeyError {
    #[error("explicit export passphrase must be 12 to 4096 bytes")]
    InvalidPassphrase,
    #[error("only bounded bcrypt-encrypted OpenSSH key data supported")]
    Unsupported,
    #[error("encrypted OpenSSH key operation failed")]
    Crypto,
}
/// Memory-only encrypted OpenSSH serialization. No filesystem or plaintext export.
pub fn export_encrypted_openssh(
    key: &PrivateKey,
    passphrase: Zeroizing<String>,
) -> Result<Zeroizing<String>, EncryptedKeyError> {
    if passphrase.len() < 12 || passphrase.len() > 4096 {
        return Err(EncryptedKeyError::InvalidPassphrase);
    }
    if key.is_encrypted() {
        return Err(EncryptedKeyError::Unsupported);
    }
    let encrypted = key
        .encrypt(&mut rand::rng(), passphrase.as_bytes())
        .map_err(|_| EncryptedKeyError::Crypto)?;
    if !encrypted.is_encrypted() {
        return Err(EncryptedKeyError::Crypto);
    }
    encrypted
        .to_openssh(russh::keys::ssh_key::LineEnding::LF)
        .map_err(|_| EncryptedKeyError::Crypto)
}
/// Memory-only bounded bcrypt-encrypted OpenSSH round trip. Never guesses passphrases.
/// Excludes work factors above 256 in this interactive bounded core API.
pub fn import_encrypted_openssh(
    blob: Zeroizing<String>,
    passphrase: Zeroizing<String>,
) -> Result<Arc<PrivateKey>, EncryptedKeyError> {
    use russh::keys::ssh_key::Kdf;
    if blob.len() > MAX_KEY_FILE || passphrase.is_empty() || passphrase.len() > 4096 {
        return Err(EncryptedKeyError::Unsupported);
    }
    let encrypted =
        PrivateKey::from_openssh(blob.as_bytes()).map_err(|_| EncryptedKeyError::Crypto)?;
    if !encrypted.is_encrypted() {
        return Err(EncryptedKeyError::Unsupported);
    }
    match encrypted.kdf() {
        Kdf::Bcrypt { rounds, salt }
            if (1..=256).contains(rounds) && (16..=64).contains(&salt.len()) => {}
        _ => return Err(EncryptedKeyError::Unsupported),
    }
    let key = encrypted
        .decrypt(passphrase.as_bytes())
        .map_err(|_| EncryptedKeyError::Crypto)?;
    Ok(Arc::new(key))
}
