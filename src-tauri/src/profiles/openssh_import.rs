//! Deliberately restricted metadata paste importer, NOT OpenSSH config evaluation.
//! No file read, expansion, shell, proxy, identity, trust, auth, network or auto-connect.
use super::{organization,validate,ProfileInput,ProfileStore,CAP,source};
use rusqlite::{Connection,params,TransactionBehavior};
use serde::{Deserialize,Serialize};
use std::{collections::{HashMap,HashSet},sync::{Mutex,atomic::{AtomicU64,Ordering}},time::{Duration,Instant}};
use tauri::{State,WebviewWindow};
use uuid::Uuid;

const MAX_BYTES:usize=32*1024;
const MAX_LINES:usize=512;
const MAX_LINE:usize=1024;
const MAX_BLOCKS:usize=64;
const TTL:Duration=Duration::from_secs(300);
fn db<T>(r:rusqlite::Result<T>)->Result<T,String>{r.map_err(|_|"profile import storage unavailable".into())}

#[derive(Clone,Serialize,Debug,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub struct ImportIssue{pub line:usize,pub reason:&'static str,pub fatal:bool}
#[derive(Clone,Serialize,Debug,PartialEq,Eq)]
#[serde(rename_all="camelCase")]
pub struct ImportRow{pub row_id:String,pub line:usize,pub name:String,pub host:String,pub port:u16,pub username:String}
#[derive(Clone,Serialize)]
#[serde(rename_all="camelCase")]
pub struct ImportPreview{pub token:Option<String>,pub expected_revision:i64,pub remaining_slots:usize,pub rows:Vec<ImportRow>,pub issues:Vec<ImportIssue>}
#[derive(Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct CommitRequest{pub token:String,pub expected_revision:i64,pub selected_row_ids:Vec<String>,pub confirmed:bool}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct ImportResult{pub revision:i64,pub inserted_ids:Vec<String>}
struct Review{token:String,revision:i64,created:Instant,rows:Vec<ImportRow>}
#[derive(Default)]
pub struct OpenSshImportState{pending:Mutex<Option<Review>>, sequence:AtomicU64}
#[derive(Default)]
struct Block{line:usize,alias:String,host:Option<String>,user:Option<String>,port:Option<u16>,invalid:bool}
struct Parsed{rows:Vec<ImportRow>,issues:Vec<ImportIssue>}
fn issue(issues:&mut Vec<ImportIssue>,line:usize,reason:&'static str,fatal:bool){issues.push(ImportIssue{line,reason,fatal})}
fn literal_alias(s:&str)->bool{
 !s.is_empty()&&s.len()<=80&&s.as_bytes()[0].is_ascii_alphanumeric()&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'.'|b'_'|b'-'))
}
fn literal_user(s:&str)->bool{
 !s.is_empty()&&s.len()<=256&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'.'|b'_'|b'-'))
}
fn literal_host(s:&str)->bool{
 !s.is_empty()&&s.len()<=253&&s.bytes().all(|c|c.is_ascii_alphanumeric()||matches!(c,b'.'|b'-'|b':'))
}
fn fixed_port(s:&str)->Option<u16>{
 if s.is_empty()||s.len()>5||!s.bytes().all(|c|c.is_ascii_digit()){return None}
 s.parse::<u16>().ok().filter(|p|*p>0)
}
// No quoting/escaping is supported. For a quoted comment context, reject the
// value instead of interpreting syntax. No raw unsupported values in diagnostics.
fn directive(line:&str)->Option<(&str,&str)>{
 let text=line.split('#').next()?.trim_matches([' ','\t']);
 if text.is_empty(){return None}
 let end=text.find(|c:char|c==' '||c=='\t'||c=='=').unwrap_or(text.len());
 let key=&text[..end];let mut value=text[end..].trim_matches([' ','\t']);
 if let Some(rest)=value.strip_prefix('='){value=rest.trim_matches([' ','\t']);}
 Some((key,value))
}
fn normalized(line:usize,alias:String,host:String,user:String,port:u16)->Result<ImportRow,String>{
 let req=validate(ProfileInput{id:None,name:alias,host,port,username:user,settings:None,inherit_settings:false,expected_revision:None,terminal_appearance:None,tags:None,annotation_color:None,preserve_identity:false,sftp_override:None})?;
 Ok(ImportRow{row_id:format!("L{line}"),line,name:req.name,host:req.host,port:req.port,username:req.username})
}
fn parse(text:&str)->Result<Parsed,String>{
 if text.len()>MAX_BYTES{return Err("pasted configuration exceeds 32 KiB".into())}
 if text.lines().count()>MAX_LINES{return Err("pasted configuration exceeds 512 lines".into())}
 let mut issues=vec![];let mut blocks:Vec<Block>=vec![];let mut current:Option<Block>=None;
 for (i,raw) in text.lines().enumerate(){
  let line=i+1;
  if raw.len()>MAX_LINE{return Err("pasted configuration line exceeds limit".into())}
  if raw.chars().any(|c|c!='\t'&&(c.is_control()||matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))){issue(&mut issues,line,"invalid-control",true);continue}
  // Refuse ambiguous comment adjacency rather than guessing OpenSSH value parsing.
  if let Some(pos)=raw.find('#'){if pos>0&&!matches!(raw.as_bytes()[pos-1],b' '|b'\t'){issue(&mut issues,line,"unsupported-inline-comment",true);continue}}
  let Some((key,value))=directive(raw) else {continue};let key=key.to_ascii_lowercase();
  // These clauses affect matching/first-values, potentially across blocks.
  if matches!(key.as_str(),"include"|"match"|"canonicalizehostname"|"canonicaldomains"|"canonicalizefallbacklocal"|"canonicalizemaxdots"|"canonicalizepermittedcnames"){
   issue(&mut issues,line,"unsupported-global-matching-or-include",true);continue
  }
  if key=="host"{
   if let Some(b)=current.take(){blocks.push(b)}
   if blocks.len()>=MAX_BLOCKS{return Err("pasted configuration exceeds 64 Host blocks".into())}
   if !literal_alias(value){issue(&mut issues,line,"unsupported-host-pattern-or-alias",true);continue}
   current=Some(Block{line,alias:value.into(),..Block::default()});continue
  }
  let Some(b)=current.as_mut()else{issue(&mut issues,line,"unsupported-global-directive",true);continue};
  // Unknown, auth, identity, dynamic/Proxy/Exec options make this exact block
  // ineligible, even if connection metadata appears valid. Never read their values.
  let valid=match key.as_str(){
   "hostname"=>{if b.host.is_some(){issue(&mut issues,line,"duplicate-hostname",false);false}else if literal_host(value){b.host=Some(value.into());true}else{issue(&mut issues,line,"invalid-literal-hostname",false);false}},
   "user"=>{if b.user.is_some(){issue(&mut issues,line,"duplicate-user",false);false}else if literal_user(value){b.user=Some(value.into());true}else{issue(&mut issues,line,"invalid-literal-user",false);false}},
   "port"=>{if b.port.is_some(){issue(&mut issues,line,"duplicate-port",false);false}else if let Some(p)=fixed_port(value){b.port=Some(p);true}else{issue(&mut issues,line,"invalid-literal-port",false);false}},
   _=>{issue(&mut issues,line,"unsupported-block-directive",false);false}
  };
  if !valid{b.invalid=true;}
 }
 if let Some(b)=current.take(){blocks.push(b)}
 if blocks.is_empty()&&issues.is_empty(){issue(&mut issues,1,"no-literal-host-block",true)}
 // Duplicate alias conflicts include blocks with invalid directives. Never flatten
 // first-value semantics or choose one duplicate arbitrarily.
 let mut aliases=HashMap::<String,usize>::new();for b in &blocks{*aliases.entry(b.alias.to_ascii_lowercase()).or_default()+=1}
 let mut candidates=vec![];
 for b in blocks{
  if aliases.get(&b.alias.to_ascii_lowercase()).copied().unwrap_or(0)>1{issue(&mut issues,b.line,"duplicate-host-alias",false);continue}
  if b.invalid{continue}
  let (Some(host),Some(user),Some(port))=(b.host,b.user,b.port)else{issue(&mut issues,b.line,"missing-explicit-hostname-user-or-port",false);continue};
  match normalized(b.line,b.alias,host,user,port){Ok(row)=>candidates.push(row),Err(_)=>issue(&mut issues,b.line,"native-profile-validation-rejected",false)}
 }
 let mut counts=HashMap::<(String,u16,String),usize>::new();for r in &candidates{*counts.entry((r.host.clone(),r.port,r.username.clone())).or_default()+=1}
 let mut rows=vec![];for r in candidates{if counts.get(&(r.host.clone(),r.port,r.username.clone())).copied().unwrap_or(0)>1{issue(&mut issues,r.line,"duplicate-normalized-endpoint",false)}else{rows.push(r)}}
 if issues.iter().any(|i|i.fatal){rows.clear()}
 issues.sort_by_key(|i|i.line);Ok(Parsed{rows,issues})
}
struct Existing{names:HashSet<String>,endpoints:HashSet<(String,u16,String)>,count:usize}
fn existing(c:&Connection)->Result<Existing,String>{
 let mut q=db(c.prepare("SELECT name,host,port,username FROM profiles LIMIT 65"))?;
 let rows=db(db(q.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?,r.get::<_,u16>(2)?,r.get::<_,String>(3)?))))?.collect::<rusqlite::Result<Vec<_>>>())?;
 if rows.len()>CAP as usize{return Err("profile limit exceeded".into())}
 let mut names=HashSet::new();let mut endpoints=HashSet::new();let count=rows.len();
 for (name,host,port,user) in rows{let ep=super::profile_endpoint(&host,port,&user)?;if ep.host()!=host{return Err("stored profile is not normalized".into())}names.insert(name.to_lowercase());if !endpoints.insert((host,port,user)){return Err("stored endpoint conflict".into())}}
 Ok(Existing{names,endpoints,count})
}
fn conflicts(r:&ImportRow,e:&Existing)->Option<&'static str>{
 if e.endpoints.contains(&(r.host.clone(),r.port,r.username.clone())){Some("existing-endpoint-preserved")}else if e.names.contains(&r.name.to_lowercase()){Some("existing-profile-name-preserved")}else{None}
}
fn prepare(c:&mut Connection,text:&str)->Result<(i64,usize,Parsed),String>{
 let mut parsed=parse(text)?;let tx=db(c.transaction())?;let revision=organization::rev(&tx)?;let e=existing(&tx)?;let remaining=(CAP as usize).saturating_sub(e.count);
 parsed.rows.retain(|r|{if let Some(reason)=conflicts(r,&e){issue(&mut parsed.issues,r.line,reason,false);false}else{true}});
 if remaining==0&&!parsed.rows.is_empty(){for r in &parsed.rows{issue(&mut parsed.issues,r.line,"profile-capacity-reached",false)}parsed.rows.clear()}
 parsed.issues.sort_by_key(|i|i.line);db(tx.commit())?;Ok((revision,remaining,parsed))
}
fn take_review(state:&OpenSshImportState,req:&CommitRequest)->Result<Review,String>{
 if !req.confirmed{return Err("explicit selected import confirmation required".into())}
 let mut pending=state.pending.lock().map_err(|_|"import review unavailable")?;
 // Wrong/stale token cannot consume another still-valid preview.
 let matches=pending.as_ref().is_some_and(|r|r.token==req.token);
 if !matches{return Err("import review expired or changed".into())}
 let r=pending.take().ok_or("import review unavailable")?;
 if r.created.elapsed()>TTL||r.revision!=req.expected_revision{return Err("import review expired or changed".into())}
 Ok(r)
}
fn commit(c:&mut Connection,review:Review,req:&CommitRequest)->Result<ImportResult,String>{
 if !req.confirmed||review.token!=req.token||review.created.elapsed()>TTL||review.revision!=req.expected_revision{return Err("import review expired or changed".into())}
 if req.selected_row_ids.is_empty()||req.selected_row_ids.len()>MAX_BLOCKS{return Err("select one or more reviewed rows".into())}
 let selected:HashSet<_>=req.selected_row_ids.iter().map(String::as_str).collect();
 if selected.len()!=req.selected_row_ids.len()||!selected.iter().all(|id|review.rows.iter().any(|r|r.row_id==*id)){return Err("selected import rows changed".into())}
 let tx=db(c.transaction_with_behavior(TransactionBehavior::Immediate))?;
 if organization::rev(&tx)?!=req.expected_revision{return Err("catalog changed; refresh and review".into())}
 let mut e=existing(&tx)?;
 if e.count+selected.len()>CAP as usize{return Err("profile capacity reached".into())}
 let mut inserted_ids=vec![];
 for r in review.rows.into_iter().filter(|r|selected.contains(r.row_id.as_str())){
  // Re-use native canonicalization/validation, never profile_save (upserts an endpoint).
  let checked=normalized(r.line,r.name.clone(),r.host.clone(),r.username.clone(),r.port)?;
  if checked!=r||conflicts(&r,&e).is_some(){return Err("reviewed import conflicts; refresh and review".into())}
  let id=Uuid::new_v4().to_string();
  let n=db(tx.execute("INSERT INTO profiles(id,name,host,port,username) VALUES(?1,?2,?3,?4,?5)",params![id,r.name,r.host,r.port,r.username]))?;
  if n!=1{return Err("profile import insert failed".into())}
  organization::ensure_profile(&tx,&id)?;
  e.names.insert(r.name.to_lowercase());e.endpoints.insert((r.host,r.port,r.username));inserted_ids.push(id);
 }
 organization::bump(&tx)?;let revision=organization::rev(&tx)?;
 // Validate newly constructed metadata via existing reader (resolves inherited defaults).
 let _=super::list(&tx)?;
 db(tx.commit())?;Ok(ImportResult{revision,inserted_ids})
}
// Main-window only. One bounded ephemeral preview, raw source never stored.
#[tauri::command]
pub fn openssh_import_preview(window:WebviewWindow,profiles:State<'_,ProfileStore>,review:State<'_,OpenSshImportState>,text:String)->Result<ImportPreview,String>{
 source(&window)?;
 let text=zeroize::Zeroizing::new(text);
 // No overlapping DB/review lock order. Clear previous review even on invalid paste.
 let serial={let mut p=review.pending.lock().map_err(|_|"import review unavailable")?;let previous=review.sequence.fetch_update(Ordering::SeqCst,Ordering::SeqCst,|v|v.checked_add(1)).map_err(|_|"import review unavailable")?;*p=None;previous+1};
 let (revision,remaining,parsed)={let mut c=profiles.conn.lock().map_err(|_|"profile storage unavailable")?;prepare(&mut c,&text)?};
 let token=if parsed.rows.is_empty(){None}else{Some(Uuid::new_v4().to_string())};
 {let mut p=review.pending.lock().map_err(|_|"import review unavailable")?;if review.sequence.load(Ordering::SeqCst)!=serial{return Err("import review superseded".into())}if let Some(t)=token.as_ref(){*p=Some(Review{token:t.clone(),revision,created:Instant::now(),rows:parsed.rows.clone()});}}
 Ok(ImportPreview{token,expected_revision:revision,remaining_slots:remaining,rows:parsed.rows,issues:parsed.issues})
}
#[tauri::command]
pub fn openssh_import_commit(window:WebviewWindow,profiles:State<'_,ProfileStore>,review:State<'_,OpenSshImportState>,req:CommitRequest)->Result<ImportResult,String>{
 source(&window)?;let r=take_review(&review,&req)?;let mut c=profiles.conn.lock().map_err(|_|"profile storage unavailable")?;commit(&mut c,r,&req)
}
#[tauri::command]
pub fn openssh_import_discard(window:WebviewWindow,review:State<'_,OpenSshImportState>,token:String)->Result<(),String>{
 source(&window)?;let mut p=review.pending.lock().map_err(|_|"import review unavailable")?;if p.as_ref().is_some_and(|r|r.token==token){*p=None}Ok(())
}
#[cfg(test)]mod tests{
 use super::*;
 fn fixture(alias:&str,port:u16)->String{format!("Host {alias}\n HostName 127.0.0.1\n User fixture-user\n Port {port}\n")}
 fn setup()->Connection{let c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();c}
 fn reviewed(c:&mut Connection,text:&str)->(Review,usize,Vec<ImportIssue>){let(revision,remaining,p)=prepare(c,text).unwrap();(Review{token:Uuid::new_v4().to_string(),revision,created:Instant::now(),rows:p.rows},remaining,p.issues)}
 fn request(r:&Review,selected:Vec<String>)->CommitRequest{CommitRequest{token:r.token.clone(),expected_revision:r.revision,selected_row_ids:selected,confirmed:true}}
 #[test]fn supported_literals_and_block_isolation(){
  let config="# Generated fixture\r\nHOST = alpha\r\n\tHostName=127.0.0.1 # note\r\nUser fixture-user\r\nPort = 2201\r\n";
  let p=parse(config).unwrap();assert_eq!(p.rows.len(),1);assert!(p.issues.is_empty());assert_eq!(p.rows[0].name,"alpha");assert_eq!(p.rows[0].port,2201);
  let text=fixture("safe",2201)+&fixture("unsupported",2202)+" IdentityFile /synthetic/DO_NOT_ECHO\n"+&fixture("also-safe",2203);
  let p=parse(&text).unwrap();assert_eq!(p.rows.iter().map(|r|r.name.as_str()).collect::<Vec<_>>(),vec!["safe","also-safe"]);assert!(p.issues.iter().any(|i|i.reason=="unsupported-block-directive"));assert!(!serde_json::to_string(&p.issues).unwrap().contains("DO_NOT_ECHO"));
 }
 #[test]fn unsupported_global_semantics_fail_closed(){
  for bad in ["Host *\n Port 22\n","Host !a b\n","Host a b\n","Match exec SYNTHETIC_DO_NOT_RUN\n","Include /synthetic/DO_NOT_READ\n","CanonicalizeHostname yes\n","User fixture-user\n","Host a*\n","Host \"quoted\"\n"]{
   let p=parse(&(bad.to_owned()+&fixture("safe",2201))).unwrap();assert!(p.rows.is_empty());assert!(p.issues.iter().any(|i|i.fatal));
   let serialized=serde_json::to_string(&p.issues).unwrap();assert!(!serialized.contains("DO_NOT"));
  }
  for bad in [" ProxyCommand SYNTHETIC_DO_NOT_RUN\n"," ProxyJump jump\n"," IdentityFile ~/.ssh/id\n"," IdentityAgent $SSH_AUTH_SOCK\n"," StrictHostKeyChecking no\n"," LocalCommand SYNTHETIC\n"," HostName %h\n"," User $USER\n"," Port 99999\n"," HostName other\n"]{
   let p=parse(&(fixture("unsafe",2201)+bad+&fixture("safe",2202))).unwrap();assert_eq!(p.rows.len(),1);assert_eq!(p.rows[0].name,"safe");assert!(!serde_json::to_string(&p.issues).unwrap().contains("SYNTHETIC"));
  }
 }
 #[test]fn ambiguous_inline_comment_refused_without_raw_echo(){
  let p=parse("Host generated\nHostName 127.0.0.1#SYNTHETIC_NO_ECHO\nUser fixture-user\nPort 2201\n").unwrap();assert!(p.rows.is_empty());assert!(p.issues.iter().any(|i|i.fatal&&i.reason=="unsupported-inline-comment"));assert!(!serde_json::to_string(&p.issues).unwrap().contains("SYNTHETIC_NO_ECHO"));
 }
 #[test]fn duplicate_alias_endpoint_and_missing_fields(){
  let p=parse(&(fixture("Same",2201)+&fixture("same",2202)+&fixture("X",2203)+&fixture("Y",2203)+&fixture("Okay",2204)+"Host missing\nHostName 127.0.0.1\nUser fixture-user\n")).unwrap();
  assert_eq!(p.rows.len(),1);assert_eq!(p.rows[0].name,"Okay");assert_eq!(p.issues.iter().filter(|i|i.reason=="duplicate-host-alias").count(),2);assert_eq!(p.issues.iter().filter(|i|i.reason=="duplicate-normalized-endpoint").count(),2);assert!(p.issues.iter().any(|i|i.reason=="missing-explicit-hostname-user-or-port"));
  let p=parse(&(fixture("Dup",2201)+"IdentityFile ignored\n"+&fixture("dup",2202))).unwrap();assert!(p.rows.is_empty());
  for text in ["Host a\nHostName 127.0.0.1\nPort 22\n","Host a\nUser fixture-user\nPort 22\n"]{assert!(parse(text).unwrap().rows.is_empty())}
 }
 #[test]fn selected_exact_cas_preserves_existing_and_rolls_back(){
  let mut c=setup();let(r,_,_)=reviewed(&mut c,&fixture("existing",2201));let req=request(&r,vec![r.rows[0].row_id.clone()]);let inserted=commit(&mut c,r,&req).unwrap();assert_eq!(inserted.inserted_ids.len(),1);
  let before=serde_json::to_string(&super::super::list(&c).unwrap()).unwrap();
  let(r,_,issues)=reviewed(&mut c,&(fixture("different-name",2201)+&fixture("existing",2202)+&fixture("new-one",2203)+&fixture("new-two",2204)));
  assert_eq!(r.rows.len(),2);assert!(issues.iter().any(|i|i.reason=="existing-endpoint-preserved"));assert!(issues.iter().any(|i|i.reason=="existing-profile-name-preserved"));
  let selected=r.rows[0].row_id.clone();let rev=r.revision;
  let req=request(&r,vec![selected]);let out=commit(&mut c,r,&req).unwrap();assert_eq!(out.revision,rev+1);assert_eq!(out.inserted_ids.len(),1);
  let all=super::super::list(&c).unwrap();assert_eq!(all.len(),2);assert_eq!(serde_json::to_string(&all.iter().filter(|p|p.name=="existing").collect::<Vec<_>>()).unwrap(),before);
  let(r,_,_)=reviewed(&mut c,&(fixture("third",2205)+&fixture("fourth",2206)));let req=request(&r,r.rows.iter().map(|x|x.row_id.clone()).collect());let before=serde_json::to_string(&super::super::list(&c).unwrap()).unwrap();
  c.execute_batch("CREATE TRIGGER generated_import_abort BEFORE INSERT ON profiles WHEN NEW.port=2206 BEGIN SELECT RAISE(ABORT,'generated rollback'); END;").unwrap();assert!(commit(&mut c,r,&req).is_err());
  assert_eq!(serde_json::to_string(&super::super::list(&c).unwrap()).unwrap(),before);assert_eq!(organization::rev(&c).unwrap(),req.expected_revision);
 }
 #[test]fn token_single_use_stale_selection_capacity_and_bounds(){
  let mut c=setup();let(r,_,_)=reviewed(&mut c,&fixture("one",2201));let state=OpenSshImportState::default();let req=request(&r,vec![r.rows[0].row_id.clone()]);*state.pending.lock().unwrap()=Some(r);
  let mut wrong=CommitRequest{token:"wrong".into(),expected_revision:req.expected_revision,selected_row_ids:req.selected_row_ids.clone(),confirmed:true};assert!(take_review(&state,&wrong).is_err());wrong.token=req.token.clone();wrong.confirmed=false;assert!(take_review(&state,&wrong).is_err());
  let r=take_review(&state,&req).unwrap();assert!(take_review(&state,&req).is_err());organization::bump(&c).unwrap();assert!(commit(&mut c,r,&req).is_err());
  for invalid in [vec![],vec!["unknown".into()],vec!["L1".into(),"L1".into()]]{let(r,_,_)=reviewed(&mut c,&fixture("one",2201));let req=request(&r,invalid);assert!(commit(&mut c,r,&req).is_err())}
  assert!(parse(&"x".repeat(MAX_BYTES+1)).is_err());assert!(parse(&"#\n".repeat(MAX_LINES+1)).is_err());assert!(parse(&format!("#{}","x".repeat(MAX_LINE))).is_err());assert!(parse(&fixture("many",2201).repeat(MAX_BLOCKS+1)).is_err());
  assert!(parse(&(fixture("control",2201)+"#\u{202e}")).unwrap().rows.is_empty());
  // Fill to exact profile cap with generated loopback profiles and preserve all.
  for i in 0..CAP{let(r,_,_)=reviewed(&mut c,&fixture(&format!("fixture-{i}"),3000+i as u16));let req=request(&r,vec![r.rows[0].row_id.clone()]);commit(&mut c,r,&req).unwrap();}
  let(r,remaining,issues)=reviewed(&mut c,&fixture("overflow",4000));assert_eq!(remaining,0);assert!(r.rows.is_empty());assert!(issues.iter().any(|i|i.reason=="profile-capacity-reached"));
 }
}
