/*! Opt-in generated Windows secure log foundation. No production caller, local
NTFS only and no path/IPC supplied by renderer. ACL created with object, never
post-hoc. Existing SFTP adapter is unchanged when feature absent. */
use super::*;
use std::{collections::BTreeMap,io,sync::{Arc,Mutex}};
use windows_sys::Win32::{Security::{*,Authorization::{GetSecurityInfo,SE_FILE_OBJECT}},System::Threading::{GetCurrentProcess,OpenProcessToken}};
const MAX_SEGMENTS:usize=64;
const MAX_SEGMENT_BYTES:u64=64*1024*1024;
const MAX_PROBE_READ:u64=1024*1024;
// WinNT.h standard ACCESS_ALLOWED_ACE_TYPE and SECURITY_DESCRIPTOR_REVISION.
const ALLOW_ACE:u8=0;
const SD_REVISION:u32=1;

fn last()->Fault{Fault::Win32(unsafe{GetLastError()})}
fn io_fault(_:Fault)->io::Error{io::Error::other("private log fixture I/O refused")}
struct OwnerSid{words:Vec<u32>,len:usize}
impl OwnerSid{
 fn ptr(&self)->PSID{self.words.as_ptr().cast_mut().cast()}
 fn get()->Result<Self>{
  let mut token:HANDLE=null_mut();
  if unsafe{OpenProcessToken(GetCurrentProcess(),TOKEN_QUERY,&mut token)}==0{return Err(last())}
  if token.is_null()||token==INVALID_HANDLE_VALUE{return Err(Fault::Identity)}
  let handle=unsafe{OwnedHandle::from_raw_handle(token)};
  let mut elevation=TOKEN_ELEVATION::default();let mut got=0;
  if unsafe{GetTokenInformation(raw(&handle),TokenElevation,(&mut elevation as *mut TOKEN_ELEVATION).cast(),size_of::<TOKEN_ELEVATION>() as u32,&mut got)}==0||got!=size_of::<TOKEN_ELEVATION>() as u32{return Err(Fault::Unsupported)}
  if elevation.TokenIsElevated!=0{return Err(Fault::Unsupported)}
  let mut len=0;
  let r=unsafe{GetTokenInformation(raw(&handle),TokenUser,null_mut(),0,&mut len)};
  if r!=0||unsafe{GetLastError()}!=ERROR_INSUFFICIENT_BUFFER||len<size_of::<TOKEN_USER>() as u32||len>4096{return Err(Fault::Identity)}
  let mut bytes=vec![0usize;(len as usize).div_ceil(size_of::<usize>())];let size=bytes.len()*size_of::<usize>();let mut used=0;
  if unsafe{GetTokenInformation(raw(&handle),TokenUser,bytes.as_mut_ptr().cast(),len,&mut used)}==0||used>len||used<size_of::<TOKEN_USER>() as u32{return Err(last())}
  let sid=unsafe{(*(bytes.as_ptr().cast::<TOKEN_USER>())).User.Sid};let start=bytes.as_ptr() as usize;let at=sid as usize;
  if sid.is_null()||at<start||at.checked_add(8).is_none_or(|v|v>start+size){return Err(Fault::Identity)}
  // TokenUser is OS-returned, but check the SID subauthority length within the
  // allocated aligned buffer before passing it to the Win32 SID helpers.
  let count=unsafe{*((sid as *const u8).add(1))} as usize;let expected=8+4*count;
  if count>15||at.checked_add(expected).is_none_or(|v|v>start+used as usize)||unsafe{IsValidSid(sid)}==0||unsafe{GetLengthSid(sid)} as usize!=expected{return Err(Fault::Identity)}
  let mut words=vec![0u32;expected.div_ceil(4)];
  unsafe{std::ptr::copy_nonoverlapping(sid.cast::<u8>(),words.as_mut_ptr().cast::<u8>(),expected)}
  Ok(Self{words,len:expected})
 }
 fn with_sd<T>(&self,call:impl FnOnce(*const SECURITY_DESCRIPTOR)->Result<T>)->Result<T>{
  let mut acl_words=[0u32;64];let acl=acl_words.as_mut_ptr().cast::<ACL>();let acl_len=(acl_words.len()*4) as u32;
  let mut sd=SECURITY_DESCRIPTOR::default();let p=(&mut sd as *mut SECURITY_DESCRIPTOR).cast();
  if unsafe{InitializeAcl(acl,acl_len,ACL_REVISION)}==0
   ||unsafe{AddAccessAllowedAceEx(acl,ACL_REVISION,0,FILE_ALL_ACCESS,self.ptr())}==0
   ||unsafe{InitializeSecurityDescriptor(p,SD_REVISION)}==0
   ||unsafe{SetSecurityDescriptorOwner(p,self.ptr(),0)}==0
   ||unsafe{SetSecurityDescriptorDacl(p,1,acl,0)}==0
   ||unsafe{SetSecurityDescriptorControl(p,SE_DACL_PROTECTED,SE_DACL_PROTECTED)}==0
   ||unsafe{IsValidSecurityDescriptor(p)}==0{return Err(last())}
  // Stack SD / ACL and owned SID stay live throughout synchronous NtCreateFile.
  call(&sd)
 }
 fn verify(&self,h:HANDLE)->Result<()>{
  let mut owner:PSID=null_mut();let mut acl:*mut ACL=null_mut();let mut sd:PSECURITY_DESCRIPTOR=null_mut();
  let rc=unsafe{GetSecurityInfo(h,SE_FILE_OBJECT,OWNER_SECURITY_INFORMATION|DACL_SECURITY_INFORMATION,&mut owner,null_mut(),&mut acl,null_mut(),&mut sd)};
  struct Local(PSECURITY_DESCRIPTOR);impl Drop for Local{fn drop(&mut self){if !self.0.is_null(){unsafe{LocalFree(self.0.cast());}}}}
  let _sd=Local(sd);
  if rc!=ERROR_SUCCESS{return Err(Fault::Win32(rc))}
  if sd.is_null()||owner.is_null()||acl.is_null()||unsafe{IsValidSecurityDescriptor(sd)}==0||unsafe{IsValidSid(owner)}==0||unsafe{EqualSid(owner,self.ptr())}==0{return Err(Fault::Identity)}
  let mut control=0;let mut revision=0;
  if unsafe{GetSecurityDescriptorControl(sd,&mut control,&mut revision)}==0||control&(SE_DACL_PRESENT|SE_DACL_PROTECTED)!=(SE_DACL_PRESENT|SE_DACL_PROTECTED){return Err(Fault::Identity)}
  let mut info=ACL_SIZE_INFORMATION::default();
  if unsafe{GetAclInformation(acl,(&mut info as *mut ACL_SIZE_INFORMATION).cast(),size_of::<ACL_SIZE_INFORMATION>() as u32,AclSizeInformation)}==0||info.AceCount!=1{return Err(Fault::Identity)}
  let mut entry:*mut core::ffi::c_void=null_mut();
  if unsafe{GetAce(acl,0,&mut entry)}==0||entry.is_null(){return Err(Fault::Identity)}
  let header=unsafe{&*entry.cast::<windows_sys::Win32::Security::ACE_HEADER>()};
  let offset=offset_of!(ACCESS_ALLOWED_ACE,SidStart);
  if header.AceType!=ALLOW_ACE||header.AceFlags!=0||header.AceSize as usize!=offset+self.len||header.AceSize as u32>info.AclBytesInUse{return Err(Fault::Identity)}
  let allow=unsafe{&*entry.cast::<ACCESS_ALLOWED_ACE>()};
  let sid=(&allow.SidStart as *const u32).cast_mut().cast();
  if allow.Mask!=FILE_ALL_ACCESS||unsafe{IsValidSid(sid)}==0||unsafe{GetLengthSid(sid)} as usize!=self.len||unsafe{EqualSid(sid,self.ptr())}==0{return Err(Fault::Identity)}
  Ok(())
 }
}
fn create_secure(parent:HANDLE,leaf_name:&str,directory:bool,sid:&OwnerSid)->Result<OwnedHandle>{
 let mut name=leaf(leaf_name)?;let bytes=u16::try_from(name.len()*2).map_err(|_|Fault::InvalidLeaf)?;
 let u=UNICODE_STRING{Length:bytes,MaximumLength:bytes,Buffer:name.as_mut_ptr()};
 sid.with_sd(|descriptor|{
  let a=OBJECT_ATTRIBUTES{Length:size_of::<OBJECT_ATTRIBUTES>() as u32,RootDirectory:parent,ObjectName:&u,Attributes:OBJ_CASE_INSENSITIVE|OBJ_DONT_REPARSE,SecurityDescriptor:descriptor,SecurityQualityOfService:null()};
  let mut h:HANDLE=null_mut();let mut ios=IO_STATUS_BLOCK::default();
  let access=if directory{FILE_LIST_DIRECTORY|FILE_ADD_FILE|FILE_ADD_SUBDIRECTORY|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|READ_CONTROL|SYNCHRONIZE}else{FILE_READ_DATA|FILE_WRITE_DATA|FILE_READ_ATTRIBUTES|READ_CONTROL|SYNCHRONIZE};
  // FILE_CREATE cannot open an existing child. Directory creation uses the
  // documented directory option; do not guess a DIRECTORY+REPARSE flag pair.
  let opts=FILE_SYNCHRONOUS_IO_NONALERT|if directory{FILE_DIRECTORY_FILE}else{FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT};
  let attrs=if directory{FILE_ATTRIBUTE_DIRECTORY}else{FILE_ATTRIBUTE_NORMAL};
  let status=unsafe{NtCreateFile(&mut h,access,&a,&mut ios,null(),attrs,if directory{FILE_SHARE_READ}else{0},FILE_CREATE,opts,null(),0)};
  if status!=0{return if status==STATUS_OBJECT_NAME_COLLISION{Err(Fault::Collision)}else{Err(Fault::Native(status))}}
  if h.is_null()||h==INVALID_HANDLE_VALUE{return Err(Fault::Identity)}
  let owned=unsafe{OwnedHandle::from_raw_handle(h)};
  let mut flags=0;
  if ios.Information!=2||unsafe{GetHandleInformation(raw(&owned),&mut flags)}==0||flags&HANDLE_FLAG_INHERIT!=0{return Err(Fault::Identity)}
  identity(raw(&owned),directory)?;ntfs(raw(&owned))?;sid.verify(raw(&owned))?;
  Ok(owned)
 })
}
#[derive(Clone,Copy)]struct Entry{id:Identity,closed:Option<u64>,digest:Option<[u8;32]>}
struct Root{parent:Arc<Fixture>,dir:OwnedHandle,id:Identity,sid:OwnerSid,path:PathBuf,manifest:Mutex<BTreeMap<(Uuid,u32),Entry>>}
impl Root{
 fn check(&self)->Result<()>{
  self.parent.check()?;let now=identity(raw(&self.dir),true)?;
  if !same_object(self.id,now)||self.id.volume!=self.parent.id.volume{return Err(Fault::Identity)}
  self.sid.verify(raw(&self.dir))
 }
}
#[derive(Clone)]
pub struct PrivateDirectory(Arc<Root>);
/// Generated application probe only. Pinned parent shared by independent session roots.
pub struct ProbeParent(Arc<Fixture>);
/// Only the host-resolved fixed TAC app-local-data root may initialize normal
/// protected storage. Existing verified folders are opened, never re-ACL'd.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
enum HistoryProvenance{Application,GeneratedFixture,GeneratedApplicationFixture}
pub struct ApplicationParent(Arc<Fixture>,HistoryProvenance,Mutex<()>);
impl ApplicationParent{
 pub fn prepare(path:&std::path::Path)->Result<Self>{
  let root=picker::known_local_appdata(path)?;
  let app=app_child(root,"local.tac.workbenchdev",false)?;
  let data=app_child(app,"ordinary-ssh-v014",false)?;
  if data.path!=path{return Err(Fault::Identity)}
  Ok(Self(Arc::new(app_child(data,"secure-recordings-v1",true)?),HistoryProvenance::Application,Mutex::new(())))
 }
 pub fn generated_probe(path:&std::path::Path)->Result<Self>{
  let root=picker::probe_log_parent(path)?;
  let app=app_child(root,"tac-generated-app",false)?;
  let data=app_child(app,"ordinary-ssh-v014",false)?;
  Ok(Self(Arc::new(app_child(data,"secure-recordings-v1",true)?),HistoryProvenance::GeneratedFixture,Mutex::new(())))
 }
 /// Exact generated app-format probe: only the separately admitted generated
 /// parent, never a real user's application path.
 pub fn generated_application_probe(path:&std::path::Path)->Result<Self>{let mut p=Self::generated_probe(path)?;p.1=HistoryProvenance::GeneratedApplicationFixture;Ok(p)}
 pub fn session(&self,id:Uuid)->Result<PrivateDirectory>{PrivateDirectory::create_named(self.0.clone(),format!("session-log-{id}"))}
}
fn app_child(mut parent:Fixture,name:&str,private:bool)->Result<Fixture>{
 parent.check()?;let sid=OwnerSid::get()?;
 let h=match create_secure(raw(&parent.dir),name,true,&sid){
   Ok(h)=>h,
   Err(Fault::Collision)=>{
     let mut n=leaf(name)?;
     native(&mut n,raw(&parent.dir),FILE_LIST_DIRECTORY|FILE_ADD_FILE|FILE_ADD_SUBDIRECTORY|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE|if private{READ_CONTROL}else{0},FILE_SHARE_READ,FILE_OPEN,FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?
   },
   Err(e)=>return Err(e)
 };
 let id=identity(raw(&h),true)?;ntfs(raw(&h))?;if private{sid.verify(raw(&h))?;}
 if id.volume!=parent.id.volume{return Err(Fault::Identity)}
 let path=parent.path.join(name);parent._ancestors.push(parent.dir);
 Ok(Fixture{dir:h,id,path,_ancestors:parent._ancestors})
}
impl ProbeParent{
 pub fn acquire(path:&std::path::Path)->Result<Self>{Ok(Self(Arc::new(picker::probe_log_parent(path)?)))}
 pub fn session(&self)->Result<PrivateDirectory>{PrivateDirectory::create_under(self.0.clone())}
 pub fn session_named(&self,id:Uuid)->Result<PrivateDirectory>{PrivateDirectory::create_named(self.0.clone(),format!("session-log-{id}"))}
}
pub struct ProtectedSegment{root:Arc<Root>,file:Option<File>,key:(Uuid,u32),id:Identity,written:u64,cap:u64,digest:Sha256}
#[derive(Debug,PartialEq,Eq)]
pub struct PreviewRow{pub index:u32,pub bytes:u64}
fn name(id:Uuid,index:u32)->Result<String>{if !(1..=MAX_SEGMENTS as u32).contains(&index){return Err(Fault::InvalidLeaf)}Ok(format!("{id}.{index:06}.log"))}
impl PrivateDirectory{
 /// Only a new unique leaf below this compile-time synthetic crate root.
 pub fn generated()->Result<Self>{
  let parent=Arc::new(picker::private_log_parent()?);Self::create_under(parent)}
 fn create_under(parent:Arc<Fixture>)->Result<Self>{Self::create_named(parent,format!("private-log-probe-{}",Uuid::new_v4()))}
 fn create_named(parent:Arc<Fixture>,leaf:String)->Result<Self>{let sid=OwnerSid::get()?;
  let dir=create_secure(raw(&parent.dir),&leaf,true,&sid)?;
  let id=identity(raw(&dir),true)?;if id.volume!=parent.id.volume{return Err(Fault::Identity)}
  let path=parent.path.join(&leaf);
  let root=Self(Arc::new(Root{parent,dir,id,sid,path,manifest:Mutex::new(BTreeMap::new())}));root.0.check()?;Ok(root)
 }
 pub fn create_segment(&self,session:Uuid,index:u32,cap:u64)->Result<ProtectedSegment>{
  if !(8..=MAX_SEGMENT_BYTES).contains(&cap){return Err(Fault::Unsupported)}
  let leaf=name(session,index)?;self.0.check()?;
  let mut map=self.0.manifest.lock().map_err(|_|Fault::Identity)?;
  if map.len()>=MAX_SEGMENTS||map.contains_key(&(session,index)){return Err(Fault::Collision)}
  let h=create_secure(raw(&self.0.dir),&leaf,false,&self.0.sid)?;
  let id=identity(raw(&h),false)?;
  if id.volume!=self.0.id.volume||id.size!=0{return Err(Fault::Identity)}
  map.insert((session,index),Entry{id,closed:None,digest:None});
  Ok(ProtectedSegment{root:self.0.clone(),file:Some(File::from(h)),key:(session,index),id,written:0,cap,digest:Sha256::new()})
 }
 fn reopen_closed(&self,session:Uuid,index:u32,expected:Entry)->Result<File>{
  self.0.check()?;let mut leaf=leaf(&name(session,index)?)?;
  let size=expected.closed.ok_or(Fault::Identity)?;
  let h=native(&mut leaf,raw(&self.0.dir),FILE_READ_DATA|FILE_READ_ATTRIBUTES|READ_CONTROL|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
  let id=identity(raw(&h),false)?;
  if expected.id!=id||id.size!=size{return Err(Fault::Identity)}
  self.0.sid.verify(raw(&h))?;Ok(File::from(h))
 }
 fn entries(&self,session:Uuid,count:u32)->Result<Vec<Entry>>{
  if !(1..=MAX_SEGMENTS as u32).contains(&count){return Err(Fault::InvalidLeaf)}
  let map=self.0.manifest.lock().map_err(|_|Fault::Identity)?;
  if map.keys().filter(|(id,_)|*id==session).count()!=count as usize{return Err(Fault::Identity)}
  (1..=count).map(|i|map.get(&(session,i)).copied().ok_or(Fault::Identity)).collect()
 }
 /// Exact in-memory generated manifest only; no pathname enumeration/delete.
 pub fn preview(&self,session:Uuid,count:u32)->Result<Vec<PreviewRow>>{
  let entries=self.entries(session,count)?;
  entries.into_iter().enumerate().map(|(i,e)|{let index=i as u32+1;let _same_handle=self.reopen_closed(session,index,e)?;Ok(PreviewRow{index,bytes:e.closed.ok_or(Fault::Identity)?})}).collect()
 }
 /// Synthetic test-equivalence helper only, bounded total. No historical
 /// caller/path or IPC. Each file reacquired relative by exact manifest.
 pub fn read_generated_closed(&self,session:Uuid,count:u32)->Result<Vec<u8>>{
  let entries=self.entries(session,count)?;let mut data=Vec::new();
  for(i,e)in entries.into_iter().enumerate(){
   let size=e.closed.ok_or(Fault::Identity)?;
   if (data.len() as u64).checked_add(size).is_none_or(|n|n>MAX_PROBE_READ){return Err(Fault::Unsupported)}
   let mut f=self.reopen_closed(session,i as u32+1,e)?;
   let before=data.len();(&mut f).take(size+1).read_to_end(&mut data).map_err(|_|Fault::Io)?;
   if data.len()-before!=size as usize{return Err(Fault::Integrity)}
   let after=identity(file_raw(&f),false)?;if e.id!=after||after.size!=size{return Err(Fault::Identity)}
  }
  Ok(data)
 }
}
impl Write for ProtectedSegment{
 fn write(&mut self,bytes:&[u8])->io::Result<usize>{
  if bytes.len() as u64>self.cap-self.written{return Err(io::Error::other("private log segment limit"))}
  let n=self.file.as_mut().ok_or_else(||io::Error::other("closed segment"))?.write(&bytes[..bytes.len().min(CHUNK)])?;self.digest.update(&bytes[..n]);self.written+=n as u64;Ok(n)
 }
 fn flush(&mut self)->io::Result<()>{self.file.as_mut().ok_or_else(||io::Error::other("closed segment"))?.flush()}
}
impl ProtectedSegment{
 pub fn finish(mut self)->Result<()>{
  let mut file=self.file.take().ok_or(Fault::Identity)?;
  file.flush().map_err(|_|Fault::Io)?;file.sync_all().map_err(|_|Fault::Io)?;
  self.root.check()?;let current=identity(file_raw(&file),false)?;
  if !same_object(self.id,current)||current.size!=self.written{return Err(Fault::Identity)}
  self.root.sid.verify(file_raw(&file))?;
  drop(file);
  // File close may update the final NTFS write/change timestamps. Reacquire
  // only this exact generated manifest leaf, same pinned directory, no-follow,
  // and prove stable object/size/ACL before recording its final metadata.
  let mut w=leaf(&name(self.key.0,self.key.1)?)?;
  let h=native(&mut w,raw(&self.root.dir),FILE_READ_DATA|FILE_READ_ATTRIBUTES|READ_CONTROL|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
  let final_id=identity(raw(&h),false)?;
  if !same_object(current,final_id)||final_id.size!=self.written{return Err(Fault::Identity)}
  self.root.sid.verify(raw(&h))?;
  let mut map=self.root.manifest.lock().map_err(|_|Fault::Identity)?;let e=map.get_mut(&self.key).ok_or(Fault::Identity)?;
  if !same_object(e.id,self.id)||e.closed.is_some(){return Err(Fault::Identity)}
  e.id=final_id;e.closed=Some(self.written);e.digest=Some(self.digest.finalize().into());Ok(())
 }
}
#[path = "private_log_history.rs"]
pub mod history;
pub fn fixture_io<T>(v:Result<T>)->io::Result<T>{v.map_err(io_fault)}
#[cfg(test)]mod tests{
 use super::*;
 static CASE_LOCK:Mutex<()>=Mutex::new(());
 #[test]fn atomic_owner_dacl_verified_before_write_collision_and_bounds(){let _guard=CASE_LOCK.lock().unwrap();
  let d=PrivateDirectory::generated().unwrap();
  let id=Uuid::new_v4();let mut s=d.create_segment(id,1,16385).unwrap();
  assert!(d.preview(id,1).is_err());assert!(d.create_segment(id,1,16385).is_err());assert!(fs::OpenOptions::new().write(true).open(d.0.path.join(name(id,1).unwrap())).is_err());
  let bytes:Vec<u8>=(0..16385).map(|x|(x%251)as u8).collect();s.write_all(&bytes).unwrap();
  assert!(s.write_all(b"x").is_err());s.finish().unwrap();assert_eq!(d.preview(id,1).unwrap(),vec![PreviewRow{index:1,bytes:16385}]);assert_eq!(d.read_generated_closed(id,1).unwrap(),bytes);
  assert!(d.preview(id,2).is_err());assert!(d.preview(Uuid::new_v4(),1).is_err());assert!(d.create_segment(id,0,8).is_err());
  let other=Uuid::new_v4();let mut old=File::from(create_secure(raw(&d.0.dir),&name(other,1).unwrap(),false,&d.0.sid).unwrap());old.write_all(b"sentinel").unwrap();old.sync_all().unwrap();drop(old);
  assert!(matches!(d.create_segment(other,1,8),Err(Fault::Collision)));
  let p=d.0.path.join(name(other,1).unwrap());assert_eq!(fs::read(&p).unwrap(),b"sentinel");
  let moved=d.0.path.with_file_name(format!("private-log-moved-{}",Uuid::new_v4()));
  assert!(fs::rename(&d.0.path,&moved).is_err());
  // Generated hardlink only; no deletion. Manifest revalidation must refuse.
  let source=d.0.path.join(name(id,1).unwrap());let alias=d.0.path.join("generated-alias.log");
  match fs::hard_link(&source,&alias){Ok(())=>{assert!(d.preview(id,1).is_err());assert!(d.read_generated_closed(id,1).is_err());println!("generated hardlink created; manifest refused actual changed link count");},
   Err(e) if e.raw_os_error()==Some(32)=>{assert!(!alias.exists());assert_eq!(d.read_generated_closed(id,1).unwrap(),bytes);println!("generated hardlink mutation denied by held-directory sharing protection; post-link manifest check NOT_TESTED");},Err(e)=>panic!("unexpected hardlink fixture failure: {e}")}
  println!("V028 actual non-elevated NTFS atomic owner-only protected DACL on directory/file same handles, no inheritance, file cap, exclusive collision, active writer and held directory rename denied PASS");
 }
 #[test]fn active_abandoned_segment_not_previewable(){let _guard=CASE_LOCK.lock().unwrap();
  let d=PrivateDirectory::generated().unwrap();let id=Uuid::new_v4();let mut s=d.create_segment(id,1,8).unwrap();s.write_all(b"partial").unwrap();drop(s);
  assert!(d.preview(id,1).is_err());assert!(d.create_segment(id,1,8).is_err());assert!(d.read_generated_closed(id,1).is_err());
  println!("V028 unfinished generated file remains inaccessible via manifest; no overwrite/delete");
 }
 #[test]fn generated_reparse_attempt_and_closed_identity_change(){
  use std::os::windows::process::CommandExt;
  let _guard=CASE_LOCK.lock().unwrap();let d=PrivateDirectory::generated().unwrap();
  let target=create_secure(raw(&d.0.dir),"generated-junction-target",true,&d.0.sid).unwrap();
  let mut sentinel=File::from(create_secure(raw(&target),"sentinel.bin",false,&d.0.sid).unwrap());sentinel.write_all(b"outside-synthetic").unwrap();sentinel.sync_all().unwrap();drop(sentinel);drop(target);
  let target_path=d.0.path.join("generated-junction-target");let junction_id=Uuid::new_v4();let junction=d.0.path.join(name(junction_id,1).unwrap());
  // Generated local junction only; no elevation or real path.
  let res=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:TAC_TEST_JUNCTION -Target $env:TAC_TEST_TARGET | Out-Null"])
   .env("TAC_TEST_JUNCTION",&junction).env("TAC_TEST_TARGET",&target_path).creation_flags(0x08000000).output();
  match res{Ok(o)if o.status.success()=>{assert!(d.create_segment(junction_id,1,8).is_err());println!("actual generated reparse leaf refuses exclusive log creation, target unchanged");},
   Ok(o)=>{assert!(!junction.exists());println!("generated junction setup refused under held protection (exit {:?}); reparse create-on-existing NOT_TESTED",o.status.code())},
   Err(_)=>println!("generated junction setup unavailable, test NOT_TESTED")}
  assert_eq!(fs::read(target_path.join("sentinel.bin")).unwrap(),b"outside-synthetic");
  let id=Uuid::new_v4();let mut s=d.create_segment(id,1,8).unwrap();s.write_all(b"original").unwrap();s.finish().unwrap();
  let p=d.0.path.join(name(id,1).unwrap());std::thread::sleep(std::time::Duration::from_millis(25));
  match fs::OpenOptions::new().write(true).open(&p){
   Ok(mut writer)=>{writer.write_all(b"tampered").unwrap();writer.sync_all().unwrap();drop(writer);assert!(d.preview(id,1).is_err());assert!(d.read_generated_closed(id,1).is_err());println!("same-user generated closed file modified at same length; metadata revalidation refused");},
   Err(e)=>{assert_eq!(d.read_generated_closed(id,1).unwrap(),b"original");println!("generated closed same-user write refused ({:?}); stale metadata mutation NOT_TESTED",e.raw_os_error())}
  }
 }
}
#[cfg(test)]
#[test]
fn generated_application_root_create_reopen_and_session_collision(){
 let root=std::env::temp_dir().join(format!("tac-g03-known-hosts-probe-{}",Uuid::new_v4()));
 fs::create_dir(&root).unwrap();
 let id=Uuid::new_v4();
 {let p=ApplicationParent::generated_probe(&root).unwrap();let dir=p.session(id).unwrap();let mut s=dir.create_segment(id,1,32).unwrap();s.write_all(b"synthetic").unwrap();s.finish().unwrap();assert_eq!(dir.read_generated_closed(id,1).unwrap(),b"synthetic");}
 // Same generated root reopened through the same native directory path, no ACL rewrite.
 let p=ApplicationParent::generated_probe(&root).unwrap();
 assert!(matches!(p.session(id),Err(Fault::Collision)));
 let other=Uuid::new_v4();let dir=p.session(other).unwrap();let mut s=dir.create_segment(other,1,32).unwrap();s.write_all(b"separate").unwrap();s.finish().unwrap();assert_eq!(dir.read_generated_closed(other,1).unwrap(),b"separate");
 assert!(ApplicationParent::generated_probe(std::path::Path::new(r"C:\invalid-generated-root")).is_err());
 // Wrong expected normal path is rejected immediately after KnownFolder location resolution, no actual path opened.
 assert!(ApplicationParent::prepare(std::path::Path::new(r"C:\invalid-normal-root")).is_err());
}
#[cfg(test)]
#[test]
fn generated_existing_inherited_recording_root_refused_without_mutation(){
 let root=std::env::temp_dir().join(format!("tac-g03-known-hosts-probe-{}",Uuid::new_v4()));
 let unsafe_dir=root.join("tac-generated-app").join("ordinary-ssh-v014").join("secure-recordings-v1");
 fs::create_dir_all(&unsafe_dir).unwrap();
 fs::write(unsafe_dir.join("generated-sentinel.txt"),b"keep").unwrap();
 assert!(ApplicationParent::generated_probe(&root).is_err());
 assert_eq!(fs::read(unsafe_dir.join("generated-sentinel.txt")).unwrap(),b"keep");
}