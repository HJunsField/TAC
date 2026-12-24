//! Generated-fixture-only in-memory download pause/resume. No production resume.
use crate::{Error,LocalPath,RemotePath,SftpConnection,TaskError,TempArtifact,Receipt,TransferProgress,TransferStage};
use crate::transfer::{local_hash, local_failure, open_temp, remove_local_temp};
use russh_sftp::protocol::{FileAttributes,OpenFlags};
use sha2::{Digest,Sha256};
use tokio::{fs::File,io::{AsyncSeekExt,AsyncWriteExt}};
use tokio_util::sync::CancellationToken;
use std::{io::{ErrorKind,SeekFrom},time::{Duration,Instant,SystemTime}};

const LIMIT:u64=8*1024*1024;
#[derive(Clone,Debug,PartialEq,Eq)]
pub struct ResumeReview{
    pub remote:RemotePath,
    pub destination:LocalPath,
    pub partial:LocalPath,
    pub offset:u64,
    pub total:u64,
    pub source_sha256:[u8;32],
    pub prefix_sha256:[u8;32],
}
/// Non-cloneable and in-memory only; dropping leaves explicit partial artifact.
pub struct PausedDownload{
    review:ResumeReview,
    connection:uuid::Uuid,
    source_stamp:(u64,u32,u32),
    partial_stamp:(u64,SystemTime),
    created:Instant,
}
pub struct ConfirmedDownload(PausedDownload);
impl PausedDownload{
    pub fn review(&self)->&ResumeReview{&self.review}
    pub fn confirm(self,review:&ResumeReview)->Result<ConfirmedDownload,TaskError>{
        if &self.review!=review || self.created.elapsed()>Duration::from_secs(60){
            return Err(left(Error::ConfirmationRequired,&self.review.partial))
        }
        Ok(ConfirmedDownload(self))
    }
}
fn left(kind:Error,p:&LocalPath)->TaskError{TaskError{kind,temp:Some(TempArtifact::Local(p.clone()))}}
fn cancel(token:&CancellationToken)->Result<(),Error>{if token.is_cancelled(){Err(Error::Cancelled)}else{Ok(())}}
fn stamp(attrs:&FileAttributes)->Result<(u64,u32,u32),Error>{
    if !attrs.is_regular(){return Err(Error::FileType)}
    Ok((attrs.size.ok_or(Error::Metadata)?,attrs.mtime.ok_or(Error::Metadata)?,attrs.permissions.ok_or(Error::Metadata)?))
}
fn local_stamp(p:&LocalPath)->Result<(u64,SystemTime),Error>{
    let m=std::fs::symlink_metadata(p.as_path())?;
    if !m.is_file()||m.file_type().is_symlink(){return Err(Error::FileType)}
    Ok((m.len(),m.modified().map_err(|_|Error::Metadata)?))
}
fn scope(remote:&RemotePath,local:&LocalPath)->Result<(),Error>{
    let s=remote.protocol_string()?;
    let n=s.strip_prefix("/fixture/").ok_or(Error::MutationDisabled)?;
    if !n.starts_with("resume-")||n.contains('/')||n.len()>128{return Err(Error::MutationDisabled)}
    local.check_ancestors()?;
    let parent=local.as_path().parent().ok_or(Error::InvalidPath)?;
    let fixture=parent.parent().ok_or(Error::InvalidPath)?;
    if parent.file_name().and_then(|x|x.to_str())!=Some("local") ||
        fixture.parent()!=Some(std::env::temp_dir().as_path()) ||
        !fixture.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.starts_with("tac-g04-fixture-")) ||
        !local.as_path().file_name().and_then(|n|n.to_str()).is_some_and(|n|n.starts_with("resume-")) {
        return Err(Error::MutationDisabled)
    }
    Ok(())
}
fn exists(p:&LocalPath)->Result<bool,Error>{
    match std::fs::symlink_metadata(p.as_path()){
        Ok(_)=>Ok(true),Err(e)if e.kind()==ErrorKind::NotFound=>Ok(false),Err(e)=>Err(e.into())
    }
}
fn emit(f:&mut impl FnMut(TransferProgress),stage:TransferStage,bytes:u64,total:u64){
    f(TransferProgress{stage,bytes,total})
}
impl SftpConnection{
    pub fn enable_fixture_resume(&mut self)->Result<(),Error>{
        self.check()?;
        if !self.resume_eligible{return Err(Error::MutationDisabled)}
        self.resume_enabled=true;Ok(())
    }
    fn check_resume(&self)->Result<(),Error>{
        self.check()?;if !self.resume_enabled{Err(Error::MutationDisabled)}else{Ok(())}
    }
    /// Read one exact acknowledged range, optionally into an open owned file.
    /// Every request stays <= configured chunk; never read whole file in RAM.
    async fn resume_range(&mut self,remote:&RemotePath,start:u64,end:u64,expected:(u64,u32,u32),
        mut output:Option<&mut File>,token:&CancellationToken,progress:&mut (impl FnMut(TransferProgress)+Send))->Result<[u8;32],Error>{
        if start>end||end>expected.0{return Err(Error::InvalidConfig)}
        if stamp(&self.lstat(remote).await?)?!=expected{return Err(Error::SourceChanged)}
        let opened=self.op(self.raw.open(remote.protocol_string()?,OpenFlags::READ,FileAttributes::empty())).await;
        let h=match opened{Ok(h)=>h.handle,Err(e)=>{if e.uncertain(){self.poison()}return Err(e)}};
        let result=async{
            if stamp(&self.op(self.raw.fstat(h.clone())).await?.attrs)?!=expected{return Err(Error::SourceChanged)}
            let mut hash=Sha256::new();let mut offset=start;
            while offset<end{
                cancel(token)?;
                let count=(end-offset).min(self.caps.chunk_bytes as u64) as u32;
                let data=self.op(self.raw.read(h.clone(),offset,count)).await?.data;
                if data.is_empty()||data.len()>count as usize{return Err(Error::Integrity)}
                offset=offset.checked_add(data.len() as u64).ok_or(Error::Integrity)?;
                if let Some(file)=output.as_mut(){
                    file.write_all(&data).await?;
                    emit(progress,TransferStage::Transferring,offset,expected.0);
                }
                hash.update(&data);
            }
            if stamp(&self.op(self.raw.fstat(h.clone())).await?.attrs)?!=expected||
                stamp(&self.lstat(remote).await?)?!=expected{return Err(Error::SourceChanged)}
            cancel(token)?;
            let d=hash.finalize();let mut out=[0;32];out.copy_from_slice(&d);Ok(out)
        }.await;
        let close=self.close_transfer_handle(h).await;
        match (result,close){(Ok(h),Ok(()))=>Ok(h),(Err(e),_)|(_,Err(e))=>{if e.uncertain(){self.poison()}Err(e)}}
    }
    /// Explicit pause after an acknowledged prefix. This is not disconnect or
    /// crash recovery and never resumes upload. Final destination is untouched.
    pub async fn pause_fixture_download(&mut self,remote:RemotePath,local:LocalPath,offset:u64,
        token:&CancellationToken,mut progress:impl FnMut(TransferProgress)+Send)->Result<PausedDownload,TaskError>{
        self.check_resume()?;scope(&remote,&local)?;cancel(token)?;
        if exists(&local)?{return Err(Error::Collision.into())}
        self.check_directory(&remote.parent().ok_or(Error::InvalidPath)?).await?;
        let before=stamp(&self.lstat(&remote).await?)?;
        if offset==0||offset>=before.0||before.0>LIMIT{return Err(Error::InvalidConfig.into())}
        emit(&mut progress,TransferStage::Preparing,0,before.0);
        let full=self.remote_hash(&remote,before.0,token).await?;
        if stamp(&self.lstat(&remote).await?)?!=before{return Err(Error::SourceChanged.into())}
        cancel(token)?;
        let temp=local.temporary_sibling()?;
        let mut file=open_temp(&temp).await?;
        let copied=self.resume_range(&remote,0,offset,before,Some(&mut file),token,&mut progress).await;
        let result=async{
            let prefix=copied?;
            file.flush().await?;file.sync_all().await?;
            if local_hash(&temp,offset,self.caps.chunk_bytes,token).await?!=prefix{return Err(Error::Integrity)}
            if self.resume_range(&remote,0,offset,before,None,token,&mut |_|{}).await?!=prefix{return Err(Error::SourceChanged)}
            let partial_stamp=local_stamp(&temp)?;
            cancel(token)?;
            Ok::<_,Error>((prefix,partial_stamp))
        }.await;
        drop(file);
        let (prefix,partial_stamp)=result.map_err(|e|local_failure(e,&temp))?;
        emit(&mut progress,TransferStage::Paused,offset,before.0);
        Ok(PausedDownload{review:ResumeReview{remote,destination:local,partial:temp,offset,total:before.0,
            source_sha256:full,prefix_sha256:prefix},connection:self.mutation_id,source_stamp:before,partial_stamp,created:Instant::now()})
    }
    /// Consume exact confirmation and reverify remote full SHA, remote prefix
    /// SHA, and local partial identity/content before any append. No automatic
    /// retry or fallback overwrite; unresolved temp is surfaced on refusal.
    pub async fn resume_fixture_download(&mut self,confirmed:ConfirmedDownload,token:&CancellationToken,
        mut progress:impl FnMut(TransferProgress)+Send)->Result<Receipt,TaskError>{
        let p=confirmed.0;let r=&p.review;let partial=&r.partial;
        let result=async{
            self.check_resume()?;scope(&r.remote,&r.destination)?;
            if p.connection!=self.mutation_id||p.created.elapsed()>Duration::from_secs(60){return Err(Error::ConfirmationRequired)}
            cancel(token)?;
            if exists(&r.destination)?{return Err(Error::Collision)}
            if partial.as_path().parent()!=r.destination.as_path().parent()||local_stamp(partial)?!=p.partial_stamp||
                local_hash(partial,r.offset,self.caps.chunk_bytes,token).await?!=r.prefix_sha256{return Err(Error::SourceChanged)}
            emit(&mut progress,TransferStage::Verifying,r.offset,r.total);
            if stamp(&self.lstat(&r.remote).await?)?!=p.source_stamp||
                self.remote_hash(&r.remote,r.total,token).await?!=r.source_sha256||
                self.resume_range(&r.remote,0,r.offset,p.source_stamp,None,token,&mut |_|{}).await?!=r.prefix_sha256{
                return Err(Error::SourceChanged)
            }
            cancel(token)?;
            let mut options=tokio::fs::OpenOptions::new();options.read(true).write(true);
            let mut file=options.open(partial.as_path()).await?;
            if file.metadata().await?.len()!=r.offset||local_stamp(partial)?!=p.partial_stamp{return Err(Error::SourceChanged)}
            file.seek(SeekFrom::Start(r.offset)).await?;
            self.resume_range(&r.remote,r.offset,r.total,p.source_stamp,Some(&mut file),token,&mut progress).await?;
            file.flush().await?;file.sync_all().await?;drop(file);
            emit(&mut progress,TransferStage::Verifying,r.total,r.total);
            if local_hash(partial,r.total,self.caps.chunk_bytes,token).await?!=r.source_sha256||
                self.remote_hash(&r.remote,r.total,token).await?!=r.source_sha256{return Err(Error::Integrity)}
            cancel(token)?;r.destination.check_ancestors()?;
            emit(&mut progress,TransferStage::Committing,r.total,r.total);
            match std::fs::hard_link(partial.as_path(),r.destination.as_path()){
                Ok(())=>Ok(Receipt::Completed{bytes:r.total,sha256:r.source_sha256,
                    temp_cleanup:(!remove_local_temp(partial)).then(||TempArtifact::Local(partial.clone()))}),
                Err(e)if e.kind()==ErrorKind::AlreadyExists=>Err(Error::Collision),
                Err(e)=>Err(e.into()),
            }
        }.await;
        result.map_err(|e|left(e,partial))
    }
    /// Explicitly discard only the still-matching paused artifact. Can be
    /// called after pause without starting resume; no recursive removal.
    pub async fn discard_fixture_paused(&mut self,p:PausedDownload,review:&ResumeReview,token:&CancellationToken)->Result<(),TaskError>{
        let r=&p.review;let result=async{
            self.check_resume()?;scope(&r.remote,&r.destination)?;
            if &p.review!=review||p.connection!=self.mutation_id{return Err(Error::ConfirmationRequired)}
            cancel(token)?;
            if local_stamp(&r.partial)?!=p.partial_stamp||local_hash(&r.partial,r.offset,self.caps.chunk_bytes,token).await?!=r.prefix_sha256{
                return Err(Error::SourceChanged)
            }
            cancel(token)?;
            if !remove_local_temp(&r.partial){return Err(Error::Cleanup)}
            Ok(())
        }.await;result.map_err(|e|left(e,&r.partial))
    }
}
