use crate::{Endpoint, KnownHost};
use russh::keys::{HashAlg, PublicKey};
use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::{Read, Write},
    path::Path,
};
use thiserror::Error;
pub const MAX_KNOWN_HOSTS_BYTES: usize = 1024 * 1024;
pub const MAX_KNOWN_HOSTS_ENTRIES: usize = 1000;
const MAX_LINE: usize = 16 * 1024;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnsupportedHostSyntax {
    Marker,
    Hashed,
    Pattern,
    KeyType,
}
#[derive(Debug, Error, PartialEq, Eq)]
pub enum KnownHostsFileError {
    #[error("selected known_hosts file cannot be read")]
    Read,
    #[error("known_hosts input exceeds bounded file/line/entry limit")]
    Limit,
    #[error("known_hosts malformed at line {line}")]
    Malformed { line: usize },
    #[error("unsupported known_hosts syntax at line {line}: {kind:?}")]
    Unsupported {
        line: usize,
        kind: UnsupportedHostSyntax,
    },
    #[error("conflicting keys for the same normalized endpoint at line {line}")]
    Conflict { line: usize },
    #[error("selected export data is invalid")]
    InvalidExport,
    #[error("export path already exists; no overwrite")]
    Exists,
    #[error("new export file write incomplete or unverified")]
    Write,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHostsPreview {
    pub entries: Vec<KnownHost>,
    pub exact_duplicates: usize,
}

fn endpoint(token: &str, line: usize) -> Result<Endpoint, KnownHostsFileError> {
    if token.starts_with('|') {
        return Err(KnownHostsFileError::Unsupported {
            line,
            kind: UnsupportedHostSyntax::Hashed,
        });
    }
    if token.contains(['*', '?', '!', '|']) {
        return Err(KnownHostsFileError::Unsupported {
            line,
            kind: UnsupportedHostSyntax::Pattern,
        });
    }
    let (host, port) = if let Some(rest) = token.strip_prefix('[') {
        let (host, port) = rest
            .split_once("]:")
            .ok_or(KnownHostsFileError::Malformed { line })?;
        if port.is_empty() || !port.bytes().all(|b| b.is_ascii_digit()) {
            return Err(KnownHostsFileError::Malformed { line });
        }
        (
            host,
            port.parse::<u16>()
                .map_err(|_| KnownHostsFileError::Malformed { line })?,
        )
    } else {
        (token, 22)
    };
    Endpoint::new(host, port).map_err(|_| KnownHostsFileError::Malformed { line })
}
fn allowed_type(name: &str) -> bool {
    matches!(
        name,
        "ssh-ed25519"
            | "ecdsa-sha2-nistp256"
            | "ecdsa-sha2-nistp384"
            | "ecdsa-sha2-nistp521"
            | "ssh-rsa"
    )
}
fn public_key(kind: &str, base64: &str, line: usize) -> Result<PublicKey, KnownHostsFileError> {
    if !allowed_type(kind) {
        return Err(KnownHostsFileError::Unsupported {
            line,
            kind: UnsupportedHostSyntax::KeyType,
        });
    }
    let key = PublicKey::from_openssh(&format!("{kind} {base64}"))
        .map_err(|_| KnownHostsFileError::Malformed { line })?;
    if key.algorithm().to_string() != kind {
        return Err(KnownHostsFileError::Malformed { line });
    }
    Ok(key)
}
pub(crate) fn canonical_verified(
    record: &KnownHost,
) -> Result<(String, Vec<u8>), KnownHostsFileError> {
    if record.public_key.len() > MAX_LINE || record.public_key.contains(['\n', '\r', '\0']) {
        return Err(KnownHostsFileError::InvalidExport);
    }
    let mut parts = record.public_key.split_ascii_whitespace();
    let kind = parts.next().ok_or(KnownHostsFileError::InvalidExport)?;
    let base64 = parts.next().ok_or(KnownHostsFileError::InvalidExport)?;
    let key = public_key(kind, base64, 0).map_err(|_| KnownHostsFileError::InvalidExport)?;
    if key.fingerprint(HashAlg::Sha256).to_string() != record.fingerprint {
        return Err(KnownHostsFileError::InvalidExport);
    }
    let canonical = key
        .to_openssh()
        .map_err(|_| KnownHostsFileError::InvalidExport)?;
    let bytes = key
        .to_bytes()
        .map_err(|_| KnownHostsFileError::InvalidExport)?;
    Ok((canonical, bytes))
}
/// Parse preview only. No trust DB writes and no host/network access.
/// This store supports one literal endpoint/key pin. Unsupported policy or
/// privacy syntax rejects the entire preview, never silently drops revocations.
pub fn parse_known_hosts(input: &[u8]) -> Result<KnownHostsPreview, KnownHostsFileError> {
    if input.len() > MAX_KNOWN_HOSTS_BYTES {
        return Err(KnownHostsFileError::Limit);
    }
    let text =
        std::str::from_utf8(input).map_err(|_| KnownHostsFileError::Malformed { line: 0 })?;
    let mut entries = Vec::new();
    let mut seen: HashMap<Endpoint, String> = HashMap::new();
    let mut duplicates = 0usize;
    for (number, line) in text.lines().enumerate() {
        let line_no = number + 1;
        if line.len() > MAX_LINE {
            return Err(KnownHostsFileError::Limit);
        }
        if line.chars().any(|c| c.is_control() && c != '\t') {
            return Err(KnownHostsFileError::Malformed { line: line_no });
        }
        let trimmed = line.trim_ascii();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let mut fields = trimmed.split_ascii_whitespace();
        let hosts = fields
            .next()
            .ok_or(KnownHostsFileError::Malformed { line: line_no })?;
        if hosts.starts_with('@') {
            return Err(KnownHostsFileError::Unsupported {
                line: line_no,
                kind: UnsupportedHostSyntax::Marker,
            });
        }
        if hosts.starts_with('|') {
            return Err(KnownHostsFileError::Unsupported {
                line: line_no,
                kind: UnsupportedHostSyntax::Hashed,
            });
        }
        let kind = fields
            .next()
            .ok_or(KnownHostsFileError::Malformed { line: line_no })?;
        let base64 = fields
            .next()
            .ok_or(KnownHostsFileError::Malformed { line: line_no })?;
        let key = public_key(kind, base64, line_no)?;
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        let public_key = key
            .to_openssh()
            .map_err(|_| KnownHostsFileError::Malformed { line: line_no })?;
        for (i, host) in hosts.split(',').enumerate() {
            if i >= 32 {
                return Err(KnownHostsFileError::Limit);
            }
            let endpoint = endpoint(host, line_no)?;
            if let Some(previous) = seen.get(&endpoint) {
                if previous != &public_key {
                    return Err(KnownHostsFileError::Conflict { line: line_no });
                }
                duplicates += 1;
                continue;
            }
            if entries.len() >= MAX_KNOWN_HOSTS_ENTRIES {
                return Err(KnownHostsFileError::Limit);
            }
            seen.insert(endpoint.clone(), public_key.clone());
            entries.push(KnownHost {
                endpoint,
                fingerprint: fingerprint.clone(),
                public_key: public_key.clone(),
            });
        }
    }
    Ok(KnownHostsPreview {
        entries,
        exact_duplicates: duplicates,
    })
}
/// Explicit user-selected regular file only. Symlinks rejected on initial check;
/// descriptor checked again and read bounded. Caller must scope selected paths.
pub fn preview_known_hosts_file(path: &Path) -> Result<KnownHostsPreview, KnownHostsFileError> {
    let meta = std::fs::symlink_metadata(path).map_err(|_| KnownHostsFileError::Read)?;
    if !meta.is_file() {
        return Err(KnownHostsFileError::Read);
    }
    if meta.len() > MAX_KNOWN_HOSTS_BYTES as u64 {
        return Err(KnownHostsFileError::Limit);
    }
    let file = File::open(path).map_err(|_| KnownHostsFileError::Read)?;
    let meta = file.metadata().map_err(|_| KnownHostsFileError::Read)?;
    if !meta.is_file() {
        return Err(KnownHostsFileError::Read);
    }
    if meta.len() > MAX_KNOWN_HOSTS_BYTES as u64 {
        return Err(KnownHostsFileError::Limit);
    }
    let mut input = Vec::new();
    file.take((MAX_KNOWN_HOSTS_BYTES + 1) as u64)
        .read_to_end(&mut input)
        .map_err(|_| KnownHostsFileError::Read)?;
    parse_known_hosts(&input)
}
/// Format literal public pins as one record per endpoint. Comments deliberately
/// omitted, aliases represented individually; no private key bytes.
pub fn format_known_hosts(selected: &[KnownHost]) -> Result<String, KnownHostsFileError> {
    if selected.is_empty() || selected.len() > MAX_KNOWN_HOSTS_ENTRIES {
        return Err(KnownHostsFileError::Limit);
    }
    let mut text = String::new();
    let mut seen = std::collections::HashSet::new();
    for record in selected {
        if !seen.insert(record.endpoint.clone()) {
            return Err(KnownHostsFileError::InvalidExport);
        }
        let (public, _) = canonical_verified(record)?;
        let host = if record.endpoint.port() == 22 {
            record.endpoint.host().to_owned()
        } else {
            format!("[{}]:{}", record.endpoint.host(), record.endpoint.port())
        };
        let line = format!("{host} {public}\n");
        if text.len() + line.len() > MAX_KNOWN_HOSTS_BYTES {
            return Err(KnownHostsFileError::Limit);
        }
        text.push_str(&line)
    }
    Ok(text)
}
/// Create a new explicitly chosen public export file. Never overwrite, auto-import,
/// or append to an existing OS known_hosts file. Incomplete write is reported.
pub fn write_known_hosts_new(
    path: &Path,
    selected: &[KnownHost],
) -> Result<(), KnownHostsFileError> {
    let text = format_known_hosts(selected)?;
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(path).map_err(|e| {
        if e.kind() == std::io::ErrorKind::AlreadyExists {
            KnownHostsFileError::Exists
        } else {
            KnownHostsFileError::Write
        }
    })?;
    file.write_all(text.as_bytes())
        .map_err(|_| KnownHostsFileError::Write)?;
    file.sync_all().map_err(|_| KnownHostsFileError::Write)?;
    Ok(())
}
