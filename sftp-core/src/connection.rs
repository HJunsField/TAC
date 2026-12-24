use crate::{Error,RemotePath,CHUNK,MAX_PACKET,MAX_PAGE_ENTRIES,paths::valid_component};
use russh::{client,keys::{PrivateKeyWithHashAlg,PublicKeyOrCertificate},Disconnect};
use russh_sftp::{client::{self as sftp,RawSftpSession,rawsession::Limits},protocol::{FileAttributes,SftpHandle,StatusCode}};
use tac_ssh_core::{AuthMaterial,Endpoint,TrustStore,TrustDecision,TrustChallenge};
use std::{future::Future,sync::{Arc,Mutex},time::Duration};

#[derive(Clone,Debug)]
pub struct ConnectConfig{
    pub endpoint:Endpoint,
    pub username:String,
    pub timeout:Duration,
    /// Reserved for future common G02 trust integration. Supplying this now is rejected. Unknown hosts return a challenge.
    pub trust_once:Option<TrustChallenge>,
}
#[derive(Clone,Debug)]
pub struct ServerCapabilities{
    pub protocol_version:u32,
    pub hardlink_advertised:bool,
    pub posix_rename_advertised:bool,
    pub fsync_advertised:bool,
    pub limits_advertised:bool,
    pub chunk_bytes:usize,
}
struct TrustHandler{
    trust:TrustStore,
    endpoint:Endpoint,
    decision:Arc<Mutex<Option<TrustDecision>>>,


}
impl client::Handler for TrustHandler{
    type Error=russh::Error;
    async fn check_server_key(&mut self,key:&PublicKeyOrCertificate)->Result<bool,Self::Error>{
        // Same G02 trust store and fail-closed decisions; no silent TOFU,
        // certificate acceptance, changed-key replacement or downgrade.
        let decision=match key{
            PublicKeyOrCertificate::PublicKey{key,..}=>{
                self.trust.inspect(&self.endpoint,key).unwrap_or(TrustDecision::Blocked)
            }
            _=>TrustDecision::Blocked
        };
        let ok=decision==TrustDecision::Known;
        if let Ok(mut d)=self.decision.lock(){*d=Some(decision)}else{return Ok(false)}
        Ok(ok)
    }
}
pub struct SftpConnection{
    ssh:client::Handle<TrustHandler>,
    pub(crate) raw:RawSftpSession,
    pub(crate) timeout:Duration,
    pub(crate) caps:ServerCapabilities,
    pub(crate) poisoned:bool,
    pub(crate) mutation_id:uuid::Uuid,
    pub(crate) fixture_mutations:bool,
    pub(crate) fixture_eligible:bool,
    #[cfg(feature="held-transfer-probe")] pub(crate) held_fixture_eligible:bool,
    pub(crate) resume_enabled:bool,
    pub(crate) resume_eligible:bool,
}
impl SftpConnection{
    /// A separate authenticated SSH/SFTP connection. G02 shell session is not
    /// consumed. Password/key only in this prep; keyboard/agent/proxy/jumps
    /// explicitly return unsupported until common authentication integration.
    pub async fn connect(cfg:ConnectConfig,auth:AuthMaterial,trust:TrustStore)->Result<Self,Error>{
        if cfg.username.is_empty()||cfg.username.len()>256||cfg.username.chars().any(char::is_control)||
            cfg.timeout<Duration::from_secs(1)||cfg.timeout>Duration::from_secs(60)||
            cfg.trust_once.is_some()||
            matches!(&auth,AuthMaterial::Password(p) if p.is_empty()||p.len()>4096){
            return Err(Error::InvalidConfig)
        }
        if !matches!(&auth,AuthMaterial::Password(_)|AuthMaterial::PrivateKey(_)){return Err(Error::AuthUnsupported)}
        let resume_eligible=cfg!(feature="fixture-resume") && cfg.endpoint.host()=="127.0.0.1" && cfg.username=="g04_synthetic";
        #[cfg(feature="held-transfer-probe")] let held_fixture_eligible=cfg.endpoint.host()=="127.0.0.1"&&cfg.username=="g04_synthetic"&&matches!(&auth,AuthMaterial::Password(p) if p.as_str()=="fixture-only-g04");
        let fixture_eligible=cfg!(feature="fixture-mutations") && cfg.endpoint.host()=="127.0.0.1" && cfg.username=="g04_synthetic";
        let decision=Arc::new(Mutex::new(None));
        let handler=TrustHandler{trust,endpoint:cfg.endpoint.clone(),decision:decision.clone()};
        let conn=tokio::time::timeout(cfg.timeout,client::connect(Arc::new(client::Config::default()),
            (cfg.endpoint.host(),cfg.endpoint.port()),handler)).await;
        let mut ssh=match conn{
            Ok(Ok(ssh))=>ssh,
            Err(_)=>return Err(Error::Timeout),
            Ok(Err(_))=>return Err(decision.lock().ok().and_then(|d|d.clone()).filter(|d|*d!=TrustDecision::Known).map(Error::HostTrust).unwrap_or(Error::Transport)),
        };
        if decision.lock().ok().and_then(|d|d.clone())!=Some(TrustDecision::Known){
            let _=tokio::time::timeout(cfg.timeout,ssh.disconnect(Disconnect::ByApplication,"untrusted","en")).await;
            return Err(Error::HostTrust(TrustDecision::Blocked))
        }
        let authorize=async{
            match auth{
                AuthMaterial::Password(p)=>ssh.authenticate_password(&cfg.username,p.as_str()).await.map(|a|a.success()).map_err(|_|Error::Authentication),
                AuthMaterial::PrivateKey(key)=>{
                    let hash=if matches!(key.algorithm(),russh::keys::Algorithm::Rsa{..}){
                        Some(ssh.best_supported_rsa_hash().await.map_err(|_|Error::Authentication)?.flatten().ok_or(Error::Authentication)?)
                    }else{None};
                    ssh.authenticate_publickey(&cfg.username,PrivateKeyWithHashAlg::new(key,hash)).await.map(|a|a.success()).map_err(|_|Error::Authentication)
                }
                _=>Err(Error::AuthUnsupported)
            }
        };
        let auth=tokio::time::timeout(cfg.timeout,authorize).await;
        if !matches!(auth,Ok(Ok(true))){
            let _=tokio::time::timeout(cfg.timeout,ssh.disconnect(Disconnect::ByApplication,"authentication failed","en")).await;
            return Err(if auth.is_err(){Error::Timeout}else{Error::Authentication})
        }
        let prepare=async{
            let ch=ssh.channel_open_session().await.map_err(|_|Error::Subsystem)?;
            ch.request_subsystem(true,"sftp").await.map_err(|_|Error::Subsystem)?;
            let mut raw=RawSftpSession::new_with_config(ch.into_stream(),sftp::Config{
                max_packet_len:MAX_PACKET,max_concurrent_reads:1,max_concurrent_writes:1,
                max_write_packet_len:CHUNK as u32,request_timeout_secs:cfg.timeout.as_secs(),
            });
            let v=raw.init().await?;
            if v.version!=3{let _=raw.close_session();return Err(Error::Subsystem)}
            let advertised=|k:&str|v.extensions.get(k).is_some_and(|x|x=="1");
            let limits_advertised=advertised("limits@openssh.com");
            let mut chunk=CHUNK;
            if limits_advertised{
                let limits=Limits::from(raw.limits().await?);
                // Small conservative packet overhead. Server handle/request
                // may require more; raw layer enforces packet cap independently.
                if let Some(n)=limits.packet_len{chunk=chunk.min(usize::try_from(n.saturating_sub(1024)).unwrap_or(usize::MAX));}
                if let Some(n)=limits.read_len{chunk=chunk.min(usize::try_from(n).unwrap_or(usize::MAX));}
                if let Some(n)=limits.write_len{chunk=chunk.min(usize::try_from(n).unwrap_or(usize::MAX));}
                if chunk==0{let _=raw.close_session();return Err(Error::Protocol)}
                raw.set_limits(limits);
            }
            let caps=ServerCapabilities{protocol_version:v.version,hardlink_advertised:advertised("hardlink@openssh.com"),
                posix_rename_advertised:advertised("posix-rename@openssh.com"),fsync_advertised:advertised("fsync@openssh.com"),
                limits_advertised,chunk_bytes:chunk};
            Ok::<_,Error>((raw,caps))
        };
        let (raw,caps)=match tokio::time::timeout(cfg.timeout,prepare).await{
            Ok(Ok(value))=>value,
            x=>{
                let kind=match x{Ok(Err(e))=>e,_=>Error::Timeout};
                let _=tokio::time::timeout(cfg.timeout,ssh.disconnect(Disconnect::ByApplication,"subsystem failed","en")).await;
                return Err(kind)
            }
        };
        Ok(Self{ssh,raw,timeout:cfg.timeout,caps,poisoned:false,mutation_id:uuid::Uuid::new_v4(),fixture_mutations:false,fixture_eligible,#[cfg(feature="held-transfer-probe")] held_fixture_eligible,resume_enabled:false,resume_eligible})
    }
    pub fn capabilities(&self)->&ServerCapabilities{&self.caps}
    pub fn is_poisoned(&self)->bool{self.poisoned}
    pub(crate) fn check(&self)->Result<(),Error>{if self.poisoned{Err(Error::Closed)}else{Ok(())}}
    pub(crate) fn poison(&mut self){self.poisoned=true;let _=self.raw.close_session();}
    pub(crate) async fn op<T>(&self,f:impl Future<Output=Result<T,sftp::error::Error>>)->Result<T,Error>{
        tokio::time::timeout(self.timeout,f).await.map_err(|_|Error::Timeout)?.map_err(Into::into)
    }
    /// Local actor transport state only: no extra request or mutation.
    pub fn clone_transport_live(&self)->bool{!self.poisoned&&!self.ssh.is_closed()}
    pub async fn close(mut self)->Result<(),Error>{
        self.poisoned=true;
        let close=self.raw.close_session().map_err(Error::from);
        let disconnected=tokio::time::timeout(self.timeout,self.ssh.disconnect(Disconnect::ByApplication,"sftp close","en")).await
            .map_err(|_|Error::Timeout)?.map_err(|_|Error::Transport);
        close.and(disconnected)
    }
    pub(crate) async fn lstat(&self,path:&RemotePath)->Result<FileAttributes,Error>{
        self.check()?;
        Ok(self.op(self.raw.lstat(path.protocol_string()?)).await?.attrs)
    }
    pub(crate) async fn exists(&self,path:&RemotePath)->Result<bool,Error>{
        match self.lstat(path).await{Ok(_)=>Ok(true),Err(Error::Status(StatusCode::NoSuchFile))=>Ok(false),Err(e)=>Err(e)}
    }
    pub(crate) async fn check_directory(&self,path:&RemotePath)->Result<(),Error>{
        // Inspect every ancestor without following a final symlink. This is a
        // conservative precheck, not a race-proof remote confinement guarantee.
        let mut paths=vec![path.clone()];
        while let Some(p)=paths.last().and_then(RemotePath::parent){
            if paths.len()>=32{return Err(Error::InvalidPath)}
            paths.push(p);
        }
        for p in paths.into_iter().rev(){if !self.lstat(&p).await?.is_dir(){return Err(Error::FileType)}}
        Ok(())
    }
    pub async fn stat_explicit(&mut self,path:&RemotePath)->Result<FileAttributes,Error>{
        if let Some(p)=path.parent(){self.check_directory(&p).await?}
        self.lstat(path).await
    }
    /// Explicit, nonrecursive mkdir only. No rename/delete of arbitrary user files.
    pub async fn create_directory(&mut self,path:&RemotePath)->Result<(),Error>{
        let parent=path.parent().ok_or(Error::InvalidPath)?;
        self.check_directory(&parent).await?;
        if self.exists(path).await?{return Err(Error::Collision)}
        let attrs=FileAttributes{permissions:Some(0o700),..Default::default()};
        let result=self.op(self.raw.mkdir(path.protocol_string()?,attrs)).await;
        if result.as_ref().is_err_and(Error::uncertain){self.poison()}
        result.map(|_|())
    }
    pub async fn open_directory<'a>(&'a mut self,path:&RemotePath)->Result<DirectoryCursor<'a>,Error>{
        self.check_directory(path).await?;
        let result=self.op(self.raw.opendir(path.protocol_string()?)).await;
        let handle=match result{Ok(h)=>h.handle,Err(e)=>{if e.uncertain(){self.poison()}return Err(e)}};
        Ok(DirectoryCursor{conn:self,handle:Some(handle),parent:path.clone()})
    }
}
#[derive(Clone)]
pub struct RemoteEntry{
    /// Byte-exact identity, not display string.
    pub path:RemotePath,
    pub name:Vec<u8>,
    pub attrs:FileAttributes,
}
impl RemoteEntry{
    /// Escaped display string. A UI must not feed it back as an identity.
    pub fn display_name(&self)->String{
        match std::str::from_utf8(&self.name){
            Ok(s)=>{let mut out=String::new();for c in s.chars(){
                if c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069){out.extend(c.escape_unicode())}else{out.push(c)}
            }out},
            Err(_)=>self.name.escape_ascii().to_string(),
        }
    }
}
pub struct DirectoryCursor<'a>{
    conn:&'a mut SftpConnection,
    handle:Option<SftpHandle>,
    parent:RemotePath,
}
impl DirectoryCursor<'_>{
    pub fn clone_transport_live(&self)->bool{self.conn.clone_transport_live()}
    /// Each result is one server packet bounded by MAX_PACKET and 512 entries.
    /// No whole-directory materialization. None indicates actual EOF.
    pub async fn next_page(&mut self)->Result<Option<Vec<RemoteEntry>>,Error>{
        let Some(h)=self.handle.clone()else{return Ok(None)};
        let packet=self.conn.op(self.conn.raw.readdir(h)).await;
        let entries=match packet{
            Ok(p)=>p.files,
            Err(Error::Status(StatusCode::Eof))=>{self.close().await?;return Ok(None)},
            Err(e)=>{let _=self.close().await;return Err(e)},
        };
        if entries.len()>MAX_PAGE_ENTRIES{let _=self.close().await;return Err(Error::PageLimit)}
        let mut page=Vec::with_capacity(entries.len());
        for f in entries{
            let name=f.filename.into_bytes();
            if name==b"."||name==b".."{continue}
            if !valid_component(&name){let _=self.close().await;return Err(Error::InvalidPath)}
            let path=match self.parent.child(&name){Ok(p)=>p,Err(e)=>{let _=self.close().await;return Err(e)}};
            page.push(RemoteEntry{path,name,attrs:f.attrs});
        }
        Ok(Some(page))
    }
    pub async fn close(&mut self)->Result<(),Error>{
        if let Some(h)=self.handle.take(){
            let result=self.conn.op(self.conn.raw.close(h)).await;
            if result.is_err(){self.conn.poison()}
            result.map(|_|())
        }else{Ok(())}
    }
}
impl Drop for DirectoryCursor<'_>{
    fn drop(&mut self){if self.handle.is_some(){self.conn.poison()}}
}

// Ordinary browse actor receives only this authority. It cannot access raw
// mutation, file OPEN/READ/WRITE, transfer tasks or implicit local paths.
pub struct ReadOnlySftp{inner:SftpConnection}
impl ReadOnlySftp{
 pub async fn connect(cfg:ConnectConfig,auth:AuthMaterial,trust:TrustStore)->Result<Self,Error>{Ok(Self{inner:SftpConnection::connect(cfg,auth,trust).await?})}
 pub async fn open_directory<'a>(&'a mut self,path:&RemotePath)->Result<DirectoryCursor<'a>,Error>{self.inner.open_directory(path).await}
 #[cfg(feature="held-transfer-probe")]
 pub async fn upload_held_hardlink_fixture(&mut self,source:&mut impl crate::HeldSource,remote:&RemotePath,confirmed:bool,token:&tokio_util::sync::CancellationToken,progress:impl FnMut(crate::TransferProgress)+Send)->Result<crate::Receipt,crate::TaskError>{
    self.inner.upload_held_hardlink_fixture(source,remote,confirmed,token,progress).await
 }
 #[cfg(feature="held-transfer-probe")] pub fn held_upload_available(&self)->bool{self.inner.held_fixture_eligible&&self.inner.caps.hardlink_advertised}
 #[cfg(feature="held-transfer-probe")] pub async fn check_held_fixture_address(&self,path:&RemotePath)->Result<(),Error>{if !self.inner.held_fixture_eligible||!matches!(path.as_bytes(),b"/"|b"/fixture"|b"/fixture/sub"){return Err(Error::InvalidPath)}self.inner.check_directory(path).await?;let names=self.inner.op(self.inner.raw.realpath(path.protocol_string()?)).await?;if names.files.len()!=1||names.files[0].filename.as_bytes()!=path.as_bytes(){return Err(Error::InvalidPath)}Ok(())}
 pub fn clone_transport_live(&self)->bool{self.inner.clone_transport_live()}
 pub async fn close(self)->Result<(),Error>{self.inner.close().await}
}
#[cfg(feature="descriptor-probe")]
impl ReadOnlySftp {
    // Only generated loopback fixture. Metadata prechecks do not prove generic remote race safety.
    pub async fn read_descriptor_fixture(&mut self,entry:&RemoteEntry,token:&tokio_util::sync::CancellationToken,consume:impl FnMut(&[u8],u64,u64)->Result<(),Error>)->Result<(u64,[u8;32]),Error>{
        if !matches!(entry.path.as_bytes(),b"/fixture/sample.bin"|b"/fixture/slow.bin"){return Err(Error::FileType)}
        self.read_selected_regular(entry,token,consume).await
    }
    /// Bounded read of an actor-owned listing entry. No renderer pathname or
    /// remote mutations. SFTP v3 LSTAT/FSTAT cannot prove adversarial remote
    /// inode identity; same-open-handle double read and metadata checks narrow
    /// change risk but do not provide snapshot or symlink-race confinement.
    pub async fn read_selected_regular(&mut self,entry:&RemoteEntry,token:&tokio_util::sync::CancellationToken,mut consume:impl FnMut(&[u8],u64,u64)->Result<(),Error>)->Result<(u64,[u8;32]),Error>{
        use russh_sftp::protocol::OpenFlags;
        use sha2::{Digest,Sha256};
        let c=&mut self.inner;
        if !entry.attrs.is_regular()||entry.path.parent().ok_or(Error::InvalidPath)?.child(&entry.name)?!=entry.path{return Err(Error::FileType)}
        let before=c.stat_explicit(&entry.path).await?;
        let size=before.size.filter(|n|*n<=4*1024*1024).ok_or(Error::Metadata)?;
        if !before.is_regular()||before.mtime.is_none()||entry.attrs.size!=Some(size)||entry.attrs.mtime!=before.mtime{return Err(Error::SourceChanged)}
        if token.is_cancelled(){return Err(Error::Cancelled)}
        let h=c.op(c.raw.open(entry.path.protocol_string()?,OpenFlags::READ,FileAttributes::empty())).await?.handle;
        let result=async{
            let m=c.op(c.raw.fstat(h.clone())).await?.attrs;
            if !m.is_regular()||m.size!=Some(size)||m.mtime!=before.mtime{return Err(Error::SourceChanged)}
            let cap=c.caps.chunk_bytes.min(CHUNK);
            let mut expected=[0;32];
            for pass in 0..2 {
                let mut off=0u64;let mut hash=Sha256::new();
                loop {
                    if token.is_cancelled(){return Err(Error::Cancelled)}
                    let req=(size.saturating_sub(off)+1).min(cap as u64) as u32;
                    let packet=c.op(c.raw.read(h.clone(),off,req)).await;
                    match packet{
                        Ok(p)=>{if p.data.is_empty()||p.data.len()>req as usize{return Err(Error::Integrity)}
                            off=off.checked_add(p.data.len() as u64).ok_or(Error::Integrity)?;
                            if off>size{return Err(Error::Integrity)}
                            if token.is_cancelled(){return Err(Error::Cancelled)}
                            if pass==0{consume(&p.data,off,size)?}
                            hash.update(&p.data)
                        },
                        Err(Error::Status(StatusCode::Eof))=>break,
                        Err(e)=>return Err(e)
                    }
                }
                if off!=size{return Err(Error::Integrity)}
                let actual:[u8;32]=hash.finalize().into();
                if pass==0{expected=actual}else if expected!=actual{return Err(Error::Integrity)}
            }
            let after=c.op(c.raw.fstat(h.clone())).await?.attrs;
            if !after.is_regular()||after.size!=Some(size)||after.mtime!=before.mtime{return Err(Error::SourceChanged)}
            let named=c.stat_explicit(&entry.path).await?;
            if !named.is_regular()||named.size!=Some(size)||named.mtime!=before.mtime{return Err(Error::SourceChanged)}
            Ok((size,expected))
        }.await;
        let close=c.close_transfer_handle(h).await;
        if result.as_ref().is_err_and(Error::uncertain){c.poison()}
        close?;
        result
    }
}
