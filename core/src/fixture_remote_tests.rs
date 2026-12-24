use crate::session::{CHUNK, QUEUE_CAPACITY};
use crate::*;
use anyhow::{ensure, Context, Result};
use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::{Channel, ChannelId, Pty};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::{
    path::PathBuf,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex,
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::net::TcpStream;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;
const USER: &str = "fixture-user";
const PASSWORD: &str = "synthetic-g02-auth-secret";
const BURST_SIZE: usize = 1024 * 1024;
fn new_key() -> PrivateKey {
    PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap()
}
#[derive(Clone, Default)]
struct Events {
    accepts: Arc<AtomicUsize>,
    auth: Arc<AtomicUsize>,
    pty: Arc<Mutex<Vec<(String, u32, u32)>>>,
    resize: Arc<Mutex<Vec<(u32, u32)>>>,
    forward_target: Arc<Mutex<Option<SocketAddr>>>,
    direct_count: Arc<AtomicUsize>,
    remote_denied: Arc<std::sync::atomic::AtomicBool>,
    cancel_denied: Arc<std::sync::atomic::AtomicBool>,
    unsolicited_rejected: Arc<AtomicUsize>,
}
struct Server {
    events: Events,
    client_key: PublicKey,
    pty_ok: bool,
    interactive_round: usize,
    remote_listeners: HashMap<u16, (CancellationToken, tokio::task::JoinHandle<()>)>,
    terminal_channels: std::collections::HashSet<ChannelId>,
}
impl russh::server::Handler for Server {
    type Error = anyhow::Error;
    async fn auth_password(&mut self, user: &str, pw: &str) -> Result<Auth> {
        self.events.auth.fetch_add(1, Ordering::SeqCst);
        Ok(if user == USER && pw == PASSWORD {
            Auth::Accept
        } else {
            Auth::Reject {
                proceed_with_methods: None,
                partial_success: false,
            }
        })
    }
    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth> {
        self.events.auth.fetch_add(1, Ordering::SeqCst);
        Ok(if user == USER && key.public_key == &self.client_key {
            Auth::Accept
        } else {
            Auth::Reject {
                proceed_with_methods: None,
                partial_success: false,
            }
        })
    }
    async fn auth_keyboard_interactive<'a>(
        &'a mut self,
        user: &str,
        _: &str,
        response: Option<russh::server::Response<'a>>,
    ) -> Result<Auth> {
        use std::borrow::Cow;
        if user != USER {
            return Ok(Auth::reject());
        }
        let answers = response.map(|r| r.collect::<Vec<_>>());
        match (self.interactive_round, answers) {
            (0, None) => {
                self.interactive_round = 1;
                Ok(Auth::Partial {
                    name: Cow::Borrowed("fixture stage 1"),
                    instructions: Cow::Borrowed("synthetic only"),
                    prompts: Cow::Owned(vec![
                        (Cow::Borrowed("Password-like:"), false),
                        (Cow::Borrowed("Label:"), true),
                    ]),
                })
            }
            (1, Some(a))
                if a.len() == 2
                    && a[0].as_ref() == b"fixture-interactive-secret"
                    && a[1].as_ref() == b"fixture-label" =>
            {
                self.interactive_round = 2;
                Ok(Auth::Partial {
                    name: Cow::Borrowed("fixture stage 2"),
                    instructions: Cow::Borrowed("synthetic code"),
                    prompts: Cow::Owned(vec![(Cow::Borrowed("Code:"), false)]),
                })
            }
            (2, Some(a)) if a.len() == 1 && a[0].as_ref() == b"fixture-interactive-secret-long" => {
                self.events.auth.fetch_add(1, Ordering::SeqCst);
                Ok(Auth::Accept)
            }
            _ => Ok(Auth::reject()),
        }
    }
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        origin: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<()> {
        let Ok(ip) = host.parse::<std::net::IpAddr>() else {
            return Ok(());
        };
        let Ok(port) = u16::try_from(port) else {
            return Ok(());
        };
        let target = SocketAddr::new(ip, port);
        if !target.ip().is_loopback()
            || !origin
                .parse::<std::net::IpAddr>()
                .is_ok_and(|x| x.is_loopback())
            || *self.events.forward_target.lock().unwrap() != Some(target)
        {
            return Ok(());
        }
        let Ok(stream) = TcpStream::connect(target).await else {
            return Ok(());
        };
        self.events.direct_count.fetch_add(1, Ordering::SeqCst);
        reply.accept().await;
        tokio::spawn(fixture_relay(stream, channel, CancellationToken::new()));
        Ok(())
    }
    async fn tcpip_forward(
        &mut self,
        address: &str,
        port: &mut u32,
        s: &mut Session,
    ) -> Result<bool> {
        if address != "127.0.0.1" || self.events.remote_denied.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let Ok(p) = u16::try_from(*port) else {
            return Ok(false);
        };
        let Ok(listener) = TcpListener::bind(("127.0.0.1", p)).await else {
            return Ok(false);
        };
        let bound = listener.local_addr()?;
        *port = bound.port().into();
        let handle = s.handle();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                let result =
                    tokio::select! {biased;_=token.cancelled()=>return,r=listener.accept()=>r};
                let Ok((stream, peer)) = result else { return };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let handle = handle.clone();
                let token = token.clone();
                tokio::spawn(async move {
                    let result = tokio::select! {biased;_=token.cancelled()=>return,r=handle.channel_open_forwarded_tcpip("127.0.0.1",bound.port().into(),peer.ip().to_string(),peer.port().into())=>r};
                    if let Ok(c) = result {
                        fixture_relay(stream, c, token).await;
                    }
                });
            }
        });
        self.remote_listeners.insert(bound.port(), (cancel, task));
        Ok(true)
    }
    async fn cancel_tcpip_forward(
        &mut self,
        address: &str,
        port: u32,
        _: &mut Session,
    ) -> Result<bool> {
        println!("fixture remote cancel requested port={port}, address={address}");
        if address != "127.0.0.1" || self.events.cancel_denied.load(Ordering::SeqCst) {
            return Ok(false);
        }
        let Ok(port) = u16::try_from(port) else {
            return Ok(false);
        };
        if let Some((token, task)) = self.remote_listeners.remove(&port) {
            token.cancel();
            let _ = task.await;
            println!("fixture remote listener ended");
            Ok(true)
        } else {
            Ok(false)
        }
    }
    async fn channel_open_session(
        &mut self,
        channel: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<()> {
        self.terminal_channels.insert(channel.id());
        reply.accept().await;
        Ok(())
    }
    async fn pty_request(
        &mut self,
        id: ChannelId,
        term: &str,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &[(Pty, u32)],
        s: &mut Session,
    ) -> Result<()> {
        self.events
            .pty
            .lock()
            .unwrap()
            .push((term.into(), cols, rows));
        if self.pty_ok {
            s.channel_success(id)?;
        } else {
            s.channel_failure(id)?;
        }
        Ok(())
    }
    async fn shell_request(&mut self, id: ChannelId, s: &mut Session) -> Result<()> {
        let early = self
            .events
            .pty
            .lock()
            .unwrap()
            .last()
            .map(|p| p.0 == "vt100")
            .unwrap_or(false);
        if early {
            s.data(id, b"early-before-shell-ack".to_vec())?;
        }
        s.channel_success(id)?;
        Ok(())
    }
    async fn window_change_request(
        &mut self,
        _: ChannelId,
        cols: u32,
        rows: u32,
        _: u32,
        _: u32,
        _: &mut Session,
    ) -> Result<()> {
        self.events.resize.lock().unwrap().push((cols, rows));
        Ok(())
    }
    async fn data(&mut self, id: ChannelId, data: &[u8], s: &mut Session) -> Result<()> {
        if !self.terminal_channels.contains(&id) {
            return Ok(());
        }
        if data == b"burst" {
            let payload: Vec<u8> = (0..BURST_SIZE).map(|i| (i % 251) as u8).collect();
            s.data(id, payload)?;
        } else if data == b"secret-split" {
            let a = PASSWORD.as_bytes();
            s.data(id, a[..8].to_vec())?;
            s.data(id, a[8..].to_vec())?;
        } else if data == b"interactive-echo" {
            s.data(id, b"fixture-inter".to_vec())?;
            s.data(
                id,
                b"active-secret;fixture-label;fixture-interactive-secret".to_vec(),
            )?;
            s.data(id, b"-long".to_vec())?;
        } else if data == b"unsolicited-forward" {
            let handle = s.handle();
            let events = self.events.clone();
            tokio::spawn(async move {
                if handle
                    .channel_open_forwarded_tcpip("127.0.0.1", 65000, "127.0.0.1", 12345)
                    .await
                    .is_err()
                {
                    events.unsolicited_rejected.fetch_add(1, Ordering::SeqCst);
                }
            });
        } else if data == b"remote-close" {
            s.close(id)?;
        } else {
            s.data(id, data.to_vec())?;
        }
        Ok(())
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        for (_, (cancel, task)) in self.remote_listeners.drain() {
            cancel.cancel();
            task.abort();
        }
    }
}
struct Fixture {
    endpoint: Endpoint,
    host: Arc<Mutex<PrivateKey>>,
    events: Events,
    task: tokio::task::JoinHandle<()>,
}
impl Fixture {
    async fn start(client_key: PublicKey, pty_ok: bool) -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        ensure!(addr.ip().is_loopback());
        let endpoint = Endpoint::new("127.0.0.1", addr.port())?;
        let host = Arc::new(Mutex::new(new_key()));
        let h = host.clone();
        let events = Events::default();
        let e = events.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, peer)) = listener.accept().await {
                if !peer.ip().is_loopback() {
                    continue;
                }
                e.accepts.fetch_add(1, Ordering::SeqCst);
                let k = h.lock().unwrap().clone();
                let e = e.clone();
                let client_key = client_key.clone();
                let conf = Arc::new(russh::server::Config {
                    keys: vec![k],
                    auth_rejection_time: Duration::from_millis(5),
                    auth_rejection_time_initial: Some(Duration::from_millis(0)),
                    ..Default::default()
                });
                tokio::spawn(async move {
                    if let Ok(run) = russh::server::run_stream(
                        conf,
                        stream,
                        Server {
                            events: e,
                            client_key,
                            pty_ok,
                            interactive_round: 0,
                            remote_listeners: HashMap::new(),
                            terminal_channels: std::collections::HashSet::new(),
                        },
                    )
                    .await
                    {
                        let _ = run.await;
                    }
                });
            }
        });
        Ok(Self {
            endpoint,
            host,
            events,
            task,
        })
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.task.abort();
    }
}
fn workspace() -> PathBuf {
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("test-evidence")
        .join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&p).unwrap();
    p
}
fn cfg(endpoint: Endpoint) -> SessionConfig {
    SessionConfig {
        key: SessionKey {
            endpoint,
            username: USER.into(),
        },
        term: "xterm-256color".into(),
        cols: 80,
        rows: 24,
        connect_timeout: Duration::from_secs(5),
        keepalive: Some(Duration::from_secs(10)),
        inactivity_timeout: None,
        environment: Vec::new(),
        trust_once: None,
        proxy: None,
    }
}
fn password() -> AuthMaterial {
    AuthMaterial::Password(Zeroizing::new(PASSWORD.to_string()))
}
async fn wait_state(h: &SessionHandle, expected: impl Fn(&SessionState) -> bool) -> SessionState {
    let mut w = h.states();
    tokio::time::timeout(Duration::from_secs(10), async move {
        loop {
            let s = w.borrow().clone();
            if expected(&s) {
                return s;
            }
            w.changed().await.unwrap()
        }
    })
    .await
    .unwrap_or_else(|_| panic!("state timeout: {:?}", h.state()))
}
fn terminal(s: &SessionState) -> bool {
    matches!(
        s,
        SessionState::HostKeyApprovalRequired(_)
            | SessionState::HostKeyChanged { .. }
            | SessionState::Failed(_)
            | SessionState::Closed
            | SessionState::Cancelled
    )
}
async fn approve_unknown(m: &SessionManager, t: &TrustStore, c: &SessionConfig) -> TrustChallenge {
    let h = m.open(c.clone(), password()).unwrap().handle();
    let s = wait_state(&h, terminal).await;
    if let SessionState::HostKeyApprovalRequired(ch) = s {
        let mut wrong = ch.clone();
        wrong.fingerprint = "bogus".into();
        assert!(t.approve(&wrong).is_err());
        assert!(t.approve(&ch).is_ok());
        assert!(t.approve(&ch).is_err());
        ch
    } else {
        panic!("expected trust prompt, got {s:?}")
    }
}
async fn active(h: &SessionHandle) {
    let s = wait_state(h, |s| {
        *s == SessionState::Stage(Stage::Active) || terminal(s)
    })
    .await;
    assert_eq!(s, SessionState::Stage(Stage::Active))
}
async fn read_exact_output(
    rx: &mut tokio::sync::mpsc::Receiver<OutputChunk>,
    len: usize,
    next: &mut u64,
) -> Vec<u8> {
    let mut data = Vec::new();
    tokio::time::timeout(Duration::from_secs(12), async {
        while data.len() < len {
            let ch = rx.recv().await.expect("output closed");
            assert_eq!(ch.sequence, *next);
            *next += 1;
            assert!(ch.bytes.len() <= CHUNK);
            data.extend_from_slice(&ch.bytes);
        }
    })
    .await
    .expect("output timeout");
    assert_eq!(data.len(), len);
    data
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn trust_password_pty_dedup_resize_backpressure_redaction_disconnect() -> Result<()> {
    let start = std::time::Instant::now();
    let client = new_key();
    let f = Fixture::start(client.public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    let ch = approve_unknown(&m, &trust, &c).await;
    assert_eq!(
        f.events.auth.load(Ordering::SeqCst),
        0,
        "unknown key must not auth"
    );
    // Reopen SQLite to prove trust persistence independently of manager memory.
    let reopened = TrustStore::open(p.join("known.sqlite"))?;
    assert_eq!(
        reopened.inspect(&f.endpoint, f.host.lock().unwrap().public_key())?,
        TrustDecision::Known
    );
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    let count = f.events.accepts.load(Ordering::SeqCst);
    match m.open(c.clone(), password())? {
        OpenResult::Existing(other) => assert_eq!(other.id(), h.id()),
        _ => panic!("duplicate connection"),
    }
    assert_eq!(f.events.accepts.load(Ordering::SeqCst), count);
    assert_eq!(
        f.events.pty.lock().unwrap().as_slice(),
        &[("xterm-256color".into(), 80, 24)]
    );
    let mut out = h.take_output().unwrap();
    assert!(h.take_output().is_none());
    let mut seq = 0;
    h.resize(132, 40)?;
    h.input(b"hello".to_vec())?;
    assert_eq!(read_exact_output(&mut out, 5, &mut seq).await, b"hello");
    assert_eq!(f.events.resize.lock().unwrap().as_slice(), &[(132, 40)]);
    h.input(b"secret-split".to_vec())?;
    let output = read_exact_output(&mut out, PASSWORD.len(), &mut seq).await;
    assert_eq!(output, PASSWORD.as_bytes());
    let burst_start = std::time::Instant::now();
    h.input(b"burst".to_vec())?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let observed = out.len();
    assert!(observed <= QUEUE_CAPACITY);
    let payload = read_exact_output(&mut out, BURST_SIZE, &mut seq).await;
    assert!(payload
        .iter()
        .enumerate()
        .all(|(i, b)| *b == (i % 251) as u8));
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&payload);
    println!(
        "PERF synthetic SHA256={}",
        digest
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
    );
    println!("PERF synthetic burst bytes={BURST_SIZE} held_consumer_ms=200 observed_output_queue={observed}/{QUEUE_CAPACITY} chunks_max={CHUNK} elapsed_ms={}",burst_start.elapsed().as_millis());
    let log_path = h.log_path().to_owned();
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    let log = std::fs::read(log_path)?;
    assert!(!log
        .windows(PASSWORD.len())
        .any(|w| w == PASSWORD.as_bytes()));
    assert!(log.windows(10).any(|w| w == b"[REDACTED]"));
    let old = ch.fingerprint.clone();
    *f.host.lock().unwrap() = new_key();
    let changed = m.open(c.clone(), password())?.handle();
    match wait_state(&changed, terminal).await {
        SessionState::HostKeyChanged {
            previous,
            presented,
            ..
        } => {
            assert_eq!(previous, old);
            assert_ne!(presented, old)
        }
        s => panic!("expected hard block: {s:?}"),
    }
    assert_eq!(
        f.events.auth.load(Ordering::SeqCst),
        1,
        "changed host must not authenticate"
    );
    assert!(matches!(
        trust.inspect(&f.endpoint, f.host.lock().unwrap().public_key())?,
        TrustDecision::Changed { .. }
    ));
    println!("PASS trust first/reject stale/approve/reopen, exact changed-key hard block, password, PTY, resize, dedup, bounded 1MiB output and redacted log; elapsed_ms={}",start.elapsed().as_millis());
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn wrong_password_public_key_and_remote_close() -> Result<()> {
    let key = new_key();
    let f = Fixture::start(key.public_key().clone(), true).await?;
    let p = workspace();
    let t = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(t.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &t, &c).await;
    let h = m
        .open(
            c.clone(),
            AuthMaterial::Password(Zeroizing::new("incorrect-synthetic".into())),
        )?
        .handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Authentication)
    );
    let wrong_key = m
        .open(c.clone(), AuthMaterial::PrivateKey(Arc::new(new_key())))?
        .handle();
    assert_eq!(
        wait_state(&wrong_key, terminal).await,
        SessionState::Failed(Failure::Authentication)
    );
    let h = m.open(c, AuthMaterial::PrivateKey(Arc::new(key)))?.handle();
    active(&h).await;
    let _rx = h.take_output();
    h.input(b"remote-close".to_vec())?;
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    println!("PASS wrong password, wrong Ed25519 key rejection, Ed25519 in-memory auth, remote channel close");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn explicit_reject_and_pty_refusal() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), false).await?;
    let p = workspace();
    let t = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(t.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    let h = m.open(c.clone(), password())?.handle();
    let ch = match wait_state(&h, terminal).await {
        SessionState::HostKeyApprovalRequired(ch) => ch,
        s => panic!("{s:?}"),
    };
    t.reject(&ch)?;
    assert!(t.approve(&ch).is_err());
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
    approve_unknown(&m, &t, &c).await;
    let h = m.open(c, password())?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Channel)
    );
    println!("PASS explicit trust rejection and refused PTY fail closed");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn cancel_timeout_transport_error() -> Result<()> {
    let p = workspace();
    let t = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(t, p.join("logs"))?;
    let l = TcpListener::bind(("127.0.0.1", 0)).await?;
    let ep = Endpoint::new("127.0.0.1", l.local_addr()?.port())?;
    let job = tokio::spawn(async move {
        let _socket = l.accept().await.unwrap().0;
        tokio::time::sleep(Duration::from_secs(15)).await;
    });
    let h = m.open(cfg(ep.clone()), password())?.handle();
    tokio::time::sleep(Duration::from_millis(80)).await;
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Cancelled);
    job.abort();
    let l = TcpListener::bind(("127.0.0.1", 0)).await?;
    let ep = Endpoint::new("127.0.0.1", l.local_addr()?.port())?;
    let job = tokio::spawn(async move {
        let _socket = l.accept().await.unwrap().0;
        tokio::time::sleep(Duration::from_secs(15)).await;
    });
    let mut c = cfg(ep);
    c.connect_timeout = Duration::from_millis(150);
    let h = m.open(c, password())?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Timeout)
    );
    job.abort();
    let l = TcpListener::bind(("127.0.0.1", 0)).await?;
    let ep = Endpoint::new("127.0.0.1", l.local_addr()?.port())?;
    drop(l);
    let h = m.open(cfg(ep), password())?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Transport)
    );
    println!("PASS cancel stalled SSH, connect timeout, loopback refused transport error");
    Ok(())
}
#[test]
fn endpoint_validation_and_redaction_edges() -> Result<()> {
    assert_eq!(
        Endpoint::new("Example.TEST.", 22)?,
        Endpoint::new("example.test", 22)?
    );
    assert_eq!(Endpoint::new("[::1]", 22)?, Endpoint::new("::1", 22)?);
    for h in [
        "../invalid",
        "a/b",
        "a b",
        "-a",
        "a..b",
        "",
        "[[::1]]",
        "[::1",
        "[example.test]",
    ] {
        assert!(Endpoint::new(h, 22).is_err())
    }
    let p = workspace().join("redacted.log");
    let mut log = crate::logging::RedactingLog::create(&p, Zeroizing::new(b"token".to_vec()))?;
    for bytes in [
        b"a to".as_slice(),
        b"k".as_slice(),
        b"en token tail".as_slice(),
    ] {
        log.output(bytes)?
    }
    log.finish()?;
    assert_eq!(std::fs::read(p)?, b"a [REDACTED] [REDACTED] tail");
    let p = workspace().join("partial.log");
    let mut log = crate::logging::RedactingLog::create(&p, Zeroizing::new(b"token".to_vec()))?;
    log.output(b"x tok")?;
    log.finish()?;
    assert_eq!(std::fs::read(p)?, b"x [REDACTED_PARTIAL]");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn preserve_output_before_ack_cancel_full_and_consumer_drop() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let t = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(t.clone(), p.join("logs"))?;
    let mut c = cfg(f.endpoint.clone());
    c.term = "vt100".into();
    approve_unknown(&m, &t, &c).await;
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    let mut out = h.take_output().unwrap();
    let mut seq = 0;
    let banner = b"early-before-shell-ack";
    assert_eq!(
        read_exact_output(&mut out, banner.len(), &mut seq).await,
        banner
    );
    h.input(b"burst".to_vec())?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(out.len(), QUEUE_CAPACITY);
    let start = std::time::Instant::now();
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    assert!(start.elapsed() < Duration::from_secs(3));
    println!(
        "PASS early shell output preserved; cancellation while full output queue completed in {}ms",
        start.elapsed().as_millis()
    );
    let other = m.open(c, password())?.handle();
    active(&other).await;
    drop(other.take_output().unwrap());
    other.input(b"burst".to_vec())?;
    assert_eq!(
        wait_state(&other, terminal).await,
        SessionState::Failed(Failure::OutputConsumer)
    );
    println!("PASS dropped output consumer fails explicitly");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn five_concurrent_ssh_output_streams() -> Result<()> {
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let mut fixtures = Vec::new();
    let mut handles = Vec::new();
    for _ in 0..5 {
        let f = Fixture::start(new_key().public_key().clone(), true).await?;
        let c = cfg(f.endpoint.clone());
        approve_unknown(&manager, &trust, &c).await;
        let h = manager.open(c, password())?.handle();
        active(&h).await;
        fixtures.push(f);
        handles.push(h);
    }
    let started = std::time::Instant::now();
    for h in &handles {
        h.input(b"burst".to_vec())?
    }
    tokio::time::sleep(Duration::from_millis(100)).await;
    let mut tasks = Vec::new();
    for h in handles {
        let mut output = h.take_output().unwrap();
        let initial = output.len();
        assert!(initial <= QUEUE_CAPACITY);
        tasks.push(tokio::spawn(async move {
            let mut seq = 0;
            let payload = read_exact_output(&mut output, BURST_SIZE, &mut seq).await;
            assert!(payload
                .iter()
                .enumerate()
                .all(|(i, b)| *b == (i % 251) as u8));
            h.disconnect();
            assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
            initial
        }));
    }
    let mut max = 0;
    for t in tasks {
        max = max.max(t.await?)
    }
    println!("PERF five simultaneous streams exact bytes={} elapsed_ms={} max_observed_queue={max}/{}; fixture only, no product benchmark",BURST_SIZE*5,started.elapsed().as_millis(),QUEUE_CAPACITY);
    drop(fixtures);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn ecdsa_and_rsa_sha2_in_memory_auth() -> Result<()> {
    for algo in [
        Algorithm::Ecdsa {
            curve: russh::keys::EcdsaCurve::NistP256,
        },
        Algorithm::Rsa {
            hash: Some(russh::keys::HashAlg::Sha256),
        },
    ] {
        let key = PrivateKey::random(&mut rand::rng(), algo.clone())?;
        let f = Fixture::start(key.public_key().clone(), true).await?;
        let p = workspace();
        let trust = TrustStore::open(p.join("known.sqlite"))?;
        let m = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
        let c = cfg(f.endpoint.clone());
        approve_unknown(&m, &trust, &c).await;
        let h = m.open(c, AuthMaterial::PrivateKey(Arc::new(key)))?.handle();
        active(&h).await;
        let _out = h.take_output();
        h.disconnect();
        assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
        println!(
            "PASS synthetic in-memory private-key authentication {}",
            algo
        );
    }
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inactivity_timeout_closes_idle_transport() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let mut c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    c.keepalive = None;
    c.inactivity_timeout = Some(Duration::from_secs(1));
    let h = m.open(c, password())?.handle();
    active(&h).await;
    let _out = h.take_output();
    let result = wait_state(&h, terminal).await;
    assert!(matches!(result, SessionState::Failed(Failure::IdleTimeout)));
    println!("PASS configured no-activity timeout ended idle connection, result={result:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn keyboard_interactive_multiple_rounds_failure_cancel_and_redaction() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let t = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(t.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &t, &c).await;
    let (auth, mut prompts) = KeyboardAuth::channel();
    let h = m
        .open(c.clone(), AuthMaterial::KeyboardInteractive(auth))?
        .handle();
    let first = tokio::time::timeout(Duration::from_secs(4), prompts.recv())
        .await?
        .unwrap();
    assert_eq!(first.round, 1);
    assert_eq!(first.prompts.len(), 2);
    assert!(!first.prompts[0].echo);
    assert!(first.prompts[1].echo);
    first.answer(vec![
        Zeroizing::new("fixture-interactive-secret".to_string()),
        Zeroizing::new("fixture-label".to_string()),
    ])?;
    let second = tokio::time::timeout(Duration::from_secs(4), prompts.recv())
        .await?
        .unwrap();
    assert_eq!(second.round, 2);
    assert!(!second.prompts[0].echo);
    second.answer(vec![Zeroizing::new(
        "fixture-interactive-secret-long".to_string(),
    )])?;
    active(&h).await;
    let mut out = h.take_output().unwrap();
    let mut seq = 0;
    let remote = b"fixture-interactive-secret;fixture-label;fixture-interactive-secret-long";
    h.input(b"interactive-echo".to_vec())?;
    assert_eq!(
        read_exact_output(&mut out, remote.len(), &mut seq).await,
        remote
    );
    let log = h.log_path().to_owned();
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    assert_eq!(std::fs::read(log)?, b"[REDACTED];[REDACTED];[REDACTED]");
    let (auth, mut prompts) = KeyboardAuth::channel();
    let h = m
        .open(c.clone(), AuthMaterial::KeyboardInteractive(auth))?
        .handle();
    let first = tokio::time::timeout(Duration::from_secs(4), prompts.recv())
        .await?
        .unwrap();
    first.answer(vec![
        Zeroizing::new("wrong".into()),
        Zeroizing::new("fixture-label".into()),
    ])?;
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Authentication)
    );
    let (auth, mut prompts) = KeyboardAuth::channel();
    let h = m.open(c, AuthMaterial::KeyboardInteractive(auth))?.handle();
    let prompt = tokio::time::timeout(Duration::from_secs(4), prompts.recv())
        .await?
        .unwrap();
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Cancelled);
    assert!(prompt
        .answer(vec![
            Zeroizing::new("late".into()),
            Zeroizing::new("late".into())
        ])
        .is_err());
    println!("PASS real multi-round keyboard interactive 2+1 prompts, echo flags, wrong response, cancellation, overlapping secret redaction");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn encrypted_key_file_import_and_real_auth() -> Result<()> {
    let key = new_key();
    let p = workspace();
    assert!(matches!(
        import_key_file(&p, None),
        Err(KeyImportError::Read)
    ));
    let encrypted = key.encrypt(&mut rand::rng(), b"synthetic-file-pass")?;
    let file = p.join("synthetic-encrypted-key");
    std::fs::write(
        &file,
        encrypted
            .to_openssh(russh::keys::ssh_key::LineEnding::LF)?
            .as_bytes(),
    )?;
    assert!(matches!(
        import_key_file(&file, Some(Zeroizing::new("wrong".into()))),
        Err(KeyImportError::Decode)
    ));
    assert!(matches!(
        import_key_file(&file, None),
        Err(KeyImportError::Decode)
    ));
    let imported = import_key_file(&file, Some(Zeroizing::new("synthetic-file-pass".into())))?;
    assert_eq!(imported.public_key(), key.public_key());
    let malformed = p.join("malformed");
    std::fs::write(&malformed, b"not a private key")?;
    assert!(matches!(
        import_key_file(&malformed, None),
        Err(KeyImportError::Decode)
    ));
    let oversized = p.join("oversized");
    std::fs::File::create(&oversized)?.set_len((crate::auth::MAX_KEY_FILE + 1) as u64)?;
    assert!(matches!(
        import_key_file(&oversized, None),
        Err(KeyImportError::TooLarge)
    ));
    let f = Fixture::start(key.public_key().clone(), true).await?;
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let h = m.open(c, AuthMaterial::PrivateKey(imported))?.handle();
    active(&h).await;
    let _out = h.take_output();
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    // Remove only generated test fixtures, not user key material.
    std::fs::remove_file(&file)?;
    std::fs::remove_file(malformed)?;
    std::fs::remove_file(oversized)?;
    println!("PASS generated encrypted OpenSSH selected-file import, missing/wrong passphrase, malformed/oversized rejection and actual SSH auth");
    Ok(())
}

async fn read_agent_frame<S: tokio::io::AsyncRead + Unpin>(s: &mut S) -> Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;
    let n = s.read_u32().await? as usize;
    ensure!(n > 0 && n <= 256 * 1024);
    let mut b = vec![0; n];
    s.read_exact(&mut b).await?;
    Ok(b)
}
async fn write_agent_frame<S: tokio::io::AsyncWrite + Unpin>(s: &mut S, b: &[u8]) -> Result<()> {
    use tokio::io::AsyncWriteExt;
    s.write_u32(b.len() as u32).await?;
    s.write_all(b).await?;
    s.flush().await?;
    Ok(())
}
fn agent_string<'a>(data: &mut &'a [u8]) -> Option<&'a [u8]> {
    let n = u32::from_be_bytes(data.get(..4)?.try_into().ok()?) as usize;
    let part = data.get(4..4usize.checked_add(n)?)?;
    *data = data.get(4 + n..)?;
    Some(part)
}
async fn synthetic_agent(
    key: &PrivateKey,
    host: PublicKey,
    allow_binding: bool,
) -> Result<(AgentAuth, Arc<AtomicUsize>, Arc<AtomicUsize>)> {
    use russh::keys::agent::{client::AgentClient, server};
    let (backend, server_stream) = tokio::io::duplex(256 * 1024);
    tokio::spawn(async move {
        let _ = server::serve(futures::stream::iter([Ok(server_stream)]), ()).await;
    });
    let mut agent = AgentClient::connect(backend);
    agent.add_identity(key, &[]).await?;
    let mut backend = agent.into_inner();
    let (front, mut proxy) = tokio::io::duplex(256 * 1024);
    let signs = Arc::new(AtomicUsize::new(0));
    let signs_proxy = signs.clone();
    let binds = Arc::new(AtomicUsize::new(0));
    let binds_proxy = binds.clone();
    let expected = host.to_bytes()?;
    // Test-only session-bind shim: checks framing, verified fixture host identity and direct bit.
    // russh's synthetic agent does not implement the OpenSSH extension; real OS agent constraints are not claimed tested.
    tokio::spawn(async move {
        let mut bound = false;
        while let Ok(frame) = read_agent_frame(&mut proxy).await {
            let reply = if frame[0] == 27 {
                let mut rest = &frame[1..];
                let ext = agent_string(&mut rest);
                let key = agent_string(&mut rest);
                let sid = agent_string(&mut rest);
                let sig = agent_string(&mut rest);
                let valid = ext == Some(b"session-bind@openssh.com".as_slice())
                    && key == Some(expected.as_slice())
                    && sid.is_some_and(|s| !s.is_empty())
                    && sig.is_some_and(|s| !s.is_empty())
                    && rest == [0];
                bound = allow_binding && valid;
                if bound {
                    binds_proxy.fetch_add(1, Ordering::SeqCst);
                    vec![6]
                } else {
                    vec![5]
                }
            } else if !bound {
                vec![5]
            } else {
                if frame[0] == 13 {
                    signs_proxy.fetch_add(1, Ordering::SeqCst);
                }
                if write_agent_frame(&mut backend, &frame).await.is_err() {
                    break;
                }
                match read_agent_frame(&mut backend).await {
                    Ok(b) => b,
                    Err(_) => break,
                }
            };
            if write_agent_frame(&mut proxy, &reply).await.is_err() {
                break;
            }
        }
    });
    Ok((
        AgentAuth::from_stream(front, key.public_key().clone()),
        signs,
        binds,
    ))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn secure_selected_agent_signing_and_binding_refusal() -> Result<()> {
    let key = new_key();
    let f = Fixture::start(key.public_key().clone(), true).await?;
    let p = workspace();
    let t = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new_fixture_remote(t.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &t, &c).await;
    let host = f.host.lock().unwrap().public_key().clone();
    let (agent, signs, binds) = synthetic_agent(&key, host.clone(), true).await?;
    let h = m.open(c.clone(), AuthMaterial::Agent(agent))?.handle();
    active(&h).await;
    assert_eq!(binds.load(Ordering::SeqCst), 1);
    assert!(signs.load(Ordering::SeqCst) > 0);
    let _out = h.take_output();
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    let (agent, signs, binds) = synthetic_agent(&key, host, false).await?;
    let h = m.open(c, AuthMaterial::Agent(agent))?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Agent)
    );
    assert_eq!(signs.load(Ordering::SeqCst), 0);
    assert_eq!(binds.load(Ordering::SeqCst), 0);
    println!("PASS selected synthetic agent actually signs SSH auth; session-bind tested with framed shim and fail-closed refusal, no actual OS agent or destination constraint claim");
    Ok(())
}

async fn fixture_relay(stream: TcpStream, mut channel: Channel<Msg>, cancel: CancellationToken) {
    let (mut tcp_r, mut tcp_w) = stream.into_split();
    {
        let mut ssh_w = channel.make_writer();
        let mut ssh_r = channel.make_reader();
        let _ = tokio::select! {biased;_=cancel.cancelled()=>Ok(0),r=tokio::io::copy(&mut ssh_r,&mut tcp_w)=>r,r=tokio::io::copy(&mut tcp_r,&mut ssh_w)=>r};
    }
    let _ = tokio::time::timeout(Duration::from_secs(1), channel.close()).await;
}
struct EchoFixture {
    addr: SocketAddr,
    task: tokio::task::JoinHandle<()>,
    cancel: CancellationToken,
}
impl EchoFixture {
    async fn start() -> Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        let task = tokio::spawn(async move {
            loop {
                let result =
                    tokio::select! {biased;_=token.cancelled()=>return,r=listener.accept()=>r};
                let Ok((mut stream, peer)) = result else {
                    return;
                };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let token = token.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    loop {
                        let r = tokio::select! {biased;_=token.cancelled()=>return,r=stream.read(&mut buf)=>r};
                        let Ok(n) = r else { return };
                        if n == 0 {
                            return;
                        }
                        if stream.write_all(&buf[..n]).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        Ok(Self { addr, task, cancel })
    }
}
impl Drop for EchoFixture {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}
async fn echo_probe(stream: &mut TcpStream, len: usize) -> Result<()> {
    let bytes: Vec<u8> = (0..len).map(|n| (n % 251) as u8).collect();
    tokio::time::timeout(Duration::from_secs(5), stream.write_all(&bytes)).await??;
    let mut echoed = vec![0; len];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut echoed)).await??;
    ensure!(echoed == bytes);
    Ok(())
}
async fn closed_listener(addr: SocketAddr) {
    // Only previously bound loopback test listener; no external connection.
    let start = std::time::Instant::now();
    loop {
        if TcpStream::connect(addr).await.is_err() {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "listener still open: {addr}"
        );
        tokio::time::sleep(Duration::from_millis(30)).await;
    }
}
async fn socks_connect(listener: SocketAddr, target: SocketAddr) -> Result<(TcpStream, u8)> {
    let mut stream = TcpStream::connect(listener).await?;
    stream.write_all(&[5, 1, 0]).await?;
    let mut method = [0; 2];
    stream.read_exact(&mut method).await?;
    ensure!(method == [5, 0]);
    let std::net::IpAddr::V4(ip) = target.ip() else {
        anyhow::bail!("fixture only ipv4")
    };
    let mut req = vec![5, 1, 0, 1];
    req.extend(ip.octets());
    req.extend(target.port().to_be_bytes());
    stream.write_all(&req).await?;
    let mut result = [0; 10];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut result)).await??;
    ensure!(result[0] == 5);
    Ok((stream, result[1]))
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_local_remote_dynamic_and_teardown() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let echo = EchoFixture::start().await?;
    *f.events.forward_target.lock().unwrap() = Some(echo.addr);
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    let _out = h.take_output();
    // Non-loopback addresses are validated without binding or connecting.
    assert_eq!(
        h.start_forward(ForwardSpec::Local {
            bind: "0.0.0.0:0".parse()?,
            target: echo.addr
        })
        .await,
        Err(ForwardError::ScopeDenied)
    );
    assert_eq!(
        h.start_forward(ForwardSpec::Local {
            bind: "127.0.0.1:0".parse()?,
            target: "192.0.2.1:22".parse()?
        })
        .await,
        Err(ForwardError::ScopeDenied)
    );
    assert_eq!(
        h.start_forward(ForwardSpec::dynamic(vec![])).await,
        Err(ForwardError::ScopeDenied)
    );
    let l = h.start_forward(ForwardSpec::local(echo.addr)).await?;
    assert!(l.bound.ip().is_loopback());
    assert_ne!(l.bound.port(), 0);
    assert_eq!(
        h.start_forward(ForwardSpec::Local {
            bind: l.bound,
            target: echo.addr
        })
        .await,
        Err(ForwardError::Bind)
    );
    let mut local = TcpStream::connect(l.bound).await?;
    echo_probe(&mut local, 65536).await?;
    let remote = h.start_forward(ForwardSpec::remote(echo.addr)).await?;
    assert!(remote.bound.ip().is_loopback());
    let mut reverse = TcpStream::connect(remote.bound).await?;
    echo_probe(&mut reverse, 65536).await?;
    let dynamic = h
        .start_forward(ForwardSpec::dynamic(vec![echo.addr]))
        .await?;
    let (mut socks, code) = socks_connect(dynamic.bound, echo.addr).await?;
    assert_eq!(code, 0);
    echo_probe(&mut socks, 65536).await?;
    let count = f.events.direct_count.load(Ordering::SeqCst);
    let denied = SocketAddr::from(([127, 0, 0, 1], if echo.addr.port() == 1 { 2 } else { 1 }));
    let (_, code) = socks_connect(dynamic.bound, denied).await?;
    assert_eq!(code, 2);
    assert_eq!(f.events.direct_count.load(Ordering::SeqCst), count);
    assert_eq!(h.forwards().await?.len(), 3);
    h.stop_forward(remote.id).await.context("remote stop")?;
    println!("remote listener stopped");
    closed_listener(remote.bound).await;
    h.stop_forward(l.id).await.context("local stop")?;
    println!("local listener stopped");
    closed_listener(l.bound).await;
    assert_eq!(h.forwards().await?.len(), 1);
    assert_eq!(h.stop_forward(l.id).await, Err(ForwardError::NotFound));
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    closed_listener(dynamic.bound).await;
    println!("PASS real local/direct channel, remote forwarded TCP, SOCKS5 dynamic exact allowlist echo 3x65536 bytes; denied destination, non-loopback, port conflict, normal remote-first stop + session cleanup");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn remote_server_refusal_and_cancel_fail_closed() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let echo = EchoFixture::start().await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    let _out = h.take_output();
    f.events.remote_denied.store(true, Ordering::SeqCst);
    assert_eq!(
        h.start_forward(ForwardSpec::remote(echo.addr)).await,
        Err(ForwardError::ServerDenied)
    );
    assert_eq!(h.state(), SessionState::Stage(Stage::Active));
    f.events.remote_denied.store(false, Ordering::SeqCst);
    let r = h.start_forward(ForwardSpec::remote(echo.addr)).await?;
    f.events.cancel_denied.store(true, Ordering::SeqCst);
    assert_eq!(
        h.stop_forward(r.id).await,
        Err(ForwardError::CleanupUnconfirmed)
    );
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::ForwardCleanup)
    );
    closed_listener(r.bound).await;
    println!("PASS explicit remote-forward server refusal; cancel refusal fails closed and fixture listener is gone after session termination");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsolicited_server_channel_rejected() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    let _out = h.take_output();
    h.input(b"unsolicited-forward".to_vec())?;
    tokio::time::timeout(Duration::from_secs(3), async {
        while f.events.unsolicited_rejected.load(Ordering::SeqCst) == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await
        }
    })
    .await?;
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    println!("PASS unsolicited remote forwarding channel rejected without local connection");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn known_local_first_remote_cancel_safety_regression() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let echo = EchoFixture::start().await?;
    *f.events.forward_target.lock().unwrap() = Some(echo.addr);
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    let _out = h.take_output();
    let l = h.start_forward(ForwardSpec::local(echo.addr)).await?;
    let mut local = TcpStream::connect(l.bound).await?;
    echo_probe(&mut local, 65536).await?;
    let r = h.start_forward(ForwardSpec::remote(echo.addr)).await?;
    let mut reverse = TcpStream::connect(r.bound).await?;
    echo_probe(&mut reverse, 65536).await?;
    h.stop_forward(l.id).await?;
    closed_listener(l.bound).await;
    match h.stop_forward(r.id).await {
        Ok(()) => {
            closed_listener(r.bound).await;
            h.disconnect();
            assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
            println!("LOCAL_FIRST normal cancel succeeded this run; repeated/vendor verification still required")
        }
        Err(ForwardError::CleanupUnconfirmed) => {
            assert_eq!(
                wait_state(&h, terminal).await,
                SessionState::Failed(Failure::ForwardCleanup)
            );
            closed_listener(r.bound).await;
            println!("KNOWN_DEFECT local-first remote cancel acknowledgment timeout; fail-closed session terminated and fixture listener gone. Safety assertion only; normal arbitrary stop order NOT PASS.")
        }
        Err(e) => panic!("unexpected forwarding result {e:?}"),
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn experimental_remote_disconnect_full_output_queue_listener_absent() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let echo = EchoFixture::start().await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new_fixture_remote(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    let rx = h.take_output().unwrap();
    let remote = h.start_forward(ForwardSpec::remote(echo.addr)).await?;
    let mut reverse = TcpStream::connect(remote.bound).await?;
    echo_probe(&mut reverse, 65536).await?;
    h.input(b"burst".to_vec())?;
    tokio::time::timeout(Duration::from_secs(5), async {
        while rx.len() < QUEUE_CAPACITY {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await?;
    h.disconnect();
    let s = wait_state(&h, terminal).await;
    ensure!(
        matches!(
            s,
            SessionState::Closed | SessionState::Failed(Failure::ForwardCleanup)
        ),
        "unexpected {s:?}"
    );
    closed_listener(remote.bound).await;
    println!("EXPERIMENT remote listener independently absent after cancellation under full queue: {s:?}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn fixture_only_remote_default_still_disabled() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let echo = EchoFixture::start().await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    assert_eq!(
        h.start_forward(ForwardSpec::remote(echo.addr)).await,
        Err(ForwardError::RemoteDisabled)
    );
    h.disconnect();
    wait_state(&h, terminal).await;
    let fixture = SessionManager::new_fixture_remote(trust, p.join("fixture-logs"))?;
    let outside = cfg(Endpoint::new("192.0.2.1", 22)?);
    assert!(matches!(
        fixture.open(outside, password()),
        Err(Failure::InvalidConfig)
    ));
    let mut proxied = cfg(f.endpoint.clone());
    proxied.proxy = Some(ProxyConfig {
        kind: ProxyKind::HttpConnect,
        proxy: "127.0.0.1:1234".parse()?,
    });
    assert!(matches!(
        fixture.open(proxied, password()),
        Err(Failure::InvalidConfig)
    ));
    println!("V07 private test-only constructor required; default remote rejected even in unit build; external/proxy fixture route rejected before I/O");
    Ok(())
}

#[cfg(windows)]
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn credential_provider_native_dummy_real_ssh_auth_and_delete() -> Result<()> {
    use crate::credentials::{CredentialError, WindowsCredentialVault};
    struct Guard<'a>(&'a WindowsCredentialVault, CredentialRef);
    impl Drop for Guard<'_> {
        fn drop(&mut self) {
            let _ = self.0.delete(&self.1);
        }
    }
    let v = WindowsCredentialVault::new_fixture()?;
    let r = match v.save(Zeroizing::new(PASSWORD.to_string())) {
        Ok(r) => r,
        Err(CredentialError::CleanupUnconfirmed(r)) => {
            v.delete(&r)?;
            anyhow::bail!("native dummy save verification failed, cleanup verified")
        }
        Err(e) => return Err(e.into()),
    };
    let guard = Guard(&v, r.clone());
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let auth = AuthMaterial::from_provider(&v, &r)?;
    let h = m.open(c, auth)?.handle();
    active(&h).await;
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"credential-probe".to_vec())?;
    assert_eq!(
        read_exact_output(&mut rx, 16, &mut seq).await,
        b"credential-probe"
    );
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    assert!(!std::fs::read(h.log_path())?
        .windows(PASSWORD.len())
        .any(|b| b == PASSWORD.as_bytes()));
    v.delete(&r)?;
    assert!(matches!(v.resolve(&r), Err(CredentialError::NotFound)));
    assert!(matches!(
        AuthMaterial::from_provider(&v, &r),
        Err(Failure::SecretUnavailable)
    ));
    drop(guard);
    println!("E01 WINDOWS NATIVE OPAQUE REF AUTH MATERIAL / REAL SYNTHETIC SSH / NO RAW PASSWORD LOG / DELETE ABSENT PASS");
    Ok(())
}

#[tokio::test(flavor="multi_thread",worker_threads=2)]
async fn injected_log_factory_denial_precedes_transport_no_fallback()->Result<()>{
 use crate::logging::{LogFactory,LogSink};
 struct Deny;
 impl LogFactory for Deny{fn create(&self,_:uuid::Uuid)->std::io::Result<Box<dyn LogSink>>{Err(std::io::Error::other("synthetic denied"))}}
 let client=new_key();let f=Fixture::start(client.public_key().clone(),true).await?;let p=workspace();let trust=TrustStore::open(p.join("known.sqlite"))?;
 let m=SessionManager::with_log_factory(trust,std::sync::Arc::new(Deny));let c=cfg(f.endpoint.clone());
 assert!(matches!(m.open(c,password()),Err(Failure::Log)));tokio::time::sleep(std::time::Duration::from_millis(100)).await;
 assert_eq!(f.events.accepts.load(Ordering::SeqCst),0);assert!(!p.join("logs").exists());
 Ok(())
}