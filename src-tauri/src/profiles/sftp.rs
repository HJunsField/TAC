//! Explicit nonsecret SFTP connection metadata attached to a saved profile.
//! Independent protocol endpoint and generation; no credentials or local paths.
use super::*;
use tac_ssh_core::Endpoint;
#[derive(Clone,Debug,Serialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub struct SavedSftp{pub host:String,pub port:u16,pub username:String,pub generation:String}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SftpInput{host:String,port:u16,username:String}
fn db<T>(v:rusqlite::Result<T>)->Result<T,String>{v.map_err(|_|"SFTP profile storage failed".into())}
pub(super) fn migrate(c:&Connection)->Result<(),String>{db(c.execute_batch("CREATE TABLE IF NOT EXISTS profile_sftp(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,host TEXT NOT NULL,port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),username TEXT NOT NULL,generation TEXT NOT NULL);"))}
fn validate(host:&str,port:u16,username:&str)->Result<Endpoint,String>{
 let ep=crate::connection_boundary::validated_endpoint(host,port,username)?;
 if crate::FIXTURE_BUILD&&(ep.host()!="127.0.0.1"||username!="g04_synthetic"){return Err("fixture SFTP metadata accepts synthetic loopback identity only".into())}Ok(ep)
}
pub(super) fn read(c:&Connection,id:&str)->Result<Option<SavedSftp>,String>{
 let found=db(c.query_row("SELECT host,port,username,generation FROM profile_sftp WHERE profile_id=?1",params![id],|r|Ok(SavedSftp{host:r.get(0)?,port:r.get(1)?,username:r.get(2)?,generation:r.get(3)?})).optional())?;
 if let Some(v)=&found{if validate(&v.host,v.port,&v.username)?.host()!=v.host||Uuid::parse_str(&v.generation).is_err(){return Err("invalid stored SFTP profile metadata".into())}}Ok(found)
}
pub(super) fn save(c:&Connection,id:&str,input:Option<SftpInput>)->Result<(),String>{
 Uuid::parse_str(id).map_err(|_|"invalid profile identifier")?;
 if !db(c.query_row("SELECT EXISTS(SELECT 1 FROM profiles WHERE id=?1)",params![id],|r|r.get::<_,bool>(0)))?{return Err("unknown profile".into())}
 if let Some(v)=input{let ep=validate(&v.host,v.port,&v.username)?;let generation=Uuid::new_v4().to_string();db(c.execute("INSERT INTO profile_sftp(profile_id,host,port,username,generation) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(profile_id) DO UPDATE SET host=excluded.host,port=excluded.port,username=excluded.username,generation=excluded.generation",params![id,ep.host(),v.port,v.username,generation]))?;}
 else{db(c.execute("DELETE FROM profile_sftp WHERE profile_id=?1",params![id]))?;}Ok(())
}
pub(crate) fn bind(store:&ProfileStore,id:&str,generation:&str,ep:&Endpoint,username:&str)->Result<String,String>{
 Uuid::parse_str(id).map_err(|_|"invalid saved profile id")?;Uuid::parse_str(generation).map_err(|_|"invalid SFTP metadata generation")?;
 let c=store.conn.lock().map_err(|_|"profile storage unavailable")?;
 let v=read(&c,id)?.ok_or("saved SFTP profile absent")?;
 if v.generation!=generation||v.host!=ep.host()||v.port!=ep.port()||v.username!=username{return Err("saved SFTP profile changed; reopen from Home".into())}
 Ok(format!("saved:{id}:{generation}"))
}
pub(super) fn schema_safe(c:&Connection)->Result<bool,String>{let mut q=db(c.prepare("PRAGMA table_info(profile_sftp)"))?;let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;Ok(cols==["profile_id","host","port","username","generation"])}
#[cfg(test)]mod tests{use super::*;#[test]fn metadata_generation_and_cascade(){let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();super::super::migrate(&c).unwrap();let id=Uuid::new_v4().to_string();c.execute("INSERT INTO profiles VALUES (?1,'A','127.0.0.1',2201,'fixture-user')",params![id]).unwrap();let input=||SftpInput{host:"127.0.0.1".into(),port:2202,username:"g04_synthetic".into()};assert!(read(&c,&id).unwrap().is_none());save(&c,&id,Some(input())).unwrap();let first=read(&c,&id).unwrap().unwrap();assert_eq!(first.port,2202);let invalid=SftpInput{host:"https://bad.test".into(),port:2202,username:"g04_synthetic".into()};assert!(save(&c,&id,Some(invalid)).is_err());assert_eq!(read(&c,&id).unwrap().unwrap(),first);save(&c,&id,None).unwrap();save(&c,&id,Some(input())).unwrap();assert_ne!(first.generation,read(&c,&id).unwrap().unwrap().generation);c.execute("DELETE FROM profiles WHERE id=?1",params![id]).unwrap();assert!(read(&c,&id).unwrap().is_none());assert!(schema_safe(&c).unwrap())}}
