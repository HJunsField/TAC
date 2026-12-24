//! Compile-gated generated-folder picker confirmation. No ordinary runtime file access.
use super::*;
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct PrepareRequest{session_id:String,page_epoch:String,entry_id:String,confirmed:bool}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct PickRequest{session_id:String,page_epoch:String,entry_id:String,token:String,confirmed:bool}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct ConfirmRequest{session_id:String,page_epoch:String,entry_id:String,token:String,identity:String,confirmed:bool}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct Preview{token:String,leaf:String,identity:Option<String>,manual:bool}
fn enabled(window:&WebviewWindow)->bool{cfg!(all(windows,feature="picker-confirm-probe"))&&descriptor_enabled(window)}
fn manual()->bool{std::env::var("TAC_G03_PICKER_MANUAL").as_deref()==Ok("1")}
#[tauri::command]pub fn sftp_picker_probe_supported(window:WebviewWindow)->bool{enabled(&window)}
#[tauri::command]pub fn sftp_picker_probe_manual(window:WebviewWindow)->bool{enabled(&window)&&manual()}
#[cfg(all(windows,feature="picker-confirm-probe"))]
mod gate{
    use super::*;use std::time::Instant;use tac_native_handle_fixture::Fixture;
    pub(super) const TTL:Duration=Duration::from_secs(120);
    #[derive(Clone,Debug,PartialEq,Eq)]pub(super) struct Scope{pub session:Uuid,pub owner:String,pub epoch:Uuid,pub entry:String}
    pub(super) struct Draft{pub scope:Scope,pub token:Uuid,pub attempt:Uuid,pub expires:Instant,pub root:Arc<Fixture>}
    #[derive(Default)]pub(in crate::sftp_ipc::scoped) struct PickerState{pub(super) prepared:Option<Draft>,pub(super) chosen:Option<Draft>,pub(super) attempt:Option<Uuid>,pub(super) created:u8}
    impl PickerState{pub(in crate::sftp_ipc::scoped) fn clear(&mut self){self.prepared=None;self.chosen=None;self.attempt=None;}}
    pub(super) fn claim(slot:&mut Option<Draft>,scope:&Scope,token:Uuid,now:Instant)->Result<Draft,String>{let d=slot.as_ref().ok_or("no pending picker review")?;if d.scope!=*scope||d.token!=token{return Err("foreign or stale picker review".into())}if now>=d.expires{slot.take();return Err("picker review expired".into())}slot.take().ok_or("picker review consumed".into())}
    pub(super) fn scope(window:&WebviewWindow,session:&str,epoch:&str,entry:&str)->Result<Scope,String>{parse_id(entry)?;Ok(Scope{session:parse_id(session)?,owner:cmd_owner(window)?,epoch:parse_id(epoch)?,entry:entry.into()})}
    pub(super) fn check(nav:&Navigation,active:&Active,scope:&Scope)->Result<(),String>{nav.check(scope.epoch)?;nav.entry(&scope.entry)?;if !nav.fixture_target||active.root.is_some()||active.closing.is_cancelled(){return Err("not generated-only ordinary fixture scope".into())}Ok(())}
    pub(super) fn preview(d:&Draft,chosen:bool)->Result<Preview,String>{let leaf=tac_native_handle_fixture::picker::generated_leaf(&d.root).map_err(|_|"generated directory identity invalid")?;let identity=if chosen{Some(tac_native_handle_fixture::picker::generated_identity(&d.root,d.token).map_err(|_|"held identity unavailable")?)}else{None};Ok(Preview{token:d.token.to_string(),leaf,identity,manual:manual()})}
    #[cfg(test)]mod tests{use super::*;#[test]fn held_review_scope_expiry_and_single_use(){let root=Arc::new(tac_native_handle_fixture::picker::generated_directory().unwrap());let scope=Scope{session:Uuid::new_v4(),owner:"main".into(),epoch:Uuid::new_v4(),entry:Uuid::new_v4().to_string()};let token=Uuid::new_v4();let now=Instant::now();let draft=||Draft{scope:scope.clone(),token,attempt:Uuid::new_v4(),expires:now+TTL,root:root.clone()};let mut slot=Some(draft());let mut wrong=scope.clone();wrong.owner="child".into();assert!(claim(&mut slot,&wrong,token,now).is_err());wrong=scope.clone();wrong.epoch=Uuid::new_v4();assert!(claim(&mut slot,&wrong,token,now).is_err());wrong=scope.clone();wrong.entry=Uuid::new_v4().to_string();assert!(claim(&mut slot,&wrong,token,now).is_err());assert!(claim(&mut slot,&scope,Uuid::new_v4(),now).is_err());assert!(claim(&mut slot,&scope,token,now).is_ok());assert!(claim(&mut slot,&scope,token,now).is_err());slot=Some(draft());assert!(claim(&mut slot,&scope,token,now+TTL).is_err());assert!(slot.is_none());let mut p=PickerState::default();p.prepared=Some(draft());p.attempt=Some(Uuid::new_v4());p.created=1;p.clear();assert!(p.prepared.is_none()&&p.attempt.is_none()&&p.created==1);}}
    pub(super) static DIALOG_OPEN:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
    pub(super) struct DialogGuard;impl Drop for DialogGuard{fn drop(&mut self){DIALOG_OPEN.store(false,std::sync::atomic::Ordering::Release)}}
}
#[cfg(all(windows,feature="picker-confirm-probe"))]pub(super) use gate::PickerState;
#[tauri::command]pub async fn sftp_picker_probe_prepare(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:PrepareRequest)->Result<Preview,String>{
 if !enabled(&window){return Err("generated picker confirmation unavailable".into())}
 #[cfg(all(windows,feature="picker-confirm-probe"))]{
  if !req.confirmed{return Err("explicit generated folder preparation required".into())}let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;
  let mut d=active.descriptor.lock().map_err(|_|"picker registry unavailable")?;let p=&mut d.picker;if p.created>=5{return Err("generated picker folder cap reached; close fixture session".into())}p.clear();p.created+=1;
  let root=Arc::new(tac_native_handle_fixture::picker::generated_directory().map_err(|_|"generated held NTFS folder unavailable")?);let attempt=Uuid::new_v4();let draft=gate::Draft{scope,token:Uuid::new_v4(),attempt,expires:std::time::Instant::now()+gate::TTL,root};let out=gate::preview(&draft,false)?;p.attempt=Some(attempt);p.prepared=Some(draft);return Ok(out)
 }
 #[cfg(not(all(windows,feature="picker-confirm-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_picker_probe_choose(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:PickRequest)->Result<Option<Preview>,String>{
 if !enabled(&window){return Err("generated picker unavailable".into())}
 #[cfg(all(windows,feature="picker-confirm-probe"))]{
  if !req.confirmed{return Err("explicit folder selection required".into())}let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;let token=parse_id(&req.token)?;
  let draft={let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;let mut d=active.descriptor.lock().map_err(|_|"picker registry unavailable")?;gate::claim(&mut d.picker.prepared,&scope,token,std::time::Instant::now())?};
  let root=draft.root.clone();let choice=if manual(){
   if gate::DIALOG_OPEN.compare_exchange(false,true,std::sync::atomic::Ordering::AcqRel,std::sync::atomic::Ordering::Acquire).is_err(){return Err("another generated picker is open".into())}
   let guard=gate::DialogGuard;let (tx,rx)=oneshot::channel();let owner=window.clone();
   // Native HWND derived ONLY from the trusted main window. No renderer paths,
   // hold same generated directory across the dialog, revalidate after return.
   window.run_on_main_thread(move||{let _guard=guard;let result=owner.hwnd().map_err(|_|"native owner unavailable").and_then(|hwnd|tac_native_handle_fixture::picker::choose_generated(hwnd,&root).map_err(|_|"cancelled, unsupported or off-root generated folder"));let _=tx.send(result);}).map_err(|_|"native UI thread unavailable")?;
   rx.await.map_err(|_|"native dialog result unavailable")?.map_err(str::to_owned)
  }else{tac_native_handle_fixture::picker::synthetic_generated_choice(&root).map_err(|_|"synthetic callback identity refused".into())};
  let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;let mut d=active.descriptor.lock().map_err(|_|"picker registry unavailable")?;let p=&mut d.picker;
  if p.attempt!=Some(draft.attempt)||std::time::Instant::now()>=draft.expires{return Err("stale picker callback".into())}
  let chosen=match choice{Ok(v)=>v,Err(e)=>{p.clear();return Err(e)}};if !chosen{p.clear();return Ok(None)}
  let draft=gate::Draft{token:Uuid::new_v4(),expires:std::time::Instant::now()+gate::TTL,..draft};let out=gate::preview(&draft,true)?;p.chosen=Some(draft);return Ok(Some(out))
 }
 #[cfg(not(all(windows,feature="picker-confirm-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_picker_probe_cancel(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:PickRequest)->Result<(),String>{
 if !enabled(&window){return Err("generated picker unavailable".into())}
 #[cfg(all(windows,feature="picker-confirm-probe"))]{let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;let mut d=active.descriptor.lock().map_err(|_|"picker registry unavailable")?;let p=&mut d.picker;let token=parse_id(&req.token)?;if p.prepared.as_ref().is_some_and(|v|v.scope==scope&&v.token==token)||p.chosen.as_ref().is_some_and(|v|v.scope==scope&&v.token==token){p.clear();return Ok(())}return Err("unknown or foreign picker review".into())}
 #[cfg(not(all(windows,feature="picker-confirm-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_picker_probe_confirm(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:ConfirmRequest)->Result<String,String>{
 if !enabled(&window){return Err("generated picker unavailable".into())}
 #[cfg(all(windows,feature="picker-confirm-probe"))]{use super::super::native_selection::{Kind,Scope};if !req.confirmed{return Err("explicit held-folder confirmation required".into())}let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;let token=parse_id(&req.token)?;
  let selection_id={let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;let mut d=active.descriptor.lock().map_err(|_|"picker registry unavailable")?;let draft=gate::claim(&mut d.picker.chosen,&scope,token,std::time::Instant::now())?;d.picker.clear();let actual=tac_native_handle_fixture::picker::generated_identity(&draft.root,token).map_err(|_|"held directory identity invalid")?;if actual!=req.identity{return Err("selected held identity confirmation mismatch".into())}let s=Scope{session:scope.session,owner:scope.owner.clone(),generation:scope.epoch};d.book.issue(s,Kind::WriteDirectory,draft.root,std::time::Instant::now()).map_err(str::to_owned)?.to_string()};
  // Internal single-use descriptor handoff; no renderer can redirect the selected entry/handle.
  return sftp_descriptor_probe_download(window,state,DescriptorDownloadRequest{session_id:req.session_id,page_epoch:req.page_epoch,entry_id:req.entry_id,selection_id,confirmed:true}).await
 }
 #[cfg(not(all(windows,feature="picker-confirm-probe")))]{let _=(state,req);Err("unavailable".into())}
}
