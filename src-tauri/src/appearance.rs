
use std::{path::PathBuf,sync::{Mutex,atomic::{AtomicU64,Ordering}}};
use rusqlite::{Connection,params,OptionalExtension};
use serde::{Deserialize,Serialize};
use tauri::{State,WebviewWindow};
const COLOR_KEYS:[&str;15]=["bg","panel","bar","field","line","text","muted","accent","select","hover","terminal","termtext","termPrompt","termDim","termBlue"];
const DARK:[&str;15]=["#171b21","#20252c","#1b2027","#171c22","#363d47","#e2e7eb","#a0aab7","#93c5b0","#30463e","#303740","#11161b","#d3dfdc","#a5ddbc","#a2b3bd","#aac9eb"];
const LIGHT:[&str;15]=["#ffffff","#f9f7f2","#f1eee6","#ffffff","#d7d3ca","#292b2e","#55585b","#41464b","#e5e6e7","#eeeeef","#162025","#e8efec","#a5ddbc","#a2b3bd","#aac9eb"];
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="lowercase")]
enum Mode{System,Dark,Light,Custom}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(rename_all="lowercase")]
enum Base{Dark,Light}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
struct Theme{id:String,name:String,base:Base,colors:std::collections::BTreeMap<String,String>}
#[derive(Clone,Debug,Serialize,Deserialize,PartialEq,Eq)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct Prefs{mode:Mode,active_id:Option<String>,themes:Vec<Theme>}
impl Default for Prefs{fn default()->Self{Self{mode:Mode::Dark,active_id:None,themes:vec![]}}}
#[derive(Clone,Debug,Serialize)]
pub struct Snapshot{revision:u64,prefs:Prefs}
#[derive(Deserialize)]
#[serde(deny_unknown_fields,rename_all="camelCase")]
pub struct SaveRequest{expected_revision:u64,prefs:Prefs,confirmed:bool}
pub struct AppearanceStore{conn:Mutex<Connection>,rev:AtomicU64}
fn rgb(s:&str)->Option<[u8;3]>{
 let b=s.as_bytes();if b.len()!=7||b[0]!=b'#'||!b[1..].iter().all(u8::is_ascii_hexdigit){return None}
 Some([u8::from_str_radix(&s[1..3],16).ok()?,u8::from_str_radix(&s[3..5],16).ok()?,u8::from_str_radix(&s[5..7],16).ok()?])
}
fn luminance(c:[u8;3])->f64{let v=c.map(|x|{let a=f64::from(x)/255.;if a<=0.04045{a/12.92}else{((a+0.055)/1.055).powf(2.4)}});0.2126*v[0]+0.7152*v[1]+0.0722*v[2]}
fn ratio(a:[u8;3],b:[u8;3])->f64{let a=luminance(a);let b=luminance(b);(a.max(b)+0.05)/(a.min(b)+0.05)}
fn blend(a:[u8;3],b:[u8;3],percent:u16)->[u8;3]{std::array::from_fn(|i|((u16::from(a[i])*(100-percent)+u16::from(b[i])*percent+50)/100) as u8)}
fn validate_colors(c:&std::collections::BTreeMap<String,String>)->Result<(),String>{
 if c.len()!=COLOR_KEYS.len()||!COLOR_KEYS.iter().all(|k|c.get(*k).is_some_and(|v|rgb(v).is_some())){return Err("exact 15 HEX palette required".into())}
 let v=|k:&str|rgb(c.get(k).expect("validated color")).expect("validated hex");
 for surface in ["bg","panel","bar","field","hover"]{for fg in ["text","muted","accent"]{if ratio(v(fg),v(surface))<4.5{return Err("UI text contrast must be at least 4.5:1".into())}}}
 for fg in [v("text"),v("accent"),blend(v("muted"),v("text"),20)]{if ratio(fg,v("select"))<4.5{return Err("selection contrast must be at least 4.5:1".into())}}
 for fg in ["termtext","termPrompt","termDim","termBlue"]{if ratio(v(fg),v("terminal"))<4.5{return Err("terminal contrast must be at least 4.5:1".into())}}
 if ratio(v("termtext"),blend(v("terminal"),v("termPrompt"),25))<4.5{return Err("terminal selection contrast must be at least 4.5:1".into())}
 Ok(())
}
fn validate(p:&Prefs)->Result<(),String>{
 if p.themes.len()>40{return Err("theme limit 40".into())}
 let mut ids=std::collections::HashSet::new();let mut names=std::collections::HashSet::new();
 for t in &p.themes{
  if uuid::Uuid::parse_str(&t.id).is_err()||!ids.insert(&t.id)||t.name.trim()!=t.name||t.name.is_empty()||t.name.chars().count()>45||t.name.len()>180||t.name.chars().any(|c|c.is_control()||matches!(c as u32,0x202a..=0x202e|0x2066..=0x2069))||!names.insert(t.name.to_lowercase()){return Err("invalid or duplicate theme identity".into())}
  validate_colors(&t.colors)?;
 }
 if p.mode==Mode::Custom{if !p.active_id.as_ref().is_some_and(|id|ids.contains(id)){return Err("selected theme does not exist".into())}}
 else if p.active_id.is_some(){return Err("built-in theme cannot have custom active ID".into())}
 Ok(())
}
fn init(conn:&Connection)->Result<u64,String>{
 conn.execute_batch("CREATE TABLE IF NOT EXISTS appearance (only_id INTEGER PRIMARY KEY CHECK(only_id=1), revision INTEGER NOT NULL CHECK(revision>=0), prefs TEXT NOT NULL CHECK(length(prefs)<=32768));").map_err(|_|"appearance schema unavailable")?;
 conn.query_row("SELECT revision FROM appearance WHERE only_id=1",[],|r|r.get::<_,i64>(0)).optional().map_err(|_|"appearance revision unavailable").and_then(|r|u64::try_from(r.unwrap_or(0)).map_err(|_|"appearance revision invalid")).map_err(str::to_owned)
}
fn read(conn:&Connection)->Result<Snapshot,String>{
 let row=conn.query_row("SELECT revision,prefs FROM appearance WHERE only_id=1",[],|r|Ok((r.get::<_,i64>(0)?,r.get::<_,String>(1)?))).optional().map_err(|_|"appearance read failed")?;
 match row{
 None=>Ok(Snapshot{revision:0,prefs:Prefs::default()}),
 Some((revision,data))=>{if data.len()>32768{return Err("appearance storage invalid".into())}let prefs:Prefs=serde_json::from_str(&data).map_err(|_|"appearance storage invalid")?;validate(&prefs)?;Ok(Snapshot{revision:u64::try_from(revision).map_err(|_|"appearance revision invalid")?,prefs})}
 }
}
impl AppearanceStore{
 pub fn new(path:PathBuf)->Result<Self,String>{let conn=Connection::open(path).map_err(|_|"appearance storage unavailable")?;Self::from_conn(conn)}
 fn from_conn(conn:Connection)->Result<Self,String>{let rev=init(&conn)?;Ok(Self{conn:Mutex::new(conn),rev:AtomicU64::new(rev)})}
 pub fn revision(&self)->u64{self.rev.load(Ordering::Acquire)}
 fn save(&self,req:SaveRequest)->Result<Snapshot,String>{
  if !req.confirmed{return Err("explicit appearance apply required".into())}
  validate(&req.prefs)?;
  let data=serde_json::to_string(&req.prefs).map_err(|_|"appearance serialization failed")?;
  if data.len()>32768{return Err("appearance exceeds storage limit".into())}
  let mut conn=self.conn.lock().map_err(|_|"appearance storage unavailable")?;
  let tx=conn.transaction().map_err(|_|"appearance transaction unavailable")?;
  let old=read(&tx)?;if old.revision!=req.expected_revision{return Err("appearance changed; reopen settings".into())}
  let rev=old.revision.checked_add(1).filter(|n|*n<=i64::MAX as u64).ok_or("appearance revision overflow")?;
  tx.execute("INSERT INTO appearance(only_id,revision,prefs) VALUES (1,?1,?2) ON CONFLICT(only_id) DO UPDATE SET revision=excluded.revision,prefs=excluded.prefs",params![rev as i64,data]).map_err(|_|"appearance save failed")?;
  tx.commit().map_err(|_|"appearance commit failed")?;
  self.rev.store(rev,Ordering::Release);Ok(Snapshot{revision:rev,prefs:req.prefs})
 }
}
#[tauri::command]
pub fn appearance_get(window:WebviewWindow,state:State<'_,AppearanceStore>,app:State<'_,super::AppState>, sftp:State<'_,super::sftp_ipc::scoped::ScopedSftpState>)->Result<Snapshot,String>{
 if window.label()!="main"{if window.label().starts_with("tac-sftp-child-"){super::sftp_ipc::scoped::verify_sftp_child(&sftp,window.label())?;}else{super::child_info(window,app)?;}}
 let c=state.conn.lock().map_err(|_|"appearance storage unavailable")?;read(&c)
}
#[tauri::command]
pub fn appearance_apply(window:WebviewWindow,state:State<'_,AppearanceStore>,req:SaveRequest)->Result<Snapshot,String>{super::source(&window)?;state.save(req)}
#[cfg(test)]mod tests{
 use super::*;
 fn theme(arr:[&str;15])->Theme{Theme{id:uuid::Uuid::new_v4().to_string(),name:"Workbench custom".into(),base:Base::Dark,colors:COLOR_KEYS.iter().zip(arr).map(|(k,v)|(k.to_string(),v.to_string())).collect()}}
 #[test]fn approved_palette_contrast_and_bad_values(){validate_colors(&theme(DARK).colors).unwrap();validate_colors(&theme(LIGHT).colors).unwrap();let mut t=theme(DARK);t.colors.insert("text".into(),"#171b21".into());assert!(validate_colors(&t.colors).is_err());t.colors.insert("text".into(),"url(x)".into());assert!(validate_colors(&t.colors).is_err());}
 #[test]fn native_revision_and_cancel_no_overwrite(){
  let s=AppearanceStore::from_conn(Connection::open_in_memory().unwrap()).unwrap();let t=theme(DARK);
  let p=Prefs{mode:Mode::Custom,active_id:Some(t.id.clone()),themes:vec![t]};
  assert!(s.save(SaveRequest{expected_revision:0,prefs:p.clone(),confirmed:false}).is_err());assert_eq!(s.revision(),0);
  let a=s.save(SaveRequest{expected_revision:0,prefs:p.clone(),confirmed:true}).unwrap();assert_eq!(a.revision,1);
  assert!(s.save(SaveRequest{expected_revision:0,prefs:Prefs::default(),confirmed:true}).is_err());assert_eq!(read(&s.conn.lock().unwrap()).unwrap().prefs,p);
  let mut invalid=p.clone();invalid.themes[0].colors.insert("text".into(),"#171b21".into());assert!(s.save(SaveRequest{expected_revision:1,prefs:invalid,confirmed:true}).is_err());assert_eq!(s.revision(),1);
 }
}
