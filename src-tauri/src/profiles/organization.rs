
use super::*;
pub(crate) mod reviewed_folder;
use std::collections::{HashMap,HashSet};
const FOLDER_CAP:usize=64;
const MAX_DEPTH:usize=8;
const REV_CAP:i64=9_007_199_254_740_991;
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Folder{id:String,parent_id:Option<String>,name:String,position:i64}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Metadata{profile_id:String,folder_id:Option<String>,favorite:bool,position:i64,tags:Vec<String>,note:String,color:Option<String>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Catalog{revision:i64,profiles:Vec<Profile>,folders:Vec<Folder>,entries:Vec<Metadata>,global_settings:inheritance::Effective,folder_settings:Vec<inheritance::FolderDefault>,recent_revision:i64,recent:Vec<recent::RecentRow>,serial_profiles:Vec<serial::SerialProfile>}
#[derive(Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Request{expected_revision:i64,confirmed:bool,action:Action}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
enum Action{
 CreateFolder{name:String,parent_id:Option<String>},
 RenameFolder{folder_id:String,name:String},
 MoveFolder{folder_id:String,parent_id:Option<String>},
 DeleteFolder{folder_id:String},
 ReorderFolders{parent_id:Option<String>,ids:Vec<String>},
 MoveProfiles{profile_ids:Vec<String>,folder_id:Option<String>},
 ReorderProfiles{folder_id:Option<String>,ids:Vec<String>},
 SetFavorite{profile_id:String,favorite:bool},
 SetTags{profile_id:String,tags:Vec<String>},
 SetAnnotation{profile_id:String,note:String,color:Option<String>},
 SetConnectionDefaults{folder_id:Option<String>,settings:Option<SshSettings>},
 DuplicateProfile{source_profile_id:String,name:String,host:String,port:u16,username:String},
 SetSftp{profile_id:String,settings:Option<sftp::SftpInput>},
 SaveSerial{profile:serial::SerialInput},
 DeleteSerial{profile_id:String,generation:String},
}
fn db<T>(r:rusqlite::Result<T>)->Result<T,String>{r.map_err(|_|"profile organization storage failed".into())}
pub(super) fn migrate(conn:&Connection)->Result<(),String>{
 let result=conn.execute_batch("BEGIN IMMEDIATE;
  CREATE TABLE IF NOT EXISTS profile_folders(id TEXT PRIMARY KEY NOT NULL,parent_id TEXT REFERENCES profile_folders(id) ON DELETE RESTRICT,name TEXT NOT NULL,position INTEGER NOT NULL CHECK(position>=0),CHECK(parent_id IS NULL OR parent_id<>id));
  CREATE UNIQUE INDEX IF NOT EXISTS profile_folder_sibling_name ON profile_folders(COALESCE(parent_id,''),name COLLATE NOCASE);
  CREATE TABLE IF NOT EXISTS profile_organization(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,folder_id TEXT REFERENCES profile_folders(id) ON DELETE RESTRICT,favorite INTEGER NOT NULL CHECK(favorite IN (0,1)),position INTEGER NOT NULL CHECK(position>=0));
  CREATE TABLE IF NOT EXISTS profile_tags(profile_id TEXT NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,tag TEXT NOT NULL,PRIMARY KEY(profile_id,tag));
  CREATE TABLE IF NOT EXISTS profile_annotations(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,note TEXT NOT NULL CHECK(length(note)<=240),color TEXT CHECK(color IS NULL OR color IN ('slate','blue','amber','violet','rose')));
  CREATE TABLE IF NOT EXISTS profile_catalog_revision(only_id INTEGER PRIMARY KEY CHECK(only_id=1),revision INTEGER NOT NULL CHECK(revision>=0));
  INSERT OR IGNORE INTO profile_catalog_revision VALUES (1,0);
  INSERT OR IGNORE INTO profile_organization(profile_id,folder_id,favorite,position) SELECT id,NULL,0,rowid FROM profiles;
  COMMIT;");
 if let Err(_)=result{let _=conn.execute_batch("ROLLBACK");return Err("profile organization migration failed".into())}
 Ok(())
}
pub(super) fn rev(conn:&Connection)->Result<i64,String>{let n=db(conn.query_row("SELECT revision FROM profile_catalog_revision WHERE only_id=1",[],|r|r.get::<_,i64>(0)))?;if !(0..=REV_CAP).contains(&n){return Err("catalog revision invalid".into())}Ok(n)}
pub(super) fn bump(conn:&Connection)->Result<(),String>{let next=rev(conn)?.checked_add(1).filter(|n|*n<=REV_CAP).ok_or("catalog revision exhausted")?;let n=db(conn.execute("UPDATE profile_catalog_revision SET revision=?1 WHERE only_id=1",params![next]))?;if n!=1{return Err("catalog revision unavailable".into())}Ok(())}
fn next_position(conn:&Connection,folder:Option<&str>,is_folder:bool)->Result<i64,String>{
 let sql=if is_folder{"SELECT COALESCE(MAX(position),-1) FROM profile_folders WHERE parent_id IS ?1"}else{"SELECT COALESCE(MAX(position),-1) FROM profile_organization WHERE folder_id IS ?1"};
 db(conn.query_row(sql,params![folder],|r|r.get::<_,i64>(0)))?.checked_add(1).filter(|n|*n<=REV_CAP).ok_or("position limit reached".into())
}
pub(super) fn ensure_profile(conn:&Connection,id:&str)->Result<(),String>{
 let exists=db(conn.query_row("SELECT 1 FROM profile_organization WHERE profile_id=?1",params![id],|r|r.get::<_,i64>(0)).optional())?.is_some();
 if !exists{let pos=next_position(conn,None,false)?;db(conn.execute("INSERT INTO profile_organization VALUES (?1,NULL,0,?2)",params![id,pos]))?;}
 Ok(())
}
fn uuid(s:&str)->Result<(),String>{Uuid::parse_str(s).map(|_|()).map_err(|_|"invalid metadata identifier".into())}
fn name(s:&str,max:usize,tag:bool)->Result<String,String>{
 let v=s.trim();if v.is_empty()||v.chars().count()>max||v.len()>max*4||v.chars().any(|c|c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069)||matches!(c,'/'|'\\')||(tag&&c==',')){return Err("invalid virtual folder/tag label".into())}Ok(v.into())
}
fn folder_list(conn:&Connection)->Result<Vec<Folder>,String>{
 let mut q=db(conn.prepare("SELECT id,parent_id,name,position FROM profile_folders ORDER BY position,id"))?;
 let rows=db(db(q.query_map([],|r|Ok(Folder{id:r.get(0)?,parent_id:r.get(1)?,name:r.get(2)?,position:r.get(3)?})))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if rows.len()>FOLDER_CAP{return Err("folder cap exceeded".into())}
 let map:HashMap<_,_>=rows.iter().map(|f|(f.id.as_str(),f)).collect();let mut labels=HashSet::new();
 for f in &rows{
  uuid(&f.id)?;if name(&f.name,60,false)?!=f.name||f.position>REV_CAP||!labels.insert((f.parent_id.as_deref(),f.name.to_lowercase())){return Err("folder metadata invalid or duplicate".into())}
  let mut cursor=Some(f.id.as_str());let mut visited=HashSet::new();
  while let Some(id)=cursor{if !visited.insert(id)||visited.len()>MAX_DEPTH{return Err("folder cycle or depth limit".into())}cursor=map.get(id).ok_or("unknown folder parent")?.parent_id.as_deref();}
 }
 Ok(rows)
}
fn folder_exists(conn:&Connection,id:Option<&str>)->Result<(),String>{
 if let Some(id)=id{uuid(id)?;if db(conn.query_row("SELECT 1 FROM profile_folders WHERE id=?1",params![id],|r|r.get::<_,i64>(0)).optional())?.is_none(){return Err("unknown folder".into())}}Ok(())
}
fn profile_exists(conn:&Connection,id:&str)->Result<(),String>{uuid(id)?;if db(conn.query_row("SELECT 1 FROM profile_organization WHERE profile_id=?1",params![id],|r|r.get::<_,i64>(0)).optional())?.is_none(){return Err("unknown profile metadata".into())}Ok(())}
pub(super) fn normalize_tags(tags:&[String])->Result<Vec<String>,String>{
 if tags.len()>8{return Err("maximum 8 tags".into())}
 let mut seen=HashSet::new();let mut cleaned=vec![];
 for t in tags{let t=name(t,24,true)?;if !seen.insert(t.to_lowercase()){return Err("duplicate tag".into())}cleaned.push(t)}
 Ok(cleaned)
}
/// Caller owns the transaction and revision bump. Complete validation precedes deletion.
pub(super) fn replace_tags(conn:&Connection,id:&str,tags:&[String])->Result<(),String>{
 profile_exists(conn,id)?;let cleaned=normalize_tags(tags)?;
 db(conn.execute("DELETE FROM profile_tags WHERE profile_id=?1",params![id]))?;
 for t in cleaned{db(conn.execute("INSERT INTO profile_tags VALUES (?1,?2)",params![id,t]))?;}
 Ok(())
}
pub(super) fn validate_color(color:Option<&str>)->Result<(),String>{
 if color.is_some_and(|v|!matches!(v,"slate"|"blue"|"amber"|"violet"|"rose")){return Err("invalid profile color".into())}Ok(())
}
/// Color-only Properties update preserves current memo, including clear color.
pub(super) fn set_color(conn:&Connection,id:&str,color:Option<&str>)->Result<(),String>{
 profile_exists(conn,id)?;validate_color(color)?;
 if let Some(color)=color{
   db(conn.execute("INSERT INTO profile_annotations(profile_id,note,color) VALUES(?1,'',?2) ON CONFLICT(profile_id) DO UPDATE SET color=excluded.color",params![id,color]))?;
 }else{
   db(conn.execute("UPDATE profile_annotations SET color=NULL WHERE profile_id=?1",params![id]))?;
   db(conn.execute("DELETE FROM profile_annotations WHERE profile_id=?1 AND note='' AND color IS NULL",params![id]))?;
 }
 Ok(())
}
fn annotation(note:&str,color:Option<&str>)->Result<(String,Option<String>),String>{
 let n=note.trim();if n.chars().count()>240||n.len()>960||note.chars().any(|c|c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069)){return Err("invalid profile note".into())}
 validate_color(color)?;Ok((n.to_owned(),color.map(str::to_owned)))
}
fn metadata(conn:&Connection)->Result<Vec<Metadata>,String>{
 let mut q=db(conn.prepare("SELECT profile_id,folder_id,favorite,position FROM profile_organization ORDER BY position,profile_id"))?;
 let mut rows=db(db(q.query_map([],|r|Ok(Metadata{profile_id:r.get(0)?,folder_id:r.get(1)?,favorite:r.get(2)?,position:r.get(3)?,tags:vec![],note:String::new(),color:None})))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if rows.len()>CAP as usize{return Err("profile metadata cap exceeded".into())}
 for f in &mut rows{
  if f.position>REV_CAP||f.position<0{return Err("invalid profile position".into())}folder_exists(conn,f.folder_id.as_deref())?;
  let mut tags=db(conn.prepare("SELECT tag FROM profile_tags WHERE profile_id=?1 ORDER BY tag COLLATE NOCASE"))?;
  f.tags=db(db(tags.query_map(params![f.profile_id],|r|r.get::<_,String>(0)))?.collect::<rusqlite::Result<Vec<_>>>())?;
  if let Some((note,color))=db(conn.query_row("SELECT note,color FROM profile_annotations WHERE profile_id=?1",params![f.profile_id],|r|Ok((r.get::<_,String>(0)?,r.get::<_,Option<String>>(1)?))).optional())?{
   let (normalized,checked)=annotation(&note,color.as_deref())?;if normalized!=note||checked!=color{return Err("invalid stored annotation".into())}f.note=note;f.color=color;
  }
  if f.tags.len()>8{return Err("tag limit exceeded".into())}let mut seen=HashSet::new();for t in &f.tags{if name(t,24,true)?!=*t||!seen.insert(t.to_lowercase()){return Err("invalid tag".into())}}
 }
 Ok(rows)
}
fn catalog(conn:&Connection)->Result<Catalog,String>{
 let profiles=list(conn)?;let entries=metadata(conn)?;
 let ids:HashSet<_>=profiles.iter().map(|p|p.id.as_str()).collect();if entries.len()!=profiles.len()||!entries.iter().all(|p|ids.contains(p.profile_id.as_str())){return Err("catalog profile metadata mismatch".into())}
 let folders=folder_list(conn)?;let folder_settings=folders.iter().map(|f|Ok(inheritance::FolderDefault{folder_id:f.id.clone(),effective:inheritance::folder(conn,Some(&f.id))?})).collect::<Result<Vec<_>,String>>()?;let (recent_revision,recent)=recent::snapshot(conn)?;Ok(Catalog{revision:rev(conn)?,profiles,folders,entries,global_settings:inheritance::global(conn)?,folder_settings,recent_revision,recent,serial_profiles:serial::list(conn)?})
}
fn unique_ids(ids:&[String])->Result<(),String>{
 if ids.is_empty()||ids.len()>CAP as usize{return Err("select one or more bounded rows".into())}
 let mut seen=HashSet::new();for id in ids{uuid(id)?;if !seen.insert(id){return Err("duplicate selection".into())}}Ok(())
}
fn order(conn:&Connection,folder:Option<&str>,ids:&[String],is_folder:bool)->Result<(),String>{
 unique_ids(ids)?;folder_exists(conn,folder)?;
 let sql=if is_folder{"SELECT id FROM profile_folders WHERE parent_id IS ?1"}else{"SELECT profile_id FROM profile_organization WHERE folder_id IS ?1"};
 let mut q=db(conn.prepare(sql))?;let current=db(db(q.query_map(params![folder],|r|r.get::<_,String>(0)))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if current.len()!=ids.len()||!current.iter().all(|id|ids.contains(id)){return Err("order must contain exact selected siblings".into())}
 let update=if is_folder{"UPDATE profile_folders SET position=?1 WHERE id=?2"}else{"UPDATE profile_organization SET position=?1 WHERE profile_id=?2"};
 for (pos,id) in ids.iter().enumerate(){db(conn.execute(update,params![pos as i64,id]))?;}Ok(())
}
fn mutate(conn:&mut Connection,request:Request)->Result<Catalog,String>{
 if !request.confirmed{return Err("explicit metadata change confirmation required".into())}
 let tx=db(conn.transaction())?;if rev(&tx)?!=request.expected_revision{return Err("catalog changed; refresh and review".into())}
 match request.action{
 Action::CreateFolder{name:n,parent_id}=>{
  folder_exists(&tx,parent_id.as_deref())?;if folder_list(&tx)?.len()>=FOLDER_CAP{return Err("folder limit 64 reached".into())}
  let n=name(&n,60,false)?;let id=Uuid::new_v4().to_string();let pos=next_position(&tx,parent_id.as_deref(),true)?;
  db(tx.execute("INSERT INTO profile_folders VALUES (?1,?2,?3,?4)",params![id,parent_id,n,pos]))?;
 },
 Action::RenameFolder{folder_id,name:n}=>{folder_exists(&tx,Some(&folder_id))?;let n=name(&n,60,false)?;db(tx.execute("UPDATE profile_folders SET name=?1 WHERE id=?2",params![n,folder_id]))?;},
 Action::MoveFolder{folder_id,parent_id}=>{folder_exists(&tx,Some(&folder_id))?;folder_exists(&tx,parent_id.as_deref())?;let pos=next_position(&tx,parent_id.as_deref(),true)?;db(tx.execute("UPDATE profile_folders SET parent_id=?1,position=?2 WHERE id=?3",params![parent_id,pos,folder_id]))?;},
 Action::DeleteFolder{folder_id}=>{folder_exists(&tx,Some(&folder_id))?;
  let used=db(tx.query_row("SELECT (SELECT COUNT(*) FROM profile_folders WHERE parent_id=?1)+(SELECT COUNT(*) FROM profile_organization WHERE folder_id=?1)",params![folder_id],|r|r.get::<_,i64>(0)))?;
  if used!=0{return Err("only empty folders may be deleted; move contents first".into())}
  db(tx.execute("DELETE FROM profile_folders WHERE id=?1",params![folder_id]))?;
 },
 Action::ReorderFolders{parent_id,ids}=>order(&tx,parent_id.as_deref(),&ids,true)?,
 Action::MoveProfiles{profile_ids,folder_id}=>{
  unique_ids(&profile_ids)?;folder_exists(&tx,folder_id.as_deref())?;
  for id in &profile_ids{profile_exists(&tx,id)?;}
  for id in profile_ids{
   let old:Option<String>=db(tx.query_row("SELECT folder_id FROM profile_organization WHERE profile_id=?1",params![id],|r|r.get(0)))?;
   if old!=folder_id{let pos=next_position(&tx,folder_id.as_deref(),false)?;db(tx.execute("UPDATE profile_organization SET folder_id=?1,position=?2 WHERE profile_id=?3",params![folder_id,pos,id]))?;}
  }
 },
 Action::ReorderProfiles{folder_id,ids}=>order(&tx,folder_id.as_deref(),&ids,false)?,
 Action::SetFavorite{profile_id,favorite}=>{profile_exists(&tx,&profile_id)?;db(tx.execute("UPDATE profile_organization SET favorite=?1 WHERE profile_id=?2",params![favorite,profile_id]))?;},
 Action::SaveSerial{profile}=>{serial::save(&tx,profile)?;},
 Action::DeleteSerial{profile_id,generation}=>{serial::delete(&tx,&profile_id,&generation)?;},
 Action::SetSftp{profile_id,settings}=>{profile_exists(&tx,&profile_id)?;sftp::save(&tx,&profile_id,settings)?;},
 Action::DuplicateProfile{source_profile_id,name,host,port,username}=>{
  profile_exists(&tx,&source_profile_id)?;
  // Reuse native metadata validation; duplicate MUST insert a fresh saved profile
  // ID, even for the same endpoint. Never reuse source credentials or recent history.
  let req=validate(ProfileInput{id:None,name,host,port,username,settings:None,inherit_settings:false,expected_revision:None,terminal_appearance:None,tags:None,annotation_color:None,preserve_identity:false,sftp_override:None})?;
  let count:i64=db(tx.query_row("SELECT COUNT(*) FROM profiles",[],|r|r.get(0)))?;
  if count>=CAP{return Err("profile limit 64 reached".into())}
  let id=Uuid::new_v4().to_string();
  let (folder,favorite):(Option<String>,bool)=db(tx.query_row("SELECT folder_id,favorite FROM profile_organization WHERE profile_id=?1",params![source_profile_id],|r|Ok((r.get(0)?,r.get(1)?))))?;
  let pos=next_position(&tx,folder.as_deref(),false)?;
  db(tx.execute("INSERT INTO profiles(id,name,host,port,username) VALUES (?1,?2,?3,?4,?5)",params![id,req.name,req.host,req.port,req.username]))?;
  db(tx.execute("INSERT INTO profile_organization(profile_id,folder_id,favorite,position) VALUES (?1,?2,?3,?4)",params![id,folder,favorite,pos]))?;
  db(tx.execute("INSERT INTO profile_tags(profile_id,tag) SELECT ?1,tag FROM profile_tags WHERE profile_id=?2",params![id,source_profile_id]))?;terminal::save(&tx,&id,&terminal::read(&tx,&source_profile_id)?)?;
  // Copy only exact explicit nonsecret override; absence remains inheritance
  // from same folder. Recent marker is intentionally NOT copied.
  db(tx.execute("INSERT INTO profile_settings(profile_id,term,connect_timeout_seconds,keepalive_seconds,idle_timeout_seconds,algorithm_policy) SELECT ?1,term,connect_timeout_seconds,keepalive_seconds,idle_timeout_seconds,algorithm_policy FROM profile_settings WHERE profile_id=?2",params![id,source_profile_id]))?;
 },
 Action::SetConnectionDefaults{folder_id,settings}=>{folder_exists(&tx,folder_id.as_deref())?;inheritance::set(&tx,folder_id.as_deref(),settings)?;},
 Action::SetAnnotation{profile_id,note,color}=>{
  profile_exists(&tx,&profile_id)?;let (note,color)=annotation(&note,color.as_deref())?;
  if note.is_empty()&&color.is_none(){db(tx.execute("DELETE FROM profile_annotations WHERE profile_id=?1",params![profile_id]))?;}else{
   db(tx.execute("INSERT INTO profile_annotations (profile_id,note,color) VALUES (?1,?2,?3) ON CONFLICT(profile_id) DO UPDATE SET note=excluded.note,color=excluded.color",params![profile_id,note,color]))?;
  }
 },
 Action::SetTags{profile_id,tags}=>{replace_tags(&tx,&profile_id,&tags)?;}
 }
 // Whole bounded catalog validation detects cycles, overdepth, duplicate names etc before commit.
 bump(&tx)?;let out=catalog(&tx)?;db(tx.commit())?;Ok(out)
}
#[tauri::command]
pub fn profile_catalog(window:WebviewWindow,state:State<'_,ProfileStore>)->Result<Catalog,String>{
 source(&window)?;let c=state.conn.lock().map_err(|_|"profile storage unavailable")?;catalog(&c)
}
#[tauri::command]
pub fn profile_organization_apply(window:WebviewWindow,state:State<'_,ProfileStore>,req:Request)->Result<Catalog,String>{
 source(&window)?;let mut c=state.conn.lock().map_err(|_|"profile storage unavailable")?;mutate(&mut c,req)
}
pub(super) fn schema_safe(conn:&Connection)->Result<bool,String>{
 for (table,expected) in [
  ("profile_folders",vec!["id","parent_id","name","position"]),
  ("profile_organization",vec!["profile_id","folder_id","favorite","position"]),
  ("profile_tags",vec!["profile_id","tag"]),
  ("profile_annotations",vec!["profile_id","note","color"]),
  ("profile_catalog_revision",vec!["only_id","revision"])]{
  let mut q=db(conn.prepare(&format!("PRAGMA table_info({table})")))?;
  let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;
  if cols!=expected{return Ok(false)}
 }Ok(true)
}
#[cfg(test)]mod tests{
 use super::*;

 fn setup()->(Connection,String,String){let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();let a=Uuid::new_v4().to_string();let b=Uuid::new_v4().to_string();c.execute("INSERT INTO profiles VALUES (?1,'A','127.0.0.1',2201,'fixture-user'),(?2,'B','127.0.0.1',2202,'fixture-user')",params![a,b]).unwrap();migrate(&c).unwrap();(c,a,b)}
 fn do_it(c:&mut Connection,action:Action)->Result<Catalog,String>{let expected_revision=rev(c)?;mutate(c,Request{expected_revision,confirmed:true,action})}
 #[test]fn annotation_local_cas_reopen_clear_cascade(){
  struct Temp(std::path::PathBuf);impl Drop for Temp{fn drop(&mut self){let _=std::fs::remove_file(&self.0);}}
  let tmp=Temp(std::env::temp_dir().join(format!("tac-annotation-{}.sqlite",Uuid::new_v4())));
  let mut c=Connection::open(&tmp.0).unwrap();super::super::migrate(&c).unwrap();
  let a=Uuid::new_v4().to_string();let b=Uuid::new_v4().to_string();
  c.execute("INSERT INTO profiles VALUES (?1,'Generated A','127.0.0.1',2201,'fixture-user'),(?2,'Generated B','127.0.0.1',2202,'fixture-user')",params![a,b]).unwrap();migrate(&c).unwrap();
  let initial=catalog(&c).unwrap();assert!(initial.entries.iter().all(|m|m.note.is_empty()&&m.color.is_none()));let rev0=initial.revision;
  let action=||Action::SetAnnotation{profile_id:a.clone(),note:"generated lab 서울".into(),color:Some("amber".into())};
  assert!(mutate(&mut c,Request{expected_revision:rev0,confirmed:false,action:action()}).is_err());
  assert!(mutate(&mut c,Request{expected_revision:rev0+1,confirmed:true,action:action()}).is_err());
  for (note,color) in [("x".repeat(241),None),("bad\nline".into(),None),("x".into(),Some("invalid".into())),("\u{202e}x".into(),None)]{
   assert!(do_it(&mut c,Action::SetAnnotation{profile_id:a.clone(),note,color}).is_err());
  }
  assert_eq!(rev(&c).unwrap(),rev0);let out=do_it(&mut c,action()).unwrap();assert_eq!(out.revision,rev0+1);
  let m=out.entries.iter().find(|m|m.profile_id==a).unwrap();assert_eq!(m.note,"generated lab 서울");assert_eq!(m.color.as_deref(),Some("amber"));
  assert!(out.entries.iter().find(|m|m.profile_id==b).unwrap().note.is_empty());
  let dup=do_it(&mut c,Action::DuplicateProfile{source_profile_id:a.clone(),name:"Generated copy".into(),host:"127.0.0.1".into(),port:2203,username:"fixture-user".into()}).unwrap();
  let copy=dup.profiles.iter().find(|p|p.port==2203).unwrap();let m=dup.entries.iter().find(|m|m.profile_id==copy.id).unwrap();assert!(m.note.is_empty()&&m.color.is_none());
  drop(c);let mut c=Connection::open(&tmp.0).unwrap();super::super::migrate(&c).unwrap();let reopened=catalog(&c).unwrap();let m=reopened.entries.iter().find(|m|m.profile_id==a).unwrap();assert_eq!(m.note,"generated lab 서울");assert_eq!(m.color.as_deref(),Some("amber"));assert!(schema_safe(&c).unwrap());
  do_it(&mut c,Action::SetAnnotation{profile_id:a.clone(),note:String::new(),color:None}).unwrap();assert_eq!(c.query_row("SELECT count(*) FROM profile_annotations",[],|r|r.get::<_,i64>(0)).unwrap(),0);
  do_it(&mut c,Action::SetAnnotation{profile_id:b.clone(),note:"generated".into(),color:Some("blue".into())}).unwrap();
  c.execute("DELETE FROM profiles WHERE id=?1",params![b]).unwrap();assert_eq!(c.query_row("SELECT count(*) FROM profile_annotations",[],|r|r.get::<_,i64>(0)).unwrap(),0);
 }
 #[test]fn duplicate_distinct_identity_cas_and_inheritance(){
  let (mut c,a,b)=setup();
  let folder=do_it(&mut c,Action::CreateFolder{name:"Root".into(),parent_id:None}).unwrap().folders[0].id.clone();
  do_it(&mut c,Action::MoveProfiles{profile_ids:vec![a.clone()],folder_id:Some(folder.clone())}).unwrap();
  do_it(&mut c,Action::SetFavorite{profile_id:a.clone(),favorite:true}).unwrap();
  do_it(&mut c,Action::SetTags{profile_id:a.clone(),tags:vec!["Lab".into()]}).unwrap();
  c.execute("INSERT INTO profile_settings VALUES (?1,'vt100',30,0,120,'curve25519-ed25519-ctr-sha2')",params![a]).unwrap();
  let before=rev(&c).unwrap();
  let action=||Action::DuplicateProfile{source_profile_id:a.clone(),name:"A copy".into(),host:"127.0.0.1".into(),port:2203,username:"fixture-user".into()};
  assert!(mutate(&mut c,Request{expected_revision:before-1,confirmed:true,action:action()}).is_err());
  assert!(mutate(&mut c,Request{expected_revision:before,confirmed:false,action:action()}).is_err());
  let same=do_it(&mut c,Action::DuplicateProfile{source_profile_id:a.clone(),name:"same".into(),host:"127.0.0.1".into(),port:2201,username:"fixture-user".into()}).unwrap();
  let same_id=same.profiles.iter().find(|p|p.name=="same").unwrap().id.clone();
  assert_ne!(same_id,a);assert_eq!(same.profiles.iter().filter(|p|p.port==2201).count(),2);
  assert_eq!(same.profiles.iter().find(|p|p.id==same_id).unwrap().credential_state,"none");
  c.execute("DELETE FROM profiles WHERE id=?1",params![same_id]).unwrap();let before=rev(&c).unwrap();
  let out=do_it(&mut c,action()).unwrap();assert_eq!(out.profiles.len(),3);assert_eq!(out.revision,before+1);
  let copy=out.profiles.iter().find(|p|p.port==2203).unwrap();assert_ne!(copy.id,a);assert_ne!(copy.id,b);assert_eq!(copy.settings.term,"vt100");assert_eq!(copy.settings_source,"profile");
  let meta=out.entries.iter().find(|m|m.profile_id==copy.id).unwrap();assert_eq!(meta.folder_id,Some(folder));assert!(meta.favorite);assert_eq!(meta.tags,vec!["Lab".to_string()]);
  assert!(out.recent.is_empty());assert_eq!(out.profiles.iter().find(|p|p.id==a).unwrap().port,2201);
  let another=do_it(&mut c,Action::DuplicateProfile{source_profile_id:b.clone(),name:"B copy".into(),host:"127.0.0.1".into(),port:2204,username:"fixture-user".into()}).unwrap();
  let inherited=another.profiles.iter().find(|p|p.port==2204).unwrap();
  assert_ne!(inherited.settings_source,"profile");
  assert_eq!(c.query_row("SELECT COUNT(*) FROM profile_settings WHERE profile_id=?1",params![inherited.id],|r|r.get::<_,i64>(0)).unwrap(),0);
  assert!(recent::schema_safe(&c).unwrap());
 }

 #[test]fn migration_defaults_nested_cycle_and_empty_only(){
  let (mut c,a,_)=setup();let initial=catalog(&c).unwrap();assert_eq!(initial.entries.len(),2);assert!(initial.entries.iter().all(|p|p.folder_id.is_none()&&!p.favorite));assert!(schema_safe(&c).unwrap());
  let root=do_it(&mut c,Action::CreateFolder{name:"Root".into(),parent_id:None}).unwrap().folders[0].id.clone();
  assert!(do_it(&mut c,Action::CreateFolder{name:"root".into(),parent_id:None}).is_err());
  let all=do_it(&mut c,Action::CreateFolder{name:"Child".into(),parent_id:Some(root.clone())}).unwrap();let child=all.folders.iter().find(|f|f.name=="Child").unwrap().id.clone();
  let v=rev(&c).unwrap();assert!(do_it(&mut c,Action::MoveFolder{folder_id:root.clone(),parent_id:Some(child.clone())}).is_err());assert_eq!(rev(&c).unwrap(),v);
  assert!(do_it(&mut c,Action::DeleteFolder{folder_id:root.clone()}).is_err());
  do_it(&mut c,Action::MoveProfiles{profile_ids:vec![a.clone()],folder_id:Some(child.clone())}).unwrap();
  assert!(do_it(&mut c,Action::DeleteFolder{folder_id:child.clone()}).is_err());
  do_it(&mut c,Action::MoveProfiles{profile_ids:vec![a],folder_id:None}).unwrap();
  do_it(&mut c,Action::DeleteFolder{folder_id:child}).unwrap();do_it(&mut c,Action::DeleteFolder{folder_id:root}).unwrap();
  assert_eq!(catalog(&c).unwrap().profiles.len(),2);
 }
 #[test]fn atomic_order_favorites_tags_stale_and_cascade(){
  let (mut c,a,b)=setup();let r=rev(&c).unwrap();
  assert!(mutate(&mut c,Request{expected_revision:r,confirmed:false,action:Action::SetFavorite{profile_id:a.clone(),favorite:true}}).is_err());
  do_it(&mut c,Action::SetFavorite{profile_id:a.clone(),favorite:true}).unwrap();
  assert!(mutate(&mut c,Request{expected_revision:r,confirmed:true,action:Action::SetFavorite{profile_id:a.clone(),favorite:false}}).is_err());
  do_it(&mut c,Action::SetTags{profile_id:a.clone(),tags:vec!["관리".into(),"Lab".into()]}).unwrap();
  assert!(do_it(&mut c,Action::SetTags{profile_id:a.clone(),tags:vec!["lab".into(),"LAB".into()]}).is_err());
  assert!(do_it(&mut c,Action::ReorderProfiles{folder_id:None,ids:vec![a.clone()]}).is_err());
  let out=do_it(&mut c,Action::ReorderProfiles{folder_id:None,ids:vec![b.clone(),a.clone()]}).unwrap();assert_eq!(out.entries[0].profile_id,b);
  let before=rev(&c).unwrap();assert!(do_it(&mut c,Action::MoveProfiles{profile_ids:vec![a.clone(),Uuid::new_v4().to_string()],folder_id:None}).is_err());assert_eq!(rev(&c).unwrap(),before);
  c.execute("DELETE FROM profiles WHERE id=?1",params![a]).unwrap();let out=catalog(&c).unwrap();assert_eq!(out.entries.len(),1);assert_eq!(c.query_row("SELECT COUNT(*) FROM profile_tags",[],|r|r.get::<_,i64>(0)).unwrap(),0);
 }
 #[test]fn scoped_connection_defaults_precedence_reset_and_rollback(){
  let(mut c,a,b)=setup();
  let built=SshSettings::default();let global=SshSettings{term:"linux".into(),connect_timeout_seconds:29,..built.clone()};
  let parent_value=SshSettings{term:"vt100".into(),keepalive_seconds:35,..global.clone()};
  let child_value=SshSettings{term:"vt220".into(),idle_timeout_seconds:60,..parent_value.clone()};
  let p=do_it(&mut c,Action::CreateFolder{name:"Parent".into(),parent_id:None}).unwrap().folders[0].id.clone();
  let ch=do_it(&mut c,Action::CreateFolder{name:"Child".into(),parent_id:Some(p.clone())}).unwrap().folders.into_iter().find(|f|f.name=="Child").unwrap().id;
  do_it(&mut c,Action::MoveProfiles{profile_ids:vec![a.clone()],folder_id:Some(ch.clone())}).unwrap();
  let v=do_it(&mut c,Action::SetConnectionDefaults{folder_id:None,settings:Some(global.clone())}).unwrap();
  assert!(v.profiles.iter().all(|x|x.settings==global&&x.settings_source=="global"));
  let v=do_it(&mut c,Action::SetConnectionDefaults{folder_id:Some(p.clone()),settings:Some(parent_value.clone())}).unwrap();
  assert_eq!(v.profiles.iter().find(|x|x.id==a).unwrap().settings,parent_value);
  assert_eq!(v.profiles.iter().find(|x|x.id==b).unwrap().settings,global);
  let v=do_it(&mut c,Action::SetConnectionDefaults{folder_id:Some(ch.clone()),settings:Some(child_value.clone())}).unwrap();
  assert_eq!(v.profiles.iter().find(|x|x.id==a).unwrap().settings_source,ch);
  assert_eq!(v.profiles.iter().find(|x|x.id==a).unwrap().settings,child_value);
  c.execute("INSERT INTO profile_settings VALUES (?1,'xterm',12,0,0,'modern')",params![a]).unwrap();
  assert_eq!(catalog(&c).unwrap().profiles.iter().find(|x|x.id==a).unwrap().settings_source,"profile");
  let revision=rev(&c).unwrap();
  let bad=SshSettings{algorithm_policy:"ssh-rsa".into(),..built.clone()};
  assert!(do_it(&mut c,Action::SetConnectionDefaults{folder_id:Some(ch.clone()),settings:Some(bad)}).is_err());
  assert_eq!(rev(&c).unwrap(),revision);
  assert!(mutate(&mut c,Request{confirmed:true,expected_revision:revision-1,action:Action::SetConnectionDefaults{folder_id:None,settings:None}}).is_err());
  do_it(&mut c,Action::SetConnectionDefaults{folder_id:Some(ch.clone()),settings:None}).unwrap();
  assert_eq!(catalog(&c).unwrap().profiles.iter().find(|x|x.id==a).unwrap().settings.term,"xterm");
  c.execute("DELETE FROM profile_settings WHERE profile_id=?1",params![a]).unwrap();
  assert_eq!(catalog(&c).unwrap().profiles.iter().find(|x|x.id==a).unwrap().settings,parent_value);
  do_it(&mut c,Action::MoveProfiles{profile_ids:vec![a.clone()],folder_id:None}).unwrap();
  assert_eq!(catalog(&c).unwrap().profiles.iter().find(|x|x.id==a).unwrap().settings,global);
  do_it(&mut c,Action::DeleteFolder{folder_id:ch}).unwrap();
  do_it(&mut c,Action::DeleteFolder{folder_id:p}).unwrap();
  assert_eq!(c.query_row("SELECT COUNT(*) FROM folder_ssh_settings",[],|r|r.get::<_,i64>(0)).unwrap(),0);
  let v=do_it(&mut c,Action::SetConnectionDefaults{folder_id:None,settings:None}).unwrap();
  assert!(v.profiles.iter().all(|x|x.settings==built&&x.settings_source=="builtin"));
  assert!(inheritance::schema_safe(&c).unwrap());
 }
}
