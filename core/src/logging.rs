use std::{
    fs::{File, OpenOptions},
    io::{BufWriter, Write},
    path::Path,
};
use zeroize::Zeroizing;
use crate::log_tail::RecordingTail;
// The host chooses storage before a session opens. A failed factory never falls
// back to a plain file. Sinks receive only the existing redacted recording bytes.
pub trait LogSink: Write + Send { fn finish(self:Box<Self>)->std::io::Result<()>; }
pub trait LogFactory: Send + Sync {
    fn create(&self,session:uuid::Uuid)->std::io::Result<Box<dyn LogSink>>;
}
pub(crate) enum LogWriter { Plain(BufWriter<File>), Custom(Box<dyn LogSink>),
 #[cfg(all(test,windows,feature="private-log-probe"))] Fixture(crate::log_rotation_secure_fixture::LogWriter) }
impl LogWriter{
 fn write_all(&mut self,b:&[u8])->std::io::Result<()>{match self{Self::Plain(w)=>w.write_all(b),Self::Custom(w)=>w.write_all(b),#[cfg(all(test,windows,feature="private-log-probe"))]Self::Fixture(w)=>w.write_all(b)}}
 fn flush(&mut self)->std::io::Result<()>{match self{Self::Plain(w)=>w.flush(),Self::Custom(w)=>w.flush(),#[cfg(all(test,windows,feature="private-log-probe"))]Self::Fixture(w)=>w.flush()}}
 fn finish(self)->std::io::Result<()>{match self{Self::Plain(mut w)=>w.flush(),Self::Custom(w)=>w.finish(),#[cfg(all(test,windows,feature="private-log-probe"))]Self::Fixture(w)=>w.finish()}}
}
fn recorded_write(writer:&mut LogWriter,tail:&RecordingTail,bytes:&[u8])->std::io::Result<()>{writer.write_all(bytes)?;tail.append(bytes);Ok(())}
const MAX_SECRET_BYTES: usize = 20 * 1024;
/// Byte streaming redaction; bounded partial prefix retention. Never logs input/auth requests.
/// Unknown remote echo content cannot reliably be detected.
pub struct RedactingLog {
    writer: LogWriter,
    tail: RecordingTail,
    secrets: Vec<Zeroizing<Vec<u8>>>,
    pending: Zeroizing<Vec<u8>>,
    visibility: Vec<bool>,
    tracking_visibility: bool,
    paused: bool,
    started: bool,
}
impl RedactingLog {
    pub fn create(path: &Path, secret: Zeroizing<Vec<u8>>) -> std::io::Result<Self> {
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        let writer = BufWriter::with_capacity(16 * 1024, opts.open(path)?);
        Self::with_writer(LogWriter::Plain(writer),secret)
    }
    pub(crate) fn custom(writer:Box<dyn LogSink>,secret:Zeroizing<Vec<u8>>)->std::io::Result<Self>{Self::with_writer(LogWriter::Custom(writer),secret)}
    pub(crate) fn with_writer(writer:LogWriter,secret:Zeroizing<Vec<u8>>)->std::io::Result<Self>{
        let mut result = Self {
            writer,
            tail: RecordingTail::new(),
            secrets: Vec::new(),
            pending: Zeroizing::new(Vec::new()),
            visibility: Vec::new(),
            tracking_visibility: false,
            paused: false,
            started: false,
        };
        result.add_secret(secret)?;
        Ok(result)
    }
    pub(crate) fn recording_tail(&self)->RecordingTail{self.tail.clone()}
    pub fn add_secret(&mut self, secret: Zeroizing<Vec<u8>>) -> std::io::Result<()> {
        if secret.is_empty() {
            return Ok(());
        }
        if self.started
            || self.secrets.iter().map(|s| s.len()).sum::<usize>() + secret.len() > MAX_SECRET_BYTES
        {
            return Err(std::io::Error::other("redaction configuration invalid"));
        }
        if !self.secrets.iter().any(|s| s[..] == secret[..]) {
            self.secrets.push(secret)
        }
        Ok(())
    }
    pub fn output(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.started = true;
        if self.secrets.is_empty() {
            return if self.paused {
                Ok(())
            } else {
                recorded_write(&mut self.writer,&self.tail,bytes)
            };
        }
        self.pending.extend_from_slice(bytes);
        if self.tracking_visibility {
            self.visibility
                .extend(std::iter::repeat_n(!self.paused, bytes.len()));
        }
        self.flush_ready(false)
    }
    /// Pause is acknowledged only after earlier bytes are processed/flushed. Keep
    /// redaction-prefix state in memory and track byte provenance across pause.
    pub fn set_paused(&mut self, paused: bool) -> std::io::Result<()> {
        self.flush_ready(false)?;
        self.writer.flush()?;
        if paused && !self.tracking_visibility {
            // Default recording uses the original fast path without per-byte flags.
            // On first pause, retained pre-pause prefixes are all visible.
            self.visibility.resize(self.pending.len(), true);
            self.tracking_visibility = true;
        }
        self.paused = paused;
        Ok(())
    }
    fn write_visible(&mut self, range: std::ops::Range<usize>) -> std::io::Result<()> {
        if !self.tracking_visibility {
            return recorded_write(&mut self.writer,&self.tail,&self.pending[range]);
        }
        let mut start = range.start;
        while start < range.end {
            if !self.visibility[start] {
                start += 1;
                continue;
            }
            let mut end = start + 1;
            while end < range.end && self.visibility[end] {
                end += 1
            }
            recorded_write(&mut self.writer,&self.tail,&self.pending[start..end])?;
            start = end;
        }
        Ok(())
    }
    fn flush_ready(&mut self, finalizing: bool) -> std::io::Result<()> {
        let mut pos = 0;
        let mut plain_start = 0;
        while pos < self.pending.len() {
            let remaining = &self.pending[pos..];
            let partial = self
                .secrets
                .iter()
                .any(|s| s.len() > remaining.len() && s.starts_with(remaining));
            if partial {
                if !finalizing {
                    break;
                }
                self.write_visible(plain_start..pos)?;
                if !self.tracking_visibility || self.visibility[pos..].iter().any(|&v| v) {
                    recorded_write(&mut self.writer,&self.tail,b"[REDACTED_PARTIAL]")?;
                }
                pos = self.pending.len();
                plain_start = pos;
                break;
            }
            let full = self
                .secrets
                .iter()
                .filter(|s| remaining.starts_with(s))
                .map(|s| s.len())
                .max();
            if let Some(n) = full {
                self.write_visible(plain_start..pos)?;
                if !self.tracking_visibility || self.visibility[pos..pos + n].iter().any(|&v| v) {
                    recorded_write(&mut self.writer,&self.tail,b"[REDACTED]")?;
                }
                pos += n;
                plain_start = pos;
            } else {
                pos += 1;
            }
        }
        self.write_visible(plain_start..pos)?;
        self.pending.drain(..pos);
        if self.tracking_visibility {
            self.visibility.drain(..pos);
        }
        Ok(())
    }
    pub fn finish(mut self) -> std::io::Result<()> {
        self.flush_ready(true)?;
        self.writer.finish()
    }
}
