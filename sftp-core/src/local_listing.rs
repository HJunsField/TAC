//! Bounded read-only local directory cursor. Uses explicit selected paths only.
use crate::{Error,LocalPath};
use std::{fs::{ReadDir,Metadata},path::{Path,PathBuf}};
pub const MAX_LOCAL_PAGE:usize=128;
#[derive(Debug)]
pub struct LocalEntry{
    path:PathBuf,
    pub name:std::ffi::OsString,
    pub metadata:Metadata,
}
impl LocalEntry{
    pub fn path(&self)->&Path{&self.path}
    pub fn is_symlink(&self)->bool{self.metadata.file_type().is_symlink()}
}
pub struct LocalDirectoryCursor{iter:ReadDir}
impl LocalDirectoryCursor{
    /// Caller must authorize this explicit local directory. No parent search;
    /// symlinks are listed but never followed by this cursor.
    pub fn open(path:&LocalPath)->Result<Self,Error>{
        path.check_ancestors()?;
        let m=std::fs::symlink_metadata(path.as_path())?;
        if !m.is_dir()||m.file_type().is_symlink(){return Err(Error::FileType)}
        Ok(Self{iter:std::fs::read_dir(path.as_path())?})
    }
    pub fn next_page(&mut self)->Result<Option<Vec<LocalEntry>>,Error>{
        let mut page=Vec::with_capacity(MAX_LOCAL_PAGE);
        for entry in self.iter.by_ref().take(MAX_LOCAL_PAGE){
            let e=entry?;let p=e.path();
            page.push(LocalEntry{name:e.file_name(),metadata:std::fs::symlink_metadata(&p)?,path:p});
        }
        if page.is_empty(){Ok(None)}else{Ok(Some(page))}
    }
}
