// Compile-gated generated application IPC. Normal builds expose unavailable.
// Native path never crosses IPC; current v79 owner lease is mandatory.
use super::*;
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct RootRequest{session_id:String,expected_lease:String,confirmed:bool}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct RootConfirm{session_id:String,expected_lease:String,token:String,identity:String,confirmed:bool}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Navigate{session_id:String,expected_lease:String,root_id:String,local_epoch:String,action:String,entry_id:Option<String>,address:Option<String>}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct TransferReviewRequest{session_id:String,expected_lease:String,root_id:String,local_epoch:String,page_epoch:String,direction:String,ids:Vec<String>}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct TransferConfirm{session_id:String,expected_lease:String,root_id:String,local_epoch:String,page_epoch:String,token:String,confirmed:bool}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Discard{session_id:String,expected_lease:String,token:String}
#[derive(Deserialize)]#[serde(deny_unknown_fields,rename_all="camelCase")]pub struct RemoteAddress{session_id:String,expected_lease:String,page_epoch:String,address:String}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct RootReview{token:String,leaf:String,identity:String,generated:bool}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct LocalRow{id:String,name:String,kind:&'static str,size:Option<u64>}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct LocalPage{root_id:String,local_epoch:String,address:String,rows:Vec<LocalRow>,truncated:bool,can_parent:bool,skipped:usize,upload_available:bool}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct TransferReview{token:String,direction:&'static str,names:Vec<String>,no_overwrite:bool}
pub(super) fn enabled(window:&WebviewWindow)->bool{
    cfg!(all(windows,feature="held-app-probe"))&&cmd_owner(window).is_ok()&&crate::ordinary_probe_sftp_port(window.clone()).is_some()&&
    std::env::var("TAC_G03_HELD_APP_PROBE").as_deref()==Ok("1")
}
#[tauri::command]pub fn held_supported(window:WebviewWindow)->bool{enabled(&window)}

#[cfg(all(windows,feature="held-app-probe"))]
mod gate{
    use super::*;
    use std::time::Instant;
    use tac_native_handle_fixture::{picker::SelectedDirectory,held_folder::{HeldFolder,Kind,Location,Page,MAX_SELECTION},Source};
    use crate::sftp_ipc::held_transfer::Batch;
    const TTL:Duration=Duration::from_secs(120);
    static DIALOG_OPEN:std::sync::atomic::AtomicBool=std::sync::atomic::AtomicBool::new(false);
    struct DialogGuard;impl Drop for DialogGuard{fn drop(&mut self){DIALOG_OPEN.store(false,Ordering::Release);}}
    pub(super) struct Draft{token:Uuid,lease:Uuid,expires:Instant,selected:SelectedDirectory}
    struct Ready{id:Uuid,lease:Uuid,folder:HeldFolder,epoch:Uuid}
    enum Selection{Upload(Vec<(String,Source)>),Download(Vec<(String,String)>,Location)}
    struct Plan{token:Uuid,lease:Uuid,root:Uuid,local:Uuid,remote:Uuid,path:String,expires:Instant,selection:Selection}
    #[derive(Default)]pub(in crate::sftp_ipc::scoped) struct LocalState{pending:Option<Uuid>,draft:Option<Draft>,ready:Option<Ready>,plan:Option<Plan>}
    impl LocalState{
        pub(in crate::sftp_ipc::scoped) fn has_pending_review(&self)->bool{self.pending.is_some()||self.draft.is_some()||self.plan.is_some()}
        pub(in crate::sftp_ipc::scoped) fn invalidate_reviews(&mut self){self.pending=None;self.draft=None;self.plan=None;}
        pub(in crate::sftp_ipc::scoped) fn clear(&mut self){self.pending=None;self.draft=None;self.ready=None;self.plan=None}
        pub(super) fn reserve_root(&mut self)->Uuid{self.draft=None;self.plan=None;let v=Uuid::new_v4();self.pending=Some(v);v}
        pub(super) fn finish_root(&mut self,d:Draft)->Result<RootReview,String>{
            if self.pending!=Some(d.token)||Instant::now()>=d.expires{return Err("stale or expired folder callback".into())}
            self.pending=None;let(leaf,identity)=d.selected.review(d.token).map_err(|_|"folder identity unavailable")?;
            let result=RootReview{token:d.token.to_string(),leaf,identity,generated:true};self.draft=Some(d);Ok(result)
        }
        pub(super) fn confirm_root(&mut self,lease:Uuid,token:Uuid,identity:&str)->Result<LocalPage,String>{
            let d=self.draft.as_ref().ok_or("no folder review")?;
            if d.token!=token||d.lease!=lease{return Err("foreign folder review".into())}
            let d=self.draft.take().ok_or("folder review consumed")?;
            if Instant::now()>=d.expires{return Err("folder review expired".into())}
            let (_,actual)=d.selected.review(token).map_err(|_|"folder identity unavailable")?;
            if actual!=identity{return Err("folder review identity changed".into())}
            let mut folder=d.selected.into_held_folder().map_err(|_|"held directory unavailable")?;
            let page=folder.refresh().map_err(|_|"held folder listing unavailable")?;let id=Uuid::new_v4();
            self.plan=None;self.ready=Some(Ready{id,lease,folder,epoch:page.epoch});Ok(render(id,page))
        }
        fn current(&mut self,lease:Uuid,id:Uuid,epoch:Uuid)->Result<&mut Ready,String>{
            self.ready.as_mut().filter(|r|r.lease==lease&&r.id==id&&r.epoch==epoch).ok_or("stale local folder generation".into())
        }
        pub(super) fn navigate(&mut self,lease:Uuid,id:Uuid,epoch:Uuid,action:&str,entry:Option<Uuid>,address:Option<&str>)->Result<LocalPage,String>{
            self.current(lease,id,epoch)?;self.plan=None;let r=self.current(lease,id,epoch)?;
            let page=match(action,entry,address){("refresh",None,None)=>r.folder.refresh(),("parent",None,None)=>r.folder.parent(epoch),("enter",Some(row),None)=>r.folder.enter(epoch,row),("address",None,Some(value))=>r.folder.navigate_address(epoch,value),_=>return Err("invalid local navigation".into())}.map_err(|_|"local folder address invalid or unavailable")?;
            r.epoch=page.epoch;Ok(render(id,page))
        }
        pub(super) fn prepare(&mut self,lease:Uuid,root:Uuid,local:Uuid,remote:Uuid,path:String,direction:&str,ids:&[String],labels:&HashMap<String,String>)->Result<TransferReview,String>{
            if ids.is_empty()||ids.len()>MAX_SELECTION||ids.iter().collect::<HashSet<_>>().len()!=ids.len(){return Err("invalid transfer selection count or duplicate".into())}
            if path!="/fixture"{return Err("generated transfer requires /fixture".into())}
            self.current(lease,root,local)?;self.plan=None;let r=self.current(lease,root,local)?;
            let (selection,names,direction)=match direction{
                "upload"=>{let native_ids=ids.iter().map(|v|parse_id(v)).collect::<Result<Vec<_>,_>>()?;
                    let items=r.folder.sources(local,&native_ids).map_err(|_|"selected local files changed or unsafe")?;
                    if items.iter().any(|(name,_)|!name.starts_with("upload-held-")){return Err("generated upload sources only".into())}
                    let names=items.iter().map(|(name,_)|name.clone()).collect();(Selection::Upload(items),names,"upload")},
                "download"=>{let items=ids.iter().map(|id|{parse_id(id)?;let name=labels.get(id).ok_or("stale/nonregular remote selection")?;Ok((id.clone(),name.clone()))}).collect::<Result<Vec<_>,String>>()?;
                    let names=items.iter().map(|(_,name)|name.clone()).collect();
                    let dest=r.folder.destination(local).map_err(|_|"held destination unavailable")?;(Selection::Download(items,dest),names,"download")},
                _=>return Err("invalid transfer direction".into())
            };
            let token=Uuid::new_v4();self.plan=Some(Plan{token,lease,root,local,remote,path,expires:Instant::now()+TTL,selection});
            Ok(TransferReview{token:token.to_string(),direction,names,no_overwrite:true})
        }
        pub(super) fn claim(&mut self,lease:Uuid,root:Uuid,local:Uuid,remote:Uuid,token:Uuid)->Result<Prepared,String>{
            self.current(lease,root,local)?;
            let p=self.plan.as_ref().ok_or("no transfer review")?;
            if(p.lease,p.root,p.local,p.remote,p.token)!=(lease,root,local,remote,token){return Err("foreign/stale transfer review".into())}
            let p=self.plan.take().unwrap();if Instant::now()>=p.expires{return Err("transfer review expired".into())}
            Ok(Prepared{path:p.path,selection:p.selection})
        }
        pub(super) fn discard(&mut self,lease:Uuid,token:Uuid)->Result<(),String>{
            if self.pending==Some(token){self.pending=None;return Ok(())}
            if self.draft.as_ref().is_some_and(|d|d.lease==lease&&d.token==token){self.draft=None;return Ok(())}
            if self.plan.as_ref().is_some_and(|p|p.lease==lease&&p.token==token){self.plan=None;return Ok(())}
            Err("foreign or expired held review".into())
        }
    }
    fn render(id:Uuid,p:Page)->LocalPage{
        LocalPage{root_id:id.to_string(),local_epoch:p.epoch.to_string(),address:p.address,rows:p.rows.into_iter().map(|r|LocalRow{id:r.id.to_string(),name:r.name,kind:if r.kind==Kind::File{"file"}else{"directory"},size:r.size}).collect(),truncated:p.truncated,can_parent:p.can_parent,skipped:p.skipped,upload_available:false}
    }
    pub(super) struct Prepared{path:String,selection:Selection}
    impl Prepared{
        fn descriptions(&self)->Vec<(String,&'static str)>{match &self.selection{Selection::Upload(v)=>v.iter().map(|(n,_)|(n.clone(),"upload")).collect(),Selection::Download(v,_)=>v.iter().map(|(_,n)|(n.clone(),"download")).collect()}}
        fn batch(self,ids:&[Uuid])->Batch{match self.selection{
            Selection::Upload(v)=>Batch::Upload{path:self.path,items:ids.iter().copied().zip(v).map(|(id,(n,s))|(id,n,s)).collect()},
            Selection::Download(v,destination)=>Batch::Download{path:self.path,items:ids.iter().copied().zip(v).map(|(id,(entry,_))|(id,entry)).collect(),destination}
        }}
    }
    pub(super) fn queue_prepared(active:&Active,p:Prepared)->Result<Vec<String>,String>{
        let labels=p.descriptions();let mut jobs=active.handle.jobs.lock().map_err(|_|"transfer queue unavailable")?;
        if active.closing.is_cancelled(){return Err("session closing".into())}
        if jobs.values().any(|j|j.view.state=="cleanup-unknown"){return Err("prior cleanup uncertain; no retry".into())}
        if jobs.len()+labels.len()>QUEUE_CAPACITY{return Err("transfer history cap; reconnect after inspection".into())}
        let start=jobs.len();let ids:Vec<_>=labels.iter().map(|_|Uuid::new_v4()).collect();
        for(i,(id,(name,direction)))in ids.iter().zip(labels).enumerate(){jobs.insert(*id,Job{view:JobView{id:id.to_string(),order:start+i,name:name.clone(),direction,target_name:Some(name),state:"queued".into(),bytes:0,total:0,sha256:None,detail:None,local_name:None},token:CancellationToken::new()});}
        if let Err(e)=queue(&active.handle,Command::HeldBatch(p.batch(&ids))){for id in &ids{jobs.remove(id);}return Err(e)}
        Ok(ids.iter().map(Uuid::to_string).collect())
    }
    pub(super) fn active_scope(window:&WebviewWindow,state:&ScopedSftpState,session:&str,lease:&str)->Result<(Uuid,Uuid,String,ActiveUse),String>{
        if !enabled(window){return Err("held folder candidate unavailable".into())}
        let owner=cmd_owner(window)?;let id=parse_id(session)?;let epoch=parse_id(lease)?;
        let a=state.active_epoch(id,&owner,Some(lease))?;
        if a.root.is_some()||a.closing.is_cancelled(){return Err("generated ordinary-shaped actor required".into())}Ok((id,epoch,owner,a))
    }
    pub(super) async fn prepare_root(window:WebviewWindow,state:&ScopedSftpState,req:RootRequest)->Result<RootReview,String>{
        if !req.confirmed{return Err("explicit folder selection required".into())}
        let (id,lease,owner,a)=active_scope(&window,state,&req.session_id,&req.expected_lease)?;
        if a.handle.jobs.lock().map_err(|_|"queue unavailable")?.values().any(|j|!matches!(j.view.state.as_str(),"completed"|"failed"|"cancelled"|"skipped")){return Err("finish or inspect prior transfers first".into())}
        let token=a.held.lock().map_err(|_|"held local state unavailable")?.reserve_root();
        let selected=tokio::task::spawn_blocking(move||->Result<SelectedDirectory,String>{let root=SelectedDirectory::generated_callback().map_err(|_|"generated folder unavailable")?;root.seed_generated_held_folder().map_err(|_|"generated source setup failed")?;Ok(root)}).await.map_err(|_|"folder worker failed")??;
        // Optional explicit manual generated-only native picker. Never selects
        // real user root in this candidate; do not run automatically.
        if std::env::var("TAC_G03_HELD_MANUAL").as_deref()==Ok("1"){
            if DIALOG_OPEN.compare_exchange(false,true,Ordering::AcqRel,Ordering::Acquire).is_err(){return Err("generated folder picker already open".into())}let guard=DialogGuard;let (tx,rx)=oneshot::channel();let owner_window=window.clone();
            window.run_on_main_thread(move||{let _guard=guard;let result=owner_window.hwnd().map_err(|_|"native owner unavailable").and_then(|h|selected.choose_generated_manual(h).map_err(|_|"generated folder selection refused"));let _=tx.send((selected,result));}).map_err(|_|"native picker thread unavailable")?;
            let(selected,result)=rx.await.map_err(|_|"picker result unavailable")?;if !result?{return Err("folder selection cancelled".into())}
            state.active(id,&owner)?;let mut local=a.held.lock().map_err(|_|"held local state unavailable")?;return local.finish_root(Draft{token,lease,expires:Instant::now()+TTL,selected})
        }
        state.active(id,&owner)?;let mut local=a.held.lock().map_err(|_|"held local state unavailable")?;
        local.finish_root(Draft{token,lease,expires:Instant::now()+TTL,selected})
    }
    #[cfg(test)]
    mod tests{
        use super::*;
        fn local()->(LocalState,Uuid,LocalPage){
            let mut state=LocalState::default();let lease=Uuid::new_v4();let token=state.reserve_root();let selected=SelectedDirectory::generated_callback().unwrap();selected.seed_generated_held_folder().unwrap();
            let r=state.finish_root(Draft{token,lease,expires:Instant::now()+TTL,selected}).unwrap();
            assert!(state.confirm_root(Uuid::new_v4(),token,&r.identity).is_err());
            let page=state.confirm_root(lease,token,&r.identity).unwrap();assert!(state.confirm_root(lease,token,&r.identity).is_err());assert_eq!(page.rows.len(),2);(state,lease,page)
        }
        #[test]fn held_scope_review_replay_many_claim_and_stale(){
            let(mut state,lease,page)=local();let root=parse_id(&page.root_id).unwrap();let local=parse_id(&page.local_epoch).unwrap();let remote=Uuid::new_v4();let ids:Vec<_>=page.rows.iter().map(|r|r.id.clone()).collect();
            assert!(state.prepare(lease,root,local,remote,"/other".into(),"upload",&ids,&HashMap::new()).is_err());
            assert!(state.prepare(lease,root,local,remote,"/fixture".into(),"upload",&vec![ids[0].clone();33],&HashMap::new()).is_err());
            let review=state.prepare(lease,root,local,remote,"/fixture".into(),"upload",&ids,&HashMap::new()).unwrap();let token=parse_id(&review.token).unwrap();assert_eq!(review.names.len(),2);
            assert!(state.claim(Uuid::new_v4(),root,local,remote,token).is_err());assert!(state.claim(lease,root,local,Uuid::new_v4(),token).is_err());
            let p=state.claim(lease,root,local,remote,token).unwrap();assert_eq!(p.descriptions().len(),2);drop(p);assert!(state.claim(lease,root,local,remote,token).is_err());
            let review=state.prepare(lease,root,local,remote,"/fixture".into(),"upload",&ids,&HashMap::new()).unwrap();let old=parse_id(&review.token).unwrap();assert!(state.navigate(lease,root,local,"address",None,Some("C:\\private")).is_err());let fresh=state.navigate(lease,root,local,"address",None,Some("/")).unwrap();assert_eq!(fresh.address,"/");let fresh_epoch=parse_id(&fresh.local_epoch).unwrap();assert_ne!(fresh_epoch,local);assert!(state.claim(lease,root,local,remote,old).is_err());
            assert!(state.navigate(lease,root,fresh_epoch,"parent",None,None).is_err());
            let labels=HashMap::from([(Uuid::new_v4().to_string(),"sample.bin".into()),(Uuid::new_v4().to_string(),"slow.bin".into())]);let remote_ids=labels.keys().cloned().collect::<Vec<_>>();
            let p=state.prepare(lease,root,fresh_epoch,remote,"/fixture".into(),"download",&remote_ids,&labels).unwrap();let t=parse_id(&p.token).unwrap();state.discard(lease,t).unwrap();assert!(state.claim(lease,root,fresh_epoch,remote,t).is_err());state.clear();
        }
        #[tokio::test]
        #[ignore="generated fixture executable required; no normal app or user vault"]
        async fn generated_app_actor_held_multi_transfer(){
            use std::{process::{Command as Process,Child},os::windows::process::CommandExt,time::Duration};

            struct Stop(Child);impl Drop for Stop{fn drop(&mut self){let _=self.0.kill();let _=self.0.wait();}}
            let exe=PathBuf::from(std::env::var_os("TAC_HELD_FIXTURE_EXE").expect("generated fixture executable"));
            let expected_exe=std::path::Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap().parent().unwrap().join("fixture-bin").join("tac-g04-fixture.exe");assert_eq!(exe,expected_exe);assert!(exe.is_file());
            let temp=std::env::temp_dir().join(format!("tac-held-app-actor-{}",Uuid::new_v4()));std::fs::create_dir(&temp).unwrap();let port_file=temp.join("generated-port.txt");
            let child=Process::new(&exe).env("TAC_G04_HELD_HARDLINK_PROBE","1").args(["--port-file",port_file.to_str().unwrap(),"--lifetime-seconds","60","--delay-ms","5"]).creation_flags(0x08000000).spawn().unwrap();let _stop=Stop(child);
            let deadline=Instant::now()+Duration::from_secs(10);
            let port=loop{if let Ok(v)=std::fs::read_to_string(&port_file){if let Ok(p)=v.trim().parse::<u16>(){break p}}assert!(Instant::now()<deadline,"generated fixture port unavailable");tokio::time::sleep(Duration::from_millis(20)).await;};
            let trust=TrustStore::open(temp.join("generated-trust.sqlite3")).unwrap();let cfg=||ConnectConfig{endpoint:Endpoint::new("127.0.0.1",port).unwrap(),username:"g04_synthetic".into(),timeout:Duration::from_secs(8),trust_once:None};
            let auth=||AuthMaterial::Password(Zeroizing::new("fixture-only-g04".into()));
            let first=ReadOnlySftp::connect(cfg(),auth(),trust.clone()).await;
            let Err(tac_sftp_core::Error::HostTrust(TrustDecision::Unknown(ch)))=first else{panic!("generated unknown key accepted")};trust.approve(&ch).unwrap();
            let conn=ReadOnlySftp::connect(cfg(),auth(),trust).await.unwrap();assert!(conn.held_upload_available());
            let(tx,rx)=mpsc::channel(QUEUE_CAPACITY);let jobs:Jobs=Arc::new(Mutex::new(HashMap::new()));
            let a=Active{handle:Handle{tx,jobs:jobs.clone()},nav:Arc::new(AsyncMutex::new(Navigation::default())),generated:Arc::new(Mutex::new(Generated::default())),root:None,closing:CancellationToken::new(),operations:Arc::new(AtomicUsize::new(0)),held:Arc::new(Mutex::new(LocalState::default())),held_upload:true,descriptor:Arc::new(Mutex::new(DescriptorState::default()))};
            let worker=tokio::spawn(browse_worker(conn,rx,jobs.clone()));
            let sub=request_page(&a.handle,|r|Command::List(Target::HeldAddress(tac_sftp_core::RemotePath::absolute("/fixture/sub").unwrap()),r)).await.unwrap();
            assert_eq!(sub.path,"/fixture/sub");assert!(sub.rows.iter().any(|r|r.name=="child.txt"));
            assert!(request_page(&a.handle,|r|Command::List(Target::HeldAddress(tac_sftp_core::RemotePath::absolute("/unrelated").unwrap()),r)).await.is_err());
            let current=request_page(&a.handle,|r|Command::List(Target::Current,r)).await.unwrap();assert_eq!(current.path,"/fixture/sub");
            let root_page=request_page(&a.handle,|r|Command::List(Target::HeldAddress(tac_sftp_core::RemotePath::absolute("/").unwrap()),r)).await.unwrap();assert_eq!(root_page.path,"/");
            async fn listed(a:&Active)->HashMap<String,String>{
                let mut p=request_page(&a.handle,|r|Command::List(Target::HeldAddress(tac_sftp_core::RemotePath::absolute("/fixture").unwrap()),r)).await.unwrap();let mut out=HashMap::new();
                loop{out.extend(p.rows.iter().filter(|x|x.kind=="file").map(|x|(x.id.clone(),x.name.clone())));if !p.has_more{break}p=request_page(&a.handle,Command::Next).await.unwrap()}out
            }
            async fn terminal(a:&Active,ids:&[String]){
                let deadline=Instant::now()+Duration::from_secs(20);loop{let done={let j=a.handle.jobs.lock().unwrap();ids.iter().all(|id|j.get(&parse_id(id).unwrap()).is_some_and(|v|matches!(v.view.state.as_str(),"completed"|"cancelled"|"failed"|"skipped"|"cleanup-unknown")))};if done{break}assert!(Instant::now()<deadline,"generated actor job timeout");tokio::time::sleep(Duration::from_millis(10)).await;}
            }
            fn expected(n:usize)->&'static str{match n{32771=>"61b871d065954d0daa592836a6e547744e291d4301e556dc677266e2e7e096f0",65549=>"43447e6c2694b3c9de9369473e432a8672ab8d28df12e36c8ecf3395e4893ca4",131091=>"11eba83d4f8fcfae5bad33ca04d6e096f6f0fc32302fd56bbb624ba8cdccf89f",_=>panic!("unexpected fixed synthetic size")}}
            let (mut local_state,lease,page)=local();let root=parse_id(&page.root_id).unwrap();let local_epoch=parse_id(&page.local_epoch).unwrap();let remote=Uuid::new_v4();let labels=listed(&a).await;
            let local_ids=page.rows.iter().map(|r|r.id.clone()).collect::<Vec<_>>();
            let p=local_state.prepare(lease,root,local_epoch,remote,"/fixture".into(),"upload",&local_ids,&labels).unwrap();let p=local_state.claim(lease,root,local_epoch,remote,parse_id(&p.token).unwrap()).unwrap();let upload_ids=queue_prepared(&a,p).unwrap();terminal(&a,&upload_ids).await;
            {let j=jobs.lock().unwrap();for id in &upload_ids{let v=&j[&parse_id(id).unwrap()].view;assert_eq!(v.state,"completed");let n=if v.name=="upload-held-a.bin"{32771}else{65549};assert_eq!(v.sha256.as_deref(),Some(expected(n)));}}
            let labels=listed(&a).await;assert!(labels.values().any(|v|v=="upload-held-a.bin")&&labels.values().any(|v|v=="upload-held-b.bin"));
            let sample=labels.iter().find(|(_,v)|*v=="sample.bin").unwrap().0.clone();let slow=labels.iter().find(|(_,v)|*v=="slow.bin").unwrap().0.clone();
            let remote=Uuid::new_v4();let p=local_state.prepare(lease,root,local_epoch,remote,"/fixture".into(),"download",&[sample.clone(),slow.clone()],&labels).unwrap();let p=local_state.claim(lease,root,local_epoch,remote,parse_id(&p.token).unwrap()).unwrap();let ids=queue_prepared(&a,p).unwrap();
            let deadline=Instant::now()+Duration::from_secs(15);loop{let cancelled={let j=jobs.lock().unwrap();let slow=&j[&parse_id(&ids[1]).unwrap()];if slow.view.state=="transferring"&&slow.view.bytes>0{slow.token.cancel();true}else{false}};if cancelled{break}assert!(Instant::now()<deadline,"slow generated job never transferred");tokio::time::sleep(Duration::from_millis(5)).await;}
            terminal(&a,&ids).await;{let j=jobs.lock().unwrap();let first=&j[&parse_id(&ids[0]).unwrap()].view;assert_eq!(first.state,"completed");assert_eq!(first.sha256.as_deref(),Some(expected(131091)));assert_eq!(j[&parse_id(&ids[1]).unwrap()].view.state,"cancelled");}
            let page=local_state.navigate(lease,root,local_epoch,"refresh",None,None).unwrap();assert!(page.rows.iter().any(|r|r.name=="sample.bin"));assert!(!page.rows.iter().any(|r|r.name=="slow.bin"||r.name.starts_with(".tac-transfer-")));
            let local_epoch=parse_id(&page.local_epoch).unwrap();let labels=listed(&a).await;let sample=labels.iter().find(|(_,v)|*v=="sample.bin").unwrap().0.clone();let remote=Uuid::new_v4();let p=local_state.prepare(lease,root,local_epoch,remote,"/fixture".into(),"download",&[sample],&labels).unwrap();let p=local_state.claim(lease,root,local_epoch,remote,parse_id(&p.token).unwrap()).unwrap();let ids=queue_prepared(&a,p).unwrap();terminal(&a,&ids).await;assert_eq!(jobs.lock().unwrap()[&parse_id(&ids[0]).unwrap()].view.state,"failed");
            let (tx,rx)=oneshot::channel();queue(&a.handle,Command::Shutdown(tx)).unwrap();rx.await.unwrap().unwrap();worker.await.unwrap();local_state.clear();
            println!("GENERATED APP HELD ACTOR MULTI UPLOAD, DOWNLOAD, ACTIVE CANCEL, COLLISION, HASH PASS");
        }
        #[tokio::test]async fn held_batch_queue_all_or_none_and_cancel_receipts(){
            let(mut state,lease,page)=local();let root=parse_id(&page.root_id).unwrap();let local=parse_id(&page.local_epoch).unwrap();let remote=Uuid::new_v4();let ids:Vec<_>=page.rows.iter().map(|r|r.id.clone()).collect();
            let(tx,mut rx)=mpsc::channel(QUEUE_CAPACITY);let jobs:Jobs=Arc::new(Mutex::new(HashMap::new()));
            let active=Active{handle:Handle{tx,jobs:jobs.clone()},nav:Arc::new(AsyncMutex::new(Navigation::default())),generated:Arc::new(Mutex::new(Generated::default())),root:None,closing:CancellationToken::new(),operations:Arc::new(AtomicUsize::new(0)),held:Arc::new(Mutex::new(LocalState::default())),held_upload:true,descriptor:Arc::new(Mutex::new(DescriptorState::default()))};
            let plan=state.prepare(lease,root,local,remote,"/fixture".into(),"upload",&ids,&HashMap::new()).unwrap();let p=state.claim(lease,root,local,remote,parse_id(&plan.token).unwrap()).unwrap();
            let receipt=queue_prepared(&active,p).unwrap();assert_eq!(receipt.len(),2);assert_eq!(jobs.lock().unwrap().len(),2);let cmd=rx.recv().await.unwrap();assert!(matches!(cmd,Command::HeldBatch(_)));drop(cmd);cancel_jobs(&active);assert!(jobs.lock().unwrap().values().all(|j|j.token.is_cancelled()));
            active.closing.cancel();let plan=state.prepare(lease,root,local,remote,"/fixture".into(),"upload",&ids,&HashMap::new()).unwrap();let p=state.claim(lease,root,local,remote,parse_id(&plan.token).unwrap()).unwrap();assert!(queue_prepared(&active,p).is_err());assert_eq!(jobs.lock().unwrap().len(),2);
        }
    }
}
#[cfg(all(windows,feature="held-app-probe"))]pub(super) use gate::LocalState;

#[tauri::command]pub async fn held_prepare_root(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:RootRequest)->Result<RootReview,String>{
    #[cfg(all(windows,feature="held-app-probe"))]{return gate::prepare_root(window,&state,req).await}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn held_confirm_root(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:RootConfirm)->Result<LocalPage,String>{
    #[cfg(all(windows,feature="held-app-probe"))]{if !req.confirmed{return Err("explicit folder identity confirmation required".into())}
        let(id,lease,owner,a)=gate::active_scope(&window,&state,&req.session_id,&req.expected_lease)?;if a.handle.jobs.lock().map_err(|_|"queue unavailable")?.values().any(|j|!matches!(j.view.state.as_str(),"completed"|"failed"|"cancelled"|"skipped")){return Err("finish or inspect prior transfers first".into())}let token=parse_id(&req.token)?;let held=a.held.clone();let mut result=tokio::task::spawn_blocking(move||held.lock().map_err(|_|"held local state unavailable")?.confirm_root(lease,token,&req.identity)).await.map_err(|_|"local worker failed")??;
        state.active(id,&owner)?;result.upload_available=a.held_upload;return Ok(result)}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn held_navigate(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:Navigate)->Result<LocalPage,String>{
    #[cfg(all(windows,feature="held-app-probe"))]{let(id,lease,owner,a)=gate::active_scope(&window,&state,&req.session_id,&req.expected_lease)?;let root=parse_id(&req.root_id)?;let epoch=parse_id(&req.local_epoch)?;let entry=req.entry_id.as_deref().map(parse_id).transpose()?;let held=a.held.clone();let mut result=tokio::task::spawn_blocking(move||held.lock().map_err(|_|"held local state unavailable")?.navigate(lease,root,epoch,&req.action,entry,req.address.as_deref())).await.map_err(|_|"local worker failed")??;
        state.active(id,&owner)?;result.upload_available=a.held_upload;return Ok(result)}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn held_prepare_transfer(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:TransferReviewRequest)->Result<TransferReview,String>{
    #[cfg(all(windows,feature="held-app-probe"))]{let(id,lease,owner,a)=gate::active_scope(&window,&state,&req.session_id,&req.expected_lease)?;let root=parse_id(&req.root_id)?;let local=parse_id(&req.local_epoch)?;let remote=parse_id(&req.page_epoch)?;
        if req.direction=="upload"&&!a.held_upload{return Err("remote hardlink capability not available".into())}let nav=a.nav.lock().await;nav.check(remote)?;let path=nav.exact_path.clone().ok_or("remote canonical path unavailable")?;let labels=nav.regular_labels.clone();let held=a.held.clone();
        let result=tokio::task::spawn_blocking(move||held.lock().map_err(|_|"held local state unavailable")?.prepare(lease,root,local,remote,path,&req.direction,&req.ids,&labels)).await.map_err(|_|"transfer review worker failed")??;
        state.active(id,&owner)?;return Ok(result)}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn held_confirm_transfer(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:TransferConfirm)->Result<Vec<String>,String>{
    #[cfg(all(windows,feature="held-app-probe"))]{if !req.confirmed{return Err("explicit transfer review confirmation required".into())}
        let(id,lease,owner,a)=gate::active_scope(&window,&state,&req.session_id,&req.expected_lease)?;let root=parse_id(&req.root_id)?;let local=parse_id(&req.local_epoch)?;let remote=parse_id(&req.page_epoch)?;let token=parse_id(&req.token)?;
        let mut nav=a.nav.lock().await;nav.check(remote)?;state.active(id,&owner)?;
        let p=a.held.lock().map_err(|_|"held local state unavailable")?.claim(lease,root,local,remote,token)?;
        let result=gate::queue_prepared(&a,p)?;nav.cursor_open=false;return Ok(result)}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn held_discard(window:WebviewWindow,state:State<'_,ScopedSftpState>,req:Discard)->Result<(),String>{
    #[cfg(all(windows,feature="held-app-probe"))]{let(_,lease,_,a)=gate::active_scope(&window,&state,&req.session_id,&req.expected_lease)?;let result=a.held.lock().map_err(|_|"held local state unavailable")?.discard(lease,parse_id(&req.token)?);return result}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,req);Err("unavailable".into())}
}
#[tauri::command]pub async fn held_remote_address(window:WebviewWindow,state:State<'_,ScopedSftpState>,profiles:State<'_,crate::profiles::ProfileStore>,req:RemoteAddress)->Result<ScopedPage,String>{
    #[cfg(all(windows,feature="held-app-probe"))]{let (id,_,owner,a)=gate::active_scope(&window,&state,&req.session_id,&req.expected_lease)?;let epoch=parse_id(&req.page_epoch)?;if !matches!(req.address.as_str(),"/"|"/fixture"|"/fixture/sub"){return Err("remote folder address unavailable".into())}let path=tac_sftp_core::RemotePath::absolute(req.address.as_bytes()).map_err(error)?;let mut nav=a.nav.lock().await;nav.check(epoch)?;return navigate_under_lock(&state,&profiles,&a,&mut nav,id,&owner,Target::HeldAddress(path)).await}
    #[cfg(not(all(windows,feature="held-app-probe")))]{let _=(window,state,profiles,req);Err("unavailable".into())}
}
