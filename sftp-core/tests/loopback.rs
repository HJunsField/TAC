//! Synthetic loopback real encrypted SSH + SFTP v3 filesystem fixture.
//! No real data, credentials, external host, arbitrary removal or service.
use anyhow::{anyhow,ensure,Result};
use russh::{Channel,ChannelId};
use russh::keys::{Algorithm,PrivateKey,PublicKey};
use russh::server::{Auth,ChannelOpenHandle,Msg,Session};
use russh_sftp::protocol::{Attrs,Data,File as Entry,FileAttributes,Handle,Name,OpenFlags,SftpHandle,SftpString,Status,StatusCode};
use sha2::{Digest,Sha256};
use std::{collections::HashMap,fs::{self,File,OpenOptions,ReadDir},io::{Read,Seek,SeekFrom,Write},path::{Path,PathBuf},sync::{Arc,atomic::{AtomicUsize,Ordering}},time::Duration};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;
use tac_ssh_core::{Endpoint,TrustDecision,TrustStore,AuthMaterial};
use tac_sftp_core::*;
use zeroize::Zeroizing;

const USER:&str="g04_synthetic";
const PASS:&str="fixture-only-g04";
#[derive(Clone,Copy,Default)]
enum Behavior{#[default] Normal,WriteFailure,Corrupt,Race,Hardlink,HardlinkRace,HardlinkDenied,HardlinkAlias,HardlinkDelayedAck,HardlinkCleanupDenied}
#[derive(Default)]
struct Metrics{max_read:AtomicUsize,max_write:AtomicUsize}
struct FixtureTemp(PathBuf);
impl FixtureTemp{
    fn new()->Result<Self>{
        let path=std::env::temp_dir().join(format!("tac-g04-fixture-{}",uuid::Uuid::new_v4()));
        fs::create_dir(&path)?;
        Ok(Self(path))
    }
}
impl Drop for FixtureTemp{
    fn drop(&mut self){
        if self.0.parent()==Some(std::env::temp_dir().as_path())&&self.0.file_name().and_then(|x|x.to_str()).is_some_and(|x|x.starts_with("tac-g04-fixture-")){
            let _=fs::remove_dir_all(&self.0);
        }
    }
}
fn metadata(m:fs::Metadata)->FileAttributes{
    let mut a=FileAttributes::from(&m);
    if m.file_type().is_symlink(){a.set_symlink(true)}else if m.is_dir(){a.set_dir(true)}else if m.is_file(){a.set_regular(true)}
    a
}
fn err(e:std::io::Error)->StatusCode{
    match e.kind(){std::io::ErrorKind::NotFound=>StatusCode::NoSuchFile,std::io::ErrorKind::PermissionDenied=>StatusCode::PermissionDenied,_=>StatusCode::Failure}
}
fn ok(id:u32)->Status{Status{id,status_code:StatusCode::Ok,error_message:String::new(),language_tag:String::new()}}
enum OpenObject{File(File),Directory(ReadDir)}
struct FsHandler{root:PathBuf,open:HashMap<Vec<u8>,OpenObject>,seq:u64,behavior:Behavior,metrics:Arc<Metrics>}
impl FsHandler{
    fn new(root:PathBuf,behavior:Behavior,metrics:Arc<Metrics>)->Self{Self{root,open:HashMap::new(),seq:0,behavior,metrics}}
    fn map(&self,path:&SftpString)->Result<PathBuf,StatusCode>{
        let s=std::str::from_utf8(path.as_bytes()).map_err(|_|StatusCode::PermissionDenied)?;
        if s=="/"||s=="/fixture"{return Ok(self.root.clone())}
        let s=s.strip_prefix("/fixture/").ok_or(StatusCode::PermissionDenied)?;
        let mut out=self.root.clone();
        for part in s.split('/'){
            if part.is_empty()||part=="."||part==".."||part.contains('\\')||part.contains(':')||part.chars().any(char::is_control){return Err(StatusCode::PermissionDenied)}
            out.push(part);
            if let Ok(m)=fs::symlink_metadata(&out){if m.file_type().is_symlink(){return Err(StatusCode::PermissionDenied)}}
        }
        Ok(out)
    }
    fn add(&mut self,id:u32,obj:OpenObject)->Handle{
        self.seq+=1;
        let key=format!("h{}",self.seq).into_bytes();
        self.open.insert(key.clone(),obj);
        Handle{id,handle:key.into()}
    }
    fn file(&mut self,h:&SftpHandle)->Result<&mut File,StatusCode>{
        match self.open.get_mut(h.as_bytes()){Some(OpenObject::File(f))=>Ok(f),_=>Err(StatusCode::PermissionDenied)}
    }
}
impl russh_sftp::server::Handler for FsHandler{
    type Error=StatusCode;
    fn unimplemented(&self)->Self::Error{StatusCode::OpUnsupported}
    async fn init(&mut self,_version:u32,_extensions:HashMap<String,String>)->Result<russh_sftp::protocol::Version,StatusCode>{
        let mut v=russh_sftp::protocol::Version::new();
        if matches!(self.behavior,Behavior::Hardlink|Behavior::HardlinkRace|Behavior::HardlinkDenied|Behavior::HardlinkAlias|Behavior::HardlinkDelayedAck|Behavior::HardlinkCleanupDenied){v.extensions.insert("hardlink@openssh.com".into(),"1".into());}
        Ok(v)
    }
    async fn realpath(&mut self,id:u32,path:SftpString)->Result<Name,StatusCode>{
        let _=self.map(&path)?;
        if path.as_bytes()!=b"/fixture"{return Err(StatusCode::PermissionDenied)}
        let name=if matches!(self.behavior,Behavior::HardlinkAlias){"/fixture/alias"}else{"/fixture"};
        Ok(Name{id,files:vec![Entry::dummy(name)]})
    }
    async fn extended(&mut self,id:u32,request:String,data:Vec<u8>)->Result<russh_sftp::protocol::Packet,StatusCode>{
        if request!="hardlink@openssh.com"||!matches!(self.behavior,Behavior::Hardlink|Behavior::HardlinkRace|Behavior::HardlinkDenied|Behavior::HardlinkDelayedAck|Behavior::HardlinkCleanupDenied){return Err(StatusCode::OpUnsupported)}
        if matches!(self.behavior,Behavior::HardlinkDenied){return Err(StatusCode::OpUnsupported)}
        fn parse(data:&[u8],at:&mut usize)->Result<SftpString,StatusCode>{
            let n=u32::from_be_bytes(data.get(*at..*at+4).ok_or(StatusCode::Failure)?.try_into().map_err(|_|StatusCode::Failure)?)as usize;*at+=4;
            if n==0||n>512{return Err(StatusCode::Failure)}
            let v=data.get(*at..*at+n).ok_or(StatusCode::Failure)?.to_vec();*at+=n;String::from_utf8(v).map_err(|_|StatusCode::Failure)
        }
        let mut at=0;let from=parse(&data,&mut at)?;let to=parse(&data,&mut at)?;if at!=data.len(){return Err(StatusCode::Failure)}
        let src=self.map(&from)?;let dst=self.map(&to)?;
        if !src.file_name().and_then(|x|x.to_str()).is_some_and(|x|x.starts_with(".tac-transfer-"))||src.parent()!=dst.parent(){return Err(StatusCode::PermissionDenied)}
        if matches!(self.behavior,Behavior::HardlinkRace){let mut f=OpenOptions::new().write(true).create_new(true).open(&dst).map_err(err)?;f.write_all(b"competing-hardlink-target").map_err(err)?;}
        fs::hard_link(&src,&dst).map_err(err)?;if matches!(self.behavior,Behavior::HardlinkDelayedAck){tokio::time::sleep(Duration::from_secs(7)).await;}
        Ok(russh_sftp::protocol::Packet::Status(ok(id)))
    }
    async fn open(&mut self,id:u32,path:SftpString,flags:OpenFlags,_:FileAttributes)->Result<Handle,StatusCode>{
        let path=self.map(&path)?;
        let file=if flags.contains(OpenFlags::WRITE){
            // Only exclusive fixture-owned temporary files may be written.
            if !(flags.contains(OpenFlags::CREATE)&&flags.contains(OpenFlags::EXCLUDE))||
                !path.file_name().and_then(|x|x.to_str()).is_some_and(|x|x.starts_with(".tac-transfer-")){return Err(StatusCode::PermissionDenied)}
            OpenOptions::new().write(true).create_new(true).open(path).map_err(err)?
        }else if flags.contains(OpenFlags::READ){File::open(path).map_err(err)?}else{return Err(StatusCode::PermissionDenied)};
        Ok(self.add(id,OpenObject::File(file)))
    }
    async fn close(&mut self,id:u32,h:SftpHandle)->Result<Status,StatusCode>{
        if self.open.remove(h.as_bytes()).is_none(){return Err(StatusCode::Failure)}
        Ok(ok(id))
    }
    async fn read(&mut self,id:u32,h:SftpHandle,offset:u64,len:u32)->Result<Data,StatusCode>{
        if len as usize>CHUNK{return Err(StatusCode::Failure)}
        self.metrics.max_read.fetch_max(len as usize,Ordering::SeqCst);
        let f=self.file(&h)?;f.seek(SeekFrom::Start(offset)).map_err(err)?;
        let mut b=vec![0;len as usize];let n=f.read(&mut b).map_err(err)?;
        if n==0{return Err(StatusCode::Eof)}
        b.truncate(n);Ok(Data{id,data:b})
    }
    async fn write(&mut self,id:u32,h:SftpHandle,offset:u64,mut data:Vec<u8>)->Result<Status,StatusCode>{
        if data.len()>CHUNK{return Err(StatusCode::Failure)}
        self.metrics.max_write.fetch_max(data.len(),Ordering::SeqCst);
        if matches!(self.behavior,Behavior::WriteFailure)&&offset>0{return Err(StatusCode::Failure)}
        if matches!(self.behavior,Behavior::Corrupt)&&offset==0&&!data.is_empty(){data[0]^=1}
        let f=self.file(&h)?;f.seek(SeekFrom::Start(offset)).map_err(err)?;f.write_all(&data).map_err(err)?;Ok(ok(id))
    }
    async fn lstat(&mut self,id:u32,path:SftpString)->Result<Attrs,StatusCode>{
        let p=self.map(&path)?;Ok(Attrs{id,attrs:metadata(fs::symlink_metadata(p).map_err(err)?)})
    }
    async fn fstat(&mut self,id:u32,h:SftpHandle)->Result<Attrs,StatusCode>{
        Ok(Attrs{id,attrs:metadata(self.file(&h)?.metadata().map_err(err)?)})
    }
    async fn opendir(&mut self,id:u32,path:SftpString)->Result<Handle,StatusCode>{
        let p=self.map(&path)?;Ok(self.add(id,OpenObject::Directory(fs::read_dir(p).map_err(err)?)))
    }
    async fn readdir(&mut self,id:u32,h:SftpHandle)->Result<Name,StatusCode>{
        let Some(OpenObject::Directory(iter))=self.open.get_mut(h.as_bytes())else{return Err(StatusCode::PermissionDenied)};
        let mut entries=Vec::new();
        for _ in 0..2{
            let Some(e)=iter.next()else{break};let e=e.map_err(err)?;
            let name=e.file_name().into_string().map_err(|_|StatusCode::Failure)?;
            entries.push(Entry::new(name,metadata(fs::symlink_metadata(e.path()).map_err(err)?)));
        }
        if entries.is_empty(){Err(StatusCode::Eof)}else{Ok(Name{id,files:entries})}
    }
    async fn mkdir(&mut self,id:u32,path:SftpString,_:FileAttributes)->Result<Status,StatusCode>{
        fs::create_dir(self.map(&path)?).map_err(err)?;Ok(ok(id))
    }
    async fn rename(&mut self,id:u32,old:SftpString,new:SftpString)->Result<Status,StatusCode>{
        if matches!(self.behavior,Behavior::Hardlink|Behavior::HardlinkRace|Behavior::HardlinkDenied|Behavior::HardlinkAlias|Behavior::HardlinkDelayedAck|Behavior::HardlinkCleanupDenied){return Err(StatusCode::PermissionDenied)}
        let src=self.map(&old)?;let dst=self.map(&new)?;
        if !src.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.starts_with(".tac-transfer-")||(cfg!(feature="fixture-mutations")&&n.starts_with("mutation-"))){return Err(StatusCode::PermissionDenied)}
        if matches!(self.behavior,Behavior::Race){
            let mut f=OpenOptions::new().write(true).create_new(true).open(&dst).map_err(err)?;
            f.write_all(b"destination-race-fixture").map_err(err)?;
        }
        // Fixture supplies no-replace semantics even on Unix. Atomic new-name
        // creation, then removal of fixture-owned temp. Real servers may differ.
        fs::hard_link(&src,&dst).map_err(err)?;
        fs::remove_file(&src).map_err(err)?;
        Ok(ok(id))
    }
    async fn remove(&mut self,id:u32,path:SftpString)->Result<Status,StatusCode>{
        if matches!(self.behavior,Behavior::HardlinkCleanupDenied){return Err(StatusCode::PermissionDenied)}
        let p=self.map(&path)?;
        if !p.file_name().and_then(|n|n.to_str()).is_some_and(|n|n.starts_with(".tac-transfer-")||(cfg!(feature="fixture-mutations")&&n.starts_with("mutation-"))){return Err(StatusCode::PermissionDenied)}
        fs::remove_file(p).map_err(err)?;Ok(ok(id))
    }
}
struct SshHandler{root:PathBuf,behavior:Behavior,metrics:Arc<Metrics>,channels:HashMap<ChannelId,Channel<Msg>>}
impl russh::server::Handler for SshHandler{
    type Error=anyhow::Error;
    async fn auth_password(&mut self,user:&str,pw:&str)->Result<Auth>{
        Ok(if user==USER&&pw==PASS{Auth::Accept}else{Auth::Reject{proceed_with_methods:None,partial_success:false}})
    }
    async fn channel_open_session(&mut self,ch:Channel<Msg>,reply:ChannelOpenHandle,_:&mut Session)->Result<()>{
        self.channels.insert(ch.id(),ch);reply.accept().await;Ok(())
    }
    async fn subsystem_request(&mut self,id:ChannelId,name:&str,session:&mut Session)->Result<()>{
        if name!="sftp"{session.channel_failure(id)?;return Ok(())}
        let ch=self.channels.remove(&id).ok_or_else(||anyhow!("missing channel"))?;
        session.channel_success(id)?;
        russh_sftp::server::run(ch.into_stream(),FsHandler::new(self.root.clone(),self.behavior,self.metrics.clone())).await;
        Ok(())
    }
}
struct Server{endpoint:Endpoint,key:PublicKey,stop:CancellationToken,task:tokio::task::JoinHandle<()>,metrics:Arc<Metrics>}
impl Server{
    async fn start(root:PathBuf,behavior:Behavior)->Result<Self>{
        let host=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519)?;
        let key=host.public_key().clone();
        let l=TcpListener::bind(("127.0.0.1",0)).await?;let addr=l.local_addr()?;ensure!(addr.ip().is_loopback());
        let endpoint=Endpoint::new("127.0.0.1",addr.port())?;
        let config=Arc::new(russh::server::Config{keys:vec![host],auth_rejection_time:Duration::from_millis(10),auth_rejection_time_initial:Some(Duration::ZERO),..Default::default()});
        let stop=CancellationToken::new();let cancelled=stop.clone();
        let metrics=Arc::new(Metrics::default());let meter=metrics.clone();
        let task=tokio::spawn(async move{
            let mut tasks=tokio::task::JoinSet::new();let mut accepted=0usize;
            loop{
                tokio::select!{
                    _=cancelled.cancelled()=>break,
                    result=l.accept(),if accepted<12=>{
                        let Ok((stream,peer))=result else{break};
                        if !peer.ip().is_loopback(){continue}
                        accepted+=1;
                        let cfg=config.clone();let handler=SshHandler{root:root.clone(),behavior,metrics:meter.clone(),channels:HashMap::new()};
                        tasks.spawn(async move{if let Ok(running)=russh::server::run_stream(cfg,stream,handler).await{let _=running.await;}});
                    },
                    _=tasks.join_next(),if !tasks.is_empty()=>{},
                }
            }
            tasks.abort_all();while tasks.join_next().await.is_some(){}
        });
        Ok(Self{endpoint,key,stop,task,metrics})
    }
    fn config(&self)->ConnectConfig{ConnectConfig{endpoint:self.endpoint.clone(),username:USER.into(),timeout:Duration::from_secs(5),trust_once:None}}
    fn trust(&self,path:&Path)->Result<TrustStore>{let store=TrustStore::open(path)?;match store.inspect(&self.endpoint,&self.key)?{TrustDecision::Unknown(c)=>store.approve(&c)?,_=>return Err(anyhow!("fresh trust expected"))};Ok(store)}
    async fn connect(&self,trust:TrustStore)->Result<SftpConnection>{Ok(SftpConnection::connect(self.config(),AuthMaterial::Password(Zeroizing::new(PASS.into())),trust).await?)}
    async fn stop(self){self.stop.cancel();let _=self.task.await;}
}
fn synthetic_file(path:&Path,bytes:usize)->Result<[u8;32]>{
    let mut f=OpenOptions::new().write(true).create_new(true).open(path)?;let mut hash=Sha256::new();
    let mut n=0usize;let mut buf=[0u8;CHUNK];
    while n<bytes{let take=(bytes-n).min(CHUNK);for (i,b)in buf[..take].iter_mut().enumerate(){*b=((n+i)*37%251)as u8}f.write_all(&buf[..take])?;hash.update(&buf[..take]);n+=take;}
    let mut digest=[0;32];digest.copy_from_slice(&hash.finalize());Ok(digest)
}
fn hash_file(path:&Path)->Result<[u8;32]>{
    let mut f=File::open(path)?;let mut h=Sha256::new();let mut b=[0u8;CHUNK];loop{let n=f.read(&mut b)?;if n==0{break}h.update(&b[..n]);}
    let mut d=[0;32];d.copy_from_slice(&h.finalize());Ok(d)
}
fn clean(root:&Path)->Result<bool>{Ok(!fs::read_dir(root)?.filter_map(|x|x.ok()).any(|x|x.file_name().to_string_lossy().starts_with(".tac-transfer-")))}
fn upload_task(source:PathBuf,name:&str,policy:CollisionPolicy)->Result<Task>{
    Ok(Task{direction:Direction::Upload{local:LocalPath::explicit(source)?,remote:RemotePath::absolute(format!("/fixture/{name}").as_bytes())?},collision:policy,commit:CommitPolicy::ExplicitV3NoReplace})
}
#[tokio::test]
async fn strict_trust_and_actual_streaming_sha256()->Result<()>{
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");let local=temp.0.join("local");fs::create_dir(&remote)?;fs::create_dir(&local)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;
    let trust=TrustStore::open(temp.0.join("trust.sqlite3"))?;
    let first=SftpConnection::connect(server.config(),AuthMaterial::Password(Zeroizing::new(PASS.into())),trust.clone()).await;
    let Err(Error::HostTrust(TrustDecision::Unknown(challenge)))=first else{return Err(anyhow!("unapproved host accepted"))};
    trust.approve(&challenge)?;
    let wrong=SftpConnection::connect(server.config(),AuthMaterial::Password(Zeroizing::new("wrong-fixture".into())),trust.clone()).await;
    ensure!(matches!(wrong,Err(Error::Authentication)));
    let mut conn=server.connect(trust).await?;ensure!(conn.capabilities().protocol_version==3);
    let source=local.join("원본 공백.txt");let bytes=2*1024*1024+13;let expected=synthetic_file(&source,bytes)?;
    let mut task=upload_task(source.clone(),"한글 공백.bin",CollisionPolicy::Refuse)?;
    task.commit=CommitPolicy::LocalOnly;
    ensure!(conn.execute_task(&task,&CancellationToken::new(),|_|{}).await.unwrap_err().kind==Error::CommitUnsupported);
    task.commit=CommitPolicy::ExplicitV3NoReplace;
    let receipt=conn.execute_task(&task,&CancellationToken::new(),|_|{}).await.map_err(|e|anyhow!("{e:?}"))?;
    ensure!(matches!(receipt,Receipt::Completed{bytes:n,sha256,temp_cleanup:None} if n==bytes as u64&&sha256==expected));
    ensure!(hash_file(&remote.join("한글 공백.bin"))?==expected);
    let dest=local.join("받은 파일.bin");
    let download=Task{direction:Direction::Download{remote:RemotePath::absolute("/fixture/한글 공백.bin")?,local:LocalPath::explicit(dest.clone())?},collision:CollisionPolicy::Refuse,commit:CommitPolicy::LocalOnly};
    let r=conn.execute_task(&download,&CancellationToken::new(),|_|{}).await.map_err(|e|anyhow!("{e:?}"))?;
    ensure!(matches!(r,Receipt::Completed{bytes:n,sha256,temp_cleanup:None} if n==bytes as u64&&sha256==expected));
    ensure!(hash_file(&dest)?==expected);
    ensure!(conn.execute_task(&download,&CancellationToken::new(),|_|{}).await.unwrap_err().kind==Error::Collision);
    let skip=Task{collision:CollisionPolicy::Skip,..task};ensure!(matches!(conn.execute_task(&skip,&CancellationToken::new(),|_|{}).await.map_err(|e|anyhow!("{e:?}"))?,Receipt::Skipped));
    conn.create_directory(&RemotePath::absolute("/fixture/sub")?).await?;
    fs::write(remote.join("another"),b"fixture")?;
    let mut cursor=conn.open_directory(&RemotePath::absolute("/fixture")?).await?;
    let mut names=Vec::new();let mut pages=0;
    while let Some(page)=cursor.next_page().await?{pages+=1;ensure!(page.len()<=2);names.extend(page.into_iter().map(|x|x.name));}
    drop(cursor);
    ensure!(pages>=2&&names.contains(&"한글 공백.bin".as_bytes().to_vec())&&names.contains(&b"sub".to_vec()));
    ensure!(clean(&local)?&&clean(&remote)?);
    let read=server.metrics.max_read.load(Ordering::SeqCst);let write=server.metrics.max_write.load(Ordering::SeqCst);
    ensure!(read<=CHUNK&&write<=CHUNK);
    println!("streamed bytes={bytes}, SHA256={:02x?}, max fixture request read={read} write={write}",expected);
    conn.close().await?;server.stop().await;Ok(())
}
#[tokio::test]
async fn changed_key_is_refused()->Result<()>{
    let temp=FixtureTemp::new()?;let server=Server::start(temp.0.clone(),Behavior::Normal).await?;
    let store=TrustStore::open(temp.0.join("trust.sqlite3"))?;
    let wrong=PrivateKey::random(&mut rand::rng(),Algorithm::Ed25519)?;
    let TrustDecision::Unknown(c)=store.inspect(&server.endpoint,wrong.public_key())? else{return Err(anyhow!("unexpected trust"))};store.approve(&c)?;
    let result=SftpConnection::connect(server.config(),AuthMaterial::Password(Zeroizing::new(PASS.into())),store).await;
    ensure!(matches!(result,Err(Error::HostTrust(TrustDecision::Changed{..}))));
    server.stop().await;Ok(())
}
async fn adverse(behavior:Behavior,cancel:bool)->Result<()>{
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");let local=temp.0.join("local");fs::create_dir(&remote)?;fs::create_dir(&local)?;
    let server=Server::start(remote.clone(),behavior).await?;let trust=server.trust(&temp.0.join("trust.sqlite3"))?;
    let mut conn=server.connect(trust).await?;let source=local.join("source.bin");synthetic_file(&source,CHUNK*4)?;
    let task=upload_task(source,"final.bin",CollisionPolicy::Refuse)?;let token=CancellationToken::new();
    let err=conn.execute_task(&task,&token,|p|{if cancel&&p.stage==TransferStage::Transferring&&p.bytes>0{token.cancel()}}).await.unwrap_err();
    ensure!(err.temp.is_none(),"cleanup not complete: {err:?}");
    if cancel{ensure!(err.kind==Error::Cancelled)}else if matches!(behavior,Behavior::Corrupt){ensure!(err.kind==Error::Integrity)}else{ensure!(err.kind==Error::Status(StatusCode::Failure))}
    if matches!(behavior,Behavior::Race){ensure!(fs::read(remote.join("final.bin"))?==b"destination-race-fixture")}else{ensure!(!remote.join("final.bin").exists())}
    ensure!(clean(&remote)?);conn.close().await?;server.stop().await;Ok(())
}
#[tokio::test] async fn cancel_owned_temp_cleanup()->Result<()>{adverse(Behavior::Normal,true).await}
#[tokio::test] async fn write_error_owned_temp_cleanup()->Result<()>{adverse(Behavior::WriteFailure,false).await}
#[tokio::test] async fn checksum_mismatch_never_commits()->Result<()>{adverse(Behavior::Corrupt,false).await}
#[tokio::test] async fn destination_race_never_overwrites()->Result<()>{adverse(Behavior::Race,false).await}

#[tokio::test]
async fn bounded_queue_and_task_states()->Result<()>{
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");let local=temp.0.join("local");fs::create_dir(&remote)?;fs::create_dir(&local)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;let trust=server.trust(&temp.0.join("trust.sqlite3"))?;
    let conn=server.connect(trust).await?;let source=local.join("source.bin");let digest=synthetic_file(&source,CHUNK+7)?;
    let q=SftpQueue::new(conn);
    let handles=(0..QUEUE_CAPACITY).map(|n|q.try_enqueue(upload_task(source.clone(),&format!("q{n}"),CollisionPolicy::Refuse).unwrap()).unwrap()).collect::<Vec<_>>();
    ensure!(matches!(q.try_enqueue(upload_task(source.clone(),"overflow",CollisionPolicy::Refuse)?),Err(QueueError::Full)));
    for h in &handles[1..]{h.cancel()}
    let mut state=handles[0].states();
    tokio::time::timeout(Duration::from_secs(20),async{
        loop{
            if let TaskState::Finished(result)=state.borrow().clone(){ensure!(matches!(result,Ok(Receipt::Completed{sha256,..})if sha256==digest));break}
            state.changed().await?;
        }Ok::<_,anyhow::Error>(())
    }).await??;
    q.shutdown().await?;
    ensure!(remote.join("q0").exists()&&!remote.join("q1").exists()&&!remote.join("overflow").exists());
    ensure!(clean(&remote)?);server.stop().await;Ok(())
}


// V0.2 mutation protocol tests run only with explicit fixture-mutations feature.
#[cfg(not(feature="fixture-mutations"))]
#[tokio::test]
async fn fixture_mutations_disabled_by_default()->Result<()> {
    #[cfg(not(feature="fixture-mutations"))]
    {
        let temp=FixtureTemp::new()?;let server=Server::start(temp.0.clone(),Behavior::Normal).await?;
        let trust=server.trust(&temp.0.join("trust.sqlite3"))?;let mut c=server.connect(trust).await?;
        ensure!(matches!(c.enable_fixture_mutations(),Err(Error::MutationDisabled)));
        let p=RemotePath::absolute("/fixture/mutation-example")?;
        ensure!(matches!(c.prepare_fixture_mutation(p,MutationAction::RemoveFile,CommitPolicy::LocalOnly,&CancellationToken::new()).await,Err(Error::MutationDisabled)));
        c.close().await?;server.stop().await;
    }
    Ok(())
}
#[cfg(feature="fixture-mutations")]
#[tokio::test]
async fn fixture_confirm_rename_remove_and_navigation()->Result<()> {
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");fs::create_dir(&remote)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;
    let trust=server.trust(&temp.0.join("trust.sqlite3"))?;let mut c=server.connect(trust).await?;c.enable_fixture_mutations()?;
    let token=CancellationToken::new();
    let src=RemotePath::absolute("/fixture/mutation-source")?;
    let dst=RemotePath::absolute("/fixture/mutation-target")?;
    fs::write(remote.join("mutation-source"),b"synthetic one")?;
    fs::create_dir(remote.join("subdir"))?;fs::write(remote.join("subdir").join("child"),b"child")?;
    let dir=RemotePath::absolute("/fixture/subdir")?;
    ensure!(c.stat_explicit(&dir).await?.is_dir());
    let mut page=c.open_directory(&dir).await?;
    ensure!(page.next_page().await?.unwrap()[0].name==b"child");
    ensure!(page.next_page().await?.is_none());drop(page);
    let action=MutationAction::Rename{target:dst.clone()};
    ensure!(matches!(c.prepare_fixture_mutation(src.clone(),action.clone(),CommitPolicy::LocalOnly,&token).await,Err(Error::CommitUnsupported)));
    let plan=c.prepare_fixture_mutation(src.clone(),action.clone(),CommitPolicy::ExplicitV3NoReplace,&token).await?;
    let mut wrong=plan.review().clone();wrong.source=dst.clone();
    ensure!(matches!(plan.confirm(&wrong),Err(Error::ConfirmationRequired)));
    ensure!(remote.join("mutation-source").exists());
    let plan=c.prepare_fixture_mutation(src.clone(),action,CommitPolicy::ExplicitV3NoReplace,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    c.commit_fixture_mutation(confirmation,&token).await?;
    ensure!(!remote.join("mutation-source").exists()&&fs::read(remote.join("mutation-target"))?==b"synthetic one");
    let plan=c.prepare_fixture_mutation(dst,MutationAction::RemoveFile,CommitPolicy::LocalOnly,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    c.commit_fixture_mutation(confirmation,&token).await?;
    ensure!(!remote.join("mutation-target").exists());
    ensure!(remote.join("subdir").join("child").exists());
    c.close().await?;server.stop().await;Ok(())
}
#[cfg(feature="fixture-mutations")]
#[tokio::test]
async fn fixture_mutations_fail_closed_on_changes_cancel_scope_and_connection()->Result<()> {
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");fs::create_dir(&remote)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;
    let trust=server.trust(&temp.0.join("trust.sqlite3"))?;let mut c=server.connect(trust.clone()).await?;c.enable_fixture_mutations()?;
    let token=CancellationToken::new();let src=RemotePath::absolute("/fixture/mutation-source")?;
    let dst=RemotePath::absolute("/fixture/mutation-target")?;
    fs::write(remote.join("mutation-source"),b"original")?;
    fs::create_dir(remote.join("mutation-dir"))?;
    fs::write(remote.join("outside"),b"protected")?;
    for p in ["/fixture","/outside","/fixture/outside","/fixture/sub/mutation-file"]{
        ensure!(matches!(c.prepare_fixture_mutation(RemotePath::absolute(p)?,MutationAction::RemoveFile,CommitPolicy::LocalOnly,&token).await,Err(Error::MutationDisabled)));
    }
    ensure!(matches!(c.prepare_fixture_mutation(RemotePath::absolute("/fixture/mutation-dir")?,MutationAction::RemoveFile,CommitPolicy::LocalOnly,&token).await,Err(Error::FileType)));
    let plan=c.prepare_fixture_mutation(src.clone(),MutationAction::RemoveFile,CommitPolicy::LocalOnly,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    fs::write(remote.join("mutation-source"),b"changed!")?;
    ensure!(matches!(c.commit_fixture_mutation(confirmation,&token).await,Err(Error::SourceChanged)));
    ensure!(fs::read(remote.join("mutation-source"))?==b"changed!");
    let plan=c.prepare_fixture_mutation(src.clone(),MutationAction::RemoveFile,CommitPolicy::LocalOnly,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    let cancelled=CancellationToken::new();cancelled.cancel();
    ensure!(matches!(c.commit_fixture_mutation(confirmation,&cancelled).await,Err(Error::Cancelled)));
    let plan=c.prepare_fixture_mutation(src.clone(),MutationAction::RemoveFile,CommitPolicy::LocalOnly,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    let mut other=server.connect(trust).await?;other.enable_fixture_mutations()?;
    ensure!(matches!(other.commit_fixture_mutation(confirmation,&token).await,Err(Error::ConfirmationRequired)));
    other.close().await?;
    let plan=c.prepare_fixture_mutation(src.clone(),MutationAction::Rename{target:dst.clone()},CommitPolicy::ExplicitV3NoReplace,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    fs::write(remote.join("mutation-target"),b"keep target")?;
    ensure!(matches!(c.commit_fixture_mutation(confirmation,&token).await,Err(Error::Collision)));
    ensure!(fs::read(remote.join("mutation-target"))?==b"keep target");
    ensure!(fs::read(remote.join("outside"))?==b"protected");
    ensure!(remote.join("mutation-dir").is_dir()&&remote.join("mutation-source").is_file());
    c.close().await?;server.stop().await;Ok(())
}
#[cfg(feature="fixture-mutations")]
#[tokio::test]
async fn fixture_mutation_rename_race_preserves_both_files()->Result<()> {
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");fs::create_dir(&remote)?;
    let server=Server::start(remote.clone(),Behavior::Race).await?;
    let trust=server.trust(&temp.0.join("trust.sqlite3"))?;let mut c=server.connect(trust).await?;c.enable_fixture_mutations()?;
    fs::write(remote.join("mutation-source"),b"keep source")?;
    let token=CancellationToken::new();
    let plan=c.prepare_fixture_mutation(RemotePath::absolute("/fixture/mutation-source")?,
        MutationAction::Rename{target:RemotePath::absolute("/fixture/mutation-target")?},CommitPolicy::ExplicitV3NoReplace,&token).await?;
    let review=plan.review().clone();let confirmation=plan.confirm(&review)?;
    ensure!(matches!(c.commit_fixture_mutation(confirmation,&token).await,Err(Error::Status(StatusCode::Failure))));
    ensure!(fs::read(remote.join("mutation-source"))?==b"keep source");
    ensure!(fs::read(remote.join("mutation-target"))?==b"destination-race-fixture");
    c.close().await?;server.stop().await;Ok(())
}


#[tokio::test]
async fn explicit_local_listing_is_bounded()->Result<()> {
    let t=FixtureTemp::new()?;let local=t.0.join("local");fs::create_dir(&local)?;
    for n in 0..130{fs::write(local.join(format!("item-{n}")),b"synthetic")?;}
    fs::create_dir(local.join("subdir"))?;
    let p=LocalPath::explicit(local.clone())?;let mut d=LocalDirectoryCursor::open(&p)?;
    let mut count=0;let mut pages=0;
    while let Some(page)=d.next_page()?{ensure!(page.len()<=MAX_LOCAL_PAGE);count+=page.len();pages+=1;}
    ensure!(count==131&&pages==2);
    ensure!(matches!(LocalDirectoryCursor::open(&LocalPath::explicit(local.join("item-1"))?),Err(Error::FileType)));
    Ok(())
}
#[cfg(not(feature="fixture-resume"))]
#[tokio::test]
async fn resume_capability_disabled_by_default()->Result<()> {
    let t=FixtureTemp::new()?;let server=Server::start(t.0.clone(),Behavior::Normal).await?;
    let trust=server.trust(&t.0.join("trust.sqlite3"))?;let mut c=server.connect(trust).await?;
    ensure!(matches!(c.enable_fixture_resume(),Err(Error::MutationDisabled)));
    c.close().await?;server.stop().await;Ok(())
}
#[cfg(feature="fixture-resume")]
#[tokio::test]
async fn fixture_download_pause_resume_exact_prefix()->Result<()> {
    let t=FixtureTemp::new()?;let remote=t.0.join("remote");let local=t.0.join("local");fs::create_dir(&remote)?;fs::create_dir(&local)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;
    let trust=server.trust(&t.0.join("trust.sqlite3"))?;let mut c=server.connect(trust).await?;
    c.enable_fixture_resume()?;
    let total=CHUNK*8+19;let offset=CHUNK*2+17;let expected=synthetic_file(&remote.join("resume-source"),total)?;
    let rp=RemotePath::absolute("/fixture/resume-source")?;let lp=LocalPath::explicit(local.join("resume-destination"))?;
    let token=CancellationToken::new();let mut paused_progress=Vec::new();
    let paused=c.pause_fixture_download(rp,lp.clone(),offset as u64,&token,|p|paused_progress.push(p)).await.map_err(|e|anyhow!("{e:?}"))?;
    let review=paused.review().clone();
    ensure!(paused_progress.last().unwrap().stage==TransferStage::Paused);
    ensure!(review.offset==offset as u64&&review.total==total as u64&&review.source_sha256==expected);
    ensure!(!lp.as_path().exists()&&review.partial.as_path().metadata()?.len()==offset as u64);
    ensure!(hash_file(review.partial.as_path())?==review.prefix_sha256);
    let mut progress=Vec::new();
    let receipt=c.resume_fixture_download(paused.confirm(&review).map_err(|e|anyhow!("{e:?}"))?,&token,|p|progress.push(p)).await.map_err(|e|anyhow!("{e:?}"))?;
    ensure!(matches!(receipt,Receipt::Completed{bytes,sha256,temp_cleanup:None}if bytes==total as u64&&sha256==expected));
    ensure!(hash_file(lp.as_path())?==expected&&!review.partial.as_path().exists());
    let first=progress.iter().find(|p|p.stage==TransferStage::Transferring).unwrap();
    ensure!(first.bytes>offset as u64&&first.bytes<=offset as u64+CHUNK as u64);
    ensure!(server.metrics.max_read.load(Ordering::SeqCst)<=CHUNK);
    println!("fixture resumed offset={offset}, total={total}, max read={}",server.metrics.max_read.load(Ordering::SeqCst));
    c.close().await?;server.stop().await;Ok(())
}
#[cfg(feature="fixture-resume")]
#[tokio::test]
async fn fixture_resume_rejects_source_partial_target_cancel_and_foreign_token()->Result<()> {
    let t=FixtureTemp::new()?;let remote=t.0.join("remote");let local=t.0.join("local");fs::create_dir(&remote)?;fs::create_dir(&local)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;
    let trust=server.trust(&t.0.join("trust.sqlite3"))?;let mut c=server.connect(trust.clone()).await?;
    c.enable_fixture_resume()?;
    let total=CHUNK*4+13;let offset=CHUNK+11;let token=CancellationToken::new();
    let source=remote.join("resume-source");
    synthetic_file(&source,total)?;
    let rp=RemotePath::absolute("/fixture/resume-source")?;
    let mut partial_count=0;
    for scenario in ["changed-source","changed-prefix","existing-target","cancelled","foreign","wrong-confirm","discard"] {
        let lp=LocalPath::explicit(local.join(format!("resume-{scenario}")))?;
        let paused=c.pause_fixture_download(rp.clone(),lp.clone(),offset as u64,&token,|_|{}).await.map_err(|e|anyhow!("{e:?}"))?;
        let r=paused.review().clone();
        if scenario=="discard" {
            c.discard_fixture_paused(paused,&r,&token).await.map_err(|e|anyhow!("{e:?}"))?;
            ensure!(!r.partial.as_path().exists()&&!lp.as_path().exists());continue
        }
        let mut wrong=r.clone();wrong.offset-=1;
        if scenario=="wrong-confirm" {
            ensure!(matches!(paused.confirm(&wrong),Err(TaskError{kind:Error::ConfirmationRequired,..})));
            ensure!(r.partial.as_path().exists()&&!lp.as_path().exists());partial_count+=1;continue
        }
        if scenario=="changed-source" {
            let mut f=OpenOptions::new().write(true).open(&source)?;f.write_all(b"changed!")?;
        }
        if scenario=="changed-prefix" {
            let mut f=OpenOptions::new().write(true).open(r.partial.as_path())?;f.write_all(b"tampered")?;
        }
        if scenario=="existing-target"{fs::write(lp.as_path(),b"do not overwrite")?}
        let confirmation=paused.confirm(&r).map_err(|e|anyhow!("{e:?}"))?;
        let cancel=CancellationToken::new();if scenario=="cancelled"{cancel.cancel()}
        let result=if scenario=="foreign"{
            let mut other=server.connect(trust.clone()).await?;other.enable_fixture_resume()?;
            let outcome=other.resume_fixture_download(confirmation,&token,|_|{}).await;
            other.close().await?;outcome
        }else{c.resume_fixture_download(confirmation,&cancel,|_|{}).await};
        let e=result.unwrap_err();
        let expected=match scenario{
            "existing-target"=>Error::Collision,"cancelled"=>Error::Cancelled,"foreign"=>Error::ConfirmationRequired,_=>Error::SourceChanged,
        };
        ensure!(e.kind==expected&&e.temp==Some(TempArtifact::Local(r.partial.clone())), "scenario {scenario}: {e:?}");
        ensure!(r.partial.as_path().exists());partial_count+=1;
        if scenario=="existing-target"{ensure!(fs::read(lp.as_path())?==b"do not overwrite")}else{ensure!(!lp.as_path().exists())}
    }
    ensure!(partial_count==6);
    // The source is generated fixture content; other selected path is refused.
    let bad=LocalPath::explicit(local.join("non-resume-target"))?;
    ensure!(matches!(c.pause_fixture_download(rp,bad,offset as u64,&token,|_|{}).await,Err(TaskError{kind:Error::MutationDisabled,..})));
    c.close().await?;server.stop().await;Ok(())
}

#[cfg(all(windows,feature="held-transfer-probe"))]
struct NativeHeld(tac_native_handle_fixture::Source);
#[cfg(all(windows,feature="held-transfer-probe"))]
impl HeldSource for NativeHeld{
    fn size(&self)->u64{self.0.len()}
    fn read_chunk(&mut self,b:&mut[u8])->std::result::Result<usize,Error>{self.0.read_chunk(b).map_err(|_|Error::SourceChanged)}
    fn verify(&mut self,hash:[u8;32])->std::result::Result<(),Error>{self.0.verify(hash).map_err(|_|Error::SourceChanged)}
}
#[cfg(all(windows,feature="held-transfer-probe"))]
#[tokio::test]
async fn generated_encrypted_held_folder_bidirectional_transfer()->Result<()>{
    use tac_native_handle_fixture::{Fixture,held_folder::HeldFolder};
    let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");fs::create_dir(&remote)?;
    let bytes=131085;let remote_sha=synthetic_file(&remote.join("sample.bin"),bytes)?;
    let server=Server::start(remote.clone(),Behavior::Normal).await?;let trust=server.trust(&temp.0.join("trust.sqlite3"))?;
    let root=Fixture::new().map_err(|e|anyhow!("{e:?}"))?;let local=root.synthetic_leaf_path("upload.bin").map_err(|e|anyhow!("{e:?}"))?;let local_sha=synthetic_file(&local,bytes+17)?;
    let mut folder=HeldFolder::from_selected(root).map_err(|e|anyhow!("{e:?}"))?;
    let page=folder.refresh().map_err(|e|anyhow!("{e:?}"))?;let entry=page.rows.iter().find(|r|r.name=="upload.bin").unwrap().id;
    let claim=||->Result<NativeHeld>{Ok(NativeHeld(folder.sources(page.epoch,&[entry]).map_err(|e|anyhow!("{e:?}"))?.pop().unwrap().1))};
    let mut conn=server.connect(trust.clone()).await?;let target=RemotePath::absolute("/fixture/upload.bin")?;
    let mut denied=claim()?;ensure!(conn.upload_held_fixture(&mut denied,&target,false,&CancellationToken::new(),|_|{}).await.unwrap_err().kind==Error::CommitUnsupported);drop(denied);
    let mut input=claim()?;let receipt=conn.upload_held_fixture(&mut input,&target,true,&CancellationToken::new(),|_|{}).await.map_err(|e|anyhow!("{e:?}"))?;drop(input);
    ensure!(matches!(receipt,Receipt::Completed{bytes:n,sha256,temp_cleanup:None}if n==(bytes+17)as u64&&sha256==local_sha));ensure!(hash_file(&remote.join("upload.bin"))?==local_sha);
    let mut duplicate=claim()?;ensure!(conn.upload_held_fixture(&mut duplicate,&target,true,&CancellationToken::new(),|_|{}).await.unwrap_err().kind==Error::Collision);drop(duplicate);
    let cancel=CancellationToken::new();let mut input=claim()?;let cancelled=RemotePath::absolute("/fixture/cancelled.bin")?;
    ensure!(conn.upload_held_fixture(&mut input,&cancelled,true,&cancel,|p|if p.stage==TransferStage::Transferring{cancel.cancel()}).await.unwrap_err().kind==Error::Cancelled);drop(input);
    ensure!(!remote.join("cancelled.bin").exists()&&clean(&remote)?);
    conn.close().await?;
    // Opposite direction uses existing generated-only descriptor read, held
    // native destination and exact actor-owned remote listing entry.
    let mut read=ReadOnlySftp::connect(server.config(),AuthMaterial::Password(Zeroizing::new(PASS.into())),trust).await?;
    let mut cursor=read.open_directory(&RemotePath::absolute("/fixture")?).await?;let mut selected=None;
    while let Some(rows)=cursor.next_page().await?{for r in rows{if r.path.as_bytes()==b"/fixture/sample.bin"{selected=Some(r)}}}
    cursor.close().await?;drop(cursor);let entry=selected.ok_or_else(||anyhow!("sample missing"))?;
    let dest=folder.destination(page.epoch).map_err(|e|anyhow!("{e:?}"))?;
    let mut t=dest.target("received.bin").map_err(|e|anyhow!("{e:?}"))?;
    let (n,hash)=read.read_descriptor_fixture(&entry,&CancellationToken::new(),|b,_,_|t.append(b).map_err(|_|Error::Cleanup)).await?;
    ensure!(n==bytes as u64&&hash==remote_sha);t.verify(n,hash).map_err(|e|anyhow!("{e:?}"))?;t.commit(false).map_err(|e|anyhow!("{e:?}"))?;
    ensure!(hash_file(&local.with_file_name("received.bin"))?==remote_sha);
    let mut t=dest.target("received.bin").map_err(|e|anyhow!("{e:?}"))?;
    let (n,hash)=read.read_descriptor_fixture(&entry,&CancellationToken::new(),|b,_,_|t.append(b).map_err(|_|Error::Cleanup)).await?;
    t.verify(n,hash).map_err(|e|anyhow!("{e:?}"))?;ensure!(matches!(t.commit(false),Err(tac_native_handle_fixture::Fault::Collision)));
    ensure!(hash_file(&local.with_file_name("received.bin"))?==remote_sha);
    let cancel=CancellationToken::new();let mut t=dest.target("cancelled.bin").map_err(|e|anyhow!("{e:?}"))?;
    ensure!(matches!(read.read_descriptor_fixture(&entry,&cancel,|b,_,_|{t.append(b).map_err(|_|Error::Cleanup)?;cancel.cancel();Ok(())}).await,Err(Error::Cancelled)));
    t.cancel().map_err(|e|anyhow!("{e:?}"))?;ensure!(!local.with_file_name("cancelled.bin").exists()&&clean(local.parent().unwrap())?);
    ensure!(server.metrics.max_read.load(Ordering::SeqCst)<=CHUNK&&server.metrics.max_write.load(Ordering::SeqCst)<=CHUNK);
    read.close().await?;server.stop().await;println!("HELD FOLDER ENCRYPTED LOOPBACK BOTH DIRECTIONS, HASH, NO OVERWRITE, CANCEL PASS");Ok(())
}
#[cfg(all(windows,feature="held-transfer-probe"))]
#[tokio::test]
async fn generated_hardlink_capability_no_fallback_and_uncertain_commit()->Result<()>{
    use tac_native_handle_fixture::{Fixture,held_folder::HeldFolder};
    let root=Fixture::new().map_err(|e|anyhow!("{e:?}"))?;let local=root.synthetic_leaf_path("upload.bin").map_err(|e|anyhow!("{e:?}"))?;let sha=synthetic_file(&local,32771)?;
    let mut folder=HeldFolder::from_selected(root).map_err(|e|anyhow!("{e:?}"))?;let page=folder.refresh().map_err(|e|anyhow!("{e:?}"))?;let id=page.rows[0].id;
    let claim=||->Result<NativeHeld>{Ok(NativeHeld(folder.sources(page.epoch,&[id]).map_err(|e|anyhow!("{e:?}"))?.pop().unwrap().1))};
    for (behavior,expected) in [(Behavior::Normal,"unsupported"),(Behavior::HardlinkAlias,"alias"),(Behavior::HardlinkDenied,"denied"),(Behavior::Hardlink,"success"),(Behavior::HardlinkRace,"race"),(Behavior::HardlinkCleanupDenied,"cleanup"),(Behavior::HardlinkDelayedAck,"unknown")]{
        let temp=FixtureTemp::new()?;let remote=temp.0.join("remote");fs::create_dir(&remote)?;
        let server=Server::start(remote.clone(),behavior).await?;let trust=server.trust(&temp.0.join("trust.sqlite3"))?;let mut c=server.connect(trust).await?;
        ensure!(c.capabilities().hardlink_advertised==(expected!="unsupported"));
        let target=RemotePath::absolute("/fixture/result.bin")?;let mut input=claim()?;
        let result=c.upload_held_hardlink_fixture(&mut input,&target,true,&CancellationToken::new(),|_|{}).await;drop(input);
        let destination=remote.join("result.bin");
        match expected{
            "unsupported"=>{ensure!(result.unwrap_err().kind==Error::CommitUnsupported);ensure!(!destination.exists()&&clean(&remote)?)},
            "alias"=>{ensure!(result.unwrap_err().kind==Error::InvalidPath);ensure!(!destination.exists()&&clean(&remote)?)},
            "denied"=>{ensure!(result.is_err());ensure!(!destination.exists()&&clean(&remote)?)},
            "success"=>{ensure!(matches!(result,Ok(Receipt::Completed{bytes:32771,sha256,temp_cleanup:None})if sha256==sha));ensure!(hash_file(&destination)?==sha&&clean(&remote)?)},
            "race"=>{ensure!(result.unwrap_err().kind==Error::Collision);ensure!(fs::read(&destination)?==b"competing-hardlink-target"&&clean(&remote)?)},
            "cleanup"=>{ensure!(matches!(result,Ok(Receipt::Completed{bytes:32771,sha256,temp_cleanup:Some(TempArtifact::Remote(_))})if sha256==sha));ensure!(hash_file(&destination)?==sha&&!clean(&remote)?)},
            "unknown"=>{let failure=result.unwrap_err();ensure!(failure.kind==Error::CommitUnknown&&matches!(failure.temp,Some(TempArtifact::Remote(_))));ensure!(c.is_poisoned()&&hash_file(&destination)?==sha&&!clean(&remote)?)},
            _=>return Err(anyhow!("unexpected test case"))
        }
        let _=c.close().await;server.stop().await;
    }
    println!("GENERATED HARDLINK ADVERTISEMENT CANONICAL CHECK RACE UNSUPPORTED CLEANUP AND LOST ACK PASS");
    Ok(())
}