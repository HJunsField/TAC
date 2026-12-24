//! App-owned credential references only; no plaintext persistence or vault enumeration.
use super::*;
mod rotation;
use rusqlite::TransactionBehavior;
use tac_ssh_core::Endpoint;
#[cfg(windows)] use tac_ssh_core::{credentials::{WindowsCredentialVault,CredentialError},session::{CredentialRef,AuthMaterial}};
#[cfg(windows)] use zeroize::Zeroizing;
fn db<T>(r:rusqlite::Result<T>)->Result<T,String>{r.map_err(|_|"credential metadata unavailable".into())}
pub(super) fn migrate(c:&Connection)->Result<(),String>{db(c.execute_batch("CREATE TABLE IF NOT EXISTS profile_credentials(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE RESTRICT,reference TEXT UNIQUE NOT NULL,state TEXT NOT NULL CHECK(state IN ('pending','ready','cleanup_pending','delete_pending'))); CREATE TRIGGER IF NOT EXISTS profile_credential_identity_guard BEFORE UPDATE OF host,port,username ON profiles WHEN (OLD.host<>NEW.host OR OLD.port<>NEW.port OR OLD.username<>NEW.username) AND EXISTS(SELECT 1 FROM profile_credentials WHERE profile_id=OLD.id) BEGIN SELECT RAISE(ABORT,'remove credential before endpoint edit'); END;"))?;rotation::migrate(c)}
pub(super) fn state(c:&Connection,id:&str)->Result<String,String>{if let Some(s)=rotation::ui_state(c,id)?{return Ok(s)}Ok(row(c,id)?.map(|x|x.1).unwrap_or_else(||"none".into()))}
pub(super) fn schema_safe(c:&Connection)->Result<bool,String>{let mut q=db(c.prepare("PRAGMA table_info(profile_credentials)"))?;let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;Ok(cols==["profile_id","reference","state"]&&rotation::schema_safe(c)?)}
fn row(c:&Connection,id:&str)->Result<Option<(String,String)>,String>{db(c.query_row("SELECT reference,state FROM profile_credentials WHERE profile_id=?1",params![id],|r|Ok((r.get(0)?,r.get(1)?))).optional())}
fn same(c:&Connection,id:&str,ep:&Endpoint,user:&str)->Result<bool,String>{Ok(db(c.query_row("SELECT 1 FROM profiles WHERE id=?1 AND host=?2 AND port=?3 AND username=?4",params![id,ep.host(),ep.port(),user],|r|r.get::<_,i64>(0)).optional())?.is_some())}
fn cas(c:&Connection,rev:i64)->Result<(),String>{if organization::rev(c)?!=rev{return Err("catalog changed; refresh and review".into())}Ok(())}
#[tauri::command] pub fn profile_credential_supported(window:WebviewWindow)->Result<bool,String>{source(&window)?;Ok(cfg!(windows)&&!super::super::FIXTURE_BUILD)}
#[cfg(windows)] fn vault()->Result<WindowsCredentialVault,String>{if super::super::FIXTURE_BUILD{return Err("profile credential store unavailable in fixture build".into())}if super::super::ORDINARY_PROBE_BUILD{let id=std::env::var("TAC_G03_ORDINARY_PROBE_RUN_ID").map_err(|_|"missing generated credential namespace")?;return WindowsCredentialVault::new_probe(Uuid::parse_str(&id).map_err(|_|"invalid probe namespace")?).map_err(|_|"credential store unavailable".into())}WindowsCredentialVault::new_saved_profile().map_err(|_|"credential store unavailable".into())}
#[cfg(windows)] fn probe(ep:&Endpoint,user:&str)->Result<(),String>{if super::super::ORDINARY_PROBE_BUILD&&(!ep.host().parse::<std::net::IpAddr>().is_ok_and(|x|x.is_loopback())||Some(ep.port())!=super::super::ordinary_probe_port_value()||user!="fixture-user"){return Err("credential probe identity denied".into())}Ok(())}
#[derive(Deserialize)] #[serde(deny_unknown_fields)] pub struct SaveCredential{profile_id:String,host:String,port:u16,username:String,expected_revision:i64,confirmed:bool,password:String,#[serde(default)] replace:bool}
#[derive(Deserialize)] #[serde(deny_unknown_fields)] pub struct DeleteCredential{profile_id:String,expected_revision:i64,confirmed:bool,#[serde(default)] cleanup_only:bool}
#[cfg(windows)] fn transition(c:&mut Connection,id:&str,r:&str,from:&str,to:Option<&str>)->Result<(),String>{let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;let count=match to{Some(s)=>db(tx.execute("UPDATE profile_credentials SET state=?1 WHERE profile_id=?2 AND reference=?3 AND state=?4",params![s,id,r,from]))?,None=>db(tx.execute("DELETE FROM profile_credentials WHERE profile_id=?1 AND reference=?2 AND state=?3",params![id,r,from]))?};if count!=1{return Err("credential journal changed".into())}organization::bump(&tx)?;db(tx.commit())}
#[tauri::command] pub fn profile_credential_save(window:WebviewWindow,store:State<'_,ProfileStore>,req:SaveCredential)->Result<(),String>{source(&window)?;
#[cfg(not(windows))]{let _=(store,req);Err("OS credential store unsupported".into())}
#[cfg(windows)]{let password=Zeroizing::new(req.password);if !req.confirmed||password.is_empty()||password.len()>tac_ssh_core::credentials::MAX_CREDENTIAL_BYTES{return Err("explicit valid credential save required".into())}Uuid::parse_str(&req.profile_id).map_err(|_|"invalid profile")?;let ep=profile_endpoint(&req.host,req.port,&req.username)?;probe(&ep,&req.username)?;if super::super::ORDINARY_PROBE_BUILD&&password.as_str()!="g03-synthetic-only"{return Err("generated credential probe value required".into())}let v=vault()?;let reference=CredentialRef(Uuid::new_v4());let r=reference.0.to_string();let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;if req.replace{return rotation::replace(&mut c,&req.profile_id,&ep,&req.username,req.expected_revision,password,&v)}let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;cas(&tx,req.expected_revision)?;if !same(&tx,&req.profile_id,&ep,&req.username)?||row(&tx,&req.profile_id)?.is_some(){return Err("profile changed or credential exists; remove before replacing".into())}db(tx.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![req.profile_id,r]))?;organization::bump(&tx)?;db(tx.commit())?;match v.save_at(reference.clone(),password){Ok(_)=>{if transition(&mut c,&req.profile_id,&r,"pending",Some("ready")).is_ok(){Ok(())}else{let _=v.delete(&reference);Err("metadata commit failed; access blocked pending reconciliation".into())}},Err(CredentialError::CleanupUnconfirmed(_))=>{transition(&mut c,&req.profile_id,&r,"pending",Some("cleanup_pending"))?;Err("credential cleanup unconfirmed; remove explicitly".into())},Err(_)=>{transition(&mut c,&req.profile_id,&r,"pending",None)?;Err("credential save not verified; no credential enabled".into())}}}}
#[tauri::command] pub fn profile_credential_delete(window:WebviewWindow,store:State<'_,ProfileStore>,req:DeleteCredential)->Result<(),String>{source(&window)?;
#[cfg(not(windows))]{let _=(store,req);Err("OS credential store unsupported".into())}
#[cfg(windows)]{if !req.confirmed{return Err("explicit credential removal required".into())}Uuid::parse_str(&req.profile_id).map_err(|_|"invalid profile")?;let v=vault()?;let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;cas(&c,req.expected_revision)?;let cleaned=rotation::cleanup(&mut c,&req.profile_id,&v)?;if req.cleanup_only&&cleaned{return Ok(())}let (r,old)=row(&c,&req.profile_id)?.ok_or("credential not stored")?;if req.cleanup_only&&!matches!(old.as_str(),"cleanup_pending"|"delete_pending"){return Err("no password cleanup pending".into())}if old=="pending"{return Err("interrupted reservation; ownership uncertain, no automatic OS removal".into())}let reference=CredentialRef(Uuid::parse_str(&r).map_err(|_|"invalid owned reference")?);if old!="delete_pending"{transition(&mut c,&req.profile_id,&r,&old,Some("delete_pending"))?;}v.delete(&reference).map_err(|_|"credential removal not verified; retry explicitly")?;transition(&mut c,&req.profile_id,&r,"delete_pending",None)}}
// Binding receipt is private native metadata; never serialize it or reuse cached password bytes.
fn bound_reference(c:&Connection,id:&str,ep:&Endpoint,user:&str,expected:Option<(Uuid,i64)>)->Result<(Uuid,i64),String>{
    if !same(c,id,ep,user)?{return Err("saved credential identity changed".into())}
    if rotation::read(c,id)?.is_some(){return Err("password change pending; review profile".into())}
    let (r,s)=row(c,id)?.ok_or("no saved credential")?;
    if s!="ready"{return Err("saved credential unavailable; review profile".into())}
    let reference=Uuid::parse_str(&r).map_err(|_|"invalid owned reference")?;
    let rev=organization::rev(c)?;
    if expected.is_some_and(|v|v!=(reference,rev)){return Err("saved credential binding changed; authenticate again".into())}
    Ok((reference,rev))
}
// Direct open derives the actual current saved transport settings from the
// exact profile plus its inherited folder/global policy, not renderer claims.
fn direct_reference(c:&Connection,id:&str,ep:&Endpoint,user:&str,expected_revision:i64,expected_settings:&SshSettings)->Result<(Uuid,i64),String>{
    let (reference,rev)=bound_reference(c,id,ep,user,None)?;
    if rev!=expected_revision{return Err("catalog changed; refresh and authenticate again".into())}
    let sql=format!("{} WHERE p.id=?1",super::SELECT_PROFILE);
    let p=db(c.query_row(&sql,params![id],super::row))?;
    let effective=if p.settings_source=="profile"{p.settings}else{super::inheritance::profile(c,id)?.settings};
    effective.validate()?;
    if &effective!=expected_settings{return Err("saved connection settings changed; review profile".into())}
    Ok((reference,rev))
}
#[cfg(windows)]
pub(crate) fn with_direct_saved_bound<T>(store:&ProfileStore,id:Option<&str>,ep:&Endpoint,user:&str,expected_revision:i64,expected_settings:&SshSettings,f:impl FnOnce(AuthMaterial,Uuid,i64)->Result<T,String>)->Result<T,String>{
    let id=id.ok_or("select a saved profile")?;probe(ep,user)?;
    let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
    let (reference,rev)=direct_reference(&tx,id,ep,user,expected_revision,expected_settings)?;
    let material=AuthMaterial::from_provider(&vault()?,&CredentialRef(reference)).map_err(|_|"saved credential unavailable; enter credential manually")?;
    f(material,reference,rev)
}
#[cfg(not(windows))]
pub(crate) fn with_direct_saved_bound<T>(_:&ProfileStore,_:Option<&str>,_:&Endpoint,_:&str,_:i64,_:&SshSettings,_:impl FnOnce(tac_ssh_core::session::AuthMaterial,Uuid,i64)->Result<T,String>)->Result<T,String>{Err("OS credential store unsupported".into())}
#[cfg(windows)]
pub(crate) fn with_auto_clone_bound<T>(store:&ProfileStore,id:Option<&str>,ep:&Endpoint,user:&str,expected:(Uuid,i64),f:impl FnOnce(AuthMaterial,Uuid,i64)->Result<T,String>)->Result<T,String>{
    let id=id.ok_or("select a saved profile")?;probe(ep,user)?;
    let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;
    // Read-only IMMEDIATE reservation excludes other database writers through
    // the native spawn callback. No metadata mutation or post-spawn commit.
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
    let (reference,rev)=bound_reference(&tx,id,ep,user,Some(expected))?;
    let material=AuthMaterial::from_provider(&vault()?,&CredentialRef(reference)).map_err(|_|"saved credential unavailable; enter credential manually")?;
    f(material,reference,rev)
}
#[cfg(not(windows))]
pub(crate) fn with_auto_clone_bound<T>(_:&ProfileStore,_:Option<&str>,_:&Endpoint,_:&str,_:(Uuid,i64),_:impl FnOnce(tac_ssh_core::session::AuthMaterial,Uuid,i64)->Result<T,String>)->Result<T,String>{Err("OS credential store unsupported".into())}
#[cfg(windows)]
pub(crate) fn resolve_bound(store:&ProfileStore,id:Option<&str>,ep:&Endpoint,user:&str,expected:Option<(Uuid,i64)>)->Result<(AuthMaterial,Uuid,i64),String>{
    let id=id.ok_or("select a saved profile")?;probe(ep,user)?;
    let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;
    let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
    let (reference,rev)=bound_reference(&tx,id,ep,user,expected)?;
    let material=AuthMaterial::from_provider(&vault()?,&CredentialRef(reference)).map_err(|_|"saved credential unavailable; enter credential manually")?;
    Ok((material,reference,rev))
}
#[cfg(not(windows))]
pub(crate) fn resolve_bound(_: &ProfileStore,_:Option<&str>,_:&Endpoint,_:&str,_:Option<(Uuid,i64)>)->Result<(tac_ssh_core::session::AuthMaterial,Uuid,i64),String>{Err("OS credential store unsupported".into())}
pub(crate) fn resolve(store:&ProfileStore,id:Option<&str>,ep:&Endpoint,user:&str)->Result<tac_ssh_core::session::AuthMaterial,String>{resolve_bound(store,id,ep,user,None).map(|(material,_,_)|material)}
#[tauri::command] pub fn profile_credential_probe_requested(window:WebviewWindow)->Result<bool,String>{source(&window)?;Ok(cfg!(windows)&&super::super::ORDINARY_PROBE_BUILD&&std::env::var("TAC_G03_PROFILE_VAULT_PROBE").as_deref()==Ok("1"))}
// Separate dedicated generated cleanup process, no production command authority.
#[tauri::command] pub fn profile_credential_probe_cleanup(window:WebviewWindow,app:tauri::AppHandle,store:State<'_,ProfileStore>)->Result<(),String>{
    source(&window)?;if !profile_credential_probe_requested(window)?||std::env::var("TAC_G03_ORDINARY_PROBE_PHASE").as_deref()!=Ok("credential-cleanup"){return Err("not generated credential cleanup".into())}
    #[cfg(windows)] let result=(||->Result<(),String>{let v=vault()?;let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;let mut q=db(c.prepare("SELECT p.id,p.host,p.port,p.username,x.reference,x.state FROM profiles p JOIN profile_credentials x ON x.profile_id=p.id LIMIT 65"))?;let rows=db(db(q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u16>(2)?,r.get::<_,String>(3)?,r.get::<_,String>(4)?,r.get::<_,String>(5)?))))?.collect::<rusqlite::Result<Vec<_>>>())?;drop(q);if rows.len()>64{return Err("probe scope exceeded".into())}for (id,host,port,user,r,s) in rows{probe(&profile_endpoint(&host,port,&user)?,&user)?;rotation::cleanup(&mut c,&id,&v)?;if s=="pending"{return Err("pending reservation ownership uncertain; manual reconciliation required".into())}let reference=CredentialRef(Uuid::parse_str(&r).map_err(|_|"invalid probe reference")?);if s!="delete_pending"{transition(&mut c,&id,&r,&s,Some("delete_pending"))?;}v.delete(&reference).map_err(|_|"generated credential cleanup not verified")?;transition(&mut c,&id,&r,"delete_pending",None)?;}Ok(())})();
    #[cfg(not(windows))] let result:Result<(),String>=Err("unsupported".into());
    let path=std::env::var_os("TAC_G03_ORDINARY_PROBE_EVIDENCE").ok_or("missing evidence path")?;
    std::fs::write(path,if result.is_ok(){"GENERATED CREDENTIAL CLEANUP PASS"}else{"GENERATED CREDENTIAL CLEANUP UNCONFIRMED"}).map_err(|_|"cleanup evidence write failed")?;app.exit(if result.is_ok(){0}else{1});Ok(())
}

#[cfg(test)] mod tests{use super::*;
 #[test] fn direct_saved_scope_requires_current_effective_settings(){
    let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();
    let id=Uuid::new_v4().to_string();let peer=Uuid::new_v4().to_string();let r=Uuid::new_v4();let other=Uuid::new_v4();
    for key in [&id,&peer]{c.execute("INSERT INTO profiles VALUES(?1,'demo','127.0.0.1',22,'fixture-user')",params![key]).unwrap();organization::ensure_profile(&c,key).unwrap();}
    c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'ready')",params![id,r.to_string()]).unwrap();
    c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'ready')",params![peer,other.to_string()]).unwrap();
    let ep=profile_endpoint("127.0.0.1",22,"fixture-user").unwrap();let default=SshSettings::default();let rev=organization::rev(&c).unwrap();
    assert_eq!(direct_reference(&c,&id,&ep,"fixture-user",rev,&default).unwrap(),(r,rev));
    assert_eq!(direct_reference(&c,&peer,&ep,"fixture-user",rev,&default).unwrap().0,other);
    assert!(direct_reference(&c,&id,&ep,"fixture-user",rev+1,&default).is_err());
    let changed=SshSettings{term:"vt100".into(),..default.clone()};
    super::super::inheritance::set(&c,None,Some(changed.clone())).unwrap();organization::bump(&c).unwrap();
    let now=organization::rev(&c).unwrap();
    assert!(direct_reference(&c,&id,&ep,"fixture-user",rev,&changed).is_err());
    assert!(direct_reference(&c,&id,&ep,"fixture-user",now,&default).is_err());
    assert_eq!(direct_reference(&c,&id,&ep,"fixture-user",now,&changed).unwrap().0,r);
    c.execute("INSERT INTO profile_settings VALUES(?1,'xterm',12,0,0,'modern')",params![id]).unwrap();
    organization::bump(&c).unwrap();let now=organization::rev(&c).unwrap();
    let own=SshSettings{term:"xterm".into(),connect_timeout_seconds:12,keepalive_seconds:0,idle_timeout_seconds:0,algorithm_policy:"modern".into()};
    assert!(direct_reference(&c,&id,&ep,"fixture-user",now,&changed).is_err());
    assert_eq!(direct_reference(&c,&id,&ep,"fixture-user",now,&own).unwrap().0,r);
    assert!(direct_reference(&c,&id,&ep,"wrong-user",now,&own).is_err());
    c.execute("INSERT INTO profile_credential_rotation VALUES(?1,?2,?3,'pending_new')",params![id,r.to_string(),Uuid::new_v4().to_string()]).unwrap();
    assert!(direct_reference(&c,&id,&ep,"fixture-user",now,&own).is_err());
 }
 #[test] fn bound_reference_rejects_stale_and_unsettled_metadata(){
    let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();
    let id=Uuid::new_v4().to_string();let sibling=Uuid::new_v4().to_string();let old=Uuid::new_v4();let new=Uuid::new_v4();
    for key in [&id,&sibling]{c.execute("INSERT INTO profiles VALUES(?1,'demo','127.0.0.1',22,'fixture-user')",params![key]).unwrap();organization::ensure_profile(&c,key).unwrap();}
    let ep=profile_endpoint("127.0.0.1",22,"fixture-user").unwrap();
    assert!(bound_reference(&c,&id,&ep,"fixture-user",None).is_err());
    c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![id,old.to_string()]).unwrap();
    assert!(bound_reference(&c,&id,&ep,"fixture-user",None).is_err());
    c.execute("UPDATE profile_credentials SET state='ready' WHERE profile_id=?1",params![id]).unwrap();
    let receipt=bound_reference(&c,&id,&ep,"fixture-user",None).unwrap();assert_eq!(receipt.0,old);
    assert_eq!(bound_reference(&c,&id,&ep,"fixture-user",Some(receipt)).unwrap(),receipt);
    assert!(bound_reference(&c,&sibling,&ep,"fixture-user",Some(receipt)).is_err());
    assert!(bound_reference(&c,&id,&ep,"other-user",Some(receipt)).is_err());
    assert!(bound_reference(&c,&id,&profile_endpoint("127.0.0.1",23,"fixture-user").unwrap(),"fixture-user",Some(receipt)).is_err());
    assert!(bound_reference(&c,&id,&ep,"fixture-user",Some((old,receipt.1+1))).is_err());
    for phase in ["pending_new","cleanup_new","cleanup_old"]{
        c.execute("INSERT INTO profile_credential_rotation VALUES(?1,?2,?3,?4)",params![id,old.to_string(),new.to_string(),phase]).unwrap();
        assert!(bound_reference(&c,&id,&ep,"fixture-user",Some(receipt)).is_err());
        c.execute("DELETE FROM profile_credential_rotation WHERE profile_id=?1",params![id]).unwrap();
    }
    c.execute("UPDATE profile_credentials SET reference=?2 WHERE profile_id=?1",params![id,new.to_string()]).unwrap();
    assert!(bound_reference(&c,&id,&ep,"fixture-user",Some(receipt)).is_err());
    assert_eq!(bound_reference(&c,&id,&ep,"fixture-user",None).unwrap().0,new);
    c.execute("UPDATE profile_credentials SET state='delete_pending' WHERE profile_id=?1",params![id]).unwrap();
    assert!(bound_reference(&c,&id,&ep,"fixture-user",None).is_err());
 }
 #[test] fn metadata_reference_only_and_identity_guard(){let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();let id=Uuid::new_v4().to_string();let r=Uuid::new_v4().to_string();c.execute("INSERT INTO profiles VALUES(?1,'demo','127.0.0.1',22,'fixture-user')",params![id]).unwrap();organization::ensure_profile(&c,&id).unwrap();c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![id,r]).unwrap();assert!(schema_safe(&c).unwrap());assert_eq!(state(&c,&id).unwrap(),"pending");assert!(c.execute("UPDATE profiles SET host='127.0.0.2' WHERE id=?1",params![id]).is_err());assert!(c.execute("DELETE FROM profiles WHERE id=?1",params![id]).is_err());assert!(c.execute("UPDATE profile_credentials SET state='bad'",[]).is_err());let profile=super::super::list(&c).unwrap().remove(0);assert_eq!(profile.credential_state,"pending");let encoded=serde_json::to_string(&profile).unwrap();assert!(!encoded.contains(&r));assert!(!encoded.contains("reference"));assert!(same(&c,&id,&profile_endpoint("127.0.0.1",22,"fixture-user").unwrap(),"fixture-user").unwrap());assert!(!same(&c,&id,&profile_endpoint("127.0.0.1",23,"fixture-user").unwrap(),"fixture-user").unwrap());c.execute("DELETE FROM profile_credentials WHERE profile_id=?1",params![id]).unwrap();c.execute("DELETE FROM profiles WHERE id=?1",params![id]).unwrap();}
}
