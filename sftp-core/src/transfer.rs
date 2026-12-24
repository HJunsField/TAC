use crate::{Error,LocalPath,RemotePath,SftpConnection};
use russh_sftp::protocol::{FileAttributes,OpenFlags,SftpHandle,StatusCode};
use sha2::{Digest,Sha256};
use tokio::{fs::File,io::{AsyncReadExt,AsyncWriteExt}};
use tokio_util::sync::CancellationToken;
use std::{io::ErrorKind,time::SystemTime};

#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum CollisionPolicy{Refuse,Skip}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum CommitPolicy{
    /// Local downloads use same-directory hard-link creation (no overwrite).
    /// Uploads are refused unless exact server commit behavior is acknowledged.
    LocalOnly,
    /// Explicit v3 no-existing-target rename. Server atomicity is not
    /// guaranteed by this client; no POSIX overwrite extension is invoked.
    ExplicitV3NoReplace,
}
#[derive(Debug,Clone)]
pub enum Direction{Upload{local:LocalPath,remote:RemotePath},Download{remote:RemotePath,local:LocalPath}}
#[derive(Debug,Clone)]
pub struct Task{pub direction:Direction,pub collision:CollisionPolicy,pub commit:CommitPolicy}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub enum TransferStage{Preparing,Transferring,Verifying,Committing,Paused}
#[derive(Debug,Clone,Copy,PartialEq,Eq)]
pub struct TransferProgress{pub stage:TransferStage,pub bytes:u64,pub total:u64}
#[derive(Debug,Clone,PartialEq,Eq)]
pub enum TempArtifact{Local(LocalPath),Remote(RemotePath)}
#[derive(Debug,Clone)]
pub enum Receipt{
    Skipped,
    Completed{bytes:u64,sha256:[u8;32],temp_cleanup:Option<TempArtifact>},
}
#[derive(Debug,Clone)]
pub struct TaskError{
    pub kind:Error,
    /// Known or uncertain partial object; UI may offer an explicit inspected
    /// cleanup later. Never automatically remove the final destination.
    pub temp:Option<TempArtifact>,
}
impl From<Error> for TaskError{fn from(kind:Error)->Self{Self{kind,temp:None}}}
impl From<std::io::Error> for TaskError{fn from(e:std::io::Error)->Self{Error::from(e).into()}}
fn cancelled(token:&CancellationToken)->Result<(),Error>{if token.is_cancelled(){Err(Error::Cancelled)}else{Ok(())}}
fn digest(hash:Sha256)->[u8;32]{let d=hash.finalize();let mut result=[0;32];result.copy_from_slice(&d);result}
fn send(progress:&mut impl FnMut(TransferProgress),stage:TransferStage,bytes:u64,total:u64){progress(TransferProgress{stage,bytes,total})}
fn collision(policy:CollisionPolicy)->Result<Receipt,TaskError>{match policy{CollisionPolicy::Skip=>Ok(Receipt::Skipped),CollisionPolicy::Refuse=>Err(Error::Collision.into())}}
fn local_exists(path:&LocalPath)->Result<bool,Error>{
    match std::fs::symlink_metadata(path.as_path()){
        Ok(_)=>Ok(true),Err(e)if e.kind()==ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())
    }
}
fn metadata_local(meta:&std::fs::Metadata)->Result<(u64,SystemTime),Error>{
    if !meta.is_file()||meta.file_type().is_symlink(){return Err(Error::FileType)}
    Ok((meta.len(),meta.modified().map_err(|_|Error::Metadata)?))
}
fn metadata_remote(meta:&FileAttributes)->Result<(u64,u32),Error>{
    if !meta.is_regular(){return Err(Error::FileType)}
    Ok((meta.size.ok_or(Error::Metadata)?,meta.mtime.ok_or(Error::Metadata)?))
}
pub(crate) async fn open_temp(path:&LocalPath)->Result<File,Error>{
    path.check_ancestors()?;
    let mut options=std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]{use std::os::unix::fs::OpenOptionsExt;options.mode(0o600);}
    Ok(File::from_std(options.open(path.as_path())?))
}
pub(crate) async fn local_hash(path:&LocalPath,expected:u64,chunk:usize,token:&CancellationToken)->Result<[u8;32],Error>{
    path.check_ancestors()?;
    if metadata_local(&std::fs::symlink_metadata(path.as_path())?)?.0!=expected{return Err(Error::Integrity)}
    let mut file=File::open(path.as_path()).await?;
    let mut buf=vec![0;chunk];let mut hash=Sha256::new();let mut total=0u64;
    loop{
        cancelled(token)?;
        let n=file.read(&mut buf).await?;
        if n==0{break}
        total=total.checked_add(n as u64).ok_or(Error::Integrity)?;
        if total>expected{return Err(Error::Integrity)}
        hash.update(&buf[..n]);
    }
    if total!=expected{return Err(Error::Integrity)}
    Ok(digest(hash))
}
pub(crate) fn remove_local_temp(path:&LocalPath)->bool{
    match std::fs::symlink_metadata(path.as_path()){
        Ok(m)if m.is_file()&&!m.file_type().is_symlink()=>std::fs::remove_file(path.as_path()).is_ok(),
        Err(e)if e.kind()==ErrorKind::NotFound=>true,
        _=>false,
    }
}
pub(crate) fn local_failure(kind:Error,temp:&LocalPath)->TaskError{
    let clean=remove_local_temp(temp);
    TaskError{kind,temp:(!clean).then(||TempArtifact::Local(temp.clone()))}
}
impl SftpConnection{
    pub async fn execute_task(&mut self,task:&Task,token:&CancellationToken,mut progress:impl FnMut(TransferProgress)+Send)->Result<Receipt,TaskError>{
        self.check()?;cancelled(token)?;
        match &task.direction{
            Direction::Upload{local,remote}=>self.upload(local,remote,task.collision,task.commit,token,&mut progress).await,
            Direction::Download{remote,local}=>self.download(remote,local,task.collision,token,&mut progress).await,
        }
    }
    pub(crate) async fn close_transfer_handle(&mut self,h:SftpHandle)->Result<(),Error>{
        let result=self.op(self.raw.close(h)).await;
        if result.is_err(){self.poison()}
        result.map(|_|())
    }
    async fn remove_remote_temp(&mut self,temp:&RemotePath)->bool{
        if self.poisoned{return false}
        match self.lstat(temp).await{
            Ok(a)if a.is_regular()=>{
                let result=self.op(self.raw.remove(match temp.protocol_string(){Ok(p)=>p,Err(_)=>return false})).await;
                if result.as_ref().is_err_and(Error::uncertain){self.poison()}
                result.is_ok()
            },
            Err(Error::Status(StatusCode::NoSuchFile))=>true,
            Err(e)=>{if e.uncertain(){self.poison()}false},
            _=>false
        }
    }
    async fn remote_failure(&mut self,kind:Error,temp:&RemotePath)->TaskError{
        if kind.uncertain()||kind==Error::CommitUnknown{self.poison()}
        let clean=self.remove_remote_temp(temp).await;
        TaskError{kind,temp:(!clean).then(||TempArtifact::Remote(temp.clone()))}
    }
    pub(crate) async fn remote_hash(&mut self,path:&RemotePath,expected:u64,token:&CancellationToken)->Result<[u8;32],Error>{
        let attrs=self.lstat(path).await?;
        if !attrs.is_regular()||attrs.size!=Some(expected){return Err(Error::Integrity)}
        let opened=self.op(self.raw.open(path.protocol_string()?,OpenFlags::READ,FileAttributes::empty())).await;
        let h=match opened{Ok(h)=>h.handle,Err(e)=>{if e.uncertain(){self.poison()}return Err(e)}};
        let result=self.hash_remote_handle(&h,expected,token,None::<&mut File>,&mut |_|{}).await;
        let close=self.close_transfer_handle(h).await;
        match (result,close){(Ok(hash),Ok(()))=>Ok(hash),(Err(e),_)=>Err(e),(_,Err(e))=>Err(e)}
    }
    async fn hash_remote_handle(&self,h:&SftpHandle,expected:u64,token:&CancellationToken,mut destination:Option<&mut File>,progress:&mut (impl FnMut(TransferProgress)+Send))->Result<[u8;32],Error>{
        let mut total=0u64;let mut hash=Sha256::new();
        loop{
            cancelled(token)?;
            let request=expected.saturating_sub(total).saturating_add(1).min(self.caps.chunk_bytes as u64) as u32;
            let packet=self.op(self.raw.read(h.clone(),total,request)).await;
            let data=match packet{Ok(p)=>p.data,Err(Error::Status(StatusCode::Eof))=>break,Err(e)=>return Err(e)};
            if data.is_empty()||data.len()>request as usize{return Err(Error::Protocol)}
            total=total.checked_add(data.len() as u64).ok_or(Error::Integrity)?;
            if total>expected{return Err(Error::Integrity)}
            if let Some(file)=destination.as_mut(){
                file.write_all(&data).await?;
                send(progress,TransferStage::Transferring,total,expected);
            }
            hash.update(&data);
        }
        if total!=expected{return Err(Error::Integrity)}
        cancelled(token)?;
        Ok(digest(hash))
    }
    async fn upload(&mut self,local:&LocalPath,remote:&RemotePath,policy:CollisionPolicy,commit:CommitPolicy,token:&CancellationToken,progress:&mut (impl FnMut(TransferProgress)+Send))->Result<Receipt,TaskError>{
        remote.protocol_string()?;
        if commit!=CommitPolicy::ExplicitV3NoReplace{return Err(Error::CommitUnsupported.into())}
        let parent=remote.parent().ok_or(Error::InvalidPath)?;
        self.check_directory(&parent).await?;
        if self.exists(remote).await?{return collision(policy)}
        local.check_ancestors()?;
        let before=metadata_local(&std::fs::symlink_metadata(local.as_path())?)?;
        let mut file=File::open(local.as_path()).await?;
        if metadata_local(&file.metadata().await?)?!=before{return Err(Error::SourceChanged.into())}
        send(progress,TransferStage::Preparing,0,before.0);cancelled(token)?;
        let temp=remote.temporary_sibling()?;
        let attrs=FileAttributes{permissions:Some(0o600),..Default::default()};
        let opened=self.op(self.raw.open(temp.protocol_string()?,OpenFlags::CREATE|OpenFlags::EXCLUDE|OpenFlags::WRITE,attrs)).await;
        let h=match opened{
            Ok(h)=>h.handle,
            Err(kind)=>{
                let uncertain=kind.uncertain();if uncertain{self.poison()}
                return Err(TaskError{kind,temp:uncertain.then(||TempArtifact::Remote(temp))})
            }
        };
        let result=async{
            let mut buf=vec![0;self.caps.chunk_bytes];let mut hash=Sha256::new();let mut total=0u64;
            loop{
                cancelled(token)?;
                let n=file.read(&mut buf).await?;
                if n==0{break}
                let end=total.checked_add(n as u64).ok_or(Error::Integrity)?;
                if end>before.0{return Err(Error::SourceChanged)}
                self.op(self.raw.write(h.clone(),total,buf[..n].to_vec())).await?;
                hash.update(&buf[..n]);total=end;
                send(progress,TransferStage::Transferring,total,before.0);
            }
            if total!=before.0||metadata_local(&file.metadata().await?)?!=before||
                metadata_local(&std::fs::symlink_metadata(local.as_path())?)?!=before{return Err(Error::SourceChanged)}
            cancelled(token)?;
            Ok::<_,Error>(digest(hash))
        }.await;
        let close=self.close_transfer_handle(h).await;
        let expected=match (result,close){
            (Ok(value),Ok(()))=>value,
            (Err(e),_)|(_,Err(e))=>return Err(self.remote_failure(e,&temp).await),
        };
        send(progress,TransferStage::Verifying,before.0,before.0);
        let verification=self.remote_hash(&temp,before.0,token).await;
        match verification{
            Ok(hash)if hash==expected=>{},
            Ok(_)=>return Err(self.remote_failure(Error::Integrity,&temp).await),
            Err(e)=>return Err(self.remote_failure(e,&temp).await),
        }
        if let Err(e)=cancelled(token){return Err(self.remote_failure(e,&temp).await)}
        if let Err(e)=self.check_directory(&parent).await{return Err(self.remote_failure(e,&temp).await)}
        match self.exists(remote).await{
            Ok(false)=>{},
            Ok(true)=>{
                if self.remove_remote_temp(&temp).await{return collision(policy)}
                return Err(TaskError{kind:Error::Collision,temp:Some(TempArtifact::Remote(temp))})
            },
            Err(e)=>return Err(self.remote_failure(e,&temp).await)
        }
        if let Err(e)=cancelled(token){return Err(self.remote_failure(e,&temp).await)}
        send(progress,TransferStage::Committing,before.0,before.0);
        // Commit boundary: no cancellation of an in-flight rename. The caller
        // explicitly selected standard v3 RENAME (must fail if target exists);
        // never use posix-rename or truncate/remove the destination.
        match self.op(self.raw.rename(temp.protocol_string()?,remote.protocol_string()?)).await{
            Ok(_)=>Ok(Receipt::Completed{bytes:before.0,sha256:expected,temp_cleanup:None}),
            Err(e)if e.uncertain()=>{
                self.poison();
                Err(TaskError{kind:Error::CommitUnknown,temp:Some(TempArtifact::Remote(temp))})
            },
            Err(e)=>Err(self.remote_failure(e,&temp).await),
        }
    }
    async fn download(&mut self,remote:&RemotePath,local:&LocalPath,policy:CollisionPolicy,token:&CancellationToken,progress:&mut (impl FnMut(TransferProgress)+Send))->Result<Receipt,TaskError>{
        remote.protocol_string()?;
        local.check_ancestors()?;
        if local_exists(local)?{return collision(policy)}
        let parent=remote.parent().ok_or(Error::InvalidPath)?;
        self.check_directory(&parent).await?;
        let before=metadata_remote(&self.lstat(remote).await?)?;
        send(progress,TransferStage::Preparing,0,before.0);cancelled(token)?;
        let temp=local.temporary_sibling()?;
        let mut output=open_temp(&temp).await?;
        let opened=self.op(self.raw.open(remote.protocol_string()?,OpenFlags::READ,FileAttributes::empty())).await;
        let h=match opened{Ok(h)=>h.handle,Err(e)=>{
            drop(output);if e.uncertain(){self.poison()}
            return Err(local_failure(e,&temp))
        }};
        let result=async{
            if metadata_remote(&self.op(self.raw.fstat(h.clone())).await?.attrs)?!=before{return Err(Error::SourceChanged)}
            let hash=self.hash_remote_handle(&h,before.0,token,Some(&mut output),progress).await?;
            if metadata_remote(&self.op(self.raw.fstat(h.clone())).await?.attrs)?!=before||
                metadata_remote(&self.lstat(remote).await?)?!=before{return Err(Error::SourceChanged)}
            output.flush().await?;output.sync_all().await?;
            cancelled(token)?;
            Ok::<_,Error>(hash)
        }.await;
        let close=self.close_transfer_handle(h).await;
        drop(output);
        let expected=match (result,close){
            (Ok(hash),Ok(()))=>hash,
            (Err(e),_)|(_,Err(e))=>{if e.uncertain(){self.poison()}return Err(local_failure(e,&temp))}
        };
        send(progress,TransferStage::Verifying,before.0,before.0);
        match local_hash(&temp,before.0,self.caps.chunk_bytes,token).await{
            Ok(hash)if hash==expected=>{},
            Ok(_)=>return Err(local_failure(Error::Integrity,&temp)),
            Err(e)=>return Err(local_failure(e,&temp)),
        }
        if let Err(e)=local.check_ancestors().and_then(|_|cancelled(token)){return Err(local_failure(e,&temp))}
        send(progress,TransferStage::Committing,before.0,before.0);
        // Atomic creation of a new name (never standard local rename, which
        // overwrites on Unix). Unsupported same-directory hardlinks fail closed.
        match std::fs::hard_link(temp.as_path(),local.as_path()){
            Ok(())=>{
                let cleanup=(!remove_local_temp(&temp)).then(||TempArtifact::Local(temp));
                Ok(Receipt::Completed{bytes:before.0,sha256:expected,temp_cleanup:cleanup})
            },
            Err(e)if e.kind()==ErrorKind::AlreadyExists=>{
                if remove_local_temp(&temp){collision(policy)}
                else{Err(TaskError{kind:Error::Collision,temp:Some(TempArtifact::Local(temp))})}
            },
            Err(e)=>Err(local_failure(e.into(),&temp))
        }
    }
}

// Separate generated-only held source adapter. No renderer path, no ordinary
// server authority. The real application must keep the selected local handle,
// owner/lease and remote directory epoch, and prove server no-replace behavior.
#[cfg(feature="held-transfer-probe")]
pub trait HeldSource:Send{
    fn size(&self)->u64;
    fn read_chunk(&mut self,b:&mut[u8])->Result<usize,Error>;
    fn verify(&mut self,hash:[u8;32])->Result<(),Error>;
}
#[cfg(feature="held-transfer-probe")]
impl SftpConnection{
    pub async fn upload_held_fixture(&mut self,source:&mut impl HeldSource,remote:&RemotePath,confirmed:bool,token:&CancellationToken,progress:impl FnMut(TransferProgress)+Send)->Result<Receipt,TaskError>{
        self.upload_held_fixture_mode(source,remote,confirmed,false,token,progress).await
    }
    /// No fallback: exact hardlink@openssh.com v1 advertisement and exact
    /// canonical fixture parent are required before creating a temporary.
    pub async fn upload_held_hardlink_fixture(&mut self,source:&mut impl HeldSource,remote:&RemotePath,confirmed:bool,token:&CancellationToken,progress:impl FnMut(TransferProgress)+Send)->Result<Receipt,TaskError>{
        self.upload_held_fixture_mode(source,remote,confirmed,true,token,progress).await
    }
    async fn exact_canonical_fixture_parent(&self,parent:&RemotePath)->Result<(),Error>{
        let names=self.op(self.raw.realpath(parent.protocol_string()?)).await?;
        if names.files.len()!=1||names.files[0].filename.as_bytes()!=parent.as_bytes(){return Err(Error::InvalidPath)}
        self.check_directory(parent).await
    }
    async fn upload_held_fixture_mode(&mut self,source:&mut impl HeldSource,remote:&RemotePath,confirmed:bool,hardlink:bool,token:&CancellationToken,mut progress:impl FnMut(TransferProgress)+Send)->Result<Receipt,TaskError>{
        self.check()?;cancelled(token)?;
        if !self.held_fixture_eligible||!confirmed||hardlink&&!self.caps.hardlink_advertised{return Err(Error::CommitUnsupported.into())}
        let parent=remote.parent().ok_or(Error::InvalidPath)?;
        if parent.as_bytes()!=b"/fixture"||remote.as_bytes().len()>512{return Err(Error::InvalidPath.into())}
        let total=source.size();if total>4*1024*1024{return Err(Error::Metadata.into())}
        if hardlink{self.exact_canonical_fixture_parent(&parent).await?}else{self.check_directory(&parent).await?}
        if self.exists(remote).await?{return Err(Error::Collision.into())}
        send(&mut progress,TransferStage::Preparing,0,total);
        let temp=remote.temporary_sibling()?;let attrs=FileAttributes{permissions:Some(0o600),..Default::default()};
        let h=match self.op(self.raw.open(temp.protocol_string()?,OpenFlags::CREATE|OpenFlags::EXCLUDE|OpenFlags::WRITE,attrs)).await{
            Ok(h)=>h.handle,Err(kind)=>{let unknown=kind.uncertain();if unknown{self.poison()}return Err(TaskError{kind,temp:unknown.then(||TempArtifact::Remote(temp))})}
        };
        let streamed=async{
            let mut b=[0u8;crate::CHUNK];let cap=self.caps.chunk_bytes.min(b.len());if cap==0{return Err(Error::Protocol)}
            let mut off=0u64;let mut hash=Sha256::new();
            loop{
                cancelled(token)?;let n=source.read_chunk(&mut b[..cap])?;if n>cap{return Err(Error::Protocol)}if n==0{break}
                let end=off.checked_add(n as u64).ok_or(Error::Integrity)?;if end>total{return Err(Error::SourceChanged)}
                self.op(self.raw.write(h.clone(),off,b[..n].to_vec())).await?;hash.update(&b[..n]);off=end;
                send(&mut progress,TransferStage::Transferring,off,total);
            }
            if off!=total{return Err(Error::SourceChanged)}
            let digest=digest(hash);source.verify(digest)?;cancelled(token)?;Ok::<_,Error>(digest)
        }.await;
        let close=self.close_transfer_handle(h).await;
        let expected=match(streamed,close){(Ok(d),Ok(()))=>d,(Err(e),_)|(_,Err(e))=>return Err(self.remote_failure(e,&temp).await)};
        send(&mut progress,TransferStage::Verifying,total,total);
        match self.remote_hash(&temp,total,token).await{Ok(h)if h==expected=>{},Ok(_)=>return Err(self.remote_failure(Error::Integrity,&temp).await),Err(e)=>return Err(self.remote_failure(e,&temp).await)}
        if let Err(e)=cancelled(token){return Err(self.remote_failure(e,&temp).await)}
        if let Err(e)=self.check_directory(&parent).await{return Err(self.remote_failure(e,&temp).await)}
        match self.exists(remote).await{
            Ok(false)=>{},Ok(true)=>{if self.remove_remote_temp(&temp).await{return Err(Error::Collision.into())}return Err(TaskError{kind:Error::Collision,temp:Some(TempArtifact::Remote(temp))})},
            Err(e)=>return Err(self.remote_failure(e,&temp).await)
        }
        if let Err(e)=cancelled(token){return Err(self.remote_failure(e,&temp).await)}
        if hardlink{
            if let Err(e)=self.exact_canonical_fixture_parent(&parent).await{return Err(self.remote_failure(e,&temp).await)}
            if let Err(e)=cancelled(token){return Err(self.remote_failure(e,&temp).await)}
            send(&mut progress,TransferStage::Committing,total,total);
            // The advertised extension has link(old,new) semantics, not
            // rename/overwrite. Never fall back, even on explicit refusal.
            match self.op(self.raw.hardlink(temp.protocol_string()?,remote.protocol_string()?)).await{
                Ok(_)=>{
                    // After successful publication, never remove the final
                    // name. Verify readback; failed/uncertain verification
                    // means inspect explicitly, with temp retained.
                    match self.remote_hash(remote,total,&CancellationToken::new()).await{
                        Ok(h)if h==expected=>{},
                        _=>{self.poison();return Err(TaskError{kind:Error::CommitUnknown,temp:Some(TempArtifact::Remote(temp))})}
                    }
                    let cleaned=self.remove_remote_temp(&temp).await;
                    return Ok(Receipt::Completed{bytes:total,sha256:expected,temp_cleanup:(!cleaned).then(||TempArtifact::Remote(temp))})
                },
                Err(e)if e.uncertain()=>{self.poison();return Err(TaskError{kind:Error::CommitUnknown,temp:Some(TempArtifact::Remote(temp))})},
                Err(e)=>{
                    // A compliant explicit status means link did not commit;
                    // if a competing target appeared, preserve it.
                    let kind=if self.exists(remote).await==Ok(true){Error::Collision}else{e};
                    return Err(self.remote_failure(kind,&temp).await)
                }
            }
        }
        send(&mut progress,TransferStage::Committing,total,total);
        match self.op(self.raw.rename(temp.protocol_string()?,remote.protocol_string()?)).await{
            Ok(_)=>Ok(Receipt::Completed{bytes:total,sha256:expected,temp_cleanup:None}),
            Err(e)if e.uncertain()=>{self.poison();Err(TaskError{kind:Error::CommitUnknown,temp:Some(TempArtifact::Remote(temp))})},
            Err(e)=>Err(self.remote_failure(e,&temp).await)
        }
    }
}