//! Explicit local SSH workspace metadata snapshots only. No actor IDs, endpoints,
//! credentials, commands, paths, history, child geometry, or reconnect authority stored.
use super::{organization,profile_endpoint,ProfileStore,source};
use rusqlite::{Connection,params,TransactionBehavior,OptionalExtension};
use serde::{Deserialize,Serialize};
use std::collections::{HashMap,HashSet};
use tauri::{State,WebviewWindow};
use uuid::Uuid;

const MAX_WORKSPACES:usize=16;
const MAX_TABS:usize=8; // bounded metadata; independent of live registry and panel UI
const MAX_TREE_DEPTH:usize=7;
const MAX_BODY:usize=8192;
const MAX_REVISION:i64=9_007_199_254_740_991;
fn db<T>(value:rusqlite::Result<T>)->Result<T,String>{value.map_err(|_|"workspace metadata unavailable".into())}
fn uuid()->String{Uuid::new_v4().to_string()}
fn valid_id(s:&str)->Result<(),String>{let id=Uuid::parse_str(s).map_err(|_|"invalid workspace identifier")?;if id.to_string()!=s{return Err("noncanonical workspace identifier".into())}Ok(())}
fn valid_revision(v:i64)->bool{(0..=MAX_REVISION).contains(&v)}
fn forbidden(c:char)->bool{c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')}
fn clean_label(s:&str)->Result<String,String>{let v=s.trim();if v.is_empty()||v.chars().count()>80||v.len()>320||v.chars().any(forbidden){return Err("invalid workspace label".into())}Ok(v.into())}

pub(super) fn migrate(c:&Connection)->Result<(),String>{
 let result=c.execute_batch("BEGIN IMMEDIATE;
 CREATE TABLE IF NOT EXISTS tac_workspace_revision(only_id INTEGER PRIMARY KEY CHECK(only_id=1),revision INTEGER NOT NULL CHECK(revision BETWEEN 0 AND 9007199254740991));
 INSERT OR IGNORE INTO tac_workspace_revision VALUES(1,0);
 CREATE TABLE IF NOT EXISTS tac_workspace(id TEXT PRIMARY KEY NOT NULL,generation TEXT NOT NULL,name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 8192));
 CREATE TABLE IF NOT EXISTS tac_workspace_v2(id TEXT PRIMARY KEY NOT NULL,generation TEXT NOT NULL,name TEXT NOT NULL CHECK(length(name) BETWEEN 1 AND 80),body TEXT NOT NULL CHECK(length(CAST(body AS BLOB)) BETWEEN 1 AND 8192));
 COMMIT;");
 if result.is_err(){let _=c.execute_batch("ROLLBACK");return Err("workspace schema unavailable".into())}Ok(())
}
fn revision(c:&Connection)->Result<i64,String>{let n=db(c.query_row("SELECT revision FROM tac_workspace_revision WHERE only_id=1",[],|r|r.get(0)))?;if !valid_revision(n){return Err("invalid workspace revision".into())}Ok(n)}

#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Entry{pub profile_id:String,pub label:String}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub enum Direction{Row,Column}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Layout{
 Tabbed,
 Split{direction:Direction,first_profile_id:String,second_profile_id:String,ratio_basis_points:u16},
 MultiSplit{layout_version:u8,tree:WorkspaceNode}
}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum WorkspaceNode{Leaf{profile_id:String},Branch{direction:Direction,ratio_basis_points:u16,first:Box<WorkspaceNode>,second:Box<WorkspaceNode>}}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Snapshot{
 pub profile_revision:i64,pub entries:Vec<Entry>,pub active_profile_id:Option<String>,pub layout:Layout
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct CaptureBinding{
 pub profile_id:String,pub expected_host:String,pub expected_port:u16,pub expected_username:String
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Capture{
 pub expected_profile_revision:i64,pub ordered:Vec<CaptureBinding>,pub active_profile_id:Option<String>,pub layout:Layout
}
#[derive(Deserialize)]
#[serde(tag="kind",rename_all="camelCase",rename_all_fields="camelCase",deny_unknown_fields)]
pub enum Action{
 Create{name:String,capture:Capture},
 Replace{id:String,generation:String,capture:Capture},
 Rename{id:String,generation:String,name:String},
 Delete{id:String,generation:String}
}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct Request{pub expected_workspace_revision:i64,pub confirmed:bool,pub action:Action}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct PreviewRequest{pub expected_workspace_revision:i64,pub id:String,pub generation:String}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Summary{pub id:String,pub generation:String,pub name:String,pub profile_revision:i64,pub tab_count:usize,pub stale:bool}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Catalog{pub revision:i64,pub current_profile_revision:i64,pub workspaces:Vec<Summary>}
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct Preview{pub workspace_revision:i64,pub current_profile_revision:i64,pub id:String,pub generation:String,pub name:String,pub snapshot:Snapshot,pub can_restore:bool,pub blocked_reason:Option<&'static str>}
#[derive(Clone,Copy,PartialEq,Eq)] enum Table{Legacy,Tree}
impl Table{fn name(self)->&'static str{match self{Self::Legacy=>"tac_workspace",Self::Tree=>"tac_workspace_v2"}}}
fn table_for(layout:&Layout)->Table{if matches!(layout,Layout::MultiSplit{..}){Table::Tree}else{Table::Legacy}}
struct Record{id:String,generation:String,name:String,snapshot:Snapshot,table:Table}
fn walk_tree<'a>(node:&'a WorkspaceNode,depth:usize,allowed:&HashSet<&str>,leaves:&mut HashSet<&'a str>)->Result<(),String>{
 if depth>MAX_TREE_DEPTH{return Err("workspace split tree too deep".into())}
 match node{
 WorkspaceNode::Leaf{profile_id}=>{valid_id(profile_id)?;if !allowed.contains(profile_id.as_str())||!leaves.insert(profile_id.as_str())||leaves.len()>MAX_TABS{return Err("invalid workspace leaf".into())}},
 WorkspaceNode::Branch{ratio_basis_points,first,second,..}=>{if !(2200..=7800).contains(ratio_basis_points){return Err("invalid workspace split ratio".into())}walk_tree(first,depth+1,allowed,leaves)?;walk_tree(second,depth+1,allowed,leaves)?;}
 }Ok(())
}

fn validate_snapshot(s:&Snapshot)->Result<(),String>{
 if !valid_revision(s.profile_revision)||s.entries.is_empty()||s.entries.len()>MAX_TABS{return Err("invalid workspace snapshot".into())}
 let mut seen=HashSet::new();for e in &s.entries{valid_id(&e.profile_id)?;if clean_label(&e.label)?!=e.label||!seen.insert(e.profile_id.as_str()){return Err("duplicate profile or invalid workspace label".into())}}
 if s.active_profile_id.as_deref().is_some_and(|id|!seen.contains(id)){return Err("workspace active profile missing".into())}
 match &s.layout{
 Layout::Tabbed=>{},
 Layout::Split{first_profile_id,second_profile_id,ratio_basis_points,..}=>{
 if first_profile_id==second_profile_id||!seen.contains(first_profile_id.as_str())||!seen.contains(second_profile_id.as_str())||!(2200..=7800).contains(ratio_basis_points)||!s.active_profile_id.as_ref().is_some_and(|id|id==first_profile_id||id==second_profile_id){return Err("invalid workspace split".into())}
 },
 Layout::MultiSplit{layout_version,tree}=>{if *layout_version!=2{return Err("unsupported workspace layout version".into())}let mut leaves=HashSet::new();walk_tree(tree,0,&seen,&mut leaves)?;if leaves.len()<3||!s.active_profile_id.as_deref().is_some_and(|id|leaves.contains(id)){return Err("invalid multi-pane workspace".into())}}
 }
 Ok(())
}
fn encoded(s:&Snapshot)->Result<String,String>{validate_snapshot(s)?;let value=serde_json::to_string(s).map_err(|_|"workspace encoding failed")?;if value.len()>MAX_BODY{return Err("workspace snapshot too large".into())}Ok(value)}
fn table_records(c:&Connection,table:Table)->Result<Vec<Record>,String>{
 let sql=format!("SELECT id,generation,name,CASE WHEN length(CAST(body AS BLOB))<=8192 THEN body ELSE NULL END FROM {} ORDER BY name COLLATE NOCASE,id LIMIT 17",table.name());
 let mut q=db(c.prepare(&sql))?;
 let rows=db(db(q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,String>(3)?))))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if rows.len()>MAX_WORKSPACES{return Err("workspace cap exceeded".into())}
 let mut names=HashSet::new();let mut out=vec![];
 for(id,generation,name,body)in rows{
  valid_id(&id)?;valid_id(&generation)?;if clean_label(&name)?!=name||!names.insert(name.to_lowercase()){return Err("invalid or duplicate workspace name".into())}
  let snapshot:Snapshot=serde_json::from_str(&body).map_err(|_|"invalid workspace data")?;validate_snapshot(&snapshot)?;
  if table_for(&snapshot.layout)!=table{return Err("workspace layout table mismatch".into())}
  out.push(Record{id,generation,name,snapshot,table});
 }
 Ok(out)
}
fn records(c:&Connection)->Result<Vec<Record>,String>{
 let mut out=table_records(c,Table::Legacy)?;out.extend(table_records(c,Table::Tree)?);
 // An older binary may create a name equal to an unseen v2 name. Both IDs stay readable.
 // New writes prohibit duplicate names across versions; never fail the entire catalog for that old-binary case.
 let mut ids=HashSet::new();if out.iter().any(|r|!ids.insert(r.id.clone())){return Err("duplicate workspace identifier".into())}
 out.sort_by(|a,b|a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.id.cmp(&b.id)));Ok(out)
}
struct Saved{label:String,host:String,port:u16,user:String}
// Read only the necessary existing saved metadata; never credential refs or logs.
fn current_profiles(c:&Connection)->Result<HashMap<String,Saved>,String>{
 let mut q=db(c.prepare("SELECT id,name,host,port,username FROM profiles LIMIT 65"))?;
 let rows=db(db(q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,String>(2)?,r.get::<_,u16>(3)?,r.get::<_,String>(4)?))))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if rows.len()>super::CAP as usize{return Err("profile cap exceeded".into())}
 let mut result=HashMap::new();
 for(id,label,host,port,user)in rows{valid_id(&id)?;let endpoint=profile_endpoint(&host,port,&user)?;if endpoint.host()!=host{return Err("stored identity not normalized".into())}result.insert(id,Saved{label,host,port,user});}
 Ok(result)
}
fn capture(c:&Connection,r:Capture)->Result<Snapshot,String>{
 let profile_revision=organization::rev(c)?;
 if profile_revision!=r.expected_profile_revision||r.ordered.is_empty()||r.ordered.len()>MAX_TABS{return Err("profile catalog changed or workspace selection invalid".into())}
 let profiles=current_profiles(c)?;let mut entries=vec![];
 for b in r.ordered{
  valid_id(&b.profile_id)?;
  let saved=profiles.get(&b.profile_id).ok_or("saved profile no longer exists")?;
  // Exact endpoint/user validation in ephemeral request; never persisted in snapshot.
  let ep=profile_endpoint(&b.expected_host,b.expected_port,&b.expected_username)?;
  if ep.host()!=b.expected_host||saved.host!=b.expected_host||saved.port!=b.expected_port||saved.user!=b.expected_username{return Err("saved profile identity changed".into())}
  let label=clean_label(&saved.label)?;
  entries.push(Entry{profile_id:b.profile_id,label});
 }
 let s=Snapshot{profile_revision,entries,active_profile_id:r.active_profile_id,layout:r.layout};
 validate_snapshot(&s)?;Ok(s)
}
fn catalog_snapshot(c:&Connection)->Result<Catalog,String>{
 let current_profile_revision=organization::rev(c)?;
 let workspaces=records(c)?.into_iter().map(|r|Summary{id:r.id,generation:r.generation,name:r.name,profile_revision:r.snapshot.profile_revision,tab_count:r.snapshot.entries.len(),stale:r.snapshot.profile_revision!=current_profile_revision}).collect();
 Ok(Catalog{revision:revision(c)?,current_profile_revision,workspaces})
}
pub fn catalog(c:&mut Connection)->Result<Catalog,String>{let tx=db(c.transaction())?;let out=catalog_snapshot(&tx)?;db(tx.commit())?;Ok(out)}
fn current_record<'a>(rows:&'a [Record],id:&str,generation:&str)->Result<&'a Record,String>{
 valid_id(id)?;valid_id(generation)?;rows.iter().find(|r|r.id==id&&r.generation==generation).ok_or_else(||"workspace changed; refresh and review".into())
}
fn available_name(rows:&[Record],name:&str,except:Option<&str>)->Result<(),String>{if rows.iter().any(|r|Some(r.id.as_str())!=except&&r.name.to_lowercase()==name.to_lowercase()){return Err("duplicate workspace name".into())}Ok(())}
fn one(n:usize)->Result<(),String>{if n==1{Ok(())}else{Err("workspace mutation not applied".into())}}
pub fn apply(c:&mut Connection,req:Request)->Result<Catalog,String>{
 if !req.confirmed{return Err("explicit workspace change confirmation required".into())}
 let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
 let old=revision(&tx)?;if old!=req.expected_workspace_revision{return Err("workspace catalog changed; refresh and review".into())}
 let rows=records(&tx)?;
 match req.action{
  Action::Create{name,capture:r}=>{if rows.len()>=MAX_WORKSPACES{return Err("workspace cap reached".into())}let name=clean_label(&name)?;available_name(&rows,&name,None)?;let snapshot=capture(&tx,r)?;let table=table_for(&snapshot.layout);let body=encoded(&snapshot)?;let sql=format!("INSERT INTO {} VALUES(?1,?2,?3,?4)",table.name());one(db(tx.execute(&sql,params![uuid(),uuid(),name,body]))?)?}
  Action::Replace{id,generation,capture:r}=>{let previous=current_record(&rows,&id,&generation)?;let snapshot=capture(&tx,r)?;let table=table_for(&snapshot.layout);let body=encoded(&snapshot)?;
   if table==previous.table{let sql=format!("UPDATE {} SET generation=?1,body=?2 WHERE id=?3 AND generation=?4",table.name());one(db(tx.execute(&sql,params![uuid(),body,id,generation]))?)?}
   else{if rows.iter().filter(|r|r.table==table).count()>=MAX_WORKSPACES{return Err("workspace version cap reached".into())}available_name(&rows,&previous.name,Some(&id))?;let del=format!("DELETE FROM {} WHERE id=?1 AND generation=?2",previous.table.name());one(db(tx.execute(&del,params![id,generation]))?)?;let insert=format!("INSERT INTO {} VALUES(?1,?2,?3,?4)",table.name());one(db(tx.execute(&insert,params![id,uuid(),previous.name,body]))?)?}}
  Action::Rename{id,generation,name}=>{let previous=current_record(&rows,&id,&generation)?;let name=clean_label(&name)?;available_name(&rows,&name,Some(&id))?;let sql=format!("UPDATE {} SET generation=?1,name=?2 WHERE id=?3 AND generation=?4",previous.table.name());one(db(tx.execute(&sql,params![uuid(),name,id,generation]))?)?}
  Action::Delete{id,generation}=>{let previous=current_record(&rows,&id,&generation)?;let sql=format!("DELETE FROM {} WHERE id=?1 AND generation=?2",previous.table.name());one(db(tx.execute(&sql,params![id,generation]))?)?}
 }
 let next=old.checked_add(1).filter(|n|valid_revision(*n)).ok_or("workspace revision exhausted")?;
 one(db(tx.execute("UPDATE tac_workspace_revision SET revision=?1 WHERE only_id=1 AND revision=?2",params![next,old]))?)?;
 let out=catalog_snapshot(&tx)?;db(tx.commit())?;Ok(out)
}
pub fn preview(c:&mut Connection,req:PreviewRequest)->Result<Preview,String>{
 let tx=db(c.transaction())?;let workspace_revision=revision(&tx)?;
 if workspace_revision!=req.expected_workspace_revision{return Err("workspace catalog changed; refresh and review".into())}
 valid_id(&req.id)?;valid_id(&req.generation)?;
 let r=records(&tx)?.into_iter().find(|r|r.id==req.id&&r.generation==req.generation).ok_or("workspace changed or missing")?;
 let current_profile_revision=organization::rev(&tx)?;
 // v54 has no per-SSH-profile generation. Global profile revision is a conservative
 // persisted fence; any metadata change invalidates restore. Recent activity has its own revision.
 let mut reason=if current_profile_revision!=r.snapshot.profile_revision{Some("profile-catalog-changed")}else{None};
 if reason.is_none(){let p=current_profiles(&tx)?;if !r.snapshot.entries.iter().all(|e|p.get(&e.profile_id).is_some_and(|saved|clean_label(&saved.label).ok().as_deref()==Some(e.label.as_str()))){reason=Some("saved-profile-changed-or-missing")}}
 let out=Preview{workspace_revision,current_profile_revision,id:r.id,generation:r.generation,name:r.name,snapshot:r.snapshot,can_restore:reason.is_none(),blocked_reason:reason};
 db(tx.commit())?;Ok(out)
}
// Main window only; read/mutate metadata, never invoke connection or window actors.
#[tauri::command]
pub fn workspace_catalog(window:WebviewWindow,state:State<'_,ProfileStore>)->Result<Catalog,String>{source(&window)?;let mut c=state.conn.lock().map_err(|_|"workspace metadata unavailable")?;catalog(&mut c)}
#[tauri::command]
pub fn workspace_apply(window:WebviewWindow,state:State<'_,ProfileStore>,req:Request)->Result<Catalog,String>{source(&window)?;let mut c=state.conn.lock().map_err(|_|"workspace metadata unavailable")?;apply(&mut c,req)}
#[tauri::command]
pub fn workspace_preview(window:WebviewWindow,state:State<'_,ProfileStore>,req:PreviewRequest)->Result<Preview,String>{source(&window)?;let mut c=state.conn.lock().map_err(|_|"workspace metadata unavailable")?;preview(&mut c,req)}
#[cfg(test)]mod tests{
 use super::*;
 fn setup()->(Connection,String,String){
  let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();migrate(&c).unwrap();
  let a=uuid();let b=uuid();
  c.execute("INSERT INTO profiles(id,name,host,port,username) VALUES(?1,'Generated A','127.0.0.1',2201,'fixture-user'),(?2,'Generated B','127.0.0.1',2202,'fixture-user')",params![a,b]).unwrap();
  organization::ensure_profile(&c,&a).unwrap();organization::ensure_profile(&c,&b).unwrap();organization::bump(&c).unwrap();
  (c,a,b)
 }
 fn cap(c:&Connection,a:&str,b:&str)->Capture{Capture{expected_profile_revision:organization::rev(c).unwrap(),ordered:vec![CaptureBinding{profile_id:b.into(),expected_host:"127.0.0.1".into(),expected_port:2202,expected_username:"fixture-user".into()},CaptureBinding{profile_id:a.into(),expected_host:"127.0.0.1".into(),expected_port:2201,expected_username:"fixture-user".into()}],active_profile_id:Some(a.into()),layout:Layout::Split{direction:Direction::Row,first_profile_id:b.into(),second_profile_id:a.into(),ratio_basis_points:4200}}}
 fn act(c:&mut Connection,a:Action)->Result<Catalog,String>{let r=revision(c)?;apply(c,Request{expected_workspace_revision:r,confirmed:true,action:a})}
 fn create(c:&mut Connection,a:&str,b:&str,name:&str)->Summary{let capture=cap(c,a,b);act(c,Action::Create{name:name.into(),capture}).unwrap().workspaces.into_iter().find(|s|s.name==name).unwrap()}
 fn request(c:&Connection,s:&Summary)->PreviewRequest{PreviewRequest{expected_workspace_revision:revision(c).unwrap(),id:s.id.clone(),generation:s.generation.clone()}}
 #[test]fn generated_order_layout_and_profile_revision_unchanged(){
  let(mut c,a,b)=setup();let profile_revision=organization::rev(&c).unwrap();let s=create(&mut c,&a,&b,"Lab");
  let req=request(&c,&s);let p=preview(&mut c,req).unwrap();assert!(p.can_restore);assert_eq!(p.snapshot.entries.iter().map(|e|e.profile_id.as_str()).collect::<Vec<_>>(),vec![b.as_str(),a.as_str()]);
  assert_eq!(p.snapshot.active_profile_id.as_deref(),Some(a.as_str()));assert_eq!(p.snapshot.layout,Layout::Split{direction:Direction::Row,first_profile_id:b.clone(),second_profile_id:a.clone(),ratio_basis_points:4200});
  let body:String=c.query_row("SELECT body FROM tac_workspace",[],|r|r.get(0)).unwrap();assert!(!body.contains("127.0.0.1")&&!body.contains("fixture-user")&&!body.contains("expectedHost"));
  assert_eq!(organization::rev(&c).unwrap(),profile_revision);
  let renamed=act(&mut c,Action::Rename{id:s.id.clone(),generation:s.generation.clone(),name:"Renamed".into()}).unwrap().workspaces[0].clone();
  assert_ne!(renamed.generation,s.generation);let stale=request(&c,&s);assert!(preview(&mut c,stale).is_err());
  let mut capture=cap(&c,&a,&b);capture.layout=Layout::Tabbed;capture.active_profile_id=None;
  let replaced=act(&mut c,Action::Replace{id:renamed.id.clone(),generation:renamed.generation.clone(),capture}).unwrap().workspaces[0].clone();
  let req=request(&c,&replaced);assert!(preview(&mut c,req).unwrap().can_restore);
  organization::bump(&c).unwrap();let req=request(&c,&replaced);let p=preview(&mut c,req).unwrap();assert!(!p.can_restore);assert_eq!(p.blocked_reason,Some("profile-catalog-changed"));
  assert!(catalog(&mut c).unwrap().workspaces[0].stale);
  act(&mut c,Action::Delete{id:replaced.id,generation:replaced.generation}).unwrap();assert!(catalog(&mut c).unwrap().workspaces.is_empty());
 }
 #[test]fn invalid_capture_confirmation_and_stale_are_atomic(){
  let(mut c,a,b)=setup();let rev=revision(&c).unwrap();let s=create(&mut c,&a,&b,"Lab");let before=serde_json::to_string(&catalog(&mut c).unwrap()).unwrap();
  let mut duplicate=cap(&c,&a,&b);duplicate.ordered[1].profile_id=b.clone();
  let mut wrong=cap(&c,&a,&b);wrong.ordered[0].expected_port=9999;
  let mut stale=cap(&c,&a,&b);stale.expected_profile_revision-=1;
  let mut split=cap(&c,&a,&b);split.layout=Layout::Split{direction:Direction::Column,first_profile_id:a.clone(),second_profile_id:b.clone(),ratio_basis_points:1000};
  let mut active=cap(&c,&a,&b);active.active_profile_id=Some(uuid());
  for capture in [duplicate,wrong,stale,split,active]{assert!(act(&mut c,Action::Create{name:"Other".into(),capture}).is_err())}
  let valid=cap(&c,&a,&b);assert!(act(&mut c,Action::Create{name:"lab".into(),capture:valid}).is_err());
  assert!(apply(&mut c,Request{expected_workspace_revision:rev,confirmed:true,action:Action::Delete{id:s.id.clone(),generation:s.generation.clone()}}).is_err());
  let r=revision(&c).unwrap();assert!(apply(&mut c,Request{expected_workspace_revision:r,confirmed:false,action:Action::Delete{id:s.id.clone(),generation:s.generation.clone()}}).is_err());
  assert!(act(&mut c,Action::Rename{id:s.id.clone(),generation:uuid(),name:"Other".into()}).is_err());
  assert_eq!(serde_json::to_string(&catalog(&mut c).unwrap()).unwrap(),before);
  c.execute_batch("CREATE TRIGGER test_workspace_abort BEFORE UPDATE ON tac_workspace_revision BEGIN SELECT RAISE(ABORT,'generated rollback'); END;").unwrap();
  assert!(act(&mut c,Action::Rename{id:s.id,generation:s.generation,name:"Other".into()}).is_err());assert_eq!(serde_json::to_string(&catalog(&mut c).unwrap()).unwrap(),before);
 }
 #[test]fn cap_strict_json_and_missing_profile_fail_closed(){
  let(mut c,a,b)=setup();
  for i in 0..MAX_WORKSPACES{create(&mut c,&a,&b,&format!("Generated {i}"));}
  let capture=cap(&c,&a,&b);assert!(act(&mut c,Action::Create{name:"Overflow".into(),capture}).is_err());
  let cat=catalog(&mut c).unwrap();assert_eq!(cat.workspaces.len(),MAX_WORKSPACES);let s=cat.workspaces[0].clone();
  // Simulate an externally missing reference without revision bump; still fail closed.
  c.execute("DELETE FROM profiles WHERE id=?1",params![a]).unwrap();let req=request(&c,&s);let p=preview(&mut c,req).unwrap();assert!(!p.can_restore);assert_eq!(p.blocked_reason,Some("saved-profile-changed-or-missing"));
  let body:String=c.query_row("SELECT body FROM tac_workspace WHERE id=?1",params![s.id],|r|r.get(0)).unwrap();
  let mut value:serde_json::Value=serde_json::from_str(&body).unwrap();value.as_object_mut().unwrap().insert("actorId".into(),serde_json::Value::String("fixture-not-persisted".into()));
  c.execute("UPDATE tac_workspace SET body=?1 WHERE id=?2",params![value.to_string(),s.id]).unwrap();
  assert!(catalog(&mut c).is_err());
 }
 #[test]fn generated_v2_eight_leaf_legacy_table_rollback_and_strict_tree(){
  let(mut c,a,b)=setup();let old=create(&mut c,&a,&b,"Legacy split");let legacy_body:String=c.query_row("SELECT body FROM tac_workspace WHERE id=?1",params![old.id],|r|r.get(0)).unwrap();
  let mut ids=vec![a.clone(),b.clone()];for i in 2..8{let id=uuid();c.execute("INSERT INTO profiles(id,name,host,port,username) VALUES(?1,?2,'127.0.0.1',?3,'fixture-user')",params![id,format!("Generated pane {i}"),2201+i as u16]).unwrap();organization::ensure_profile(&c,&id).unwrap();ids.push(id)}organization::bump(&c).unwrap();
  fn tree(ids:&[String])->WorkspaceNode{if ids.len()==1{return WorkspaceNode::Leaf{profile_id:ids[0].clone()}}let n=ids.len()/2;WorkspaceNode::Branch{direction:if ids.len()==8{Direction::Column}else{Direction::Row},ratio_basis_points:5000,first:Box::new(tree(&ids[..n])),second:Box::new(tree(&ids[n..]))}}
  fn capture8(c:&Connection,ids:&[String])->Capture{Capture{expected_profile_revision:organization::rev(c).unwrap(),ordered:ids.iter().enumerate().map(|(i,id)|CaptureBinding{profile_id:id.clone(),expected_host:"127.0.0.1".into(),expected_port:2201+i as u16,expected_username:"fixture-user".into()}).collect(),active_profile_id:Some(ids[0].clone()),layout:Layout::MultiSplit{layout_version:2,tree:tree(ids)}}}
  let revision0=organization::rev(&c).unwrap();let cap=capture8(&c,&ids);let cat=act(&mut c,Action::Create{name:"Eight pane".into(),capture:cap}).unwrap();let row=cat.workspaces.iter().find(|r|r.name=="Eight pane").unwrap().clone();let req=request(&c,&row);let previewed=preview(&mut c,req).unwrap();assert!(previewed.can_restore);assert_eq!(previewed.snapshot.entries.len(),8);assert_eq!(previewed.snapshot.layout,Layout::MultiSplit{layout_version:2,tree:tree(&ids)});assert_eq!(organization::rev(&c).unwrap(),revision0);
  let old_after:String=c.query_row("SELECT body FROM tac_workspace WHERE id=?1",params![old.id],|r|r.get(0)).unwrap();assert_eq!(legacy_body,old_after);assert_eq!(c.query_row("SELECT count(*) FROM tac_workspace",[],|r|r.get::<_,i64>(0)).unwrap(),1);let v2:String=c.query_row("SELECT body FROM tac_workspace_v2 WHERE id=?1",params![row.id],|r|r.get(0)).unwrap();assert!(!v2.contains("127.0.0.1")&&!v2.contains("fixture-user")&&!v2.contains("actorId"));
  let before=serde_json::to_string(&catalog(&mut c).unwrap()).unwrap();let mut duplicate=capture8(&c,&ids);let bad=vec![ids[0].clone(),ids[0].clone(),ids[2].clone()];duplicate.layout=Layout::MultiSplit{layout_version:2,tree:tree(&bad)};assert!(act(&mut c,Action::Create{name:"duplicate".into(),capture:duplicate}).is_err());
  let mut wrong=capture8(&c,&ids);wrong.layout=Layout::MultiSplit{layout_version:3,tree:tree(&ids)};assert!(act(&mut c,Action::Create{name:"wrong version".into(),capture:wrong}).is_err());
  let mut foreign=capture8(&c,&ids);let unknown=vec![ids[0].clone(),ids[1].clone(),uuid()];foreign.layout=Layout::MultiSplit{layout_version:2,tree:tree(&unknown)};assert!(act(&mut c,Action::Create{name:"foreign".into(),capture:foreign}).is_err());
  assert_eq!(serde_json::to_string(&catalog(&mut c).unwrap()).unwrap(),before);
  // Cross-table replace is atomic: old layout only visible to older reader until explicit change; rollback preserves both.
  c.execute_batch("CREATE TRIGGER generated_workspace_v2_abort BEFORE UPDATE ON tac_workspace_revision BEGIN SELECT RAISE(ABORT,'rollback'); END;").unwrap();let cap=capture8(&c,&ids);assert!(act(&mut c,Action::Replace{id:old.id.clone(),generation:old.generation.clone(),capture:cap}).is_err());assert_eq!(serde_json::to_string(&catalog(&mut c).unwrap()).unwrap(),before);c.execute_batch("DROP TRIGGER generated_workspace_v2_abort").unwrap();
  let cap=capture8(&c,&ids);let after=act(&mut c,Action::Replace{id:old.id.clone(),generation:old.generation.clone(),capture:cap}).unwrap();assert_eq!(c.query_row("SELECT count(*) FROM tac_workspace",[],|r|r.get::<_,i64>(0)).unwrap(),0);assert_eq!(c.query_row("SELECT count(*) FROM tac_workspace_v2",[],|r|r.get::<_,i64>(0)).unwrap(),2);assert_eq!(after.workspaces.len(),2);assert!(after.workspaces.iter().any(|r|r.id==old.id&&r.generation!=old.generation));
 }

}
