//! Native-picker capability design skeleton, **not wired to any IPC or I/O**.
//!
//! T must be a native-owned *already-open* read descriptor or platform directory
//! capability, never a renderer-provided path. No real file opened by this module.
//! Future native picker adapter issues grants after user selection; actor claims
//! once, same session/owner/direction, and owns descriptor through completion.
//! Existing G04 path-only transfer core cannot consume these; integration blocked
//! until same-handle read and safe directory-relative no-replace commit exist.
use std::{collections::HashMap,time::{Duration,Instant}};
use uuid::Uuid;
const MAX_CAPABILITIES:usize=32;
const TTL:Duration=Duration::from_secs(120);

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum Kind{ReadFile,WriteDirectory}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Scope{pub session:Uuid,pub owner:String,pub generation:Uuid}
struct Entry<T>{scope:Scope,kind:Kind,expires:Instant,value:T}
pub(super) struct SelectionBook<T>{entries:HashMap<Uuid,Entry<T>>}
impl<T> Default for SelectionBook<T>{fn default()->Self{Self{entries:HashMap::new()}}}
impl<T> SelectionBook<T>{
    #[cfg(all(windows,feature="descriptor-probe"))] pub(super) fn is_empty(&self)->bool{self.entries.is_empty()}
    /// Native-only call; must follow explicit dialog selection/handle validation.
    /// No Deserialize implementation, no path/token injection through renderer.
    pub(super) fn issue(&mut self,scope:Scope,kind:Kind,owned_handle:T,now:Instant)->Result<Uuid,&'static str>{
        self.expire(now);
        if scope.owner.is_empty(){return Err("invalid native owner")}
        if self.entries.len()>=MAX_CAPABILITIES{return Err("local selection cap reached")}
        let expires=now.checked_add(TTL).ok_or("invalid capability lifetime")?;
        let id=Uuid::new_v4();
        self.entries.insert(id,Entry{scope,kind,expires,value:owned_handle});Ok(id)
    }
    /// Single-use, bound to native scope and operation role. Foreign/wrong-kind
    /// requests never consume or expose another session's handle.
    pub(super) fn claim(&mut self,id:Uuid,scope:&Scope,kind:Kind,now:Instant)->Result<T,&'static str>{
        let Some(e)=self.entries.get(&id)else{return Err("unknown local selection")};
        if &e.scope!=scope||e.kind!=kind{return Err("foreign or wrong-scope local selection")}
        if now>=e.expires{self.entries.remove(&id);return Err("local selection expired")}
        self.entries.remove(&id).map(|e|e.value).ok_or("local selection already consumed")
    }
    /// Called on view/session generation invalidation and close. Dropping
    /// native-owned values closes unclaimed native descriptors by RAII.
    pub(super) fn revoke_scope(&mut self,scope:&Scope){
        self.entries.retain(|_,e|&e.scope!=scope);
    }
    pub(super) fn expire(&mut self,now:Instant){self.entries.retain(|_,e|now<e.expires);}
}
#[cfg(test)]
mod tests{
    use super::*;
    fn scope(owner:&str)->Scope{Scope{session:Uuid::new_v4(),owner:owner.into(),generation:Uuid::new_v4()}}
    #[test]fn scope_role_generation_and_one_use(){
        let now=Instant::now();let a=scope("main");let b=scope("main");let mut r=SelectionBook::default();
        let id=r.issue(a.clone(),Kind::ReadFile,"opaque fake descriptor",now).unwrap();
        assert!(r.claim(id,&b,Kind::ReadFile,now).is_err());
        let mut other=a.clone();other.generation=Uuid::new_v4();assert!(r.claim(id,&other,Kind::ReadFile,now).is_err());
        assert!(r.claim(id,&a,Kind::WriteDirectory,now).is_err());
        assert_eq!(r.claim(id,&a,Kind::ReadFile,now).unwrap(),"opaque fake descriptor");
        assert!(r.claim(id,&a,Kind::ReadFile,now).is_err());
    }
    #[test]fn expiry_and_revocation(){
        let now=Instant::now();let a=scope("main");let b=scope("main");let mut r=SelectionBook::default();
        let id=r.issue(a.clone(),Kind::WriteDirectory,12,now).unwrap();
        assert!(r.claim(id,&a,Kind::WriteDirectory,now+TTL).is_err());
        let t=r.issue(a.clone(),Kind::ReadFile,2,now).unwrap();let u=r.issue(b.clone(),Kind::ReadFile,3,now).unwrap();
        r.revoke_scope(&a);
        assert!(r.claim(t,&a,Kind::ReadFile,now).is_err());assert_eq!(r.claim(u,&b,Kind::ReadFile,now).unwrap(),3);
    }
    #[test]fn bounded_and_no_reuse(){
        let now=Instant::now();let a=scope("main");let mut r=SelectionBook::default();
        for n in 0..MAX_CAPABILITIES{r.issue(a.clone(),Kind::ReadFile,n,now).unwrap();}
        assert!(r.issue(a.clone(),Kind::ReadFile,100,now).is_err());r.expire(now+TTL);
        assert!(r.issue(a,Kind::ReadFile,100,now+TTL).is_ok());
    }
}

