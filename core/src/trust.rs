use crate::session::Endpoint;
use rusqlite::{params, Connection, OptionalExtension};
use russh::keys::{HashAlg, PublicKey};
use std::{
    collections::HashMap,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use thiserror::Error;
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrustChallenge {
    pub endpoint: Endpoint,
    pub fingerprint: String,
    pub algorithm: String,
    pub approval_id: uuid::Uuid,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrustDecision {
    Known,
    Unknown(TrustChallenge),
    Changed { previous: String, presented: String },
    Blocked,
}
#[derive(Debug, Error)]
pub enum TrustError {
    #[error("trusted host storage unavailable")]
    Storage,
    #[error("approval does not match pending key or expired")]
    InvalidApproval,
    #[error("host already has a trusted key; replacement is prohibited")]
    AlreadyTrusted,
}
struct Pending {
    challenge: TrustChallenge,
    key: Vec<u8>,
    created: Instant,
}
struct Inner {
    db: Connection,
    pending: HashMap<Endpoint, Pending>,
}
#[derive(Clone)]
pub struct TrustStore {
    inner: Arc<Mutex<Inner>>,
}
impl TrustStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, TrustError> {
        let db = Connection::open(path).map_err(|_| TrustError::Storage)?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS known_hosts(host TEXT NOT NULL, port INTEGER NOT NULL, key BLOB NOT NULL, fingerprint TEXT NOT NULL, PRIMARY KEY(host,port));").map_err(|_|TrustError::Storage)?;
        Ok(Self {
            inner: Arc::new(Mutex::new(Inner {
                db,
                pending: HashMap::new(),
            })),
        })
    }
    /// Exact persisted pin lookup; absence never authorizes automatic credential reuse.
    pub fn pinned_fingerprint(&self, endpoint:&Endpoint)->Result<Option<String>,TrustError>{
        let inner=self.inner.lock().map_err(|_|TrustError::Storage)?;
        inner.db.query_row("SELECT fingerprint FROM known_hosts WHERE host=?1 AND port=?2",params![endpoint.host(),endpoint.port()],|r|r.get(0)).optional().map_err(|_|TrustError::Storage)
    }
    pub fn inspect(
        &self,
        endpoint: &Endpoint,
        key: &PublicKey,
    ) -> Result<TrustDecision, TrustError> {
        let bytes = key.to_bytes().map_err(|_| TrustError::Storage)?;
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let record: Option<(Vec<u8>, String)> = inner
            .db
            .query_row(
                "SELECT key,fingerprint FROM known_hosts WHERE host=?1 AND port=?2",
                params![endpoint.host(), endpoint.port()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(|_| TrustError::Storage)?;
        if let Some((old, previous)) = record {
            inner.pending.remove(endpoint);
            return Ok(if old == bytes {
                TrustDecision::Known
            } else {
                TrustDecision::Changed {
                    previous,
                    presented: fingerprint,
                }
            });
        }
        inner
            .pending
            .retain(|_, v| v.created.elapsed() <= Duration::from_secs(300));
        if inner.pending.len() >= 128 && !inner.pending.contains_key(endpoint) {
            return Ok(TrustDecision::Blocked);
        }
        let challenge = TrustChallenge {
            endpoint: endpoint.clone(),
            fingerprint,
            algorithm: key.algorithm().to_string(),
            approval_id: uuid::Uuid::new_v4(),
        };
        inner.pending.insert(
            endpoint.clone(),
            Pending {
                challenge: challenge.clone(),
                key: bytes,
                created: Instant::now(),
            },
        );
        Ok(TrustDecision::Unknown(challenge))
    }
    /// Explicit approval only. Reject stale/changed token and never overwrite existing key.
    pub fn approve(&self, challenge: &TrustChallenge) -> Result<(), TrustError> {
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let p = inner
            .pending
            .get(&challenge.endpoint)
            .ok_or(TrustError::InvalidApproval)?;
        if &p.challenge != challenge || p.created.elapsed() > Duration::from_secs(300) {
            return Err(TrustError::InvalidApproval);
        }
        let p = inner
            .pending
            .remove(&challenge.endpoint)
            .ok_or(TrustError::InvalidApproval)?;
        let count = inner
            .db
            .execute(
                "INSERT OR IGNORE INTO known_hosts(host,port,key,fingerprint) VALUES (?1,?2,?3,?4)",
                params![
                    challenge.endpoint.host(),
                    challenge.endpoint.port(),
                    p.key,
                    challenge.fingerprint
                ],
            )
            .map_err(|_| TrustError::Storage)?;
        if count != 1 {
            return Err(TrustError::AlreadyTrusted);
        }
        Ok(())
    }
    pub fn reject(&self, challenge: &TrustChallenge) -> Result<(), TrustError> {
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        if inner.pending.get(&challenge.endpoint).map(|p| &p.challenge) == Some(challenge) {
            inner.pending.remove(&challenge.endpoint);
            Ok(())
        } else {
            Err(TrustError::InvalidApproval)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHost {
    pub endpoint: Endpoint,
    pub fingerprint: String,
    pub public_key: String,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ImportConfirmation {
    NewOnly,
    ReplaceExact { previous_fingerprint: String },
}
impl TrustStore {
    /// Consumes the exact pending approval atomically. Does not write any DB row.
    /// Caller must bind the accepted key to the lifetime of that one connection.
    pub(crate) fn consume_once(
        &self,
        c: &TrustChallenge,
        key: &PublicKey,
    ) -> Result<(), TrustError> {
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let p = inner
            .pending
            .get(&c.endpoint)
            .ok_or(TrustError::InvalidApproval)?;
        let bytes = key.to_bytes().map_err(|_| TrustError::InvalidApproval)?;
        if &p.challenge != c || p.created.elapsed() > Duration::from_secs(300) || p.key != bytes {
            return Err(TrustError::InvalidApproval);
        }
        let exists: bool = inner
            .db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM known_hosts WHERE host=?1 AND port=?2)",
                params![c.endpoint.host(), c.endpoint.port()],
                |r| r.get(0),
            )
            .map_err(|_| TrustError::Storage)?;
        if exists {
            return Err(TrustError::AlreadyTrusted);
        }
        inner.pending.remove(&c.endpoint);
        Ok(())
    }
    /// Bounded list/export page; plain public keys only. UI must not auto-share.
    pub fn list(&self, offset: u32, limit: u32) -> Result<Vec<KnownHost>, TrustError> {
        if limit == 0 || limit > 1000 {
            return Err(TrustError::InvalidApproval);
        }
        let inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let mut stmt=inner.db.prepare("SELECT host,port,key,fingerprint FROM known_hosts ORDER BY host,port LIMIT ?1 OFFSET ?2").map_err(|_|TrustError::Storage)?;
        let mut rows = stmt
            .query(params![limit, offset])
            .map_err(|_| TrustError::Storage)?;
        let mut result = Vec::new();
        while let Some(r) = rows.next().map_err(|_| TrustError::Storage)? {
            let host: String = r.get(0).map_err(|_| TrustError::Storage)?;
            let port: u16 = r.get(1).map_err(|_| TrustError::Storage)?;
            let bytes: Vec<u8> = r.get(2).map_err(|_| TrustError::Storage)?;
            let fingerprint: String = r.get(3).map_err(|_| TrustError::Storage)?;
            let key = PublicKey::from_bytes(&bytes).map_err(|_| TrustError::Storage)?;
            if key.fingerprint(HashAlg::Sha256).to_string() != fingerprint {
                return Err(TrustError::Storage);
            }
            result.push(KnownHost {
                endpoint: Endpoint::new(&host, port).map_err(|_| TrustError::Storage)?,
                fingerprint,
                public_key: key.to_openssh().map_err(|_| TrustError::Storage)?,
            });
        }
        Ok(result)
    }
    /// Explicit selected public key import; duplicate replacement requires confirmed old fingerprint.
    pub fn import_public(
        &self,
        endpoint: &Endpoint,
        openssh: &str,
        confirm: ImportConfirmation,
    ) -> Result<KnownHost, TrustError> {
        if openssh.len() > 16 * 1024 || openssh.contains(['\n', '\r', '\0']) {
            return Err(TrustError::InvalidApproval);
        }
        let key = PublicKey::from_openssh(openssh).map_err(|_| TrustError::InvalidApproval)?;
        let bytes = key.to_bytes().map_err(|_| TrustError::InvalidApproval)?;
        let fp = key.fingerprint(HashAlg::Sha256).to_string();
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let n=match confirm {
            ImportConfirmation::NewOnly=>inner.db.execute("INSERT OR IGNORE INTO known_hosts(host,port,key,fingerprint) VALUES(?1,?2,?3,?4)",params![endpoint.host(),endpoint.port(),bytes,fp]),
            ImportConfirmation::ReplaceExact{previous_fingerprint}=>inner.db.execute("UPDATE known_hosts SET key=?3,fingerprint=?4 WHERE host=?1 AND port=?2 AND fingerprint=?5",params![endpoint.host(),endpoint.port(),bytes,fp,previous_fingerprint]),
        }.map_err(|_|TrustError::Storage)?;
        if n != 1 {
            return Err(TrustError::InvalidApproval);
        }
        inner.pending.remove(endpoint);
        Ok(KnownHost {
            endpoint: endpoint.clone(),
            fingerprint: fp,
            public_key: key.to_openssh().map_err(|_| TrustError::Storage)?,
        })
    }
    /// Explicit deletion only by selected exact current fingerprint. Stale confirmation fails.
    pub fn delete_confirmed(
        &self,
        endpoint: &Endpoint,
        fingerprint: &str,
    ) -> Result<(), TrustError> {
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let n = inner
            .db
            .execute(
                "DELETE FROM known_hosts WHERE host=?1 AND port=?2 AND fingerprint=?3",
                params![endpoint.host(), endpoint.port(), fingerprint],
            )
            .map_err(|_| TrustError::Storage)?;
        if n != 1 {
            return Err(TrustError::InvalidApproval);
        }
        inner.pending.remove(endpoint);
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BatchConfirmation {
    NewOnly,
    KeepExact,
    ReplaceExact { previous_fingerprint: String },
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfirmedKnownHost {
    pub record: KnownHost,
    pub confirmation: BatchConfirmation,
}
impl TrustStore {
    /// Explicit selection only. Validate every selected public pin first; apply
    /// all confirmations atomically so a stale/conflicting row cannot leave a
    /// partially imported trust set. No implicit replace or new acceptance.
    pub fn import_confirmed_batch(
        &self,
        selected: &[ConfirmedKnownHost],
    ) -> Result<Vec<KnownHost>, TrustError> {
        use crate::known_hosts::{canonical_verified, MAX_KNOWN_HOSTS_ENTRIES};
        if selected.is_empty() || selected.len() > MAX_KNOWN_HOSTS_ENTRIES {
            return Err(TrustError::InvalidApproval);
        }
        let mut seen = std::collections::HashSet::new();
        let mut checked = Vec::with_capacity(selected.len());
        for item in selected {
            if !seen.insert(item.record.endpoint.clone()) {
                return Err(TrustError::InvalidApproval);
            }
            let (public, bytes) =
                canonical_verified(&item.record).map_err(|_| TrustError::InvalidApproval)?;
            let record = KnownHost {
                endpoint: item.record.endpoint.clone(),
                fingerprint: item.record.fingerprint.clone(),
                public_key: public,
            };
            checked.push((record, bytes, item.confirmation.clone()));
        }
        let mut inner = self.inner.lock().map_err(|_| TrustError::Storage)?;
        let tx = inner.db.transaction().map_err(|_| TrustError::Storage)?;
        for (r, bytes, confirmation) in &checked {
            let old: Option<(Vec<u8>, String)> = tx
                .query_row(
                    "SELECT key,fingerprint FROM known_hosts WHERE host=?1 AND port=?2",
                    params![r.endpoint.host(), r.endpoint.port()],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|_| TrustError::Storage)?;
            if let Some((stored_bytes, stored_fp)) = &old {
                let stored_key =
                    PublicKey::from_bytes(stored_bytes).map_err(|_| TrustError::Storage)?;
                if stored_key.fingerprint(HashAlg::Sha256).to_string() != *stored_fp {
                    return Err(TrustError::Storage);
                }
            }
            match confirmation {
                BatchConfirmation::NewOnly => {
                    if old.is_some() {
                        return Err(TrustError::InvalidApproval);
                    }
                    let changed=tx.execute("INSERT INTO known_hosts(host,port,key,fingerprint) VALUES(?1,?2,?3,?4)",
                        params![r.endpoint.host(),r.endpoint.port(),bytes,r.fingerprint]).map_err(|_|TrustError::Storage)?;
                    if changed != 1 {
                        return Err(TrustError::InvalidApproval);
                    }
                }
                BatchConfirmation::KeepExact => {
                    if old
                        .as_ref()
                        .is_none_or(|(k, f)| k != bytes || f != &r.fingerprint)
                    {
                        return Err(TrustError::InvalidApproval);
                    }
                }
                BatchConfirmation::ReplaceExact {
                    previous_fingerprint,
                } => {
                    if old.as_ref().is_none_or(|(_, f)| f != previous_fingerprint) {
                        return Err(TrustError::InvalidApproval);
                    }
                    let changed=tx.execute("UPDATE known_hosts SET key=?3,fingerprint=?4 WHERE host=?1 AND port=?2 AND fingerprint=?5",
                        params![r.endpoint.host(),r.endpoint.port(),bytes,r.fingerprint,previous_fingerprint]).map_err(|_|TrustError::Storage)?;
                    if changed != 1 {
                        return Err(TrustError::InvalidApproval);
                    }
                }
            }
        }
        tx.commit().map_err(|_| TrustError::Storage)?;
        let mut records = Vec::with_capacity(checked.len());
        for (record, _, _) in checked {
            inner.pending.remove(&record.endpoint);
            records.push(record)
        }
        Ok(records)
    }
}

#[derive(Debug, Error)]
pub enum KnownHostsExportError {
    #[error("selected trusted host changed or is invalid")]
    Stale,
    #[error("trusted host storage unavailable")]
    Storage,
    #[error(transparent)]
    File(#[from] crate::known_hosts::KnownHostsFileError),
}
impl TrustStore {
    /// Confirm the exact selected current pins, then create a new public-only export.
    /// Export is a snapshot at validation time; no implicit destination or overwrite.
    pub fn export_selected_new(
        &self,
        path: &Path,
        selected: &[KnownHost],
    ) -> Result<(), KnownHostsExportError> {
        use crate::known_hosts::{
            canonical_verified, write_known_hosts_new, MAX_KNOWN_HOSTS_ENTRIES,
        };
        if selected.is_empty() || selected.len() > MAX_KNOWN_HOSTS_ENTRIES {
            return Err(KnownHostsExportError::Stale);
        }
        let records = {
            let inner = self
                .inner
                .lock()
                .map_err(|_| KnownHostsExportError::Storage)?;
            let mut seen = std::collections::HashSet::new();
            let mut records = Vec::new();
            for r in selected {
                if !seen.insert(r.endpoint.clone()) {
                    return Err(KnownHostsExportError::Stale);
                }
                let (public, bytes) =
                    canonical_verified(r).map_err(|_| KnownHostsExportError::Stale)?;
                let old: Option<(Vec<u8>, String)> = inner
                    .db
                    .query_row(
                        "SELECT key,fingerprint FROM known_hosts WHERE host=?1 AND port=?2",
                        params![r.endpoint.host(), r.endpoint.port()],
                        |row| Ok((row.get(0)?, row.get(1)?)),
                    )
                    .optional()
                    .map_err(|_| KnownHostsExportError::Storage)?;
                if old
                    .as_ref()
                    .is_none_or(|(key, fp)| key != &bytes || fp != &r.fingerprint)
                {
                    return Err(KnownHostsExportError::Stale);
                }
                records.push(KnownHost {
                    endpoint: r.endpoint.clone(),
                    fingerprint: r.fingerprint.clone(),
                    public_key: public,
                });
            }
            records
        };
        write_known_hosts_new(path, &records)?;
        Ok(())
    }
}
