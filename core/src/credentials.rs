use crate::session::CredentialRef;
#[cfg(windows)]
use crate::session::{Failure, SecretProvider};
#[cfg(any(windows, test))]
use std::sync::Mutex;
use thiserror::Error;
#[cfg(any(windows, test))]
use zeroize::Zeroizing;

pub const MAX_CREDENTIAL_BYTES: usize = 2048;
#[derive(Debug, Error, PartialEq, Eq)]
pub enum CredentialError {
    #[error("credential store unavailable")]
    Unavailable,
    #[error("invalid credential length or encoding")]
    Invalid,
    #[error("credential not found")]
    NotFound,
    #[error("credential identifier collision; no write attempted")]
    Collision,
    #[error("credential write could not be verified")]
    WriteUnverified,
    #[error("credential cleanup could not be verified")]
    CleanupUnconfirmed(CredentialRef),
}

/// Implementations must address only app-owned UUID entries, never enumerate OS credentials.
#[cfg(any(windows, test))]
trait Backend: Send + Sync {
    fn read(&self, reference: &CredentialRef) -> Result<Zeroizing<Vec<u8>>, CredentialError>;
    fn write(&self, reference: &CredentialRef, secret: &[u8]) -> Result<(), CredentialError>;
    fn delete(&self, reference: &CredentialRef) -> Result<(), CredentialError>;
}
#[cfg(any(windows, test))]
struct Vault<B> {
    backend: B,
    operations: Mutex<()>,
}
#[cfg(any(windows, test))]
impl<B: Backend> Vault<B> {
    fn new(backend: B) -> Self {
        Self {
            backend,
            operations: Mutex::new(()),
        }
    }
    fn save(&self, secret: Zeroizing<String>) -> Result<CredentialRef, CredentialError> {
        self.save_at(CredentialRef(uuid::Uuid::new_v4()), secret)
    }
    // App must reserve the fresh UUID in its own metadata journal before calling this.
    fn save_at(&self, reference: CredentialRef, secret: Zeroizing<String>) -> Result<CredentialRef, CredentialError> {
        if secret.is_empty() || secret.len() > MAX_CREDENTIAL_BYTES {
            return Err(CredentialError::Invalid);
        }
        let _guard = self
            .operations
            .lock()
            .map_err(|_| CredentialError::Unavailable)?;
        match self.backend.read(&reference) {
            Err(CredentialError::NotFound) => {}
            Ok(_) => return Err(CredentialError::Collision),
            Err(e) => return Err(e),
        }
        // Never overwrite a pre-existing item. If the write or verification fails,
        // clean up only this newly generated reference and verify absence.
        let verified = self.backend.write(&reference, secret.as_bytes()).is_ok()
            && self
                .backend
                .read(&reference)
                .is_ok_and(|v| v.as_slice() == secret.as_bytes());
        if verified {
            return Ok(reference);
        }
        if self.remove_verified(&reference).is_ok() {
            Err(CredentialError::WriteUnverified)
        } else {
            Err(CredentialError::CleanupUnconfirmed(reference))
        }
    }
    fn resolve(&self, reference: &CredentialRef) -> Result<Zeroizing<String>, CredentialError> {
        let _guard = self
            .operations
            .lock()
            .map_err(|_| CredentialError::Unavailable)?;
        let bytes = self.backend.read(reference)?;
        if bytes.is_empty() || bytes.len() > MAX_CREDENTIAL_BYTES {
            return Err(CredentialError::Invalid);
        }
        // Do not attach malformed input bytes to errors.
        let value = std::str::from_utf8(&bytes).map_err(|_| CredentialError::Invalid)?;
        Ok(Zeroizing::new(value.to_owned()))
    }
    fn delete(&self, reference: &CredentialRef) -> Result<(), CredentialError> {
        let _guard = self
            .operations
            .lock()
            .map_err(|_| CredentialError::Unavailable)?;
        self.remove_verified(reference)
    }
    fn remove_verified(&self, reference: &CredentialRef) -> Result<(), CredentialError> {
        let _ = self.backend.delete(reference);
        match self.backend.read(reference) {
            Err(CredentialError::NotFound) => Ok(()),
            _ => Err(CredentialError::CleanupUnconfirmed(reference.clone())),
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use keyring_core::{CredentialStore, Entry, Error};
    use std::{collections::HashMap, sync::Arc};
    const SERVICE: &str = "tac.workbench.credentials.v1";
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Scope { Session, SavedProfileLocal }
    impl Scope {
        fn modifier(self) -> &'static str { match self { Self::Session => "Session", Self::SavedProfileLocal => "Local" } }
        fn verified(self, attributes: &HashMap<String,String>) -> bool { attributes.get("persistence").is_some_and(|v| v == self.modifier()) }
    }
    struct WindowsBackend {
        store: Arc<CredentialStore>,
        service: String,
        scope: Scope,
    }
    impl WindowsBackend {
        fn new(service: String) -> Result<Self, CredentialError> {
            Self::with_scope(service, Scope::Session)
        }
        fn with_scope(service:String,scope:Scope) -> Result<Self,CredentialError> {
            let store: Arc<CredentialStore> = windows_native_keyring_store::Store::new()
                .map_err(|_| CredentialError::Unavailable)?;
            Ok(Self { store, service, scope })
        }
        fn entry(&self, r: &CredentialRef) -> Result<Entry, CredentialError> {
            // No global default store mutation, search, browse, or account discovery.
            let modifiers = HashMap::from([("persistence", self.scope.modifier())]);
            Entry::new_in_store_with_modifiers(
                &self.store,
                &self.service,
                &r.0.to_string(),
                &modifiers,
            )
            .map_err(|_| CredentialError::Unavailable)
        }
    }
    fn map_error(e: Error) -> CredentialError {
        match e {
            Error::NoEntry => CredentialError::NotFound,
            _ => CredentialError::Unavailable,
        }
    }
    impl Backend for WindowsBackend {
        fn read(&self, r: &CredentialRef) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
            self.entry(r)?
                .get_secret()
                .map(Zeroizing::new)
                .map_err(map_error)
        }
        fn write(&self, r: &CredentialRef, secret: &[u8]) -> Result<(), CredentialError> {
            let entry=self.entry(r)?;
            entry.set_secret(secret).map_err(map_error)?;
            // Reject a silent downgrade or wider persistence; the outer Vault
            // will verify absence after cleanup of this fresh reserved UUID.
            if self.scope == Scope::SavedProfileLocal && !self.scope.verified(&entry.get_attributes().map_err(map_error)?) {
                return Err(CredentialError::WriteUnverified);
            }
            Ok(())
        }
        fn delete(&self, r: &CredentialRef) -> Result<(), CredentialError> {
            self.entry(r)?.delete_credential().map_err(map_error)
        }
    }
    /// App-owned Windows Credential Manager provider. Explicit constructors:
    /// session default and local-machine saved profile scope; never enterprise.
    /// No auto-save, no plaintext fallback, no global store mutation.
    pub struct WindowsCredentialVault(Vault<WindowsBackend>);
    impl WindowsCredentialVault {
        pub fn new() -> Result<Self, CredentialError> {
            Ok(Self(Vault::new(WindowsBackend::new(SERVICE.to_owned())?)))
        }
        /// Only explicit saved profile password writes use Local persistence.
        /// Existing Session references read/delete without rewriting their scope.
        pub fn new_saved_profile() -> Result<Self, CredentialError> {
            Ok(Self(Vault::new(WindowsBackend::with_scope(SERVICE.to_owned(),Scope::SavedProfileLocal)?)))
        }
        #[cfg(test)]
        pub(crate) fn new_fixture() -> Result<Self, CredentialError> {
            Ok(Self(Vault::new(WindowsBackend::new(format!(
                "tac.workbench.g02-fixture.{}",
                uuid::Uuid::new_v4()
            ))?)))
        }
        /// Only for a project-owned, generated probe namespace; no default-store mutation.
        pub fn new_probe(run_id: uuid::Uuid) -> Result<Self, CredentialError> {
            if run_id.is_nil() { return Err(CredentialError::Invalid); }
            Ok(Self(Vault::new(WindowsBackend::new(format!("tac.workbench.g03-profile-probe.{}",run_id))?)))
        }
        /// Store at an app-reserved UUID, with collision preflight and verified readback.
        pub fn save_at(&self, reference: CredentialRef, password: Zeroizing<String>) -> Result<CredentialRef, CredentialError> {
            self.0.save_at(reference, password)
        }
        pub fn save(&self, password: Zeroizing<String>) -> Result<CredentialRef, CredentialError> {
            self.0.save(password)
        }
        pub fn resolve(
            &self,
            reference: &CredentialRef,
        ) -> Result<Zeroizing<String>, CredentialError> {
            self.0.resolve(reference)
        }
        pub fn delete(&self, reference: &CredentialRef) -> Result<(), CredentialError> {
            self.0.delete(reference)
        }
    }
    impl SecretProvider for WindowsCredentialVault {
        fn password(&self, reference: &CredentialRef) -> Result<Zeroizing<String>, Failure> {
            self.resolve(reference)
                .map_err(|_| Failure::SecretUnavailable)
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        #[test]
        fn saved_profile_scope_exact_persistence_attribute() {
            assert_eq!(Scope::Session.modifier(),"Session");
            assert_eq!(Scope::SavedProfileLocal.modifier(),"Local");
            for value in ["Local","Session","Enterprise","", "local"] {
                let attrs=HashMap::from([("persistence".into(),value.into())]);
                assert_eq!(Scope::SavedProfileLocal.verified(&attrs),value=="Local");
            }
            assert!(!Scope::SavedProfileLocal.verified(&HashMap::new()));
        }
        struct Cleanup<'a> {
            vault: &'a WindowsCredentialVault,
            r: CredentialRef,
        }
        impl Drop for Cleanup<'_> {
            fn drop(&mut self) {
                let _ = self.vault.delete(&self.r);
            }
        }
        #[test]
        fn native_unique_dummy_save_resolve_delete() -> Result<(), CredentialError> {
            // Unique namespace, only an artificial value. No real app/user entry accessed.
            let v = WindowsCredentialVault(Vault::new(WindowsBackend::new(format!(
                "tac.workbench.g02-fixture.{}",
                uuid::Uuid::new_v4()
            ))?));
            let dummy = Zeroizing::new(format!("synthetic-fixture-{}", uuid::Uuid::new_v4()));
            let r = match v.save(Zeroizing::new(dummy.to_string())) {
                Ok(r) => r,
                Err(CredentialError::CleanupUnconfirmed(r)) => {
                    v.delete(&r)?;
                    return Err(CredentialError::WriteUnverified);
                }
                Err(e) => return Err(e),
            };
            let guard = Cleanup {
                vault: &v,
                r: r.clone(),
            };
            assert!(v.resolve(&r)?.as_str() == dummy.as_str());
            v.delete(&r)?;
            assert!(matches!(v.resolve(&r), Err(CredentialError::NotFound)));
            drop(guard);
            println!("E01 WINDOWS NATIVE UNIQUE SESSION DUMMY SAVE/RESOLVE/DELETE/ABSENT PASS");
            Ok(())
        }
    }
}
#[cfg(windows)]
pub use windows::WindowsCredentialVault;

/// Linux preflight only. The service library can prompt to unlock a locked item.
/// Do NOT call it to read or create credentials until a no-prompt path is implemented.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinuxKeyringAvailability {
    Unavailable,
    ServiceInactive,
    DefaultCollectionMissing,
    Locked,
    Unlocked,
}
#[cfg(target_os = "linux")]
pub fn linux_keyring_availability() -> LinuxKeyringAvailability {
    use std::process::Command;
    use LinuxKeyringAvailability::*;
    if std::env::var_os("DBUS_SESSION_BUS_ADDRESS").is_none_or(|s| s.is_empty()) {
        return Unavailable;
    }
    fn query(args: &[&str]) -> Option<String> {
        let result = Command::new("/usr/bin/busctl")
            .args(["--user", "--auto-start=no", "--timeout=2s"])
            .args(args)
            .output()
            .ok()?;
        if !result.status.success() || result.stdout.len() > 4096 {
            return None;
        }
        String::from_utf8(result.stdout)
            .ok()
            .map(|s| s.trim().to_owned())
    }
    let Some(owner) = query(&[
        "call",
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
        "NameHasOwner",
        "s",
        "org.freedesktop.secrets",
    ]) else {
        return Unavailable;
    };
    if owner != "b true" {
        return ServiceInactive;
    }
    let Some(alias) = query(&[
        "call",
        "org.freedesktop.secrets",
        "/org/freedesktop/secrets",
        "org.freedesktop.Secret.Service",
        "ReadAlias",
        "s",
        "default",
    ]) else {
        return Unavailable;
    };
    let Some(path) = alias.strip_prefix("o \"").and_then(|s| s.strip_suffix('"')) else {
        return Unavailable;
    };
    if path == "/" {
        return DefaultCollectionMissing;
    }
    if !path.starts_with("/org/freedesktop/secrets/")
        || !path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'_')
    {
        return Unavailable;
    }
    match query(&[
        "get-property",
        "org.freedesktop.secrets",
        path,
        "org.freedesktop.Secret.Collection",
        "Locked",
    ])
    .as_deref()
    {
        Some("b true") => Locked,
        Some("b false") => Unlocked,
        _ => Unavailable,
    }
}
#[cfg(not(target_os = "linux"))]
pub fn linux_keyring_availability() -> LinuxKeyringAvailability {
    LinuxKeyringAvailability::Unavailable
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    struct MemoryFixture(Mutex<HashMap<uuid::Uuid, Zeroizing<Vec<u8>>>>);
    impl Backend for MemoryFixture {
        fn read(&self, r: &CredentialRef) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
            self.0
                .lock()
                .unwrap()
                .get(&r.0)
                .cloned()
                .ok_or(CredentialError::NotFound)
        }
        fn write(&self, r: &CredentialRef, secret: &[u8]) -> Result<(), CredentialError> {
            self.0
                .lock()
                .unwrap()
                .insert(r.0, Zeroizing::new(secret.to_vec()));
            Ok(())
        }
        fn delete(&self, r: &CredentialRef) -> Result<(), CredentialError> {
            self.0.lock().unwrap().remove(&r.0);
            Ok(())
        }
    }
    #[test]
    fn credential_lifecycle_no_plaintext_fallback() {
        let v = Vault::new(MemoryFixture(Mutex::new(HashMap::new())));
        assert!(matches!(
            v.save(Zeroizing::new(String::new())),
            Err(CredentialError::Invalid)
        ));
        assert!(matches!(
            v.save(Zeroizing::new("x".repeat(MAX_CREDENTIAL_BYTES + 1))),
            Err(CredentialError::Invalid)
        ));
        let a = v.save(Zeroizing::new("synthetic-a".to_string())).unwrap();
        let b = v.save(Zeroizing::new("synthetic-b".to_string())).unwrap();
        assert_ne!(a, b);
        assert_eq!(v.resolve(&a).unwrap().as_str(), "synthetic-a");
        v.delete(&a).unwrap();
        assert!(matches!(v.resolve(&a), Err(CredentialError::NotFound)));
        assert_eq!(v.resolve(&b).unwrap().as_str(), "synthetic-b");
        v.delete(&b).unwrap();
        assert!(v.backend.0.lock().unwrap().is_empty());
    }
    #[test]
    fn reserved_uuid_collision_does_not_overwrite_or_delete() {
        let v = Vault::new(MemoryFixture(Mutex::new(HashMap::new())));
        let r = CredentialRef(uuid::Uuid::new_v4());
        assert_eq!(v.save_at(r.clone(), Zeroizing::new("synthetic-first".into())).unwrap(), r);
        assert!(matches!(v.save_at(r.clone(), Zeroizing::new("synthetic-second".into())),Err(CredentialError::Collision)));
        assert_eq!(v.resolve(&r).unwrap().as_str(),"synthetic-first");
        v.delete(&r).unwrap();assert!(v.backend.0.lock().unwrap().is_empty());
    }
    struct BrokenFixture {
        memory: MemoryFixture,
        delete_fails: bool,
    }
    impl Backend for BrokenFixture {
        fn read(&self, r: &CredentialRef) -> Result<Zeroizing<Vec<u8>>, CredentialError> {
            self.memory.read(r)
        }
        fn write(&self, r: &CredentialRef, secret: &[u8]) -> Result<(), CredentialError> {
            self.memory.write(r, secret)?;
            Err(CredentialError::Unavailable)
        }
        fn delete(&self, r: &CredentialRef) -> Result<(), CredentialError> {
            if self.delete_fails {
                Err(CredentialError::Unavailable)
            } else {
                self.memory.delete(r)
            }
        }
    }
    #[test]
    fn credential_partial_write_cleanup_verified_or_explicit_failure() {
        let v = Vault::new(BrokenFixture {
            memory: MemoryFixture(Mutex::new(HashMap::new())),
            delete_fails: false,
        });
        assert!(matches!(
            v.save(Zeroizing::new("synthetic".into())),
            Err(CredentialError::WriteUnverified)
        ));
        assert!(v.backend.memory.0.lock().unwrap().is_empty());
        let v = Vault::new(BrokenFixture {
            memory: MemoryFixture(Mutex::new(HashMap::new())),
            delete_fails: true,
        });
        let Err(CredentialError::CleanupUnconfirmed(r)) =
            v.save(Zeroizing::new("synthetic".into()))
        else {
            panic!("cleanup uncertainty hidden")
        };
        assert!(v.resolve(&r).is_ok());
        assert!(matches!(
            v.delete(&r),
            Err(CredentialError::CleanupUnconfirmed(_))
        ));
        v.backend.memory.delete(&r).unwrap();
    }
}
