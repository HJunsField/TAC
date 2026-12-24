use russh::{client, Channel};
use std::{
    collections::{HashMap, HashSet},
    net::{IpAddr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use thiserror::Error;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::{mpsc, OwnedSemaphorePermit, Semaphore},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};
use uuid::Uuid;

const MAX_TUNNELS: usize = 16;
const MAX_STREAMS: usize = 8;
const TIMEOUT: Duration = Duration::from_secs(5);
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ForwardSpec {
    Local {
        bind: SocketAddr,
        target: SocketAddr,
    },
    Remote {
        bind: SocketAddr,
        target: SocketAddr,
    },
    Dynamic {
        bind: SocketAddr,
        allow: Vec<SocketAddr>,
    },
}
impl ForwardSpec {
    pub fn validate(&self) -> Result<(), ForwardError> {
        let valid_bind = |a: &SocketAddr| a.ip().is_loopback();
        let valid_target = |a: &SocketAddr| a.ip().is_loopback() && a.port() != 0;
        match self {
            Self::Local { bind, target } | Self::Remote { bind, target }
                if valid_bind(bind) && valid_target(target) =>
            {
                Ok(())
            }
            Self::Dynamic { bind, allow }
                if valid_bind(bind)
                    && !allow.is_empty()
                    && allow.len() <= 16
                    && allow.iter().all(valid_target)
                    && allow.iter().copied().collect::<HashSet<_>>().len() == allow.len() =>
            {
                Ok(())
            }
            _ => Err(ForwardError::ScopeDenied),
        }
    }
    pub fn local(target: SocketAddr) -> Self {
        Self::Local {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            target,
        }
    }
    pub fn remote(target: SocketAddr) -> Self {
        Self::Remote {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            target,
        }
    }
    pub fn dynamic(allow: Vec<SocketAddr>) -> Self {
        Self::Dynamic {
            bind: SocketAddr::from(([127, 0, 0, 1], 0)),
            allow,
        }
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForwardInfo {
    pub id: Uuid,
    pub spec: ForwardSpec,
    pub bound: SocketAddr,
    pub busy_streams: usize,
}
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ForwardError {
    #[error("forwarding restricted to explicitly selected loopback endpoints")]
    ScopeDenied,
    #[error("listener bind failed (port unavailable or permission denied)")]
    Bind,
    #[error("remote forwarding disabled outside explicit fixture test")]
    RemoteDisabled,
    #[error("forwarding request denied by SSH server")]
    ServerDenied,
    #[error("remote listener state uncertain; session must close")]
    RemoteStateUncertain,
    #[error("expected tunnel specification is stale")]
    Stale,
    #[error("tunnel has active or queued streams")]
    Busy,
    #[error("same bound port edit requires explicit stop and restart")]
    EditRequiresStop,
    #[error("forwarding not found")]
    NotFound,
    #[error("forwarding resource limit reached")]
    Limit,
    #[error("session is closed")]
    Closed,
    #[error("forwarding operation timed out")]
    Timeout,
    #[error("forwarding teardown could not be confirmed; session must close")]
    CleanupUnconfirmed,
}
impl ForwardError {
    pub(crate) fn fatal(&self) -> bool {
        matches!(self, Self::RemoteStateUncertain | Self::CleanupUnconfirmed)
    }
}
#[derive(Clone)]
struct Route {
    target: SocketAddr,
    cancel: CancellationToken,
    tracker: TaskTracker,
    permits: Arc<Semaphore>,
}
#[derive(Clone, Default)]
pub(crate) struct RemoteRoutes {
    enabled: bool,
    routes: Arc<Mutex<HashMap<SocketAddr, Route>>>,
}
impl RemoteRoutes {
    pub(crate) fn fixture(enabled: bool) -> Self {
        Self {
            enabled,
            ..Self::default()
        }
    }
    pub(crate) async fn incoming(
        &self,
        channel: Channel<client::Msg>,
        connected_address: &str,
        connected_port: u32,
        origin_address: &str,
        reply: client::ChannelOpenHandle,
    ) {
        if !self.enabled {
            reply
                .reject(russh::ChannelOpenFailure::AdministrativelyProhibited)
                .await;
            return;
        }
        let Ok(address) = connected_address.parse::<IpAddr>() else {
            return;
        };
        let Ok(port) = u16::try_from(connected_port) else {
            return;
        };
        if !address.is_loopback()
            || !origin_address
                .parse::<IpAddr>()
                .is_ok_and(|ip| ip.is_loopback())
        {
            return;
        }
        let Some((route, _pending)) = self.routes.lock().ok().and_then(|m| {
            m.get(&SocketAddr::new(address, port))
                .map(|r| (r.clone(), r.tracker.token()))
        }) else {
            return;
        };
        if route.cancel.is_cancelled() {
            return;
        }
        let Ok(permit) = route.permits.clone().try_acquire_owned() else {
            return;
        };
        let Ok(Ok(stream)) = (tokio::select! {biased;_=route.cancel.cancelled()=>return,r=tokio::time::timeout(TIMEOUT,TcpStream::connect(route.target))=>r})
        else {
            return;
        };
        if route.cancel.is_cancelled() {
            return;
        }
        reply.accept().await;
        let token = route.cancel.clone();
        route.tracker.spawn(relay(stream, channel, token, permit));
    }
}
struct Item {
    info: ForwardInfo,
    cancel: CancellationToken,
    tracker: TaskTracker,
    permits: Arc<Semaphore>,
}
pub(crate) struct RelayRequest {
    id: Uuid,
    target: SocketAddr,
    peer: SocketAddr,
    stream: TcpStream,
    socks: bool,
    permit: OwnedSemaphorePermit,
}
pub(crate) struct ForwardRegistry {
    items: HashMap<Uuid, Item>,
    remote: RemoteRoutes,
    parent: CancellationToken,
    accepts: mpsc::Sender<RelayRequest>,
}
impl ForwardRegistry {
    pub(crate) fn new(
        remote: RemoteRoutes,
        parent: CancellationToken,
    ) -> (Self, mpsc::Receiver<RelayRequest>) {
        let (tx, rx) = mpsc::channel(16);
        (
            Self {
                items: HashMap::new(),
                remote,
                parent,
                accepts: tx,
            },
            rx,
        )
    }
    pub(crate) fn list(&self) -> Vec<ForwardInfo> {
        self.items
            .values()
            .map(|i| {
                let mut info = i.info.clone();
                info.busy_streams = MAX_STREAMS - i.permits.available_permits();
                info
            })
            .collect()
    }
    pub(crate) async fn start<H: client::Handler>(
        &mut self,
        connection: &client::Handle<H>,
        spec: ForwardSpec,
    ) -> Result<ForwardInfo, ForwardError> {
        spec.validate()?;
        if self.items.len() >= MAX_TUNNELS {
            return Err(ForwardError::Limit);
        }
        if self.parent.is_cancelled() {
            return Err(ForwardError::Closed);
        }
        let id = Uuid::new_v4();
        let cancel = self.parent.child_token();
        let tracker = TaskTracker::new();
        let permits = Arc::new(Semaphore::new(MAX_STREAMS));
        let bound = match &spec {
            ForwardSpec::Remote { bind, target } => {
                if !self.remote.enabled {
                    return Err(ForwardError::RemoteDisabled);
                }
                let result = tokio::select! {biased;_=self.parent.cancelled()=>return Err(ForwardError::RemoteStateUncertain),r=tokio::time::timeout(TIMEOUT,connection.tcpip_forward(bind.ip().to_string(),bind.port().into()))=>r};
                let port = match result {
                    Ok(Ok(p)) => {
                        u16::try_from(p).map_err(|_| ForwardError::RemoteStateUncertain)?
                    }
                    Ok(Err(russh::Error::RequestDenied)) => return Err(ForwardError::ServerDenied),
                    _ => return Err(ForwardError::RemoteStateUncertain),
                };
                // For explicit nonzero requests russh returns the bound port (or 0 if server has no payload).
                let port = if port == 0 && bind.port() != 0 {
                    bind.port()
                } else {
                    port
                };
                if port == 0 || (bind.port() != 0 && port != bind.port()) {
                    return Err(ForwardError::RemoteStateUncertain);
                }
                let actual = SocketAddr::new(bind.ip(), port);
                let route = Route {
                    target: *target,
                    cancel: cancel.clone(),
                    tracker: tracker.clone(),
                    permits: permits.clone(),
                };
                let mut routes = self
                    .remote
                    .routes
                    .lock()
                    .map_err(|_| ForwardError::RemoteStateUncertain)?;
                if routes.contains_key(&actual) {
                    return Err(ForwardError::RemoteStateUncertain);
                }
                routes.insert(actual, route);
                actual
            }
            ForwardSpec::Local { bind, .. } | ForwardSpec::Dynamic { bind, .. } => {
                let listener = TcpListener::bind(bind)
                    .await
                    .map_err(|_| ForwardError::Bind)?;
                let actual = listener.local_addr().map_err(|_| ForwardError::Bind)?;
                let listener_spec = spec.clone();
                let token = cancel.clone();
                let tx = self.accepts.clone();
                let limiter = permits.clone();
                let tasks = tracker.clone();
                tracker.spawn(async move {
                    listen(id, listener, listener_spec, token, tx, limiter, tasks).await
                });
                actual
            }
        };
        let info = ForwardInfo {
            id,
            spec,
            bound,
            busy_streams: 0,
        };
        self.items.insert(
            id,
            Item {
                info: info.clone(),
                cancel,
                tracker,
                permits,
            },
        );
        Ok(info)
    }

    /// Replace a stopped/idle local tunnel without sacrificing the old listener
    /// if validation or the new bind fails. A fixed same-port change needs a
    /// separately explicit stop/restart, avoiding a non-atomic unbind/rebind.
    pub(crate) async fn edit<H: client::Handler>(
        &mut self,
        connection: &client::Handle<H>,
        id: Uuid,
        expected: ForwardSpec,
        replacement: ForwardSpec,
    ) -> Result<ForwardInfo, ForwardError> {
        replacement.validate()?;
        let item = self.items.get(&id).ok_or(ForwardError::NotFound)?;
        if item.info.spec != expected {
            return Err(ForwardError::Stale);
        }
        if matches!(expected, ForwardSpec::Remote { .. })
            || matches!(replacement, ForwardSpec::Remote { .. })
        {
            return Err(ForwardError::RemoteDisabled);
        }
        if replacement == expected {
            let mut info = item.info.clone();
            info.busy_streams = MAX_STREAMS - item.permits.available_permits();
            return Ok(info);
        }
        let bind = match &replacement {
            ForwardSpec::Local { bind, .. } | ForwardSpec::Dynamic { bind, .. } => *bind,
            ForwardSpec::Remote { .. } => return Err(ForwardError::RemoteDisabled),
        };
        if bind.port() != 0 && bind.port() == item.info.bound.port() {
            return Err(ForwardError::EditRequiresStop);
        }
        // Hold all old permits before staging; existing or queued streams mean Busy.
        // During explicit edit, newly accepted old connections are refused, never
        // silently terminated after acquiring their own stream permit.
        let _quiesce = item
            .permits
            .clone()
            .try_acquire_many_owned(MAX_STREAMS as u32)
            .map_err(|_| ForwardError::Busy)?;
        let staged = self.start(connection, replacement).await?;
        if self.stop(connection, id).await.is_err() {
            let _ = self.stop(connection, staged.id).await;
            return Err(ForwardError::CleanupUnconfirmed);
        }
        Ok(staged)
    }

    pub(crate) async fn stop<H: client::Handler>(
        &mut self,
        connection: &client::Handle<H>,
        id: Uuid,
    ) -> Result<(), ForwardError> {
        let item = self.items.remove(&id).ok_or(ForwardError::NotFound)?;
        item.cancel.cancel();
        let mut remote_result = Ok(());
        if matches!(item.info.spec, ForwardSpec::Remote { .. }) {
            if let Ok(mut routes) = self.remote.routes.lock() {
                routes.remove(&item.info.bound);
            } else {
                remote_result = Err(ForwardError::CleanupUnconfirmed)
            }
            let result = tokio::time::timeout(
                TIMEOUT,
                connection.cancel_tcpip_forward(
                    item.info.bound.ip().to_string(),
                    item.info.bound.port().into(),
                ),
            )
            .await;

            if !matches!(result, Ok(Ok(()))) {
                remote_result = Err(ForwardError::CleanupUnconfirmed)
            }
        }
        item.cancel.cancel();
        item.tracker.close();

        if tokio::time::timeout(TIMEOUT, item.tracker.wait())
            .await
            .is_err()
        {
            return Err(ForwardError::CleanupUnconfirmed);
        }
        remote_result
    }
    pub(crate) async fn shutdown<H: client::Handler>(
        &mut self,
        connection: &client::Handle<H>,
    ) -> Result<(), ForwardError> {
        let ids: Vec<_> = self.items.keys().copied().collect();
        let mut result = Ok(());
        for id in ids {
            if self.stop(connection, id).await.is_err() {
                result = Err(ForwardError::CleanupUnconfirmed)
            }
        }
        result
    }
    pub(crate) async fn open_relay<H: client::Handler>(
        &self,
        connection: &client::Handle<H>,
        mut request: RelayRequest,
    ) {
        let Some(item) = self.items.get(&request.id) else {
            return;
        };
        let allowed = match &item.info.spec {
            ForwardSpec::Local { target, .. } => *target == request.target,
            ForwardSpec::Dynamic { allow, .. } => allow.contains(&request.target),
            _ => false,
        };
        if !allowed || item.cancel.is_cancelled() {
            if request.socks {
                let _ = socks_reply(&mut request.stream, 2).await;
            }
            return;
        }
        let result = tokio::select! {biased;_=item.cancel.cancelled()=>return,r=tokio::time::timeout(TIMEOUT,connection.channel_open_direct_tcpip(request.target.ip().to_string(),request.target.port().into(),request.peer.ip().to_string(),request.peer.port().into()))=>r};
        let Ok(Ok(channel)) = result else {
            if request.socks {
                let _ = socks_reply(&mut request.stream, 5).await;
            }
            return;
        };
        if request.socks && socks_reply(&mut request.stream, 0).await.is_err() {
            return;
        }
        item.tracker.spawn(relay(
            request.stream,
            channel,
            item.cancel.clone(),
            request.permit,
        ));
    }
}
async fn listen(
    id: Uuid,
    listener: TcpListener,
    spec: ForwardSpec,
    cancel: CancellationToken,
    tx: mpsc::Sender<RelayRequest>,
    permits: Arc<Semaphore>,
    tracker: TaskTracker,
) {
    loop {
        let result = tokio::select! {biased;_=cancel.cancelled()=>return,r=listener.accept()=>r};
        let Ok((mut stream, peer)) = result else {
            return;
        };
        if !peer.ip().is_loopback() {
            continue;
        }
        let Ok(permit) = permits.clone().try_acquire_owned() else {
            continue;
        };
        let spec = spec.clone();
        let token = cancel.clone();
        let tx = tx.clone();
        tracker.spawn(async move{
    let (target,socks)=match spec{
      ForwardSpec::Local{target,..}=>(target,false),
      ForwardSpec::Dynamic{allow,..}=>{
       let target=tokio::select!{biased;_=token.cancelled()=>return,r=tokio::time::timeout(TIMEOUT,socks_handshake(&mut stream,&allow))=>r};
       let Ok(Ok(target))=target else{return};(target,true)
      }
      _=>return
    };
    let request=RelayRequest{id,target,peer,stream,socks,permit};
    let _=tokio::select!{biased;_=token.cancelled()=>return,r=tx.send(request)=>r};
  });
    }
}
async fn relay(
    mut stream: TcpStream,
    mut channel: Channel<client::Msg>,
    cancel: CancellationToken,
    _permit: OwnedSemaphorePermit,
) {
    // Explicit channel close instead of a best-effort async Drop close racing other global requests.
    {
        let writer = channel.make_writer();
        let reader = channel.make_reader();
        let mut ssh = tokio::io::join(reader, writer);
        let _ = tokio::select! {biased;_=cancel.cancelled()=>Ok((0,0)),r=tokio::io::copy_bidirectional(&mut stream,&mut ssh)=>r};
        let _ = tokio::time::timeout(Duration::from_millis(500), ssh.shutdown()).await;
    }
    let _ = tokio::time::timeout(Duration::from_millis(500), stream.shutdown()).await;
    let _ = tokio::time::timeout(Duration::from_secs(1), channel.close()).await;
}
async fn socks_reply(stream: &mut TcpStream, code: u8) -> std::io::Result<()> {
    stream.write_all(&[5, code, 0, 1, 127, 0, 0, 1, 0, 0]).await
}
async fn socks_handshake(
    stream: &mut TcpStream,
    allow: &[SocketAddr],
) -> std::io::Result<SocketAddr> {
    let err = || std::io::Error::other("SOCKS request rejected");
    let mut greeting = [0u8; 2];
    stream.read_exact(&mut greeting).await?;
    if greeting[0] != 5 || greeting[1] == 0 {
        return Err(err());
    }
    let mut methods = vec![0; greeting[1] as usize];
    stream.read_exact(&mut methods).await?;
    if !methods.contains(&0) {
        stream.write_all(&[5, 255]).await?;
        return Err(err());
    }
    stream.write_all(&[5, 0]).await?;
    let mut head = [0u8; 4];
    stream.read_exact(&mut head).await?;
    if head[0] != 5 || head[2] != 0 || head[1] != 1 {
        socks_reply(stream, 7).await?;
        return Err(err());
    }
    let ip = match head[3] {
        1 => {
            let mut bytes = [0; 4];
            stream.read_exact(&mut bytes).await?;
            IpAddr::from(bytes)
        }
        4 => {
            let mut bytes = [0; 16];
            stream.read_exact(&mut bytes).await?;
            IpAddr::from(bytes)
        }
        _ => {
            socks_reply(stream, 8).await?;
            return Err(err());
        }
    };
    let port = stream.read_u16().await?;
    let target = SocketAddr::new(ip, port);
    if !target.ip().is_loopback() || !allow.contains(&target) {
        socks_reply(stream, 2).await?;
        return Err(err());
    }
    Ok(target)
}
