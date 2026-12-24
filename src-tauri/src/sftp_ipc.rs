pub mod scoped;
mod native_selection;
#[cfg(all(windows,feature="held-app-probe"))] mod held_transfer;
// Scoped fixture SFTP uses one unchanged worker per registry-owned connection; legacy singleton IPC removed.
// No arbitrary local paths, no upload/mutation/resume commands, opaque remote entry IDs.
use std::{collections::HashMap,path::PathBuf,sync::{Arc,Mutex}};
use serde::Serialize;
use tokio::sync::{mpsc,oneshot};
use tokio_util::sync::CancellationToken;
use uuid::Uuid;
use tac_sftp_core::{DirectoryCursor,LocalPath,RemotePath,RemoteEntry,SftpConnection,ReadOnlySftp,Task,Direction,CollisionPolicy,CommitPolicy,Receipt,TransferProgress};
use super::{source,AppState,get};
type Reply<T>=oneshot::Sender<Result<T,String>>;
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Row{ id:String,name:String,kind:&'static str,size:Option<u64>,size_exact:Option<String>,entry_type:Option<&'static str>,hidden:Option<bool>,mtime:Option<u32>,mode:Option<u32>,uid:Option<u32>,gid:Option<u32> }
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Page{ path:String,#[serde(skip)] exact_path:Option<String>,rows:Vec<Row>,has_more:bool,can_parent:bool,reset:bool }
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub struct JobView{id:String,order:usize,name:String,direction:&'static str,target_name:Option<String>,state:String,bytes:u64,total:u64,sha256:Option<String>,detail:Option<String>,local_name:Option<String>}
struct Job{view:JobView,token:CancellationToken}
type Jobs=Arc<Mutex<HashMap<Uuid,Job>>>;
enum Command{
    List(Target,Reply<Page>),Next(Reply<Page>),
    Download(Uuid,String),Upload(Uuid,LocalPath,String),CloneLive(Reply<bool>),Shutdown(Reply<()>),
    #[cfg(all(windows,feature="descriptor-probe"))]
    DescriptorDownload(Uuid,String,Arc<tac_native_handle_fixture::Fixture>),
    #[cfg(all(windows,feature="selected-download-probe"))]
    SelectedDownload(Uuid,String,Arc<tac_native_handle_fixture::picker::SelectedDirectory>),
    #[cfg(all(windows,feature="held-app-probe"))] HeldBatch(held_transfer::Batch),
}
enum Target{Root,Current,Parent,Entry(String),Stored(RemotePath),#[cfg(all(windows,feature="held-app-probe"))] HeldAddress(RemotePath)}
#[derive(Clone)]
struct Handle{tx:mpsc::Sender<Command>,jobs:Jobs}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
struct Challenge{host:String,port:u16,algorithm:String,fingerprint:String,approval_id:String}
fn safe_path(p:&RemotePath)->String{String::from_utf8_lossy(p.as_bytes()).chars().flat_map(|c|if c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069){c.escape_unicode().collect::<Vec<_>>()}else{vec![c]}).collect()}
fn row(e:&RemoteEntry,id:String)->Row{let mode=e.attrs.permissions;let entry_type=match mode.filter(|m|*m<=0xffff).map(|m|m&0o170000){Some(0o100000)=>Some("file"),Some(0o040000)=>Some("directory"),Some(0o120000)=>Some("symlink"),Some(0o010000|0o020000|0o060000|0o140000)=>Some("other"),_=>None};Row{id,name:e.display_name(),kind:if e.attrs.is_dir(){"directory"}else if e.attrs.is_regular(){"file"}else{"other"},size:e.attrs.size,size_exact:e.attrs.size.map(|n|n.to_string()),entry_type,hidden:Some(e.name.first()==Some(&b'.')),mtime:e.attrs.mtime,mode,uid:e.attrs.uid,gid:e.attrs.gid}}
fn error(e:tac_sftp_core::Error)->String{e.to_string()}
fn update(jobs:&Jobs,id:Uuid,f:impl FnOnce(&mut JobView)){if let Ok(mut j)=jobs.lock(){if let Some(v)=j.get_mut(&id){f(&mut v.view)}}}
async fn page(cursor:&mut DirectoryCursor<'_>,path:&RemotePath,entries:&mut HashMap<String,RemoteEntry>)->Result<Page,String>{
    let result=cursor.next_page().await.map_err(error)?;
    let mut rows=vec![];let mut reset=false;
    if let Some(items)=result.as_ref(){if entries.len()+items.len()>512{entries.clear();reset=true;}for entry in items {let token=Uuid::new_v4().to_string();rows.push(row(entry,token.clone()));entries.insert(token,entry.clone());}}
    Ok(Page{path:safe_path(path),exact_path:crate::profiles::sftp_navigation::exact_path(path),rows,has_more:result.is_some(),can_parent:!path.is_root(),reset})
}
fn resolve(target:Target,current:&RemotePath,entries:&HashMap<String,RemoteEntry>)->Result<RemotePath,String>{
    match target{#[cfg(all(windows,feature="held-app-probe"))] Target::HeldAddress(path)=>Ok(path),Target::Stored(path)=>Ok(path),Target::Root=>RemotePath::absolute(b"/").map_err(error),Target::Current=>Ok(current.clone()),Target::Parent=>current.parent().ok_or("already at root".into()),Target::Entry(id)=>entries.get(&id).filter(|e|e.attrs.is_dir()).map(|e|e.path.clone()).ok_or("invalid or stale directory selection".into())}
}
async fn worker(mut conn:SftpConnection,mut rx:mpsc::Receiver<Command>,jobs:Jobs,root:PathBuf){
    let mut current=RemotePath::absolute(b"/").expect("root path");
    let mut entries=HashMap::<String,RemoteEntry>::new();
    let mut pending=None;
    while let Some(cmd)=match pending.take(){Some(c)=>Some(c),None=>rx.recv().await}{
        match cmd{
            Command::List(target,reply)=>{
                #[cfg(all(windows,feature="held-app-probe"))] if matches!(&target,Target::HeldAddress(_)){let _=reply.send(Err("held address unsupported in path fixture worker".into()));continue}
                let path=match resolve(target,&current,&entries){Ok(p)=>p,Err(e)=>{let _=reply.send(Err(e));continue}};
                let mut cursor=match conn.open_directory(&path).await{Ok(c)=>c,Err(e)=>{let _=reply.send(Err(error(e)));continue}};
                current=path;entries.clear();let mut answer=reply;
                'pages: loop{
                    let result=page(&mut cursor,&current,&mut entries).await;
                    let more=result.as_ref().is_ok_and(|p|p.has_more);
                    let _=answer.send(result);
                    if !more{let _=cursor.close().await;break}
                    loop { match rx.recv().await{
                        Some(Command::CloneLive(reply))=>{let _=reply.send(Ok(cursor.clone_transport_live()));}
                        Some(Command::Next(next))=>{answer=next;break},
                        other=>{let _=cursor.close().await;pending=other;break 'pages}
                    }}
                }
            }
            Command::Next(reply)=>{let _=reply.send(Ok(Page{path:safe_path(&current),exact_path:crate::profiles::sftp_navigation::exact_path(&current),rows:vec![],has_more:false,can_parent:!current.is_root(),reset:false}));}
            Command::Download(id,selected)=>{
                let token=jobs.lock().ok().and_then(|j|j.get(&id).map(|x|x.token.clone()));let Some(token)=token else{continue};
                if token.is_cancelled(){update(&jobs,id,|v|v.state="cancelled".into());continue}
                let Some(entry)=entries.get(&selected).filter(|e|e.attrs.is_regular()).cloned()else{update(&jobs,id,|v|{v.state="failed".into();v.detail=Some("invalid or stale file selection".into())});continue};
                let name=format!("fixture-{}.bin",id);
                let local=match LocalPath::explicit(root.join(&name)){Ok(p)=>p,Err(e)=>{update(&jobs,id,|v|{v.state="failed".into();v.detail=Some(error(e))});continue}};
                update(&jobs,id,|v|{v.name=entry.display_name();v.state="preparing".into();v.local_name=Some(name.clone())});
                let task=Task{direction:Direction::Download{remote:entry.path,local},collision:CollisionPolicy::Refuse,commit:CommitPolicy::LocalOnly};
                let result=conn.execute_task(&task,&token,|p:TransferProgress|update(&jobs,id,|v|{v.state=format!("{:?}",p.stage).to_lowercase();v.bytes=p.bytes;v.total=p.total})).await;
                update(&jobs,id,|v|match result{
                    Ok(Receipt::Completed{bytes,sha256,temp_cleanup})=>{v.state="completed".into();v.bytes=bytes;v.total=bytes;v.sha256=Some(sha256.iter().map(|b|format!("{b:02x}")).collect());if temp_cleanup.is_some(){v.detail=Some("temporary artifact requires explicit inspection".into())}},
                    Ok(Receipt::Skipped)=>v.state="skipped".into(),
                    Err(e)=>{v.state=if e.kind==tac_sftp_core::Error::Cancelled{"cancelled"}else{"failed"}.into();v.detail=Some(e.kind.to_string());if e.temp.is_some(){v.detail=Some(format!("{}; temporary artifact requires explicit inspection",v.detail.as_deref().unwrap_or("")))}}
                });
            }
            Command::Upload(id,local,name)=>{
                let token=jobs.lock().ok().and_then(|j|j.get(&id).map(|x|x.token.clone()));let Some(token)=token else{continue};
                if token.is_cancelled(){update(&jobs,id,|v|v.state="cancelled".into());continue}
                // Only this synthetic fixture's designated upload directory and names.
                if current.as_bytes()!=b"/fixture"{update(&jobs,id,|v|{v.state="failed".into();v.detail=Some("select the synthetic /fixture directory".into())});continue}
                let remote=match current.child(name.as_bytes()){Ok(p)=>p,Err(e)=>{update(&jobs,id,|v|{v.state="failed".into();v.detail=Some(error(e))});continue}};
                update(&jobs,id,|v|v.state="preparing".into());
                let task=Task{direction:Direction::Upload{local,remote},collision:CollisionPolicy::Refuse,commit:CommitPolicy::ExplicitV3NoReplace};
                let result=conn.execute_task(&task,&token,|p:TransferProgress|update(&jobs,id,|v|{v.state=format!("{:?}",p.stage).to_lowercase();v.bytes=p.bytes;v.total=p.total})).await;
                update(&jobs,id,|v|match result{
                    Ok(Receipt::Completed{bytes,sha256,temp_cleanup})=>{v.state="completed".into();v.bytes=bytes;v.total=bytes;v.sha256=Some(sha256.iter().map(|b|format!("{b:02x}")).collect());if temp_cleanup.is_some(){v.detail=Some("temporary artifact requires explicit inspection".into())}},
                    Ok(Receipt::Skipped)=>v.state="skipped".into(),
                    Err(e)=>{v.state=if e.kind==tac_sftp_core::Error::Cancelled{"cancelled"}else{"failed"}.into();v.detail=Some(e.kind.to_string());if e.temp.is_some(){v.detail=Some(format!("{}; temporary artifact requires explicit inspection",v.detail.as_deref().unwrap_or("")))}}
                });
            }
            #[cfg(all(windows,feature="descriptor-probe"))]
            Command::DescriptorDownload(..)=>{},
            #[cfg(all(windows,feature="selected-download-probe"))]
            Command::SelectedDownload(..)=>{},
            #[cfg(all(windows,feature="held-app-probe"))] Command::HeldBatch(batch)=>batch.fail_all(&jobs,"fixture path worker cannot use held transfer"),
            Command::CloneLive(reply)=>{let _=reply.send(Ok(conn.clone_transport_live()));}
            Command::Shutdown(reply)=>{let _=reply.send(conn.close().await.map_err(error));return}
        }
    }
    let _=conn.close().await;
}
async fn browse_worker(mut conn:ReadOnlySftp,mut rx:mpsc::Receiver<Command>,_jobs:Jobs){
    #[cfg(all(windows,feature="descriptor-probe"))]let mut cleanup_unknown=false;
    let mut current=RemotePath::absolute(b"/").expect("root path");let mut entries=HashMap::<String,RemoteEntry>::new();let mut pending=None;
    while let Some(cmd)=match pending.take(){Some(c)=>Some(c),None=>rx.recv().await}{
        match cmd{
            Command::List(target,reply)=>{
                #[cfg(all(windows,feature="held-app-probe"))] let typed=matches!(&target,Target::HeldAddress(_));
                let path=match resolve(target,&current,&entries){Ok(p)=>p,Err(e)=>{let _=reply.send(Err(e));continue}};
                #[cfg(all(windows,feature="held-app-probe"))] if typed{if conn.check_held_fixture_address(&path).await.is_err(){let _=reply.send(Err("remote folder address invalid or unsupported".into()));continue}}
                let mut cursor=match conn.open_directory(&path).await{Ok(c)=>c,Err(e)=>{let _=reply.send(Err(error(e)));continue}};
                current=path;entries.clear();let mut answer=reply;
                'pages: loop{
                    let result=page(&mut cursor,&current,&mut entries).await;let more=result.as_ref().is_ok_and(|p|p.has_more);let _=answer.send(result);
                    if !more{let _=cursor.close().await;break}
                    loop{match rx.recv().await{Some(Command::CloneLive(reply))=>{let _=reply.send(Ok(cursor.clone_transport_live()));},Some(Command::Next(next))=>{answer=next;break},other=>{let _=cursor.close().await;pending=other;break 'pages}}}
                }
            }
            Command::Next(reply)=>{let _=reply.send(Ok(Page{path:safe_path(&current),exact_path:crate::profiles::sftp_navigation::exact_path(&current),rows:vec![],has_more:false,can_parent:!current.is_root(),reset:false}));}
            Command::Download(..)|Command::Upload(..)=>{ /* Default typed actor cannot use these. */ }
            #[cfg(all(windows,feature="descriptor-probe"))]
            Command::DescriptorDownload(id,selected,root)=>{
                if cleanup_unknown{update(&_jobs,id,|v|{v.state="cleanup-unknown".into();v.detail=Some("prior descriptor outcome uncertain".into())})}
                else{cleanup_unknown=descriptor_download(&mut conn,&entries,&_jobs,id,selected,root).await;}
            }
            #[cfg(all(windows,feature="selected-download-probe"))]
            Command::SelectedDownload(id,selected,root)=>{
                if cleanup_unknown{update(&_jobs,id,|v|{v.state="cleanup-unknown".into();v.detail=Some("prior local descriptor outcome uncertain; no retry".into())})}
                else{cleanup_unknown=selected_download(&mut conn,&entries,&_jobs,id,selected,root).await;}
            }
            #[cfg(all(windows,feature="held-app-probe"))]
            Command::HeldBatch(batch)=>{if cleanup_unknown{batch.fail_all(&_jobs,"prior cleanup uncertain; no retry")}else{cleanup_unknown=held_transfer::run(&mut conn,&current,&entries,&_jobs,batch).await;}}
            Command::CloneLive(reply)=>{let _=reply.send(Ok(conn.clone_transport_live()));}
            Command::Shutdown(reply)=>{
                let result=conn.close().await.map_err(error);
                #[cfg(all(windows,feature="descriptor-probe"))]
                let result=if cleanup_unknown{Err("descriptor cleanup uncertain; inspect, no retry".into())}else{result};
                let _=reply.send(result);return
            }
        }
    }
    let _=conn.close().await;
}
fn queue(h:&Handle,c:Command)->Result<(),String>{h.tx.try_send(c).map_err(|_|"SFTP queue full or closed".into())}
async fn request_page(h:&Handle,c:impl FnOnce(Reply<Page>)->Command)->Result<Page,String>{let (tx,rx)=oneshot::channel();queue(h,c(tx))?;rx.await.map_err(|_|"SFTP actor closed")?}



#[cfg(all(windows,feature="descriptor-probe"))]
async fn descriptor_download(conn:&mut ReadOnlySftp,entries:&HashMap<String,RemoteEntry>,jobs:&Jobs,id:Uuid,selected:String,root:Arc<tac_native_handle_fixture::Fixture>)->bool{
    use tac_native_handle_fixture::Fault;
    let token=jobs.lock().ok().and_then(|j|j.get(&id).map(|x|x.token.clone()));
    let Some(token)=token else{return false};
    let fail=|state:&str,detail:&str|update(jobs,id,|v|{v.state=state.into();v.detail=Some(detail.into())});
    if token.is_cancelled(){fail("cancelled","before native temp creation");return false}
    let Some(entry)=entries.get(&selected).filter(|e|e.attrs.is_regular()&&matches!(e.path.as_bytes(),b"/fixture/sample.bin"|b"/fixture/slow.bin")).cloned()else{fail("failed","unsupported or stale regular fixture selection");return false};
    let name=entry.display_name();
    update(jobs,id,|v|{v.state="preparing".into();v.name=name.clone()});
    let mut target=match root.target(&name){Ok(t)=>t,Err(_)=>{fail("failed","native temp creation failed");return true}};
    let temp=match root.synthetic_leaf_path(target.temp_name()){Ok(p)=>p,Err(_)=>{fail("cleanup-unknown","native temp identity unavailable");return true}};
    let result=conn.read_descriptor_fixture(&entry,&token,|bytes,offset,total|{
        target.append(bytes).map_err(|_|tac_sftp_core::Error::Integrity)?;
        update(jobs,id,|v|{v.state="transferring".into();v.bytes=offset;v.total=total});Ok(())
    }).await;
    let (size,hash)=match result{Ok(x)=>x,Err(e)=>{
        let ok=target.cancel().is_ok()&&!temp.exists();
        if !ok{fail("cleanup-unknown","native temp cleanup unconfirmed");return true}
        fail(if e==tac_sftp_core::Error::Cancelled{"cancelled"}else{"failed"},"remote read interrupted; owned temp absent");return false
    }};
    if let Err(_)=target.verify(size,hash){
        let ok=target.cancel().is_ok()&&!temp.exists();
        if !ok{fail("cleanup-unknown","verification failed and cleanup uncertain");return true}
        fail("failed","same-handle verification failed; owned temp absent");return false
    }
    match target.commit(token.is_cancelled()){
        Ok(())=>{
            let verified=root.source(&name).and_then(|mut s|{if s.len()!=size{return Err(Fault::Integrity)}s.verify(hash)}).is_ok()&&!temp.exists();
            if !verified{fail("cleanup-unknown","publication performed; final readback or residue check uncertain, do not retry");return true}
            update(jobs,id,|v|{v.state="completed".into();v.bytes=size;v.total=size;v.sha256=Some(hash.iter().map(|b|format!("{b:02x}")).collect());v.detail=Some("exclusive native commit, same-handle readback, temp absent".into())});false
        },
        Err(Fault::Collision) if !temp.exists()=>{
            let original=root.source(&name).and_then(|mut s|{if s.len()!=size{return Err(Fault::Integrity)}s.verify(hash)}).is_ok();
            if original{fail("failed","native collision; original unchanged exact hash, temp absent");false}else{fail("cleanup-unknown","native collision original verification uncertain");true}
        },
        Err(Fault::Cancelled) if !temp.exists()=>{fail("cancelled","before commit; owned temp absent");false},
        Err(_)=>{fail("cleanup-unknown","native publication outcome uncertain; do not retry or delete");true}
    }
}

#[cfg(all(windows,feature="selected-download-probe"))]
async fn selected_download(conn:&mut ReadOnlySftp,entries:&HashMap<String,RemoteEntry>,jobs:&Jobs,id:Uuid,selected:String,root:Arc<tac_native_handle_fixture::picker::SelectedDirectory>)->bool{
    use tac_native_handle_fixture::Fault;
    let Some(token)=jobs.lock().ok().and_then(|j|j.get(&id).map(|x|x.token.clone())) else{return false};
    let fail=|state:&str,detail:&str|update(jobs,id,|v|{v.state=state.into();v.detail=Some(detail.into())});
    if token.is_cancelled(){fail("cancelled","before local descriptor creation");return false}
    let Some(entry)=entries.get(&selected).filter(|e|e.attrs.is_regular()).cloned()else{fail("failed","regular actor-owned entry required");return false};
    let Ok(name)=std::str::from_utf8(&entry.name)else{fail("failed","local UTF-8 leaf unavailable");return false};
    let name=name.to_owned();
    update(jobs,id,|v|{v.name=entry.display_name();v.state="preparing".into()});
    let mut target=match root.begin_write(&name){
        Ok(t)=>t,Err(Fault::InvalidLeaf)=>{fail("failed","unsafe local leaf refused before native open");return false},
        Err(_)=>{fail("cleanup-unknown","local exclusive create outcome uncertain; no automatic retry");return true}
    };
    let read=conn.read_selected_regular(&entry,&token,|bytes,offset,total|{
        target.append(bytes).map_err(|_|tac_sftp_core::Error::Integrity)?;
        update(jobs,id,|v|{v.state="transferring".into();v.bytes=offset;v.total=total});Ok(())
    }).await;
    let (size,hash)=match read{Ok(v)=>v,Err(e)=>{
        if target.cancel().is_err(){fail("cleanup-unknown","owned local temp cleanup uncertain");return true}
        fail(if e==tac_sftp_core::Error::Cancelled{"cancelled"}else{"failed"},"remote read failed; no local publication, handle cleanup acknowledged");return false
    }};
    if target.verify(size,hash).is_err(){
        if target.cancel().is_err(){fail("cleanup-unknown","verification and local cleanup uncertain");return true}
        fail("failed","same-handle local verification refused");return false
    }
    match target.commit(token.is_cancelled()){
        Ok(())=>{update(jobs,id,|v|{v.state="completed".into();v.bytes=size;v.total=size;v.sha256=Some(hash.iter().map(|b|format!("{b:02x}")).collect());v.detail=Some("same opened handle verified and exclusive local commit acknowledged".into())});false}
        Err(Fault::Collision)=>{fail("failed","local target collision; no overwrite and owned temp cleanup acknowledged");false}
        Err(Fault::Cancelled)=>{fail("cancelled","before commit; owned temp cleanup acknowledged");false}
        Err(_)=>{fail("cleanup-unknown","local commit or cleanup uncertain; no reopen, no retry");true}
    }
}

#[cfg(test)]
mod loaded_metadata_tests{
 use super::*;
 #[test]
 fn exact_remote_metadata_optional_and_numeric(){
    let mut entry=RemoteEntry{path:RemotePath::absolute(b"/.synthetic").unwrap(),name:b".synthetic".to_vec(),attrs:Default::default()};
    let id="10000000-0000-4000-8000-000000000001".to_string();
    let unknown=row(&entry,id.clone());
    assert_eq!(unknown.hidden,Some(true));assert!(unknown.entry_type.is_none());assert!(unknown.size_exact.is_none());assert!(unknown.mtime.is_none());assert!(unknown.mode.is_none());assert!(unknown.uid.is_none());assert!(unknown.gid.is_none());
    entry.attrs.size=Some(u64::MAX);entry.attrs.mtime=Some(1_700_000_000);entry.attrs.permissions=Some(0o120777);entry.attrs.uid=Some(1001);entry.attrs.gid=Some(1002);
    let link=row(&entry,id.clone());
    assert_eq!(link.id,id);assert_eq!(link.kind,"other");assert_eq!(link.entry_type,Some("symlink"));assert_eq!(link.size_exact.as_deref(),Some("18446744073709551615"));assert_eq!(link.mtime,Some(1_700_000_000));assert_eq!(link.mode,Some(0o120777));assert_eq!(link.uid,Some(1001));assert_eq!(link.gid,Some(1002));
    let value=serde_json::to_value(&link).unwrap();assert_eq!(value["sizeExact"],"18446744073709551615");assert_eq!(value["entryType"],"symlink");
    entry.attrs.permissions=Some(0o100640);let file=row(&entry,id.clone());assert_eq!(file.entry_type,Some("file"));assert_eq!(file.kind,"file");assert_eq!(file.mode,Some(0o100640));
    entry.attrs.permissions=Some(0o040750);let dir=row(&entry,id);assert_eq!(dir.entry_type,Some("directory"));assert_eq!(dir.kind,"directory");
 }
}
