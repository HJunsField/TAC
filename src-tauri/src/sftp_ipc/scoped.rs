//! P1 scoped fixture-only SFTP actor adapter. Source-only draft, not registered.
//! Every request is bound to a native main-window label and explicit session ID.
//! Real path selection requires a same-handle transfer API; not enabled here.
pub(crate) mod picker_confirm;
pub(crate) mod selected_download;
pub(crate) mod location_ipc;
pub(crate) mod held_app;
use super::{error, get, queue, request_page,
    source, worker, browse_worker, AppState, Challenge, Command, Handle, Job, Jobs, JobView, Page, Row, Target};
use std::{collections::{HashMap,HashSet},path::{Path,PathBuf},sync::{Arc,Mutex},time::{Duration,SystemTime,Instant}};
use serde::{Deserialize,Serialize};
use tauri::{State,WebviewWindow,WebviewWindowBuilder,WebviewUrl,WindowEvent,Manager,Emitter};
use std::sync::atomic::{AtomicUsize,Ordering};
use tokio::sync::{mpsc,oneshot,Mutex as AsyncMutex};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use zeroize::Zeroizing;
use tac_ssh_core::{AuthMaterial,Endpoint,TrustChallenge,TrustDecision,TrustStore};
use crate::known_hosts_admin::KnownHostsAdmin;
use tac_sftp_core::{ConnectConfig,LocalDirectoryCursor,LocalPath,SftpConnection,ReadOnlySftp,QUEUE_CAPACITY};

const MAX_SCOPED_SESSIONS:usize=8;
const MAX_GENERATED:usize=8;
const PAYLOAD_LEN:usize=1_048_589;
const CLOSE_UI_DEADLINE:Duration=Duration::from_secs(30);

#[derive(Clone,PartialEq,Eq)]
struct Key{endpoint:Endpoint,username:String,profile_ref:Option<String>}
#[derive(Clone)]
struct Lease{id:Uuid,owner:String,owner_epoch:Uuid,moved:bool,handoff_pending:bool,child_title:Option<String>,key:Key,clone_of:Option<(Uuid,Uuid)>,cancel:CancellationToken}
#[derive(Default,Clone)]
struct Navigation{epoch:Option<Uuid>,cursor_open:bool,fixture_target:bool,entry_ids:HashSet<String>,regular_ids:HashSet<String>,#[cfg(all(windows,feature="held-app-probe"))] regular_labels:HashMap<String,String>,exact_path:Option<String>,seen_page:bool}
impl Navigation{
    fn check(&self,epoch:Uuid)->Result<(),String>{
        if self.epoch==Some(epoch){Ok(())}else{Err("stale directory generation".into())}
    }
    fn next(&self,epoch:Uuid)->Result<(),String>{
        self.check(epoch)?;
        if self.cursor_open{Ok(())}else{Err("directory cursor closed; refresh explicitly".into())}
    }
    fn invalidate(&mut self){self.epoch=None;self.cursor_open=false;self.fixture_target=false;self.entry_ids.clear();self.regular_ids.clear();#[cfg(all(windows,feature="held-app-probe"))]{self.regular_labels.clear();}self.exact_path=None;}
    fn entry(&self,id:&str)->Result<(),String>{if self.entry_ids.contains(id){Ok(())}else{Err("foreign or stale remote entry".into())}}
}
/// Only app-created synthetic files are issued by these commands. Native OS
/// picker handles are a future separate type, never a renderer path.
#[derive(Clone)]
struct GeneratedFile{path:PathBuf,modified:SystemTime}
#[derive(Default)]
struct Generated{pending:HashSet<Uuid>,ready:HashMap<Uuid,GeneratedFile>}
impl Generated{
    fn reserve(&mut self)->Result<Uuid,String>{
        if self.pending.len()+self.ready.len()>=MAX_GENERATED{return Err("fixture file cap reached".into())}
        let id=Uuid::new_v4();self.pending.insert(id);Ok(id)
    }
    fn finish(&mut self,id:Uuid,file:GeneratedFile)->Result<(),String>{
        if !self.pending.remove(&id){return Err("stale fixture reservation".into())}
        self.ready.insert(id,file);Ok(())
    }
    fn abandon(&mut self,id:Uuid){self.pending.remove(&id);}
    fn resolve(&self,id:Uuid)->Result<GeneratedFile,String>{self.ready.get(&id).cloned().ok_or("unknown or foreign fixture token".into())}
}
#[derive(Clone)]
struct Active{
    handle:Handle,
    nav:Arc<AsyncMutex<Navigation>>,
    generated:Arc<Mutex<Generated>>,
    root:Option<PathBuf>,
    closing:CancellationToken,
    operations:Arc<AtomicUsize>,
    #[cfg(all(windows,feature="held-app-probe"))] held:Arc<Mutex<held_app::LocalState>>,
    #[cfg(all(windows,feature="held-app-probe"))] held_upload:bool,
    #[cfg(all(windows,feature="descriptor-probe"))] descriptor:Arc<Mutex<DescriptorState>>,
}
// An operation starts under the registry lock; transfer cannot race any issued active clone.
struct ActiveUse(Active);
impl std::ops::Deref for ActiveUse{type Target=Active;fn deref(&self)->&Active{&self.0}}
impl Drop for ActiveUse{fn drop(&mut self){self.0.operations.fetch_sub(1,Ordering::AcqRel);}}
impl ActiveUse{fn acquire(a:Active)->Result<Self,String>{a.operations.fetch_update(Ordering::AcqRel,Ordering::Acquire,|n|n.checked_add(1).filter(|v|*v<=128)).map_err(|_|"SFTP operation cap reached")?;Ok(Self(a))}}
enum Phase{Opening,AwaitingTrust(TrustChallenge),AwaitingAuth,Active(Active),Closing(Active),CleanupUnknown}
const LIVE_AUTH_TTL:Duration=Duration::from_secs(30*60);
struct LiveAuth{password:Zeroizing<String>,pin:String,expires:Instant}
type LiveSlot=Arc<Mutex<Option<LiveAuth>>>;
struct Record{lease:Lease,phase:Phase,live:LiveSlot}
fn clear_live(slot:&LiveSlot){if let Ok(mut v)=slot.lock(){*v=None;}}
struct LiveDrop(LiveSlot);impl Drop for LiveDrop{fn drop(&mut self){clear_live(&self.0)}}
async fn run_with_live(worker:impl std::future::Future<Output=()>,live:LiveSlot,expires:Option<Instant>){
    let _clear=LiveDrop(live.clone());tokio::pin!(worker);
    if let Some(deadline)=expires{tokio::select!{_=&mut worker=>return,_=tokio::time::sleep_until(tokio::time::Instant::from_std(deadline))=>clear_live(&live)}}
    worker.await;
}
#[derive(Default)]
struct Registry{records:HashMap<Uuid,Record>}
enum Reservation{Start(Lease),Existing(Uuid)}
enum CloseAction{Cancel(Option<TrustChallenge>),Drain(Active),Pending}
impl Registry{
    fn owned(&self,id:Uuid,owner:&str)->Result<&Record,String>{
        self.records.get(&id).filter(|r|r.lease.owner==owner).ok_or("unknown or foreign SFTP session".into())
    }
    fn owned_mut(&mut self,id:Uuid,owner:&str)->Result<&mut Record,String>{
        self.records.get_mut(&id).filter(|r|r.lease.owner==owner).ok_or("unknown or foreign SFTP session".into())
    }
    fn reserve(&mut self,owner:&str,key:Key,retry:Option<Uuid>)->Result<Reservation,String>{self.reserve_explicit(owner,key,retry,None)}
    fn verify_clone(&self,owner:&str,key:&Key,clone_of:Option<(Uuid,Uuid)>)->Result<(),String>{
        if let Some((id,epoch))=clone_of{
            let r=self.owned(id,owner)?;
            if owner!="main"||r.lease.owner_epoch!=epoch||r.lease.handoff_pending||&r.lease.key!=key||self.active(id,owner).is_err(){return Err("SFTP clone source changed; retry from active session".into())}
        }Ok(())
    }
    fn reserve_explicit(&mut self,owner:&str,key:Key,retry:Option<Uuid>,clone_of:Option<(Uuid,Uuid)>)->Result<Reservation,String>{
        self.verify_clone(owner,&key,clone_of)?;
        if let Some(id)=retry{
            let r=self.owned_mut(id,owner)?;
            if r.lease.key!=key||r.lease.clone_of!=clone_of||r.lease.cancel.is_cancelled()||!matches!(&r.phase,Phase::AwaitingAuth){
                return Err("stale retry or different endpoint/profile".into())
            }
            r.phase=Phase::Opening;return Ok(Reservation::Start(r.lease.clone()))
        }
        // No duplicate actor or concurrent challenge for the same endpoint/user.
        // Different explicit profile references are refused rather than silently
        // attaching a different saved/session identity.
        if clone_of.is_none(){
            if let Some(r)=self.records.values().find(|r|r.lease.clone_of.is_none()&&r.lease.key.endpoint==key.endpoint&&r.lease.key.username==key.username){
                if r.lease.owner==owner&&r.lease.key==key&&matches!(&r.phase,Phase::Active(_)){return Ok(Reservation::Existing(r.lease.id))}
                return Err("SFTP endpoint already reserved; complete or close that session".into())
            }
            if self.records.values().any(|r|r.lease.key.endpoint==key.endpoint&&r.lease.key.username==key.username){return Err("SFTP clone exists; select it or close it before opening primary".into())}
        }else if self.records.values().any(|r|r.lease.key.endpoint==key.endpoint&&matches!(&r.phase,Phase::Closing(_)|Phase::CleanupUnknown)){return Err("SFTP endpoint cleanup pending".into())}
        // Shared TrustStore pending approval is keyed by endpoint, not user.
        if self.records.values().any(|r|r.lease.key.endpoint==key.endpoint&&matches!(&r.phase,Phase::Opening|Phase::AwaitingTrust(_)|Phase::AwaitingAuth)){return Err("endpoint trust/open already pending".into())}
        if self.records.len()>=MAX_SCOPED_SESSIONS{return Err("SFTP session cap reached".into())}
        let lease=Lease{id:Uuid::new_v4(),owner:owner.into(),owner_epoch:Uuid::new_v4(),moved:false,handoff_pending:false,child_title:None,key,clone_of,cancel:CancellationToken::new()};
        self.records.insert(lease.id,Record{lease:lease.clone(),phase:Phase::Opening,live:Arc::new(Mutex::new(None))});
        Ok(Reservation::Start(lease))
    }
    fn opening(&mut self,lease:&Lease)->Result<&mut Record,String>{
        self.verify_clone(&lease.owner,&lease.key,lease.clone_of)?;
        let r=self.owned_mut(lease.id,&lease.owner)?;
        if r.lease.key!=lease.key||r.lease.cancel.is_cancelled()||!matches!(&r.phase,Phase::Opening){
            return Err("stale SFTP open".into())
        }
        Ok(r)
    }
    fn challenge(&mut self,lease:&Lease,challenge:TrustChallenge)->Result<(),String>{
        if challenge.endpoint!=lease.key.endpoint{return Err("challenge endpoint mismatch".into())}
        self.opening(lease)?.phase=Phase::AwaitingTrust(challenge);Ok(())
    }
    fn pending(&self,id:Uuid,owner:&str,approval:Uuid)->Result<TrustChallenge,String>{
        let r=self.owned(id,owner)?;
        self.verify_clone(owner,&r.lease.key,r.lease.clone_of)?;
        match &r.phase{
            Phase::AwaitingTrust(ch) if ch.approval_id==approval=>Ok(ch.clone()),
            _=>Err("stale or foreign SFTP trust challenge".into())
        }
    }
    // Caller must first have completed exact TrustStore::approve successfully.
    fn approved(&mut self,id:Uuid,owner:&str,approval:Uuid)->Result<(),String>{
        self.pending(id,owner,approval)?;
        self.owned_mut(id,owner)?.phase=Phase::AwaitingAuth;Ok(())
    }
    fn install(&mut self,lease:&Lease,active:Active)->Result<(),String>{self.install_auth(lease,active,None).map(|_|())}
    fn install_auth(&mut self,lease:&Lease,active:Active,auth:Option<LiveAuth>)->Result<LiveSlot,String>{
        let r=self.opening(lease)?;{let mut slot=r.live.lock().map_err(|_|"SFTP live credential unavailable")?;*slot=auth;}r.phase=Phase::Active(active);Ok(r.live.clone())
    }
    fn live_password(&self,owner:&str,key:&Key,source:(Uuid,Uuid),pin:&str)->Result<(Zeroizing<String>,Instant),String>{
        self.verify_clone(owner,key,Some(source))?;let r=self.owned(source.0,owner)?;let mut slot=r.live.lock().map_err(|_|"LIVE_CLONE_AUTH_REQUIRED")?;
        let Some(auth)=slot.as_ref() else{return Err("LIVE_CLONE_AUTH_REQUIRED".into())};
        if auth.pin!=pin{*slot=None;return Err("SFTP_LIVE_CLONE_HOST_KEY_CHANGED".into())}
        if Instant::now()>=auth.expires{*slot=None;return Err("LIVE_CLONE_AUTH_REQUIRED".into())}
        Ok((Zeroizing::new(auth.password.to_string()),auth.expires))
    }
    fn remove_opening(&mut self,lease:&Lease){
        if self.owned(lease.id,&lease.owner).is_ok_and(|r|r.lease.key==lease.key&&r.lease.clone_of==lease.clone_of&&matches!(&r.phase,Phase::Opening)){self.records.remove(&lease.id);}
    }
    fn active(&self,id:Uuid,owner:&str)->Result<Active,String>{
        match &self.owned(id,owner)?.phase{
            Phase::Active(a) if !a.closing.is_cancelled()=>Ok(a.clone()),
            _=>Err("SFTP session is not active".into())
        }
    }
    fn readable(&self,id:Uuid,owner:&str)->Result<Active,String>{
        match &self.owned(id,owner)?.phase{
            Phase::Active(a)|Phase::Closing(a)=>Ok(a.clone()),
            _=>Err("SFTP jobs unavailable".into())
        }
    }
    fn verify_epoch(&self,id:Uuid,owner:&str,expected:Option<&str>)->Result<(),String>{
        let r=self.owned(id,owner)?;match expected{Some(v) if parse_id(v)?==r.lease.owner_epoch=>Ok(()),None if !r.lease.moved=>Ok(()),_=>Err("stale SFTP owner generation".into())}
    }
    fn handoff_ready(&self,id:Uuid,owner:&str,epoch:Uuid)->Result<(),String>{
        // Experimental selected/native descriptor providers retain owner-bound capabilities.
        // Their transfer is deliberately not enabled in this tranche.
        if cfg!(feature="descriptor-probe"){return Err("파일 선택 검증용 빌드에서는 SFTP 독립 창을 사용할 수 없습니다.".into())}
        let record=self.owned(id,owner)?;if record.lease.owner_epoch!=epoch{return Err("SFTP 창 소유권이 변경되었습니다.".into())}
        let a=self.active(id,owner)?;
        if a.operations.load(Ordering::Acquire)!=0{return Err("SFTP 작업이 진행 중입니다. 완료 후 다시 시도하세요.".into())}
        if a.handle.jobs.lock().map_err(|_|"queue unavailable")?.values().any(|j|!matches!(j.view.state.as_str(),"completed"|"cancelled"|"failed"|"skipped")){return Err("전송 완료 후 독립 창을 이동하세요.".into())}
        if !a.generated.lock().map_err(|_|"fixture registry unavailable")?.pending.is_empty(){return Err("파일 생성 완료 후 다시 시도하세요.".into())}
        Ok(())
    }
    fn handoff(&mut self,id:Uuid,from:&str,expected:Uuid,to:&str,title:Option<String>)->Result<Uuid,String>{
        if from==to||!(from=="main"&&is_sftp_child_label(to)||is_sftp_child_label(from)&&to=="main"){return Err("invalid SFTP owner transition".into())}
        self.handoff_ready(id,from,expected)?;{let a=self.active(id,from)?;let mut nav=a.nav.try_lock().map_err(|_|"SFTP navigation in progress")?;nav.invalidate();}let r=self.owned_mut(id,from)?;
        clear_live(&r.live);r.lease.owner=to.into();r.lease.owner_epoch=Uuid::new_v4();r.lease.moved=true;r.lease.handoff_pending=false;r.lease.child_title=title;Ok(r.lease.owner_epoch)
    }
    fn quiet_close(&mut self,id:Uuid,owner:&str,expected:&str)->Result<CloseAction,String>{
        self.verify_epoch(id,owner,Some(expected))?;let a=self.active(id,owner)?;
        if a.operations.load(Ordering::Acquire)!=0{return Err("SFTP 작업 완료 후 연결을 종료하세요.".into())}
        if a.handle.jobs.lock().map_err(|_|"queue unavailable")?.values().any(|j|!matches!(j.view.state.as_str(),"completed"|"cancelled"|"failed"|"skipped")){return Err("전송 완료 또는 취소 후 연결을 종료하세요.".into())}
        if !a.generated.lock().map_err(|_|"fixture registry unavailable")?.pending.is_empty(){return Err("파일 생성 완료 후 연결을 종료하세요.".into())}
        #[cfg(all(windows,feature="held-app-probe"))]if a.held.lock().map_err(|_|"held review unavailable")?.has_pending_review(){return Err("파일 선택 또는 전송 확인을 닫은 후 연결을 종료하세요.".into())}
        #[cfg(all(windows,feature="descriptor-probe"))] {let d=a.descriptor.lock().map_err(|_|"native selection unavailable")?;if d.root.is_some()||!d.book.is_empty()||cfg!(feature="picker-confirm-probe")||cfg!(feature="selected-download-probe"){return Err("파일 선택 확인을 종료한 후 연결을 종료하세요.".into())}}
        drop(a);self.close(id,owner)
    }
    fn close(&mut self,id:Uuid,owner:&str)->Result<CloseAction,String>{
        let r=self.owned_mut(id,owner)?;clear_live(&r.live);
        match &r.phase{
            Phase::Active(a)=>{
                let a=a.clone();a.closing.cancel();#[cfg(all(windows,feature="held-app-probe"))]if let Ok(mut held)=a.held.lock(){held.clear();}r.phase=Phase::Closing(a.clone());Ok(CloseAction::Drain(a))
            }
            Phase::Closing(_)=>Ok(CloseAction::Pending),
            Phase::CleanupUnknown=>Err("prior close cleanup unknown; inspect fixture, do not reconnect blindly".into()),
            _=>{
                let ch=match &r.phase{Phase::AwaitingTrust(c)=>Some(c.clone()),_=>None};
                r.lease.cancel.cancel();self.records.remove(&id);Ok(CloseAction::Cancel(ch))
            }
        }
    }
    fn finish_close(&mut self,id:Uuid,owner:&str,known:bool){
        if let Ok(r)=self.owned_mut(id,owner){
            if matches!(&r.phase,Phase::Closing(_)){
                if known{self.records.remove(&id);}else{r.phase=Phase::CleanupUnknown;}
            }
        }
    }
}
#[derive(Clone)]
pub struct ScopedSftpState{registry:Arc<Mutex<Registry>>,trust:TrustStore,fixture_root:Option<PathBuf>,fixture_ports:Arc<HashSet<u16>>}
fn checked_fixture_ports(ports:Vec<u16>)->Result<HashSet<u16>,String>{
    if ports.is_empty()||ports.len()>MAX_SCOPED_SESSIONS||ports.contains(&0){return Err("native fixture port allowlist required".into())}
    let count=ports.len();let unique:HashSet<_>=ports.into_iter().collect();
    if unique.len()!=count{return Err("duplicate fixture port".into())}Ok(unique)
}
impl ScopedSftpState{
    /// Use an app-owned, generated fixture root only. Do not pass a selected
    /// user directory or production root (future descriptor/handle API).
    pub fn new(trust:TrustStore,fixture_root:PathBuf,fixture_ports:Vec<u16>)->Result<Self,String>{
        // Ports come ONLY from trusted native fixture runner configuration,
        // never renderer values; no arbitrary loopback process connection.
        Ok(Self{registry:Arc::new(Mutex::new(Registry::default())),trust,fixture_root:Some(fixture_root),fixture_ports:Arc::new(checked_fixture_ports(fixture_ports)? )})
    }
    pub fn ordinary(trust:TrustStore)->Self{Self{registry:Arc::new(Mutex::new(Registry::default())),trust,fixture_root:None,fixture_ports:Arc::new(HashSet::new())}}
    fn lock(&self)->Result<std::sync::MutexGuard<'_,Registry>,String>{self.registry.lock().map_err(|_|"SFTP registry unavailable".into())}
    pub(crate) fn trust_admin_idle(&self)->Result<bool,String>{Ok(self.lock()?.records.is_empty())}
    fn active(&self,id:Uuid,owner:&str)->Result<ActiveUse,String>{let r=self.lock()?;ActiveUse::acquire(r.active(id,owner)?)}
    fn active_epoch(&self,id:Uuid,owner:&str,expected:Option<&str>)->Result<ActiveUse,String>{let r=self.lock()?;r.verify_epoch(id,owner,expected)?;ActiveUse::acquire(r.active(id,owner)?)}
    fn readable_epoch(&self,id:Uuid,owner:&str,expected:Option<&str>)->Result<ActiveUse,String>{let r=self.lock()?;r.verify_epoch(id,owner,expected)?;ActiveUse::acquire(r.readable(id,owner)?)}
}
#[derive(Deserialize)]
pub struct ScopedOpenRequest{
    host:String,port:u16,username:String,password:String,profile_ref:Option<String>,saved_profile_id:Option<String>,saved_generation:Option<String>,resume_session_id:Option<String>,#[serde(default)]clone_source_session_id:Option<String>,#[serde(default)]clone_source_expected_lease:Option<String>,#[serde(default)]use_live_clone_auth:bool,#[serde(default)]confirmed:bool,
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct ScopedOpenResult{session_id:String,status:&'static str,challenge:Option<Challenge>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct ScopedPage{session_id:String,page_epoch:String,page:Page,location_warning:Option<String>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct ScopedSessionView{session_id:String,status:&'static str,lease_epoch:String,profile_ref:Option<String>}
fn parse_id(s:&str)->Result<Uuid,String>{Uuid::parse_str(s).map_err(|_|"invalid opaque ID".into())}
fn cmd_owner(window:&WebviewWindow)->Result<String,String>{
    source(window)?;Ok(window.label().to_owned())
}
fn is_sftp_child_label(label:&str)->bool{label.strip_prefix("tac-sftp-child-").is_some_and(|s|Uuid::parse_str(s).is_ok())}
fn scoped_owner(window:&WebviewWindow)->Result<String,String>{
    // Only per-session operations use this. Open/trust/close and picker commands remain main-only.
    if window.label()=="main"||is_sftp_child_label(window.label()){Ok(window.label().to_owned())}else{Err("invalid SFTP window scope".into())}
}
pub(crate) fn verify_sftp_child(state:&ScopedSftpState,label:&str)->Result<(),String>{
    if !is_sftp_child_label(label){return Err("not an SFTP child".into())}
    let r=state.lock()?;if r.records.values().filter(|v|v.lease.owner==label&&matches!(&v.phase,Phase::Active(_))).count()!=1{return Err("wrong SFTP child owner".into())}Ok(())
}
fn verify_fixture_dir(p:&Path)->Result<(),String>{
    let local=LocalPath::explicit(p.to_path_buf()).map_err(error)?;
    // Existing core cursor validates visible symlink ancestors for this
    // generated root; drop immediately, do not enumerate or follow links.
    let cursor=LocalDirectoryCursor::open(&local).map_err(error)?;drop(cursor);Ok(())
}
fn child_root(base:&Path,id:Uuid)->Result<PathBuf,String>{
    // Only unique generated directory under existing app-owned fixture root.
    // This is NOT a real user-selected filesystem security boundary.
    let m=std::fs::symlink_metadata(base).map_err(|_|"fixture root unavailable")?;
    if !base.is_absolute()||!m.is_dir()||m.file_type().is_symlink(){return Err("invalid fixture root".into())}
    verify_fixture_dir(base)?;
    let p=base.join(format!("scoped-session-{id}"));
    std::fs::create_dir(&p).map_err(|_|"cannot create isolated synthetic session root")?;
    Ok(p)
}
fn invalidate_open(state:&ScopedSftpState,lease:&Lease){if let Ok(mut r)=state.lock(){r.remove_opening(lease)}}
fn cancel_jobs(active:&Active){
    if let Ok(j)=active.handle.jobs.lock(){for job in j.values(){job.token.cancel()}}
}
fn new_job(active:&Active,command:impl FnOnce(Uuid)->Command,direction:&'static str,target:Option<String>)->Result<String,String>{
    if active.root.is_none(){return Err("ordinary SFTP read-only".into())}if active.closing.is_cancelled(){return Err("SFTP session closing".into())}
    let id=Uuid::new_v4();
    let mut j=active.handle.jobs.lock().map_err(|_|"queue unavailable")?;
    if j.len()>=QUEUE_CAPACITY{return Err("transfer history cap reached; reconnect after inspection".into())}
    let order=j.len();let token=CancellationToken::new();
    j.insert(id,Job{view:JobView{id:id.to_string(),order,name:target.clone().unwrap_or_else(||"selected fixture file".into()),direction,target_name:target,state:"queued".into(),bytes:0,total:0,sha256:None,detail:None,local_name:None},token});
    if let Err(e)=queue(&active.handle,command(id)){j.remove(&id);return Err(e)}
    Ok(id.to_string())
}
#[tauri::command]
pub async fn sftp_scoped_open(window:WebviewWindow,state:State<'_,ScopedSftpState>,app:State<'_,AppState>,admin:State<'_,KnownHostsAdmin>,profiles:State<'_,crate::profiles::ProfileStore>,req:ScopedOpenRequest)->Result<ScopedOpenResult,String>{
    let owner=cmd_owner(&window)?;let _trust_guard=admin.session_guard()?;let mut password=Zeroizing::new(req.password);
    let clone_of=match (&req.clone_source_session_id,&req.clone_source_expected_lease){(None,None)=>None,(Some(source),Some(epoch))=>Some((parse_id(source)?,parse_id(epoch)?)),_=>return Err("exact SFTP clone source and lease required".into())};
    let auto=req.use_live_clone_auth;
    if auto&&(clone_of.is_none()||!password.is_empty()||req.resume_session_id.is_some()){return Err("invalid live SFTP clone request".into())}
    let synthetic=state.fixture_root.is_some();
    if !req.confirmed{return Err("explicit SFTP connection confirmation required".into())}
    if synthetic{
        if !crate::FIXTURE_BUILD||req.host!="127.0.0.1"||req.username!="g04_synthetic"||(!auto&&password.as_str()!="fixture-only-g04")||!state.fixture_ports.contains(&req.port){return Err("scoped SFTP development accepts only declared synthetic loopback fixture".into())}
    }else{
        if crate::FIXTURE_BUILD{return Err("fixture mode unavailable".into())}
        if crate::ORDINARY_PROBE_BUILD&&(req.host!="127.0.0.1"||req.username!="g04_synthetic"||(!auto&&password.as_str()!="fixture-only-g04")||crate::connection_boundary::valid_port_env("TAC_G03_ORDINARY_PROBE_SFTP_PORT")!=Some(req.port)){return Err("ordinary probe accepts only declared read-only SFTP loopback".into())}
        if req.profile_ref.is_none()&&req.saved_profile_id.is_none(){return Err("explicit existing source or saved SFTP profile required".into())}
    }
    if clone_of.is_none(){if let Some(id)=req.profile_ref.as_ref(){get(&app,id)?;}}
    let endpoint=crate::connection_boundary::validated_endpoint(&req.host,req.port,&req.username)?;
    let profile_ref=match (req.profile_ref,req.saved_profile_id,req.saved_generation){
        (Some(source),None,None)=>Some(source),
        (None,Some(id),Some(generation))=>Some(crate::profiles::sftp::bind(&profiles,&id,&generation,&endpoint,&req.username)?),
        (None,None,None) if synthetic=>None,
        _=>return Err("ambiguous or incomplete SFTP profile reference".into()),
    };
    let key=Key{endpoint:endpoint.clone(),username:req.username.clone(),profile_ref};
    let retry=req.resume_session_id.as_deref().map(parse_id).transpose()?;
    let pin=state.trust.pinned_fingerprint(&endpoint).map_err(|_|"SFTP host trust unavailable")?;
    let mut expires=Instant::now()+LIVE_AUTH_TTL;
    if auto{
        let source=clone_of.ok_or("invalid live SFTP clone request")?;
        let Some(pin)=pin.as_deref() else{return Err("LIVE_CLONE_AUTH_REQUIRED".into())};
        let (active,slot)={let r=state.lock()?;r.verify_clone(&owner,&key,Some(source))?;let a=ActiveUse::acquire(r.active(source.0,&owner)?)?;(a,r.owned(source.0,&owner)?.live.clone())};
        let (tx,rx)=oneshot::channel();
        if active.handle.tx.try_send(Command::CloneLive(tx)).is_err(){return Err("LIVE_CLONE_AUTH_REQUIRED".into())}
        match tokio::time::timeout(Duration::from_millis(500),rx).await{
            Ok(Ok(Ok(true)))=>{},
            Ok(Ok(Ok(false)))|Ok(Err(_))=>{clear_live(&slot);return Err("LIVE_CLONE_AUTH_REQUIRED".into())},
            _=>return Err("LIVE_CLONE_AUTH_REQUIRED".into()),
        }
        (password,expires)=state.lock()?.live_password(&owner,&key,source,pin)?;
        drop(active);
        if synthetic||crate::ORDINARY_PROBE_BUILD{if password.as_str()!="fixture-only-g04"{return Err("LIVE_CLONE_AUTH_REQUIRED".into())}}
    }
    if password.is_empty()||password.len()>4096{return Err("invalid SFTP password length".into())}
    let receipt=pin.map(|pin|LiveAuth{password:Zeroizing::new(password.to_string()),pin,expires});
    let reservation=state.lock()?.reserve_explicit(&owner,key,retry,clone_of)?;
    let lease=match reservation{
        Reservation::Existing(id)=>return Ok(ScopedOpenResult{session_id:id.to_string(),status:"existing",challenge:None}),
        Reservation::Start(l)=>l
    };
    let cfg=ConnectConfig{endpoint,username:req.username,timeout:Duration::from_secs(8),trust_once:None};
    enum Prepared{Fixture(SftpConnection),Browse(ReadOnlySftp)}
    let got=tokio::select!{
        biased;
        _=lease.cancel.cancelled()=>{invalidate_open(&state,&lease);return Err("SFTP open cancelled".into())},
        value=async{if synthetic{SftpConnection::connect(cfg,AuthMaterial::Password(password),state.trust.clone()).await.map(Prepared::Fixture)}else{ReadOnlySftp::connect(cfg,AuthMaterial::Password(password),state.trust.clone()).await.map(Prepared::Browse)}}=>value,
    };
    let conn=match got{
        Ok(c)=>c,
        Err(tac_sftp_core::Error::HostTrust(TrustDecision::Unknown(ch)))=>{
            if auto{let _=state.trust.reject(&ch);invalidate_open(&state,&lease);return Err("SFTP_LIVE_CLONE_HOST_KEY_CHANGED".into())}
            let challenge=Challenge{host:ch.endpoint.host().into(),port:ch.endpoint.port(),algorithm:ch.algorithm.clone(),fingerprint:ch.fingerprint.clone(),approval_id:ch.approval_id.to_string()};
            let published=match state.lock(){Ok(mut r)=>r.challenge(&lease,ch.clone()),Err(e)=>Err(e)};
            if let Err(e)=published{let _=state.trust.reject(&ch);invalidate_open(&state,&lease);return Err(e)}
            return Ok(ScopedOpenResult{session_id:lease.id.to_string(),status:"approval",challenge:Some(challenge)})
        },
        Err(e)=>{invalidate_open(&state,&lease);if auto&&matches!(e,tac_sftp_core::Error::Authentication|tac_sftp_core::Error::AuthUnsupported){if let Some((source,_))=clone_of{if let Ok(r)=state.lock(){if let Ok(v)=r.owned(source,&owner){clear_live(&v.live);}}}return Err("LIVE_CLONE_AUTH_REQUIRED".into())}return Err(error(e))}
    };
    let root=if let Some(base)=state.fixture_root.as_ref(){
        match child_root(base,lease.id){Ok(v)=>Some(v),Err(e)=>{if let Prepared::Fixture(c)=conn{let _=c.close().await;}invalidate_open(&state,&lease);return Err(e)}}
    }else{None};
    let (tx,rx)=mpsc::channel(QUEUE_CAPACITY);let jobs:Jobs=Arc::new(Mutex::new(HashMap::new()));
    #[cfg(all(windows,feature="held-app-probe"))] let held_upload=match &conn{Prepared::Browse(c)=>c.held_upload_available(),_=>false};
    let active=Active{handle:Handle{tx,jobs:jobs.clone()},nav:Arc::new(AsyncMutex::new(Navigation::default())),generated:Arc::new(Mutex::new(Generated::default())),root:root.clone(),closing:CancellationToken::new(),operations:Arc::new(AtomicUsize::new(0)),#[cfg(all(windows,feature="held-app-probe"))]held:Arc::new(Mutex::new(held_app::LocalState::default())),#[cfg(all(windows,feature="held-app-probe"))]held_upload,#[cfg(all(windows,feature="descriptor-probe"))]descriptor:Arc::new(Mutex::new(DescriptorState::default()))};
    // Only retain a password after successful authentication with the same
    // persistent pin. The slot is native-only, zeroized on close/transfer.
    let receipt=receipt.filter(|v|state.trust.pinned_fingerprint(&lease.key.endpoint).ok().flatten().as_deref()==Some(v.pin.as_str()));
    let expires=receipt.as_ref().map(|v|v.expires);
    let installed=match state.lock(){Ok(mut r)=>r.install_auth(&lease,active,receipt),Err(e)=>Err(e)};
    let live=match installed{Ok(v)=>v,Err(e)=>{match conn{Prepared::Fixture(c)=>{let _=c.close().await;},Prepared::Browse(c)=>{let _=c.close().await;}}invalidate_open(&state,&lease);return Err(e)}};
    match conn{Prepared::Fixture(c)=>{tokio::spawn(run_with_live(worker(c,rx,jobs,root.expect("fixture has isolated root")),live,expires));},Prepared::Browse(c)=>{tokio::spawn(run_with_live(browse_worker(c,rx,jobs),live,expires));}}

    Ok(ScopedOpenResult{session_id:lease.id.to_string(),status:"active",challenge:None})
}
#[tauri::command]
pub async fn sftp_scoped_trust(window:WebviewWindow,state:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>,session_id:String,approval_id:String,approve:bool)->Result<(),String>{
    let owner=cmd_owner(&window)?;let _trust_guard=admin.session_guard()?;let id=parse_id(&session_id)?;let approval=parse_id(&approval_id)?;
    // Short synchronous transaction; no await or network while registry locked.
    let mut r=state.lock()?;let ch=r.pending(id,&owner,approval)?;
    if approve{
        state.trust.approve(&ch).map_err(|e|e.to_string())?;
        r.approved(id,&owner,approval)
    }else{
        let result=state.trust.reject(&ch).map_err(|e|e.to_string());
        r.close(id,&owner)?;result
    }
}
#[tauri::command]
pub async fn sftp_scoped_sessions(window:WebviewWindow,state:State<'_,ScopedSftpState>)->Result<Vec<ScopedSessionView>,String>{
    let owner=cmd_owner(&window)?;let r=state.lock()?;
    let mut views=r.records.values().filter(|r|r.lease.owner==owner).map(|r|ScopedSessionView{
        session_id:r.lease.id.to_string(),lease_epoch:r.lease.owner_epoch.to_string(),profile_ref:r.lease.key.profile_ref.clone(),status:match &r.phase{Phase::Opening=>"opening",Phase::AwaitingTrust(_)=>"approval",Phase::AwaitingAuth=>"awaiting-auth",Phase::Active(_)=>"active",Phase::Closing(_)=>"closing",Phase::CleanupUnknown=>"cleanup-unknown"},
    }).collect::<Vec<_>>();
    views.sort_by(|a,b|a.session_id.cmp(&b.session_id));Ok(views)
}
#[tauri::command]
pub async fn sftp_scoped_list(window:WebviewWindow,state:State<'_,ScopedSftpState>,profiles:State<'_,crate::profiles::ProfileStore>,session_id:String,target:String,entry_id:Option<String>,previous_epoch:Option<String>,expected_lease:Option<String>)->Result<ScopedPage,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;
    let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let mut nav=active.nav.lock().await;
    state.active(id,&owner)?;
    let target=match target.as_str(){
        "root" if entry_id.is_none()=>Target::Root,
        "current"|"parent"|"entry"=>{
            nav.check(parse_id(previous_epoch.as_deref().ok_or("directory generation required")?)?)?;
            match target.as_str(){
                "current" if entry_id.is_none()=>Target::Current,"parent" if entry_id.is_none()=>Target::Parent,
                "entry"=>{let v=entry_id.ok_or("entry required")?;parse_id(&v)?;nav.entry(&v)?;Target::Entry(v)},
                _=>return Err("invalid directory input".into())
            }
        },_=>return Err("invalid directory target".into())
    };
    navigate_under_lock(&state,&profiles,&active,&mut nav,id,&owner,target).await
}
async fn navigate_under_lock(state:&ScopedSftpState,profiles:&crate::profiles::ProfileStore,active:&Active,nav:&mut Navigation,id:Uuid,owner:&str,target:Target)->Result<ScopedPage,String>{
    state.active(id,owner)?;
    let was_seen=nav.seen_page;
    #[cfg(all(windows,feature="descriptor-probe"))]
    if let Ok(mut d)=active.descriptor.lock(){d.book=Default::default();#[cfg(feature="picker-confirm-probe")]{d.picker.clear();}#[cfg(feature="selected-download-probe")]{d.selected.clear();}}
    #[cfg(all(windows,feature="held-app-probe"))]if let Ok(mut held)=active.held.lock(){held.invalidate_reviews();}
    nav.invalidate();
    let p=request_page(&active.handle,|reply|Command::List(target,reply)).await?;
    state.active(id,owner)?;let epoch=Uuid::new_v4();
    nav.epoch=Some(epoch);nav.cursor_open=p.has_more;nav.exact_path=p.exact_path.clone();nav.seen_page=true;nav.fixture_target=p.path=="/fixture";nav.entry_ids.extend(p.rows.iter().map(|r|r.id.clone()));nav.regular_ids.extend(p.rows.iter().filter(|r|r.kind=="file").map(|r|r.id.clone()));#[cfg(all(windows,feature="held-app-probe"))]{nav.regular_labels.extend(p.rows.iter().filter(|r|r.kind=="file").map(|r|(r.id.clone(),r.name.clone())));}
    let location_warning=location_ipc::remember_after_page(state,profiles,active,id,owner,nav,was_seen);Ok(ScopedPage{session_id:id.to_string(),page_epoch:epoch.to_string(),page:p,location_warning})
}
#[tauri::command]
pub async fn sftp_scoped_next(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,page_epoch:String,expected_lease:Option<String>)->Result<ScopedPage,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let epoch=parse_id(&page_epoch)?;
    let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let mut nav=active.nav.lock().await;
    state.active(id,&owner)?;nav.next(epoch)?;
    let p=match request_page(&active.handle,Command::Next).await{
        Ok(p)=>p,Err(e)=>{nav.invalidate();return Err(e)}
    };
    state.active(id,&owner)?;nav.cursor_open=p.has_more;
    // Worker evicted old row identities. Require new epoch for subsequent
    // actions, including Next, and make renderer discard prior selection.
    let epoch=if p.reset{nav.entry_ids.clear();nav.regular_ids.clear();#[cfg(all(windows,feature="held-app-probe"))]{nav.regular_labels.clear();if let Ok(mut held)=active.held.lock(){held.invalidate_reviews();}}#[cfg(all(windows,feature="descriptor-probe"))]if let Ok(mut d)=active.descriptor.lock(){d.book=Default::default();#[cfg(feature="picker-confirm-probe")]{d.picker.clear();}#[cfg(feature="selected-download-probe")]{d.selected.clear();}}Uuid::new_v4()}else{epoch};nav.epoch=Some(epoch);nav.entry_ids.extend(p.rows.iter().map(|r|r.id.clone()));nav.regular_ids.extend(p.rows.iter().filter(|r|r.kind=="file").map(|r|r.id.clone()));#[cfg(all(windows,feature="held-app-probe"))]{nav.regular_labels.extend(p.rows.iter().filter(|r|r.kind=="file").map(|r|(r.id.clone(),r.name.clone())));}
    Ok(ScopedPage{session_id:id.to_string(),page_epoch:epoch.to_string(),page:p,location_warning:None})
}
#[tauri::command]
pub async fn sftp_scoped_download(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,page_epoch:String,entry_id:String,confirmed:bool,expected_lease:Option<String>)->Result<String,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let epoch=parse_id(&page_epoch)?;parse_id(&entry_id)?;
    if !confirmed{return Err("explicit fixture download confirmation required".into())}
    let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let mut nav=active.nav.lock().await;
    state.active(id,&owner)?;nav.check(epoch)?;
    nav.entry(&entry_id)?;let result=new_job(&active,|job|Command::Download(job,entry_id),"download",None)?;
    // Existing worker closes borrowed directory cursor once transfer starts.
    nav.cursor_open=false;Ok(result)
}
#[tauri::command]
pub async fn sftp_scoped_generate_fixture(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,expected_lease:Option<String>)->Result<String,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;
    if !cfg!(debug_assertions){return Err("synthetic fixture only".into())}
    let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;if active.root.is_none(){return Err("ordinary SFTP read-only".into())}
    let token=active.generated.lock().map_err(|_|"fixture registry unavailable")?.reserve()?;
    let path=active.root.as_ref().ok_or("ordinary SFTP read-only")?.join(format!("generated-{token}.bin"));let p=path.clone();
    let wrote=tokio::task::spawn_blocking(move||->Result<SystemTime,String>{
        use std::io::Write;
        verify_fixture_dir(p.parent().ok_or("fixture parent unavailable")?)?;
        let local=LocalPath::explicit(p).map_err(error)?;
        let mut file=std::fs::OpenOptions::new().write(true).create_new(true).open(local.as_path()).map_err(|_|"cannot create isolated fixture")?;
        let mut buf=vec![0u8;16*1024];let mut off=0usize;
        while off<PAYLOAD_LEN{let n=buf.len().min(PAYLOAD_LEN-off);for i in 0..n{buf[i]=(((off+i)*31+7)%251) as u8}file.write_all(&buf[..n]).map_err(|_|"fixture write failed; inspect generated artifact")?;off+=n;}
        file.sync_all().map_err(|_|"fixture write acknowledgement failed; inspect generated artifact")?;
        file.metadata().and_then(|m|m.modified()).map_err(|_|"fixture metadata unavailable; inspect generated artifact".to_owned())
    }).await;
    let result=match wrote{Ok(v)=>v,Err(_)=>Err("fixture worker failed; inspect generated artifact".into())};
    let modified=match result{Ok(t)=>t,Err(e)=>{if let Ok(mut r)=active.generated.lock(){r.abandon(token)}return Err(e)}};
    // Registry is checked before issuing any capability. Session-close race
    // leaves only an isolated generated artifact, never a reusable token.
    if state.active(id,&owner).is_err(){if let Ok(mut r)=active.generated.lock(){r.abandon(token)}return Err("session closed; isolated generated artifact requires inspection".into())}
    active.generated.lock().map_err(|_|"fixture registry unavailable")?.finish(token,GeneratedFile{path,modified})?;
    Ok(token.to_string())
}
#[tauri::command]
pub async fn sftp_scoped_upload(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,page_epoch:String,local_id:String,target_name:String,confirmed:bool,expected_lease:Option<String>)->Result<String,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let epoch=parse_id(&page_epoch)?;let token=parse_id(&local_id)?;
    if !confirmed||!cfg!(debug_assertions)||!target_name.starts_with("upload-")||target_name.len()>64||target_name.len()<8||
        !target_name.bytes().all(|b|b.is_ascii_alphanumeric()||matches!(b,b'-'|b'_'|b'.')){return Err("explicit synthetic upload target confirmation required".into())}
    let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let mut nav=active.nav.lock().await;
    state.active(id,&owner)?;nav.check(epoch)?;
    if !nav.fixture_target{return Err("select the synthetic /fixture directory".into())}
    let file=active.generated.lock().map_err(|_|"fixture registry unavailable")?.resolve(token)?;
    let path=file.path;let own_root=active.root.as_ref().ok_or("ordinary SFTP read-only")?;verify_fixture_dir(own_root)?;
    let m=std::fs::symlink_metadata(&path).map_err(|_|"fixture file unavailable")?;
    if !m.is_file()||m.file_type().is_symlink()||m.len()!=PAYLOAD_LEN as u64||m.modified().ok()!=Some(file.modified)||path.parent()!=Some(own_root.as_path()){
        return Err("generated fixture identity no longer matches".into())
    }
    let local=LocalPath::explicit(path).map_err(error)?;
    let name=target_name.clone();
    let result=new_job(&active,|job|Command::Upload(job,local,name),"upload",Some(target_name))?;
    nav.cursor_open=false;Ok(result)
}
fn safe_display(s:&str)->String{s.chars().flat_map(|c|if c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069){c.escape_unicode().collect::<Vec<_>>()}else{vec![c]}).collect()}
#[tauri::command]
pub async fn sftp_scoped_local_list(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,expected_lease:Option<String>)->Result<Vec<Row>,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;
    let root=active.root.clone().ok_or("ordinary SFTP local selection unavailable")?;
    let generated=active.generated.lock().map_err(|_|"fixture registry unavailable")?.ready.clone();
    let rows=tokio::task::spawn_blocking(move||->Result<Vec<Row>,String>{
        let path=LocalPath::explicit(root).map_err(error)?;let mut cursor=LocalDirectoryCursor::open(&path).map_err(error)?;
        Ok(cursor.next_page().map_err(error)?.unwrap_or_default().into_iter().map(|e|{
            let id=generated.iter().find_map(|(id,p)|(p.path.as_path()==e.path()&&!e.is_symlink()&&e.metadata.is_file()&&e.metadata.len()==PAYLOAD_LEN as u64&&e.metadata.modified().ok()==Some(p.modified)).then(||id.to_string())).unwrap_or_default();
            Row{id,name:safe_display(&e.name.to_string_lossy()),kind:if e.is_symlink(){"other"}else if e.metadata.is_file(){"file"}else{"directory"},size:Some(e.metadata.len()),size_exact:Some(e.metadata.len().to_string()),entry_type:None,hidden:None,mtime:None,mode:None,uid:None,gid:None}
        }).collect())
    }).await.map_err(|_|"fixture listing worker failed")??;
    state.active(id,&owner)?;Ok(rows)
}
#[tauri::command]
pub async fn sftp_scoped_jobs(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,expected_lease:Option<String>)->Result<Vec<JobView>,String>{
    let owner=scoped_owner(&window)?;let active=state.readable_epoch(parse_id(&session_id)?,&owner,expected_lease.as_deref())?;
    let mut result:Vec<JobView>=active.handle.jobs.lock().map_err(|_|"queue unavailable")?.values().map(|j|j.view.clone()).collect();
    result.sort_by_key(|j|j.order);Ok(result)
}
#[tauri::command]
pub async fn sftp_scoped_cancel(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,job_id:String,expected_lease:Option<String>)->Result<(),String>{
    let owner=scoped_owner(&window)?;let active=state.active_epoch(parse_id(&session_id)?,&owner,expected_lease.as_deref())?;if active.root.is_none()&&!held_app::enabled(&window){return Err("ordinary SFTP read-only".into())}let id=parse_id(&job_id)?;
    let jobs=active.handle.jobs.lock().map_err(|_|"queue unavailable")?;
    jobs.get(&id).ok_or("unknown or foreign transfer")?.token.cancel();Ok(())
}
#[tauri::command]
pub async fn sftp_scoped_close(window:WebviewWindow,state:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>,session_id:String,expected_lease:Option<String>,quiet_only:Option<bool>)->Result<String,String>{
    let owner=cmd_owner(&window)?;let _trust_guard=admin.session_guard()?;let id=parse_id(&session_id)?;
    let action={let mut r=state.lock()?;if quiet_only==Some(true){r.quiet_close(id,&owner,expected_lease.as_deref().ok_or("exact SFTP owner lease required")?)?}else{r.verify_epoch(id,&owner,expected_lease.as_deref())?;r.close(id,&owner)?}};
    let active=match action{
        CloseAction::Cancel(ch)=>{if let Some(c)=ch{let _=state.trust.reject(&c);}return Ok("closed".into())},
        CloseAction::Pending=>return Ok("closing".into()),
        CloseAction::Drain(a)=>a,
    };
    cancel_jobs(&active);
    let registry=state.registry.clone();
    let (done_tx,done_rx)=oneshot::channel();
    // Close task survives UI wait timeout; record remains Closing until ACK
    // or CleanupUnknown. New open with same endpoint is refused while pending.
    tokio::spawn(async move{
        let _nav=active.nav.lock().await;
        #[cfg(all(windows,feature="descriptor-probe"))]
        if let Ok(mut d)=active.descriptor.lock(){d.book=Default::default();#[cfg(feature="picker-confirm-probe")]{d.picker.clear();}#[cfg(feature="selected-download-probe")]{d.selected.clear();}d.root.take();}
        // Cancel any job enqueued just before closing was set.
        cancel_jobs(&active);
        let (tx,rx)=oneshot::channel();
        let result=match active.handle.tx.send(Command::Shutdown(tx)).await{
            Ok(())=>rx.await.unwrap_or_else(|_|Err("SFTP actor closed without cleanup acknowledgement".into())),
            Err(_)=>Err("SFTP actor closed before cleanup acknowledgement".into()),
        };
        if let Ok(mut r)=registry.lock(){r.finish_close(id,&owner,result.is_ok())}
        let _=done_tx.send(result);
    });
    match tokio::time::timeout(CLOSE_UI_DEADLINE,done_rx).await{
        Ok(Ok(Ok(())))=>Ok("closed".into()),
        Ok(Ok(Err(e)))=>Err(e),
        Ok(Err(_))=>Err("close worker unavailable; inspect fixture".into()),
        Err(_)=>Ok("closing".into()),
    }
}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct SftpDetachReceipt{session_id:String,lease_epoch:String}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct SftpDetachStatus{session_id:String,lease_epoch:String,owner:&'static str}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct SftpChildInfo{session_id:String,lease_epoch:String,title:String,host:String,port:u16,username:String,profile_ref:Option<String>,fixture:bool}
#[tauri::command]
pub async fn sftp_detach(window:WebviewWindow,app:tauri::AppHandle,state:State<'_,ScopedSftpState>,session_id:String,expected_lease:String,title:String)->Result<SftpDetachReceipt,String>{
    source(&window)?;if title.is_empty()||title.len()>320||title.chars().any(char::is_control){return Err("invalid SFTP window title".into())}
    let id=parse_id(&session_id)?;let expected=parse_id(&expected_lease)?;let label=format!("tac-sftp-child-{}",Uuid::new_v4());
    let (epoch,was_moved,previous_nav)={let mut r=state.lock()?;let was_moved=r.owned(id,"main")?.lease.moved;r.handoff_ready(id,"main",expected)?;let previous_nav={let a=r.active(id,"main")?;let nav=a.nav.try_lock().map_err(|_|"SFTP navigation in progress")?;nav.clone()};let epoch=r.handoff(id,"main",expected,&label,Some(title.clone()))?;r.owned_mut(id,&label)?.lease.handoff_pending=true;(epoch,was_moved,previous_nav)};
    let built=WebviewWindowBuilder::new(&app,label.clone(),WebviewUrl::App("index.html".into())).title(format!("TAC - {} · SFTP",title)).inner_size(900.0,620.0).min_inner_size(420.0,280.0).resizable(true).build();
    match built{
        Ok(child)=>{
            {let mut r=state.lock()?;let v=r.owned_mut(id,&label)?;if v.lease.owner_epoch!=epoch{return Err("stale native child creation".into())}v.lease.handoff_pending=false;}
            let owned_state=state.inner().clone();let own_label=label.clone();let notify=child.clone();
            child.on_window_event(move|event|match event{
                WindowEvent::CloseRequested{api,..}=>{
                    let ready=owned_state.lock().and_then(|r|r.handoff_ready(id,&own_label,epoch));
                    if let Err(e)=ready{api.prevent_close();let _=notify.emit("tac-sftp-close-blocked",e);}
                },
                WindowEvent::Destroyed=>{
                    let st=owned_state.clone();let owner=own_label.clone();
                    // Destroy may be forced while an operation is outstanding. Do not
                    // transfer ownership until all operations and jobs have settled.
                    tauri::async_runtime::spawn(async move{
                        for _ in 0..300{
                            if st.lock().and_then(|mut r|r.handoff(id,&owner,epoch,"main",None)).is_ok(){return}
                            tokio::time::sleep(Duration::from_millis(100)).await;
                        }
                    });
                },_=>()
            });
            Ok(SftpDetachReceipt{session_id,lease_epoch:epoch.to_string()})
        },
        Err(_)=>{let mut r=state.lock()?;r.handoff_ready(id,&label,epoch)?;{let a=r.active(id,&label)?;let mut n=a.nav.try_lock().map_err(|_|"SFTP rollback navigation busy")?;*n=previous_nav;}let v=r.owned_mut(id,&label)?;v.lease.owner="main".into();v.lease.owner_epoch=expected;v.lease.moved=was_moved;v.lease.handoff_pending=false;v.lease.child_title=None;Err("unable to create SFTP native child window".into())}
    }
}
#[tauri::command]
pub fn sftp_child_info(window:WebviewWindow,state:State<'_,ScopedSftpState>)->Result<SftpChildInfo,String>{
    verify_sftp_child(&state,window.label())?;let r=state.lock()?;
    let record=r.records.values().find(|v|v.lease.owner==window.label()).ok_or("wrong SFTP child owner")?;
    let a=r.active(record.lease.id,window.label())?;let k=&record.lease.key;
    Ok(SftpChildInfo{session_id:record.lease.id.to_string(),lease_epoch:record.lease.owner_epoch.to_string(),title:record.lease.child_title.clone().ok_or("child title missing")?,host:k.endpoint.host().into(),port:k.endpoint.port(),username:k.username.clone(),profile_ref:k.profile_ref.clone(),fixture:a.root.is_some()})
}
#[tauri::command]
pub fn sftp_detach_status(window:WebviewWindow,app:tauri::AppHandle,state:State<'_,ScopedSftpState>,session_id:String)->Result<SftpDetachStatus,String>{
    source(&window)?;let id=parse_id(&session_id)?;let(label,epoch,pending)={let r=state.lock()?;let rec=r.records.get(&id).ok_or("unknown SFTP session")?;(rec.lease.owner.clone(),rec.lease.owner_epoch,rec.lease.handoff_pending)};
    let owner=if label=="main"{"main"}else if is_sftp_child_label(&label){if pending||app.get_webview_window(&label).is_some(){"child"}else{"orphan"}}else{return Err("invalid SFTP owner".into())};
    Ok(SftpDetachStatus{session_id,lease_epoch:epoch.to_string(),owner})
}
#[tauri::command]
pub fn sftp_recover_orphan(window:WebviewWindow,app:tauri::AppHandle,state:State<'_,ScopedSftpState>,session_id:String,expected_lease:String)->Result<SftpDetachReceipt,String>{
    source(&window)?;let id=parse_id(&session_id)?;let expected=parse_id(&expected_lease)?;let(label,pending)={let r=state.lock()?;let rec=r.records.get(&id).ok_or("unknown SFTP session")?;(rec.lease.owner.clone(),rec.lease.handoff_pending)};
    if pending||!is_sftp_child_label(&label)||app.get_webview_window(&label).is_some(){return Err("SFTP 독립 창이 아직 열려 있습니다.".into())}
    let mut r=state.lock()?;if r.owned(id,&label)?.lease.handoff_pending{return Err("SFTP 독립 창 생성 중".into())}let next=r.handoff(id,&label,expected,"main",None)?;Ok(SftpDetachReceipt{session_id,lease_epoch:next.to_string()})
}
#[tauri::command]
pub async fn sftp_scoped_resume(window:WebviewWindow,state:State<'_,ScopedSftpState>,profiles:State<'_,crate::profiles::ProfileStore>,session_id:String,expected_lease:Option<String>)->Result<ScopedPage,String>{
    let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let mut nav=active.nav.lock().await;
    let target=if nav.seen_page{Target::Current}else{Target::Root};
    // Same connection and current remote directory; regenerate page capabilities
    // for the new owner. No renderer-supplied path or authentication material.
    navigate_under_lock(&state,&profiles,&active,&mut nav,id,&owner,target).await
}
#[cfg(test)]
mod tests{
    use super::*;
    fn key(port:u16)->Key{Key{endpoint:Endpoint::new("127.0.0.1",port).unwrap(),username:"g04_synthetic".into(),profile_ref:None}}
    fn start(r:&mut Registry,owner:&str,k:Key)->Lease{
        match r.reserve(owner,k,None).unwrap(){Reservation::Start(l)=>l,_=>panic!("expected fresh")}
    }
    fn fake()->Active{
        let (tx,_rx)=mpsc::channel(QUEUE_CAPACITY);let jobs=Arc::new(Mutex::new(HashMap::new()));
        Active{handle:Handle{tx,jobs},nav:Arc::new(AsyncMutex::new(Navigation::default())),generated:Arc::new(Mutex::new(Generated::default())),root:Some(PathBuf::from("synthetic-fixture")),closing:CancellationToken::new(),operations:Arc::new(AtomicUsize::new(0)),#[cfg(all(windows,feature="held-app-probe"))]held:Arc::new(Mutex::new(held_app::LocalState::default())),#[cfg(all(windows,feature="held-app-probe"))]held_upload:false,#[cfg(all(windows,feature="descriptor-probe"))]descriptor:Arc::new(Mutex::new(DescriptorState::default()))}
    }
    #[test]fn quiet_close_exact_owner_and_no_job_cancel(){
        if cfg!(feature="picker-confirm-probe")||cfg!(feature="selected-download-probe"){return}
        let mut r=Registry::default();let l=start(&mut r,"main",key(2005));let a=fake();r.install(&l,a.clone()).unwrap();let epoch=l.owner_epoch.to_string();
        assert!(r.quiet_close(l.id,"main",&Uuid::new_v4().to_string()).is_err());assert!(r.quiet_close(l.id,"foreign",&epoch).is_err());
        let op=ActiveUse::acquire(r.active(l.id,"main").unwrap()).unwrap();assert!(r.quiet_close(l.id,"main",&epoch).is_err());drop(op);
        let job=Uuid::new_v4();let token=CancellationToken::new();a.handle.jobs.lock().unwrap().insert(job,Job{view:JobView{id:job.to_string(),order:0,name:"fixture".into(),direction:"download",target_name:None,state:"transferring".into(),bytes:0,total:128,sha256:None,detail:None,local_name:None},token:token.clone()});assert!(r.quiet_close(l.id,"main",&epoch).is_err());assert!(!token.is_cancelled());assert!(!a.closing.is_cancelled());a.handle.jobs.lock().unwrap().get_mut(&job).unwrap().view.state="cleanup-unknown".into();assert!(r.quiet_close(l.id,"main",&epoch).is_err());a.handle.jobs.lock().unwrap().get_mut(&job).unwrap().view.state="completed".into();
        let pending=a.generated.lock().unwrap().reserve().unwrap();assert!(r.quiet_close(l.id,"main",&epoch).is_err());a.generated.lock().unwrap().abandon(pending);
        #[cfg(all(windows,feature="held-app-probe"))]{assert!(!a.held.lock().unwrap().has_pending_review());}
        assert!(matches!(r.quiet_close(l.id,"main",&epoch).unwrap(),CloseAction::Drain(_)));assert!(a.closing.is_cancelled());assert!(r.active(l.id,"main").is_err());
    }
    #[test]fn exact_owner_handoff_and_busy_guard(){
        if cfg!(feature="descriptor-probe"){return}
        let mut r=Registry::default();let l=start(&mut r,"main",key(2001));let a=fake();r.install(&l,a.clone()).unwrap();
        let child=format!("tac-sftp-child-{}",Uuid::new_v4());
        let op=ActiveUse::acquire(r.active(l.id,"main").unwrap()).unwrap();
        assert!(r.handoff(l.id,"main",l.owner_epoch,&child,Some("fixture".into())).is_err());drop(op);
        let job=Uuid::new_v4();a.handle.jobs.lock().unwrap().insert(job,Job{view:JobView{id:job.to_string(),order:0,name:"fixture".into(),direction:"download",target_name:None,state:"transferring".into(),bytes:0,total:128,sha256:None,detail:None,local_name:None},token:CancellationToken::new()});
        assert!(r.handoff(l.id,"main",l.owner_epoch,&child,Some("fixture".into())).is_err());assert!(!a.handle.jobs.lock().unwrap().get(&job).unwrap().token.is_cancelled());
        a.handle.jobs.lock().unwrap().get_mut(&job).unwrap().view.state="completed".into();
        let pending=a.generated.lock().unwrap().reserve().unwrap();assert!(r.handoff(l.id,"main",l.owner_epoch,&child,Some("fixture".into())).is_err());a.generated.lock().unwrap().abandon(pending);
        assert!(r.handoff(l.id,"main",Uuid::new_v4(),&child,Some("fixture".into())).is_err());
        let e=r.handoff(l.id,"main",l.owner_epoch,&child,Some("fixture".into())).unwrap();
        assert!(r.active(l.id,"main").is_err());let moved=r.active(l.id,&child).unwrap();
        assert!(Arc::ptr_eq(&a.nav,&moved.nav)&&Arc::ptr_eq(&a.handle.jobs,&moved.handle.jobs));
        assert!(r.active(l.id,"tac-child-foreign").is_err());
        assert!(r.handoff(l.id,&child,l.owner_epoch,"main",None).is_err());
        let back=r.handoff(l.id,&child,e,"main",None).unwrap();assert_ne!(back,e);
        assert!(r.active(l.id,&child).is_err());assert!(r.active(l.id,"main").is_ok());assert!(r.verify_epoch(l.id,"main",None).is_err());assert!(r.verify_epoch(l.id,"main",Some(&l.owner_epoch.to_string())).is_err());assert!(r.verify_epoch(l.id,"main",Some(&back.to_string())).is_ok());
    }
    #[tokio::test]
    #[ignore = "requires exact generated localhost fixture and new test root"]
    async fn actual_readonly_actor_handoff_without_reconnect(){
        assert!(!cfg!(feature="descriptor-probe"));
        let port=std::env::var("TAC_SFTP_HANDOFF_TEST_PORT").unwrap().parse::<u16>().unwrap();assert!(port>0);
        let root=PathBuf::from(std::env::var("TAC_SFTP_HANDOFF_TEST_ROOT").unwrap());assert!(root.is_absolute()&&!root.exists());std::fs::create_dir(&root).unwrap();
        let trust=TrustStore::open(root.join("trust.sqlite3")).unwrap();let endpoint=Endpoint::new("127.0.0.1",port).unwrap();
        let cfg=||ConnectConfig{endpoint:endpoint.clone(),username:"g04_synthetic".into(),timeout:Duration::from_secs(8),trust_once:None};
        let auth=||AuthMaterial::Password(Zeroizing::new("fixture-only-g04".into()));
        match ReadOnlySftp::connect(cfg(),auth(),trust.clone()).await{Err(tac_sftp_core::Error::HostTrust(TrustDecision::Unknown(c)))=>trust.approve(&c).unwrap(),_=>panic!("fresh generated challenge expected")}
        let conn=ReadOnlySftp::connect(cfg(),auth(),trust.clone()).await.unwrap();
        let state=ScopedSftpState::ordinary(trust);let lease={let mut r=state.lock().unwrap();start(&mut r,"main",key(port))};
        let(tx,rx)=mpsc::channel(QUEUE_CAPACITY);let jobs:Jobs=Arc::new(Mutex::new(HashMap::new()));let active=Active{handle:Handle{tx,jobs:jobs.clone()},nav:Arc::new(AsyncMutex::new(Navigation::default())),generated:Arc::new(Mutex::new(Generated::default())),root:None,closing:CancellationToken::new(),operations:Arc::new(AtomicUsize::new(0)),#[cfg(all(windows,feature="held-app-probe"))]held:Arc::new(Mutex::new(held_app::LocalState::default())),#[cfg(all(windows,feature="held-app-probe"))]held_upload:false,#[cfg(all(windows,feature="descriptor-probe"))]descriptor:Arc::new(Mutex::new(DescriptorState::default()))};
        state.lock().unwrap().install(&lease,active.clone()).unwrap();let worker=tokio::spawn(browse_worker(conn,rx,jobs));
        let first=state.active_epoch(lease.id,"main",None).unwrap();let root_page=request_page(&first.handle,|r|Command::List(Target::Root,r)).await.unwrap();
        let folder=root_page.rows.iter().find(|r|r.name=="fixture").unwrap().id.clone();let current=request_page(&first.handle,|r|Command::List(Target::Entry(folder),r)).await.unwrap();assert_eq!(current.path,"/fixture");
        {let mut nav=first.nav.lock().await;nav.seen_page=true;nav.epoch=Some(Uuid::new_v4());}
        let child=format!("tac-sftp-child-{}",Uuid::new_v4());
        assert!(state.lock().unwrap().handoff(lease.id,"main",lease.owner_epoch,&child,Some("fixture".into())).is_err());drop(first);
        let child_epoch=state.lock().unwrap().handoff(lease.id,"main",lease.owner_epoch,&child,Some("fixture".into())).unwrap();
        assert!(state.active_epoch(lease.id,"main",None).is_err());let c=state.active_epoch(lease.id,&child,Some(&child_epoch.to_string())).unwrap();assert!(Arc::ptr_eq(&active.nav,&c.nav));
        let again=request_page(&c.handle,|r|Command::List(Target::Current,r)).await.unwrap();assert_eq!(again.path,current.path);assert!(!again.rows.is_empty());drop(c);
        let main_epoch=state.lock().unwrap().handoff(lease.id,&child,child_epoch,"main",None).unwrap();
        assert!(state.active_epoch(lease.id,&child,Some(&child_epoch.to_string())).is_err());assert!(state.active_epoch(lease.id,"main",Some(&lease.owner_epoch.to_string())).is_err());
        let m=state.active_epoch(lease.id,"main",Some(&main_epoch.to_string())).unwrap();let back=request_page(&m.handle,|r|Command::List(Target::Current,r)).await.unwrap();assert_eq!(back.path,"/fixture");assert!(Arc::ptr_eq(&active.handle.jobs,&m.handle.jobs));drop(m);
        let action=state.lock().unwrap().close(lease.id,"main").unwrap();assert!(matches!(action,CloseAction::Drain(_)));let(tx,rx)=oneshot::channel();active.handle.tx.send(Command::Shutdown(tx)).await.unwrap();rx.await.unwrap().unwrap();worker.await.unwrap();state.lock().unwrap().finish_close(lease.id,"main",true);assert!(state.trust_admin_idle().unwrap());
        println!("PASS actual generated localhost read-only actor root/current, same transport across child and rejoin, stale owners/epoch denied, shutdown acknowledged");
    }
    #[tokio::test]
    #[ignore = "requires exact generated localhost fixture"]
    async fn actual_independent_sftp_clone_transport(){
        let port=std::env::var("TAC_SFTP_HANDOFF_TEST_PORT").unwrap().parse::<u16>().unwrap();assert!(port>0);
        let trust=TrustStore::open(":memory:").unwrap();let endpoint=Endpoint::new("127.0.0.1",port).unwrap();
        let cfg=||ConnectConfig{endpoint:endpoint.clone(),username:"g04_synthetic".into(),timeout:Duration::from_secs(8),trust_once:None};
        let auth=||AuthMaterial::Password(Zeroizing::new("fixture-only-g04".into()));
        match ReadOnlySftp::connect(cfg(),auth(),trust.clone()).await{Err(tac_sftp_core::Error::HostTrust(TrustDecision::Unknown(c)))=>trust.approve(&c).unwrap(),_=>panic!("fresh generated challenge expected")}
        let first=ReadOnlySftp::connect(cfg(),auth(),trust.clone()).await.unwrap();
        let pin=trust.pinned_fingerprint(&endpoint).unwrap().unwrap();
        let state=ScopedSftpState::ordinary(trust.clone());let k=key(port);
        let make_active=||{let(tx,rx)=mpsc::channel(QUEUE_CAPACITY);let jobs:Jobs=Arc::new(Mutex::new(HashMap::new()));
            let a=Active{handle:Handle{tx,jobs:jobs.clone()},nav:Arc::new(AsyncMutex::new(Navigation::default())),generated:Arc::new(Mutex::new(Generated::default())),root:None,closing:CancellationToken::new(),operations:Arc::new(AtomicUsize::new(0)),#[cfg(all(windows,feature="held-app-probe"))]held:Arc::new(Mutex::new(held_app::LocalState::default())),#[cfg(all(windows,feature="held-app-probe"))]held_upload:false,#[cfg(all(windows,feature="descriptor-probe"))]descriptor:Arc::new(Mutex::new(DescriptorState::default()))};(a,rx,jobs)};
        let(a,rx,jobs)=make_active();let(b,rx2,jobs2)=make_active();
        let l={let mut r=state.lock().unwrap();let l=start(&mut r,"main",k.clone());r.install_auth(&l,a.clone(),Some(LiveAuth{password:Zeroizing::new("fixture-only-g04".into()),pin:pin.clone(),expires:Instant::now()+LIVE_AUTH_TTL})).unwrap();l};
        let wa=tokio::spawn(browse_worker(first,rx,jobs));
        let origin=(l.id,l.owner_epoch);
        let (tx,rx_live)=oneshot::channel();a.handle.tx.send(Command::CloneLive(tx)).await.unwrap();assert!(rx_live.await.unwrap().unwrap());
        let (material,_)=state.lock().unwrap().live_password("main",&k,origin,&pin).unwrap();
        let second=ReadOnlySftp::connect(cfg(),AuthMaterial::Password(material),trust.clone()).await.unwrap();
        let clone={let mut r=state.lock().unwrap();let Reservation::Start(clone)=r.reserve_explicit("main",k,None,Some(origin)).unwrap() else{panic!("expected clone")};r.install(&clone,b.clone()).unwrap();clone};
        assert_ne!(l.id,clone.id);let wb=tokio::spawn(browse_worker(second,rx2,jobs2));
        let page=request_page(&a.handle,|r|Command::List(Target::Root,r)).await.unwrap();let folder=page.rows.iter().find(|r|r.name=="fixture").unwrap().id.clone();
        let (tx,rx_live)=oneshot::channel();a.handle.tx.send(Command::CloneLive(tx)).await.unwrap();assert!(rx_live.await.unwrap().unwrap());let next=request_page(&a.handle,Command::Next).await.unwrap();assert_eq!(next.path,page.path);
        let nested=request_page(&a.handle,|r|Command::List(Target::Entry(folder),r)).await.unwrap();assert_eq!(nested.path,"/fixture");
        let b_root=request_page(&b.handle,|r|Command::List(Target::Root,r)).await.unwrap();assert_eq!(b_root.path,"/");
        assert_eq!(request_page(&a.handle,|r|Command::List(Target::Current,r)).await.unwrap().path,"/fixture");
        let finish=|id|{assert!(matches!(state.lock().unwrap().close(id,"main").unwrap(),CloseAction::Drain(_)));};
        finish(clone.id);let(tx,rx)=oneshot::channel();b.handle.tx.send(Command::Shutdown(tx)).await.unwrap();rx.await.unwrap().unwrap();wb.await.unwrap();state.lock().unwrap().finish_close(clone.id,"main",true);
        assert_eq!(request_page(&a.handle,|r|Command::List(Target::Current,r)).await.unwrap().path,"/fixture");
        finish(l.id);let(tx,rx)=oneshot::channel();a.handle.tx.send(Command::Shutdown(tx)).await.unwrap();rx.await.unwrap().unwrap();wa.await.unwrap();state.lock().unwrap().finish_close(l.id,"main",true);assert!(state.trust_admin_idle().unwrap());
        println!("PASS two fresh encrypted SFTP actors, independent navigation, clone shutdown leaves original active, both closed");
    }
    #[test]fn live_auth_exact_actor_pin_and_lifetime(){
        let mut r=Registry::default();let k=key(2222);let source=start(&mut r,"main",k.clone());let a=fake();
        let origin=(source.id,source.owner_epoch);
        assert!(r.live_password("main",&k,origin,"pin").is_err());
        let slot=r.install_auth(&source,a,Some(LiveAuth{password:Zeroizing::new("synthetic-only".into()),pin:"pin".into(),expires:Instant::now()+LIVE_AUTH_TTL})).unwrap();
        assert_eq!(r.live_password("main",&k,origin,"pin").unwrap().0.as_str(),"synthetic-only");
        assert!(r.live_password("foreign",&k,origin,"pin").is_err());assert!(r.live_password("main",&key(2223),origin,"pin").is_err());
        assert!(r.live_password("main",&k,(source.id,Uuid::new_v4()),"pin").is_err());
        let Reservation::Start(b)=r.reserve_explicit("main",k.clone(),None,Some(origin)).unwrap() else{panic!("new")};r.install(&b,fake()).unwrap();
        let Reservation::Start(c)=r.reserve_explicit("main",k.clone(),None,Some(origin)).unwrap() else{panic!("new again")};r.install(&c,fake()).unwrap();
        assert_ne!(b.id,c.id);assert_ne!(b.id,source.id);assert_ne!(c.id,source.id);
        assert!(r.live_password("main",&k,(b.id,b.owner_epoch),"pin").is_err());
        assert!(r.live_password("main",&k,origin,"changed").is_err());assert!(slot.lock().unwrap().is_none());
        *slot.lock().unwrap()=Some(LiveAuth{password:Zeroizing::new("synthetic-only".into()),pin:"pin".into(),expires:Instant::now()});assert!(r.live_password("main",&k,origin,"pin").is_err());assert!(slot.lock().unwrap().is_none());
        *slot.lock().unwrap()=Some(LiveAuth{password:Zeroizing::new("synthetic-only".into()),pin:"pin".into(),expires:Instant::now()+LIVE_AUTH_TTL});
        r.close(source.id,"main").unwrap();assert!(slot.lock().unwrap().is_none());assert!(r.live_password("main",&k,origin,"pin").is_err());
        assert!(r.active(b.id,"main").is_ok());assert!(r.active(c.id,"main").is_ok());
    }
    #[test]fn explicit_clone_exact_source_independent_state(){
        let mut r=Registry::default();let k=key(2001);let l=start(&mut r,"main",k.clone());let a=fake();r.install(&l,a.clone()).unwrap();
        let origin=Some((l.id,l.owner_epoch));
        assert!(r.reserve_explicit("main",key(2002),None,origin).is_err());assert!(r.reserve_explicit("foreign",k.clone(),None,origin).is_err());
        assert!(r.reserve_explicit("main",k.clone(),None,Some((l.id,Uuid::new_v4()))).is_err());
        let Reservation::Start(cl)=r.reserve_explicit("main",k.clone(),None,origin).unwrap() else{panic!("clone must reserve new actor")};
        assert_ne!(cl.id,l.id);assert_ne!(cl.owner_epoch,l.owner_epoch);assert!(r.reserve_explicit("main",k.clone(),None,origin).is_err());
        let b=fake();r.install(&cl,b.clone()).unwrap();
        assert!(!Arc::ptr_eq(&a.nav,&b.nav));assert!(!Arc::ptr_eq(&a.handle.jobs,&b.handle.jobs));assert!(!Arc::ptr_eq(&a.generated,&b.generated));
        assert!(matches!(r.reserve("main",k.clone(),None).unwrap(),Reservation::Existing(id) if id==l.id));
        r.close(cl.id,"main").unwrap();r.finish_close(cl.id,"main",true);assert!(r.active(l.id,"main").is_ok());assert!(!a.closing.is_cancelled());
        let Reservation::Start(pending)=r.reserve_explicit("main",k.clone(),None,origin).unwrap() else{panic!("new clone")};
        r.close(l.id,"main").unwrap();assert!(r.install(&pending,fake()).is_err());r.remove_opening(&pending);assert!(!r.records.contains_key(&pending.id));
    }
    #[test]fn independent_scope_and_dedup(){
        let mut r=Registry::default();let a=start(&mut r,"main",key(2001));let b=start(&mut r,"main",key(2002));
        r.install(&a,fake()).unwrap();r.install(&b,fake()).unwrap();
        let aa=r.active(a.id,"main").unwrap();let bb=r.active(b.id,"main").unwrap();
        assert!(!Arc::ptr_eq(&aa.handle.jobs,&bb.handle.jobs));assert!(!Arc::ptr_eq(&aa.nav,&bb.nav));
        assert!(matches!(r.reserve("main",key(2001),None).unwrap(),Reservation::Existing(id) if id==a.id));
        assert!(r.active(a.id,"child").is_err());assert!(r.reserve("child",key(2001),None).is_err());
    }
    #[test]fn fresh_auth_after_exact_challenge_and_no_foreign_retry(){
        let mut r=Registry::default();let l=start(&mut r,"main",key(2001));let approval=Uuid::new_v4();
        let ch=TrustChallenge{endpoint:l.key.endpoint.clone(),fingerprint:"synthetic".into(),algorithm:"ssh-ed25519".into(),approval_id:approval};
        r.challenge(&l,ch).unwrap();assert!(r.pending(l.id,"child",approval).is_err());
        assert!(r.pending(l.id,"main",Uuid::new_v4()).is_err());assert!(r.reserve("main",key(2001),Some(l.id)).is_err());
        r.approved(l.id,"main",approval).unwrap();assert!(r.approved(l.id,"main",approval).is_err());
        assert!(r.reserve("main",key(2002),Some(l.id)).is_err());assert!(r.reserve("child",key(2001),Some(l.id)).is_err());
        assert!(matches!(r.reserve("main",key(2001),Some(l.id)).unwrap(),Reservation::Start(v) if v.id==l.id));
    }
    #[test]fn cancel_open_and_close_isolation(){
        let mut r=Registry::default();let a=start(&mut r,"main",key(2001));let b=start(&mut r,"main",key(2002));r.install(&b,fake()).unwrap();
        assert!(matches!(r.close(a.id,"main").unwrap(),CloseAction::Cancel(None)));assert!(a.cancel.is_cancelled());
        assert!(r.install(&a,fake()).is_err());assert!(r.active(b.id,"main").is_ok());
        let active=r.active(b.id,"main").unwrap();assert!(matches!(r.close(b.id,"main").unwrap(),CloseAction::Drain(_)));
        assert!(active.closing.is_cancelled());assert!(r.active(b.id,"main").is_err());assert!(r.readable(b.id,"main").is_ok());
        assert!(r.reserve("main",key(2002),None).is_err());r.finish_close(b.id,"main",false);
        assert!(r.close(b.id,"main").is_err());assert!(r.reserve("main",key(2002),None).is_err());
    }
    #[test]fn cap_and_foreign_local_token(){
        let mut r=Registry::default();let mut ids=vec![];
        for i in 0..MAX_SCOPED_SESSIONS{let l=start(&mut r,"main",key(2001+i as u16));r.install(&l,fake()).unwrap();ids.push(l.id);}
        assert!(r.reserve("main",key(9999),None).is_err());
        let a=r.active(ids[0],"main").unwrap();let b=r.active(ids[1],"main").unwrap();let mut ga=a.generated.lock().unwrap();
        let t=ga.reserve().unwrap();assert!(ga.resolve(t).is_err());ga.finish(t,GeneratedFile{path:PathBuf::from("generated-only"),modified:std::time::UNIX_EPOCH}).unwrap();
        assert!(b.generated.lock().unwrap().resolve(t).is_err());
        for _ in 1..MAX_GENERATED{ga.reserve().unwrap();}assert!(ga.reserve().is_err());
    }
    #[test]fn explicit_native_fixture_port_set(){
        assert!(checked_fixture_ports(vec![]).is_err());assert!(checked_fixture_ports(vec![0]).is_err());
        assert!(checked_fixture_ports(vec![2001,2001]).is_err());
        assert!(checked_fixture_ports((1..=MAX_SCOPED_SESSIONS as u16+1).collect()).is_err());
        let set=checked_fixture_ports(vec![2001,2002]).unwrap();assert!(set.contains(&2001)&&!set.contains(&2003));
    }
    #[test]fn cursor_epoch_and_reset_require_refresh(){
        let mut n=Navigation::default();let old=Uuid::new_v4();let fresh=Uuid::new_v4();assert!(n.next(old).is_err());
        n.epoch=Some(old);n.cursor_open=true;assert!(n.next(old).is_ok());assert!(n.entry("foreign").is_err());n.entry_ids.insert("own".into());assert!(n.entry("own").is_ok());
        n.epoch=Some(fresh);assert!(n.next(old).is_err());assert!(n.next(fresh).is_ok());
        n.cursor_open=false;assert!(n.next(fresh).is_err());assert!(n.check(fresh).is_ok());
        n.invalidate();assert!(n.check(fresh).is_err());assert!(n.entry("own").is_err());
    }
}


#[cfg(all(windows,feature="descriptor-probe"))]
#[derive(Default)]
struct DescriptorState{
    root:Option<Arc<tac_native_handle_fixture::Fixture>>,
    book:super::native_selection::SelectionBook<Arc<tac_native_handle_fixture::Fixture>>,#[cfg(feature="picker-confirm-probe")]picker:picker_confirm::PickerState,#[cfg(feature="selected-download-probe")]selected:selected_download::SelectedState,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct DescriptorSelectionRequest{session_id:String,page_epoch:String,confirmed:bool}
#[derive(Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct DescriptorDownloadRequest{session_id:String,page_epoch:String,entry_id:String,selection_id:String,confirmed:bool}
fn descriptor_enabled(window:&WebviewWindow)->bool{
    cfg!(all(windows,feature="descriptor-probe"))&&crate::ordinary_probe_port(window.clone()).is_some()
}
#[tauri::command]
pub fn sftp_descriptor_probe_supported(window:WebviewWindow)->bool{descriptor_enabled(&window)}
#[tauri::command]
pub async fn sftp_descriptor_probe_select(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:DescriptorSelectionRequest)->Result<String,String>{
    if !descriptor_enabled(&window){return Err("synthetic native descriptor fixture unavailable".into())}
    #[cfg(all(windows,feature="descriptor-probe"))]{
        use super::native_selection::{Kind,Scope};
        let owner=cmd_owner(&window)?;let id=parse_id(&req.session_id)?;let epoch=parse_id(&req.page_epoch)?;
        if !req.confirmed{return Err("explicit generated-only selection required".into())}
        let active=state.active(id,&owner)?;let nav=active.nav.lock().await;state.active(id,&owner)?;nav.check(epoch)?;
        if !nav.fixture_target||active.root.is_some()||active.closing.is_cancelled(){return Err("not synthetic read-only scope".into())}
        let mut d=active.descriptor.lock().map_err(|_|"native selection unavailable")?;
        if d.root.is_none(){d.root=Some(Arc::new(tac_native_handle_fixture::picker::generated_directory().map_err(|_|"generated callback NTFS directory unavailable")?))}
        let root=d.root.as_ref().unwrap().clone();
        if active.closing.is_cancelled(){return Err("session closing".into())}
        let scope=Scope{session:id,owner,generation:epoch};
        return d.book.issue(scope,Kind::WriteDirectory,root,std::time::Instant::now()).map(|x|x.to_string()).map_err(str::to_owned)
    }
    #[cfg(not(all(windows,feature="descriptor-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]
pub async fn sftp_descriptor_probe_download(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:DescriptorDownloadRequest)->Result<String,String>{
    if !descriptor_enabled(&window){return Err("synthetic native descriptor fixture unavailable".into())}
    #[cfg(all(windows,feature="descriptor-probe"))]{
        use super::native_selection::{Kind,Scope};
        let owner=cmd_owner(&window)?;let id=parse_id(&req.session_id)?;let epoch=parse_id(&req.page_epoch)?;let sel=parse_id(&req.selection_id)?;parse_id(&req.entry_id)?;
        if !req.confirmed{return Err("explicit generated-only download required".into())}
        let active=state.active(id,&owner)?;let mut nav=active.nav.lock().await;state.active(id,&owner)?;nav.check(epoch)?;nav.entry(&req.entry_id)?;
        if !nav.fixture_target||active.root.is_some()||active.closing.is_cancelled(){return Err("not synthetic read-only scope".into())}
        let scope=Scope{session:id,owner,generation:epoch};
        let root=active.descriptor.lock().map_err(|_|"native selection unavailable")?.book.claim(sel,&scope,Kind::WriteDirectory,std::time::Instant::now())?;
        let id=Uuid::new_v4();let mut j=active.handle.jobs.lock().map_err(|_|"queue unavailable")?;
        if j.len()>=QUEUE_CAPACITY{return Err("descriptor history cap reached".into())}
        let token=CancellationToken::new();let order=j.len();
        j.insert(id,Job{view:JobView{id:id.to_string(),order,name:"selected synthetic descriptor".into(),direction:"download",target_name:None,state:"queued".into(),bytes:0,total:0,sha256:None,detail:None,local_name:None},token});
        if active.closing.is_cancelled(){j.remove(&id);return Err("session closing".into())}
        if let Err(e)=queue(&active.handle,Command::DescriptorDownload(id,req.entry_id,root)){j.remove(&id);return Err(e)}
        nav.cursor_open=false;return Ok(id.to_string())
    }
    #[cfg(not(all(windows,feature="descriptor-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]
pub async fn sftp_descriptor_probe_cancel(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,job_id:String)->Result<(),String>{
    if !descriptor_enabled(&window){return Err("synthetic native descriptor fixture unavailable".into())}
    #[cfg(all(windows,feature="descriptor-probe"))]{
        let owner=cmd_owner(&window)?;let active=state.active(parse_id(&session_id)?,&owner)?;
        if active.root.is_some(){return Err("not ordinary descriptor probe".into())}
        let id=parse_id(&job_id)?;let jobs=active.handle.jobs.lock().map_err(|_|"queue unavailable")?;
        jobs.get(&id).ok_or("unknown or foreign descriptor job")?.token.cancel();return Ok(())
    }
    #[cfg(not(all(windows,feature="descriptor-probe")))]{let _=(state,session_id,job_id);Err("unavailable".into())}
}
