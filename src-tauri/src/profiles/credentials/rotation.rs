// New UUID first; never replace the secret behind an existing UUID.
// SQLite journals exact nonsecret references. The old ready reference remains
// active until a new provider write is verified and the switch commits.
use super::*;
use tac_ssh_core::credentials::CredentialError;
use tac_ssh_core::session::CredentialRef;
use zeroize::Zeroizing;

pub(super) fn migrate(c:&Connection)->Result<(),String>{
    db(c.execute_batch("CREATE TABLE IF NOT EXISTS profile_credential_rotation(
        profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profile_credentials(profile_id) ON DELETE RESTRICT,
        old_ref TEXT NOT NULL UNIQUE,new_ref TEXT NOT NULL UNIQUE CHECK(old_ref<>new_ref),
        phase TEXT NOT NULL CHECK(phase IN ('pending_new','cleanup_new','cleanup_old')));"))
}
pub(super) fn schema_safe(c:&Connection)->Result<bool,String>{
    let mut q=db(c.prepare("PRAGMA table_info(profile_credential_rotation)"))?;
    let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;
    Ok(cols==["profile_id","old_ref","new_ref","phase"])
}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct Journal{old:String,new:String,phase:String}
pub(super) fn read(c:&Connection,id:&str)->Result<Option<Journal>,String>{
    let v=db(c.query_row("SELECT old_ref,new_ref,phase FROM profile_credential_rotation WHERE profile_id=?1",params![id],|r|Ok(Journal{old:r.get(0)?,new:r.get(1)?,phase:r.get(2)?})).optional())?;
    if let Some(j)=&v{
        if j.old==j.new||Uuid::parse_str(&j.old).is_err()||Uuid::parse_str(&j.new).is_err()||!matches!(j.phase.as_str(),"pending_new"|"cleanup_new"|"cleanup_old"){return Err("invalid credential change journal".into())}
    }Ok(v)
}
pub(super) fn ui_state(c:&Connection,id:&str)->Result<Option<String>,String>{
    Ok(read(c,id)?.map(|j|if j.phase=="pending_new"{"pending"}else{"cleanup_pending"}.into()))
}
pub(super) trait Provider{
    fn save(&self,r:CredentialRef,p:Zeroizing<String>)->Result<CredentialRef,CredentialError>;
    fn remove(&self,r:&CredentialRef)->Result<(),CredentialError>;
}
#[cfg(windows)]
impl Provider for WindowsCredentialVault{
    fn save(&self,r:CredentialRef,p:Zeroizing<String>)->Result<CredentialRef,CredentialError>{self.save_at(r,p)}
    fn remove(&self,r:&CredentialRef)->Result<(),CredentialError>{self.delete(r)}
}
fn active(c:&Connection,id:&str,j:&Journal)->Result<(),String>{
    let (live,state)=row(c,id)?.ok_or("credential not stored")?;
    let expected=if j.phase=="cleanup_old"{&j.new}else{&j.old};
    if state!="ready"||live!=*expected{return Err("credential change journal inconsistent; no cleanup attempted".into())}Ok(())
}
fn phase(c:&mut Connection,id:&str,j:&Journal,to:&str)->Result<Journal,String>{
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;active(&tx,id,j)?;
    let n=db(tx.execute("UPDATE profile_credential_rotation SET phase=?1 WHERE profile_id=?2 AND old_ref=?3 AND new_ref=?4 AND phase=?5",params![to,id,j.old,j.new,j.phase]))?;
    if n!=1{return Err("credential change journal changed".into())}organization::bump(&tx)?;db(tx.commit())?;
    Ok(Journal{phase:to.into(),..j.clone()})
}
fn remove_journal(c:&mut Connection,id:&str,j:&Journal)->Result<(),String>{
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;active(&tx,id,j)?;
    let n=db(tx.execute("DELETE FROM profile_credential_rotation WHERE profile_id=?1 AND old_ref=?2 AND new_ref=?3 AND phase=?4",params![id,j.old,j.new,j.phase]))?;
    if n!=1{return Err("credential change journal changed".into())}organization::bump(&tx)?;db(tx.commit())
}
// Explicit retry only. An unverified pending_new reservation could refer to an
// item we never created, so never delete it automatically.
pub(super) fn cleanup(c:&mut Connection,id:&str,v:&impl Provider)->Result<bool,String>{
    let Some(j)=read(c,id)? else{return Ok(false)};
    if j.phase=="pending_new"{return Err("interrupted password change; ownership uncertain, no automatic cleanup".into())}
    active(c,id,&j)?;
    let secondary=if j.phase=="cleanup_old"{&j.old}else{&j.new};
    let foreign:bool=db(c.query_row("SELECT EXISTS(SELECT 1 FROM profile_credentials WHERE reference=?1 UNION ALL SELECT 1 FROM profile_credential_rotation WHERE profile_id<>?2 AND (old_ref=?1 OR new_ref=?1))",params![secondary,id],|r|r.get(0)))?;if foreign{return Err("credential cleanup reference is shared; no deletion attempted".into())}
    let r=CredentialRef(Uuid::parse_str(secondary).map_err(|_|"invalid owned reference")?);
    v.remove(&r).map_err(|_|"password cleanup not verified; active password retained, retry explicitly")?;
    remove_journal(c,id,&j)?;
    Ok(true)
}
fn reserve(c:&mut Connection,id:&str,ep:&Endpoint,user:&str,revision:i64)->Result<Journal,String>{
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;cas(&tx,revision)?;
    if !same(&tx,id,ep,user)?||read(&tx,id)?.is_some(){return Err("profile changed or password cleanup pending".into())}
    let (old,state)=row(&tx,id)?.ok_or("stored password required before replacement")?;
    if state!="ready"||Uuid::parse_str(&old).is_err(){return Err("stored password not ready".into())}
    let new=Uuid::new_v4().to_string();
    let collision:bool=db(tx.query_row("SELECT EXISTS(SELECT 1 FROM profile_credentials WHERE reference=?1 UNION ALL SELECT 1 FROM profile_credential_rotation WHERE old_ref=?1 OR new_ref=?1)",params![new],|r|r.get(0)))?;
    if collision{return Err("credential reference collision; no write attempted".into())}
    db(tx.execute("INSERT INTO profile_credential_rotation VALUES(?1,?2,?3,'pending_new')",params![id,old,new]))?;
    organization::bump(&tx)?;db(tx.commit())?;Ok(Journal{old,new,phase:"pending_new".into()})
}
fn switch(c:&mut Connection,id:&str,j:&Journal)->Result<(),String>{
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;active(&tx,id,j)?;
    if read(&tx,id)?.as_ref()!=Some(j)||j.phase!="pending_new"{return Err("credential change journal changed".into())}
    let n=db(tx.execute("UPDATE profile_credentials SET reference=?1 WHERE profile_id=?2 AND reference=?3 AND state='ready'",params![j.new,id,j.old]))?;
    if n!=1{return Err("credential switch failed".into())}
    let n=db(tx.execute("UPDATE profile_credential_rotation SET phase='cleanup_old' WHERE profile_id=?1 AND old_ref=?2 AND new_ref=?3 AND phase='pending_new'",params![id,j.old,j.new]))?;
    if n!=1{return Err("credential journal switch failed".into())}
    organization::bump(&tx)?;db(tx.commit())
}
pub(super) fn replace(c:&mut Connection,id:&str,ep:&Endpoint,user:&str,revision:i64,password:Zeroizing<String>,v:&impl Provider)->Result<(),String>{
    let j=reserve(c,id,ep,user,revision)?;
    let new=CredentialRef(Uuid::parse_str(&j.new).map_err(|_|"invalid new reference")?);
    match v.save(new.clone(),password){
        Ok(receipt) if receipt==new=>{
            if switch(c,id,&j).is_err(){
                // A failed switch must not delete a possible active reference.
                // Mark cleanup only if the old active pointer and exact journal
                // remain intact; otherwise leave uncertainty for manual review.
                if phase(c,id,&j,"cleanup_new").is_ok(){let _=cleanup(c,id,v);}
                return Err("password change commit failed; active password retained or review required".into())
            }
            cleanup(c,id,v).map(|_|()).map_err(|_|"new password saved; prior password cleanup pending, retry explicitly".into())
        },
        Ok(_)=>Err("password change receipt mismatch; no automatic deletion".into()),
        Err(CredentialError::CleanupUnconfirmed(r)) if r==new=>{
            phase(c,id,&j,"cleanup_new")?;
            Err("new password not verified; old password retained, cleanup pending".into())
        },
        Err(CredentialError::CleanupUnconfirmed(_))=>Err("password cleanup reference mismatch; no automatic deletion".into()),
        Err(_)=>{
            // Provider contract: no write attempted or failed write cleaned and
            // absence verified. Never delete a collision reference.
            remove_journal(c,id,&j)?;
            Err("new password not saved; old password retained".into())
        }
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    use std::{cell::RefCell,collections::{HashMap,HashSet}};
    #[derive(Default)] struct Fake{items:RefCell<HashMap<Uuid,Zeroizing<String>>>,fail:RefCell<Option<&'static str>>,blocked:RefCell<HashSet<Uuid>>,attempts:RefCell<Vec<Uuid>>}
    impl Provider for Fake{
        fn save(&self,r:CredentialRef,p:Zeroizing<String>)->Result<CredentialRef,CredentialError>{
            if self.items.borrow().contains_key(&r.0){return Err(CredentialError::Collision)}
            match *self.fail.borrow(){Some("clean_fail")=>return Err(CredentialError::WriteUnverified),Some("collision")=>return Err(CredentialError::Collision),Some("uncertain")=>{
                self.items.borrow_mut().insert(r.0,p);return Err(CredentialError::CleanupUnconfirmed(r))
            },_=>{}}
            self.items.borrow_mut().insert(r.0,p);Ok(r)
        }
        fn remove(&self,r:&CredentialRef)->Result<(),CredentialError>{
            self.attempts.borrow_mut().push(r.0);
            if self.blocked.borrow().contains(&r.0){return Err(CredentialError::CleanupUnconfirmed(r.clone()))}
            self.items.borrow_mut().remove(&r.0);Ok(())
        }
    }
    fn setup()->(Connection,String,Uuid,Fake){
        let c=Connection::open_in_memory().unwrap();super::super::super::migrate(&c).unwrap();
        let id=Uuid::new_v4().to_string();let old=Uuid::new_v4();let v=Fake::default();
        c.execute("INSERT INTO profiles VALUES(?1,'generated','127.0.0.1',2201,'fixture-user')",params![id]).unwrap();
        organization::ensure_profile(&c,&id).unwrap();c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'ready')",params![id,old.to_string()]).unwrap();
        v.items.borrow_mut().insert(old,Zeroizing::new("generated-old".into()));(c,id,old,v)
    }
    fn replace_at(c:&mut Connection,id:&str,v:&Fake,revision:i64,port:u16)->Result<(),String>{
        replace(c,id,&profile_endpoint("127.0.0.1",port,"fixture-user").unwrap(),"fixture-user",revision,Zeroizing::new("generated-new".into()),v)
    }
    fn current(c:&Connection,id:&str)->Uuid{Uuid::parse_str(&row(c,id).unwrap().unwrap().0).unwrap()}
    fn value(v:&Fake,r:Uuid)->String{v.items.borrow().get(&r).unwrap().to_string()}
    #[test] fn rotation_success_retains_identity_and_no_plaintext(){
        let (mut c,id,old,v)=setup();let rev=organization::rev(&c).unwrap();
        assert!(replace_at(&mut c,&id,&v,rev-1,2201).is_err());assert!(replace_at(&mut c,&id,&v,rev,2202).is_err());
        assert_eq!(current(&c,&id),old);assert!(v.attempts.borrow().is_empty());
        replace_at(&mut c,&id,&v,rev,2201).unwrap();let new=current(&c,&id);assert_ne!(new,old);assert_eq!(value(&v,new),"generated-new");
        assert!(!v.items.borrow().contains_key(&old));assert!(read(&c,&id).unwrap().is_none());assert_eq!(state(&c,&id).unwrap(),"ready");
        let p=super::super::super::list(&c).unwrap().remove(0);let encoded=serde_json::to_string(&p).unwrap();assert!(!encoded.contains("generated-new")&&!encoded.contains(&new.to_string()));
        assert_eq!(p.id,id);assert!(schema_safe(&c).unwrap());assert_eq!(v.items.borrow().len(),1);
    }
    #[test] fn failed_new_write_and_collision_preserve_old(){
        let (mut c,id,old,v)=setup();for mode in ["clean_fail","collision"]{
            *v.fail.borrow_mut()=Some(mode);let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());
            assert_eq!(current(&c,&id),old);assert_eq!(value(&v,old),"generated-old");assert!(read(&c,&id).unwrap().is_none());assert_eq!(state(&c,&id).unwrap(),"ready");assert!(v.attempts.borrow().is_empty());
        }
    }
    #[test] fn uncertain_new_cleanup_explicit_retry_preserves_old(){
        let (mut c,id,old,v)=setup();*v.fail.borrow_mut()=Some("uncertain");let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());
        let j=read(&c,&id).unwrap().unwrap();assert_eq!(j.phase,"cleanup_new");let new=Uuid::parse_str(&j.new).unwrap();assert_eq!(current(&c,&id),old);assert_eq!(state(&c,&id).unwrap(),"cleanup_pending");
        let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());assert_eq!(v.items.borrow().len(),2);
        v.blocked.borrow_mut().insert(new);assert!(cleanup(&mut c,&id,&v).is_err());assert_eq!(read(&c,&id).unwrap().unwrap(),j);
        v.blocked.borrow_mut().clear();assert!(cleanup(&mut c,&id,&v).unwrap());assert_eq!(current(&c,&id),old);assert_eq!(value(&v,old),"generated-old");assert_eq!(v.items.borrow().len(),1);assert!(read(&c,&id).unwrap().is_none());
    }
    #[test] fn failed_old_cleanup_keeps_new_active_and_blocks_growth(){
        let (mut c,id,old,v)=setup();v.blocked.borrow_mut().insert(old);let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());
        let j=read(&c,&id).unwrap().unwrap();assert_eq!(j.phase,"cleanup_old");let new=current(&c,&id);assert_ne!(new,old);assert_eq!(value(&v,new),"generated-new");
        let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());assert_eq!(v.items.borrow().len(),2);
        v.blocked.borrow_mut().clear();assert!(cleanup(&mut c,&id,&v).unwrap());assert_eq!(current(&c,&id),new);assert_eq!(value(&v,new),"generated-new");assert_eq!(v.items.borrow().len(),1);assert!(read(&c,&id).unwrap().is_none());
    }
    #[test] fn rotation_cleanup_reopens_and_refuses_cross_profile_secondary(){
        let root=std::env::temp_dir().join(format!("tac-generated-rotate-{}",Uuid::new_v4()));std::fs::create_dir(&root).unwrap();let path=root.join("generated.sqlite");
        let mut c=Connection::open(&path).unwrap();super::super::super::migrate(&c).unwrap();
        let id=Uuid::new_v4().to_string();let other=Uuid::new_v4().to_string();let old=Uuid::new_v4();let v=Fake::default();
        c.execute("INSERT INTO profiles VALUES(?1,'A','127.0.0.1',2201,'fixture-user'),(?2,'B','127.0.0.1',2201,'fixture-user')",params![id,other]).unwrap();
        c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'ready')",params![id,old.to_string()]).unwrap();
        v.items.borrow_mut().insert(old,Zeroizing::new("generated-old".into()));v.blocked.borrow_mut().insert(old);
        let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());let new=current(&c,&id);assert_eq!(state(&c,&id).unwrap(),"cleanup_pending");drop(c);
        let mut c=Connection::open(&path).unwrap();super::super::super::migrate(&c).unwrap();assert_eq!(current(&c,&id),new);assert_eq!(state(&c,&id).unwrap(),"cleanup_pending");
        // Malformed/foreign association must not authorize deletion of another profile's reference.
        c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'ready')",params![other,old.to_string()]).unwrap();v.blocked.borrow_mut().clear();let before=v.attempts.borrow().len();assert!(cleanup(&mut c,&id,&v).is_err());assert_eq!(v.attempts.borrow().len(),before);assert_eq!(current(&c,&other),old);
        c.execute("DELETE FROM profile_credentials WHERE profile_id=?1",params![other]).unwrap();assert!(cleanup(&mut c,&id,&v).unwrap());assert_eq!(current(&c,&id),new);assert_eq!(value(&v,new),"generated-new");assert_eq!(v.items.borrow().len(),1);drop(c);
        std::fs::remove_file(path).unwrap();std::fs::remove_dir(root).unwrap();
    }
    #[test] fn failed_switch_rolls_back_before_cleanup_and_pending_never_deletes(){
        let (mut c,id,old,v)=setup();c.execute_batch("CREATE TRIGGER fixture_switch_fail BEFORE UPDATE OF reference ON profile_credentials BEGIN SELECT RAISE(ABORT,'fixture failure'); END;").unwrap();
        let rev=organization::rev(&c).unwrap();assert!(replace_at(&mut c,&id,&v,rev,2201).is_err());assert_eq!(current(&c,&id),old);assert_eq!(value(&v,old),"generated-old");assert!(read(&c,&id).unwrap().is_none());assert_eq!(v.items.borrow().len(),1);
        c.execute_batch("DROP TRIGGER fixture_switch_fail").unwrap();let rev=organization::rev(&c).unwrap();let ep=profile_endpoint("127.0.0.1",2201,"fixture-user").unwrap();let j=reserve(&mut c,&id,&ep,"fixture-user",rev).unwrap();assert_eq!(j.phase,"pending_new");
        let before=v.attempts.borrow().len();assert!(cleanup(&mut c,&id,&v).is_err());assert_eq!(v.attempts.borrow().len(),before);assert_eq!(state(&c,&id).unwrap(),"pending");assert_eq!(current(&c,&id),old);
        assert!(c.execute("DELETE FROM profile_credentials WHERE profile_id=?1",params![id]).is_err());
    }
}
