//! App-owned snippet metadata. User-entered command text is NOT a secret vault.
//! Never persist auth material intentionally; no claim of secret detection.
//! No terminal execution, filesystem picker, import/export or network here.
use super::{ProfileStore,source};
use rusqlite::{Connection,params,OptionalExtension,TransactionBehavior};
use serde::{Deserialize,Serialize};
use std::collections::{HashMap,HashSet};
use tauri::{State,WebviewWindow};
use uuid::Uuid;

const MAX_FOLDERS:usize=32;
const MAX_SNIPPETS:usize=128;
const MAX_DEPTH:usize=4;
const MAX_TITLE_CHARS:usize=80;
const MAX_BODY_BYTES:usize=4096;
const MAX_LINES:usize=64;
const MAX_REVISION:i64=9_007_199_254_740_991;
fn db<T>(value:rusqlite::Result<T>)->Result<T,String>{value.map_err(|_|"snippet storage unavailable".into())}
fn uuid()->String{Uuid::new_v4().to_string()}
fn checked_id(s:&str)->Result<(),String>{let id=Uuid::parse_str(s).map_err(|_|"invalid snippet identifier")?;if id.to_string()!=s{return Err("noncanonical snippet identifier".into())}Ok(())}
fn forbidden(c:char)->bool{c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')}
fn label(s:&str)->Result<String,String>{let v=s.trim();if v.is_empty()||v.chars().count()>MAX_TITLE_CHARS||v.len()>MAX_TITLE_CHARS*4||v.chars().any(|c|forbidden(c)||matches!(c,'/'|'\\')){return Err("invalid snippet name".into())}Ok(v.into())}
fn body(s:&str)->Result<(),String>{if s.trim().is_empty()||s.len()>MAX_BODY_BYTES||s.split('\n').count()>MAX_LINES||s.chars().any(|c|c!='\n'&&forbidden(c)){return Err("invalid snippet text; use printable text or LF only".into())}Ok(())}
fn query(s:&str)->Result<String,String>{let q=s.trim();if q.chars().count()>80||q.len()>320||q.chars().any(forbidden){return Err("invalid snippet search".into())}Ok(q.to_lowercase())}

pub(super) fn migrate(conn:&Connection)->Result<(),String>{
 let r=conn.execute_batch("BEGIN IMMEDIATE;
 CREATE TABLE IF NOT EXISTS tac_snippet_revision(only_id INTEGER PRIMARY KEY CHECK(only_id=1),revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 9007199254740991));
 INSERT OR IGNORE INTO tac_snippet_revision VALUES(1,0);
 CREATE TABLE IF NOT EXISTS tac_snippet_folder(id TEXT PRIMARY KEY NOT NULL,generation TEXT NOT NULL,parent_id TEXT REFERENCES tac_snippet_folder(id) ON DELETE RESTRICT,name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),CHECK(parent_id IS NULL OR parent_id<>id));
 CREATE TABLE IF NOT EXISTS tac_snippet(id TEXT PRIMARY KEY NOT NULL,generation TEXT NOT NULL,folder_id TEXT REFERENCES tac_snippet_folder(id) ON DELETE RESTRICT,name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 4096));
 COMMIT;");
 if r.is_err(){let _=conn.execute_batch("ROLLBACK");return Err("snippet migration failed".into())}seed_defaults(conn)
}
/// Seed once, never overwrite or recreate deleted defaults.
fn seed_defaults(conn:&Connection)->Result<(),String>{
 let result=(||->Result<(),String>{
  db(conn.execute_batch("BEGIN IMMEDIATE; CREATE TABLE IF NOT EXISTS tac_snippet_defaults(only_id INTEGER PRIMARY KEY CHECK(only_id=1));"))?;
  let exists:bool=db(conn.query_row("SELECT EXISTS(SELECT 1 FROM tac_snippet_defaults WHERE only_id=1)",[],|r|r.get(0)))?;
  if !exists{
   let (folders,snippets)=full(conn)?;let mut fcount=folders.len();let mut count=snippets.len();let mut changed=false;
   for (folder,commands) in [
    ("Linux", &["pwd","ls -al","ip addr","ip route","df -h","free -h","uname -a"][..]),
    ("Network", &["show version","show ip interface brief","show interfaces","show ip route","show vlan brief","show interfaces status"][..]),
   ]{
    if fcount>=MAX_FOLDERS||count>=MAX_SNIPPETS||folders.iter().any(|f|f.parent_id.is_none()&&f.name.eq_ignore_ascii_case(folder)){continue}
    let id=uuid();db(conn.execute("INSERT INTO tac_snippet_folder VALUES(?1,?2,NULL,?3)",params![id,uuid(),folder]))?;fcount+=1;changed=true;
    for command in commands{if count>=MAX_SNIPPETS{break}body(command)?;db(conn.execute("INSERT INTO tac_snippet VALUES(?1,?2,?3,?4,?4)",params![uuid(),uuid(),id,command]))?;count+=1;}
   }
   if changed{let r=revision(conn)?;let next=r.checked_add(1).filter(|n|*n<=MAX_REVISION).ok_or("snippet revision exhausted")?;one(db(conn.execute("UPDATE tac_snippet_revision SET revision=?1 WHERE only_id=1 AND revision=?2",params![next,r]))?)?;full(conn)?;}
   db(conn.execute("INSERT INTO tac_snippet_defaults VALUES(1)",[]))?;
  }
  db(conn.execute_batch("COMMIT"))
 })();
 if result.is_err(){let _=conn.execute_batch("ROLLBACK");}
 result
}
fn revision(c:&Connection)->Result<i64,String>{let r=db(c.query_row("SELECT revision FROM tac_snippet_revision WHERE only_id=1",[],|r|r.get(0)))?;if !(0..=MAX_REVISION).contains(&r){return Err("snippet revision invalid".into())}Ok(r)}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Folder{pub id:String,pub generation:String,pub parent_id:Option<String>,pub name:String}
#[derive(Clone)]
struct Snippet{id:String,generation:String,folder_id:Option<String>,name:String,body:String}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct SnippetRow{pub id:String,pub generation:String,pub folder_id:Option<String>,pub name:String,pub bytes:usize,pub lines:usize}
#[derive(Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Catalog{pub revision:i64,pub folders:Vec<Folder>,pub snippets:Vec<SnippetRow>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct SelectedSnippet{pub revision:i64,pub id:String,pub generation:String,pub folder_id:Option<String>,pub name:String,pub body:String}
#[derive(Debug,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct ReadRequest{pub expected_revision:i64,pub id:String,pub generation:String}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Request{pub expected_revision:i64,pub confirmed:bool,pub action:Action}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Action{
 CreateFolder{name:String,parent_id:Option<String>},
 RenameFolder{id:String,generation:String,name:String},
 MoveFolder{id:String,generation:String,parent_id:Option<String>},
 DeleteFolder{id:String,generation:String},
 CreateSnippet{name:String,folder_id:Option<String>,body:String,confirmed_non_secret:bool},
 UpdateSnippet{id:String,generation:String,name:String,folder_id:Option<String>,body:String,confirmed_non_secret:bool},
 DeleteSnippet{id:String,generation:String},
}
fn full(c:&Connection)->Result<(Vec<Folder>,Vec<Snippet>),String>{
 let mut q=db(c.prepare("SELECT id,generation,parent_id,name FROM tac_snippet_folder ORDER BY name COLLATE NOCASE,id LIMIT 33"))?;
 let f=db(db(q.query_map([],|r|Ok(Folder{id:r.get(0)?,generation:r.get(1)?,parent_id:r.get(2)?,name:r.get(3)?})))?.collect::<rusqlite::Result<Vec<_>>>())?;
 let mut q=db(c.prepare("SELECT id,generation,folder_id,name,CASE WHEN length(CAST(body AS BLOB))<=4096 THEN body ELSE NULL END FROM tac_snippet ORDER BY name COLLATE NOCASE,id LIMIT 129"))?;
 let s=db(db(q.query_map([],|r|Ok(Snippet{id:r.get(0)?,generation:r.get(1)?,folder_id:r.get(2)?,name:r.get(3)?,body:r.get(4)?})))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if f.len()>MAX_FOLDERS||s.len()>MAX_SNIPPETS{return Err("snippet catalog limit exceeded".into())}
 let map:HashMap<_,_>=f.iter().map(|x|(x.id.as_str(),x)).collect();
 let mut labels=HashSet::new();
 for x in &f{checked_id(&x.id)?;checked_id(&x.generation)?;if label(&x.name)?!=x.name||!labels.insert((x.parent_id.as_deref(),x.name.to_lowercase())){return Err("duplicate or invalid folder name".into())}
 let mut seen=HashSet::new();let mut current=Some(x.id.as_str());while let Some(id)=current{if !seen.insert(id)||seen.len()>MAX_DEPTH{return Err("snippet folder cycle or depth limit".into())}current=map.get(id).ok_or("unknown snippet folder parent")?.parent_id.as_deref();}}
 let mut names=HashSet::new();for x in &s{checked_id(&x.id)?;checked_id(&x.generation)?;if label(&x.name)?!=x.name||!names.insert((x.folder_id.as_deref(),x.name.to_lowercase())){return Err("duplicate or invalid snippet name".into())}body(&x.body)?;if x.folder_id.as_deref().is_some_and(|id|!map.contains_key(id)){return Err("unknown snippet folder".into())}}
 Ok((f,s))
}
fn summarize(x:&Snippet)->SnippetRow{SnippetRow{id:x.id.clone(),generation:x.generation.clone(),folder_id:x.folder_id.clone(),name:x.name.clone(),bytes:x.body.len(),lines:x.body.split('\n').count()}}
fn catalog_snapshot(c:&Connection,search:&str)->Result<Catalog,String>{
 let q=query(search)?;let(folders,snippets)=full(c)?;
 let map:HashMap<_,_>=folders.iter().map(|f|(f.id.as_str(),f)).collect();
 let matches=|s:&Snippet|{if q.is_empty()||s.name.to_lowercase().contains(&q)||s.body.to_lowercase().contains(&q){return true}let mut cursor=s.folder_id.as_deref();while let Some(id)=cursor{if let Some(f)=map.get(id){if f.name.to_lowercase().contains(&q){return true}cursor=f.parent_id.as_deref()}else{break}}false};
 let rows=snippets.iter().filter(|s|matches(s)).map(summarize).collect();
 Ok(Catalog{revision:revision(c)?,folders,snippets:rows})
}
fn read_snapshot(c:&Connection,req:ReadRequest)->Result<SelectedSnippet,String>{
 checked_id(&req.id)?;checked_id(&req.generation)?;let r=revision(c)?;if r!=req.expected_revision{return Err("snippet catalog changed; refresh and review".into())}
 let(_,rows)=full(c)?;let s=rows.into_iter().find(|s|s.id==req.id&&s.generation==req.generation).ok_or("snippet changed or missing")?;
 Ok(SelectedSnippet{revision:r,id:s.id,generation:s.generation,folder_id:s.folder_id,name:s.name,body:s.body})
}
pub fn catalog(c:&mut Connection,search:&str)->Result<Catalog,String>{let tx=db(c.transaction())?;let out=catalog_snapshot(&tx,search)?;db(tx.commit())?;Ok(out)}
pub fn read(c:&mut Connection,req:ReadRequest)->Result<SelectedSnippet,String>{let tx=db(c.transaction())?;let out=read_snapshot(&tx,req)?;db(tx.commit())?;Ok(out)}
fn folder_exists(c:&Connection,id:Option<&str>)->Result<(),String>{if let Some(id)=id{checked_id(id)?;if db(c.query_row("SELECT 1 FROM tac_snippet_folder WHERE id=?1",params![id],|r|r.get::<_,i64>(0)).optional())?.is_none(){return Err("unknown snippet folder".into())}}Ok(())}
fn current(c:&Connection,folder:bool,id:&str,generation:&str)->Result<(),String>{checked_id(id)?;checked_id(generation)?;let sql=if folder{"SELECT 1 FROM tac_snippet_folder WHERE id=?1 AND generation=?2"}else{"SELECT 1 FROM tac_snippet WHERE id=?1 AND generation=?2"};if db(c.query_row(sql,params![id,generation],|r|r.get::<_,i64>(0)).optional())?.is_none(){return Err("snippet changed or missing".into())}Ok(())}
fn one(n:usize)->Result<(),String>{if n!=1{Err("snippet mutation not applied".into())}else{Ok(())}}
pub fn apply(c:&mut Connection,req:Request)->Result<Catalog,String>{
 if !req.confirmed{return Err("explicit snippet change confirmation required".into())}
 let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
 let r=revision(&tx)?;if r!=req.expected_revision{return Err("snippet catalog changed; refresh and review".into())}
 // Validate prior state before accepting any mutation.
 let (folders,snippets)=full(&tx)?;
 match req.action{
 Action::CreateFolder{name,parent_id}=>{if folders.len()>=MAX_FOLDERS{return Err("folder limit reached".into())}folder_exists(&tx,parent_id.as_deref())?;let name=label(&name)?;one(db(tx.execute("INSERT INTO tac_snippet_folder VALUES(?1,?2,?3,?4)",params![uuid(),uuid(),parent_id,name]))?)?;}
 Action::RenameFolder{id,generation,name}=>{current(&tx,true,&id,&generation)?;let name=label(&name)?;one(db(tx.execute("UPDATE tac_snippet_folder SET generation=?1,name=?2 WHERE id=?3 AND generation=?4",params![uuid(),name,id,generation]))?)?;}
 Action::MoveFolder{id,generation,parent_id}=>{current(&tx,true,&id,&generation)?;folder_exists(&tx,parent_id.as_deref())?;one(db(tx.execute("UPDATE tac_snippet_folder SET generation=?1,parent_id=?2 WHERE id=?3 AND generation=?4",params![uuid(),parent_id,id,generation]))?)?;}
 Action::DeleteFolder{id,generation}=>{current(&tx,true,&id,&generation)?;if folders.iter().any(|f|f.parent_id.as_deref()==Some(id.as_str()))||snippets.iter().any(|s|s.folder_id.as_deref()==Some(id.as_str())){return Err("move or remove folder contents first".into())}one(db(tx.execute("DELETE FROM tac_snippet_folder WHERE id=?1 AND generation=?2",params![id,generation]))?)?;}
 Action::CreateSnippet{name,folder_id,body:text,confirmed_non_secret}=>{if !confirmed_non_secret{return Err("confirm snippet contains no credentials or secrets".into())}if snippets.len()>=MAX_SNIPPETS{return Err("snippet limit reached".into())}folder_exists(&tx,folder_id.as_deref())?;let name=label(&name)?;body(&text)?;one(db(tx.execute("INSERT INTO tac_snippet VALUES(?1,?2,?3,?4,?5)",params![uuid(),uuid(),folder_id,name,text]))?)?;}
 Action::UpdateSnippet{id,generation,name,folder_id,body:text,confirmed_non_secret}=>{if !confirmed_non_secret{return Err("confirm snippet contains no credentials or secrets".into())}current(&tx,false,&id,&generation)?;folder_exists(&tx,folder_id.as_deref())?;let name=label(&name)?;body(&text)?;one(db(tx.execute("UPDATE tac_snippet SET generation=?1,name=?2,folder_id=?3,body=?4 WHERE id=?5 AND generation=?6",params![uuid(),name,folder_id,text,id,generation]))?)?;}
 Action::DeleteSnippet{id,generation}=>{current(&tx,false,&id,&generation)?;one(db(tx.execute("DELETE FROM tac_snippet WHERE id=?1 AND generation=?2",params![id,generation]))?)?;}
 }
 let next=r.checked_add(1).filter(|v|*v<=MAX_REVISION).ok_or("snippet revision exhausted")?;
 one(db(tx.execute("UPDATE tac_snippet_revision SET revision=?1 WHERE only_id=1 AND revision=?2",params![next,r]))?)?;
 // Validation rejects cycles/depth/duplicate names, rolling back entire mutation.
 let out=catalog_snapshot(&tx,"")?;db(tx.commit())?;Ok(out)
}
// Register only in native main after tests; all three require main window and existing app-owned store.
#[tauri::command]
pub fn snippet_catalog(window:WebviewWindow,state:State<'_,ProfileStore>,search:String)->Result<Catalog,String>{source(&window)?;let mut c=state.conn.lock().map_err(|_|"snippet storage unavailable")?;catalog(&mut c,&search)}
#[tauri::command]
pub fn snippet_read(window:WebviewWindow,state:State<'_,ProfileStore>,req:ReadRequest)->Result<SelectedSnippet,String>{source(&window)?;let mut c=state.conn.lock().map_err(|_|"snippet storage unavailable")?;read(&mut c,req)}
#[tauri::command]
pub fn snippet_apply(window:WebviewWindow,state:State<'_,ProfileStore>,req:Request)->Result<Catalog,String>{source(&window)?;let mut c=state.conn.lock().map_err(|_|"snippet storage unavailable")?;apply(&mut c,req)}
#[cfg(test)]mod tests{
 use super::*;
 fn setup()->Connection{let c=Connection::open_in_memory().unwrap();c.execute_batch("PRAGMA foreign_keys=ON; CREATE TABLE unrelated_fixture(id INTEGER PRIMARY KEY); INSERT INTO unrelated_fixture VALUES(1);").unwrap();migrate(&c).unwrap();migrate(&c).unwrap();c.execute_batch("DELETE FROM tac_snippet; DELETE FROM tac_snippet_folder;").unwrap();c}
 fn act(c:&mut Connection,a:Action)->Result<Catalog,String>{let r=revision(c)?;apply(c,Request{expected_revision:r,confirmed:true,action:a})}
 fn folder(c:&mut Connection,name:&str,parent_id:Option<String>)->Folder{act(c,Action::CreateFolder{name:name.into(),parent_id}).unwrap().folders.into_iter().find(|f|f.name==name).unwrap()}
 fn snippet(c:&mut Connection,name:&str,folder_id:Option<String>,text:&str)->SnippetRow{act(c,Action::CreateSnippet{name:name.into(),folder_id,body:text.into(),confirmed_non_secret:true}).unwrap().snippets.into_iter().find(|s|s.name==name).unwrap()}
 #[test]fn upgrade_seed_keeps_prior_user_entries_and_folder(){
  let mut c=setup();let linux=folder(&mut c,"Linux",None);let prior=snippet(&mut c,"My ls",Some(linux.id.clone()),"ls -lh");
  let old_rev=revision(&c).unwrap();let old=read(&mut c,ReadRequest{expected_revision:old_rev,id:prior.id.clone(),generation:prior.generation.clone()}).unwrap();
  c.execute("DELETE FROM tac_snippet_defaults",[]).unwrap();migrate(&c).unwrap();migrate(&c).unwrap();
  let now=catalog(&mut c,"").unwrap();assert!(now.folders.iter().any(|f|f.id==linux.id&&f.name=="Linux"));
  assert_eq!(now.folders.iter().filter(|f|f.name=="Linux").count(),1);
  assert!(now.folders.iter().any(|f|f.name=="Network"));
  let kept=read(&mut c,ReadRequest{expected_revision:now.revision,id:old.id,generation:old.generation}).unwrap();assert_eq!(kept.body,"ls -lh");
 }
 #[test]fn seeded_defaults_once_and_delete_persists(){
  let dir=std::env::temp_dir().join(format!("tac-snippet-defaults-{}",Uuid::new_v4()));std::fs::create_dir(&dir).unwrap();let file=dir.join("generated.sqlite");
  let mut c=Connection::open(&file).unwrap();c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();migrate(&c).unwrap();
  let first=catalog(&mut c,"").unwrap();assert_eq!(first.snippets.len(),13);assert_eq!(first.folders.len(),2);
  let a=first.snippets.iter().find(|s|s.name=="pwd").unwrap().clone();let b=first.snippets.iter().find(|s|s.name=="ls -al").unwrap().clone();
  act(&mut c,Action::DeleteSnippet{id:a.id,generation:a.generation}).unwrap();
  act(&mut c,Action::UpdateSnippet{id:b.id.clone(),generation:b.generation,name:"My list".into(),folder_id:b.folder_id,body:"ls -la".into(),confirmed_non_secret:true}).unwrap();
  let user=snippet(&mut c,"My own",None,"echo generated-only");drop(c);let mut c=Connection::open(&file).unwrap();c.execute_batch("PRAGMA foreign_keys=ON;").unwrap();migrate(&c).unwrap();
  let later=catalog(&mut c,"").unwrap();assert_eq!(later.snippets.len(),13);assert!(!later.snippets.iter().any(|s|s.name=="pwd"||s.name=="ls -al"));
  assert!(later.snippets.iter().any(|s|s.id==b.id&&s.name=="My list"));assert!(later.snippets.iter().any(|s|s.id==user.id));
  drop(c);std::fs::remove_file(file).unwrap();std::fs::remove_dir(dir).unwrap();
 }
 #[test]fn generated_crud_search_and_exact_read(){
  let mut c=setup();let f=folder(&mut c,"Lab",None);let child=folder(&mut c,"Network",Some(f.id.clone()));let s=snippet(&mut c,"상태",Some(child.id.clone()),"SYNTHETIC_READ_ONLY");
  let r=revision(&c).unwrap();let cat=catalog(&mut c,"network").unwrap();assert_eq!(cat.snippets.len(),1);assert_eq!(cat.snippets[0].id,s.id);assert_eq!(cat.revision,r);
  let encoded=serde_json::to_string(&cat).unwrap();assert!(!encoded.contains("SYNTHETIC_READ_ONLY"));assert!(catalog(&mut c,"synthetic_read").unwrap().snippets.len()==1);
  let got=read(&mut c,ReadRequest{expected_revision:r,id:s.id.clone(),generation:s.generation.clone()}).unwrap();assert_eq!(got.body,"SYNTHETIC_READ_ONLY");
  let out=act(&mut c,Action::UpdateSnippet{id:s.id.clone(),generation:s.generation.clone(),name:"Updated".into(),folder_id:None,body:"FIXTURE_ONLY_NEW".into(),confirmed_non_secret:true}).unwrap();assert_eq!(out.revision,r+1);let updated=&out.snippets[0];assert_eq!(updated.id,s.id);assert_ne!(updated.generation,s.generation);
  assert!(read(&mut c,ReadRequest{expected_revision:r,id:s.id.clone(),generation:s.generation.clone()}).is_err());
  assert!(read(&mut c,ReadRequest{expected_revision:r+1,id:s.id.clone(),generation:s.generation.clone()}).is_err());
  let deletion=act(&mut c,Action::DeleteSnippet{id:s.id,generation:updated.generation.clone()}).unwrap();assert!(deletion.snippets.is_empty());
  let moved=act(&mut c,Action::MoveFolder{id:child.id,generation:child.generation,parent_id:None}).unwrap();let child=moved.folders.into_iter().find(|x|x.name=="Network").unwrap();
  let ren=act(&mut c,Action::RenameFolder{id:child.id,generation:child.generation,name:"Renamed".into()}).unwrap();let child=ren.folders.into_iter().find(|x|x.name=="Renamed").unwrap();
  act(&mut c,Action::DeleteFolder{id:child.id,generation:child.generation}).unwrap();
  assert_eq!(c.query_row("SELECT count(*) FROM unrelated_fixture",[],|r|r.get::<_,i64>(0)).unwrap(),1);
 }
 #[test]fn rollback_stale_generation_duplicate_cycle_nonempty_and_consent(){
  let mut c=setup();let a=folder(&mut c,"A",None);let b=folder(&mut c,"B",Some(a.id.clone()));let s=snippet(&mut c,"One",Some(b.id.clone()),"SAMPLE_ONLY");let rev=revision(&c).unwrap();
  let expected=serde_json::to_string(&catalog(&mut c,"").unwrap()).unwrap();
  assert!(apply(&mut c,Request{expected_revision:rev-1,confirmed:true,action:Action::DeleteSnippet{id:s.id.clone(),generation:s.generation.clone()}}).is_err());
  assert!(apply(&mut c,Request{expected_revision:rev,confirmed:false,action:Action::DeleteSnippet{id:s.id.clone(),generation:s.generation.clone()}}).is_err());
  for action in [Action::DeleteSnippet{id:s.id.clone(),generation:uuid()},Action::CreateSnippet{name:"one".into(),folder_id:Some(b.id.clone()),body:"DUMMY".into(),confirmed_non_secret:true},Action::CreateSnippet{name:"No Consent".into(),folder_id:None,body:"DUMMY".into(),confirmed_non_secret:false},Action::MoveFolder{id:a.id.clone(),generation:a.generation.clone(),parent_id:Some(b.id.clone())},Action::DeleteFolder{id:b.id.clone(),generation:b.generation.clone()},Action::CreateFolder{name:"a".into(),parent_id:None}]{assert!(act(&mut c,action).is_err())}
  assert_eq!(serde_json::to_string(&catalog(&mut c,"").unwrap()).unwrap(),expected);
  assert_eq!(revision(&c).unwrap(),rev);
  // Failure injection after earlier validation, transaction must roll back.
  c.execute_batch("CREATE TRIGGER test_abort_revision BEFORE UPDATE ON tac_snippet_revision BEGIN SELECT RAISE(ABORT,'rollback test'); END;").unwrap();
  assert!(act(&mut c,Action::UpdateSnippet{id:s.id,generation:s.generation,name:"Changed".into(),folder_id:None,body:"GENERATED".into(),confirmed_non_secret:true}).is_err());
  assert_eq!(serde_json::to_string(&catalog(&mut c,"").unwrap()).unwrap(),expected);
 }
 #[test]fn caps_depth_utf8_control_and_query(){
  let mut c=setup();let mut parent=None;for i in 0..MAX_DEPTH{parent=Some(folder(&mut c,&format!("Nested {i}"),parent).id)}
  let rev=revision(&c).unwrap();assert!(act(&mut c,Action::CreateFolder{name:"Too deep".into(),parent_id:parent}).is_err());assert_eq!(revision(&c).unwrap(),rev);
  for bad in ["","  ","SAMPLE\r\n","SAMPLE\t","SAMPLE\u{1b}","SAMPLE\u{202e}","SAMPLE\u{200b}","SAMPLE\0"]{assert!(body(bad).is_err())}
  assert!(body(&"가".repeat(MAX_BODY_BYTES)).is_err());assert!(body(&"a\n".repeat(MAX_LINES)).is_err());assert!(body("가나다\nSAMPLE").is_ok());assert!(query("bad\u{1b}").is_err());assert!(label("a/b").is_err());
  for i in MAX_DEPTH..MAX_FOLDERS{folder(&mut c,&format!("Folder {i}"),None);}
  assert!(act(&mut c,Action::CreateFolder{name:"Overflow".into(),parent_id:None}).is_err());
  for i in 0..MAX_SNIPPETS{snippet(&mut c,&format!("Example {i}"),None,"SAMPLE");}
  let rev=revision(&c).unwrap();assert!(act(&mut c,Action::CreateSnippet{name:"Overflow".into(),folder_id:None,body:"SAMPLE".into(),confirmed_non_secret:true}).is_err());assert_eq!(revision(&c).unwrap(),rev);
  assert_eq!(catalog(&mut c,"").unwrap().snippets.len(),MAX_SNIPPETS);
 }
}
