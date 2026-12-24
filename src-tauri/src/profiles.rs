// Bounded local-only saved SSH profile metadata. Never stores authentication
// material, real endpoints, local user path or arbitrary configuration blobs.
use std::{path::PathBuf,sync::Mutex};
use rusqlite::{Connection,params,OptionalExtension,TransactionBehavior};
use serde::{Serialize,Deserialize};
use tauri::{State,WebviewWindow};
use uuid::Uuid;
use super::{source,selftest_port,SshSettings};
use super::connection_boundary::profile_endpoint;
const CAP:i64=64;
pub(crate) mod organization;
mod inheritance;
pub(crate) mod recent;
pub(crate) mod sftp;
pub(crate) mod sftp_navigation;
pub(crate) mod serial;
pub(crate) mod terminal;
pub(crate) mod credentials;
pub(crate) mod snippets;
pub(crate) mod openssh_import;
pub(crate) mod workspaces;
#[derive(Clone,Serialize)]
pub struct Profile{id:String,name:String,host:String,port:u16,username:String,settings:SshSettings,#[serde(rename="settingsSource")] settings_source:String,sftp:Option<sftp::SavedSftp>,#[serde(rename="terminalAppearance")]terminal_appearance:terminal::ProfileAppearance,#[serde(rename="credentialState")] credential_state:String}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ProfileInput{id:Option<String>,name:String,host:String,port:u16,username:String,#[serde(default)] settings:Option<SshSettings>,#[serde(default)] inherit_settings:bool,#[serde(default)] expected_revision:Option<i64>,#[serde(default)] terminal_appearance:Option<terminal::ProfileAppearance>,#[serde(default)] tags:Option<Vec<String>>,#[serde(default)] annotation_color:Option<AnnotationColorInput>,#[serde(default)] preserve_identity:bool,#[serde(default,deserialize_with="explicit_sftp_override")] sftp_override:Option<Option<sftp::SftpInput>>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AnnotationColorInput{#[serde(deserialize_with="explicit_color")] color:Option<String>}
fn explicit_color<'de,D:serde::Deserializer<'de>>(d:D)->Result<Option<String>,D::Error>{Option::<String>::deserialize(d)}
fn explicit_sftp_override<'de,D:serde::Deserializer<'de>>(d:D)->Result<Option<Option<sftp::SftpInput>>,D::Error>{Option::<sftp::SftpInput>::deserialize(d).map(Some)}
pub struct ProfileStore{conn:Mutex<Connection>,path:PathBuf}
impl ProfileStore{
    pub fn new(path:PathBuf)->Result<Self,String>{
        let conn=Connection::open(&path).map_err(|_|"profile storage unavailable")?;
        migrate(&conn)?;
        Ok(Self{conn:Mutex::new(conn),path})
    }
}
fn migrate(conn:&Connection)->Result<(),String>{
    conn.execute_batch("PRAGMA foreign_keys=ON;
        CREATE TABLE IF NOT EXISTS profiles (id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,host TEXT NOT NULL,port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),username TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS profile_settings (
          profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,
          term TEXT NOT NULL CHECK(term IN ('xterm-256color','xterm','vt100','vt220','linux')),
          connect_timeout_seconds INTEGER NOT NULL CHECK(connect_timeout_seconds BETWEEN 3 AND 120),
          keepalive_seconds INTEGER NOT NULL CHECK(keepalive_seconds=0 OR keepalive_seconds BETWEEN 5 AND 300),
          idle_timeout_seconds INTEGER NOT NULL CHECK(idle_timeout_seconds=0 OR idle_timeout_seconds BETWEEN 10 AND 3600),
          algorithm_policy TEXT NOT NULL CHECK(algorithm_policy IN ('modern','curve25519-ed25519-aead','curve25519-ed25519-ctr-sha2')));
        ").map_err(|_|"profile schema unavailable")?;
    migrate_profile_identity(conn)?;
    organization::migrate(conn)?;
    inheritance::migrate(conn)?;
    recent::migrate(conn)?;
    sftp::migrate(conn)?;sftp_navigation::migrate(conn)?;
    serial::migrate(conn)?;
    terminal::migrate(conn)?;credentials::migrate(conn)?;snippets::migrate(conn)?;workspaces::migrate(conn)?;
    Ok(())
}
fn migrate_profile_identity(conn:&Connection)->Result<(),String>{
    let unique:i64=conn.query_row("SELECT count(*) FROM pragma_index_list('profiles') WHERE origin='u'",[],|r|r.get(0)).map_err(|_|"profile index review failed")?;
    if unique==0{return Ok(())}
    let legacy:i64=conn.query_row("SELECT count(*) FROM pragma_index_list('profiles') l WHERE l.origin='u' AND (SELECT group_concat(name,',') FROM pragma_index_info(l.name))='host,port,username'",[],|r|r.get(0)).map_err(|_|"profile legacy index review failed")?;
    let unknown:i64=conn.query_row("SELECT count(*) FROM sqlite_master WHERE tbl_name='profiles' AND ((type='index' AND sql IS NOT NULL) OR (type='trigger' AND name<>'profile_credential_identity_guard'))",[],|r|r.get(0)).map_err(|_|"profile schema review failed")?;
    if unique!=1||legacy!=1||unknown!=0{return Err("unknown profile schema; migration refused".into())}
    let trigger:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='trigger' AND name='profile_credential_identity_guard' AND tbl_name='profiles')",[],|r|r.get(0)).map_err(|_|"profile trigger review failed")?;
    conn.pragma_update(None,"foreign_keys",false).map_err(|_|"profile migration foreign key setup failed")?;
    let result=(||->Result<(),String>{
        conn.execute_batch("BEGIN IMMEDIATE; CREATE TABLE profiles_new_identity (id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,host TEXT NOT NULL,port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),username TEXT NOT NULL);
        INSERT INTO profiles_new_identity(rowid,id,name,host,port,username) SELECT rowid,id,name,host,port,username FROM profiles;
        DROP TABLE profiles; ALTER TABLE profiles_new_identity RENAME TO profiles;").map_err(|_|"profile identity migration failed")?;
        if trigger{credentials::migrate(conn)?;}
        let bad:bool=conn.query_row("SELECT EXISTS(SELECT 1 FROM pragma_foreign_key_check)",[],|r|r.get(0)).map_err(|_|"profile migration integrity check failed")?;
        if bad{return Err("profile migration foreign key mismatch".into())}
        conn.execute_batch("COMMIT").map_err(|_|"profile migration commit failed".into())
    })();
    if result.is_err(){let _=conn.execute_batch("ROLLBACK");}
    conn.pragma_update(None,"foreign_keys",true).map_err(|_|"profile foreign key restore failed")?;
    result
}
const SELECT_PROFILE:&str="SELECT p.id,p.name,p.host,p.port,p.username,
    COALESCE(s.term,'xterm-256color'),COALESCE(s.connect_timeout_seconds,15),
    COALESCE(s.keepalive_seconds,20),COALESCE(s.idle_timeout_seconds,0),COALESCE(s.algorithm_policy,'modern'),s.profile_id IS NOT NULL
    FROM profiles p LEFT JOIN profile_settings s ON p.id=s.profile_id";
fn row(r:&rusqlite::Row<'_>)->rusqlite::Result<Profile>{Ok(Profile{id:r.get(0)?,name:r.get(1)?,host:r.get(2)?,port:r.get(3)?,username:r.get(4)?,settings:SshSettings{term:r.get(5)?,connect_timeout_seconds:r.get(6)?,keepalive_seconds:r.get(7)?,idle_timeout_seconds:r.get(8)?,algorithm_policy:r.get(9)?},settings_source:if r.get::<_,bool>(10)?{"profile".into()}else{"inherit".into()},sftp:None,terminal_appearance:terminal::ProfileAppearance::default(),credential_state:"none".into()})}
fn list(conn:&Connection)->Result<Vec<Profile>,String>{
    let sql=format!("{SELECT_PROFILE} ORDER BY p.rowid LIMIT 64");let mut q=conn.prepare(&sql).map_err(|_|"profile query failed")?;
    let mut rows=q.query_map([],row).map_err(|_|"profile query failed")?.collect::<rusqlite::Result<Vec<_>>>().map_err(|_|"profile query failed")?;
    for p in &mut rows{
        let ep=profile_endpoint(&p.host,p.port,&p.username)?;
        if ep.host()!=p.host{return Err("stored profile is not normalized".into())}
        resolve(conn,p)?;p.settings.validate()?;
    }
    Ok(rows)
}
fn resolve(conn:&Connection,p:&mut Profile)->Result<(),String>{
    if p.settings_source!="profile"{let v=inheritance::profile(conn,&p.id)?;p.settings=v.settings;p.settings_source=v.source;}p.sftp=sftp::read(conn,&p.id)?;p.terminal_appearance=terminal::read(conn,&p.id)?;p.credential_state=credentials::state(conn,&p.id)?;Ok(())
}
fn validate(req:ProfileInput)->Result<ProfileInput,String>{
    let ep=profile_endpoint(&req.host,req.port,&req.username)?;
    let normalized=ep.host().to_owned();let trimmed=req.name.trim();let name=if trimmed.is_empty(){normalized.clone()}else{trimmed.to_owned()};
    if name.chars().count()>80||name.len()>320||name.chars().any(|c|c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069)){return Err("invalid profile name".into())}
    if let Some(id)=req.id.as_ref(){Uuid::parse_str(id).map_err(|_|"invalid profile id")?;}
    if let Some(s)=req.settings.as_ref(){s.validate()?;if req.expected_revision.is_none(){return Err("explicit profile settings require catalog revision".into())}}if req.inherit_settings&&(req.settings.is_some()||req.id.is_none()||req.expected_revision.is_none()){return Err("explicit inherit reset requires revision and existing profile".into())}
    if req.terminal_appearance.is_some()&&req.expected_revision.is_none(){return Err("terminal appearance requires catalog revision".into())}
    if (req.tags.is_some()||req.annotation_color.is_some()||req.preserve_identity||req.sftp_override.is_some())&&req.expected_revision.is_none(){return Err("profile metadata requires catalog revision".into())}
    if req.preserve_identity&&req.id.is_none(){return Err("existing saved profile identity required".into())}
    if matches!(req.sftp_override,Some(None))&&req.id.is_none(){return Err("SFTP reset requires existing saved profile".into())}
    let tags=req.tags.as_deref().map(organization::normalize_tags).transpose()?;
    if let Some(color)=req.annotation_color.as_ref(){organization::validate_color(color.color.as_deref())?;}
    Ok(ProfileInput{id:req.id,name,host:normalized,port:req.port,username:req.username,settings:req.settings,inherit_settings:req.inherit_settings,expected_revision:req.expected_revision,terminal_appearance:req.terminal_appearance,tags,annotation_color:req.annotation_color,preserve_identity:req.preserve_identity,sftp_override:req.sftp_override})
}
#[tauri::command]
pub fn profile_list(window:WebviewWindow,state:State<'_,ProfileStore>)->Result<Vec<Profile>,String>{
    source(&window)?;let conn=state.conn.lock().map_err(|_|"profile storage unavailable")?;list(&conn)
}
#[tauri::command]
pub fn profile_save(window:WebviewWindow,state:State<'_,ProfileStore>,req:ProfileInput)->Result<Profile,String>{
    source(&window)?;let mut conn=state.conn.lock().map_err(|_|"profile storage unavailable")?;
    save_profile(&mut conn,req)
}
/// One transaction and revision for metadata, settings, tags, and color. Memo
/// is independently stored and never overwritten by a Properties color edit.
fn save_profile(conn:&mut Connection,req:ProfileInput)->Result<Profile,String>{
    let req=validate(req)?;
    let tx=conn.transaction_with_behavior(TransactionBehavior::Immediate).map_err(|_|"profile transaction unavailable")?;
    if let Some(revision)=req.expected_revision{if organization::rev(&tx)?!=revision{return Err("catalog changed; refresh and review".into())}}let id=match req.id{
        Some(id)=>{
            let identity_changed:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1 AND (host<>?2 OR port<>?3 OR username<>?4))",params![id,req.host,req.port,req.username],|r|r.get(0)).map_err(|_|"profile identity query failed")?;
            if req.preserve_identity&&identity_changed{return Err("saved profile identity changed; review again".into())}
            if identity_changed&&credentials::state(&tx,&id)?!="none"{return Err("Remove the saved credential before changing endpoint or username.".into())}
            let changed=tx.execute("UPDATE profiles SET name=?1,host=?2,port=?3,username=?4 WHERE id=?5",params![req.name,req.host,req.port,req.username,id]).map_err(|_|"profile storage unavailable")?;
            if changed!=1{return Err("unknown profile".into())}if identity_changed{recent::clear(&tx,&id)?;}id
        }
        None=>{
            let count:i64=tx.query_row("SELECT COUNT(*) FROM profiles",[],|r|r.get(0)).map_err(|_|"profile count failed")?;
            if count>=CAP{return Err("profile limit 64 reached".into())}
            let id=Uuid::new_v4().to_string();
            tx.execute("INSERT INTO profiles (id,name,host,port,username) VALUES (?1,?2,?3,?4,?5)",params![id,req.name,req.host,req.port,req.username]).map_err(|_|"profile insert failed")?;id
        }
    };
    // Old callers omitting settings never overwrite saved settings. Existing
    // legacy metadata has implicit defaults until explicitly saved.
    if req.inherit_settings{tx.execute("DELETE FROM profile_settings WHERE profile_id=?1",params![id]).map_err(|_|"profile reset failed")?;}else if let Some(s)=req.settings{
        tx.execute("INSERT INTO profile_settings(profile_id,term,connect_timeout_seconds,keepalive_seconds,idle_timeout_seconds,algorithm_policy) VALUES (?1,?2,?3,?4,?5,?6)
        ON CONFLICT(profile_id) DO UPDATE SET term=excluded.term,connect_timeout_seconds=excluded.connect_timeout_seconds,keepalive_seconds=excluded.keepalive_seconds,idle_timeout_seconds=excluded.idle_timeout_seconds,algorithm_policy=excluded.algorithm_policy",
        params![id,s.term,s.connect_timeout_seconds,s.keepalive_seconds,s.idle_timeout_seconds,s.algorithm_policy]).map_err(|_|"profile settings save failed")?;
    }
    if let Some(v)=req.terminal_appearance.as_ref(){terminal::save(&tx,&id,v)?;}
    organization::ensure_profile(&tx,&id)?;
    if let Some(tags)=req.tags.as_ref(){organization::replace_tags(&tx,&id,tags)?;}
    if let Some(color)=req.annotation_color.as_ref(){organization::set_color(&tx,&id,color.color.as_deref())?;}
    if let Some(override_input)=req.sftp_override{sftp::save(&tx,&id,override_input)?;}
    organization::bump(&tx)?;
    let sql=format!("{SELECT_PROFILE} WHERE p.id=?1");let mut result=tx.query_row(&sql,params![id],row).map_err(|_|"profile readback failed")?;resolve(&tx,&mut result)?;
    tx.commit().map_err(|_|"profile commit failed")?;Ok(result)
}
#[tauri::command]
pub fn profile_delete(window:WebviewWindow,state:State<'_,ProfileStore>,app:State<'_,crate::AppState>,sftp:State<'_,crate::sftp_ipc::scoped::ScopedSftpState>,admin:State<'_,crate::KnownHostsAdmin>,profile_id:String,confirmed:bool,expected_revision:i64)->Result<(),String>{
    source(&window)?;if !confirmed{return Err("explicit profile deletion confirmation required".into())}Uuid::parse_str(&profile_id).map_err(|_|"invalid profile id")?;let _lease=admin.idle_profile_guard(&app,&sftp)?;
    let mut conn=state.conn.lock().map_err(|_|"profile storage unavailable")?;let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate).map_err(|_|"profile transaction unavailable")?;if organization::rev(&tx)?!=expected_revision{return Err("catalog changed; refresh and review".into())}if credentials::state(&tx,&profile_id)?!="none"{return Err("Remove the saved credential before deleting this profile.".into())}let n=tx.execute("DELETE FROM profiles WHERE id=?1",params![profile_id]).map_err(|_|"profile delete failed")?;
    if n!=1{return Err("unknown profile".into())}organization::bump(&tx)?;tx.commit().map_err(|_|"profile delete commit failed")?;Ok(())
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Probe{profiles:Vec<Profile>,schema_safe:bool,synthetic_password_absent:bool,synthetic_key_absent:bool,synthetic_interactive_absent:bool,serial_profiles:Vec<serial::SerialProfile>}
#[tauri::command]
pub fn selftest_profile_probe(window:WebviewWindow,state:State<'_,ProfileStore>)->Result<Probe,String>{
    if selftest_port(window).is_none(){return Err("not in selftest".into())}
    probe_storage(&state)
}
fn probe_storage(state:&ProfileStore)->Result<Probe,String>{
    // Independent reopen of exact app-owned generated DB verifies commit, not
    // just React cache. Never return contents/path of arbitrary files.
    let conn=Connection::open(&state.path).map_err(|_|"profile reopen failed")?;
    let mut q=conn.prepare("PRAGMA table_info(profiles)").map_err(|_|"profile schema probe failed")?;
    let columns=q.query_map([],|r|r.get::<_,String>(1)).map_err(|_|"profile schema probe failed")?.collect::<rusqlite::Result<Vec<_>>>().map_err(|_|"profile schema probe failed")?;
    let mut q2=conn.prepare("PRAGMA table_info(profile_settings)").map_err(|_|"profile settings schema probe failed")?;
    let settings_columns=q2.query_map([],|r|r.get::<_,String>(1)).map_err(|_|"profile settings schema probe failed")?.collect::<rusqlite::Result<Vec<_>>>().map_err(|_|"profile settings schema probe failed")?;
    let schema_safe=columns==["id","name","host","port","username"]&&settings_columns==["profile_id","term","connect_timeout_seconds","keepalive_seconds","idle_timeout_seconds","algorithm_policy"]&&organization::schema_safe(&conn)?&&inheritance::schema_safe(&conn)?&&recent::schema_safe(&conn)?&&sftp::schema_safe(&conn)?&&sftp_navigation::schema_safe(&conn)?&&serial::schema_safe(&conn)?&&terminal::schema_safe(&conn)?&&credentials::schema_safe(&conn)?;
    if std::fs::metadata(&state.path).map_err(|_|"profile test metadata")?.len()>1024*1024{return Err("profile test DB exceeds cap".into())}
    let bytes=std::fs::read(&state.path).map_err(|_|"profile test DB read failed")?;
    let synthetic_password_absent=![b"g03-synthetic-only".as_slice(),b"fixture-only-g04".as_slice()].iter().any(|m|bytes.windows(m.len()).any(|w|w==*m));
    let synthetic_key_absent=![b"g03-synthetic-key-passphrase".as_slice(),b"BEGIN OPENSSH PRIVATE KEY".as_slice()].iter().any(|m|bytes.windows(m.len()).any(|w|w==*m));
    let synthetic_interactive_absent=![b"fixture-interactive-secret".as_slice(),b"fixture-label".as_slice()].iter().any(|m|bytes.windows(m.len()).any(|w|w==*m));
    Ok(Probe{profiles:list(&conn)?,schema_safe,synthetic_password_absent,synthetic_key_absent,synthetic_interactive_absent,serial_profiles:serial::list(&conn)?})
}
#[tauri::command]
pub fn ordinary_probe_profile_probe(window:WebviewWindow,state:State<'_,ProfileStore>)->Result<Probe,String>{
    if super::ordinary_probe_port(window).is_none(){return Err("not ordinary probe".into())}
    probe_storage(&state)
}
#[tauri::command]
pub fn selftest_profile_phase(window:WebviewWindow)->Result<String,String>{
    if selftest_port(window).is_none(){return Err("not in selftest".into())}
    Ok(match std::env::var("TAC_G03_PROFILE_TEST_PHASE").ok().as_deref(){Some("write")=>"write",Some("verify")=>"verify",_=>"single"}.into())
}
#[tauri::command]
pub fn selftest_profile_restart_result(window:WebviewWindow,app:tauri::AppHandle,success:bool,details:String)->Result<(),String>{
    if selftest_profile_phase(window)?!="verify"||details.len()>4096{return Err("not profile restart selftest".into())}
    let path=std::env::var_os("TAC_G03_SELFTEST_EVIDENCE").ok_or("no evidence path")?;
    std::fs::write(path,format!("{}\n{}",if success{"G03 PROFILE RESTART PASS"}else{"G03 PROFILE RESTART FAIL"},details)).map_err(|_|"profile restart evidence write failed")?;app.exit(if success{0}else{1});Ok(())
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn unknown_legacy_profile_index_fails_closed(){
        let c=Connection::open_in_memory().unwrap();c.execute_batch("PRAGMA foreign_keys=ON;CREATE TABLE profiles(id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,host TEXT NOT NULL,port INTEGER NOT NULL,username TEXT NOT NULL,UNIQUE(host,port,username));CREATE INDEX custom_fixture ON profiles(name);INSERT INTO profiles VALUES('old','prev','127.0.0.1',22,'fixture-user');").unwrap();
        assert!(migrate_profile_identity(&c).is_err());assert_eq!(c.query_row("SELECT count(*) FROM profiles",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        assert!(c.execute("INSERT INTO profiles VALUES('copy','copy','127.0.0.1',22,'fixture-user')",[]).is_err());
        assert_eq!(c.query_row("PRAGMA foreign_keys",[],|r|r.get::<_,i64>(0)).unwrap(),1);
    }
    #[test]fn old_identity_schema_preserves_dependent_rows_and_credential_guard(){
        let dir=std::env::temp_dir().join(format!("tac-profile-identity-{}",Uuid::new_v4()));std::fs::create_dir(&dir).unwrap();
        let path=dir.join("generated.sqlite");let c=Connection::open(&path).unwrap();
        c.execute_batch("PRAGMA foreign_keys=ON;CREATE TABLE profiles (id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,host TEXT NOT NULL,port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),username TEXT NOT NULL,UNIQUE(host,port,username));
        CREATE TABLE retained_fixture(id TEXT PRIMARY KEY REFERENCES profiles(id) ON DELETE CASCADE,value TEXT NOT NULL);").unwrap();
        let id=Uuid::new_v4().to_string();let reference=Uuid::new_v4().to_string();
        c.execute("INSERT INTO profiles VALUES(?1,'Original','127.0.0.1',2201,'fixture-user')",params![id]).unwrap();
        c.execute("INSERT INTO retained_fixture VALUES(?1,'retained')",params![id]).unwrap();
        credentials::migrate(&c).unwrap();c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![id,reference]).unwrap();
        migrate(&c).unwrap();migrate(&c).unwrap();assert_eq!(credentials::state(&c,&id).unwrap(),"pending");
        assert!(c.execute("UPDATE profiles SET port=2202 WHERE id=?1",params![id]).is_err());
        let duplicate=Uuid::new_v4().to_string();c.execute("INSERT INTO profiles VALUES(?1,'Copy','127.0.0.1',2201,'fixture-user')",params![duplicate]).unwrap();
        organization::ensure_profile(&c,&duplicate).unwrap();assert_eq!(credentials::state(&c,&duplicate).unwrap(),"none");
        c.execute("UPDATE profiles SET name='Edited' WHERE id=?1",params![duplicate]).unwrap();
        drop(c);let c=Connection::open(&path).unwrap();migrate(&c).unwrap();
        assert_eq!(list(&c).unwrap().len(),2);assert_eq!(c.query_row("SELECT value FROM retained_fixture WHERE id=?1",params![id],|r|r.get::<_,String>(0)).unwrap(),"retained");
        c.execute("DELETE FROM profiles WHERE id=?1",params![duplicate]).unwrap();assert_eq!(list(&c).unwrap()[0].name,"Original");
        assert_eq!(credentials::state(&c,&id).unwrap(),"pending");assert!(c.execute("DELETE FROM profiles WHERE id=?1",params![id]).is_err());
        assert_eq!(c.query_row("PRAGMA foreign_keys",[],|r|r.get::<_,i64>(0)).unwrap(),1);
        drop(c);std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
    }
    fn save_req(id:Option<&str>,rev:Option<i64>,name:&str,port:u16,extra:serde_json::Value)->ProfileInput{
        let mut obj=serde_json::json!({"id":id,"expected_revision":rev,"name":name,"host":"127.0.0.1","port":port,"username":"fixture-user"});
        for (k,v) in extra.as_object().unwrap(){obj.as_object_mut().unwrap().insert(k.clone(),v.clone());}
        serde_json::from_value(obj).unwrap()
    }
    fn stored_tags(c:&Connection,id:&str)->Vec<String>{
        let mut q=c.prepare("SELECT tag FROM profile_tags WHERE profile_id=?1 ORDER BY tag COLLATE NOCASE").unwrap();
        q.query_map(params![id],|r|r.get(0)).unwrap().collect::<rusqlite::Result<Vec<_>>>().unwrap()
    }
    fn stored_note(c:&Connection,id:&str)->(String,Option<String>){
        c.query_row("SELECT note,color FROM profile_annotations WHERE profile_id=?1",params![id],|r|Ok((r.get(0)?,r.get(1)?))).unwrap()
    }
    #[test]fn atomic_profile_tags_color_memo_and_quick_identity(){
        let dir=std::env::temp_dir().join(format!("tac-atomic-profile-{}",Uuid::new_v4()));std::fs::create_dir(&dir).unwrap();let path=dir.join("generated.sqlite");
        let mut c=Connection::open(&path).unwrap();migrate(&c).unwrap();
        let r=organization::rev(&c).unwrap();
        let a=save_profile(&mut c,save_req(None,Some(r),"A",2201,serde_json::json!({"tags":["Lab"," Edge "],"annotation_color":{"color":"amber"}}))).unwrap();
        assert_eq!(organization::rev(&c).unwrap(),r+1);assert_eq!(stored_tags(&c,&a.id),vec!["Edge","Lab"]);
        c.execute("UPDATE profile_annotations SET note='generated memo' WHERE profile_id=?1",params![a.id]).unwrap();organization::bump(&c).unwrap();
        let r=organization::rev(&c).unwrap();
        let b=save_profile(&mut c,save_req(None,Some(r),"B",2201,serde_json::json!({"tags":["Other"]}))).unwrap();assert_ne!(a.id,b.id);
        let fake_ref=Uuid::new_v4().to_string();c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![a.id,fake_ref]).unwrap();organization::bump(&c).unwrap();
        let r=organization::rev(&c).unwrap();
        let quick=save_profile(&mut c,save_req(Some(&a.id),Some(r),"A renamed",2201,serde_json::json!({"preserve_identity":true,"tags":["Quick"],"annotation_color":{"color":"blue"}}))).unwrap();
        assert_eq!(quick.id,a.id);assert_eq!(organization::rev(&c).unwrap(),r+1);assert_eq!(quick.credential_state,"pending");
        assert_eq!(stored_tags(&c,&a.id),vec!["Quick"]);assert_eq!(stored_tags(&c,&b.id),vec!["Other"]);assert_eq!(stored_note(&c,&a.id),("generated memo".into(),Some("blue".into())));
        let r=organization::rev(&c).unwrap();
        for extra in [serde_json::json!({"tags":["same","SAME"]}),serde_json::json!({"tags":["bad,tag"]}),serde_json::json!({"tags":["a","b","c","d","e","f","g","h","i"]}),serde_json::json!({"annotation_color":{"color":"invalid"}})]{
            assert!(save_profile(&mut c,save_req(Some(&a.id),Some(r),"not applied",2201,extra)).is_err());
        }
        assert!(save_profile(&mut c,save_req(Some(&a.id),None,"not applied",2201,serde_json::json!({"tags":[]}))).is_err());
        assert!(save_profile(&mut c,save_req(Some(&a.id),Some(r-1),"not applied",2201,serde_json::json!({"tags":[]}))).is_err());
        assert!(save_profile(&mut c,save_req(Some(&a.id),Some(r),"not applied",2202,serde_json::json!({"preserve_identity":true,"tags":[]}))).is_err());
        assert!(save_profile(&mut c,save_req(Some(&a.id),Some(r),"not applied",2202,serde_json::json!({"tags":[]}))).is_err());
        assert!(save_profile(&mut c,save_req(None,Some(r),"not applied",2201,serde_json::json!({"preserve_identity":true}))).is_err());
        assert!(save_profile(&mut c,save_req(Some(&b.id),Some(r),"not applied",2202,serde_json::json!({"preserve_identity":true,"tags":[]}))).is_err());
        assert_eq!(organization::rev(&c).unwrap(),r);assert_eq!(stored_tags(&c,&a.id),vec!["Quick"]);assert_eq!(list(&c).unwrap().iter().find(|x|x.id==a.id).unwrap().name,"A renamed");
        assert!(serde_json::from_value::<ProfileInput>(serde_json::json!({"id":a.id,"expected_revision":r,"name":"missing color","host":"127.0.0.1","port":2201,"username":"fixture-user","annotation_color":{}})).is_err());
        // Failure after metadata UPDATE and tag DELETE must roll back all changes.
        c.execute_batch("CREATE TRIGGER fixture_tag_abort BEFORE INSERT ON profile_tags WHEN NEW.tag='Rollback' BEGIN SELECT RAISE(ABORT,'fixture rollback'); END;").unwrap();
        let mut fail=save_req(Some(&b.id),Some(r),"B not applied",2203,serde_json::json!({"tags":["Rollback"],"annotation_color":{"color":"violet"}}));let mut settings=SshSettings::default();settings.term="vt100".into();fail.settings=Some(settings);
        assert!(save_profile(&mut c,fail).is_err());assert_eq!(organization::rev(&c).unwrap(),r);
        let original=list(&c).unwrap().into_iter().find(|x|x.id==b.id).unwrap();assert_eq!(original.name,"B");assert_eq!(original.port,2201);assert_eq!(original.settings,SshSettings::default());assert_eq!(stored_tags(&c,&b.id),vec!["Other"]);
        c.execute_batch("DROP TRIGGER fixture_tag_abort;").unwrap();drop(c);
        let mut c=Connection::open(&path).unwrap();migrate(&c).unwrap();assert_eq!(stored_note(&c,&a.id),("generated memo".into(),Some("blue".into())));assert_eq!(stored_tags(&c,&a.id),vec!["Quick"]);
        let r=organization::rev(&c).unwrap();save_profile(&mut c,save_req(Some(&a.id),Some(r),"A again",2201,serde_json::json!({}))).unwrap();assert_eq!(stored_tags(&c,&a.id),vec!["Quick"]);assert_eq!(stored_note(&c,&a.id).1.as_deref(),Some("blue"));
        let r=organization::rev(&c).unwrap();save_profile(&mut c,save_req(Some(&a.id),Some(r),"A again",2201,serde_json::json!({"tags":[],"annotation_color":{"color":null}}))).unwrap();
        assert!(stored_tags(&c,&a.id).is_empty());assert_eq!(stored_note(&c,&a.id),("generated memo".into(),None));assert_eq!(stored_tags(&c,&b.id),vec!["Other"]);
        drop(c);std::fs::remove_file(path).unwrap();std::fs::remove_dir(dir).unwrap();
    }
    #[test]fn atomic_sftp_override_reset_preserve_and_rollback(){
        let mut c=Connection::open_in_memory().unwrap();migrate(&c).unwrap();
        let ep=serde_json::json!({"host":"127.0.0.1","port":2202,"username":"g04_synthetic"});
        let rev=organization::rev(&c).unwrap();
        let a=save_profile(&mut c,save_req(None,Some(rev),"A",2201,serde_json::json!({"sftp_override":ep,"tags":["Lab"],"annotation_color":{"color":"amber"}}))).unwrap();
        let first=a.sftp.clone().unwrap();assert_eq!(first.port,2202);assert_eq!(organization::rev(&c).unwrap(),rev+1);
        let rev=organization::rev(&c).unwrap();
        let b=save_profile(&mut c,save_req(None,Some(rev),"B",2201,serde_json::json!({"sftp_override":ep}))).unwrap();
        let other=b.sftp.clone().unwrap();assert_ne!(other.generation,first.generation);
        let bind_a=sftp_navigation::Binding{id:a.id.clone(),generation:first.generation.clone()};let bind_b=sftp_navigation::Binding{id:b.id.clone(),generation:other.generation.clone()};let nav_a=sftp_navigation::apply(&mut c,&bind_a,&Uuid::nil().to_string(),sftp_navigation::LocationEdit::BookmarkCurrent,Some("/fixture/a"),true).unwrap();let nav_b=sftp_navigation::apply(&mut c,&bind_b,&Uuid::nil().to_string(),sftp_navigation::LocationEdit::BookmarkCurrent,Some("/fixture/b"),true).unwrap();
        let fake_ref=Uuid::new_v4().to_string();c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![a.id,fake_ref]).unwrap();
        c.execute("UPDATE profile_annotations SET note='generated memo' WHERE profile_id=?1",params![a.id]).unwrap();organization::bump(&c).unwrap();
        let rev=organization::rev(&c).unwrap();
        for extra in [serde_json::json!({"sftp_override":{"host":"https://invalid","port":22,"username":"g04_synthetic"},"tags":["Changed"]}),serde_json::json!({"sftp_override":{"host":"127.0.0.1","port":0,"username":"g04_synthetic"}})] {
            assert!(save_profile(&mut c,save_req(Some(&a.id),Some(rev),"not applied",2201,extra)).is_err());
        }
        assert!(save_profile(&mut c,save_req(Some(&a.id),None,"not applied",2201,serde_json::json!({"sftp_override":null}))).is_err());
        assert!(save_profile(&mut c,save_req(Some(&a.id),Some(rev-1),"not applied",2201,serde_json::json!({"sftp_override":null}))).is_err());
        assert!(save_profile(&mut c,save_req(None,Some(rev),"not applied",2201,serde_json::json!({"sftp_override":null}))).is_err());
        assert_eq!(organization::rev(&c).unwrap(),rev);assert_eq!(sftp::read(&c,&a.id).unwrap(),Some(first.clone()));assert_eq!(stored_tags(&c,&a.id),vec!["Lab"]);
        let omitted=save_profile(&mut c,save_req(Some(&a.id),Some(rev),"A renamed",2201,serde_json::json!({}))).unwrap();
        assert_eq!(omitted.sftp,Some(first.clone()));assert_eq!(omitted.credential_state,"pending");assert_eq!(stored_note(&c,&a.id),("generated memo".into(),Some("amber".into())));
        let rev=organization::rev(&c).unwrap();
        c.execute_batch("CREATE TRIGGER fixture_reset_abort BEFORE DELETE ON profile_sftp BEGIN SELECT RAISE(ABORT,'fixture rollback'); END;").unwrap();
        assert!(save_profile(&mut c,save_req(Some(&a.id),Some(rev),"not applied",2201,serde_json::json!({"sftp_override":null,"tags":["Changed"]}))).is_err());
        assert_eq!(organization::rev(&c).unwrap(),rev);assert_eq!(stored_tags(&c,&a.id),vec!["Lab"]);assert_eq!(sftp::read(&c,&a.id).unwrap(),Some(first));
        assert_eq!(sftp_navigation::read(&c,&bind_a).unwrap(),nav_a);assert_eq!(sftp_navigation::read(&c,&bind_b).unwrap(),nav_b);
        c.execute_batch("DROP TRIGGER fixture_reset_abort").unwrap();
        // Reset is strictly metadata for the one selected UUID; credentials, SSH, memo, tags and sibling unchanged.
        let done=save_profile(&mut c,save_req(Some(&a.id),Some(rev),"A renamed",2201,serde_json::json!({"sftp_override":null}))).unwrap();
        assert_eq!(c.query_row("SELECT COUNT(*) FROM profile_sftp_navigation WHERE profile_id=?1",params![a.id],|r|r.get::<_,i64>(0)).unwrap(),0);assert_eq!(sftp_navigation::read(&c,&bind_b).unwrap(),nav_b);assert!(done.sftp.is_none());assert_eq!(done.port,2201);assert_eq!(done.username,"fixture-user");assert_eq!(done.settings,SshSettings::default());assert_eq!(done.credential_state,"pending");
        assert_eq!(stored_note(&c,&a.id),("generated memo".into(),Some("amber".into())));assert_eq!(stored_tags(&c,&a.id),vec!["Lab"]);
        assert_eq!(sftp::read(&c,&b.id).unwrap(),Some(other));assert_eq!(organization::rev(&c).unwrap(),rev+1);
        assert!(serde_json::from_value::<ProfileInput>(serde_json::json!({"id":a.id,"name":"A","host":"127.0.0.1","port":2201,"username":"fixture-user","expected_revision":rev+1,"sftp_override":{}})).is_err());
    }
    #[test]fn legacy_schema_migration_defaults_and_cascade(){
        let conn=Connection::open_in_memory().unwrap();
        conn.execute_batch("CREATE TABLE profiles (id TEXT PRIMARY KEY NOT NULL,name TEXT NOT NULL,host TEXT NOT NULL,port INTEGER NOT NULL,username TEXT NOT NULL,UNIQUE(host,port,username));
        INSERT INTO profiles VALUES ('legacy-id','legacy','127.0.0.1',22,'fixture-user');").unwrap();
        migrate(&conn).unwrap();migrate(&conn).unwrap();
        let p=list(&conn).unwrap().remove(0);
        assert_eq!(p.id,"legacy-id");assert_eq!(p.settings,SshSettings::default());
        conn.execute("INSERT INTO profile_settings VALUES ('legacy-id','vt100',30,0,120,'curve25519-ed25519-ctr-sha2')",[]).unwrap();
        assert_eq!(list(&conn).unwrap()[0].settings.term,"vt100");
        assert!(conn.execute("UPDATE profile_settings SET algorithm_policy='ssh-rsa'",[]).is_err());
        conn.execute("DELETE FROM profiles WHERE id='legacy-id'",[]).unwrap();
        assert_eq!(conn.query_row("SELECT COUNT(*) FROM profile_settings",[],|r|r.get::<_,i64>(0)).unwrap(),0);
    }
}