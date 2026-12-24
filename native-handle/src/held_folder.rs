//! Candidate: open only a previously selected native directory handle. No
//! renderer path, path-based enumeration, symlink traversal, recursion or upload
//! transport authority. Cursor snapshots are opaque, bounded and replaceable.
use super::*;
use std::{collections::{HashMap,HashSet},sync::Arc};
pub const MAX_ROWS:usize=512;
pub const MAX_SELECTION:usize=32;
const MAX_DEPTH:usize=16;
const MAX_SCANNED:usize=2048;
const CAP:usize=32768;
#[repr(C,align(16))]
struct Aligned([u8;CAP]);
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum Kind{File,Directory}
#[derive(Clone,Debug)]
pub struct Row{pub id:Uuid,pub name:String,pub kind:Kind,pub size:Option<u64>}
#[derive(Clone,Debug)]
pub struct Page{pub epoch:Uuid,pub address:String,pub rows:Vec<Row>,pub truncated:bool,pub can_parent:bool,pub skipped:usize}
#[derive(Clone)] struct Entry{row:Row,object:[u8;16],last:i64,change:i64}
fn enumerate(root:&Fixture)->Result<(Vec<Entry>,bool,usize)>{scan(root,None)}
fn scan(root:&Fixture,wanted:Option<&str>)->Result<(Vec<Entry>,bool,usize)>{
    root.check()?;let mut rows=Vec::new();let mut names=HashSet::new();let mut skipped=0usize;let mut scanned=0usize;
    let mut restart=true;
    loop{
        let mut b=Aligned([0;CAP]);let mut io=IO_STATUS_BLOCK::default();
        // SAFETY: synchronous held directory handle, aligned initialized output,
        // null pattern = all entries, no APC/event; check actual returned bytes.
        let status=unsafe{NtQueryDirectoryFile(raw(&root.dir),null_mut(),None,null(),&mut io,b.0.as_mut_ptr().cast(),CAP as u32,FileIdExtdDirectoryInformation,false,null(),restart)};
        restart=false;
        if status==0x80000006u32 as i32{root.check()?;return Ok((rows,false,skipped))}
        if status!=0{return Err(Fault::Native(status))}
        let n=io.Information;if n==0||n>CAP{return Err(Fault::Identity)}
        let header=offset_of!(FILE_ID_EXTD_DIR_INFORMATION,FileName);
        let mut at=0usize;
        loop{
            if at%align_of::<FILE_ID_EXTD_DIR_INFORMATION>()!=0||at.checked_add(header).ok_or(Fault::Identity)?>n{return Err(Fault::Identity)}
            // Copy only fixed fields that fall before FileName; never read a full
            // trailing-flexible struct beyond actual returned length.
            let p=unsafe{b.0.as_ptr().add(at).cast::<FILE_ID_EXTD_DIR_INFORMATION>()};
            let (next,len,attrs,tag,object,size,last,change)=unsafe{
                ((*p).NextEntryOffset as usize,(*p).FileNameLength as usize,(*p).FileAttributes,(*p).ReparsePointTag,(*p).FileId.Identifier,(*p).EndOfFile,(*p).LastWriteTime,(*p).ChangeTime)
            };
            let start=at+header;let end=start.checked_add(len).ok_or(Fault::Identity)?;
            if len==0||len%2!=0||end>n||next!=0&&(next%align_of::<FILE_ID_EXTD_DIR_INFORMATION>()!=0||next<header+len||at.checked_add(next).ok_or(Fault::Identity)?>n){return Err(Fault::Identity)}
            let units=unsafe{std::slice::from_raw_parts(b.0.as_ptr().add(start).cast::<u16>(),len/2)};
            scanned+=1;
            match String::from_utf16(units){
                Ok(name) if name=="."||name==".."=>{},
                Ok(name) if leaf(&name).is_ok()&&!name.contains('~')&&!name.to_ascii_lowercase().starts_with(".tac-transfer-")&&attrs&FILE_ATTRIBUTE_REPARSE_POINT==0&&tag==0&&object!=[0;16]&&size>=0=>{
                    // Native opens normally case-insensitive. Reject ambiguous
                    // duplicate names rather than selecting by display string.
                    if !names.insert(name.to_lowercase()){return Err(Fault::Identity)}
                    let kind=if attrs&FILE_ATTRIBUTE_DIRECTORY!=0{Kind::Directory}else{Kind::File};
                    if wanted.is_none_or(|w|w==name){rows.push(Entry{row:Row{id:Uuid::new_v4(),name,kind,size:if kind==Kind::File{Some(size as u64)}else{None}},object,last,change});if wanted.is_some(){root.check()?;return Ok((rows,false,skipped))}}
                },
                _=>skipped+=1
            }
            if rows.len()>=MAX_ROWS||scanned>=MAX_SCANNED{root.check()?;return Ok((rows,true,skipped))}
            if next==0{break}at+=next;
        }
    }
}
#[derive(Clone)] pub struct Location{dirs:Vec<Arc<Fixture>>}
impl Location{
    fn current(&self)->Result<&Fixture>{self.dirs.last().map(Arc::as_ref).ok_or(Fault::Identity)}
    fn address(&self)->Result<String>{let mut out=String::from("/");for (i,dir) in self.dirs.iter().skip(1).enumerate(){if i>0{out.push('/')}let name=dir.path.file_name().and_then(|v|v.to_str()).ok_or(Fault::Identity)?;leaf(name)?;out.push_str(name);}Ok(out)}
    /// Destination only, held native directory. No arbitrary path accepted.
    /// Existing target validates regular exclusive temporary and no-replace commit.
    pub fn target(&self,remote_leaf:&str)->Result<Target<'_>>{self.current()?.target(remote_leaf)}
}
pub struct HeldFolder{location:Location,epoch:Uuid,entries:HashMap<Uuid,Entry>}
impl HeldFolder{
    /// Only a native picker-acquired or generated Fixture can construct this.
    /// Caller must keep the owner lease and explicit folder authorization.
    pub fn from_selected(root:Fixture)->Result<Self>{root.check()?;Ok(Self{location:Location{dirs:vec![Arc::new(root)]},epoch:Uuid::new_v4(),entries:HashMap::new()})}
    pub fn refresh(&mut self)->Result<Page>{
        self.epoch=Uuid::new_v4();self.entries.clear();
        let (mut entries,truncated,skipped)=enumerate(self.location.current()?)?;
        entries.sort_by(|a,b| (a.row.kind==Kind::File).cmp(&(b.row.kind==Kind::File)).then_with(||a.row.name.to_lowercase().cmp(&b.row.name.to_lowercase())).then_with(||a.row.name.cmp(&b.row.name)));
        let rows=entries.iter().map(|x|x.row.clone()).collect();
        self.entries=entries.into_iter().map(|x|(x.row.id,x)).collect();
        Ok(Page{epoch:self.epoch,address:self.location.address()?,rows,truncated,can_parent:self.location.dirs.len()>1,skipped})
    }
    fn entry(&self,epoch:Uuid,id:Uuid)->Result<&Entry>{if epoch!=self.epoch{return Err(Fault::Identity)}self.entries.get(&id).ok_or(Fault::Identity)}
    pub fn enter(&mut self,epoch:Uuid,id:Uuid)->Result<Page>{
        if self.location.dirs.len()>=MAX_DEPTH{return Err(Fault::Unsupported)}
        let selected=self.entry(epoch,id)?.clone();if selected.row.kind!=Kind::Directory{return Err(Fault::Identity)}
        let parent=self.location.current()?;parent.check()?;let mut w=leaf(&selected.row.name)?;
        let h=native(&mut w,raw(&parent.dir),FILE_LIST_DIRECTORY|FILE_ADD_FILE|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
        let actual=identity(raw(&h),true)?;
        if actual.volume!=parent.id.volume||actual.id!=selected.object{return Err(Fault::Identity)}
        // path is never used to enumerate/open; retain all parent handles in
        // Location clones so target jobs cannot escape the selected root chain.
        let child=Fixture{dir:h,id:actual,path:parent.path.join(&selected.row.name),_ancestors:vec![]};
        self.location.dirs.push(Arc::new(child));self.refresh()
    }
    pub fn parent(&mut self,epoch:Uuid)->Result<Page>{
        if epoch!=self.epoch||self.location.dirs.len()<=1{return Err(Fault::Identity)}
        self.location.dirs.pop();self.refresh()
    }
    /// Typed root-relative address. Resolve from the held root through exact
    /// names in native directory records, never reopen an OS pathname. The
    /// old directory and generation are unchanged unless the entire walk and
    /// destination listing succeed.
    pub fn navigate_address(&mut self,epoch:Uuid,address:&str)->Result<Page>{
        if epoch!=self.epoch{return Err(Fault::Identity)}
        if address.is_empty()||address.encode_utf16().count()>1024||address.contains('\\')||address.starts_with("//"){return Err(Fault::InvalidLeaf)}
        let relative=address.strip_prefix('/').unwrap_or(address);
        let parts:Vec<&str>=if relative.is_empty(){vec![]}else{relative.split('/').collect()};
        if parts.len()>=MAX_DEPTH{return Err(Fault::Unsupported)}
        for part in &parts{leaf(part)?;if part.contains('~')||part.to_ascii_lowercase().starts_with(".tac-transfer-"){return Err(Fault::InvalidLeaf)}}
        let root=self.location.dirs.first().ok_or(Fault::Identity)?.clone();root.check()?;
        let mut next=Location{dirs:vec![root]};
        for(index,part)in parts.iter().enumerate(){
            let parent=next.current()?;let(mut found,_,_)=scan(parent,Some(part))?;
            let selected=found.pop().filter(|e|e.row.kind==Kind::Directory).ok_or(Fault::Identity)?;
            // Reuse an already-held prefix handle, avoiding a second open that
            // would conflict with its exclusive NTFS share protections.
            if let Some(existing)=self.location.dirs.get(index+1).filter(|dir|dir.id.volume==parent.id.volume&&dir.id.id==selected.object&&dir.path.file_name().and_then(|v|v.to_str())==Some(*part)){existing.check()?;next.dirs.push(existing.clone());continue}
            let mut w=leaf(part)?;let h=native(&mut w,raw(&parent.dir),FILE_LIST_DIRECTORY|FILE_ADD_FILE|FILE_TRAVERSE|FILE_READ_ATTRIBUTES|SYNCHRONIZE,FILE_SHARE_READ,FILE_OPEN,FILE_OPEN_REPARSE_POINT|FILE_SYNCHRONOUS_IO_NONALERT,1)?;
            let actual=identity(raw(&h),true)?;if actual.volume!=parent.id.volume||actual.id!=selected.object{return Err(Fault::Identity)}
            next.dirs.push(Arc::new(Fixture{dir:h,id:actual,path:parent.path.join(part),_ancestors:vec![]}));
        }
        let (mut entries,truncated,skipped)=enumerate(next.current()?)?;
        entries.sort_by(|a,b|(a.row.kind==Kind::File).cmp(&(b.row.kind==Kind::File)).then_with(||a.row.name.to_lowercase().cmp(&b.row.name.to_lowercase())).then_with(||a.row.name.cmp(&b.row.name)));
        let rows=entries.iter().map(|x|x.row.clone()).collect();let address=next.address()?;let can_parent=next.dirs.len()>1;
        self.location=next;self.epoch=Uuid::new_v4();self.entries=entries.into_iter().map(|x|(x.row.id,x)).collect();
        Ok(Page{epoch:self.epoch,address,rows,truncated,can_parent,skipped})
    }
    pub fn destination(&self,epoch:Uuid)->Result<Location>{
        if epoch!=self.epoch{return Err(Fault::Identity)}
        self.location.current()?.check()?;Ok(self.location.clone())
    }
    /// Claim an explicit multi-selection all-or-none. No source body is read;
    /// each held source is identity-checked again on actual streaming/verify.
    pub fn sources(&self,epoch:Uuid,ids:&[Uuid])->Result<Vec<(String,Source)>>{
        if ids.is_empty()||ids.len()>MAX_SELECTION{return Err(Fault::Unsupported)}
        let mut unique=HashSet::new();let mut out=Vec::with_capacity(ids.len());let root=self.location.current()?;
        for id in ids{
            if !unique.insert(*id){return Err(Fault::Identity)}
            let e=self.entry(epoch,*id)?;if e.row.kind!=Kind::File{return Err(Fault::Identity)}
            let source=root.source(&e.row.name)?;
            if source.id.volume!=root.id.volume||source.id.id!=e.object||Some(source.id.size)!=e.row.size||source.id.last_write!=e.last||source.id.change!=e.change{return Err(Fault::Identity)}
            out.push((e.row.name.clone(),source));
        }Ok(out)
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    fn row(page:&Page,name:&str)->Uuid{page.rows.iter().find(|x|x.name==name).expect("generated entry present").id}
    #[test] fn native_held_folder_multiple_identity_navigation_and_commit(){
        let root=Fixture::new().unwrap();let a=root.synthetic_leaf_path("a.bin").unwrap();let b=root.synthetic_leaf_path("자료.bin").unwrap();let sub=root.synthetic_leaf_path("nested").unwrap();
        let bytes:Vec<u8>=(0..16385).map(|x|(x%251)as u8).collect();fs::write(&a,&bytes).unwrap();fs::write(&b,b"generated b").unwrap();fs::create_dir(&sub).unwrap();fs::write(sub.join("child.bin"),b"nested only").unwrap();
        let mut folder=HeldFolder::from_selected(root).unwrap();let page=folder.refresh().unwrap();assert!(!page.truncated);assert!(!page.can_parent);assert_eq!(page.rows.len(),3);
        let aid=row(&page,"a.bin");let bid=row(&page,"자료.bin");let did=row(&page,"nested");
        assert!(folder.sources(page.epoch,&[aid,aid]).is_err());assert!(folder.sources(page.epoch,&[aid,did]).is_err());assert!(folder.sources(Uuid::new_v4(),&[aid]).is_err());assert!(folder.parent(page.epoch).is_err());
        let mut sources=folder.sources(page.epoch,&[aid,bid]).unwrap();assert_eq!(sources.len(),2);let mut chunk=[0u8;CHUNK];assert_eq!(sources[0].1.read_chunk(&mut chunk).unwrap(),CHUNK);sources[0].1.verify(Sha256::digest(&bytes).into()).unwrap();drop(sources);
        // Listing did not hold child file bytes; exact changed metadata invalidates old selection.
        fs::write(&b,b"generated longer b after listing").unwrap();assert!(folder.sources(page.epoch,&[aid,bid]).is_err());
        let current=folder.refresh().unwrap();assert!(folder.sources(page.epoch,&[aid]).is_err());
        let nested=folder.enter(current.epoch,row(&current,"nested")).unwrap();assert!(nested.can_parent);assert_eq!(nested.rows.len(),1);assert_eq!(nested.rows[0].name,"child.bin");
        let dest=folder.destination(nested.epoch).unwrap();let mut t=dest.target("download.bin").unwrap();for c in bytes.chunks(CHUNK){t.append(c).unwrap()}t.verify(bytes.len()as u64,Sha256::digest(&bytes).into()).unwrap();t.commit(false).unwrap();assert_eq!(fs::read(sub.join("download.bin")).unwrap(),bytes);
        let mut collision=dest.target("download.bin").unwrap();collision.append(b"no overwrite").unwrap();collision.verify(12,Sha256::digest(b"no overwrite").into()).unwrap();assert_eq!(collision.commit(false),Err(Fault::Collision));assert_eq!(fs::read(sub.join("download.bin")).unwrap(),bytes);
        let back=folder.parent(nested.epoch).unwrap();assert!(!back.can_parent);assert!(folder.parent(back.epoch).is_err());assert!(folder.destination(nested.epoch).is_err());
    }
    #[test] fn native_typed_address_walk_is_atomic_and_root_relative(){
        let root=Fixture::new().unwrap();let base=root.path.clone();let nested=base.join("nested");let deep=nested.join("한국어 폴더");
        fs::create_dir(&nested).unwrap();fs::create_dir(&deep).unwrap();fs::write(deep.join("generated.bin"),b"generated typed test").unwrap();
        let mut folder=HeldFolder::from_selected(root).unwrap();let page=folder.refresh().unwrap();assert_eq!(page.address,"/");
        let deep_page=folder.navigate_address(page.epoch,"/nested/한국어 폴더").unwrap();assert_eq!(deep_page.address,"/nested/한국어 폴더");assert_eq!(deep_page.rows.len(),1);
        let file=deep_page.rows[0].id;for bad in ["","//nested","C:\\Users","\\server\\share","/nested/../","/nested/./x","/nested//x","/nested/","/nested/NO-SUCH","/nested/FOO~1","/NESTED","/nested/한국어 폴더/generated.bin"]{
            assert!(folder.navigate_address(deep_page.epoch,bad).is_err(),"{bad}");
            assert_eq!(folder.sources(deep_page.epoch,&[file]).unwrap().len(),1);
        }
        assert!(folder.navigate_address(page.epoch,"/").is_err());
        // Existing held prefix should not be opened again with incompatible share modes.
        let same=folder.navigate_address(deep_page.epoch,"nested/한국어 폴더").unwrap();assert_eq!(same.address,deep_page.address);assert_ne!(same.epoch,deep_page.epoch);
        let parent=folder.navigate_address(same.epoch,"/nested").unwrap();assert_eq!(parent.address,"/nested");assert!(parent.can_parent);
        let root_page=folder.navigate_address(parent.epoch,"/").unwrap();assert_eq!(root_page.address,"/");assert!(!root_page.can_parent);assert_eq!(fs::read(deep.join("generated.bin")).unwrap(),b"generated typed test");
    }
    #[test] fn native_reparse_hardlink_and_row_cap(){
        let base=PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(format!("held-folder-test-{}",Uuid::new_v4()));fs::create_dir(&base).unwrap();let a=base.join("origin.bin");fs::write(&a,b"generated original").unwrap();let link=base.join("hard.bin");fs::hard_link(&a,&link).unwrap();
        let outside=base.join("inside-generated");fs::create_dir(&outside).unwrap();fs::write(outside.join("sentinel.bin"),b"generated sentinel").unwrap();let junction=base.join("junction");
        let result=std::process::Command::new("cmd.exe").args(["/d","/c","mklink","/J",junction.to_str().unwrap(),outside.to_str().unwrap()]).output().unwrap();assert!(result.status.success());
        let root=crate::picker::held_folder_generated_test_root(&base).unwrap();let mut folder=HeldFolder::from_selected(root).unwrap();let page=folder.refresh().unwrap();
        assert!(page.rows.iter().all(|x|x.name!="junction"));assert!(page.skipped>=1);assert!(folder.navigate_address(page.epoch,"/junction").is_err());assert!(folder.sources(page.epoch,&[row(&page,"hard.bin")]).is_err());assert!(folder.sources(page.epoch,&[row(&page,"origin.bin")]).is_err());assert_eq!(fs::read(outside.join("sentinel.bin")).unwrap(),b"generated sentinel");
        for i in 0..(MAX_ROWS+5){fs::write(base.join(format!("row{i:04}.bin")),b"").unwrap()}
        fs::create_dir(base.join("zz-direct-target")).unwrap();let capped=folder.refresh().unwrap();assert!(capped.truncated);assert_eq!(capped.rows.len(),MAX_ROWS);assert!(folder.sources(capped.epoch,&vec![Uuid::new_v4();MAX_SELECTION+1]).is_err());let typed=folder.navigate_address(capped.epoch,"/zz-direct-target").unwrap();assert_eq!(typed.address,"/zz-direct-target");assert!(typed.rows.is_empty());
    }
}
