use anyhow::{ensure, Result};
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
use tac_ssh_core::session::{CHUNK, QUEUE_CAPACITY};
use tac_ssh_core::*;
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
    active: Arc<AtomicUsize>,
    auth: Arc<AtomicUsize>,
    auth_banner: Arc<Mutex<Option<String>>>,
    preferred: Arc<Mutex<Option<russh::Preferred>>>,
    limits: Arc<Mutex<Option<russh::Limits>>>,
    pty: Arc<Mutex<Vec<(String, u32, u32)>>>,
    env: Arc<Mutex<Vec<(String, String)>>>,
    deny_env: Arc<std::sync::atomic::AtomicBool>,
    resize: Arc<Mutex<Vec<(u32, u32)>>>,
    forward_target: Arc<Mutex<Option<SocketAddr>>>,
    direct_count: Arc<AtomicUsize>,
    remote_requests: Arc<AtomicUsize>,
    remote_denied: Arc<std::sync::atomic::AtomicBool>,
    cancel_denied: Arc<std::sync::atomic::AtomicBool>,
    unsolicited_rejected: Arc<AtomicUsize>,
}
struct Server {
    events: Events,
    client_key: PublicKey,
    fixture_password: String,
    pty_ok: bool,
    interactive_round: usize,
    remote_listeners: HashMap<u16, (CancellationToken, tokio::task::JoinHandle<()>)>,
    direct_channels: std::collections::HashSet<ChannelId>,
}
impl russh::server::Handler for Server {
    type Error = anyhow::Error;
    async fn authentication_banner(&mut self) -> Result<Option<String>> {
        Ok(self.events.auth_banner.lock().unwrap().clone())
    }
    async fn auth_password(&mut self, user: &str, pw: &str) -> Result<Auth> {
        self.events.auth.fetch_add(1, Ordering::SeqCst);
        Ok(if user == USER && pw == self.fixture_password {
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
        self.direct_channels.insert(channel.id());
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
        self.events.remote_requests.fetch_add(1, Ordering::SeqCst);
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
        _: Channel<Msg>,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<()> {
        reply.accept().await;
        Ok(())
    }
    async fn env_request(
        &mut self,
        id: ChannelId,
        name: &str,
        value: &str,
        s: &mut Session,
    ) -> Result<()> {
        self.events
            .env
            .lock()
            .unwrap()
            .push((name.into(), value.into()));
        if self.events.deny_env.load(Ordering::SeqCst) {
            s.channel_failure(id)?;
        } else {
            s.channel_success(id)?;
        }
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
        if self.direct_channels.contains(&id) {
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
        Self::start_password(client_key, pty_ok, PASSWORD).await
    }
    async fn start_password(
        client_key: PublicKey,
        pty_ok: bool,
        fixture_password: &str,
    ) -> Result<Self> {
        Self::start_ip(client_key, pty_ok, fixture_password, "127.0.0.1".parse()?).await
    }
    async fn start_ip(
        client_key: PublicKey,
        pty_ok: bool,
        fixture_password: &str,
        ip: std::net::IpAddr,
    ) -> Result<Self> {
        ensure!(ip.is_loopback());
        let fixture_password = fixture_password.to_string();
        let listener = TcpListener::bind((ip, 0)).await?;
        let addr = listener.local_addr()?;
        ensure!(addr.ip().is_loopback());
        let endpoint = Endpoint::new(&addr.ip().to_string(), addr.port())?;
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
                let fixture_password = fixture_password.clone();
                let conf = Arc::new(russh::server::Config {
                    keys: vec![k],
                    preferred: e.preferred.lock().unwrap().clone().unwrap_or_default(),
                    limits: e.limits.lock().unwrap().clone().unwrap_or_default(),
                    auth_rejection_time: Duration::from_millis(5),
                    auth_rejection_time_initial: Some(Duration::from_millis(0)),
                    ..Default::default()
                });
                tokio::spawn(async move {
                    let active = e.active.clone();
                    active.fetch_add(1, Ordering::SeqCst);
                    if let Ok(run) = russh::server::run_stream(
                        conf,
                        stream,
                        Server {
                            events: e,
                            client_key,
                            fixture_password,
                            pty_ok,
                            interactive_round: 0,
                            remote_listeners: HashMap::new(),
                            direct_channels: std::collections::HashSet::new(),
                        },
                    )
                    .await
                    {
                        let _ = run.await;
                    }
                    active.fetch_sub(1, Ordering::SeqCst);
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
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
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
    let m = SessionManager::new(t.clone(), p.join("logs"))?;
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
    let m = SessionManager::new(t.clone(), p.join("logs"))?;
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
    let m = SessionManager::new(t, p.join("logs"))?;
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
    let mut log =
        tac_ssh_core::logging::RedactingLog::create(&p, Zeroizing::new(b"token".to_vec()))?;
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
    let mut log =
        tac_ssh_core::logging::RedactingLog::create(&p, Zeroizing::new(b"token".to_vec()))?;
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
    let m = SessionManager::new(t.clone(), p.join("logs"))?;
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
    let manager = SessionManager::new(trust.clone(), p.join("logs"))?;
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
        let m = SessionManager::new(trust.clone(), p.join("logs"))?;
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
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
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
    let m = SessionManager::new(t.clone(), p.join("logs"))?;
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
    std::fs::File::create(&oversized)?.set_len((tac_ssh_core::auth::MAX_KEY_FILE + 1) as u64)?;
    assert!(matches!(
        import_key_file(&oversized, None),
        Err(KeyImportError::TooLarge)
    ));
    let f = Fixture::start(key.public_key().clone(), true).await?;
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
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
    let m = SessionManager::new(t.clone(), p.join("logs"))?;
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

async fn fixture_relay(stream: TcpStream, channel: Channel<Msg>, cancel: CancellationToken) {
    let (mut tcp_r, mut tcp_w) = stream.into_split();
    let (mut reader, writer) = channel.split();
    let send = async {
        let mut b = [0u8; 16384];
        loop {
            let n = tcp_r.read(&mut b).await?;
            if n == 0 {
                break;
            }
            writer
                .data_bytes(b[..n].to_vec())
                .await
                .map_err(std::io::Error::other)?;
        }
        Ok::<(), std::io::Error>(())
    };
    let receive = async {
        while let Some(m) = reader.wait().await {
            match m {
                russh::ChannelMsg::Data { data } => tcp_w.write_all(&data).await?,
                russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break,
                _ => {}
            }
        }
        Ok::<(), std::io::Error>(())
    };
    let _ = tokio::select! {biased;_=cancel.cancelled()=>Ok(()),r=send=>r,r=receive=>r};
    let _ = tokio::time::timeout(Duration::from_secs(1), writer.close()).await;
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
async fn actual_local_dynamic_and_remote_disabled() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let echo = EchoFixture::start().await?;
    *f.events.forward_target.lock().unwrap() = Some(echo.addr);
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&manager, &trust, &c).await;
    let h = manager.open(c, password())?.handle();
    active(&h).await;
    let mut out = h.take_output().unwrap();
    let mut seq = 0u64;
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
    assert_eq!(
        h.start_forward(ForwardSpec::remote(echo.addr)).await,
        Err(ForwardError::RemoteDisabled)
    );
    assert!(h.forwards().await?.is_empty());
    assert_eq!(f.events.remote_requests.load(Ordering::SeqCst), 0);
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
    assert_eq!(h.forwards().await?.len(), 2);
    h.stop_forward(l.id).await?;
    closed_listener(l.bound).await;
    assert_eq!(h.forwards().await?.len(), 1);
    assert_eq!(h.stop_forward(l.id).await, Err(ForwardError::NotFound));
    // Confirm terminal remains usable after forwarding stop; if this fails the scope stays experimental.
    h.input(b"after-local-stop".to_vec())?;
    assert_eq!(
        read_exact_output(&mut out, 16, &mut seq).await,
        b"after-local-stop"
    );
    h.stop_forward(dynamic.id).await?;
    closed_listener(dynamic.bound).await;
    // New dynamic listener is explicitly selected, then automatically closed by session teardown.
    let dynamic2 = h
        .start_forward(ForwardSpec::dynamic(vec![echo.addr]))
        .await?;
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    closed_listener(dynamic2.bound).await;
    assert_eq!(f.events.remote_requests.load(Ordering::SeqCst), 0);
    println!("PASS local/direct and SOCKS5 dynamic loopback allowlist echo 2x65536; denied scope/target/bind, remote disabled, terminal after stop, listeners closed");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn unsolicited_server_channel_rejected() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let manager = SessionManager::new(trust.clone(), p.join("logs"))?;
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
async fn explicit_locale_and_trust_once_reconnect_refusal() -> Result<()> {
    let client = generate_key(KeyKind::Ed25519)?;
    let f = Fixture::start(client.public_key().clone(), true).await?;
    let p = workspace();
    let store = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(store.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    let first = m.open(c.clone(), password())?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&first, terminal).await else {
        panic!("expected challenge")
    };
    assert!(f.events.env.lock().unwrap().is_empty());
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
    let mut forged = c.clone();
    let mut altered = ch.clone();
    altered.fingerprint = "SHA256:invalid".into();
    forged.trust_once = Some(altered);
    let rejected = m.open(forged, password())?.handle();
    assert_eq!(
        wait_state(&rejected, terminal).await,
        SessionState::Failed(Failure::Trust)
    );
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
    let mut valid = c.clone();
    valid.trust_once = Some(ch.clone());
    valid.environment = vec![
        ("LANG".into(), "ko_KR.UTF-8".into()),
        ("LC_CTYPE".into(), "C.UTF-8".into()),
    ];
    let h = m
        .open(valid.clone(), AuthMaterial::PrivateKey(client))?
        .handle();
    active(&h).await;
    assert_eq!(*f.events.env.lock().unwrap(), valid.environment);
    assert!(store.list(0, 100)?.is_empty());
    h.disconnect();
    wait_state(&h, terminal).await;
    let repeated = m.open(valid, password())?.handle();
    assert_eq!(
        wait_state(&repeated, terminal).await,
        SessionState::Failed(Failure::Trust)
    );
    let h = m.open(c.clone(), password())?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&h, terminal).await else {
        panic!("one-time persisted unexpectedly")
    };
    store.approve(&ch)?;
    f.events.env.lock().unwrap().clear();
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    assert!(f.events.env.lock().unwrap().is_empty());
    h.disconnect();
    wait_state(&h, terminal).await;
    f.events.deny_env.store(true, Ordering::SeqCst);
    let mut env = c.clone();
    env.environment = vec![("LANG".into(), "C".into())];
    let h = m.open(env, password())?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::EnvironmentRejected)
    );
    assert_eq!(
        *f.events.env.lock().unwrap(),
        vec![("LANG".to_string(), "C".to_string())]
    );
    let mut unsafe_cfg = c.clone();
    unsafe_cfg.environment = vec![("LD_PRELOAD".into(), "bad".into())];
    assert!(matches!(
        m.open(unsafe_cfg, password()),
        Err(Failure::InvalidConfig)
    ));
    let mut duplicate = c;
    duplicate.environment = vec![("LANG".into(), "C".into()), ("LANG".into(), "D".into())];
    assert!(matches!(
        m.open(duplicate, password()),
        Err(Failure::InvalidConfig)
    ));
    println!("V04 EXPLICIT LOCALE / NO DEFAULT / REFUSAL / ONE-TIME EXACT CONSUMPTION / NO PERSISTENCE PASS");
    Ok(())
}
#[test]
fn key_public_view_and_known_hosts_management() -> Result<()> {
    let p = workspace();
    let store = TrustStore::open(p.join("known.sqlite"))?;
    let mut views = Vec::new();
    for kind in [KeyKind::Ed25519, KeyKind::EcdsaP256, KeyKind::Rsa] {
        let key = generate_key(kind)?;
        let view = public_key_view(&key)?;
        let public = PublicKey::from_openssh(&view.openssh)?;
        assert_eq!(&public, key.public_key());
        assert_eq!(
            public.fingerprint(russh::keys::HashAlg::Sha256).to_string(),
            view.fingerprint
        );
        assert!(!view.openssh.contains("PRIVATE KEY"));
        views.push(view);
    }
    let endpoint = Endpoint::new("example.test", 2222)?;
    let a = store.import_public(&endpoint, &views[0].openssh, ImportConfirmation::NewOnly)?;
    assert_eq!(a.fingerprint, views[0].fingerprint);
    assert_eq!(store.list(0, 1)?, vec![a.clone()]);
    assert!(store.list(0, 1001).is_err());
    assert!(store
        .import_public(&endpoint, &views[1].openssh, ImportConfirmation::NewOnly)
        .is_err());
    assert!(store
        .import_public(
            &endpoint,
            &views[1].openssh,
            ImportConfirmation::ReplaceExact {
                previous_fingerprint: "wrong".into()
            }
        )
        .is_err());
    assert!(store.delete_confirmed(&endpoint, "wrong").is_err());
    assert!(store
        .import_public(&endpoint, "bogus", ImportConfirmation::NewOnly)
        .is_err());
    assert_eq!(store.list(0, 1)?, vec![a.clone()]);
    let b = store.import_public(
        &endpoint,
        &views[1].openssh,
        ImportConfirmation::ReplaceExact {
            previous_fingerprint: a.fingerprint.clone(),
        },
    )?;
    assert!(matches!(
        store.inspect(&endpoint, &PublicKey::from_openssh(&a.public_key)?)?,
        TrustDecision::Changed { .. }
    ));
    assert_eq!(
        store.inspect(&endpoint, &PublicKey::from_openssh(&b.public_key)?)?,
        TrustDecision::Known
    );
    assert!(store.delete_confirmed(&endpoint, &a.fingerprint).is_err());
    store.delete_confirmed(&endpoint, &b.fingerprint)?;
    assert!(store.list(0, 1)?.is_empty());
    assert!(std::fs::read_dir(&p)?.all(|e| e.unwrap().file_name() == "known.sqlite"));
    println!("V04 KEY GEN ED25519/ECDSA/RSA / PUBLIC VIEW / SCOPED DB / CONFIRMED REPLACE AND DELETE / NO PRIVATE FILE PASS");
    Ok(())
}

#[derive(Clone, Copy)]
enum ProxyMode {
    Relay,
    Reject,
    Stalled,
    Oversize,
}
struct ProxyFixture {
    address: SocketAddr,
    accepted: Arc<AtomicUsize>,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for ProxyFixture {
    fn drop(&mut self) {
        self.task.abort()
    }
}
impl ProxyFixture {
    async fn start(kind: ProxyKind, target: SocketAddr, mode: ProxyMode) -> Result<Self> {
        ensure!(target.ip().is_loopback());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let accepted = Arc::new(AtomicUsize::new(0));
        let counter = accepted.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, peer)) = listener.accept().await {
                if !peer.ip().is_loopback() {
                    continue;
                }
                counter.fetch_add(1, Ordering::SeqCst);
                tokio::spawn(async move {
                    let work = async {
                        if matches!(mode, ProxyMode::Stalled) {
                            let mut b = [0u8; 1];
                            while stream.read(&mut b).await? != 0 {}
                            return Ok::<(), anyhow::Error>(());
                        }
                        match kind {
                            ProxyKind::HttpConnect => {
                                let expected =
                                    format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n");
                                let mut r = vec![0; expected.len()];
                                stream.read_exact(&mut r).await?;
                                ensure!(r == expected.as_bytes());
                                if matches!(mode, ProxyMode::Reject) {
                                    stream
                                        .write_all(b"HTTP/1.1 407 Authentication Required\r\n\r\n")
                                        .await?;
                                    return Ok(());
                                }
                                if matches!(mode, ProxyMode::Oversize) {
                                    stream.write_all(&vec![b'x'; 8193]).await?;
                                    return Ok(());
                                }
                                stream
                                    .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
                                    .await?;
                            }
                            ProxyKind::Socks5 => {
                                let mut greeting = [0; 3];
                                stream.read_exact(&mut greeting).await?;
                                ensure!(greeting == [5, 1, 0]);
                                if matches!(mode, ProxyMode::Reject) {
                                    stream.write_all(&[5, 2]).await?;
                                    return Ok(());
                                }
                                stream.write_all(&[5, 0]).await?;
                                let mut request = [0; 10];
                                stream.read_exact(&mut request).await?;
                                let std::net::IpAddr::V4(ip) = target.ip() else {
                                    anyhow::bail!("fixture supports IPv4")
                                };
                                let mut expected = vec![5, 1, 0, 1];
                                expected.extend(ip.octets());
                                expected.extend(target.port().to_be_bytes());
                                ensure!(request.as_slice() == expected);
                                stream.write_all(&[5, 0, 0, 1, 127, 0, 0, 1, 0, 0]).await?;
                            }
                        }
                        // Fixture target is fixed independent of peer-supplied bytes.
                        let mut ssh = TcpStream::connect(target).await?;
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut ssh).await?;
                        Ok(())
                    };
                    let _ = tokio::time::timeout(Duration::from_secs(20), work).await;
                });
            }
        });
        Ok(Self {
            address,
            accepted,
            task,
        })
    }
    fn config(&self, kind: ProxyKind) -> ProxyConfig {
        ProxyConfig {
            kind,
            proxy: self.address,
        }
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_proxy_transports_verify_target_key_and_fail_closed() -> Result<()> {
    let fixture = Fixture::start(new_key().public_key().clone(), true).await?;
    let target: SocketAddr =
        format!("{}:{}", fixture.endpoint.host(), fixture.endpoint.port()).parse()?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let mut config = cfg(fixture.endpoint.clone());
    let http = ProxyFixture::start(ProxyKind::HttpConnect, target, ProxyMode::Relay).await?;
    config.proxy = Some(http.config(ProxyKind::HttpConnect));
    let first = m.open(config.clone(), password())?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&first, terminal).await else {
        panic!("expected target key approval")
    };
    assert_eq!(ch.endpoint, fixture.endpoint);
    assert_eq!(fixture.events.auth.load(Ordering::SeqCst), 0);
    trust.approve(&ch)?;
    let h = m.open(config.clone(), password())?.handle();
    active(&h).await;
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"probe".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 5, &mut seq).await, b"probe");
    let direct = cfg(fixture.endpoint.clone());
    assert!(matches!(
        m.open(direct, password()),
        Err(Failure::RouteConflict)
    ));
    h.disconnect();
    wait_state(&h, terminal).await;
    let socks = ProxyFixture::start(ProxyKind::Socks5, target, ProxyMode::Relay).await?;
    config.proxy = Some(socks.config(ProxyKind::Socks5));
    let h = m.open(config.clone(), password())?.handle();
    active(&h).await;
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"socks".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 5, &mut seq).await, b"socks");
    h.disconnect();
    wait_state(&h, terminal).await;
    let auth_before = fixture.events.auth.load(Ordering::SeqCst);
    *fixture.host.lock().unwrap() = new_key();
    let h = m.open(config.clone(), password())?.handle();
    assert!(matches!(
        wait_state(&h, terminal).await,
        SessionState::HostKeyChanged { .. }
    ));
    assert_eq!(fixture.events.auth.load(Ordering::SeqCst), auth_before);
    assert!(http.accepted.load(Ordering::SeqCst) >= 2);
    assert!(socks.accepted.load(Ordering::SeqCst) >= 2);
    // Reject nonloopback target/proxy and direct route loops before I/O.
    let mut invalid = config.clone();
    invalid.key.endpoint = Endpoint::new("192.0.2.1", 22)?;
    assert!(matches!(
        m.open(invalid, password()),
        Err(Failure::InvalidConfig)
    ));
    let mut invalid = config.clone();
    invalid.proxy = Some(ProxyConfig {
        kind: ProxyKind::Socks5,
        proxy: "192.0.2.1:1234".parse()?,
    });
    assert!(matches!(
        m.open(invalid, password()),
        Err(Failure::InvalidConfig)
    ));
    let mut invalid = config;
    invalid.proxy = Some(ProxyConfig {
        kind: ProxyKind::Socks5,
        proxy: target,
    });
    assert!(matches!(
        m.open(invalid, password()),
        Err(Failure::InvalidConfig)
    ));
    println!("V05 PROXY HTTP/SOCKS REAL SSH / ECHO / TARGET HOST KEY / ROUTE CONFLICT / NONLOOPBACK AND LOOP REJECT PASS");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn proxy_negotiation_errors_timeout_cancel() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let target: SocketAddr = format!("{}:{}", f.endpoint.host(), f.endpoint.port()).parse()?;
    let p = workspace();
    let m = SessionManager::new(TrustStore::open(p.join("known.sqlite"))?, p.join("logs"))?;
    let mut c = cfg(f.endpoint.clone());
    for (kind, mode) in [
        (ProxyKind::HttpConnect, ProxyMode::Reject),
        (ProxyKind::Socks5, ProxyMode::Reject),
        (ProxyKind::HttpConnect, ProxyMode::Oversize),
    ] {
        let proxy = ProxyFixture::start(kind, target, mode).await?;
        c.proxy = Some(proxy.config(kind));
        let h = m.open(c.clone(), password())?.handle();
        assert_eq!(
            wait_state(&h, terminal).await,
            SessionState::Failed(Failure::Proxy)
        );
    }
    let proxy = ProxyFixture::start(ProxyKind::HttpConnect, target, ProxyMode::Stalled).await?;
    c.proxy = Some(proxy.config(ProxyKind::HttpConnect));
    c.connect_timeout = Duration::from_millis(200);
    let h = m.open(c.clone(), password())?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Timeout)
    );
    c.connect_timeout = Duration::from_secs(5);
    let h = m.open(c, password())?.handle();
    tokio::time::sleep(Duration::from_millis(100)).await;
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Cancelled);
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
    assert_eq!(f.events.accepts.load(Ordering::SeqCst), 0);
    println!("V05 PROXY REFUSAL / NO CREDENTIAL REUSE / OVERSIZE / TIMEOUT / CANCELLATION BEFORE SSH PASS");
    Ok(())
}

fn fixture_addr(f: &Fixture) -> SocketAddr {
    format!("{}:{}", f.endpoint.host(), f.endpoint.port())
        .parse()
        .unwrap()
}
fn hop(f: &Fixture, pw: &str) -> JumpHop {
    JumpHop {
        key: SessionKey {
            endpoint: f.endpoint.clone(),
            username: USER.into(),
        },
        password: Zeroizing::new(pw.to_string()),
    }
}
async fn wait_no_sessions(fixtures: &[&Fixture]) {
    tokio::time::timeout(Duration::from_secs(6), async {
        while fixtures
            .iter()
            .any(|f| f.events.active.load(Ordering::SeqCst) != 0)
        {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await
    .expect("fixture sessions did not terminate");
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jump_two_hops_each_key_and_password_checked() -> Result<()> {
    let one =
        Fixture::start_password(new_key().public_key().clone(), true, "fixture-hop-one").await?;
    let two =
        Fixture::start_password(new_key().public_key().clone(), true, "fixture-hop-two").await?;
    let target = Fixture::start(new_key().public_key().clone(), true).await?;
    *one.events.forward_target.lock().unwrap() = Some(fixture_addr(&two));
    *two.events.forward_target.lock().unwrap() = Some(fixture_addr(&target));
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(target.endpoint.clone());
    let route = || vec![hop(&one, "fixture-hop-one"), hop(&two, "fixture-hop-two")];
    for f in [&one, &two, &target] {
        let h = m.open_via_jumps(c.clone(), password(), route())?.handle();
        let SessionState::HostKeyApprovalRequired(ch) = wait_state(&h, terminal).await else {
            panic!("expected sequential host approval: {:?}", h.state())
        };
        assert_eq!(ch.endpoint, f.endpoint);
        assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
        trust.approve(&ch)?;
        wait_no_sessions(&[&one, &two, &target]).await;
    }
    let h = m.open_via_jumps(c.clone(), password(), route())?.handle();
    active(&h).await;
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    let diag = h.diagnostics()?;
    assert_eq!(
        diag.iter().map(|d| &d.endpoint).collect::<Vec<_>>(),
        vec![&one.endpoint, &two.endpoint, &target.endpoint]
    );
    assert!(diag
        .iter()
        .all(|d| !d.algorithms.kex.is_empty() && d.kex_count == 1));
    h.input(b"jump".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 4, &mut seq).await, b"jump");
    assert!(matches!(
        m.open(c.clone(), password()),
        Err(Failure::RouteConflict)
    ));
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    wait_no_sessions(&[&one, &two, &target]).await;
    let before = target.events.auth.load(Ordering::SeqCst);
    let h = m
        .open_via_jumps(
            c.clone(),
            password(),
            vec![hop(&one, "fixture-hop-one"), hop(&two, PASSWORD)],
        )?
        .handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Authentication)
    );
    assert_eq!(target.events.auth.load(Ordering::SeqCst), before);
    wait_no_sessions(&[&one, &two, &target]).await;

    let saved_target = target.host.lock().unwrap().clone();
    *target.host.lock().unwrap() = new_key();
    let h = m.open_via_jumps(c.clone(), password(), route())?.handle();
    assert!(
        matches!(wait_state(&h,terminal).await,SessionState::HostKeyChanged{endpoint,..} if endpoint==target.endpoint)
    );
    assert_eq!(target.events.auth.load(Ordering::SeqCst), before);
    wait_no_sessions(&[&one, &two, &target]).await;
    *target.host.lock().unwrap() = saved_target;
    let saved_one = one.host.lock().unwrap().clone();
    let one_before = one.events.auth.load(Ordering::SeqCst);
    *one.host.lock().unwrap() = new_key();
    let h = m.open_via_jumps(c.clone(), password(), route())?.handle();
    assert!(
        matches!(wait_state(&h,terminal).await,SessionState::HostKeyChanged{endpoint,..} if endpoint==one.endpoint)
    );
    assert_eq!(one.events.auth.load(Ordering::SeqCst), one_before);
    wait_no_sessions(&[&one, &two, &target]).await;
    *one.host.lock().unwrap() = saved_one;
    let two_before = two.events.auth.load(Ordering::SeqCst);
    *two.host.lock().unwrap() = new_key();
    let h = m.open_via_jumps(c.clone(), password(), route())?.handle();
    assert!(
        matches!(wait_state(&h,terminal).await,SessionState::HostKeyChanged{endpoint,..} if endpoint==two.endpoint)
    );
    assert_eq!(two.events.auth.load(Ordering::SeqCst), two_before);
    assert_eq!(target.events.auth.load(Ordering::SeqCst), before);
    wait_no_sessions(&[&one, &two, &target]).await;
    assert!(matches!(
        m.open_via_jumps(
            c.clone(),
            password(),
            vec![hop(&one, "fixture-hop-one"), hop(&one, "fixture-hop-one")]
        ),
        Err(Failure::InvalidConfig)
    ));
    assert!(matches!(
        m.open_via_jumps(c.clone(), password(), vec![hop(&target, PASSWORD)]),
        Err(Failure::InvalidConfig)
    ));
    let mut invalid = hop(&one, "fixture-hop-one");
    invalid.key.endpoint = Endpoint::new("192.0.2.1", 22)?;
    assert!(matches!(
        m.open_via_jumps(c.clone(), password(), vec![invalid]),
        Err(Failure::InvalidConfig)
    ));
    assert!(matches!(
        m.open_via_jumps(
            c,
            password(),
            vec![
                hop(&one, "one"),
                hop(&two, "two"),
                hop(&target, "three"),
                hop(&one, "four")
            ]
        ),
        Err(Failure::InvalidConfig)
    ));
    println!("V06 TWO SSH HOPS / THREE INDEPENDENT HOST APPROVALS / DISTINCT AUTH / ECHO / CHANGED KEY / TEARDOWN / LOOP AND LIMIT PASS");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn jump_nested_connect_timeout_cancel() -> Result<()> {
    let one =
        Fixture::start_password(new_key().public_key().clone(), true, "fixture-hop-one").await?;
    let stalled = TcpListener::bind(("127.0.0.1", 0)).await?;
    let addr = stalled.local_addr()?;
    let task = tokio::spawn(async move {
        while let Ok((mut s, peer)) = stalled.accept().await {
            if peer.ip().is_loopback() {
                tokio::spawn(async move {
                    let mut b = [0; 1];
                    while s.read(&mut b).await.unwrap_or(0) != 0 {}
                });
            }
        }
    });
    *one.events.forward_target.lock().unwrap() = Some(addr);
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let mut c = cfg(Endpoint::new("127.0.0.1", addr.port())?);
    let h = m
        .open_via_jumps(c.clone(), password(), vec![hop(&one, "fixture-hop-one")])?
        .handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&h, terminal).await else {
        panic!("expected hop trust")
    };
    trust.approve(&ch)?;
    c.connect_timeout = Duration::from_millis(500);
    let h = m
        .open_via_jumps(c.clone(), password(), vec![hop(&one, "fixture-hop-one")])?
        .handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::Timeout)
    );
    wait_no_sessions(&[&one]).await;
    c.connect_timeout = Duration::from_secs(5);
    let old = one.events.direct_count.load(Ordering::SeqCst);
    let h = m
        .open_via_jumps(c, password(), vec![hop(&one, "fixture-hop-one")])?
        .handle();
    tokio::time::timeout(Duration::from_secs(3), async {
        while one.events.direct_count.load(Ordering::SeqCst) == old {
            tokio::time::sleep(Duration::from_millis(10)).await
        }
    })
    .await?;
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Cancelled);
    wait_no_sessions(&[&one]).await;
    task.abort();
    println!("V06 NESTED STALLED TRANSPORT / SHARED DEADLINE / CANCELLATION / PARENT SESSION CLOSED PASS");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn diagnostics_actual_selected_algorithms_and_bounded_banner() -> Result<()> {
    use std::borrow::Cow;
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let preference = russh::Preferred {
        kex: Cow::Owned(vec![russh::kex::CURVE25519]),
        key: Cow::Owned(vec![Algorithm::Ed25519]),
        cipher: Cow::Owned(vec![russh::cipher::AES_128_CTR]),
        mac: Cow::Owned(vec![russh::mac::HMAC_SHA256]),
        ..Default::default()
    };
    *f.events.preferred.lock().unwrap() = Some(preference);
    *f.events.auth_banner.lock().unwrap() = Some(format!(
        "fixture-warning\u{1b}[31m\u{202e}hello\n{}",
        "x".repeat(3000)
    ));
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    let h = m.open(c.clone(), password())?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&h, terminal).await else {
        panic!("expected unknown key")
    };
    assert!(h.diagnostics()?.is_empty());
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
    trust.approve(&ch)?;
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    let snapshots = h.diagnostics()?;
    assert_eq!(snapshots.len(), 1);
    let d = &snapshots[0];
    assert_eq!(d.endpoint, f.endpoint);
    assert_eq!(d.algorithms.kex, "curve25519-sha256");
    assert_eq!(d.algorithms.host_key, "ssh-ed25519");
    assert_eq!(d.algorithms.client_cipher, "aes128-ctr");
    assert_eq!(d.algorithms.server_cipher, "aes128-ctr");
    assert_eq!(d.algorithms.client_mac, "hmac-sha2-256");
    assert_eq!(d.algorithms.server_mac, "hmac-sha2-256");
    assert_eq!(d.kex_count, 1);
    assert!(d.initial_setup_elapsed <= c.connect_timeout);
    let banner = d.auth_banner.as_ref().expect("auth banner");
    assert!(banner.starts_with("fixture-warning"));
    assert!(!banner.contains('\u{1b}') && !banner.contains('\u{202e}') && banner.len() <= 1024);
    h.disconnect();
    wait_state(&h, terminal).await;
    assert!(!std::fs::read(h.log_path())?
        .windows(b"fixture-warning".len())
        .any(|x| x == b"fixture-warning"));
    println!("V09 ACTUAL NEGOTIATED CURVE25519/ED25519/AES128-CTR/HMAC-SHA2-256 BOTH DIRECTIONS; BOUNDED SANITIZED AUTH BANNER; BEFORE TRUST EMPTY; NO BANNER LOG PASS");
    Ok(())
}

async fn wait_idle_tunnel(h: &SessionHandle, id: uuid::Uuid) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let list = h.forwards().await?;
            let entry = list
                .iter()
                .find(|f| f.id == id)
                .ok_or(ForwardError::NotFound)?;
            if entry.busy_streams == 0 {
                return Ok::<(), ForwardError>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await??;
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tunnel_edit_actual_atomic_staging_refusal_and_busy_status() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let first = EchoFixture::start().await?;
    let second = EchoFixture::start().await?;
    *f.events.forward_target.lock().unwrap() = Some(first.addr);
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let h = m.open(c, password())?.handle();
    active(&h).await;
    let old = h.start_forward(ForwardSpec::local(first.addr)).await?;
    assert_eq!(
        h.edit_forward(old.id, old.spec.clone(), old.spec.clone())
            .await?,
        old
    );
    let stale = ForwardSpec::local(second.addr);
    assert_eq!(
        h.edit_forward(old.id, stale.clone(), old.spec.clone())
            .await,
        Err(ForwardError::Stale)
    );
    assert_eq!(
        h.edit_forward(uuid::Uuid::new_v4(), old.spec.clone(), stale.clone())
            .await,
        Err(ForwardError::NotFound)
    );
    assert_eq!(
        h.edit_forward(old.id, old.spec.clone(), ForwardSpec::remote(second.addr))
            .await,
        Err(ForwardError::RemoteDisabled)
    );
    let invalid = ForwardSpec::Local {
        bind: "0.0.0.0:0".parse()?,
        target: second.addr,
    };
    assert_eq!(
        h.edit_forward(old.id, old.spec.clone(), invalid).await,
        Err(ForwardError::ScopeDenied)
    );
    let same = ForwardSpec::Local {
        bind: old.bound,
        target: second.addr,
    };
    assert_eq!(
        h.edit_forward(old.id, old.spec.clone(), same).await,
        Err(ForwardError::EditRequiresStop)
    );
    let occupied = TcpListener::bind(("127.0.0.1", 0)).await?;
    let bind_conflict = ForwardSpec::Local {
        bind: occupied.local_addr()?,
        target: second.addr,
    };
    assert_eq!(
        h.edit_forward(old.id, old.spec.clone(), bind_conflict)
            .await,
        Err(ForwardError::Bind)
    );
    let list = h.forwards().await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, old.id);
    // Independent old listener still actually relays after failed edit.
    let mut stream = TcpStream::connect(old.bound).await?;
    echo_probe(&mut stream, 65536).await?;
    assert!(h
        .forwards()
        .await?
        .iter()
        .any(|x| x.id == old.id && x.busy_streams > 0));
    assert_eq!(
        h.edit_forward(old.id, old.spec.clone(), stale.clone())
            .await,
        Err(ForwardError::Busy)
    );
    drop(stream);
    wait_idle_tunnel(&h, old.id).await?;
    *f.events.forward_target.lock().unwrap() = Some(second.addr);
    let edited = h.edit_forward(old.id, old.spec.clone(), stale).await?;
    assert_ne!(edited.id, old.id);
    assert_ne!(edited.bound, old.bound);
    closed_listener(old.bound).await;
    let list = h.forwards().await?;
    assert_eq!(list.len(), 1);
    assert_eq!(list[0].id, edited.id);
    assert_eq!(h.stop_forward(old.id).await, Err(ForwardError::NotFound));
    let mut s = TcpStream::connect(edited.bound).await?;
    echo_probe(&mut s, 65536).await?;
    drop(s);
    wait_idle_tunnel(&h, edited.id).await?;
    let dynamic = h
        .edit_forward(
            edited.id,
            edited.spec.clone(),
            ForwardSpec::dynamic(vec![second.addr]),
        )
        .await?;
    closed_listener(edited.bound).await;
    let (mut socks, code) = socks_connect(dynamic.bound, second.addr).await?;
    assert_eq!(code, 0);
    echo_probe(&mut socks, 65536).await?;
    h.stop_forward(dynamic.id).await?;
    closed_listener(dynamic.bound).await;
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    println!("V10 TUNNEL EDIT STALE/BUSY/REMOTE/NONLOOPBACK/SAME BIND REFUSED / FAILED STAGE OLD ACTUAL ECHO / SUCCESSFUL LOCAL AND SOCKS5 REPLACEMENTS ACTUAL ECHO / ALL LISTENERS CLOSED PASS");
    Ok(())
}

#[test]
fn log_pause_cross_boundary_redacts_visible_fragments_and_drops_paused_bytes() -> Result<()> {
    let p = workspace().join("pause-redaction.log");
    let mut log = crate_logger(&p)?;
    log.output(b"prior-to")?;
    log.set_paused(true)?;
    log.output(b"ken-PAUSED-to")?;
    log.set_paused(false)?;
    log.output(b"ken-after")?;
    log.finish()?;
    assert_eq!(std::fs::read(&p)?, b"prior-[REDACTED][REDACTED]-after");
    assert!(crate_logger(&p).is_err());
    assert_eq!(std::fs::read(&p)?, b"prior-[REDACTED][REDACTED]-after");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p)?.permissions().mode() & 0o777, 0o600);
    }
    let no_secret_path = p.with_file_name("pause-no-secret.log");
    let mut log =
        tac_ssh_core::logging::RedactingLog::create(&no_secret_path, Zeroizing::new(Vec::new()))?;
    log.output(b"first")?;
    log.set_paused(true)?;
    log.output(b"hidden")?;
    log.set_paused(false)?;
    log.output(b"last")?;
    log.finish()?;
    assert_eq!(std::fs::read(no_secret_path)?, b"firstlast");
    Ok(())
}
fn crate_logger(p: &std::path::Path) -> Result<tac_ssh_core::logging::RedactingLog> {
    Ok(tac_ssh_core::logging::RedactingLog::create(
        p,
        Zeroizing::new(b"token".to_vec()),
    )?)
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn log_pause_actual_ssh_output_worker_ack_and_resume() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let h = m.open(c, password())?.handle();
    active(&h).await;
    assert_eq!(h.log_mode(), LogMode::Recording);
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"before".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 6, &mut seq).await, b"before");
    h.set_log_mode(LogMode::Paused).await?;
    assert_eq!(h.log_mode(), LogMode::Paused);
    h.input(b"PAUSED-CONTENT".to_vec())?;
    assert_eq!(
        read_exact_output(&mut rx, 14, &mut seq).await,
        b"PAUSED-CONTENT"
    );
    h.input(b"secret-split".to_vec())?;
    assert_eq!(
        read_exact_output(&mut rx, PASSWORD.len(), &mut seq).await,
        PASSWORD.as_bytes()
    );
    h.set_log_mode(LogMode::Recording).await?;
    assert_eq!(h.log_mode(), LogMode::Recording);
    h.input(b"after".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 5, &mut seq).await, b"after");
    h.disconnect();
    assert_eq!(wait_state(&h, terminal).await, SessionState::Closed);
    let data = std::fs::read(h.log_path())?;
    assert_eq!(data, b"beforeafter");
    assert!(!data
        .windows(PASSWORD.len())
        .any(|v| v == PASSWORD.as_bytes()));
    assert!(matches!(
        h.set_log_mode(LogMode::Paused).await,
        Err(Failure::Closed)
    ));
    println!("V10 LOG DEFAULT RECORDING / PAUSE WORKER ACK / TERMINAL OUTPUT STILL VISIBLE / PAUSED DATA AND SECRET NOT LOGGED / RESUME / CLOSED REFUSAL PASS");
    Ok(())
}

#[test]
fn known_hosts_selected_file_preview_batch_export_and_stale_rollback() -> Result<()> {
    use tac_ssh_core::known_hosts::*;
    let p = workspace();
    let key = new_key();
    let public = key.public_key().to_openssh()?;
    let key2 = new_key();
    let public2 = key2.public_key().to_openssh()?;
    let in_path = p.join("synthetic_known_hosts");
    let text=format!("# fixture only\r\nEXAMPLE.test,127.0.0.1\t{public} comment not persisted\r\n[2001:db8::1]:2222,[example.test]:2222 {public}\r\n2001:db8::2 {public}\r\nexample.test {public}\r\n");
    std::fs::write(&in_path, text.as_bytes())?;
    let preview = preview_known_hosts_file(&in_path)?;
    assert_eq!(preview.entries.len(), 5);
    assert_eq!(preview.exact_duplicates, 1);
    assert!(preview
        .entries
        .iter()
        .any(|r| r.endpoint == Endpoint::new("example.test", 22).unwrap()));
    assert!(preview
        .entries
        .iter()
        .any(|r| r.endpoint == Endpoint::new("2001:db8::1", 2222).unwrap()));
    assert!(preview
        .entries
        .iter()
        .any(|r| r.endpoint == Endpoint::new("2001:db8::2", 22).unwrap()));
    assert!(preview
        .entries
        .iter()
        .all(|r| !r.public_key.contains("comment")));
    let store = TrustStore::open(p.join("fixture.sqlite"))?;
    assert!(store.list(0, 100)?.is_empty()); // preview never imports.
    let select: Vec<_> = preview
        .entries
        .iter()
        .cloned()
        .map(|record| ConfirmedKnownHost {
            record,
            confirmation: BatchConfirmation::NewOnly,
        })
        .collect();
    store.import_confirmed_batch(&select)?;
    assert_eq!(store.list(0, 100)?.len(), 5);
    assert!(store.import_confirmed_batch(&select).is_err());
    let keep: Vec<_> = preview
        .entries
        .iter()
        .cloned()
        .map(|record| ConfirmedKnownHost {
            record,
            confirmation: BatchConfirmation::KeepExact,
        })
        .collect();
    assert_eq!(store.import_confirmed_batch(&keep)?.len(), 5);
    let old = preview.entries[0].clone();
    let new_preview =
        parse_known_hosts(format!("new.test {public2}\nexample.test {public2}\n").as_bytes())?;
    let new = new_preview.entries[0].clone();
    let replacement = new_preview.entries[1].clone();
    assert_eq!(replacement.endpoint, old.endpoint);
    let stale = vec![
        ConfirmedKnownHost {
            record: new.clone(),
            confirmation: BatchConfirmation::NewOnly,
        },
        ConfirmedKnownHost {
            record: replacement.clone(),
            confirmation: BatchConfirmation::ReplaceExact {
                previous_fingerprint: "SHA256:wrong".into(),
            },
        },
    ];
    assert!(store.import_confirmed_batch(&stale).is_err());
    assert_eq!(store.list(0, 100)?.len(), 5);
    assert!(!store
        .list(0, 100)?
        .iter()
        .any(|r| r.endpoint == new.endpoint));
    assert!(store
        .import_confirmed_batch(&[ConfirmedKnownHost {
            record: replacement.clone(),
            confirmation: BatchConfirmation::KeepExact
        }])
        .is_err());
    let correct = vec![
        ConfirmedKnownHost {
            record: new,
            confirmation: BatchConfirmation::NewOnly,
        },
        ConfirmedKnownHost {
            record: replacement.clone(),
            confirmation: BatchConfirmation::ReplaceExact {
                previous_fingerprint: old.fingerprint.clone(),
            },
        },
    ];
    store.import_confirmed_batch(&correct)?;
    assert_eq!(store.list(0, 100)?.len(), 6);
    assert!(matches!(
        store.inspect(&old.endpoint, key.public_key())?,
        TrustDecision::Changed { .. }
    ));
    assert_eq!(
        store.inspect(&old.endpoint, key2.public_key())?,
        TrustDecision::Known
    );
    let export = p.join("synthetic_known_hosts_export");
    assert!(matches!(
        store.export_selected_new(&export, std::slice::from_ref(&old)),
        Err(KnownHostsExportError::Stale)
    ));
    assert!(!export.exists());
    let records = store.list(0, 100)?;
    store.export_selected_new(&export, &records)?;
    let bytes = std::fs::read(&export)?;
    let roundtrip = preview_known_hosts_file(&export)?;
    assert_eq!(roundtrip.entries, records);
    assert!(matches!(
        store.export_selected_new(&export, &records),
        Err(KnownHostsExportError::File(KnownHostsFileError::Exists))
    ));
    assert_eq!(std::fs::read(&export)?, bytes);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&export)?.permissions().mode() & 0o777,
            0o600
        );
    }
    assert!(store
        .delete_confirmed(&old.endpoint, &old.fingerprint)
        .is_err());
    store.delete_confirmed(&replacement.endpoint, &replacement.fingerprint)?;
    assert!(matches!(
        store.inspect(&replacement.endpoint, key.public_key())?,
        TrustDecision::Unknown(_)
    ));
    for (syntax, kind) in [
        ("@revoked example.test", UnsupportedHostSyntax::Marker),
        (
            "@cert-authority example.test",
            UnsupportedHostSyntax::Marker,
        ),
        ("|1|AAAA|BBBB", UnsupportedHostSyntax::Hashed),
        ("*.example.test", UnsupportedHostSyntax::Pattern),
        ("!example.test", UnsupportedHostSyntax::Pattern),
    ] {
        assert!(
            matches!(parse_known_hosts(format!("valid.test {public}\n{syntax} {public}\n").as_bytes()),Err(KnownHostsFileError::Unsupported{line:2,kind:k}) if k==kind)
        );
    }
    assert!(matches!(
        parse_known_hosts(format!("same.test {public}\nsame.test {public2}\n").as_bytes()),
        Err(KnownHostsFileError::Conflict { line: 2 })
    ));
    assert!(matches!(
        parse_known_hosts(format!("[example.test]:0 {public}\n").as_bytes()),
        Err(KnownHostsFileError::Malformed { .. })
    ));
    assert!(matches!(
        parse_known_hosts(b"example.test ssh-ed25519 BAD\n"),
        Err(KnownHostsFileError::Malformed { .. })
    ));
    let b64 = public.split_ascii_whitespace().nth(1).unwrap();
    assert!(matches!(
        parse_known_hosts(format!("example.test ecdsa-sha2-nistp256 {b64}\n").as_bytes()),
        Err(KnownHostsFileError::Malformed { .. })
    ));
    let oversize = p.join("oversized_known_hosts");
    std::fs::File::create(&oversize)?.set_len((MAX_KNOWN_HOSTS_BYTES + 1) as u64)?;
    assert!(matches!(
        preview_known_hosts_file(&oversize),
        Err(KnownHostsFileError::Limit)
    ));
    assert!(matches!(
        preview_known_hosts_file(&p),
        Err(KnownHostsFileError::Read)
    ));
    assert!(matches!(
        parse_known_hosts(&vec![b'#'; MAX_KNOWN_HOSTS_BYTES + 1]),
        Err(KnownHostsFileError::Limit)
    ));
    println!("V11 OPENSSH KNOWN_HOSTS SELECTED PREVIEW / ALIASES IPv4 IPv6 PORT / EXACT DUP / ATOMIC STALE ROLLBACK / KEEP REPLACE DELETE / PUBLIC NO OVERWRITE EXPORT / UNSUPPORTED MARKER HASH PATTERN REJECT PASS");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn known_hosts_explicit_import_real_loopback_pin_and_changed_block() -> Result<()> {
    use tac_ssh_core::known_hosts::*;
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let public = f.host.lock().unwrap().public_key().to_openssh()?;
    let p = workspace();
    let file = p.join("synthetic_pin");
    std::fs::write(
        &file,
        format!("[{}]:{} {public}\n", f.endpoint.host(), f.endpoint.port()),
    )?;
    let preview = preview_known_hosts_file(&file)?;
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    trust.import_confirmed_batch(&[ConfirmedKnownHost {
        record: preview.entries[0].clone(),
        confirmation: BatchConfirmation::NewOnly,
    }])?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    h.disconnect();
    wait_state(&h, terminal).await;
    let before = f.events.auth.load(Ordering::SeqCst);
    *f.host.lock().unwrap() = new_key();
    let h = m.open(c, password())?.handle();
    assert!(matches!(
        wait_state(&h, terminal).await,
        SessionState::HostKeyChanged { .. }
    ));
    assert_eq!(f.events.auth.load(Ordering::SeqCst), before);
    assert_eq!(
        trust.list(0, 1)?[0].fingerprint,
        preview.entries[0].fingerprint
    );
    println!(
        "V11 SELECTED FILE EXPLICIT BATCH PIN REAL SSH ACCEPT / CHANGED KEY BLOCK BEFORE AUTH PASS"
    );
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn encrypted_key_memory_export_import_and_actual_auth() -> Result<()> {
    let generated = generate_key(KeyKind::Ed25519)?;
    assert!(matches!(
        export_encrypted_openssh(&generated, Zeroizing::new("short".into())),
        Err(EncryptedKeyError::InvalidPassphrase)
    ));
    let pass = || Zeroizing::new("synthetic-memory-passphrase".to_string());
    let pem = export_encrypted_openssh(&generated, pass())?;
    let parsed = PrivateKey::from_openssh(pem.as_bytes())?;
    assert!(parsed.is_encrypted());
    assert!(matches!(
        import_encrypted_openssh(pem.clone(), Zeroizing::new("wrong".into())),
        Err(EncryptedKeyError::Crypto)
    ));
    let plain = generated.to_openssh(russh::keys::ssh_key::LineEnding::LF)?;
    assert!(matches!(
        import_encrypted_openssh(plain, pass()),
        Err(EncryptedKeyError::Unsupported)
    ));
    assert!(matches!(
        import_encrypted_openssh(Zeroizing::new("malformed".into()), pass()),
        Err(EncryptedKeyError::Crypto)
    ));
    let restored = import_encrypted_openssh(pem, pass())?;
    assert_eq!(restored.public_key(), generated.public_key());
    let f = Fixture::start(restored.public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let h = m.open(c, AuthMaterial::PrivateKey(restored))?.handle();
    active(&h).await;
    h.disconnect();
    wait_state(&h, terminal).await;
    assert!(!std::fs::read(h.log_path())?
        .windows(b"PRIVATE KEY".len())
        .any(|s| s == b"PRIVATE KEY"));
    println!("V11 MEMORY ONLY ENCRYPTED OPENSSH EXPORT / WRONG PASS AND PLAINTEXT REJECT / RESTORED KEY REAL SYNTHETIC SSH AUTH PASS");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explicit_clone_and_reconnect_fresh_auth_no_replay_or_automatic_retry() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let primary = m.open(c.clone(), password())?.handle();
    active(&primary).await;
    assert_eq!(primary.origin(), SessionOrigin::Primary);
    assert!(matches!(
        m.reconnect(&primary, c.clone(), password()),
        Err(Failure::ReconnectRequiresTerminal)
    ));
    let mut rx = primary.take_output().unwrap();
    let mut seq = 0;
    primary.input(b"primary-only".to_vec())?;
    assert_eq!(
        read_exact_output(&mut rx, 12, &mut seq).await,
        b"primary-only"
    );
    let before = f.events.auth.load(Ordering::SeqCst);
    let clone = m.clone_session(&primary, c.clone(), password())?.handle();
    active(&clone).await;
    assert_ne!(clone.id(), primary.id());
    assert_eq!(
        clone.origin(),
        SessionOrigin::Clone {
            source_id: primary.id()
        }
    );
    assert_eq!(f.events.auth.load(Ordering::SeqCst), before + 1);
    assert_eq!(m.open(c.clone(), password())?.handle().id(), primary.id());
    assert_eq!(f.events.auth.load(Ordering::SeqCst), before + 1);
    let mut clone_rx = clone.take_output().unwrap();
    let mut clone_seq = 0;
    assert!(clone_rx.try_recv().is_err());
    clone.input(b"clone-only".to_vec())?;
    assert_eq!(
        read_exact_output(&mut clone_rx, 10, &mut clone_seq).await,
        b"clone-only"
    );
    assert!(rx.try_recv().is_err());
    let foreign = SessionManager::new(trust.clone(), p.join("foreign"))?;
    assert!(matches!(
        foreign.clone_session(&primary, c.clone(), password()),
        Err(Failure::SessionMismatch)
    ));
    let mut changed_cfg = c.clone();
    changed_cfg.key.username = "different-user".into();
    assert!(matches!(
        m.clone_session(&primary, changed_cfg, password()),
        Err(Failure::SessionMismatch)
    ));
    let wrong = m
        .clone_session(
            &primary,
            c.clone(),
            AuthMaterial::Password(Zeroizing::new("wrong-fixture".into())),
        )?
        .handle();
    assert_eq!(
        wait_state(&wrong, terminal).await,
        SessionState::Failed(Failure::Authentication)
    );
    assert_eq!(primary.state(), SessionState::Stage(Stage::Active));
    clone.disconnect();
    assert_eq!(wait_state(&clone, terminal).await, SessionState::Closed);
    assert_eq!(primary.state(), SessionState::Stage(Stage::Active));
    primary.disconnect();
    assert_eq!(wait_state(&primary, terminal).await, SessionState::Closed);
    assert!(matches!(
        m.clone_session(&primary, c.clone(), password()),
        Err(Failure::CloneRequiresActive)
    ));
    let auth_before = f.events.auth.load(Ordering::SeqCst);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(
        f.events.auth.load(Ordering::SeqCst),
        auth_before,
        "unexpected background retry"
    );
    let reconnected = m.reconnect(&primary, c.clone(), password())?.handle();
    active(&reconnected).await;
    assert_ne!(reconnected.id(), primary.id());
    assert_ne!(reconnected.log_path(), primary.log_path());
    assert_eq!(
        reconnected.origin(),
        SessionOrigin::Reconnect {
            previous_id: primary.id()
        }
    );
    assert!(matches!(
        m.reconnect(&primary, c.clone(), password()),
        Err(Failure::ReconnectConflict)
    ));
    let mut new_rx = reconnected.take_output().unwrap();
    let mut new_seq = 0;
    assert!(new_rx.try_recv().is_err());
    reconnected.input(b"new".to_vec())?;
    assert_eq!(
        read_exact_output(&mut new_rx, 3, &mut new_seq).await,
        b"new"
    );
    reconnected.disconnect();
    assert_eq!(
        wait_state(&reconnected, terminal).await,
        SessionState::Closed
    );
    *f.host.lock().unwrap() = new_key();
    let auth_before = f.events.auth.load(Ordering::SeqCst);
    let blocked = m.reconnect(&reconnected, c.clone(), password())?.handle();
    assert!(matches!(
        wait_state(&blocked, terminal).await,
        SessionState::HostKeyChanged { .. }
    ));
    assert_eq!(f.events.auth.load(Ordering::SeqCst), auth_before);
    assert!(matches!(
        m.reconnect(&blocked, c, password()),
        Err(Failure::ReconnectNeedsTrust)
    ));
    wait_no_sessions(&[&f]).await;
    println!("V12 CLONE INDEPENDENT FRESH AUTH / NO OUTPUT REPLAY / PRIMARY DEDUP / FOREIGN OR WRONG PROFILE REFUSED / NO AUTO RETRY / MANUAL RECONNECT NEW ID LOG / CHANGED KEY BLOCK PASS");
    Ok(())
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_ipv6_and_localhost_resolver_distinct_host_pins() -> Result<()> {
    let f6 = Fixture::start_ip(
        new_key().public_key().clone(),
        true,
        PASSWORD,
        "::1".parse()?,
    )
    .await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c6 = cfg(Endpoint::new("[::1]", f6.endpoint.port())?);
    assert_eq!(c6.key.endpoint, f6.endpoint);
    approve_unknown(&m, &trust, &c6).await;
    let h = m.open(c6, password())?.handle();
    active(&h).await;
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"ipv6".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 4, &mut seq).await, b"ipv6");
    h.disconnect();
    wait_state(&h, terminal).await;
    let f4 = Fixture::start(new_key().public_key().clone(), true).await?;
    let addrs: Vec<_> = tokio::net::lookup_host(("localhost", f4.endpoint.port()))
        .await?
        .collect();
    assert!(!addrs.is_empty() && addrs.iter().all(|a| a.ip().is_loopback()));
    let c4 = cfg(f4.endpoint.clone());
    approve_unknown(&m, &trust, &c4).await;
    let local = cfg(Endpoint::new("LOCALHOST.", f4.endpoint.port())?);
    let h = m.open(local.clone(), password())?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&h, terminal).await else {
        panic!("IP pin must not implicitly trust hostname")
    };
    assert_eq!(ch.endpoint.host(), "localhost");
    assert_eq!(
        ch.fingerprint,
        trust
            .list(0, 100)?
            .iter()
            .find(|r| r.endpoint == f4.endpoint)
            .unwrap()
            .fingerprint
    );
    trust.approve(&ch)?;
    let h = m.open(local, password())?.handle();
    active(&h).await;
    let mut rx = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"resolver".to_vec())?;
    assert_eq!(read_exact_output(&mut rx, 8, &mut seq).await, b"resolver");
    h.disconnect();
    wait_state(&h, terminal).await;
    assert_eq!(trust.list(0, 100)?.len(), 3);
    println!("V12 ACTUAL IPV6 LOOPBACK SSH NONDEFAULT PORT / LOCALHOST OS RESOLVER V4={} V6={} / DISTINCT HOST PINS PASS",addrs.iter().filter(|a|a.is_ipv4()).count(),addrs.iter().filter(|a|a.is_ipv6()).count());
    Ok(())
}

struct IdleWireFixture {
    address: SocketAddr,
    up: Arc<AtomicUsize>,
    down: Arc<AtomicUsize>,
    block_down: Arc<std::sync::atomic::AtomicBool>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}
impl Drop for IdleWireFixture {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort()
    }
}
impl IdleWireFixture {
    async fn start(target: SocketAddr) -> Result<Self> {
        ensure!(target.ip().is_loopback());
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let address = listener.local_addr()?;
        let up = Arc::new(AtomicUsize::new(0));
        let down = Arc::new(AtomicUsize::new(0));
        let block_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let cancel = CancellationToken::new();
        let (u, d, b, t) = (up.clone(), down.clone(), block_down.clone(), cancel.clone());
        let task = tokio::spawn(async move {
            loop {
                let accepted =
                    tokio::select! {biased;_=t.cancelled()=>return,r=listener.accept()=>r};
                let Ok((left, peer)) = accepted else { return };
                if !peer.ip().is_loopback() {
                    continue;
                }
                let Ok(right) = TcpStream::connect(target).await else {
                    continue;
                };
                let (mut left_r, mut left_w) = left.into_split();
                let (mut right_r, mut right_w) = right.into_split();
                let (u, d, b, t) = (u.clone(), d.clone(), b.clone(), t.clone());
                tokio::spawn(async move {
                    let upstream = async {
                        let mut buf = [0u8; 4096];
                        loop {
                            let n = left_r.read(&mut buf).await?;
                            if n == 0 {
                                break;
                            }
                            u.fetch_add(n, Ordering::SeqCst);
                            right_w.write_all(&buf[..n]).await?;
                        }
                        Ok::<(), std::io::Error>(())
                    };
                    let downstream = async {
                        let mut buf = [0u8; 4096];
                        loop {
                            let n = right_r.read(&mut buf).await?;
                            if n == 0 {
                                break;
                            }
                            d.fetch_add(n, Ordering::SeqCst);
                            if !b.load(Ordering::SeqCst) {
                                left_w.write_all(&buf[..n]).await?;
                            }
                        }
                        Ok::<(), std::io::Error>(())
                    };
                    let _ = tokio::select! {biased;_=t.cancelled()=>Ok(()),r=upstream=>r,r=downstream=>r};
                });
            }
        });
        Ok(Self {
            address,
            up,
            down,
            block_down,
            cancel,
            task,
        })
    }
    fn counts(&self) -> (usize, usize) {
        (
            self.up.load(Ordering::SeqCst),
            self.down.load(Ordering::SeqCst),
        )
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keepalive_idle_encrypted_wire_and_response_loss_typed_timeout() -> Result<()> {
    let server = Fixture::start(new_key().public_key().clone(), true).await?;
    let wire = IdleWireFixture::start(fixture_addr(&server)).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let mut c = cfg(Endpoint::new("127.0.0.1", wire.address.port())?);
    c.keepalive = None;
    approve_unknown(&m, &trust, &c).await;
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (a, b) = wire.counts();
    tokio::time::sleep(Duration::from_millis(700)).await;
    let (x, y) = wire.counts();
    let off = (x - a, y - b);
    h.disconnect();
    wait_state(&h, terminal).await;
    c.keepalive = Some(Duration::from_millis(200));
    let h = m.open(c.clone(), password())?.handle();
    active(&h).await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    let (a, b) = wire.counts();
    tokio::time::sleep(Duration::from_millis(700)).await;
    let (x, y) = wire.counts();
    let on = (x - a, y - b);
    assert!(
        on.0 > off.0 && on.1 > off.1,
        "expected idle bidirectional encrypted traffic with keepalive: off={off:?} on={on:?}"
    );
    assert_eq!(h.state(), SessionState::Stage(Stage::Active));
    // Controlled synthetic response loss: TCP remains open and upstream traffic
    // reaches server; encrypted replies discarded without reading payload.
    wire.block_down.store(true, Ordering::SeqCst);
    let reason = wait_state(&h, terminal).await;
    assert_eq!(reason, SessionState::Failed(Failure::KeepaliveTimeout));
    let before = server.events.auth.load(Ordering::SeqCst);
    let retry = m.reconnect(&h, c, password())?.handle();
    tokio::time::sleep(Duration::from_millis(100)).await;
    retry.disconnect();
    assert_eq!(wait_state(&retry, terminal).await, SessionState::Cancelled);
    assert_eq!(server.events.auth.load(Ordering::SeqCst), before);
    println!(
        "V12 EXPLICIT MANUAL RECONNECT CANCELLATION DURING STALLED HANDSHAKE BEFORE AUTH PASS"
    );
    println!("V12 KEEPALIVE SYNTHETIC IDLE ENCRYPTED TRANSPORT BYTES OFF={off:?} ON={on:?} / RESPONSE LOSS TYPED KEEPALIVE TIMEOUT PASS");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn explicit_clone_limit_and_manager_drop_close_all() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let primary = m.open(c.clone(), password())?.handle();
    active(&primary).await;
    let mut handles = Vec::new();
    for _ in 0..16 {
        let h = m.clone_session(&primary, c.clone(), password())?.handle();
        active(&h).await;
        handles.push(h)
    }
    let before = f.events.accepts.load(Ordering::SeqCst);
    assert!(matches!(
        m.clone_session(&primary, c.clone(), password()),
        Err(Failure::CloneLimit)
    ));
    assert_eq!(f.events.accepts.load(Ordering::SeqCst), before);
    assert_eq!(m.open(c, password())?.handle().id(), primary.id());
    drop(m);
    assert_eq!(wait_state(&primary, terminal).await, SessionState::Closed);
    for h in handles {
        assert_eq!(wait_state(&h, terminal).await, SessionState::Closed)
    }
    wait_no_sessions(&[&f]).await;
    println!("V12 16 EXPLICIT CLONE CAP / REFUSAL BEFORE IO / MANAGER DROP CLOSES PRIMARY AND ALL CLONES PASS");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v013_algorithm_policy_actual_negotiation_no_fallback_and_inheritance() -> Result<()> {
    use std::borrow::Cow;
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    *f.events.preferred.lock().unwrap() = Some(russh::Preferred {
        cipher: Cow::Owned(vec![russh::cipher::AES_128_CTR]),
        mac: Cow::Owned(vec![russh::mac::HMAC_SHA256]),
        ..Default::default()
    });
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    let aead = AlgorithmPolicy::Curve25519Ed25519Aead;
    let ctr = AlgorithmPolicy::Curve25519Ed25519CtrSha2;

    // No common cipher must not fall back to Modern or authenticate.
    let h = m.open_with_policy(c.clone(), password(), aead)?.handle();
    assert_eq!(
        wait_state(&h, terminal).await,
        SessionState::Failed(Failure::AlgorithmMismatch)
    );
    assert!(h.diagnostics()?.is_empty());
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);

    // Restrictive policy still demands exact endpoint host approval.
    let h = m.open_with_policy(c.clone(), password(), ctr)?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&h, terminal).await else {
        panic!("strict selected policy did not request host approval");
    };
    assert_eq!(f.events.auth.load(Ordering::SeqCst), 0);
    trust.approve(&ch)?;
    let h = m.open_with_policy(c.clone(), password(), ctr)?.handle();
    active(&h).await;
    let d = h.diagnostics()?.remove(0);
    assert_eq!(d.algorithms.kex, "curve25519-sha256");
    assert_eq!(d.algorithms.host_key, "ssh-ed25519");
    assert_eq!(d.algorithms.client_cipher, "aes128-ctr");
    assert_eq!(d.algorithms.server_cipher, "aes128-ctr");
    assert_eq!(d.algorithms.client_mac, "hmac-sha2-256");
    assert_eq!(d.algorithms.server_mac, "hmac-sha2-256");
    assert!(d.algorithms.strict_kex);
    assert_eq!(h.algorithm_policy(), ctr);
    let accepts = f.events.accepts.load(Ordering::SeqCst);
    assert!(matches!(
        m.open(c.clone(), password()),
        Err(Failure::AlgorithmPolicyConflict)
    ));
    assert!(matches!(
        m.open_with_policy(c.clone(), password(), aead),
        Err(Failure::AlgorithmPolicyConflict)
    ));
    assert_eq!(
        m.open_with_policy(c.clone(), password(), ctr)?
            .handle()
            .id(),
        h.id()
    );
    assert_eq!(f.events.accepts.load(Ordering::SeqCst), accepts);

    let clone = m.clone_session(&h, c.clone(), password())?.handle();
    active(&clone).await;
    assert_eq!(clone.algorithm_policy(), ctr);
    assert_eq!(
        clone.diagnostics()?[0].algorithms.client_cipher,
        "aes128-ctr"
    );
    clone.disconnect();
    wait_state(&clone, terminal).await;
    let mut out = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"policy-live".to_vec())?;
    assert_eq!(
        read_exact_output(&mut out, 11, &mut seq).await,
        b"policy-live"
    );
    h.disconnect();
    wait_state(&h, terminal).await;

    // Manual reconnect preserves the chosen profile; no silent default.
    let again = m.reconnect(&h, c.clone(), password())?.handle();
    active(&again).await;
    assert_eq!(again.algorithm_policy(), ctr);
    assert_eq!(
        again.diagnostics()?[0].algorithms.client_cipher,
        "aes128-ctr"
    );
    again.disconnect();
    wait_state(&again, terminal).await;

    // Change host key on the same endpoint: hard block before auth.
    *f.host.lock().unwrap() = new_key();
    let before_auth = f.events.auth.load(Ordering::SeqCst);
    let blocked = m.open_with_policy(c.clone(), password(), ctr)?.handle();
    assert!(matches!(
        wait_state(&blocked, terminal).await,
        SessionState::HostKeyChanged { .. }
    ));
    assert_eq!(f.events.auth.load(Ordering::SeqCst), before_auth);
    assert!(blocked.diagnostics()?.is_empty());

    // AEAD positive fixture uses a new endpoint, explicitly pinned.
    let a = Fixture::start(new_key().public_key().clone(), true).await?;
    *a.events.preferred.lock().unwrap() = Some(russh::Preferred {
        cipher: Cow::Owned(vec![russh::cipher::CHACHA20_POLY1305]),
        ..Default::default()
    });
    let ca = cfg(a.endpoint.clone());
    let pending = m.open_with_policy(ca.clone(), password(), aead)?.handle();
    let SessionState::HostKeyApprovalRequired(ch) = wait_state(&pending, terminal).await else {
        panic!("AEAD trust prompt missing")
    };
    trust.approve(&ch)?;
    let ae = m.open_with_policy(ca, password(), aead)?.handle();
    active(&ae).await;
    let d = ae.diagnostics()?.remove(0);
    assert_eq!(d.algorithms.client_cipher, "chacha20-poly1305@openssh.com");
    assert_eq!(d.algorithms.server_cipher, "chacha20-poly1305@openssh.com");
    assert!(d.algorithms.strict_kex);
    ae.disconnect();
    wait_state(&ae, terminal).await;
    println!("V013 ACTUAL RESTRICTIVE CTR/AEAD NEGOTIATION BOTH DIRECTIONS; STRICT KEX; NO COMMON CIPHER NO FALLBACK/AUTH; DEDUP CONFLICT; CLONE/RECONNECT POLICY INHERITED; HOST CHANGE BEFORE AUTH PASS");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn v013_observe_automatic_peer_rekey_fixture_only() -> Result<()> {
    let f = Fixture::start(new_key().public_key().clone(), true).await?;
    // Only the synthetic server gets short rekey limits. Product defaults unchanged.
    *f.events.limits.lock().unwrap() = Some(russh::Limits::new(
        64 * 1024,
        64 * 1024,
        Duration::from_secs(1),
    ));
    let p = workspace();
    let trust = TrustStore::open(p.join("known.sqlite"))?;
    let m = SessionManager::new(trust.clone(), p.join("logs"))?;
    let c = cfg(f.endpoint.clone());
    approve_unknown(&m, &trust, &c).await;
    let h = m.open(c, password())?.handle();
    active(&h).await;
    let before = h.diagnostics()?[0].kex_count;
    let mut out = h.take_output().unwrap();
    let mut seq = 0;
    h.input(b"burst".to_vec())?;
    let actual = read_exact_output(&mut out, BURST_SIZE, &mut seq).await;
    assert!(actual
        .iter()
        .enumerate()
        .all(|(i, b)| *b == (i % 251) as u8));
    let after = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let count = h.diagnostics().unwrap()[0].kex_count;
            if count > before {
                break count;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    })
    .await?;
    h.input(b"after-rekey".to_vec())?;
    assert_eq!(
        read_exact_output(&mut out, 11, &mut seq).await,
        b"after-rekey"
    );
    assert_eq!(h.state(), SessionState::Stage(Stage::Active));
    h.disconnect();
    wait_state(&h, terminal).await;
    println!("V013 SYNTHETIC PEER AUTOMATIC REKEY KEX COUNT {before}->{after}; 1MiB exact terminal bytes, post-rekey echo PASS; not fresh host-pin proof; explicit production rekey unavailable");
    Ok(())
}

#[tokio::test(flavor="multi_thread",worker_threads=4)]
async fn distinct_saved_profile_scopes_same_endpoint_fresh_auth_and_lifecycle()->Result<()>{
 let f=Fixture::start(new_key().public_key().clone(),true).await?;
 let p=workspace();let trust=TrustStore::open(p.join("known.sqlite"))?;let m=SessionManager::new(trust.clone(),p.join("logs"))?;
 let c=cfg(f.endpoint.clone());approve_unknown(&m,&trust,&c).await;
 let a=uuid::Uuid::new_v4();let b=uuid::Uuid::new_v4();
 let before=f.events.auth.load(Ordering::SeqCst);
 let x=m.open_with_profile_scope(c.clone(),password(),AlgorithmPolicy::Modern,Some(a))?.handle();active(&x).await;
 let y=m.open_with_profile_scope(c.clone(),password(),AlgorithmPolicy::Modern,Some(b))?.handle();active(&y).await;
 assert_ne!(x.id(),y.id());assert_ne!(x.log_path(),y.log_path());assert_eq!(x.profile_scope(),Some(a));assert_eq!(y.profile_scope(),Some(b));
 assert_eq!(f.events.auth.load(Ordering::SeqCst),before+2);
 assert_eq!(m.open_with_profile_scope(c.clone(),password(),AlgorithmPolicy::Modern,Some(a))?.handle().id(),x.id());
 let z=m.open(c.clone(),password())?.handle();active(&z).await;assert_eq!(z.profile_scope(),None);assert_ne!(z.id(),x.id());
 let clone=m.clone_session(&x,c.clone(),password())?.handle();active(&clone).await;assert_eq!(clone.profile_scope(),Some(a));assert_ne!(clone.id(),x.id());
 x.disconnect();assert_eq!(wait_state(&x,terminal).await,SessionState::Closed);
 let new=m.reconnect(&x,c.clone(),password())?.handle();active(&new).await;assert_eq!(new.profile_scope(),Some(a));assert_ne!(new.id(),x.id());
 assert_eq!(y.state(),SessionState::Stage(Stage::Active));
 for h in [&y,&z,&clone,&new]{h.disconnect();assert_eq!(wait_state(h,terminal).await,SessionState::Closed);}
 Ok(())
}