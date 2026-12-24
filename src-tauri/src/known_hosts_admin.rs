//! Explicit local pin administration. No network, no file paths from renderer,
//! no system-wide known_hosts access. Every mutation is selected and one-use.
use crate::{source,AppState,sftp_ipc::scoped::ScopedSftpState};
use serde::{Deserialize,Serialize};
use std::{collections::{HashMap,HashSet},fs::{File,OpenOptions},path::Path,sync::{Mutex,atomic::{AtomicBool,Ordering}},time::{Duration,Instant}};
use tac_ssh_core::{KnownHost,Endpoint,TrustStore,BatchConfirmation,ConfirmedKnownHost,
 known_hosts::{parse_known_hosts,MAX_KNOWN_HOSTS_BYTES,MAX_KNOWN_HOSTS_ENTRIES}};
use tauri::{State,WebviewWindow};
use tokio::sync::{RwLock,RwLockReadGuard,RwLockWriteGuard};
use uuid::Uuid;

const TTL:Duration=Duration::from_secs(120);
const BUSY:&str="호스트 키 변경 전 SSH 탭을 종료·닫고 모든 SFTP 연결 및 전송이 정리되었는지 확인하세요.";
const EXPIRED:&str="호스트 키 검토 정보가 만료되었거나 이미 사용되었습니다. 다시 확인하세요.";

pub struct KnownHostsAdmin{
    // Holds an OS advisory exclusive lock for this app-owned trust directory
    // for the entire lifetime. All integrated instances must honor it.
    _instance_lock:File,
    gate:RwLock<()>,
    registry_uncertain:AtomicBool,
    plan:Mutex<Option<Plan>>,
}
impl KnownHostsAdmin{
    pub fn new(dir:&Path)->Result<Self,String>{
        let path=dir.join("known-hosts-instance.lock");
        if let Ok(meta)=std::fs::symlink_metadata(&path){if !meta.is_file(){return Err("trust instance lock is not a regular file".into())}}
        // No truncation/deletion; OS releases the advisory lock on process exit.
        // This file is app-owned and contains no credentials or host metadata.
        let file=OpenOptions::new().create(true).read(true).write(true).open(path).map_err(|_|"trust instance lock unavailable")?;
        if !file.metadata().map_err(|_|"trust instance lock unavailable")?.is_file(){return Err("trust instance lock is not a regular file".into())}
        file.try_lock().map_err(|_|"다른 TAC 인스턴스가 이 호스트 키 저장소를 사용 중입니다.")?;
        Ok(Self{_instance_lock:file,gate:RwLock::new(()),registry_uncertain:AtomicBool::new(false),plan:Mutex::new(None)})
    }
    // Held through open/approve/close/forget IPC, including asynchronous
    // SFTP reserve/open and cleanup. Do not drop before registering actors.
    pub fn session_guard(&self)->Result<RwLockReadGuard<'_,()>,String>{
        self.gate.try_read().map_err(|_|"호스트 키 관리 작업이 진행 중입니다.".into())
    }
    pub fn mark_registry_uncertain(&self){self.registry_uncertain.store(true,Ordering::Release);}
    fn mutation_guard(&self)->Result<RwLockWriteGuard<'_,()>,String>{
        let guard=self.gate.try_write().map_err(|_|BUSY.to_owned())?;
        if self.registry_uncertain.load(Ordering::Acquire){return Err("연결 소유권이 불확실합니다. 앱을 종료하고 다시 시작한 후 확인하세요.".into())}
        Ok(guard)
    }
    /// Same cross-process instance and session mutation lease as trust changes.
    /// Conservative first implementation: all retained SSH/SFTP sessions, pending
    /// openings or uncertain cleanup must be absent; never disconnect implicitly.
    pub(crate) fn idle_profile_guard<'a>(&'a self,app:&AppState,sftp:&ScopedSftpState)->Result<RwLockWriteGuard<'a,()>,String>{
        let g=self.mutation_guard().map_err(|_|"Close all SSH/SFTP sessions and retry; session ownership is busy or uncertain.")?;
        registries_idle(app,sftp).map_err(|_|"Close all retained SSH/SFTP tabs and retry. No session was disconnected.")?;Ok(g)
    }
    fn publish(&self,action:Action)->Result<String,String>{
        let token=Uuid::new_v4();
        *self.plan.lock().map_err(|_|"host key preview unavailable")?=Some(Plan{token,created:Instant::now(),action});
        Ok(token.to_string())
    }
    fn take(&self,token:&str)->Result<Action,String>{
        let token=Uuid::parse_str(token).map_err(|_|EXPIRED)?;
        let mut slot=self.plan.lock().map_err(|_|"host key preview unavailable")?;
        if slot.as_ref().is_none_or(|p|p.token!=token){return Err(EXPIRED.into())}
        let plan=slot.take().ok_or(EXPIRED)?;
        if plan.created.elapsed()>=TTL{return Err(EXPIRED.into())}
        Ok(plan.action)
    }
}
struct Plan{token:Uuid,created:Instant,action:Action}
enum Action{Delete(KnownHost),Import(Vec<ImportRow>)}
struct ImportRow{id:Uuid,record:KnownHost,confirmation:BatchConfirmation}

#[derive(Serialize,Clone)]
#[serde(rename_all="camelCase")]
pub struct PinView{host:String,port:u16,algorithm:String,fingerprint:String}
fn view(record:&KnownHost)->PinView{
    PinView{host:record.endpoint.host().to_owned(),port:record.endpoint.port(),algorithm:record.public_key.split_ascii_whitespace().next().unwrap_or("unknown").to_owned(),fingerprint:record.fingerprint.clone()}
}
fn snapshot(store:&TrustStore)->Result<(Vec<KnownHost>,bool),String>{
    let rows=store.list(0,MAX_KNOWN_HOSTS_ENTRIES as u32).map_err(|e|e.to_string())?;
    let capped=rows.len()==MAX_KNOWN_HOSTS_ENTRIES&&!store.list(MAX_KNOWN_HOSTS_ENTRIES as u32,1).map_err(|e|e.to_string())?.is_empty();
    Ok((rows,capped))
}
// Deliberately conservative: even terminal/failed tabs must be closed. SFTP
// registry includes pending auth/trust, opening, closing and cleanup-unknown.
pub(crate) fn registries_idle(app:&AppState,sftp:&ScopedSftpState)->Result<(),String>{
    if !app.items.lock().map_err(|_|"session registry unavailable")?.is_empty()||!sftp.trust_admin_idle()?{return Err(BUSY.into())}
    Ok(())
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct PinListing{entries:Vec<PinView>,capped:bool,can_mutate:bool}
#[tauri::command]
pub fn known_hosts_list(window:WebviewWindow,app:State<'_,AppState>,sftp:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>)->Result<PinListing,String>{
    source(&window)?;
    let can_mutate=admin.mutation_guard().is_ok_and(|_guard|registries_idle(&app,&sftp).is_ok());
    let (records,capped)=snapshot(&app.trust)?;
    Ok(PinListing{entries:records.iter().map(view).collect(),capped,can_mutate})
}
#[derive(Deserialize)]
pub struct DeleteSelection{host:String,port:u16,fingerprint:String}
#[derive(Serialize)]
pub struct DeleteReview{token:String,pin:PinView}
#[tauri::command]
pub fn known_hosts_prepare_delete(window:WebviewWindow,app:State<'_,AppState>,sftp:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>,selection:DeleteSelection)->Result<DeleteReview,String>{
    source(&window)?;let _guard=admin.mutation_guard()?;registries_idle(&app,&sftp)?;
    let endpoint=Endpoint::new(&selection.host,selection.port).map_err(|e|e.to_string())?;
    let (records,_)=snapshot(&app.trust)?;
    let picked=records.into_iter().find(|r|r.endpoint==endpoint&&r.fingerprint==selection.fingerprint).ok_or(EXPIRED)?;
    let pin=view(&picked);let token=admin.publish(Action::Delete(picked))?;
    Ok(DeleteReview{token,pin})
}
#[tauri::command]
pub fn known_hosts_delete(window:WebviewWindow,app:State<'_,AppState>,sftp:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>,token:String,typed_fingerprint:String,confirmed:bool)->Result<(),String>{
    source(&window)?;let _guard=admin.mutation_guard()?;registries_idle(&app,&sftp)?;
    let Action::Delete(record)=admin.take(&token)? else{return Err(EXPIRED.into())};
    if !confirmed||typed_fingerprint!=record.fingerprint{return Err("삭제할 기존 지문을 정확히 확인하세요.".into())}
    app.trust.delete_confirmed(&record.endpoint,&record.fingerprint).map_err(|e|e.to_string())
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct PreviewRow{id:String,pin:PinView,status:&'static str,previous_fingerprint:Option<String>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct ImportReview{token:String,rows:Vec<PreviewRow>,exact_duplicates:usize}
#[tauri::command]
pub fn known_hosts_preview(window:WebviewWindow,app:State<'_,AppState>,sftp:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>,bytes:Vec<u8>)->Result<ImportReview,String>{
    source(&window)?;let _guard=admin.mutation_guard()?;registries_idle(&app,&sftp)?;
    if bytes.is_empty()||bytes.len()>MAX_KNOWN_HOSTS_BYTES{return Err("선택한 known_hosts 파일은 1MiB 이하의 공개 키 파일이어야 합니다.".into())}
    // Existing core rejects hashed/pattern/marker/unsupported key types and
    // duplicate conflicting endpoints; no partial import or network traffic.
    let parsed=parse_known_hosts(&bytes).map_err(|e|e.to_string())?;
    if parsed.entries.is_empty(){return Err("가져올 공개 호스트 키가 없습니다.".into())}
    let (existing,capped)=snapshot(&app.trust)?;
    if capped{return Err("저장소가 1,000개를 초과하여 현재 일괄 가져오기를 제한합니다.".into())}
    let existing:HashMap<Endpoint,KnownHost>=existing.into_iter().map(|r|(r.endpoint.clone(),r)).collect();
    let mut rows=Vec::new();let mut plan=Vec::new();
    for record in parsed.entries{
        let id=Uuid::new_v4();
        let (confirmation,status,previous_fingerprint)=match existing.get(&record.endpoint){
            None=>(BatchConfirmation::NewOnly,"new",None),
            Some(old) if old.fingerprint==record.fingerprint&&old.public_key==record.public_key=>(BatchConfirmation::KeepExact,"same",Some(old.fingerprint.clone())),
            Some(old)=>(BatchConfirmation::ReplaceExact{previous_fingerprint:old.fingerprint.clone()},"replace",Some(old.fingerprint.clone())),
        };
        rows.push(PreviewRow{id:id.to_string(),pin:view(&record),status,previous_fingerprint});
        plan.push(ImportRow{id,record,confirmation});
    }
    let token=admin.publish(Action::Import(plan))?;
    Ok(ImportReview{token,rows,exact_duplicates:parsed.exact_duplicates})
}
#[derive(Deserialize)]
pub struct SelectedImport{id:String,typed_previous:Option<String>}
fn selected_batch(plan:Vec<ImportRow>,selected:Vec<SelectedImport>,confirmed:bool)->Result<Vec<ConfirmedKnownHost>,String>{
    if !confirmed||selected.is_empty()||selected.len()>MAX_KNOWN_HOSTS_ENTRIES{return Err("가져올 공개 키를 선택하고 별도 확인하세요.".into())}
    let mut ids=HashSet::new();let mut index:HashMap<Uuid,ImportRow>=plan.into_iter().map(|r|(r.id,r)).collect();let mut batch=Vec::new();
    for selection in selected{
        let id=Uuid::parse_str(&selection.id).map_err(|_|EXPIRED)?;
        if !ids.insert(id){return Err(EXPIRED.into())}
        let row=index.remove(&id).ok_or(EXPIRED)?;
        if let BatchConfirmation::ReplaceExact{previous_fingerprint}=&row.confirmation{
            if selection.typed_previous.as_deref()!=Some(previous_fingerprint.as_str()){return Err("교체 대상의 기존 지문을 정확히 입력하세요.".into())}
        }else if selection.typed_previous.is_some(){return Err(EXPIRED.into())}
        batch.push(ConfirmedKnownHost{record:row.record,confirmation:row.confirmation});
    }
    Ok(batch)
}
#[tauri::command]
pub fn known_hosts_import(window:WebviewWindow,app:State<'_,AppState>,sftp:State<'_,ScopedSftpState>,admin:State<'_,KnownHostsAdmin>,token:String,selected:Vec<SelectedImport>,confirmed:bool)->Result<usize,String>{
    source(&window)?;let _guard=admin.mutation_guard()?;registries_idle(&app,&sftp)?;
    let Action::Import(plan)=admin.take(&token)? else{return Err(EXPIRED.into())};
    let batch=selected_batch(plan,selected,confirmed)?;
    // Prevent accidentally growing a 1,000-record bounded manager beyond cap.
    let (current,capped)=snapshot(&app.trust)?;
    let additions=batch.iter().filter(|r|matches!(&r.confirmation,BatchConfirmation::NewOnly)).count();
    if capped||current.len()+additions>MAX_KNOWN_HOSTS_ENTRIES{return Err("호스트 키 저장소의 1,000개 가져오기 한도 초과".into())}
    // Core transaction checks every old fingerprint/key and rolls back all on
    // stale/conflicting entry. No direct key override from renderer.
    app.trust.import_confirmed_batch(&batch).map(|v|v.len()).map_err(|e|e.to_string())
}
#[tauri::command]
pub fn known_hosts_discard(window:WebviewWindow,admin:State<'_,KnownHostsAdmin>,token:String)->Result<(),String>{
    source(&window)?;let id=Uuid::parse_str(&token).map_err(|_|EXPIRED)?;
    let mut p=admin.plan.lock().map_err(|_|"host key preview unavailable")?;
    if p.as_ref().is_some_and(|p|p.token==id){*p=None}
    Ok(())
}

#[cfg(test)]
mod tests{
    use super::*;
    use russh::keys::{Algorithm,PrivateKey,HashAlg};
    fn record(port:u16)->KnownHost{
        let key=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519).unwrap();
        KnownHost{endpoint:Endpoint::new("127.0.0.1",port).unwrap(),fingerprint:key.public_key().fingerprint(HashAlg::Sha256).to_string(),public_key:key.public_key().to_openssh().unwrap()}
    }
    fn temporary()->std::path::PathBuf{let p=std::env::temp_dir().join(format!("tac-known-host-admin-{}",Uuid::new_v4()));std::fs::create_dir(&p).unwrap();p}
    #[test]fn instance_guard_and_one_use_plan(){
        let dir=temporary();let admin=KnownHostsAdmin::new(&dir).unwrap();
        assert!(KnownHostsAdmin::new(&dir).is_err());
        let read=admin.session_guard().unwrap();assert!(admin.mutation_guard().is_err());drop(read);
        let write=admin.mutation_guard().unwrap();assert!(admin.session_guard().is_err());drop(write);
        let first=admin.publish(Action::Delete(record(1234))).unwrap();
        assert!(admin.take(&Uuid::new_v4().to_string()).is_err());assert!(matches!(admin.take(&first),Ok(Action::Delete(_))));assert!(admin.take(&first).is_err());
        let expired=admin.publish(Action::Delete(record(1235))).unwrap();admin.plan.lock().unwrap().as_mut().unwrap().created=Instant::now()-TTL;assert!(admin.take(&expired).is_err());
        drop(admin);let next=KnownHostsAdmin::new(&dir).unwrap();drop(next);
        std::fs::remove_file(dir.join("known-hosts-instance.lock")).unwrap();std::fs::remove_dir(dir).unwrap();
    }
    #[test]fn selected_only_and_exact_replacement(){
        let old=record(1234);let new=record(1234);let id=Uuid::new_v4();
        let row=||ImportRow{id,record:new.clone(),confirmation:BatchConfirmation::ReplaceExact{previous_fingerprint:old.fingerprint.clone()}};
        let choice=|fp|SelectedImport{id:id.to_string(),typed_previous:fp};
        assert!(selected_batch(vec![row()],vec![choice(None)],true).is_err());
        assert!(selected_batch(vec![row()],vec![choice(Some("wrong".into()))],true).is_err());
        assert!(selected_batch(vec![row()],vec![choice(Some(old.fingerprint.clone())),choice(Some(old.fingerprint.clone()))],true).is_err());
        assert!(selected_batch(vec![row()],vec![choice(Some(old.fingerprint.clone()))],false).is_err());
        let batch=selected_batch(vec![row()],vec![choice(Some(old.fingerprint.clone()))],true).unwrap();assert_eq!(batch.len(),1);assert_eq!(batch[0].record,new);
    }
    #[test]fn stale_core_batch_rolls_back_and_reopen(){
      let dir=temporary();let store=TrustStore::open(dir.join("known_hosts.sqlite")).unwrap();let a=record(3456);let b=record(3457);let changed=record(3456);
      store.import_confirmed_batch(&[ConfirmedKnownHost{record:a.clone(),confirmation:BatchConfirmation::NewOnly}]).unwrap();
      let batch=[ConfirmedKnownHost{record:b,confirmation:BatchConfirmation::NewOnly},ConfirmedKnownHost{record:changed,confirmation:BatchConfirmation::ReplaceExact{previous_fingerprint:"wrong old fingerprint".into()}}];
      assert!(store.import_confirmed_batch(&batch).is_err());drop(store);let reopened=TrustStore::open(dir.join("known_hosts.sqlite")).unwrap();assert_eq!(reopened.list(0,100).unwrap(),vec![a]);
    }
    #[test]#[ignore="spawned only by parent cross-process lock test"]fn lock_child(){
      let dir=std::path::PathBuf::from(std::env::var_os("TAC_KH_LOCK_FIXTURE").expect("generated fixture only"));
      assert!(dir.starts_with(std::env::temp_dir())&&dir.file_name().and_then(|x|x.to_str()).is_some_and(|x|x.starts_with("tac-known-host-admin-")));
      let want=std::env::var("TAC_KH_LOCK_EXPECT").unwrap();
      assert_eq!(KnownHostsAdmin::new(&dir).is_ok(),want=="acquire");
    }
    #[test]fn independent_process_lock_and_release(){
      let dir=temporary();let held=KnownHostsAdmin::new(&dir).unwrap();let exe=std::env::current_exe().unwrap();
      let run=|expect:&str|{let mut cmd=std::process::Command::new(&exe);cmd.args(["--ignored","--exact","known_hosts_admin::tests::lock_child"]).env("TAC_KH_LOCK_FIXTURE",&dir).env("TAC_KH_LOCK_EXPECT",expect);
        #[cfg(windows)]{use std::os::windows::process::CommandExt;cmd.creation_flags(0x08000000);}
        let result=cmd.output().unwrap();assert!(result.status.success(),"separate process lock check failed");};
      run("deny");drop(held);run("acquire");println!("independent process OS lock denied while held and reacquired after release");
    }
    #[test]fn registry_uncertain_refuses_mutation(){let dir=temporary();let admin=KnownHostsAdmin::new(&dir).unwrap();admin.mark_registry_uncertain();assert!(admin.mutation_guard().is_err());}}
