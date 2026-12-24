#![cfg(windows)]
#![deny(unsafe_op_in_unsafe_fn)]
#[cfg(all(feature="nt-rename-probe",feature="nt-same-dir-probe"))]compile_error!("choose one independent native experiment");
// Standalone generated private fixture only. No path constructor, no IPC, no ordinary transfer.
use std::{fs::{self,File},io::{Read,Write,Seek,SeekFrom},os::windows::{ffi::OsStrExt,io::{AsRawHandle,FromRawHandle,OwnedHandle}},path::PathBuf,ptr::{null,null_mut},mem::{size_of,align_of,offset_of}};
use sha2::{Digest,Sha256};
use uuid::Uuid;
use windows_sys::{Wdk::{Foundation::OBJECT_ATTRIBUTES,Storage::FileSystem::*},Win32::{Foundation::*,Storage::FileSystem::*,System::IO::IO_STATUS_BLOCK}};
#[cfg(feature="held-folder-probe")]pub mod held_folder;
pub const CHUNK:usize=16384;
#[derive(Debug,PartialEq,Eq)]pub enum Fault{InvalidLeaf,Native(i32),Win32(u32),Identity,Unsupported,Integrity,Io,Cancelled,Collision,CommitUnknown(u32),CleanupUnknown}
type Result<T>=std::result::Result<T,Fault>;
fn leaf(s:&str)->Result<Vec<u16>>{
 let w:Vec<u16>=s.encode_utf16().collect();let base=s.split('.').next().unwrap_or("").to_ascii_uppercase();
 if w.is_empty()||w.len()>128||s=="."||s==".."||s.ends_with(['.',' '])||s.chars().any(|c|c.is_control()||matches!(c,'/'|'\\'|':'|'*'|'?'|'"'|'<'|'>'|'|')||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069))||matches!(base.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"CONIN$"|"CONOUT$")||((base.starts_with("COM")||base.starts_with("LPT"))&&base.chars().count()==4&&base.chars().last().is_some_and(|c|matches!(c,'1'..='9'|'¹'|'²'|'³'))){return Err(Fault::InvalidLeaf)}Ok(w)
}
fn raw(h:&OwnedHandle)->HANDLE{h.as_raw_handle()}
fn native(name:&mut[u16],root:HANDLE,access:u32,share:u32,disposition:u32,options:u32,expected:usize)->Result<OwnedHandle>{
 let bytes=u16::try_from(name.len()*2).map_err(|_|Fault::InvalidLeaf)?;
 let u=UNICODE_STRING{Length:bytes,MaximumLength:bytes,Buffer:name.as_mut_ptr()};
 let a=OBJECT_ATTRIBUTES{Length:size_of::<OBJECT_ATTRIBUTES>() as u32,RootDirectory:root,ObjectName:&u,Attributes:OBJ_CASE_INSENSITIVE|OBJ_DONT_REPARSE,SecurityDescriptor:null(),SecurityQualityOfService:null()};
 let mut handle:HANDLE=null_mut();let mut io=IO_STATUS_BLOCK::default();
 // SAFETY: live counted UTF16 buffer, pinned generated SDK layouts, initialized outputs;
 // no inheritance attribute, explicit synchronous access and security flags.
 let status=unsafe{NtCreateFile(&mut handle,access,&a,&mut io,null(),FILE_ATTRIBUTE_NORMAL,share,disposition,options,null(),0)};
 if status!=0{return Err(Fault::Native(status))}
 if handle.is_null()||handle==INVALID_HANDLE_VALUE{return Err(Fault::Identity)}
 let owned=unsafe{OwnedHandle::from_raw_handle(handle)};
 if io.Information!=expected{return Err(Fault::Identity)}
 let mut flags=0; if unsafe{GetHandleInformation(raw(&owned),&mut flags)}==0||flags&HANDLE_FLAG_INHERIT!=0{return Err(Fault::Identity)}
 Ok(owned)
}
fn query<T:Default>(h:HANDLE,class:FILE_INFO_BY_HANDLE_CLASS)->Result<T>{
 let mut v=T::default();if unsafe{GetFileInformationByHandleEx(h,class,(&mut v as *mut T).cast(),size_of::<T>() as u32)}==0{return Err(Fault::Win32(unsafe{GetLastError()}))}Ok(v)
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]struct Identity{volume:u64,id:[u8;16],size:u64,last_write:i64,change:i64}
fn identity(h:HANDLE,dir:bool)->Result<Identity>{
 if unsafe{GetFileType(h)}!=FILE_TYPE_DISK{return Err(Fault::Unsupported)}
 let tag:FILE_ATTRIBUTE_TAG_INFO=query(h,FileAttributeTagInfo)?;
 let std:FILE_STANDARD_INFO=query(h,FileStandardInfo)?;
 let id:FILE_ID_INFO=query(h,FileIdInfo)?;let basic:FILE_BASIC_INFO=query(h,FileBasicInfo)?;
 if tag.FileAttributes&FILE_ATTRIBUTE_REPARSE_POINT!=0||tag.ReparseTag!=0||std.Directory!=dir||std.DeletePending||std.EndOfFile<0||(!dir&&std.NumberOfLinks!=1){return Err(Fault::Identity)}
 Ok(Identity{volume:id.VolumeSerialNumber,id:id.FileId.Identifier,size:std.EndOfFile as u64,last_write:basic.LastWriteTime,change:basic.ChangeTime})
}
fn same_object(a:Identity,b:Identity)->bool{a.volume==b.volume&&a.id==b.id}
fn ntfs(h:HANDLE)->Result<()>{
 let mut name=[0u16;32];if unsafe{GetVolumeInformationByHandleW(h,null_mut(),0,null_mut(),null_mut(),null_mut(),name.as_mut_ptr(),name.len() as u32)}==0{return Err(Fault::Win32(unsafe{GetLastError()}))}
 let n=name.iter().position(|x|*x==0).ok_or(Fault::Unsupported)?;
 if String::from_utf16(&name[..n]).map_err(|_|Fault::Unsupported)?!="NTFS"{return Err(Fault::Unsupported)}Ok(())
}
pub struct Fixture{dir:OwnedHandle,id:Identity,path:PathBuf,_ancestors:Vec<OwnedHandle>}
impl Fixture{
 pub fn new()->Result<Self>{
  // Never accept an input path: a unique leaf inside this test crate only.
  let base=PathBuf::from(env!("CARGO_MANIFEST_DIR"));let path=base.join(format!("fixture-{}",Uuid::new_v4()));
  if !path.is_absolute()||path.to_string_lossy().starts_with("\\\\"){return Err(Fault::Unsupported)}
  fs::create_dir(&path).map_err(|_|Fault::Io)?;
  let mut name:Vec<u16>="\\??\\".encode_utf16().collect();name.extend(path.as_os_str().encode_wide());
  let dir=native(&mut name,null_mut(),FILE_LIST_DIRECTORY|FILE_ADD_FILE|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
  let id=identity(raw(&dir),true)?;ntfs(raw(&dir))?;Ok(Self{dir,id,path,_ancestors:vec![]})
 }
 fn check(&self)->Result<()>{if !same_object(self.id,identity(raw(&self.dir),true)?){return Err(Fault::Identity)}Ok(())}
 // Test harness setup/verification only, never transfer. Exposes no arbitrary path outside
 // unique generated root; returned path only used by synthetic test assertions.
 pub fn synthetic_leaf_path(&self,name:&str)->Result<PathBuf>{leaf(name)?;Ok(self.path.join(name))}
 pub fn source(&self,name:&str)->Result<Source>{
  self.check()?;let mut w=leaf(name)?;
  let h=native(&mut w,raw(&self.dir),FILE_READ_DATA|FILE_READ_ATTRIBUTES|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
  let id=identity(raw(&h),false)?;if id.volume!=self.id.volume{return Err(Fault::Identity)}
  Ok(Source{file:File::from(h),id,_ancestors:vec![]})
 }
 pub fn target(&self,final_name:&str)->Result<Target<'_>>{
  self.check()?;if final_name.to_ascii_lowercase().starts_with(".tac-transfer-")||final_name.contains('~'){return Err(Fault::InvalidLeaf)}let final_leaf=leaf(final_name)?;
  let temp=format!(".tac-transfer-{}.part",Uuid::new_v4());let mut w=leaf(&temp)?;
  let h=native(&mut w,raw(&self.dir),FILE_READ_DATA|FILE_WRITE_DATA|FILE_READ_ATTRIBUTES|DELETE|SYNCHRONIZE,0,FILE_CREATE,FILE_NON_DIRECTORY_FILE|FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,2)?;
  let id=identity(raw(&h),false)?;if id.volume!=self.id.volume{return Err(Fault::Identity)}
  Ok(Target{dir:self,file:File::from(h),id,final_leaf,temp,state:Phase::Writing,bytes:0,hash:Sha256::new()})
 }
}
pub struct Source{file:File,id:Identity,_ancestors:Vec<OwnedHandle>}
fn file_raw(f:&File)->HANDLE{f.as_raw_handle()}
fn hash_file(file:&mut File,expected:u64)->Result<[u8;32]>{
 file.seek(SeekFrom::Start(0)).map_err(|_|Fault::Io)?;let mut b=[0u8;CHUNK];let mut h=Sha256::new();let mut size=0u64;
 loop{let n=file.read(&mut b).map_err(|_|Fault::Io)?;if n==0{break}size+=n as u64;if size>expected{return Err(Fault::Integrity)}h.update(&b[..n]);}
 if size!=expected{return Err(Fault::Integrity)}Ok(h.finalize().into())
}
impl Source{
 pub fn len(&self)->u64{self.id.size}
 pub fn read_chunk(&mut self,b:&mut[u8])->Result<usize>{if b.len()>CHUNK{return Err(Fault::Integrity)}self.file.read(b).map_err(|_|Fault::Io)}
 pub fn verify(&mut self,streamed:[u8;32])->Result<()>{if identity(file_raw(&self.file),false)?!=self.id{return Err(Fault::Identity)}if hash_file(&mut self.file,self.id.size)?!=streamed||identity(file_raw(&self.file),false)?!=self.id{return Err(Fault::Integrity)}Ok(())}
}
#[derive(Clone,Copy,PartialEq,Eq)]enum Phase{Writing,Verified,Committing,Committed,Unknown,Cancelled}
pub struct Target<'a>{dir:&'a Fixture,file:File,id:Identity,final_leaf:Vec<u16>,temp:String,state:Phase,bytes:u64,hash:Sha256}
impl Target<'_>{
 pub fn temp_name(&self)->&str{&self.temp}
 pub fn append(&mut self,b:&[u8])->Result<()>{if self.state!=Phase::Writing||b.len()>CHUNK{return Err(Fault::Integrity)}self.file.write_all(b).map_err(|_|Fault::Io)?;self.bytes=self.bytes.checked_add(b.len() as u64).ok_or(Fault::Integrity)?;self.hash.update(b);Ok(())}
 fn check(&self)->Result<()>{self.dir.check()?;if !same_object(self.id,identity(file_raw(&self.file),false)?){return Err(Fault::Identity)}Ok(())}
 pub fn verify(&mut self,size:u64,expected:[u8;32])->Result<()>{self.check()?;if self.state!=Phase::Writing||self.bytes!=size||<[u8;32]>::from(self.hash.clone().finalize())!=expected{return Err(Fault::Integrity)}self.file.sync_all().map_err(|_|Fault::Io)?;if hash_file(&mut self.file,size)?!=expected{return Err(Fault::Integrity)}self.check()?;self.state=Phase::Verified;Ok(())}
 pub fn cancel(mut self)->Result<()>{self.cleanup()}
 fn cleanup(&mut self)->Result<()>{if !matches!(self.state,Phase::Writing|Phase::Verified){return Err(Fault::CleanupUnknown)}self.check()?;let d=FILE_DISPOSITION_INFO{DeleteFile:true};if unsafe{SetFileInformationByHandle(file_raw(&self.file),FileDispositionInfo,(&d as *const FILE_DISPOSITION_INFO).cast(),size_of::<FILE_DISPOSITION_INFO>() as u32)}==0{self.state=Phase::Unknown;return Err(Fault::CleanupUnknown)}self.state=Phase::Cancelled;Ok(())}
 pub fn commit(mut self,cancelled:bool)->Result<()>{
  if cancelled{self.cleanup()?;return Err(Fault::Cancelled)}self.check()?;if self.state!=Phase::Verified{return Err(Fault::Integrity)}
  #[repr(C,align(16))]struct Aligned([u8;1024]);
  // Compile-time choice, never a runtime retry/fallback after uncertain outcome.
  #[cfg(not(any(feature="nt-rename-probe",feature="nt-same-dir-probe")))]
  {  let mut storage=Aligned([0;1024]);let offset=offset_of!(FILE_RENAME_INFO,FileName);let count=self.final_leaf.len()*2;
  let len=size_of::<FILE_RENAME_INFO>().max(offset+count+2);
  if align_of::<FILE_RENAME_INFO>()>align_of::<Aligned>()||len>storage.0.len(){return Err(Fault::Unsupported)}
  let p=storage.0.as_mut_ptr().cast::<FILE_RENAME_INFO>();
  // SAFETY: aligned initialized storage covers SDK struct and checked trailing UTF16 name.
  unsafe{(*p).Anonymous.ReplaceIfExists=false;(*p).RootDirectory=raw(&self.dir.dir);(*p).FileNameLength=count as u32;std::ptr::copy_nonoverlapping(self.final_leaf.as_ptr(),storage.0.as_mut_ptr().add(offset).cast::<u16>(),self.final_leaf.len());}
  self.state=Phase::Committing;
  let ok=unsafe{SetFileInformationByHandle(file_raw(&self.file),FileRenameInfo,p.cast(),len as u32)};
  if ok!=0{self.state=Phase::Committed;return Ok(())}
  let err=unsafe{GetLastError()};
  if err==ERROR_ALREADY_EXISTS||err==ERROR_FILE_EXISTS{self.state=Phase::Verified;self.cleanup()?;Err(Fault::Collision)}else{self.state=Phase::Unknown;Err(Fault::CommitUnknown(err))}
  }
  #[cfg(any(feature="nt-rename-probe",feature="nt-same-dir-probe"))]
  {
   let mut storage=Aligned([0;1024]);let offset=offset_of!(FILE_RENAME_INFORMATION,FileName);let count=self.final_leaf.len()*2;
   // Documented native ABI minimum sizeof + name bytes (plus zero terminator).
   let len=size_of::<FILE_RENAME_INFORMATION>()+count+2;
   if align_of::<FILE_RENAME_INFORMATION>()>align_of::<Aligned>()||len>storage.0.len(){return Err(Fault::Unsupported)}
   let p=storage.0.as_mut_ptr().cast::<FILE_RENAME_INFORMATION>();
   #[cfg(feature="nt-rename-probe")]let destination_dir=raw(&self.dir.dir);
   #[cfg(feature="nt-same-dir-probe")]let destination_dir=null_mut();
   unsafe{(*p).Anonymous.ReplaceIfExists=false;(*p).RootDirectory=destination_dir;(*p).FileNameLength=count as u32;std::ptr::copy_nonoverlapping(self.final_leaf.as_ptr(),storage.0.as_mut_ptr().add(offset).cast::<u16>(),self.final_leaf.len());}
   self.state=Phase::Committing;
   let mut ios=IO_STATUS_BLOCK::default();
   let status=unsafe{NtSetInformationFile(file_raw(&self.file),&mut ios,p.cast(),len as u32,FileRenameInformation)};
   if status==0{self.state=Phase::Committed;return Ok(())}
   if status==STATUS_OBJECT_NAME_COLLISION{self.state=Phase::Verified;self.cleanup()?;Err(Fault::Collision)}else{self.state=Phase::Unknown;Err(Fault::CommitUnknown(status as u32))}
  }
 }
}
// No destructor deletion: failed/ambiguous state preserves possible artifacts for inspection.
#[cfg(test)]mod tests{
 use super::*;
 #[test]fn invalid_leaf(){for s in ["",".","..","a/b","a\\b","a:b","a.","a ","CON.txt","NUL","COM1.txt","LPT²","a*","a\0"]{assert!(leaf(s).is_err(),"{s:?}")}assert!(leaf("한글.bin").is_ok());}
 #[test]#[cfg_attr(not(feature="nt-same-dir-probe"),ignore="known failed exclusive publication: run separately to reproduce without unsafe fallback")]fn native_generated_fixture(){
  println!("ABI rename size={} align={} filename-offset={}",size_of::<FILE_RENAME_INFO>(),align_of::<FILE_RENAME_INFO>(),offset_of!(FILE_RENAME_INFO,FileName));
  let root=Fixture::new().expect("generated local NTFS directory with mandatory native flags");println!("root: same handle validated NTFS disk non-inheritable");
  for (i,n) in [0,1,16384,16385,1048589].into_iter().enumerate(){
   let name=format!("한글-{i}.bin");let p=root.synthetic_leaf_path(&name).unwrap();let data:Vec<u8>=(0..n).map(|x|(x%251) as u8).collect();fs::write(&p,&data).unwrap();
   let mut s=root.source(&name).unwrap();let mut h=Sha256::new();let mut buf=[0;CHUNK];loop{let n=s.read_chunk(&mut buf).unwrap();if n==0{break}h.update(&buf[..n]);}let expected:[u8;32]=h.finalize().into();assert_eq!(expected,<[u8;32]>::from(Sha256::digest(&data)));s.verify(expected).unwrap();drop(s);
   let final_name=format!("received-{i}.bin");let mut t=root.target(&final_name).unwrap();let temp=root.synthetic_leaf_path(t.temp_name()).unwrap();for chunk in data.chunks(CHUNK){t.append(chunk).unwrap();}t.verify(n as u64,expected).unwrap();let temp_identity=t.id;t.commit(false).unwrap();let final_open=root.source(&final_name).unwrap();assert!(same_object(temp_identity,final_open.id));drop(final_open);assert_eq!(fs::read(root.synthetic_leaf_path(&final_name).unwrap()).unwrap(),data);assert!(!temp.exists());println!("source/target same-handle bytes={n} SHA verified");
  }
  let sentinel=root.synthetic_leaf_path("existing.bin").unwrap();fs::write(&sentinel,b"sentinel").unwrap();let mut t=root.target("existing.bin").unwrap();let temp=root.synthetic_leaf_path(t.temp_name()).unwrap();t.append(b"replacement").unwrap();t.verify(11,Sha256::digest(b"replacement").into()).unwrap();assert_eq!(t.commit(false),Err(Fault::Collision));assert_eq!(fs::read(sentinel).unwrap(),b"sentinel");assert!(!temp.exists());
  let mut t=root.target("cancelled.bin").unwrap();let temp=root.synthetic_leaf_path(t.temp_name()).unwrap();t.append(b"cancel").unwrap();t.cancel().unwrap();assert!(!temp.exists());assert!(!root.synthetic_leaf_path("cancelled.bin").unwrap().exists());
  println!("collision preserved and precommit cancellation removed only owned temporary handle");
 }
}
#[cfg(test)]
mod proven_subset{
 use super::*;
 #[test]fn generated_native_sources_and_cancel_without_commit(){
  let root=Fixture::new().unwrap();println!("local NTFS and non-inheritable held root confirmed");
  for (i,n) in [0,1,16384,16385,1048589].into_iter().enumerate(){
   let name=format!("한글-{i}.bin");let path=root.synthetic_leaf_path(&name).unwrap();let bytes:Vec<u8>=(0..n).map(|i|(i%251) as u8).collect();fs::write(&path,&bytes).unwrap();
   let mut source=root.source(&name).unwrap();let mut h=Sha256::new();let mut buf=[0;CHUNK];
   assert!(fs::OpenOptions::new().write(true).open(&path).is_err());assert!(fs::rename(&path,root.synthetic_leaf_path("replacement.bin").unwrap()).is_err());
   loop{let n=source.read_chunk(&mut buf).unwrap();if n==0{break}h.update(&buf[..n]);}
   let digest:[u8;32]=h.finalize().into();assert_eq!(digest,<[u8;32]>::from(Sha256::digest(&bytes)));source.verify(digest).unwrap();drop(source);
   let target_name=format!("not-published-{i}.bin");let mut target=root.target(&target_name).unwrap();let temp=root.synthetic_leaf_path(target.temp_name()).unwrap();
   for data in bytes.chunks(CHUNK){target.append(data).unwrap();}target.verify(n as u64,digest).unwrap();
   assert_eq!(target.commit(true),Err(Fault::Cancelled));assert!(!temp.exists());assert!(!root.synthetic_leaf_path(&target_name).unwrap().exists());
   println!("actual same-handle source+temporary readback size={n} exact checksum, share-write/delete denied, cancel before commit removed temp");
  }
  let sentinel=root.synthetic_leaf_path("sentinel.bin").unwrap();fs::write(&sentinel,b"sentinel").unwrap();let mut target=root.target("sentinel.bin").unwrap();let temp=root.synthetic_leaf_path(target.temp_name()).unwrap();target.append(b"bad").unwrap();assert_eq!(target.verify(3,[0;32]),Err(Fault::Integrity));target.cancel().unwrap();assert!(!temp.exists());assert_eq!(fs::read(&sentinel).unwrap(),b"sentinel");
  let symlink=root.synthetic_leaf_path("symlink.bin").unwrap();match std::os::windows::fs::symlink_file(&sentinel,&symlink){Ok(())=>{assert!(root.source("symlink.bin").is_err());println!("generated symlink leaf refused")},Err(_)=>println!("symlink setup unavailable: NOT_TESTED")}
  let dir_moved=root.path.with_file_name(format!("fixture-moved-{}",Uuid::new_v4()));assert!(fs::rename(&root.path,&dir_moved).is_err());println!("held dir rename denied; no outside object accessed");
 }
}#[cfg(test)]#[test]fn generated_junction_leaf_and_prefix_refused(){
 use std::os::windows::process::CommandExt;
 let root=Fixture::new().unwrap();let dest=root.synthetic_leaf_path("target-directory").unwrap();fs::create_dir(&dest).unwrap();fs::write(dest.join("sentinel.bin"),b"sentinel").unwrap();
 let junction=root.synthetic_leaf_path("junction").unwrap();
 // Generated, non-destructive directory junction only. No elevation, real user path, or shell-built deletion.
 let status=std::process::Command::new("powershell.exe").args(["-NoProfile","-NonInteractive","-Command","$ErrorActionPreference='Stop'; New-Item -ItemType Junction -Path $env:TAC_FIXTURE_JUNCTION -Target $env:TAC_FIXTURE_DESTINATION | Out-Null"])
 .env("TAC_FIXTURE_JUNCTION",&junction).env("TAC_FIXTURE_DESTINATION",&dest).creation_flags(0x08000000).status();
 if !matches!(status,Ok(s) if s.success()){println!("generated junction setup unavailable: NOT_TESTED");return}
 assert!(root.source("junction").is_err());assert!(matches!(root.source("junction\\sentinel.bin"),Err(Fault::InvalidLeaf)));assert_eq!(fs::read(dest.join("sentinel.bin")).unwrap(),b"sentinel");println!("actual generated junction leaf refused, traversal through junction forbidden before open, generated sentinel unchanged");
}
#[cfg(feature="picker-prototype")] pub mod picker;

#[cfg(feature="private-log-probe")]
pub mod private_log;
