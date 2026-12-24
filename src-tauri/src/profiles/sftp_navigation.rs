 //! Bounded saved SFTP remote-location metadata. No credentials, local paths,
 //! renderer-supplied path or connection operations. The caller keeps exact
 //! owner/lease and current native page epoch in the SFTP registry.
use super::*;
use tac_ssh_core::Endpoint;
use tac_sftp_core::RemotePath;
const MAX_BOOKMARKS:usize=16;
const MAX_JSON:usize=24*1024;
fn db<T>(r:rusqlite::Result<T>)->Result<T,String>{r.map_err(|_|"SFTP location storage failed".into())}
pub(super) fn migrate(c:&Connection)->Result<(),String>{db(c.execute_batch("CREATE TABLE IF NOT EXISTS profile_sftp_navigation(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profile_sftp(profile_id) ON DELETE CASCADE,generation TEXT NOT NULL,state_json TEXT NOT NULL CHECK(length(state_json)<=24576));"))}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Bookmark{pub id:String,pub path:String}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct Locations{pub revision:String,pub initial:Option<String>,pub last:Option<String>,pub remember_last:bool,pub bookmarks:Vec<Bookmark>}
impl Default for Locations{fn default()->Self{Self{revision:Uuid::nil().to_string(),initial:None,last:None,remember_last:false,bookmarks:vec![]}}}
#[derive(Clone,Deserialize)]
#[serde(tag="kind",rename_all="camelCase",deny_unknown_fields)]
pub(crate) enum LocationEdit{BookmarkCurrent,InitialCurrent,ClearInitial,RemoveBookmark{id:String},RememberLast{enabled:bool},ClearLast}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase",deny_unknown_fields)]
pub(crate) enum Destination{Initial,Last,Bookmark{id:String}}
#[derive(Clone,Debug,PartialEq,Eq)]
pub(crate) struct Binding{pub id:String,pub generation:String}
impl Binding{
 pub fn from_profile_ref(s:&str)->Result<Self,String>{
  let mut parts=s.split(':');if parts.next()!=Some("saved"){return Err("saved SFTP profile required".into())}
  let id=parts.next().ok_or("saved SFTP profile required")?;let generation=parts.next().ok_or("saved SFTP generation required")?;
  if parts.next().is_some()||Uuid::parse_str(id).is_err()||Uuid::parse_str(generation).is_err(){return Err("invalid saved SFTP binding".into())}
  Ok(Self{id:id.into(),generation:generation.into()})
 }
}
/// Only exact native UTF-8 path captured before rendering. Unsafe, lossy,
/// escaped, control/bidi and excessive-depth paths are never persisted.
pub(crate) fn exact_path(p:&RemotePath)->Option<String>{
 let s=std::str::from_utf8(p.as_bytes()).ok()?;
 if s.chars().any(|c|c.is_control()||matches!(c,'\u{fffd}'|'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){return None}
 if s.split('/').count()>32{return None}
 Some(s.to_owned())
}
fn validate(s:&str)->Result<RemotePath,String>{let p=RemotePath::absolute(s.as_bytes()).map_err(|_|"invalid saved remote location")?;if exact_path(&p).as_deref()!=Some(s){return Err("invalid saved remote location".into())}Ok(p)}
fn validate_view(v:&Locations)->Result<(),String>{
 Uuid::parse_str(&v.revision).map_err(|_|"invalid SFTP location revision")?;
 if v.bookmarks.len()>MAX_BOOKMARKS{return Err("SFTP bookmark cap exceeded".into())}
 let mut ids=std::collections::HashSet::new();let mut paths=std::collections::HashSet::new();
 for b in &v.bookmarks{Uuid::parse_str(&b.id).map_err(|_|"invalid bookmark id")?;validate(&b.path)?;if !ids.insert(&b.id)||!paths.insert(&b.path){return Err("duplicate SFTP bookmark".into())}}
 if let Some(p)=&v.initial{validate(p)?;}if let Some(p)=&v.last{validate(p)?;}
 Ok(())
}
fn bound(c:&Connection,b:&Binding,ep:&Endpoint,user:&str)->Result<(),String>{
 let v=sftp::read(c,&b.id)?.ok_or("saved SFTP profile absent")?;
 if v.generation!=b.generation||v.host!=ep.host()||v.port!=ep.port()||v.username!=user{return Err("saved SFTP binding changed; reopen".into())} Ok(())
}
// Caller holds the profile-store mutex first, then registry lease guard;
// this avoids reversing existing profile/folder transaction lock ordering.
pub(crate) fn with_bound<R>(store:&ProfileStore,b:&Binding,ep:&Endpoint,user:&str,run:impl FnOnce(&mut Connection)->Result<R,String>)->Result<R,String>{
 let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;bound(&c,b,ep,user)?;run(&mut c)
}
pub(crate) fn read(c:&Connection,b:&Binding)->Result<Locations,String>{
 let row=db(c.query_row("SELECT generation,state_json FROM profile_sftp_navigation WHERE profile_id=?1",params![b.id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional())?;
 let Some((generation,s))=row else{return Ok(Locations::default())};
 if generation!=b.generation{return Ok(Locations::default())}
 if s.len()>MAX_JSON{return Err("saved SFTP location size invalid".into())}
 let v:Locations=serde_json::from_str(&s).map_err(|_|"invalid SFTP location metadata")?;validate_view(&v)?;Ok(v)
}
fn write(c:&Connection,b:&Binding,v:&mut Locations)->Result<(),String>{
 v.revision=Uuid::new_v4().to_string();validate_view(v)?;
 let json=serde_json::to_string(v).map_err(|_|"SFTP location encoding failed")?;
 if json.len()>MAX_JSON{return Err("SFTP location size cap".into())}
 db(c.execute("INSERT INTO profile_sftp_navigation(profile_id,generation,state_json) VALUES(?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET generation=excluded.generation,state_json=excluded.state_json",params![b.id,b.generation,json]))?;Ok(())
}
pub(crate) fn apply(c:&mut Connection,b:&Binding,expected:&str,edit:LocationEdit,exact_current:Option<&str>,confirmed:bool)->Result<Locations,String>{
 if !confirmed||Uuid::parse_str(expected).is_err(){return Err("explicit SFTP location confirmation required".into())}
 let tx=db(c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate))?;let mut v=read(&tx,b)?;
 if v.revision!=expected{return Err("SFTP locations changed; refresh".into())}
 let current=||->Result<String,String>{let p=exact_current.ok_or("current remote path is not exactly representable")?;validate(p)?;Ok(p.to_owned())};
 match edit{
  LocationEdit::BookmarkCurrent=>{let p=current()?;if v.bookmarks.iter().any(|x|x.path==p){return Err("location already bookmarked".into())}if v.bookmarks.len()>=MAX_BOOKMARKS{return Err("SFTP bookmark cap reached".into())}v.bookmarks.push(Bookmark{id:Uuid::new_v4().to_string(),path:p})},
  LocationEdit::InitialCurrent=>v.initial=Some(current()?),
  LocationEdit::ClearInitial=>v.initial=None,
  LocationEdit::RemoveBookmark{id}=>{Uuid::parse_str(&id).map_err(|_|"invalid bookmark")?;let n=v.bookmarks.len();v.bookmarks.retain(|x|x.id!=id);if n==v.bookmarks.len(){return Err("stale bookmark".into())}},
  LocationEdit::RememberLast{enabled}=>{v.remember_last=enabled;if enabled{v.last=Some(current()?)}},
  LocationEdit::ClearLast=>{v.last=None;v.remember_last=false}
 }
 write(&tx,b,&mut v)?;db(tx.commit())?;Ok(v)
}
pub(crate) fn remember(c:&mut Connection,b:&Binding,path:Option<&str>)->Result<Locations,String>{
 let snapshot=read(c,b)?;if !snapshot.remember_last||path.is_none()||snapshot.last.as_deref()==path{return Ok(snapshot)}
 let tx=db(c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate))?;let mut v=read(&tx,b)?;
 if v.remember_last{if let Some(p)=path{validate(p)?;if v.last.as_deref()!=Some(p){v.last=Some(p.to_owned());write(&tx,b,&mut v)?;}}}
 db(tx.commit())?;Ok(v)
}
pub(crate) fn resolve(c:&Connection,b:&Binding,expected:&str,which:Destination)->Result<RemotePath,String>{
 let v=read(c,b)?;if v.revision!=expected{return Err("SFTP locations changed; refresh".into())}
 let path=match which{Destination::Initial=>v.initial,Destination::Last=>v.last,Destination::Bookmark{id}=>v.bookmarks.into_iter().find(|x|x.id==id).map(|x|x.path)}.ok_or("saved SFTP location absent")?;
 validate(&path)
}
pub(super) fn schema_safe(c:&Connection)->Result<bool,String>{let mut q=db(c.prepare("PRAGMA table_info(profile_sftp_navigation)"))?;let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;Ok(cols==["profile_id","generation","state_json"])}
#[cfg(test)]mod tests{
 use super::*;
 fn setup()->(Connection,Binding){let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();let id=Uuid::new_v4().to_string();let generation=Uuid::new_v4().to_string();c.execute("INSERT INTO profiles VALUES(?1,'Generated','127.0.0.1',2201,'fixture-user')",params![id]).unwrap();c.execute("INSERT INTO profile_sftp VALUES(?1,'127.0.0.1',2202,'g04_synthetic',?2)",params![id,generation]).unwrap();(c,Binding{id,generation})}
 #[test]fn exact_generated_paths_only(){for s in ["/fixture","/fixture/한글 폴더","/"]{assert!(validate(s).is_ok())}for s in ["../x","/x/../y","/x//y","/x\\y","/x/\u{202e}y","/x/\u{fffd}y","/x/\n","/x/"]{assert!(validate(s).is_err(),"{s:?}")}}
 #[test]fn cas_bookmark_initial_and_opt_in_last(){let(mut c,b)=setup();let v=read(&c,&b).unwrap();assert!(apply(&mut c,&b,&v.revision,LocationEdit::BookmarkCurrent,Some("/fixture"),false).is_err());let v2=apply(&mut c,&b,&v.revision,LocationEdit::BookmarkCurrent,Some("/fixture"),true).unwrap();assert!(apply(&mut c,&b,&v.revision,LocationEdit::InitialCurrent,Some("/fixture"),true).is_err());let v3=apply(&mut c,&b,&v2.revision,LocationEdit::InitialCurrent,Some("/fixture"),true).unwrap();let v4=remember(&mut c,&b,Some("/fixture/nested")).unwrap();assert_eq!(v4,v3);let v5=apply(&mut c,&b,&v4.revision,LocationEdit::RememberLast{enabled:true},Some("/fixture"),true).unwrap();let v6=remember(&mut c,&b,Some("/fixture/nested")).unwrap();assert_ne!(v5.revision,v6.revision);assert_eq!(resolve(&c,&b,&v6.revision,Destination::Last).unwrap().as_bytes(),b"/fixture/nested");assert_eq!(resolve(&c,&b,&v6.revision,Destination::Initial).unwrap().as_bytes(),b"/fixture");assert_eq!(resolve(&c,&b,&v6.revision,Destination::Bookmark{id:v6.bookmarks[0].id.clone()}).unwrap().as_bytes(),b"/fixture");assert!(resolve(&c,&b,&v5.revision,Destination::Last).is_err());assert!(schema_safe(&c).unwrap())}
 #[test]fn changed_generation_and_profile_cascade(){let(mut c,b)=setup();let v=apply(&mut c,&b,&Uuid::nil().to_string(),LocationEdit::BookmarkCurrent,Some("/fixture"),true).unwrap();let g=Uuid::new_v4().to_string();c.execute("UPDATE profile_sftp SET generation=?1 WHERE profile_id=?2",params![g,b.id]).unwrap();let ep=Endpoint::new("127.0.0.1",2202).unwrap();assert!(bound(&c,&b,&ep,"g04_synthetic").is_err());let new=Binding{id:b.id.clone(),generation:g};assert!(bound(&c,&new,&ep,"g04_synthetic").is_ok());assert!(read(&c,&new).unwrap().bookmarks.is_empty());assert!(resolve(&c,&new,&v.revision,Destination::Bookmark{id:v.bookmarks[0].id.clone()}).is_err());c.execute("DELETE FROM profile_sftp WHERE profile_id=?1",params![b.id]).unwrap();assert_eq!(c.query_row("SELECT COUNT(*) FROM profile_sftp_navigation",[],|r|r.get::<_,i64>(0)).unwrap(),0)}
}
