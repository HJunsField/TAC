
/*! Separate compile-gated ordinary-shaped selected-directory capability.
 * No actual native dialog or product file access enabled by this probe. */
use super::*;
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct SelectRequest{session_id:String,page_epoch:String,entry_id:String,confirmed:bool}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct ConfirmRequest{session_id:String,page_epoch:String,entry_id:String,token:String,identity:String,confirmed:bool}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct Review{token:String,leaf:String,identity:String}
fn enabled(window:&WebviewWindow)->bool{cfg!(all(windows,feature="selected-download-probe"))&&descriptor_enabled(window)}
fn manual()->bool{std::env::var("TAC_G03_SELECTED_MANUAL").as_deref()==Ok("1")}
#[tauri::command]pub fn sftp_selected_probe_manual(window:WebviewWindow)->bool{enabled(&window)&&manual()}
#[tauri::command]pub fn sftp_selected_probe_supported(window:WebviewWindow)->bool{enabled(&window)}
#[cfg(all(windows,feature="selected-download-probe"))]
mod gate{
    use super::*;
    use std::time::Instant;
    use tac_native_handle_fixture::picker::SelectedDirectory;
    const TTL:Duration=Duration::from_secs(120);
    #[derive(Clone,Debug,PartialEq,Eq)]
    pub(super) struct Scope{pub session:Uuid,pub owner:String,pub epoch:Uuid,pub entry:String}
    pub(super) struct Draft{scope:Scope,token:Uuid,expires:Instant,pub(super) root:Arc<SelectedDirectory>}
    #[derive(Default)]
    pub(in crate::sftp_ipc::scoped) struct SelectedState{
        draft:Option<Draft>,pending:Option<Uuid>,generated:Option<Arc<SelectedDirectory>>,attempts:u8,
        receipts:HashSet<Uuid>,
    }
    impl SelectedState{
        pub(in crate::sftp_ipc::scoped) fn clear(&mut self){self.draft=None;self.pending=None;}
        pub(super) fn reserve(&mut self,scope:Scope)->Result<Draft,String>{
            if self.attempts>=16{return Err("generated selection cap; close session".into())}
            self.attempts+=1;self.clear();
            if self.generated.is_none(){
                self.generated=Some(Arc::new(SelectedDirectory::generated_callback().map_err(|_|"generated held-directory callback refused")?));
            }
            let root=self.generated.as_ref().unwrap().clone();
            let token=Uuid::new_v4();self.pending=Some(token);
            Ok(Draft{scope,token,expires:Instant::now()+TTL,root})
        }
        pub(super) fn finish(&mut self,draft:Draft,chosen:bool)->Result<Review,String>{
            if self.pending!=Some(draft.token){return Err("stale selected-directory callback".into())}
            self.pending=None;if !chosen||Instant::now()>=draft.expires{return Err("selection cancelled or expired".into())}
            let (leaf,identity)=draft.root.review(draft.token).map_err(|_|"held directory unavailable")?;
            let token=draft.token.to_string();self.draft=Some(draft);Ok(Review{token,leaf,identity})
        }
        #[cfg(test)] fn prepare(&mut self,scope:Scope)->Result<Review,String>{let draft=self.reserve(scope)?;let chosen=draft.root.validate_generated_callback().map_err(|_|"generated identity refused")?;self.finish(draft,chosen)}
        pub(super) fn claim(&mut self,scope:&Scope,token:Uuid,identity:&str,now:Instant)->Result<Arc<SelectedDirectory>,String>{
            let d=self.draft.as_ref().ok_or("no pending selected directory")?;
            if &d.scope!=scope||d.token!=token{return Err("foreign/stale selected-directory review".into())}
            if now>=d.expires{self.clear();return Err("selection expired".into())}
            let d=self.draft.take().ok_or("review consumed")?;
            let (_,actual)=d.root.review(token).map_err(|_|"selected held identity unavailable")?;
            if actual!=identity{return Err("selected held identity mismatch; review consumed".into())}
            Ok(d.root)
        }
        pub(super) fn discard(&mut self,scope:&Scope,token:Uuid)->Result<(),String>{
            if !self.draft.as_ref().is_some_and(|d|&d.scope==scope&&d.token==token){return Err("unknown or foreign selection".into())}
            self.clear();Ok(())
        }
        pub(super) fn remember(&mut self,job:Uuid){self.receipts.insert(job);}
        pub(super) fn receipt(&self,job:Uuid)->Result<Arc<SelectedDirectory>,String>{
            if !self.receipts.contains(&job){return Err("foreign selected job".into())}
            self.generated.clone().ok_or("generated root unavailable".into())
        }
    }
    pub(super) static DIALOG_OPEN:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
    pub(super) struct DialogGuard;impl Drop for DialogGuard{fn drop(&mut self){DIALOG_OPEN.store(false,std::sync::atomic::Ordering::Release)}}
    pub(super) fn scope(window:&WebviewWindow,session:&str,epoch:&str,entry:&str)->Result<Scope,String>{
        parse_id(entry)?;Ok(Scope{session:parse_id(session)?,owner:cmd_owner(window)?,epoch:parse_id(epoch)?,entry:entry.into()})
    }
    pub(super) fn check(nav:&Navigation,active:&Active,scope:&Scope)->Result<(),String>{
        nav.check(scope.epoch)?;nav.entry(&scope.entry)?;
        if !nav.regular_ids.contains(&scope.entry)||active.root.is_some()||active.closing.is_cancelled(){return Err("current ordinary regular entry required".into())}Ok(())
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        #[test]fn selection_identity_scope_expiry_aba_and_replay(){
            let mut state=SelectedState::default();let scope=Scope{session:Uuid::new_v4(),owner:"main".into(),epoch:Uuid::new_v4(),entry:Uuid::new_v4().to_string()};
            let current=state.prepare(scope.clone()).unwrap();let a=Uuid::parse_str(&current.token).unwrap();let mut wrong=scope.clone();wrong.owner="another".into();
            assert!(state.claim(&wrong,a,&current.identity,Instant::now()).is_err());wrong=scope.clone();wrong.entry=Uuid::new_v4().to_string();
            assert!(state.claim(&wrong,a,&current.identity,Instant::now()).is_err());wrong=scope.clone();wrong.epoch=Uuid::new_v4();
            assert!(state.claim(&wrong,a,&current.identity,Instant::now()).is_err());
            assert!(state.claim(&scope,a,"wrong",Instant::now()).is_err());assert!(state.claim(&scope,a,&current.identity,Instant::now()).is_err());
            let first=state.prepare(scope.clone()).unwrap();let second=state.prepare(scope.clone()).unwrap();
            assert_ne!(first.token,second.token);assert_ne!(first.identity,second.identity);assert_eq!(first.leaf,second.leaf);
            assert!(state.claim(&scope,Uuid::parse_str(&first.token).unwrap(),&first.identity,Instant::now()).is_err());
            let b=Uuid::parse_str(&second.token).unwrap();assert!(state.claim(&scope,b,&second.identity,Instant::now()+TTL).is_err());
            let third=state.prepare(scope.clone()).unwrap();let c=Uuid::parse_str(&third.token).unwrap();assert!(state.claim(&scope,c,&third.identity,Instant::now()).is_ok());assert!(state.claim(&scope,c,&third.identity,Instant::now()).is_err());
            let fourth=state.prepare(scope.clone()).unwrap();let d=Uuid::parse_str(&fourth.token).unwrap();state.discard(&scope,d).unwrap();assert!(state.claim(&scope,d,&fourth.identity,Instant::now()).is_err());
            let pending=state.reserve(scope.clone()).unwrap();let replacement=state.reserve(scope.clone()).unwrap();
            assert!(state.finish(pending,true).is_err());assert!(state.finish(replacement,true).is_ok());
            let revoked=state.reserve(scope.clone()).unwrap();state.clear();assert!(state.finish(revoked,true).is_err());
            let cancelled=state.reserve(scope.clone()).unwrap();assert!(state.finish(cancelled,false).is_err());assert!(state.draft.is_none());
        }
    }
}
#[cfg(all(windows,feature="selected-download-probe"))]pub(super) use gate::SelectedState;
#[tauri::command]pub async fn sftp_selected_probe_prepare(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:SelectRequest)->Result<Review,String>{
    if !enabled(&window){return Err("selected download probe unavailable".into())}
    #[cfg(all(windows,feature="selected-download-probe"))]{
        if !req.confirmed{return Err("explicit generated directory selection required".into())}
        let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;
        let draft={let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;
            let mut d=active.descriptor.lock().map_err(|_|"selected registry unavailable")?;d.selected.reserve(scope.clone())?};
        let root=draft.root.clone();
        let chosen=if manual(){
            if gate::DIALOG_OPEN.compare_exchange(false,true,std::sync::atomic::Ordering::AcqRel,std::sync::atomic::Ordering::Acquire).is_err(){return Err("another generated dialog is open".into())}
            let guard=gate::DialogGuard;let (tx,rx)=oneshot::channel();let owner=window.clone();
            window.run_on_main_thread(move||{let _guard=guard;let result=owner.hwnd().map_err(|_|"native owner unavailable").and_then(|hwnd|root.choose_generated_manual(hwnd).map_err(|_|"cancelled, unsupported or off-root generated folder"));let _=tx.send(result);}).map_err(|_|"native UI thread unavailable")?;
            rx.await.map_err(|_|"native dialog result unavailable")?.map_err(str::to_owned)?
        }else{root.validate_generated_callback().map_err(|_|"generated callback validation refused")?};
        let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;
        let mut d=active.descriptor.lock().map_err(|_|"selected registry unavailable")?;
        return d.selected.finish(draft,chosen)
    }
    #[cfg(not(all(windows,feature="selected-download-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_selected_probe_discard(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:ConfirmRequest)->Result<(),String>{
    if !enabled(&window){return Err("selected download probe unavailable".into())}
    #[cfg(all(windows,feature="selected-download-probe"))]{
        let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;
        let nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;
        let mut d=active.descriptor.lock().map_err(|_|"selected registry unavailable")?;
        return d.selected.discard(&scope,parse_id(&req.token)?)
    }
    #[cfg(not(all(windows,feature="selected-download-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_selected_probe_confirm(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:ConfirmRequest)->Result<String,String>{
    if !enabled(&window){return Err("selected download probe unavailable".into())}
    #[cfg(all(windows,feature="selected-download-probe"))]{
        if !req.confirmed{return Err("explicit held identity confirmation required".into())}
        let scope=gate::scope(&window,&req.session_id,&req.page_epoch,&req.entry_id)?;let active=state.active(scope.session,&scope.owner)?;
        let mut nav=active.nav.lock().await;state.active(scope.session,&scope.owner)?;gate::check(&nav,&active,&scope)?;
        let mut d=active.descriptor.lock().map_err(|_|"selected registry unavailable")?;
        let root=d.selected.claim(&scope,parse_id(&req.token)?,&req.identity,std::time::Instant::now())?;
        let mut jobs=active.handle.jobs.lock().map_err(|_|"queue unavailable")?;
        if jobs.len()>=QUEUE_CAPACITY{return Err("selected transfer history cap".into())}
        if active.closing.is_cancelled(){return Err("session closing".into())}
        let id=Uuid::new_v4();let order=jobs.len();jobs.insert(id,Job{view:JobView{id:id.to_string(),order,name:"selected directory download".into(),direction:"download",target_name:None,state:"queued".into(),bytes:0,total:0,sha256:None,detail:None,local_name:None},token:CancellationToken::new()});
        if let Err(e)=queue(&active.handle,Command::SelectedDownload(id,scope.entry,root)){jobs.remove(&id);return Err(e)}
        nav.cursor_open=false;d.selected.remember(id);return Ok(id.to_string())
    }
    #[cfg(not(all(windows,feature="selected-download-probe")))]{let _=(state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_selected_probe_cancel(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,job_id:String)->Result<(),String>{
    if !enabled(&window){return Err("selected download probe unavailable".into())}
    #[cfg(all(windows,feature="selected-download-probe"))]{
        let owner=cmd_owner(&window)?;let active=state.active(parse_id(&session_id)?,&owner)?;let job=parse_id(&job_id)?;
        active.descriptor.lock().map_err(|_|"selected registry unavailable")?.selected.receipt(job)?;
        let jobs=active.handle.jobs.lock().map_err(|_|"queue unavailable")?;
        jobs.get(&job).ok_or("unknown selected job")?.token.cancel();return Ok(())
    }
    #[cfg(not(all(windows,feature="selected-download-probe")))]{let _=(state,session_id,job_id);Err("unavailable".into())}
}
#[tauri::command]pub async fn sftp_selected_probe_receipt(window:WebviewWindow,state:State<'_,ScopedSftpState>,session_id:String,job_id:String)->Result<bool,String>{
    if !enabled(&window){return Err("selected download probe unavailable".into())}
    #[cfg(all(windows,feature="selected-download-probe"))]{
        let owner=cmd_owner(&window)?;let active=state.active(parse_id(&session_id)?,&owner)?;let job=parse_id(&job_id)?;
        let root=active.descriptor.lock().map_err(|_|"selected registry unavailable")?.selected.receipt(job)?;
        let v=active.handle.jobs.lock().map_err(|_|"queue unavailable")?.get(&job).ok_or("unknown selected job")?.view.clone();
        if v.state!="completed"{return Err("completed generated receipt required".into())}
        let hex=v.sha256.ok_or("receipt SHA missing")?;if hex.len()!=64{return Err("receipt SHA invalid".into())}
        let mut sha=[0u8;32];for (i,b) in sha.iter_mut().enumerate(){*b=u8::from_str_radix(&hex[i*2..i*2+2],16).map_err(|_|"receipt SHA invalid")?}
        return root.generated_receipt(&v.name,v.total,sha).map_err(|_|"generated readback or residue verification failed".into())
    }
    #[cfg(not(all(windows,feature="selected-download-probe")))]{let _=(state,session_id,job_id);Err("unavailable".into())}
}
