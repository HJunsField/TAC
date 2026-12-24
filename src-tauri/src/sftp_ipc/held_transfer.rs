// Generated authenticated held-folder actor bridge. No ordinary server or
// renderer filename/path authority. One queue command owns all claimed handles.
use super::*;
use tac_native_handle_fixture::{held_folder::Location,Source,Fault};
use tac_sftp_core::{Error,HeldSource};
pub(super) enum Batch{
    Upload{path:String,items:Vec<(Uuid,String,Source)>},
    Download{path:String,items:Vec<(Uuid,String)>,destination:Location},
}
impl Batch{
    fn ids(&self)->Vec<Uuid>{match self{Self::Upload{items,..}=>items.iter().map(|(id,_,_)|*id).collect(),Self::Download{items,..}=>items.iter().map(|(id,_)|*id).collect()}}
    pub(super) fn fail_all(&self,jobs:&Jobs,detail:&str){for id in self.ids(){update(jobs,id,|v|{v.state="failed".into();v.detail=Some(detail.into())})}}
}
struct NativeHeld(Source);
impl HeldSource for NativeHeld{
    fn size(&self)->u64{self.0.len()}
    fn read_chunk(&mut self,b:&mut[u8])->Result<usize,Error>{self.0.read_chunk(b).map_err(|_|Error::SourceChanged)}
    fn verify(&mut self,sha:[u8;32])->Result<(),Error>{self.0.verify(sha).map_err(|_|Error::SourceChanged)}
}
fn mark(jobs:&Jobs,id:Uuid,state:&str,detail:&str){update(jobs,id,|v|{v.state=state.into();v.detail=Some(detail.into())})}
fn token(jobs:&Jobs,id:Uuid)->Option<CancellationToken>{jobs.lock().ok()?.get(&id).map(|j|j.token.clone())}
fn done(jobs:&Jobs,id:Uuid,bytes:u64,sha:[u8;32]){update(jobs,id,|v|{v.state="completed".into();v.bytes=bytes;v.total=bytes;v.sha256=Some(sha.iter().map(|b|format!("{b:02x}")).collect())})}
pub(super) async fn run(conn:&mut ReadOnlySftp,current:&RemotePath,entries:&HashMap<String,RemoteEntry>,jobs:&Jobs,batch:Batch)->bool{
    let expected=match &batch{Batch::Upload{path,..}|Batch::Download{path,..}=>path};
    if current.as_bytes()!=expected.as_bytes()||expected!="/fixture"{batch.fail_all(jobs,"stale or unsupported generated remote directory");return false}
    let mut unknown=false;
    match batch{
        Batch::Upload{items,..}=>{
            // Validate every destination basename before creating any remote object.
            if items.iter().any(|(_,name,_)|!name.starts_with("upload-held-")||current.child(name.as_bytes()).is_err()){
                for (id,_,_) in items{mark(jobs,id,"failed","invalid generated upload leaf")}return false
            }
            for (id,name,src) in items{
                if unknown{mark(jobs,id,"cleanup-unknown","prior held transfer uncertain; no retry");continue}
                let Some(token)=token(jobs,id) else{continue};
                if token.is_cancelled(){mark(jobs,id,"cancelled","before remote creation");continue}
                let Ok(remote)=current.child(name.as_bytes()) else{mark(jobs,id,"failed","invalid target");continue};
                let result=conn.upload_held_hardlink_fixture(&mut NativeHeld(src),&remote,true,&token,|p|update(jobs,id,|v|{v.state=format!("{:?}",p.stage).to_lowercase();v.bytes=p.bytes;v.total=p.total})).await;
                match result{
                    Ok(Receipt::Completed{bytes,sha256,temp_cleanup:None})=>done(jobs,id,bytes,sha256),
                    Ok(Receipt::Completed{bytes,sha256,temp_cleanup:Some(_)})=>{done(jobs,id,bytes,sha256);mark(jobs,id,"cleanup-unknown","remote publication verified; temporary cleanup pending");unknown=true},
                    Ok(Receipt::Skipped)=>mark(jobs,id,"skipped","destination skipped"),
                    Err(e)=>{unknown=e.temp.is_some()||e.kind==Error::CommitUnknown;mark(jobs,id,if unknown{"cleanup-unknown"}else if e.kind==Error::Cancelled{"cancelled"}else{"failed"},&e.kind.to_string())}
                }
            }
        },
        Batch::Download{items,destination,..}=>{
            let all=items.iter().map(|(id,selected)|entries.get(selected).filter(|e|e.attrs.is_regular()&&e.path.parent().as_ref()==Some(current)).and_then(|e|std::str::from_utf8(&e.name).ok().map(|name|(*id,e.clone(),name.to_owned())))).collect::<Option<Vec<_>>>();
            let Some(all)=all else{for(id,_)in items{mark(jobs,id,"failed","invalid/stale remote regular entry")};return false};
            for(id,entry,name)in all{
                if unknown{mark(jobs,id,"cleanup-unknown","prior held transfer uncertain; no retry");continue}
                let Some(token)=token(jobs,id)else{continue};if token.is_cancelled(){mark(jobs,id,"cancelled","before native temp creation");continue}
                update(jobs,id,|v|{v.state="preparing".into();v.name=name.clone()});
                let mut target=match destination.target(&name){Ok(t)=>t,Err(Fault::InvalidLeaf)=>{mark(jobs,id,"failed","invalid local target leaf");continue},Err(_)=>{mark(jobs,id,"cleanup-unknown","native creation uncertain");unknown=true;continue}};
                let result=conn.read_selected_regular(&entry,&token,|b,off,total|{target.append(b).map_err(|_|Error::Integrity)?;update(jobs,id,|v|{v.state="transferring".into();v.bytes=off;v.total=total});Ok(())}).await;
                let (size,hash)=match result{Ok(x)=>x,Err(e)=>{if target.cancel().is_err(){unknown=true;mark(jobs,id,"cleanup-unknown","native temp cleanup uncertain")}else{mark(jobs,id,if e==Error::Cancelled{"cancelled"}else{"failed"},&e.to_string())}continue}};
                update(jobs,id,|v|v.state="verifying".into());
                if target.verify(size,hash).is_err(){unknown=target.cancel().is_err();mark(jobs,id,if unknown{"cleanup-unknown"}else{"failed"},"native verification refused");continue}
                update(jobs,id,|v|v.state="committing".into());
                match target.commit(token.is_cancelled()){Ok(())=>done(jobs,id,size,hash),Err(Fault::Collision)=>mark(jobs,id,"failed","local target collision; no overwrite"),Err(Fault::Cancelled)=>mark(jobs,id,"cancelled","before commit"),Err(_)=>{unknown=true;mark(jobs,id,"cleanup-unknown","native publication unknown; no retry")}}
            }
        }
    }unknown
}