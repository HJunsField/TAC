
/* v0.22 prototype — no application dialog invocation or renderer path API. */
use super::*;
use windows_sys::Win32::Storage::FileSystem::{GetDriveTypeW,GetFinalPathNameByHandleW,VOLUME_NAME_GUID,FILE_NAME_NORMALIZED};
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum PickKind{File,Directory}
pub enum Picked{File(Source),Directory(Fixture)}

fn split(path:&str)->Result<(String,Vec<&str>)>{
    let b=path.as_bytes();
    if path.encode_utf16().count()>1024||b.len()<4||!b[0].is_ascii_alphabetic()||b[1]!=b':'||b[2]!=b'\\'||path.contains('/') {return Err(Fault::InvalidLeaf)}
    let drive=format!("{}:\\",(b[0] as char).to_ascii_uppercase());
    let parts:Vec<_>=path[3..].split('\\').collect();
    if parts.len()>32||parts.is_empty(){return Err(Fault::InvalidLeaf)}
    for part in &parts{leaf(part)?;if part.contains('~'){return Err(Fault::InvalidLeaf)}}
    Ok((drive,parts))
}
fn volume_root(h:&OwnedHandle)->Result<()>{
    let mut buf=[0u16;128];
    let n=unsafe{GetFinalPathNameByHandleW(raw(h),buf.as_mut_ptr(),buf.len() as u32,VOLUME_NAME_GUID|FILE_NAME_NORMALIZED)};
    if n==0||n as usize>=buf.len(){return Err(Fault::Unsupported)}
    let name=String::from_utf16(&buf[..n as usize]).map_err(|_|Fault::Unsupported)?;
    let prefix=r"\\?\Volume{";
    if !name.starts_with(prefix)||!name.ends_with("}\\"){return Err(Fault::Unsupported)}
    let guid=&name[prefix.len()..name.len()-2];
    if Uuid::parse_str(guid).is_err(){return Err(Fault::Unsupported)}
    Ok(())
}
// Internal only. A future OS callback must supply the path directly, and user
// must confirm actual acquired capability before transfer. No path IPC.
fn acquire(path:&str,kind:PickKind)->Result<Picked>{acquire_with_extra(path,kind,0)}
fn acquire_with_extra(path:&str,kind:PickKind,extra_dir_access:u32)->Result<Picked>{
    let (drive,parts)=split(path)?;
    let drive_z:Vec<u16>=drive.encode_utf16().chain(std::iter::once(0)).collect();
    // DRIVE_FIXED=3; reject network, removable, CD, RAM disk and unknown.
    if unsafe{GetDriveTypeW(drive_z.as_ptr())}!=3{return Err(Fault::Unsupported)}
    let mut native_root:Vec<u16>=format!("\\??\\{drive}").encode_utf16().collect();
    let root=native(&mut native_root,null_mut(),FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
    volume_root(&root)?;ntfs(raw(&root))?;let volume=identity(raw(&root),true)?.volume;
    let mut ancestors=vec![root];
    for (index,component) in parts.iter().enumerate(){
        let last=index+1==parts.len();
        let dir=!last||kind==PickKind::Directory;
        let access=if last&&dir{FILE_LIST_DIRECTORY|FILE_ADD_FILE|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE|extra_dir_access}
            else if dir{FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE}else{FILE_READ_DATA|FILE_READ_ATTRIBUTES|SYNCHRONIZE};
        let mut w=leaf(component)?;
        let options=FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT|if dir{0}else{FILE_NON_DIRECTORY_FILE};
        let h=native(&mut w,raw(ancestors.last().ok_or(Fault::Identity)?),access,FILE_SHARE_READ,FILE_OPEN,options,1)?;
        let id=identity(raw(&h),dir)?;
        if id.volume!=volume{return Err(Fault::Identity)}
        if !last{ancestors.push(h);continue}
        if dir{return Ok(Picked::Directory(Fixture{dir:h,id,path:PathBuf::from(path),_ancestors:ancestors}))}
        return Ok(Picked::File(Source{file:File::from(h),id,_ancestors:ancestors}))
    }
    Err(Fault::InvalidLeaf)
}
fn accept_dialog_result(result:Option<String>,kind:PickKind)->Result<Option<Picked>>{
    result.map(|p|acquire(&p,kind)).transpose()
}
/// Generated-only callback harness. Native path never comes from renderer or caller.
pub fn generated_directory()->Result<Fixture>{
    let path=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("fixture-{}",Uuid::new_v4()));
    fs::create_dir(&path).map_err(|_|Fault::Io)?;
    match accept_dialog_result(Some(path.to_str().ok_or(Fault::InvalidLeaf)?.to_owned()),PickKind::Directory)?{Some(Picked::Directory(d))=>Ok(d),_=>Err(Fault::Identity)}
}

// Compiled native dialog prototype, deliberately not invoked from product or tests.
// A real caller must run on correct STA and pass trusted native main-window HWND;
// actual UI cancellation and selection-to-acquisition identity gap remain untested.
pub fn choose(owner:windows::Win32::Foundation::HWND,kind:PickKind)->Result<Option<Picked>>{
    use windows::Win32::{System::Com::*,UI::{Shell::*,WindowsAndMessaging::{IsWindow,GetWindowThreadProcessId}}};
    let mut pid=0u32;
    if owner.0.is_null()||!unsafe{IsWindow(Some(owner))}.as_bool()||unsafe{GetWindowThreadProcessId(owner,Some(&mut pid))}==0||pid!=std::process::id(){return Err(Fault::Identity)}
    let hr=unsafe{CoInitializeEx(None,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE)};
    if hr.is_err(){return Err(Fault::Unsupported)}
    struct Com;
    impl Drop for Com{fn drop(&mut self){unsafe{CoUninitialize()}}}
    let _com=Com;
    let result=(||->windows::core::Result<Option<String>>{
        let dialog:IFileOpenDialog=unsafe{CoCreateInstance(&FileOpenDialog,None,CLSCTX_INPROC_SERVER)}?;
        let flags=FOS_FORCEFILESYSTEM|FOS_PATHMUSTEXIST|FOS_NOCHANGEDIR|FOS_DONTADDTORECENT|FOS_NODEREFERENCELINKS|
            if kind==PickKind::Directory{FOS_PICKFOLDERS}else{FOS_FILEMUSTEXIST};
        unsafe{dialog.SetOptions(flags)}?;
        match unsafe{dialog.Show(Some(owner))}{
            Ok(())=>{},
            Err(e) if e.code().0==0x800704c7u32 as i32=>return Ok(None),
            Err(e)=>return Err(e)
        }
        let item=unsafe{dialog.GetResult()}?;
        let p=unsafe{item.GetDisplayName(SIGDN_FILESYSPATH)}?;
        let path=unsafe{p.to_string()};
        unsafe{CoTaskMemFree(Some(p.0.cast()))};
        // Convert only after successful native dialog; no arbitrary input path.
        let path=path.map_err(|_|windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32)))?;
        Ok(Some(path))
    })().map_err(|_|Fault::Unsupported)?;
    accept_dialog_result(result,kind)
}

#[cfg(test)]
mod tests{
    use super::*;
    fn generated_path()->PathBuf{
        let p=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("picker-test-{}",Uuid::new_v4()));
        fs::create_dir(&p).unwrap();p
    }
    #[test]fn synthetic_cancel_and_invalid_owner_no_dialog(){
        assert!(accept_dialog_result(None,PickKind::Directory).unwrap().is_none());
        assert!(accept_dialog_result(None,PickKind::File).unwrap().is_none());
        assert!(matches!(choose(windows::Win32::Foundation::HWND(null_mut()),PickKind::Directory),Err(Fault::Identity)));
        println!("synthetic cancelled callback grants no capability; invalid native HWND refused before actual dialog");
    }
    #[test]fn syntax_rejects_devices_and_paths(){
        for p in [r"\\server\share\x",r"\\?\C:\x",r"\\.\C:\x",r"C:relative",r"C:\",r"C:\a\..\b",r"C:\a:ads",r"C:\a\CON.txt",r"C:\a\name.",r"C:\a\FOO~1",r"C:\a\\b",r"C:/a/b"]{assert!(split(p).is_err(),"{p}")}
        assert!(split(r"C:\생성\자료.bin").is_ok());
    }
    #[test]fn actual_generated_callback_file_directory_and_no_replace(){
        let base=generated_path();let child=base.join("child");fs::create_dir(&child).unwrap();
        let file=child.join("자료.bin");let bytes:Vec<u8>=(0..16385).map(|x|(x%251) as u8).collect();fs::write(&file,&bytes).unwrap();
        let hash:[u8;32]=Sha256::digest(&bytes).into();
        let Some(Picked::File(mut s))=accept_dialog_result(Some(file.to_str().unwrap().into()),PickKind::File).unwrap()else{panic!("file expected")};
        assert_eq!(s.len(),16385);let mut data=[0u8;CHUNK];assert_eq!(s.read_chunk(&mut data).unwrap(),CHUNK);s.verify(hash).unwrap();
        assert!(fs::OpenOptions::new().write(true).open(&file).is_err());assert!(fs::rename(&child,base.join("moved")).is_err());drop(s);
        let Some(Picked::Directory(d))=accept_dialog_result(Some(child.to_str().unwrap().into()),PickKind::Directory).unwrap()else{panic!("dir expected")};
        assert!(fs::rename(&child,base.join("moved")).is_err());let mut t=d.target("received.bin").unwrap();
        for chunk in bytes.chunks(CHUNK){t.append(chunk).unwrap()}t.verify(bytes.len() as u64,hash).unwrap();t.commit(false).unwrap();
        assert_eq!(fs::read(d.synthetic_leaf_path("received.bin").unwrap()).unwrap(),bytes);
        assert!(acquire(file.to_str().unwrap(),PickKind::Directory).is_err());assert!(acquire(child.to_str().unwrap(),PickKind::File).is_err());
        drop(d);
        println!("generated callback held ancestor and file/dir identity, same-handle read/hash, exclusive publish, wrong type/writer/rename denied");
    }
    #[test]fn actual_generated_junction_and_hardlink_refused(){
        let base=generated_path();let inside=base.join("inside");let outside=base.join("outside");fs::create_dir(&inside).unwrap();fs::create_dir(&outside).unwrap();
        let original=outside.join("sentinel.bin");fs::write(&original,b"sentinel").unwrap();
        let hard=inside.join("hard.bin");fs::hard_link(&original,&hard).unwrap();
        assert!(acquire(hard.to_str().unwrap(),PickKind::File).is_err());
        let link=inside.join("junction");
        // Use shell built-in only to create the specific generated junction, no deletion/moving.
        let result=std::process::Command::new("cmd.exe").args(["/d","/c","mklink","/J",link.to_str().unwrap(),outside.to_str().unwrap()]).output().unwrap();
        assert!(result.status.success(),"generated junction fixture setup failed");
        assert!(acquire(link.to_str().unwrap(),PickKind::Directory).is_err());
        assert!(acquire(link.join("sentinel.bin").to_str().unwrap(),PickKind::File).is_err());
        assert_eq!(fs::read(original).unwrap(),b"sentinel");
        println!("actual generated hardlink and junction leaf/ancestor refusal, sentinel unchanged");
    }
}

#[cfg(feature="private-log-probe")]
pub(super) fn private_log_parent()->Result<Fixture>{
    // Fixed compile-time crate root only, no path from renderer or caller.
    let path=env!("CARGO_MANIFEST_DIR");
    match acquire_with_extra(path,PickKind::Directory,FILE_ADD_SUBDIRECTORY)?{Picked::Directory(dir)=>Ok(dir),_=>Err(Fault::Identity)}
}
/// A generated-only dialog may select exactly the already-held fixture folder.
/// The Shell path is compared before any acquisition/open: a real user path is
/// never followed, enumerated by this adapter, or handed to the transfer actor.
fn exact_generated_choice(root:&Fixture,choice:Option<&str>)->Result<bool>{
    let Some(choice)=choice else{return Ok(false)};
    let expected=root.path.to_str().ok_or(Fault::InvalidLeaf)?;
    if !root.path.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.starts_with("fixture-")&&Uuid::parse_str(&v[8..]).is_ok())||choice!=expected{return Err(Fault::Identity)}
    root.check()?;ntfs(raw(&root.dir))?;Ok(true)
}
pub fn generated_leaf(root:&Fixture)->Result<String>{root.check()?;let name=root.path.file_name().and_then(|v|v.to_str()).ok_or(Fault::InvalidLeaf)?;if !name.starts_with("fixture-")||Uuid::parse_str(&name[8..]).is_err(){return Err(Fault::Identity)}Ok(name.into())}
/// Review fingerprint is salted by the one-use native review token. No raw volume ID or path.
pub fn generated_identity(root:&Fixture,salt:Uuid)->Result<String>{root.check()?;ntfs(raw(&root.dir))?;let mut h=Sha256::new();h.update(salt.as_bytes());h.update(root.id.volume.to_le_bytes());h.update(root.id.id);Ok(h.finalize().iter().map(|b|format!("{b:02x}")).collect())}
/// Only the compile-gated test harness calls this synthetic result, never a renderer path.
pub fn synthetic_generated_choice(root:&Fixture)->Result<bool>{exact_generated_choice(root,root.path.to_str())}
/// Real native dialog prototype for the generated held root only. Caller must be
/// on native UI STA. No actual invocation in automated tests. Any off-root result
/// is rejected before acquisition; this is not a generic picker.
pub fn choose_generated(owner:windows::Win32::Foundation::HWND,root:&Fixture)->Result<bool>{
    use windows::{core::PCWSTR,Win32::{System::Com::*,UI::{Shell::*,WindowsAndMessaging::{IsWindow,GetWindowThreadProcessId}}}};
    root.check()?;generated_leaf(root)?;
    let mut pid=0u32;if owner.0.is_null()||!unsafe{IsWindow(Some(owner))}.as_bool()||unsafe{GetWindowThreadProcessId(owner,Some(&mut pid))}==0||pid!=std::process::id(){return Err(Fault::Identity)}
    let hr=unsafe{CoInitializeEx(None,COINIT_APARTMENTTHREADED|COINIT_DISABLE_OLE1DDE)};if hr.is_err(){return Err(Fault::Unsupported)}
    struct Com;impl Drop for Com{fn drop(&mut self){unsafe{CoUninitialize()}}}let _com=Com;
    let path=root.path.to_str().ok_or(Fault::InvalidLeaf)?;let wide:Vec<u16>=path.encode_utf16().chain(std::iter::once(0)).collect();
    let result=(||->windows::core::Result<Option<String>>{
        let dialog:IFileOpenDialog=unsafe{CoCreateInstance(&FileOpenDialog,None,CLSCTX_INPROC_SERVER)}?;
        let flags=FOS_FORCEFILESYSTEM|FOS_PATHMUSTEXIST|FOS_NOCHANGEDIR|FOS_DONTADDTORECENT|FOS_NODEREFERENCELINKS|FOS_PICKFOLDERS;
        unsafe{dialog.SetOptions(flags)}?;
        let item:IShellItem=unsafe{SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()),None::<&IBindCtx>)}?;
        // Explicit generated-only test: do not show an unrelated MRU folder first.
        unsafe{dialog.SetFolder(&item)}?;
        match unsafe{dialog.Show(Some(owner))}{Ok(())=>{},Err(e) if e.code().0==0x800704c7u32 as i32=>return Ok(None),Err(e)=>return Err(e)}
        let item=unsafe{dialog.GetResult()}?;let p=unsafe{item.GetDisplayName(SIGDN_FILESYSPATH)}?;
        let choice=unsafe{p.to_string()};unsafe{CoTaskMemFree(Some(p.0.cast()))};
        Ok(Some(choice.map_err(|_|windows::core::Error::from_hresult(windows::core::HRESULT(0x80070057u32 as i32)))?))
    })().map_err(|_|Fault::Unsupported)?;
    exact_generated_choice(root,result.as_deref())
}
#[cfg(test)]mod exact_picker_tests{use super::*;#[test]fn exact_generated_choice_checks_same_held_identity(){let root=generated_directory().unwrap();let salt=Uuid::new_v4();let proof=generated_identity(&root,salt).unwrap();assert_eq!(proof,generated_identity(&root,salt).unwrap());assert_ne!(proof,generated_identity(&root,Uuid::new_v4()).unwrap());assert!(generated_leaf(&root).unwrap().starts_with("fixture-"));assert!(!exact_generated_choice(&root,None).unwrap());assert!(matches!(exact_generated_choice(&root,Some(r"C:\unrelated-generated-mismatch")),Err(Fault::Identity)));assert!(synthetic_generated_choice(&root).unwrap());assert!(matches!(choose_generated(windows::Win32::Foundation::HWND(null_mut()),&root),Err(Fault::Identity)));assert_eq!(proof,generated_identity(&root,salt).unwrap());}}

/// Exact generated application-probe data root only, not a user-selected path.
pub(super) fn probe_log_parent(path:&std::path::Path)->Result<Fixture>{
 let name=path.file_name().and_then(|n|n.to_str()).ok_or(Fault::InvalidLeaf)?;
 let prefix="tac-g03-known-hosts-probe-";
 let run=name.strip_prefix(prefix).and_then(|v|Uuid::parse_str(v).ok()).ok_or(Fault::Identity)?;
 let expected=std::env::temp_dir().join(format!("{prefix}{run}"));
 if path!=expected{return Err(Fault::Identity)}
 match acquire_with_extra(path.to_str().ok_or(Fault::InvalidLeaf)?,PickKind::Directory,FILE_ADD_SUBDIRECTORY)?{Picked::Directory(d)=>Ok(d),_=>Err(Fault::Identity)}
}
pub(super) fn known_local_appdata(expected:&std::path::Path)->Result<Fixture>{
 use windows::Win32::{UI::Shell::{SHGetKnownFolderPath,FOLDERID_LocalAppData,KF_FLAG_DEFAULT},System::Com::CoTaskMemFree};
 let p=unsafe{SHGetKnownFolderPath(&FOLDERID_LocalAppData,KF_FLAG_DEFAULT,None)}.map_err(|_|Fault::Unsupported)?;
 let result=unsafe{p.to_string()};unsafe{CoTaskMemFree(Some(p.0.cast()))};
 let root=PathBuf::from(result.map_err(|_|Fault::InvalidLeaf)?);
 if expected!=root.join("local.tac.workbenchdev").join("ordinary-ssh-v014"){return Err(Fault::Identity)}
 match acquire_with_extra(root.to_str().ok_or(Fault::InvalidLeaf)?,PickKind::Directory,FILE_ADD_SUBDIRECTORY)?{Picked::Directory(d)=>Ok(d),_=>Err(Fault::Identity)}
}
/** Product-shaped directory capability; no absolute path or local-file read
 * API is exposed to the application. The private Fixture holds all validated
 * NTFS ancestor handles. The real native chooser remains unlaunched pending
 * manual user verification; the generated callback uses the same wrapper. */
pub struct SelectedDirectory{inner:Fixture,generated:bool}
impl SelectedDirectory{
    pub fn generated_callback()->Result<Self>{let inner=generated_directory()?;if !synthetic_generated_choice(&inner)?{return Err(Fault::Identity)}Ok(Self{inner,generated:true})}
    pub fn native_choice(owner:windows::Win32::Foundation::HWND)->Result<Option<Self>>{match choose(owner,PickKind::Directory)?{Some(Picked::Directory(inner))=>Ok(Some(Self{inner,generated:false})),None=>Ok(None),_=>Err(Fault::Identity)}}
    pub fn review(&self,token:Uuid)->Result<(String,String)>{self.inner.check()?;ntfs(raw(&self.inner.dir))?;let leaf=self.inner.path.file_name().and_then(|v|v.to_str()).ok_or(Fault::InvalidLeaf)?;super::leaf(leaf)?;let mut hash=Sha256::new();hash.update(token.as_bytes());hash.update(self.inner.id.volume.to_le_bytes());hash.update(self.inner.id.id);Ok((leaf.to_owned(),hash.finalize().iter().map(|b|format!("{b:02x}")).collect()))}
    pub fn validate_generated_callback(&self)->Result<bool>{if !self.generated{return Err(Fault::Unsupported)}synthetic_generated_choice(&self.inner)}
    /// Explicit manual generated-only native dialog. Never called by normal or
    /// automated probes; exact preheld directory checked after dialog return.
    pub fn choose_generated_manual(&self,owner:windows::Win32::Foundation::HWND)->Result<bool>{if !self.generated{return Err(Fault::Unsupported)}choose_generated(owner,&self.inner)}
    #[cfg(feature="held-folder-probe")]
    pub fn seed_generated_held_folder(&self)->Result<()>{
        if !self.generated{return Err(Fault::Unsupported)}
        generated_leaf(&self.inner)?;
        for (name,len) in [("upload-held-a.bin",32771usize),("upload-held-b.bin",65549usize)]{
            let mut t=self.inner.target(name)?;let mut hash=Sha256::new();let mut offset=0;let mut b=[0u8;CHUNK];
            while offset<len{let n=(len-offset).min(CHUNK);for (i,v) in b[..n].iter_mut().enumerate(){*v=((offset+i)*37%251)as u8}t.append(&b[..n])?;hash.update(&b[..n]);offset+=n}
            t.verify(len as u64,hash.finalize().into())?;t.commit(false)?;
        }Ok(())
    }
    #[cfg(feature="held-folder-probe")]
    pub fn into_held_folder(self)->Result<crate::held_folder::HeldFolder>{crate::held_folder::HeldFolder::from_selected(self.inner)}
    pub fn begin_write(&self,leaf:&str)->Result<Target<'_>>{self.inner.target(leaf)}
    /// ONLY generated probe evidence. Never inspect an ordinary selection;
    /// no caller-supplied pathname or readback outside the generated fixture.
    pub fn generated_receipt(&self,leaf:&str,size:u64,sha:[u8;32])->Result<bool>{
        if !self.generated{return Err(Fault::Unsupported)}
        generated_leaf(&self.inner)?;let mut src=self.inner.source(leaf)?;
        if src.len()!=size{return Ok(false)}
        src.verify(sha)?;
        for e in fs::read_dir(&self.inner.path).map_err(|_|Fault::Io)?{if e.map_err(|_|Fault::Io)?.file_name().to_string_lossy().starts_with(".tac-transfer-"){return Ok(false)}}Ok(true)
    }
}

#[cfg(all(test,feature="held-folder-probe"))]
pub(super) fn held_folder_generated_test_root(path:&std::path::Path)->Result<Fixture>{
    let parent=std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    if path.parent()!=Some(parent)||!path.file_name().and_then(|v|v.to_str()).is_some_and(|v|v.strip_prefix("held-folder-test-").is_some_and(|suffix|Uuid::parse_str(suffix).is_ok())){return Err(Fault::Identity)}
    match acquire(path.to_str().ok_or(Fault::InvalidLeaf)?,PickKind::Directory)?{Picked::Directory(d)=>Ok(d),_=>Err(Fault::Identity)}
}