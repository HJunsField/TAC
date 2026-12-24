use super::*;
use std::collections::HashSet;
const COLS:&str="term,connect_timeout_seconds,keepalive_seconds,idle_timeout_seconds,algorithm_policy";
fn db<T>(r:rusqlite::Result<T>)->Result<T,String>{r.map_err(|_|"connection defaults storage unavailable".into())}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Effective{pub settings:SshSettings,pub source:String}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct FolderDefault{pub folder_id:String,pub effective:Effective}
pub(super) fn migrate(conn:&Connection)->Result<(),String>{
 let cols="term TEXT NOT NULL CHECK(term IN ('xterm-256color','xterm','vt100','vt220','linux')),
 connect_timeout_seconds INTEGER NOT NULL CHECK(connect_timeout_seconds BETWEEN 3 AND 120),
 keepalive_seconds INTEGER NOT NULL CHECK(keepalive_seconds=0 OR keepalive_seconds BETWEEN 5 AND 300),
 idle_timeout_seconds INTEGER NOT NULL CHECK(idle_timeout_seconds=0 OR idle_timeout_seconds BETWEEN 10 AND 3600),
 algorithm_policy TEXT NOT NULL CHECK(algorithm_policy IN ('modern','curve25519-ed25519-aead','curve25519-ed25519-ctr-sha2'))";
 let sql=format!("BEGIN IMMEDIATE;
 CREATE TABLE IF NOT EXISTS global_ssh_settings(only_id INTEGER PRIMARY KEY CHECK(only_id=1),{cols});
 CREATE TABLE IF NOT EXISTS folder_ssh_settings(folder_id TEXT PRIMARY KEY NOT NULL REFERENCES profile_folders(id) ON DELETE CASCADE,{cols});COMMIT;");
 if conn.execute_batch(&sql).is_err(){let _=conn.execute_batch("ROLLBACK");return Err("connection defaults migration failed".into())}Ok(())
}
fn load(conn:&Connection,table:&str,id:&str)->Result<Option<SshSettings>,String>{
 let key=match table{"global_ssh_settings"=>"only_id","folder_ssh_settings"=>"folder_id",_=>return Err("unsupported connection defaults scope".into())};
 let sql=format!("SELECT {COLS} FROM {table} WHERE {key}=?1");
 let v=db(conn.query_row(&sql,params![id],|r|Ok(SshSettings{term:r.get(0)?,connect_timeout_seconds:r.get(1)?,keepalive_seconds:r.get(2)?,idle_timeout_seconds:r.get(3)?,algorithm_policy:r.get(4)?})).optional())?;
 if let Some(s)=&v{s.validate()?}Ok(v)
}
pub(super) fn global(conn:&Connection)->Result<Effective,String>{
 Ok(match load(conn,"global_ssh_settings","1")?{Some(settings)=>Effective{settings,source:"global".into()},None=>Effective{settings:SshSettings::default(),source:"builtin".into()}})
}
pub(super) fn folder(conn:&Connection,first:Option<&str>)->Result<Effective,String>{
 let mut next=first.map(str::to_owned);let mut visited=HashSet::new();let mut resolved=None;
 while let Some(id)=next{
  if !visited.insert(id.clone())||visited.len()>8{return Err("invalid inheritance folder chain".into())}
  let parent:Option<String>=db(conn.query_row("SELECT parent_id FROM profile_folders WHERE id=?1",params![id],|r|r.get(0)))?;
  if let Some(settings)=load(conn,"folder_ssh_settings",&id)?{if resolved.is_none(){resolved=Some(Effective{settings,source:id})}}
  next=parent;
 }
 match resolved{Some(v)=>Ok(v),None=>global(conn)}
}
pub(super) fn profile(conn:&Connection,id:&str)->Result<Effective,String>{
 let folder_id:Option<String>=db(conn.query_row("SELECT folder_id FROM profile_organization WHERE profile_id=?1",params![id],|r|r.get(0)))?;
 folder(conn,folder_id.as_deref())
}
pub(super) fn set(conn:&Connection,scope:Option<&str>,settings:Option<SshSettings>)->Result<(),String>{
 let(table,key,id)=match scope{Some(id)=>{Uuid::parse_str(id).map_err(|_|"invalid folder id")?;
  db(conn.query_row("SELECT id FROM profile_folders WHERE id=?1",params![id],|r|r.get::<_,String>(0)))?;
  ("folder_ssh_settings","folder_id",id)},None=>("global_ssh_settings","only_id","1")};
 if let Some(s)=settings{s.validate()?;
  let sql=format!("INSERT INTO {table}({key},{COLS}) VALUES (?1,?2,?3,?4,?5,?6) ON CONFLICT({key}) DO UPDATE SET term=excluded.term,connect_timeout_seconds=excluded.connect_timeout_seconds,keepalive_seconds=excluded.keepalive_seconds,idle_timeout_seconds=excluded.idle_timeout_seconds,algorithm_policy=excluded.algorithm_policy");
  db(conn.execute(&sql,params![id,s.term,s.connect_timeout_seconds,s.keepalive_seconds,s.idle_timeout_seconds,s.algorithm_policy]))?;
 }else{db(conn.execute(&format!("DELETE FROM {table} WHERE {key}=?1"),params![id]))?;}Ok(())
}
pub(super) fn schema_safe(conn:&Connection)->Result<bool,String>{
 for(table,key)in[("global_ssh_settings","only_id"),("folder_ssh_settings","folder_id")]{
  let mut q=db(conn.prepare(&format!("PRAGMA table_info({table})")))?;
  let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;
  let expected=[key,"term","connect_timeout_seconds","keepalive_seconds","idle_timeout_seconds","algorithm_policy"];
  if cols!=expected{return Ok(false)}
 }Ok(true)
}