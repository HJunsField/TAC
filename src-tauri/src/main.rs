#![forbid(unsafe_code)]
#[cfg(all(windows,feature="private-log-ordinary-probe"))]
mod private_log_probe;
#[cfg(all(windows,feature="secure-log-native"))]
mod secure_log;
struct DenyOrdinaryLog;
impl tac_ssh_core::logging::LogFactory for DenyOrdinaryLog{
 fn create(&self,_:Uuid)->std::io::Result<Box<dyn tac_ssh_core::logging::LogSink>>{Err(std::io::Error::other("secure ordinary log platform unavailable"))}
}
mod journal;
mod sftp_ipc;
mod serial_ipc;
mod profiles;
mod appearance;
mod ssh_settings;
mod keyboard_ui;
mod connection_boundary;
mod session_log_view;
mod known_hosts_admin;
use known_hosts_admin::KnownHostsAdmin;
use connection_boundary::{FIXTURE_BUILD,ORDINARY_PROBE_BUILD,fixture_active,fixture_port,ordinary_probe_port_value,connection_endpoint};
use keyboard_ui::{KeyboardUi,PromptView};
use ssh_settings::SshSettings;
use journal::Journal;
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, sync::{Arc, Mutex}, time::Duration};
use tac_ssh_core::{AuthMaterial, Endpoint, Failure, OpenResult, OutputChunk,
    SessionHandle, SessionManager, SessionState, SessionOrigin, LogMode, Stage, TrustChallenge, TrustStore};
use tauri::{Manager, State, WebviewWindow, WebviewWindowBuilder, WebviewUrl, WindowEvent};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use uuid::Uuid;
use zeroize::Zeroizing;

const MAX_SESSIONS: usize = 8;
#[derive(Clone)]
struct SavedCloneBinding{reference:Uuid,revision:i64,pin:String}
const LIVE_PASSWORD_TTL:Duration=Duration::from_secs(30*60);
// Native-only, zeroizing; no Debug, Serialize or disk persistence.
struct LivePassword{secret:Zeroizing<String>,pin:String,expires:std::time::Instant}
impl LivePassword{
    fn copy_if_current(&self,pin:&str,now:std::time::Instant)->Option<Self>{
        if now>=self.expires||pin!=self.pin{return None}
        Some(Self{secret:Zeroizing::new(self.secret.as_str().to_owned()),pin:self.pin.clone(),expires:self.expires})
    }
}
struct Entry {
    live_password:Mutex<Option<LivePassword>>,
    handle: SessionHandle,
    saved_clone_binding:Option<SavedCloneBinding>,
    endpoint: Endpoint,
    username: String,
    settings: SshSettings,
    keyboard: Mutex<Option<KeyboardUi>>,
    output: AsyncMutex<mpsc::Receiver<OutputChunk>>,
    once: Mutex<Option<TrustChallenge>>,
    journal: Mutex<Journal>,
    child_test: std::sync::atomic::AtomicU8,
    child_lock_test: std::sync::atomic::AtomicBool,
    font_size:std::sync::atomic::AtomicU8,terminal_appearance:profiles::terminal::CapturedAppearance,
}
struct AppState {
    manager: SessionManager,
    trust: TrustStore,
    items: Mutex<HashMap<Uuid, Arc<Entry>>>,
    key_import: Arc<tokio::sync::Semaphore>,
}
#[derive(Deserialize)]
struct Connect {
    host: String,
    port: u16,
    username: String,
    #[serde(default)] password: String,
    #[serde(default)] auth_method: Option<String>,
    #[serde(default)] encrypted_key: Option<String>,
    #[serde(default)] key_passphrase: Option<String>,
    #[serde(default)] confirmed: bool,
    prior_session: Option<String>,
    #[serde(default)] use_credential_provider: bool,
    #[serde(default)] use_saved_credential: bool,
    #[serde(default)] auto_saved_clone:bool,
    #[serde(default)] auto_live_clone:bool,
    #[serde(default)] auto_saved_primary_revision:Option<i64>,
    intent: Option<String>,
    source_session: Option<String>,
    #[serde(default)] source_expected_lease: Option<String>,
    #[serde(default)]
    settings: SshSettings,
    #[serde(default)]
    saved_profile_id:Option<String>,
}
#[derive(Serialize)]
struct Opened { id: String, host:String, port:u16, username:String, existing: bool, provider_used: bool, origin: &'static str,terminal_appearance:profiles::terminal::CapturedAppearance }
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct Challenge { host: String, port: u16, algorithm: String, fingerprint: String, approval_id: String }
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct View { kind: &'static str, detail: String, challenge: Option<Challenge>, failure_code:Option<&'static str> }
#[derive(Serialize)]
struct Poll { state: View, sequence: Option<u64>, bytes: Vec<u8>, eof: bool, owned: bool, blocked: bool, recording: bool,font_size:u8,appearance_revision:u64 }
#[derive(Serialize)]
struct ChildInfo { id:String, title:String, term:String, state:View, test:bool,font_size:u8,terminal_appearance:profiles::terminal::CapturedAppearance }

fn source(window: &WebviewWindow) -> Result<(), String> {
    if window.label() == "main" { Ok(()) } else { Err("invalid window".into()) }
}
fn fixture_source(window:&WebviewWindow)->Result<(),String>{
    source(window)?;
    if !fixture_active(){return Err("synthetic fixture mode unavailable".into())}Ok(())
}
#[tauri::command]
fn fixture_mode(window:WebviewWindow)->Result<bool,String>{source(&window)?;Ok(fixture_active())}
#[tauri::command]
fn ui_compatibility_mode(window:WebviewWindow)->Result<bool,String>{
    source(&window)?;
    Ok(cfg!(target_os="linux")&&std::env::var("WEBKIT_DISABLE_DMABUF_RENDERER").as_deref()==Ok("1"))
}
fn failure(e: Failure) -> String { if matches!(e,Failure::Log){"보호된 세션 로그를 사용할 수 없어 연결 또는 기록을 중단했습니다.".into()}else{e.to_string()} }
fn view(s: SessionState) -> View {
    match s {
        SessionState::Stage(v) => View { kind: match v { Stage::Active => "active", _ => "connecting" },
            detail: match v { Stage::Connecting => "연결 시도", Stage::Authenticating => "인증", Stage::OpeningChannel => "채널 열기",
            Stage::Environment => "환경 설정", Stage::Pty => "PTY 요청", Stage::Shell => "셸 요청", Stage::Active => "연결됨",
            Stage::JumpConnecting(_) | Stage::JumpAuthenticating(_) => "경유 연결" }.into(), challenge: None, failure_code:None },
        SessionState::HostKeyApprovalRequired(c) => View { kind: "approval", detail: "호스트 키 확인 필요".into(),
            failure_code:None, challenge: Some(Challenge { host: c.endpoint.host().into(), port:c.endpoint.port(), algorithm: c.algorithm,
                fingerprint: c.fingerprint, approval_id:c.approval_id.to_string() }) },
        SessionState::HostKeyChanged { endpoint: _, previous, presented } => View { kind:"failed",
            detail:format!("호스트 키 변경 감지 — 연결 차단. 이전: {previous} / 현재: {presented}"), challenge:None,failure_code:Some("host-key-changed") },
        SessionState::Failed(e) => View { kind:"failed", failure_code:if matches!(&e,Failure::Authentication){Some("authentication")}else{None}, detail:failure(e), challenge:None },
        SessionState::Cancelled => View { kind:"closed", detail:"취소됨".into(), challenge:None,failure_code:None },
        SessionState::Closed => View { kind:"closed", detail:"연결 종료".into(), challenge:None,failure_code:None },
    }
}
fn id(s: &str) -> Result<Uuid,String> { Uuid::parse_str(s).map_err(|_|"invalid session id".into()) }
fn get(state:&AppState, key:&str) -> Result<Arc<Entry>,String> {
    state.items.lock().map_err(|_|"session registry unavailable".to_string())?
        .get(&id(key)?).cloned().ok_or_else(||"unknown session".into())
}
fn terminal_state(s:&SessionState) -> bool {
    !matches!(s,SessionState::Stage(_))
}
#[tauri::command]
async fn open_ssh(window:WebviewWindow,state:State<'_,AppState>,admin:State<'_,KnownHostsAdmin>,profile_store:State<'_,profiles::ProfileStore>,req:Connect)->Result<Opened,String>{
    source(&window)?;let _trust_guard=admin.session_guard()?;
    // The development shell is restricted to user-authorized, synthetic local SSH fixtures.
    let Connect{host,port,username,password,prior_session,use_credential_provider,use_saved_credential,auto_saved_clone,auto_live_clone,auto_saved_primary_revision,intent,source_session,source_expected_lease,settings,auth_method,encrypted_key,key_passphrase,confirmed,saved_profile_id}=req;
    let passwd=Zeroizing::new(password);
    let encrypted_key=encrypted_key.map(Zeroizing::new);
    let key_passphrase=key_passphrase.map(Zeroizing::new);
    let (key_auth,interactive)=match auth_method.as_deref(){None|Some("password")=>(false,false),Some("encrypted-key")=>(true,false),Some("keyboard-interactive")=>(false,true),_=>return Err("invalid SSH authentication method".into())};
    if auto_saved_primary_revision.is_some()&&(auto_saved_clone||auto_live_clone||!use_saved_credential||!confirmed||saved_profile_id.is_none()||prior_session.is_some()||source_session.is_some()||source_expected_lease.is_some()||!matches!(intent.as_deref(),None|Some("primary"))){return Err("AUTO_OPEN_AUTH_REQUIRED".into())}
    if auto_live_clone&&(auto_saved_clone||auto_saved_primary_revision.is_some()||use_saved_credential||use_credential_provider||key_auth||interactive||!passwd.is_empty()||!confirmed||intent.as_deref()!=Some("clone")||source_session.is_none()||source_expected_lease.is_none()||prior_session.is_some()){return Err("AUTO_CLONE_AUTH_REQUIRED".into())}
    if auto_saved_clone&&(!use_saved_credential||intent.as_deref()!=Some("clone")||source_expected_lease.is_none()||prior_session.is_some()){return Err("AUTO_CLONE_AUTH_REQUIRED".into())}
    if use_saved_credential&&(key_auth||interactive||use_credential_provider||!passwd.is_empty()){return Err("ambiguous saved credential selection".into())}
    if (key_auth||interactive) && (!passwd.is_empty()||use_credential_provider) || !key_auth && (encrypted_key.is_some()||key_passphrase.is_some()){return Err("ambiguous SSH authentication material".into())}
    settings.validate()?;
    let policy=settings.policy()?;
    let ep=connection_endpoint(&host,port,&username,confirmed)?;
    let recent_binding=profiles::recent::bind(&profile_store,saved_profile_id.as_deref(),&ep,&username)?;let profile_scope=saved_profile_id.as_deref().map(Uuid::parse_str).transpose().map_err(|_|"invalid saved profile id")?;let mut terminal_appearance=profiles::terminal::capture(&profile_store,saved_profile_id.as_deref(),&ep,&username)?;
    if key_auth && FIXTURE_BUILD && (!key_auth_supported(window.clone())? || selftest_port(window.clone())!=Some(port)||username!="fixture-user"){
        return Err("encrypted key authentication is restricted to the synthetic fixture".into())
    }
    if interactive && FIXTURE_BUILD && (!keyboard_auth_supported(window.clone())?||selftest_second_port(window.clone())!=Some(port)||username!="fixture-user"){
        return Err("keyboard-interactive authentication is restricted to the synthetic fixture".into())
    }
    let (interactive_material,keyboard)=if interactive{let (auth,ui)=KeyboardUi::channel();(Some(AuthMaterial::KeyboardInteractive(auth)),Some(ui))}else{(None,None)};
    // Decrypt only a bounded selected encrypted blob in native memory. No
    // renderer-provided filesystem path, raw private export, or secret persistence.
    let key_material=if key_auth{
        let blob=encrypted_key.ok_or("select an encrypted OpenSSH key")?;
        let passphrase=key_passphrase.ok_or("enter the key passphrase")?;
        let permit=state.key_import.clone().try_acquire_owned().map_err(|_|"another key import is in progress")?;
        let key=tokio::task::spawn_blocking(move ||{
            let _permit=permit;
            tac_ssh_core::import_encrypted_openssh(blob,passphrase).map_err(|_|"encrypted key could not be opened (format or passphrase)")
        }).await.map_err(|_|"encrypted key import unavailable")??;
        Some(AuthMaterial::PrivateKey(key))
    }else{None};
    let mut items=state.items.lock().map_err(|_|"session registry unavailable".to_string())?;
    if items.len()>=MAX_SESSIONS{return Err("세션 한도 8개에 도달했습니다. 종료 탭을 닫아 주세요.".into())}
    // Do not silently reuse a live primary with different transport settings.
    if matches!(intent.as_deref(),None|Some("primary")) &&
       items.values().any(|e|e.endpoint==ep && e.username==username && e.handle.profile_scope()==profile_scope &&
           !matches!(e.handle.origin(),SessionOrigin::Clone{..}) &&
           matches!(e.handle.state(),SessionState::Stage(_)) && e.settings!=settings){
        return Err("active session has different SSH settings; close before changing".into())
    }
    let mut once=None;
    if let Some(previous)=prior_session {
        let old=items.get(&id(&previous)?).ok_or_else(||"unknown prior session".to_string())?;
        if old.endpoint!=ep || old.username!=username || old.settings!=settings || old.handle.profile_scope()!=profile_scope ||
            !matches!(old.handle.state(),SessionState::HostKeyApprovalRequired(_)){
            return Err("host approval retry must retain original endpoint and settings".into())
        }
        let mut slot=old.once.lock().map_err(|_|"trust state unavailable".to_string())?;
        if let Some(ch)=slot.as_ref() {
            if ch.endpoint != ep{return Err("호스트 키 승인은 동일한 주소와 포트에만 사용할 수 있습니다.".into())}
        }
        once=slot.take();terminal_appearance=old.terminal_appearance.clone();
    }
    let mut saved_clone_binding=None;
    let mut live_password=None;
    let mut live_clone_source=None;
    let result=if let Some(revision)=auto_saved_primary_revision {
        // A saved-profile direct open is not a general credential selector. Require a persisted exact pin
        // before even resolving the app-owned secret; the actual new transport checks the presented key.
        let pin=state.trust.pinned_fingerprint(&ep).map_err(|_|"AUTO_OPEN_AUTH_REQUIRED")?.ok_or("AUTO_OPEN_AUTH_REQUIRED")?;
        let cfg=settings.config(ep.clone(),username.clone(),None);
        let (opened,reference,effective_revision)=profiles::credentials::with_direct_saved_bound(&profile_store,saved_profile_id.as_deref(),&ep,&username,revision,&settings,|material,reference,rev|state.manager.open_with_profile_scope(cfg,material,policy,profile_scope).map(|opened|(opened,reference,rev)).map_err(failure)).map_err(|_|"AUTO_OPEN_AUTH_REQUIRED")?;
        saved_clone_binding=Some(SavedCloneBinding{reference,revision:effective_revision,pin});opened
    }else if auto_live_clone {
        let source_id=source_session.as_ref().ok_or("AUTO_CLONE_AUTH_REQUIRED")?;
        let entry=items.get(&id(source_id)?).ok_or("AUTO_CLONE_AUTH_REQUIRED")?;
        let journal=entry.journal.lock().map_err(|_|"journal unavailable")?;
        verify_lifecycle_source(&journal,window.label(),source_expected_lease.as_deref(),true)?;
        if entry.endpoint!=ep||entry.username!=username||entry.settings!=settings||entry.handle.profile_scope()!=profile_scope||!matches!(entry.handle.state(),SessionState::Stage(Stage::Active)){return Err("AUTO_CLONE_AUTH_REQUIRED".into())}
        let pin=state.trust.pinned_fingerprint(&ep).map_err(|_|"AUTO_CLONE_AUTH_REQUIRED")?.ok_or("AUTO_CLONE_AUTH_REQUIRED")?;
        let mut slot=entry.live_password.lock().map_err(|_|"AUTO_CLONE_AUTH_REQUIRED")?;
        let capability=slot.as_ref().and_then(|c|c.copy_if_current(&pin,std::time::Instant::now()));
        let Some(capability)=capability else{slot.take();return Err("AUTO_CLONE_AUTH_REQUIRED".into())};
        let auth=AuthMaterial::Password(Zeroizing::new(capability.secret.as_str().to_owned()));
        let cfg=settings.config(ep.clone(),username.clone(),None);
        terminal_appearance=entry.terminal_appearance.clone();
        let opened=state.manager.clone_session(&entry.handle,cfg,auth).map_err(failure)?;
        live_clone_source=Some(Arc::downgrade(entry));live_password=Some(capability);opened
    }else if auto_saved_clone {
        let source_id=source_session.as_ref().ok_or("AUTO_CLONE_AUTH_REQUIRED")?;
        let entry=items.get(&id(source_id)?).ok_or("AUTO_CLONE_AUTH_REQUIRED")?;
        let journal=entry.journal.lock().map_err(|_|"journal unavailable")?;
        verify_lifecycle_source(&journal,window.label(),source_expected_lease.as_deref(),true)?;
        if entry.endpoint!=ep||entry.username!=username||entry.settings!=settings||entry.handle.profile_scope()!=profile_scope||profile_scope.is_none()||!matches!(entry.handle.state(),SessionState::Stage(Stage::Active)){return Err("AUTO_CLONE_AUTH_REQUIRED".into())}
        let binding=entry.saved_clone_binding.as_ref().ok_or("AUTO_CLONE_AUTH_REQUIRED")?.clone();
        let pin=state.trust.pinned_fingerprint(&ep).map_err(|_|"AUTO_CLONE_AUTH_REQUIRED")?;
        if pin.as_deref()!=Some(binding.pin.as_str()){return Err("AUTO_CLONE_AUTH_REQUIRED".into())}
        let cfg=settings.config(ep.clone(),username.clone(),None);
        terminal_appearance=entry.terminal_appearance.clone();
        // Native profile transaction stays held through the independent actor constructor.
        // The fresh SSH handshake still compares the server's actual key; no trust-once token.
        let opened=profiles::credentials::with_auto_clone_bound(&profile_store,saved_profile_id.as_deref(),&ep,&username,(binding.reference,binding.revision),|material,_,_|state.manager.clone_session(&entry.handle,cfg,material).map_err(failure)).map_err(|_|"AUTO_CLONE_AUTH_REQUIRED")?;
        saved_clone_binding=Some(binding);opened
    }else{
    let auth=if let Some(material)=interactive_material{material}else if let Some(material)=key_material{material}else if use_saved_credential{{let (material,reference,revision)=profiles::credentials::resolve_bound(&profile_store,saved_profile_id.as_deref(),&ep,&username,None)?;if once.is_none(){if let Ok(Some(pin))=state.trust.pinned_fingerprint(&ep){saved_clone_binding=Some(SavedCloneBinding{reference,revision,pin});}}material}}else if use_credential_provider{
        // Development checkpoint: only the synthetic fixture value may enter OS vault.
        if !fixture_active()||username!="fixture-user"||passwd.as_str()!="g03-synthetic-only"{return Err("credential provider allows synthetic fixture only".into())}
        #[cfg(windows)]
        {
            use tac_ssh_core::credentials::{WindowsCredentialVault,CredentialError};
            let vault=WindowsCredentialVault::new().map_err(|_|"Windows credential provider unavailable")?;
            let reference=match vault.save(passwd){
                Ok(r)=>r,
                Err(CredentialError::CleanupUnconfirmed(r))=>{vault.delete(&r).map_err(|_|"synthetic credential cleanup unconfirmed")?;return Err("synthetic credential save could not be verified".into())}
                Err(_)=>return Err("synthetic credential save failed".into())
            };
            let material=AuthMaterial::from_provider(&vault,&reference).map_err(failure);
            vault.delete(&reference).map_err(|_|"synthetic credential cleanup unconfirmed")?;
            material?
        }
        #[cfg(not(windows))]
        {return Err("credential provider unsupported on this platform checkpoint".into())}
    }else{
        // Trust-once is never replayed. Only a persisted exact pin can qualify.
        // No use is possible until this exact authentication has reached Active.
        if once.is_none()&&!passwd.is_empty()&&passwd.len()<=4096{
            if let Ok(Some(pin))=state.trust.pinned_fingerprint(&ep){
                live_password=Some(LivePassword{secret:Zeroizing::new(passwd.as_str().to_owned()),pin,expires:std::time::Instant::now()+LIVE_PASSWORD_TTL});
            }
        }
        AuthMaterial::Password(passwd)
    };
    let cfg=settings.config(ep.clone(),username.clone(),once);
    match intent.as_deref(){
        None|Some("primary")=>{if source_session.is_some()||source_expected_lease.is_some(){return Err("invalid primary session source".into())}state.manager.open_with_profile_scope(cfg,auth,policy,profile_scope)},
        Some("clone")|Some("reconnect")=>{
            let source_id=source_session.as_ref().ok_or("explicit lifecycle source required")?;
            let entry=items.get(&id(source_id)?).ok_or("unknown lifecycle source")?;
            let journal=entry.journal.lock().map_err(|_|"journal unavailable")?;verify_lifecycle_source(&journal,window.label(),source_expected_lease.as_deref(),intent.as_deref()==Some("clone"))?;
            if entry.endpoint!=ep||entry.username!=username||entry.settings!=settings||entry.handle.profile_scope()!=profile_scope{return Err("lifecycle requires original SSH settings".into())}
            terminal_appearance=entry.terminal_appearance.clone();if intent.as_deref()==Some("clone"){state.manager.clone_session(&entry.handle,cfg,auth)}else{state.manager.reconnect(&entry.handle,cfg,auth)}
        }
        _=>return Err("invalid session intent".into())
    }.map_err(failure)?

    };
    let normalized_host=ep.host().to_owned();let normalized_user=username.clone();
    match result {
        OpenResult::Existing(h) => {
            let origin=origin_name(&h);
            if !items.contains_key(&h.id()) { admin.mark_registry_uncertain();return Err("existing session has no UI owner".into()) }
            Ok(Opened{id:h.id().to_string(),host:normalized_host,port,username:normalized_user,existing:true,provider_used:use_credential_provider||use_saved_credential,origin,terminal_appearance:items.get(&h.id()).ok_or("existing UI owner missing")?.terminal_appearance.clone()})
        }
        OpenResult::New(h) => {
            let origin=origin_name(&h);
            let key=h.id();
            let output=h.take_output().ok_or_else(||{admin.mark_registry_uncertain();"output already owned".to_string()})?;
            let recent_handle=h.clone();
            let entry=Arc::new(Entry{handle:h,live_password:Mutex::new(live_password),saved_clone_binding,endpoint:ep,username,settings,keyboard:Mutex::new(keyboard),output:AsyncMutex::new(output),once:Mutex::new(None),journal:Mutex::new(Journal::default()),child_test:std::sync::atomic::AtomicU8::new(0),child_lock_test:std::sync::atomic::AtomicBool::new(false),font_size:std::sync::atomic::AtomicU8::new(terminal_appearance.font_size),terminal_appearance:terminal_appearance.clone()});
            watch_live_password(&entry,live_clone_source);
            items.insert(key,entry);
            profiles::recent::observe_new(window.app_handle().clone(),&recent_handle,recent_binding);
            Ok(Opened{id:key.to_string(),host:normalized_host,port,username:normalized_user,existing:false,provider_used:use_credential_provider||use_saved_credential,origin,terminal_appearance})
        }
    }
}
fn clear_live_password(entry:&Entry){if let Ok(mut slot)=entry.live_password.lock(){slot.take();}}
fn watch_live_password(entry:&Arc<Entry>,clone_source:Option<std::sync::Weak<Entry>>){
    let expiry=entry.live_password.lock().ok().and_then(|slot|slot.as_ref().map(|c|c.expires));
    let Some(expiry)=expiry else{return};
    let weak=Arc::downgrade(entry);let mut states=entry.handle.states();
    // Event-driven, one fixed timeout; no polling or strong reference to Entry.
    tauri::async_runtime::spawn(async move{
        let timeout=tokio::time::sleep_until(tokio::time::Instant::from_std(expiry));
        tokio::pin!(timeout);
        loop{
            if !matches!(&*states.borrow(),SessionState::Stage(_)){break}
            tokio::select!{_=&mut timeout=>break,changed=states.changed()=>{if changed.is_err(){break}}}
        }
        // A rejected reauthentication invalidates only the exact originating live entry;
        // no retry is launched and host-key failures never turn into credential prompts.
        if matches!(&*states.borrow(),SessionState::Failed(Failure::Authentication)){
            if let Some(source)=clone_source.and_then(|source|source.upgrade()){clear_live_password(&source)}
        }
        if let Some(entry)=weak.upgrade(){clear_live_password(&entry)}
    });
}
#[cfg(test)]
#[test]
fn live_password_fixed_expiry_and_pin(){
    let now=std::time::Instant::now();
    let c=LivePassword{secret:Zeroizing::new("synthetic".into()),pin:"pin-a".into(),expires:now+Duration::from_secs(1)};
    assert!(c.copy_if_current("pin-b",now).is_none());
    assert!(c.copy_if_current("pin-a",c.expires).is_none());
    let d=c.copy_if_current("pin-a",now).unwrap();assert_eq!(d.expires,c.expires);
    assert_eq!(d.secret.as_str(),"synthetic");
}
fn verify_lifecycle_source(j:&Journal,label:&str,expected:Option<&str>,clone:bool)->Result<(),String>{
 if !j.owns(label)||(clone&&j.closing())||expected.is_some_and(|v|id(v).ok()!=Some(j.lease_epoch())){return Err("lifecycle source owner changed".into())}Ok(())
}
#[cfg(test)]
#[test]fn lifecycle_clone_source_lease_fence(){
 let mut j=Journal::default();let original=j.lease_epoch().to_string();
 assert!(verify_lifecycle_source(&j,"main",Some(&original),true).is_ok());
 assert!(verify_lifecycle_source(&j,"main",Some("invalid"),true).is_err());
 j.detach("tac-child-test".into(),"fixture".into()).unwrap();
 assert!(verify_lifecycle_source(&j,"main",Some(&original),true).is_err());
 assert!(j.reattach("tac-child-test"));assert!(verify_lifecycle_source(&j,"main",Some(&original),true).is_err());
 let current=j.lease_epoch().to_string();assert!(verify_lifecycle_source(&j,"main",Some(&current),true).is_ok());
 j.begin_close("main",Some(j.lease_epoch())).unwrap();assert!(verify_lifecycle_source(&j,"main",Some(&current),true).is_err());
 assert!(verify_lifecycle_source(&j,"main",None,false).is_ok()); // legacy manual reconnect preserved
}
#[cfg(test)]
#[test] fn saved_clone_pinned_host_exact_identity(){
    use tac_ssh_core::trust::TrustDecision;
    use russh::keys::{PrivateKey,Algorithm};
    let trust=TrustStore::open(":memory:").unwrap();let ep=Endpoint::new("127.0.0.1",2222).unwrap();let sibling=Endpoint::new("127.0.0.1",2223).unwrap();
    assert!(trust.pinned_fingerprint(&ep).unwrap().is_none());
    let key=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519).unwrap();
    let TrustDecision::Unknown(ch)=trust.inspect(&ep,key.public_key()).unwrap() else{panic!("fresh pin required")};
    assert!(trust.pinned_fingerprint(&ep).unwrap().is_none());trust.approve(&ch).unwrap();
    assert_eq!(trust.pinned_fingerprint(&ep).unwrap().as_deref(),Some(ch.fingerprint.as_str()));assert!(trust.pinned_fingerprint(&sibling).unwrap().is_none());
    let changed=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519).unwrap();assert!(matches!(trust.inspect(&ep,changed.public_key()).unwrap(),TrustDecision::Changed{..}));assert_eq!(trust.pinned_fingerprint(&ep).unwrap().as_deref(),Some(ch.fingerprint.as_str()));
}
fn origin_name(h:&SessionHandle)->&'static str {match h.origin(){SessionOrigin::Primary=>"primary",SessionOrigin::Clone{..}=>"clone",SessionOrigin::Reconnect{..}=>"reconnect"}}
fn recording(e:&Entry)->bool{e.handle.log_mode()==LogMode::Recording}
fn lease(e:&Entry,label:&str)->Result<(),String>{
    if e.journal.lock().map_err(|_|"journal unavailable")?.owns(label){Ok(())}else{Err("wrong session owner".into())}
}
#[tauri::command]
async fn poll_ssh(window:WebviewWindow,state:State<'_,AppState>,appearance:State<'_,appearance::AppearanceStore>,session_id:String,ack:Option<u64>)->Result<Poll,String>{
    let e=get(&state,&session_id)?;
    let label=window.label();
    if matches!(e.handle.state(),SessionState::Stage(Stage::Active))||terminal_state(&e.handle.state()){
        if let Ok(mut key)=e.keyboard.lock(){key.take();}
    }
    let idle=|owned,blocked,eof|Poll{state:view(e.handle.state()),sequence:None,bytes:vec![],eof,owned,blocked,recording:recording(&e),font_size:e.font_size.load(std::sync::atomic::Ordering::Relaxed),appearance_revision:appearance.revision()};
    {
        let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;
        j.acknowledge(label,ack)?;
        if !j.owns(label){return Ok(idle(false,false,false))}
        if let Some(r)=j.record_for(label)?{return Ok(Poll{state:view(e.handle.state()),sequence:Some(r.seq),bytes:r.bytes,eof:false,owned:true,blocked:false,recording:recording(&e),font_size:e.font_size.load(std::sync::atomic::Ordering::Relaxed),appearance_revision:appearance.revision()})}
        if !j.can_receive(){return Ok(idle(true,true,false))}
    }
    let Ok(mut rx)=e.output.try_lock() else {return Ok(idle(true,false,false))};
    let (chunk,eof)=match tokio::time::timeout(Duration::from_millis(220),rx.recv()).await {
        Ok(Some(c))=>(Some(c),false),Ok(None)=>(None,true),Err(_)=>(None,false)
    };
    let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;
    if let Some(c)=chunk{j.push(c.bytes.to_vec())?;}
    if !j.owns(label){return Ok(idle(false,false,false))}
    if let Some(r)=j.record_for(label)?{return Ok(Poll{state:view(e.handle.state()),sequence:Some(r.seq),bytes:r.bytes,eof:false,owned:true,blocked:false,recording:recording(&e),font_size:e.font_size.load(std::sync::atomic::Ordering::Relaxed),appearance_revision:appearance.revision()})}
    Ok(idle(true,false,eof))
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct DiagnosticView {host:String,port:u16,kex:String,host_key:String,client_cipher:String,server_cipher:String,client_mac:String,server_mac:String,strict_kex:bool,setup_ms:u64,kex_count:u64,auth_banner:Option<String>}
#[tauri::command]
fn diagnostics_ssh(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<Vec<DiagnosticView>,String>{
    let e=get(&state,&session_id)?;lease(&e,window.label())?;
    Ok(e.handle.diagnostics().map_err(failure)?.into_iter().take(8).map(|d|DiagnosticView{
        host:d.endpoint.host().into(),port:d.endpoint.port(),kex:d.algorithms.kex,host_key:d.algorithms.host_key,
        client_cipher:d.algorithms.client_cipher,server_cipher:d.algorithms.server_cipher,client_mac:d.algorithms.client_mac,
        server_mac:d.algorithms.server_mac,strict_kex:d.algorithms.strict_kex,setup_ms:d.initial_setup_elapsed.as_millis().min(u64::MAX as u128) as u64,
        kex_count:d.kex_count,auth_banner:d.auth_banner}).collect())
}
#[tauri::command]
fn credential_provider_supported(window:WebviewWindow)->Result<bool,String>{
    source(&window)?;Ok(cfg!(windows)&&fixture_active())
}
#[tauri::command]
async fn set_log_ssh(window:WebviewWindow,state:State<'_,AppState>,session_id:String,recording_mode:bool)->Result<bool,String>{
    let e=get(&state,&session_id)?;lease(&e,window.label())?;
    e.handle.set_log_mode(if recording_mode{LogMode::Recording}else{LogMode::Paused}).await.map_err(failure)?;
    Ok(recording(&e))
}
#[tauri::command]
fn selftest_log_probe(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<bool,String>{
    if selftest_port(window).is_none(){return Err("not in selftest".into())}
    let e=get(&state,&session_id)?;if !terminal_state(&e.handle.state()){return Err("close fixture session before probe".into())}
    let path=e.handle.log_path();if std::fs::metadata(path).map_err(|_|"fixture log metadata")?.len()>1024*1024{return Err("fixture log too large".into())}
    let data=std::fs::read(path).map_err(|_|"fixture log read failed")?;
    let contains=|x:&[u8]|data.windows(x.len()).any(|w|w==x);
    let recent=e.handle.recent_recording().ok_or("fixture tail unavailable")?;
    let suffix=&data[data.len().saturating_sub(64*1024)..];
    Ok(contains(b"G03-UI-echo")&&contains(b"G03-LOG-RESUMED")&&!contains(b"G03-LOG-PAUSED")&&contains(b"[REDACTED]")&&!contains(b"g03-synthetic-only")&&recent.total_bytes==data.len() as u64&&recent.bytes==suffix)
}
#[tauri::command]
async fn detach_ssh(window:WebviewWindow,app:tauri::AppHandle,state:State<'_,AppState>,session_id:String,title:String,expected_lease:String)->Result<String,String>{
    source(&window)?;
    let expected=Uuid::parse_str(&expected_lease).map_err(|_|"invalid detach lease")?;
    if title.len()>320{return Err("invalid window title".into())}
    let key=id(&session_id)?;let label=format!("tac-child-{}",Uuid::new_v4());
    let e={let items=state.items.lock().map_err(|_|"session registry unavailable")?;let e=items.get(&key).cloned().ok_or("unknown session")?;
        {let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;
        if !j.owns("main")||j.lease_epoch()!=expected||!matches!(e.handle.state(),SessionState::Stage(Stage::Active))||j.closing(){return Err("detach target changed or not owned by main".into())}
        j.detach(label.clone(),title.clone())?;clear_live_password(&e);e.child_test.store(0,std::sync::atomic::Ordering::SeqCst);e.child_lock_test.store(false,std::sync::atomic::Ordering::SeqCst);}
        e};
    let built=WebviewWindowBuilder::new(&app,label.clone(),WebviewUrl::App("index.html".into()))
        .title(format!("TAC - {}",title)).inner_size(900.0,620.0).min_inner_size(420.0,280.0).resizable(true).build();
    match built {
        Ok(child)=>{
            let e=e.clone();let own_label=label.clone();
            child.on_window_event(move |event|{if matches!(event,WindowEvent::Destroyed){if let Ok(mut j)=e.journal.lock(){j.reattach(&own_label);}}});
            Ok(label)
        }
        Err(_)=>{if let Ok(mut j)=e.journal.lock(){j.reattach(&label);}Err("unable to create native child window".into())}
    }
}
#[tauri::command]
fn child_info(window:WebviewWindow,state:State<'_,AppState>)->Result<ChildInfo,String>{
    if window.label()=="main"{return Err("not a detached window".into())}
    let items=state.items.lock().map_err(|_|"registry unavailable")?;
    for (id,e) in items.iter(){
        let j=e.journal.lock().map_err(|_|"journal unavailable")?;
        if j.owner()==Some(window.label()){return Ok(ChildInfo{id:id.to_string(),title:j.title().to_owned(),term:e.settings.term.clone(),state:view(e.handle.state()),test:fixture_active(),font_size:e.font_size.load(std::sync::atomic::Ordering::Relaxed),terminal_appearance:e.terminal_appearance.clone()})}
    }
    Err("wrong child owner".into())
}
#[derive(Clone,Copy,Serialize)]
struct ChildLockView {supported:bool,locked:bool,verified:bool,probe:Option<bool>}
#[cfg(all(windows,target_pointer_width="64"))]
#[derive(Clone,Copy)]
enum ChildLockAction {Status,Lock,Unlock,Probe}
#[cfg(all(windows,target_pointer_width="64"))]
fn child_lock_lease(state:&AppState,label:&str,id:Uuid)->Result<Uuid,String>{
    if label=="main"{return Err("not a detached child".into())}
    let items=state.items.lock().map_err(|_|"session registry unavailable")?;
    let e=items.get(&id).ok_or("detached session unavailable")?;
    let j=e.journal.lock().map_err(|_|"journal unavailable")?;
    if !j.owns(label){return Err("wrong child owner".into())}Ok(j.lease_epoch())
}
#[cfg(all(windows,target_pointer_width="64"))]
async fn child_lock_action(window:WebviewWindow,state:State<'_,AppState>,action:ChildLockAction)->Result<ChildLockView,String>{
    let info=child_info(window.clone(),state.clone())?;let id=id(&info.id)?;
    let label=window.label().to_owned();let expected=child_lock_lease(&state,&label,id)?;
    let app=window.app_handle().clone();let work=window.clone();
    let (tx,rx)=tokio::sync::oneshot::channel();
    let gate=Arc::new(std::sync::atomic::AtomicU8::new(0));let gui_gate=gate.clone();
    use std::sync::atomic::Ordering::SeqCst;
    window.run_on_main_thread(move||{
        if gui_gate.compare_exchange(0,1,SeqCst,SeqCst).is_err(){return}
        let result=(||->Result<ChildLockView,String>{
            let state=app.state::<AppState>();
            if child_lock_lease(&state,&label,id)?!=expected||work.label()!=label{return Err("child lock lease changed".into())}
            // Handle obtained solely from the exact current child, not renderer input.
            // Win32 helper itself validates same process + owning GUI thread + top-level.
            let current=app.get_webview_window(&label).ok_or("exact child no longer registered")?;
            let raw=current.hwnd().map_err(|_|"child native handle unavailable")?.0 as isize;
            if work.hwnd().map_err(|_|"child handle changed")?.0 as isize!=raw{return Err("child native handle changed".into())}
            let token=tac_native_window_lock::token_for_lease(*expected.as_bytes());
            let (s,probe)=match action{
                ChildLockAction::Status=>(tac_native_window_lock::status(raw,token).map_err(str::to_owned)?,None),
                ChildLockAction::Lock=>(tac_native_window_lock::lock(raw,token).map_err(str::to_owned)?,None),
                ChildLockAction::Unlock=>(tac_native_window_lock::unlock(raw,token).map_err(str::to_owned)?,None),
                ChildLockAction::Probe=>{let pass=tac_native_window_lock::probe_locked_messages(raw,token).map_err(str::to_owned)?;(tac_native_window_lock::status(raw,token).map_err(str::to_owned)?,Some(pass))}
            };
            if child_lock_lease(&state,&label,id)?!=expected||app.get_webview_window(&label).and_then(|w|w.hwnd().ok()).is_none_or(|h|h.0 as isize!=raw){return Err("child lock lease or handle changed".into())}
            Ok(ChildLockView{supported:true,locked:s.installed,verified:!s.installed||s.frame_fixed,probe})
        })();
        gui_gate.store(2,SeqCst);let _=tx.send(result);
    }).map_err(|_|"child GUI dispatch failed")?;
    match tokio::time::timeout(Duration::from_secs(3),rx).await{
        Ok(Ok(result))=>result,
        _=>{if gate.compare_exchange(0,3,SeqCst,SeqCst).is_ok(){Err("child lock request cancelled before dispatch".into())}else{Err("child lock state needs verification".into())}}
    }
}
#[tauri::command]
async fn child_lock_status(window:WebviewWindow,state:State<'_,AppState>)->Result<ChildLockView,String>{
    #[cfg(all(windows,target_pointer_width="64"))]{return child_lock_action(window,state,ChildLockAction::Status).await}
    #[cfg(not(all(windows,target_pointer_width="64")))]{child_info(window,state)?;Ok(ChildLockView{supported:false,locked:false,verified:false,probe:None})}
}
#[tauri::command]
async fn child_lock(window:WebviewWindow,state:State<'_,AppState>,locked:bool)->Result<ChildLockView,String>{
    #[cfg(all(windows,target_pointer_width="64"))]{return child_lock_action(window,state,if locked{ChildLockAction::Lock}else{ChildLockAction::Unlock}).await}
    #[cfg(not(all(windows,target_pointer_width="64")))]{let _=locked;child_info(window,state)?;Err("native child location lock unavailable on this platform".into())}
}
#[tauri::command]
async fn child_debug_locked_messages(window:WebviewWindow,state:State<'_,AppState>)->Result<bool,String>{
    if !fixture_active(){return Err("not in selftest".into())}
    #[cfg(all(windows,target_pointer_width="64"))]{let info=child_info(window.clone(),state.clone())?;let pass=child_lock_action(window,state.clone(),ChildLockAction::Probe).await?.probe.unwrap_or(false);if pass{get(&state,&info.id)?.child_lock_test.store(true,std::sync::atomic::Ordering::SeqCst)}return Ok(pass)}
    #[cfg(not(all(windows,target_pointer_width="64")))]{child_info(window,state)?;Err("child lock unavailable".into())}
}

#[tauri::command]
async fn child_debug_geometry(window:WebviewWindow,state:State<'_,AppState>)->Result<bool,String>{
    if !fixture_active(){return Err("not in selftest".into())}
    child_info(window.clone(),state)?;
    let prior=window.inner_size().map_err(|_|"child size")?;
    let position=window.outer_position().map_err(|_|"child position")?;
    let main=window.app_handle().get_webview_window("main").ok_or("main missing")?;
    let main_before=(main.inner_size().map_err(|_|"main size")?,main.outer_position().map_err(|_|"main position")?,main.is_always_on_top().map_err(|_|"main lock")?);
    window.set_size(tauri::PhysicalSize::new(prior.width+60,prior.height+40)).map_err(|_|"child resize")?;
    window.set_position(tauri::PhysicalPosition::new(position.x+18,position.y+18)).map_err(|_|"child move")?;
    tokio::time::sleep(Duration::from_millis(200)).await;
    let sized=window.inner_size().map_err(|_|"child size")?;
    let moved=window.outer_position().map_err(|_|"child position")?;
    Ok(sized.width!=prior.width&&sized.height!=prior.height&&moved!=position&&main_before==(main.inner_size().map_err(|_|"main size")?,main.outer_position().map_err(|_|"main position")?,main.is_always_on_top().map_err(|_|"main lock")?))
}
#[tauri::command]
fn child_debug_report(window:WebviewWindow,state:State<'_,AppState>,success:bool)->Result<(),String>{
    if !fixture_active(){return Err("not in selftest".into())}
    let info=child_info(window.clone(),state.clone())?;
    let e=get(&state,&info.id)?;let code=if !success{2}else if e.child_lock_test.load(std::sync::atomic::Ordering::SeqCst){3}else{1};e.child_test.store(code,std::sync::atomic::Ordering::SeqCst);Ok(())
}
#[tauri::command]
fn child_debug_lock_expected(window:WebviewWindow)->Result<bool,String>{if selftest_port(window).is_none(){return Err("not in selftest".into())}Ok(cfg!(all(windows,target_pointer_width="64")))}
#[tauri::command]
fn child_debug_status(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<u8,String>{
    if selftest_port(window).is_none(){return Err("not in selftest".into())}Ok(get(&state,&session_id)?.child_test.load(std::sync::atomic::Ordering::SeqCst))
}
#[tauri::command]
fn child_return(window:WebviewWindow,state:State<'_,AppState>)->Result<(),String>{
    child_info(window.clone(),state)?;
    window.close().map_err(|_|"unable to close child".into())
}
#[tauri::command]
fn input_ssh(window:WebviewWindow,state:State<'_,AppState>,session_id:String,bytes:Vec<u8>)->Result<(),String>{
    let e=get(&state,&session_id)?;
    let j=e.journal.lock().map_err(|_|"journal unavailable")?;if !j.owns(window.label()){return Err("wrong session owner".into())}if j.closing(){return Err("session closing".into())}e.handle.input(bytes).map_err(failure)
}
#[tauri::command]
fn resize_ssh(window:WebviewWindow,state:State<'_,AppState>,session_id:String,cols:u32,rows:u32)->Result<(),String>{
    let e=get(&state,&session_id)?;
    let j=e.journal.lock().map_err(|_|"journal unavailable")?;if !j.owns(window.label()){return Err("wrong session owner".into())}e.handle.resize(cols,rows).map_err(failure)
}
#[tauri::command]
fn cancel_ssh(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<(),String>{
    let key=id(&session_id)?;let items=state.items.lock().map_err(|_|"session registry unavailable")?;let e=items.get(&key).cloned().ok_or("unknown session")?;
    let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;j.begin_close(window.label(),None)?;clear_live_password(&e);e.handle.disconnect();drop(j);drop(items);if let Ok(mut k)=e.keyboard.lock(){k.take();}Ok(())
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct BulkSshSnapshot {id:String,lease_epoch:String,kind:&'static str,approval_id:Option<String>,owned:bool,closing:bool}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
struct BulkSshExpected {id:String,lease_epoch:String,kind:String,approval_id:Option<String>,closing:bool}
fn bulk_ssh_view(id:&str,e:&Entry,j:&journal::Journal)->BulkSshSnapshot{
    let v=view(e.handle.state());
    BulkSshSnapshot{id:id.into(),lease_epoch:j.lease_epoch().to_string(),kind:v.kind,approval_id:v.challenge.map(|c|c.approval_id),owned:j.owns("main"),closing:j.closing()}
}
fn check_bulk_ssh(expected:&BulkSshExpected,e:&Entry,j:&journal::Journal)->Result<Uuid,String>{
    let current=bulk_ssh_view(&expected.id,e,j);
    let epoch=Uuid::parse_str(&expected.lease_epoch).map_err(|_|"invalid close lease")?;
    if !current.owned||current.lease_epoch!=expected.lease_epoch||j.lease_epoch()!=epoch||current.kind!=expected.kind||current.approval_id!=expected.approval_id||current.closing!=expected.closing{return Err("close target changed; review again".into())}
    Ok(epoch)
}
#[tauri::command]
fn bulk_ssh_snapshot(window:WebviewWindow,state:State<'_,AppState>,session_ids:Vec<String>)->Result<Vec<BulkSshSnapshot>,String>{
    source(&window)?;if session_ids.len()>128{return Err("close review limit".into())}
    let items=state.items.lock().map_err(|_|"session registry unavailable")?;
    let mut seen=std::collections::HashSet::new();
    let mut result=Vec::with_capacity(session_ids.len());
    for session_id in session_ids{
        let key=id(&session_id)?;if !seen.insert(key){return Err("duplicate close target".into())}
        let e=items.get(&key).ok_or("close target no longer exists")?;
        let j=e.journal.lock().map_err(|_|"journal unavailable")?;
        result.push(bulk_ssh_view(&session_id,e,&j))
    }
    Ok(result)
}
#[tauri::command]
fn bulk_ssh_end(window:WebviewWindow,state:State<'_,AppState>,expected:BulkSshExpected)->Result<(),String>{
    source(&window)?;let key=id(&expected.id)?;
    let items=state.items.lock().map_err(|_|"session registry unavailable")?;
    let e=items.get(&key).cloned().ok_or("close target no longer exists")?;
    let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;
    let epoch=check_bulk_ssh(&expected,&e,&j)?;
    if j.closing()||terminal_state(&e.handle.state()){return Err("close target is not an open connection".into())}
    j.begin_close("main",Some(epoch))?;
    clear_live_password(&e);e.handle.disconnect(); // synchronous cancellation token; lock + registry identity retained
    drop(j);drop(items);
    if let Ok(mut k)=e.keyboard.lock(){k.take();}
    Ok(())
}
#[tauri::command]
fn bulk_ssh_forget(window:WebviewWindow,state:State<'_,AppState>,admin:State<'_,KnownHostsAdmin>,expected:BulkSshExpected)->Result<(),String>{
    source(&window)?;let _trust_guard=admin.session_guard()?;let key=id(&expected.id)?;
    let mut items=state.items.lock().map_err(|_|"session registry unavailable")?;
    let e=items.get(&key).cloned().ok_or("close target no longer exists")?;
    let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;
    let epoch=check_bulk_ssh(&expected,&e,&j)?;
    if !matches!(expected.kind.as_str(),"closed"|"failed")||!terminal_state(&e.handle.state()){return Err("connection close or trust resolution not acknowledged".into())}
    j.begin_close("main",Some(epoch))?;
    e.handle.discard_recent_recording();items.remove(&key); // same exact Arc under registry/journal guards
    Ok(())
}

#[tauri::command]
fn forget_ssh(window:WebviewWindow,state:State<'_,AppState>,admin:State<'_,KnownHostsAdmin>,session_id:String)->Result<(),String>{
    source(&window)?;let _trust_guard=admin.session_guard()?;
    let key=id(&session_id)?;
    let mut items=state.items.lock().map_err(|_|"session registry unavailable".to_string())?;
    let e=items.get(&key).cloned().ok_or_else(||"unknown session".to_string())?;
    let mut j=e.journal.lock().map_err(|_|"journal unavailable")?;if !j.owns(window.label()){return Err("wrong session owner".into())}
    if !terminal_state(&e.handle.state()) { return Err("연결을 종료한 후 탭을 닫아 주세요.".into()) }
    j.begin_close(window.label(),None)?;e.handle.discard_recent_recording();
    items.remove(&key);Ok(())
}
#[tauri::command]
fn trust_ssh(window:WebviewWindow,state:State<'_,AppState>,admin:State<'_,KnownHostsAdmin>,session_id:String,approval_id:String,decision:String)->Result<(),String>{
    source(&window)?;let _trust_guard=admin.session_guard()?;
    let e=get(&state,&session_id)?;
    let SessionState::HostKeyApprovalRequired(ch)=e.handle.state() else { return Err("현재 승인할 호스트 키가 없습니다.".into()) };
    if ch.approval_id != id(&approval_id)? { return Err("호스트 키 승인 정보가 변경되었습니다.".into()) }
    let mut once=e.once.lock().map_err(|_|"trust state unavailable".to_string())?;
    match decision.as_str() {
        "persist"=>{state.trust.approve(&ch).map_err(|e|e.to_string())?;*once=None;}
        "reject"=>{state.trust.reject(&ch).map_err(|e|e.to_string())?;*once=None;}
        "once"=>{*once=Some(ch);}
        _=>return Err("invalid trust decision".into())
    };
    Ok(())
}

#[tauri::command]
fn ordinary_probe_port(window:WebviewWindow)->Option<u16>{
    if source(&window).is_err(){return None}
    ordinary_probe_port_value()
}
#[tauri::command]
fn ordinary_probe_sftp_port(window:WebviewWindow)->Option<u16>{
    if ordinary_probe_port(window).is_none(){return None}
    connection_boundary::valid_port_env("TAC_G03_ORDINARY_PROBE_SFTP_PORT")
}
#[tauri::command]
fn ordinary_probe_delayed_finish(window:WebviewWindow)->Result<bool,String>{
    if ordinary_probe_port(window).is_none(){return Err("ordinary probe unavailable".into())}
    Ok(cfg!(all(windows,feature="private-log-ordinary-probe")))
}
#[tauri::command]
fn ordinary_probe_log_capability(window:WebviewWindow)->Result<bool,String>{
    if ordinary_probe_port(window).is_none(){return Err("ordinary probe unavailable".into())}
    Ok(cfg!(all(windows,any(feature="secure-log-native",feature="private-log-ordinary-probe"))))
}
#[tauri::command]
fn ordinary_probe_phase(window:WebviewWindow)->Result<String,String>{
    if ordinary_probe_port(window).is_none(){return Err("ordinary probe unavailable".into())}
    Ok(match std::env::var("TAC_G03_ORDINARY_PROBE_PHASE").as_deref(){Ok("verify")=>"verify",Ok("credential-cleanup")=>"credential-cleanup",_=>"write"}.into())
}
#[tauri::command]
fn ordinary_probe_rotated_public(window:WebviewWindow)->Result<String,String>{
    if ordinary_probe_port(window).is_none(){return Err("ordinary probe unavailable".into())}
    let path=std::path::PathBuf::from(std::env::var_os("TAC_G03_ORDINARY_PROBE_EVIDENCE").ok_or("probe evidence missing")?);
    let path=path.parent().ok_or("probe parent missing")?.join("rotate-host-key.public");
    let meta=std::fs::symlink_metadata(&path).map_err(|_|"synthetic public fixture unavailable")?;
    if !meta.is_file()||meta.file_type().is_symlink()||meta.len()>1024{return Err("invalid synthetic public fixture".into())}
    let public=std::fs::read_to_string(path).map_err(|_|"synthetic public fixture unavailable")?;
    if public.len()>1024||!public.starts_with("ssh-ed25519 ")||public.contains(['\n','\r']){return Err("invalid synthetic public fixture".into())}
    Ok(public)
}
#[tauri::command]
fn ordinary_probe_rotate(window:WebviewWindow)->Result<(),String>{
    if ordinary_probe_port(window).is_none(){return Err("ordinary probe unavailable".into())}
    use std::io::Write;
    let path=std::path::PathBuf::from(std::env::var_os("TAC_G03_ORDINARY_PROBE_EVIDENCE").ok_or("probe evidence missing")?);
    let parent=path.parent().ok_or("probe evidence parent missing")?;
    let mut f=std::fs::OpenOptions::new().write(true).create_new(true).open(parent.join("rotate-host-key.request")).map_err(|_|"probe rotation request failed")?;
    f.write_all(b"synthetic host rotation").map_err(|_|"probe rotation write failed".to_string())
}
#[tauri::command]
fn ordinary_probe_result(window:WebviewWindow,app:tauri::AppHandle,success:bool,details:String)->Result<(),String>{
    if ordinary_probe_port(window).is_none(){return Err("ordinary probe unavailable".into())}
    let path=std::env::var_os("TAC_G03_ORDINARY_PROBE_EVIDENCE").ok_or("probe evidence missing")?;
    #[cfg(all(windows,feature="private-log-ordinary-probe"))]
    let (success,details)=if success{match app.state::<Arc<private_log_probe::Factory>>().receipt(std::env::var("TAC_G03_ORDINARY_PROBE_PHASE").as_deref()==Ok("verify")){Ok(r)=>(true,format!("{details} | {r}")),Err(_)=>(false,format!("{details} | private log receipt incomplete"))}}else{(success,details)};
#[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]
    let (success,details)=if success{
      let id=Uuid::parse_str(&std::env::var("TAC_G03_ORDINARY_PROBE_RUN_ID").map_err(|_|"probe run unavailable")?).map_err(|_|"probe run invalid")?;
      let root=std::env::temp_dir().join(format!("tac-g03-known-hosts-probe-{id}"));
      if root.join("logs").exists(){(false,"unexpected plain log fallback".into())}
      else{match app.state::<Arc<secure_log::Factory>>().receipt(std::env::var("TAC_G03_ORDINARY_PROBE_PHASE").as_deref()==Ok("verify")){Ok(r)=>(true,format!("{details} | {r} | no plain fallback directory")),Err(_)=>(false,format!("{details} | default secure log receipt incomplete"))}}
    }else{(success,details)};
#[cfg(not(all(windows,any(feature="secure-log-native",feature="private-log-ordinary-probe"))))]
    let (success,details)=if success{
      let id=Uuid::parse_str(&std::env::var("TAC_G03_ORDINARY_PROBE_RUN_ID").map_err(|_|"probe run unavailable")?).map_err(|_|"probe run invalid")?;
      let root=std::env::temp_dir().join(format!("tac-g03-known-hosts-probe-{id}"));
      if root.join("logs").exists(){(false,"unexpected plain log fallback".into())}else{(true,format!("{details} | no plain fallback directory"))}
    }else{(success,details)};
    let (success,details)=if details.len()>8192{(false,"probe evidence exceeded bound".into())}else{(success,details)};
    std::fs::write(path,format!("{}\n{}",if success{"G03 ORDINARY SSH PROBE PASS"}else{"G03 ORDINARY SSH PROBE FAIL"},details)).map_err(|_|"probe evidence write failed")?;
    app.exit(if success{0}else{1});Ok(())
}
#[tauri::command]
fn selftest_port(window:WebviewWindow)->Option<u16>{
    if source(&window).is_err(){return None}
    fixture_port("TAC_G03_SELFTEST_PORT")
}
#[tauri::command]
fn keyboard_auth_supported(window:WebviewWindow)->Result<bool,String>{
    source(&window)?;
    Ok(!FIXTURE_BUILD||selftest_second_port(window).is_some())
}
#[tauri::command]
fn keyboard_prompt(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<Option<PromptView>,String>{
    source(&window)?;let e=get(&state,&session_id)?;lease(&e,window.label())?;
    let mut k=e.keyboard.lock().map_err(|_|"authentication prompt unavailable")?;
    if !matches!(e.handle.state(),SessionState::Stage(Stage::Authenticating)){
        if terminal_state(&e.handle.state())||matches!(e.handle.state(),SessionState::Stage(Stage::Active)){k.take();}
        return Ok(None)
    }
    Ok(k.as_mut().and_then(KeyboardUi::poll))
}
#[tauri::command]
fn keyboard_answer(window:WebviewWindow,state:State<'_,AppState>,session_id:String,prompt_id:String,answers:Vec<String>)->Result<(),String>{
    let answers=answers.into_iter().map(Zeroizing::new).collect();
    source(&window)?;let e=get(&state,&session_id)?;lease(&e,window.label())?;
    if !matches!(e.handle.state(),SessionState::Stage(Stage::Authenticating)){return Err("authentication round closed".into())}
    let mut k=e.keyboard.lock().map_err(|_|"authentication prompt unavailable")?;
    k.as_mut().ok_or("no interactive authentication")?.answer(id(&prompt_id)?,answers)
}
#[tauri::command]
fn selftest_keyboard_log_probe(window:WebviewWindow,state:State<'_,AppState>,session_id:String,expect_redacted:bool)->Result<bool,String>{
    if selftest_port(window).is_none(){return Err("not synthetic interactive fixture".into())}
    let e=get(&state,&session_id)?;
    if !terminal_state(&e.handle.state()){return Err("fixture log still active".into())}
    let path=e.handle.log_path();let md=std::fs::metadata(path).map_err(|_|"fixture log unavailable")?;
    if md.len()>1024*1024{return Err("fixture log exceeds bound".into())}
    let bytes=std::fs::read(path).map_err(|_|"fixture log read failed")?;
    let marker=b"[REDACTED]";let redacted=bytes.windows(marker.len()).any(|w|w==marker);
    Ok(![b"fixture-interactive-secret".as_slice(),b"fixture-label".as_slice(),b"fixture-interactive-secret-long".as_slice()].iter().any(|m|bytes.windows(m.len()).any(|w|w==*m))&&(!expect_redacted||redacted))
}
#[tauri::command]
fn key_auth_supported(window:WebviewWindow)->Result<bool,String>{
    source(&window)?;
    Ok(!FIXTURE_BUILD||(selftest_port(window).is_some()&&std::env::var_os("TAC_G03_SELFTEST_KEY_FILE").is_some()))
}
#[tauri::command]
fn selftest_key_blob(window:WebviewWindow,wrong:bool)->Result<String,String>{
    if selftest_port(window).is_none(){return Err("not synthetic key fixture".into())}
    use std::io::Read;
    if wrong{
        let key=tac_ssh_core::generate_key(tac_ssh_core::KeyKind::Ed25519).map_err(|_|"fixture key generation failed")?;
        let pem=tac_ssh_core::export_encrypted_openssh(&key,Zeroizing::new("g03-synthetic-key-passphrase".into())).map_err(|_|"fixture key encryption failed")?;
        return Ok(pem.to_string())
    }
    // Exact runner-provided path only; no renderer file path. Check expected
    // generated test directory and exact synthetic leaf; no arbitrary read.
    let path=std::path::PathBuf::from(std::env::var_os("TAC_G03_SELFTEST_KEY_FILE").ok_or("fixture key missing")?);
    let evidence=std::path::PathBuf::from(std::env::var_os("TAC_G03_SELFTEST_EVIDENCE").ok_or("fixture evidence missing")?);
    if path.parent()!=evidence.parent()||path.file_name().and_then(|n|n.to_str())!=Some("client-fixture.enc"){return Err("invalid fixture key location".into())}
    let md=std::fs::symlink_metadata(&path).map_err(|_|"fixture key unavailable")?;
    if !md.is_file()||md.file_type().is_symlink()||md.len()>tac_ssh_core::auth::MAX_KEY_FILE as u64{return Err("invalid fixture key file".into())}
    #[cfg(windows)]{use std::os::windows::fs::MetadataExt;if md.file_attributes()&0x400!=0{return Err("invalid fixture key reparse point".into())}}
    let file=std::fs::File::open(path).map_err(|_|"fixture key unavailable")?;
    let mut blob=Zeroizing::new(String::new());
    file.take((tac_ssh_core::auth::MAX_KEY_FILE+1) as u64).read_to_string(&mut blob).map_err(|_|"fixture encrypted key read failed")?;
    if blob.len()>tac_ssh_core::auth::MAX_KEY_FILE{return Err("fixture key exceeds limit".into())}
    Ok(blob.to_string())
}
#[tauri::command]
fn selftest_key_log_probe(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<bool,String>{
    if selftest_port(window).is_none(){return Err("not synthetic key fixture".into())}
    let e=get(&state,&session_id)?;
    if !terminal_state(&e.handle.state()){return Err("fixture log still active".into())}
    let path=e.handle.log_path();let md=std::fs::metadata(path).map_err(|_|"fixture log unavailable")?;
    if md.len()>1024*1024{return Err("fixture log exceeds bound".into())}
    let bytes=std::fs::read(path).map_err(|_|"fixture log read failed")?;
    Ok(![b"g03-synthetic-key-passphrase".as_slice(),b"BEGIN OPENSSH PRIVATE KEY".as_slice()].iter().any(|m|bytes.windows(m.len()).any(|w|w==*m)))
}
#[tauri::command]
fn selftest_profile_stage(window:WebviewWindow,stage:String)->Result<bool,String>{
 if selftest_port(window).is_none(){return Err("not in selftest".into())}
 let Some(path)=std::env::var_os("TAC_G03_SELFTEST_PROFILE") else {return Ok(false)};
 if !matches!(stage.as_str(),"idle"|"ssh_two"|"child_native"|"ssh_sftp"|"ssh_sftp_serial"|"brand_dark"|"brand_light"){return Err("invalid profile stage".into())}
 std::fs::write(path,stage).map_err(|_|"profile marker write failed")?;Ok(true)
}
#[tauri::command]
fn selftest_sftp_second_port(window:WebviewWindow)->Option<u16>{
 if selftest_port(window).is_none(){return None}std::env::var("TAC_G03_SELFTEST_SFTP_SECOND_PORT").ok()?.parse::<u16>().ok().filter(|p|*p>0)
}
#[tauri::command]
fn selftest_sftp_port(window:WebviewWindow)->Option<u16>{
 if selftest_port(window).is_none(){return None}std::env::var("TAC_G03_SELFTEST_SFTP_PORT").ok()?.parse::<u16>().ok().filter(|p|*p>0)
}
#[tauri::command]
fn selftest_second_port(window:WebviewWindow)->Option<u16>{
    if selftest_port(window).is_none(){return None}
    std::env::var("TAC_G03_SELFTEST_SECOND_PORT").ok()?.parse::<u16>().ok().filter(|p|*p>0)
}
#[tauri::command]
fn selftest_result(window:WebviewWindow,app:tauri::AppHandle,success:bool,details:String)->Result<(),String>{
    if selftest_port(window).is_none(){return Err("not in selftest".into())}
    let path=std::env::var_os("TAC_G03_SELFTEST_EVIDENCE").ok_or_else(||"no selftest evidence".to_string())?;
    let (success,details)=if details.len()>32768{(false,"debug selftest evidence exceeded bounded 32768 bytes".into())}else{(success,details)}; std::fs::write(path,format!("{}\n{}",if success {"G03 REACT UI + IPC + XTERM + LOCAL SSH PASS"}else{"G03 REACT UI + IPC + XTERM + LOCAL SSH FAIL"},details)).map_err(|_|"evidence write failed".to_string())?;
    app.exit(if success {0}else{1});Ok(())
}
fn main(){
    tauri::Builder::default().setup(|app|{
        // Separate from all existing TAC/G01 projects. These development files are not
        // suitable for production credentials until product log ACL/retention review.
        if FIXTURE_BUILD&&!fixture_active(){return Err("fixture build requires explicit runner capability".into())}
        if ORDINARY_PROBE_BUILD&&ordinary_probe_port_value().is_none(){return Err("ordinary probe build requires explicit runner capability".into())}
        let dir=if ORDINARY_PROBE_BUILD{
            let run=Uuid::parse_str(&std::env::var("TAC_G03_ORDINARY_PROBE_RUN_ID")?).map_err(std::io::Error::other)?;
            std::env::temp_dir().join(format!("tac-g03-known-hosts-probe-{run}"))
        }else if fixture_active(){
            std::env::temp_dir().join(format!("tac-g03-test-{}",Uuid::new_v4()))
        }else{app.path().app_local_data_dir()?.join("ordinary-ssh-v014")};
        // Normal Windows path: verify OS KnownFolder provenance and native
        // directory components before opening existing app DBs. Never migrate
        // or read prior plain logs; new sessions use separate protected leaves.
        #[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]
        let secure_factory=if fixture_active(){std::fs::create_dir_all(&dir)?;None}else{
           let f=if ORDINARY_PROBE_BUILD{std::fs::create_dir_all(&dir)?;secure_log::Factory::generated(&dir)}
              else{secure_log::Factory::normal(&dir)};
           Some(Arc::new(f.map_err(|_|std::io::Error::other("보호된 세션 로그 경로를 준비할 수 없습니다. 기존 로그 및 데이터는 변경하지 않았습니다."))?))
        };
        #[cfg(not(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe"))))]
        std::fs::create_dir_all(&dir)?;
        app.manage(KnownHostsAdmin::new(&dir).map_err(std::io::Error::other)?);
        let trust=TrustStore::open(dir.join("known_hosts.sqlite"))?;
        #[cfg(all(windows,feature="private-log-ordinary-probe"))]
        let manager={let factory=Arc::new(private_log_probe::Factory::new(&dir)?);app.manage(factory.clone());SessionManager::with_log_factory(trust.clone(),factory)};
        #[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]
        let manager=if let Some(factory)=secure_factory{app.manage(factory.clone());SessionManager::with_log_factory(trust.clone(),factory)}
            else{SessionManager::new(trust.clone(),dir.join("logs"))?}; // explicitly synthetic fixture build only
        #[cfg(not(all(windows,any(feature="secure-log-native",feature="private-log-ordinary-probe"))))]
        let manager=if fixture_active(){SessionManager::new(trust.clone(),dir.join("logs"))?}
           else{SessionManager::with_log_factory(trust.clone(),Arc::new(DenyOrdinaryLog))};
        let sftp_root=dir.join("sftp-scoped-fixture-downloads");
        let scoped_state=if fixture_active(){
          let ports=["TAC_G03_SELFTEST_SFTP_PORT","TAC_G03_SELFTEST_SFTP_SECOND_PORT"].iter().map(|n|std::env::var(n).ok().and_then(|x|x.parse::<u16>().ok()).filter(|p|*p>0).ok_or_else(||std::io::Error::other("required isolated fixture port missing"))).collect::<Result<Vec<_>,_>>()?;
          std::fs::create_dir_all(&sftp_root)?;
          sftp_ipc::scoped::ScopedSftpState::new(trust.clone(),sftp_root,ports).map_err(std::io::Error::other)?
        }else{sftp_ipc::scoped::ScopedSftpState::ordinary(trust.clone())};
        app.manage(scoped_state);app.manage(serial_ipc::SerialState::default());
        // Test run ID is a UUID, not an arbitrary path. Two app instances can
        // reopen one generated synthetic metadata store to prove persistence.
        let profile_dir=if fixture_active(){
            if let Ok(run)=std::env::var("TAC_G03_PROFILE_TEST_RUN_ID"){
                let id=Uuid::parse_str(&run)?;let p=std::env::temp_dir().join(format!("tac-profile-test-{id}"));std::fs::create_dir_all(&p)?;p
            }else{dir.clone()}
        }else{dir.clone()};
        app.manage(profiles::ProfileStore::new(profile_dir.join("profiles.sqlite")).map_err(std::io::Error::other)?);app.manage(profiles::openssh_import::OpenSshImportState::default());app.manage(appearance::AppearanceStore::new(profile_dir.join("appearance.sqlite")).map_err(std::io::Error::other)?);app.manage(AppState{manager,trust,items:Mutex::new(HashMap::new()),key_import:Arc::new(tokio::sync::Semaphore::new(1))});
        Ok(())
    }).invoke_handler(tauri::generate_handler![profiles::workspaces::workspace_catalog,profiles::workspaces::workspace_apply,profiles::workspaces::workspace_preview,profiles::openssh_import::openssh_import_preview,profiles::openssh_import::openssh_import_commit,profiles::openssh_import::openssh_import_discard,profiles::snippets::snippet_catalog,profiles::snippets::snippet_read,profiles::snippets::snippet_apply,session_log_view::session_log_list,session_log_view::session_log_snapshot,session_log_view::historical_log_supported,session_log_view::application_history_probe_requested,session_log_view::historical_log_list,session_log_view::historical_log_snapshot,appearance::appearance_get,appearance::appearance_apply,known_hosts_admin::known_hosts_list,known_hosts_admin::known_hosts_prepare_delete,known_hosts_admin::known_hosts_delete,known_hosts_admin::known_hosts_preview,known_hosts_admin::known_hosts_import,known_hosts_admin::known_hosts_discard,open_ssh,poll_ssh,input_ssh,resize_ssh,terminal_font_step,cancel_ssh,forget_ssh,bulk_ssh_snapshot,bulk_ssh_end,bulk_ssh_forget,trust_ssh,diagnostics_ssh,fixture_mode,ui_compatibility_mode,credential_provider_supported,set_log_ssh,selftest_log_probe,detach_ssh,child_info,child_lock,child_lock_status,child_debug_locked_messages,child_return,child_debug_report,child_debug_status,child_debug_lock_expected,child_debug_geometry,ordinary_probe_port,ordinary_probe_sftp_port,ordinary_probe_log_capability,ordinary_probe_delayed_finish,ordinary_probe_phase,ordinary_probe_rotated_public,ordinary_probe_rotate,ordinary_probe_result,profiles::ordinary_probe_profile_probe,selftest_port,selftest_second_port,selftest_sftp_port,selftest_sftp_second_port,keyboard_auth_supported,keyboard_prompt,keyboard_answer,selftest_keyboard_log_probe,key_auth_supported,selftest_key_blob,selftest_key_log_probe,selftest_profile_stage,selftest_result,sftp_ipc::scoped::sftp_detach,sftp_ipc::scoped::sftp_child_info,sftp_ipc::scoped::sftp_detach_status,sftp_ipc::scoped::sftp_recover_orphan,sftp_ipc::scoped::sftp_scoped_resume,sftp_ipc::scoped::sftp_scoped_open,sftp_ipc::scoped::held_app::held_supported,sftp_ipc::scoped::held_app::held_prepare_root,sftp_ipc::scoped::held_app::held_confirm_root,sftp_ipc::scoped::held_app::held_navigate,sftp_ipc::scoped::held_app::held_prepare_transfer,sftp_ipc::scoped::held_app::held_confirm_transfer,sftp_ipc::scoped::held_app::held_discard,sftp_ipc::scoped::held_app::held_remote_address,sftp_ipc::scoped::sftp_descriptor_probe_supported,sftp_ipc::scoped::picker_confirm::sftp_picker_probe_supported,sftp_ipc::scoped::picker_confirm::sftp_picker_probe_manual,sftp_ipc::scoped::selected_download::sftp_selected_probe_supported,sftp_ipc::scoped::selected_download::sftp_selected_probe_manual,sftp_ipc::scoped::selected_download::sftp_selected_probe_prepare,sftp_ipc::scoped::selected_download::sftp_selected_probe_confirm,sftp_ipc::scoped::selected_download::sftp_selected_probe_discard,sftp_ipc::scoped::selected_download::sftp_selected_probe_cancel,sftp_ipc::scoped::selected_download::sftp_selected_probe_receipt,sftp_ipc::scoped::picker_confirm::sftp_picker_probe_prepare,sftp_ipc::scoped::picker_confirm::sftp_picker_probe_choose,sftp_ipc::scoped::picker_confirm::sftp_picker_probe_cancel,sftp_ipc::scoped::picker_confirm::sftp_picker_probe_confirm,sftp_ipc::scoped::sftp_descriptor_probe_select,sftp_ipc::scoped::sftp_descriptor_probe_download,sftp_ipc::scoped::sftp_descriptor_probe_cancel,sftp_ipc::scoped::sftp_scoped_trust,sftp_ipc::scoped::sftp_scoped_sessions,sftp_ipc::scoped::sftp_scoped_list,sftp_ipc::scoped::location_ipc::sftp_location_catalog,sftp_ipc::scoped::location_ipc::sftp_location_apply,sftp_ipc::scoped::location_ipc::sftp_location_open,sftp_ipc::scoped::sftp_scoped_next,sftp_ipc::scoped::sftp_scoped_download,sftp_ipc::scoped::sftp_scoped_generate_fixture,sftp_ipc::scoped::sftp_scoped_upload,sftp_ipc::scoped::sftp_scoped_jobs,sftp_ipc::scoped::sftp_scoped_cancel,sftp_ipc::scoped::sftp_scoped_local_list,sftp_ipc::scoped::sftp_scoped_close,serial_ipc::serial_open,serial_ipc::serial_poll,serial_ipc::serial_send,serial_ipc::serial_cancel_send,serial_ipc::serial_pins,serial_ipc::serial_disconnect,serial_ipc::serial_forget,profiles::organization::profile_catalog,profiles::organization::profile_organization_apply,profiles::organization::reviewed_folder::profile_folder_review,profiles::organization::reviewed_folder::profile_folder_delete_reviewed,profiles::organization::reviewed_folder::profile_folder_probe_requested,profiles::profile_list,profiles::credentials::profile_credential_supported,profiles::credentials::profile_credential_save,profiles::credentials::profile_credential_delete,profiles::credentials::profile_credential_probe_requested,profiles::credentials::profile_credential_probe_cleanup,profiles::profile_save,profiles::profile_delete,profiles::selftest_profile_probe,profiles::selftest_profile_phase,profiles::selftest_profile_restart_result])
      .run(tauri::generate_context!()).expect("TAC Workbench development runtime failed");
}

#[tauri::command]
fn terminal_font_step(window:WebviewWindow,state:State<'_,AppState>,session_id:String,step:i8)->Result<u8,String>{
    if !matches!(step,-1|0|1){return Err("invalid terminal font adjustment".into())}
    let e=get(&state,&session_id)?;
    let j=e.journal.lock().map_err(|_|"journal unavailable")?;
    if !j.owns(window.label()){return Err("wrong session owner".into())}
    let current=e.font_size.load(std::sync::atomic::Ordering::Relaxed);
    let next=if step==0{e.terminal_appearance.font_size}else{(i16::from(current)+i16::from(step)).clamp(9,28) as u8};
    e.font_size.store(next,std::sync::atomic::Ordering::Relaxed);Ok(next)
}
