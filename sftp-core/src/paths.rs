use crate::Error;
use std::{fmt,path::{Component,Path,PathBuf}};

/// Explicit byte-exact remote absolute path. Names are not normalized or
/// round-tripped through a lossy display string.
#[derive(Clone,PartialEq,Eq,Hash)]
pub struct RemotePath(Vec<u8>);
impl fmt::Debug for RemotePath {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {f.write_str("RemotePath(<redacted>)")}
}
impl RemotePath {
    pub fn absolute(path:impl AsRef<[u8]>)->Result<Self,Error>{
        let p=path.as_ref();
        if p.first()!=Some(&b'/')||p.len()>1024{return Err(Error::InvalidPath)}
        if p==b"/"{return Ok(Self(p.to_vec()))}
        if p[1..].split(|&x|x==b'/').any(|x|!valid_component(x)){return Err(Error::InvalidPath)}
        Ok(Self(p.to_vec()))
    }
    pub fn as_bytes(&self)->&[u8]{&self.0}
    pub(crate) fn protocol_string(&self)->Result<&str,Error>{std::str::from_utf8(&self.0).map_err(|_|Error::InvalidPath)}
    pub fn is_root(&self)->bool{self.0==b"/"}
    pub fn parent(&self)->Option<Self>{
        if self.is_root(){return None}
        let i=self.0.iter().rposition(|&x|x==b'/')?;
        Some(Self(if i==0{vec![b'/']}else{self.0[..i].to_vec()}))
    }
    pub fn child(&self,name:impl AsRef<[u8]>)->Result<Self,Error>{
        let name=name.as_ref();
        if !valid_component(name){return Err(Error::InvalidPath)}
        let mut path=self.0.clone();
        if !self.is_root(){path.push(b'/')}
        path.extend_from_slice(name);
        Self::absolute(path)
    }
    pub(crate) fn temporary_sibling(&self)->Result<Self,Error>{
        self.parent().ok_or(Error::InvalidPath)?.child(format!(".tac-transfer-{}.part",uuid::Uuid::new_v4()).as_bytes())
    }
}
pub(crate) fn valid_component(name:&[u8])->bool{
    !name.is_empty()&&name.len()<=255&&name!=b"."&&name!=b".."&&
        name.iter().all(|b|*b!=b'/'&&*b!=b'\\'&&!b.is_ascii_control())
}

/// Caller-supplied explicit local absolute path; no implicit current directory,
/// device namespace, UNC or parent traversal in this preparation.
#[derive(Clone,PartialEq,Eq)]
pub struct LocalPath(PathBuf);
impl fmt::Debug for LocalPath {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result{f.write_str("LocalPath(<redacted>)")}
}
impl LocalPath{
    pub fn explicit(path:impl Into<PathBuf>)->Result<Self,Error>{
        let path=path.into();
        if !path.is_absolute()||path.file_name().is_none()||
            path.components().any(|c|matches!(c,Component::ParentDir|Component::CurDir)){
            return Err(Error::InvalidPath)
        }
        #[cfg(windows)]
        {
            use std::path::Prefix;
            let Some(Component::Prefix(prefix))=path.components().next() else{return Err(Error::InvalidPath)};
            if !matches!(prefix.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)){return Err(Error::InvalidPath)}
            // Alternate streams and DOS device basenames are deferred.
            for c in path.components(){if let Component::Normal(n)=c{
                let s=n.to_str().ok_or(Error::InvalidPath)?;
                let stem=s.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
                if s.contains([':', '\\', '/'])||s.ends_with(['.',' '])||
                    matches!(stem.as_str(),"CON"|"PRN"|"AUX"|"NUL"|"COM1"|"COM2"|"COM3"|"COM4"|"COM5"|"COM6"|"COM7"|"COM8"|"COM9"|"LPT1"|"LPT2"|"LPT3"|"LPT4"|"LPT5"|"LPT6"|"LPT7"|"LPT8"|"LPT9"){
                    return Err(Error::InvalidPath)
                }
            }}
        }
        Ok(Self(path))
    }
    pub fn as_path(&self)->&Path{&self.0}
    pub(crate) fn temporary_sibling(&self)->Result<Self,Error>{
        Self::explicit(self.0.parent().ok_or(Error::InvalidPath)?.join(format!(".tac-transfer-{}.part",uuid::Uuid::new_v4())))
    }
    /// Fail closed on visible symlink ancestors before use (not a race-free
    /// security sandbox; caller must scope paths to selected user locations).
    pub(crate) fn check_ancestors(&self)->Result<(),Error>{
        for p in self.0.parent().ok_or(Error::InvalidPath)?.ancestors() {
            if !p.as_os_str().is_empty(){
                let m=std::fs::symlink_metadata(p)?;
                if m.file_type().is_symlink()||!m.is_dir(){return Err(Error::FileType)}
            }
        }
        Ok(())
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]
    fn byte_exact_remote_paths_and_no_traversal(){
        assert_eq!(RemotePath::absolute(b"/").unwrap().child([0xff,b'a']).unwrap().as_bytes(),&[b'/',0xff,b'a']);
        for p in [b"/a/../b".as_slice(),b"/a//b",b"/a/.",b"relative",b"/a/\0",b"/a\\b",b"/a/"]{assert!(RemotePath::absolute(p).is_err());}
        let p=RemotePath::absolute("/fixture/한국어 공백.txt").unwrap();
        assert_eq!(p.parent().unwrap().as_bytes(),b"/fixture");
        assert!(p.temporary_sibling().unwrap().as_bytes().starts_with(b"/fixture/.tac-transfer-"));
    }
}
