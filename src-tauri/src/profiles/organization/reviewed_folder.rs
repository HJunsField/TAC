//! Pure transactional metadata helper. Deliberately NOT a registered IPC command.
//! Caller must own a native exclusive connection-open/close + profile-store lease
//! across this function. A closure is only a second validation, not a lock.
use super::*;

#[derive(Clone,Debug,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub(crate) struct ReviewedDelete {
 pub expected_revision:i64,
 pub confirmed:bool,
 pub folder_id:String,
 pub reviewed_folder_ids:Vec<String>,
 pub reviewed_profile_ids:Vec<String>,
 pub selected_delete_profile_ids:Vec<String>,
}
fn checked_set(ids:&[String],cap:usize)->Result<HashSet<String>,String>{
 if ids.len()>cap{return Err("review selection exceeds limit".into())}
 let mut result=HashSet::new();
 for id in ids {uuid(id)?;if !result.insert(id.clone()){return Err("duplicate review identifier".into())}}
 Ok(result)
}
// Exact set check including all descendants, not only currently visible filtered rows.
// The caller's lease must prevent new sessions or pending opens until commit.
pub(crate) fn delete_reviewed_under_lease(
 conn:&mut Connection,
 request:ReviewedDelete,
 verify_quiescence:impl FnOnce(&[&Profile])->Result<(),String>,
)->Result<Catalog,String>{
 if !request.confirmed{return Err("explicit folder deletion confirmation required".into())}
 uuid(&request.folder_id)?;
 let reviewed_folders=checked_set(&request.reviewed_folder_ids,FOLDER_CAP)?;
 let reviewed_profiles=checked_set(&request.reviewed_profile_ids,CAP as usize)?;
 let selected=checked_set(&request.selected_delete_profile_ids,CAP as usize)?;
 if !selected.is_subset(&reviewed_profiles){return Err("selected profile outside reviewed subtree".into())}
 // IMMEDIATE prevents another SQLite writer from changing the revision or membership
 // during the metadata transaction; cross-process session state still needs native guard.
 let tx=db(conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate))?;
 if rev(&tx)?!=request.expected_revision{return Err("catalog changed; refresh and review".into())}
 let current=catalog(&tx)?;
 let root=current.folders.iter().find(|f|f.id==request.folder_id).ok_or("unknown folder")?;
 let parent=root.parent_id.clone();
 let mut depths=HashMap::from([(root.id.clone(),0usize)]);
 for _ in 0..MAX_DEPTH {
  for f in &current.folders {if let Some(d)=f.parent_id.as_ref().and_then(|p|depths.get(p)).copied(){depths.entry(f.id.clone()).or_insert(d+1);}}
 }
 let actual_folders=depths.keys().cloned().collect::<HashSet<_>>();
 if actual_folders!=reviewed_folders{return Err("folder review changed; refresh and review".into())}
 let affected=current.entries.iter().filter(|m|m.folder_id.as_ref().is_some_and(|id|actual_folders.contains(id))).collect::<Vec<_>>();
 let actual_profiles=affected.iter().map(|m|m.profile_id.clone()).collect::<HashSet<_>>();
 if actual_profiles!=reviewed_profiles{return Err("profile review changed; refresh and review".into())}
 let selected_profiles=current.profiles.iter().filter(|p|selected.contains(&p.id)).collect::<Vec<_>>();
 if selected_profiles.len()!=selected.len(){return Err("profile selection invalid".into())}
 for p in &selected_profiles {
  // Any owned reference or pending/unknown state blocks complete transaction.
  if credentials::state(&tx,&p.id)?!="none"{return Err("Remove the saved credential before deleting this profile.".into())}
 }
 // Caller-provided validator must prove safe ownership under held external lease;
 // empty list still gets checked to prevent bypass if process ownership is unknown.
 verify_quiescence(&selected_profiles)?;
 // Existing siblings retained; append remaining reviewed profiles in deterministic
 // existing catalog metadata order. IDs/settings/tags/credentials unchanged.
 for m in affected.iter().filter(|m|!selected.contains(&m.profile_id)){
  let position=next_position(&tx,parent.as_deref(),false)?;
  let n=db(tx.execute("UPDATE profile_organization SET folder_id=?1,position=?2 WHERE profile_id=?3",params![parent,position,m.profile_id]))?;
  if n!=1{return Err("profile move failed".into())}
 }
 for p in &selected_profiles {
  let n=db(tx.execute("DELETE FROM profiles WHERE id=?1",params![p.id]))?;
  if n!=1{return Err("profile delete failed".into())}
 }
 let mut order=depths.into_iter().collect::<Vec<_>>();
 order.sort_by(|a,b|b.1.cmp(&a.1).then_with(||a.0.cmp(&b.0)));
 for (id,_) in order {
  let n=db(tx.execute("DELETE FROM profile_folders WHERE id=?1",params![id]))?;
  if n!=1{return Err("folder delete failed".into())}
 }
 bump(&tx)?;
 let result=catalog(&tx)?;
 db(tx.commit())?;
 Ok(result)
}

#[cfg(test)]mod tests {
 use super::*;
 fn action(c:&mut Connection,a:Action)->Catalog{let r=rev(c).unwrap();mutate(c,Request{expected_revision:r,confirmed:true,action:a}).unwrap()}
 fn setup()->(Connection,ReviewedDelete,String,String,String){
  let mut c=Connection::open_in_memory().unwrap();super::super::super::migrate(&c).unwrap();
  let a=Uuid::new_v4().to_string();let b=Uuid::new_v4().to_string();let outside=Uuid::new_v4().to_string();
  c.execute("INSERT INTO profiles VALUES(?1,'Keep','127.0.0.1',2201,'fixture-user'),(?2,'Delete','127.0.0.1',2202,'fixture-user'),(?3,'Outside','127.0.0.1',2203,'fixture-user')",params![a,b,outside]).unwrap();
  for id in [&a,&b,&outside]{ensure_profile(&c,id).unwrap()}
  let parent=action(&mut c,Action::CreateFolder{name:"Parent".into(),parent_id:None}).folders[0].id.clone();
  let root=action(&mut c,Action::CreateFolder{name:"Root".into(),parent_id:Some(parent.clone())}).folders.into_iter().find(|f|f.name=="Root").unwrap().id;
  let child=action(&mut c,Action::CreateFolder{name:"Child".into(),parent_id:Some(root.clone())}).folders.into_iter().find(|f|f.name=="Child").unwrap().id;
  action(&mut c,Action::MoveProfiles{profile_ids:vec![a.clone()],folder_id:Some(child.clone())});
  action(&mut c,Action::MoveProfiles{profile_ids:vec![b.clone()],folder_id:Some(root.clone())});
  action(&mut c,Action::SetTags{profile_id:a.clone(),tags:vec!["Lab".into()]});
  action(&mut c,Action::SetFavorite{profile_id:a.clone(),favorite:true});
  let request=ReviewedDelete{expected_revision:rev(&c).unwrap(),confirmed:true,folder_id:root.clone(),reviewed_folder_ids:vec![root,child],reviewed_profile_ids:vec![a.clone(),b.clone()],selected_delete_profile_ids:vec![b.clone()]};
  (c,request,a,b,parent)
 }
 #[test]fn select_one_moves_remaining_and_cascades(){
  let(mut c,r,a,b,parent)=setup();let before=r.expected_revision;
  let out=delete_reviewed_under_lease(&mut c,r,|p|{assert_eq!(p.len(),1);assert_eq!(p[0].id,b);Ok(())}).unwrap();
  assert_eq!(out.revision,before+1);assert_eq!(out.folders.len(),1);assert_eq!(out.profiles.len(),2);
  assert!(out.profiles.iter().all(|p|p.id!=b));let keep=out.entries.iter().find(|m|m.profile_id==a).unwrap();
  assert_eq!(keep.folder_id,Some(parent));assert!(keep.favorite);assert_eq!(keep.tags,vec!["Lab"]);
 }
 #[test]fn none_and_all_are_deliberate(){
  for all in [false,true]{let(mut c,mut r,_,_,_)=setup();r.selected_delete_profile_ids=if all{r.reviewed_profile_ids.clone()}else{vec![]};let out=delete_reviewed_under_lease(&mut c,r,|_|Ok(())).unwrap();assert_eq!(out.profiles.len(),if all{1}else{3});assert_eq!(out.folders.len(),1);}
 }
 #[test]fn stale_invalid_and_guard_rejects_without_mutation(){
  let(mut c,r,a,b,_)=setup();let before=serde_json::to_string(&catalog(&c).unwrap()).unwrap();
  let mut stale=r.clone();stale.expected_revision-=1;
  let mut incomplete=r.clone();incomplete.reviewed_folder_ids.pop();
  let mut duplicate=r.clone();duplicate.selected_delete_profile_ids=vec![b.clone(),b.clone()];
  let mut outside=r.clone();outside.selected_delete_profile_ids=vec![Uuid::new_v4().to_string()];
  let mut not_confirmed=r.clone();not_confirmed.confirmed=false;
  for invalid in [stale,incomplete,duplicate,outside,not_confirmed]{assert!(delete_reviewed_under_lease(&mut c,invalid,|_|panic!("invalid request must not reach session gate")).is_err());}
  assert!(delete_reviewed_under_lease(&mut c,r.clone(),|_|Err("active connection".into())).is_err());
  assert_eq!(serde_json::to_string(&catalog(&c).unwrap()).unwrap(),before);
  // A native store state reference blocks selected deletion, not moves of retained profile.
  c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![b,Uuid::new_v4().to_string()]).unwrap();
  assert!(delete_reviewed_under_lease(&mut c,r.clone(),|_|panic!("credential reference must block")).is_err());
  c.execute("DELETE FROM profile_credentials WHERE profile_id=?1",params![b]).unwrap();
  c.execute("INSERT INTO profile_credentials VALUES(?1,?2,'pending')",params![a,Uuid::new_v4().to_string()]).unwrap();
  let out=delete_reviewed_under_lease(&mut c,r,|_|Ok(())).unwrap();
  assert_eq!(out.profiles.iter().find(|p|p.id==a).unwrap().credential_state,"pending");
 }
 #[test]fn rollback_after_move_when_delete_fails(){
  let(mut c,r,_,b,_)=setup();let before=serde_json::to_string(&catalog(&c).unwrap()).unwrap();
  c.execute_batch("CREATE TRIGGER fixture_delete_abort BEFORE DELETE ON profiles BEGIN SELECT RAISE(ABORT,'test rollback'); END;").unwrap();
  assert!(delete_reviewed_under_lease(&mut c,r,|p|{assert_eq!(p[0].id,b);Ok(())}).is_err());
  assert_eq!(serde_json::to_string(&catalog(&c).unwrap()).unwrap(),before);
 }
}

#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct ReviewProfile{id:String,name:String,host:String,port:u16,username:String,can_delete:bool,credential_state:String,settings_before:SshSettings,settings_after:SshSettings,source_before:String,source_after:String}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct FolderReview{expected_revision:i64,folder_id:String,folder_ids:Vec<String>,profile_ids:Vec<String>,destination_folder_id:Option<String>,destination_name:String,profiles:Vec<ReviewProfile>,can_apply:bool,blocked_reason:Option<String>}
fn preview(c:&Connection,folder_id:String,blocked_reason:Option<String>)->Result<FolderReview,String>{
 uuid(&folder_id)?;let current=catalog(c)?;let root=current.folders.iter().find(|f|f.id==folder_id).ok_or("unknown folder")?;let parent=root.parent_id.clone();
 let mut set=HashSet::from([root.id.clone()]);for _ in 0..MAX_DEPTH{for f in &current.folders{if f.parent_id.as_ref().is_some_and(|p|set.contains(p)){set.insert(f.id.clone());}}}
 let mut folder_ids:Vec<String>=set.iter().cloned().collect();folder_ids.sort();let mut profile_ids=Vec::new();let mut profiles=Vec::new();
 let dest=inheritance::folder(c,parent.as_deref())?;let destination_name=parent.as_ref().and_then(|id|current.folders.iter().find(|f|&f.id==id)).map(|f|f.name.clone()).unwrap_or_else(||"미분류".into());
 for m in current.entries.iter().filter(|m|m.folder_id.as_ref().is_some_and(|id|set.contains(id))){let p=current.profiles.iter().find(|p|p.id==m.profile_id).ok_or("missing profile")?;let state=credentials::state(c,&p.id)?;let explicit=p.settings_source=="profile";profile_ids.push(p.id.clone());profiles.push(ReviewProfile{id:p.id.clone(),name:p.name.clone(),host:p.host.clone(),port:p.port,username:p.username.clone(),can_delete:state=="none",credential_state:state,settings_before:p.settings.clone(),settings_after:if explicit{p.settings.clone()}else{dest.settings.clone()},source_before:p.settings_source.clone(),source_after:if explicit{"profile".into()}else{dest.source.clone()}})}
 profile_ids.sort();Ok(FolderReview{expected_revision:current.revision,folder_id,folder_ids,profile_ids,destination_folder_id:parent,destination_name,profiles,can_apply:blocked_reason.is_none(),blocked_reason})
}
#[tauri::command]
pub fn profile_folder_review(window:WebviewWindow,store:State<'_,ProfileStore>,app:State<'_,crate::AppState>,sftp:State<'_,crate::sftp_ipc::scoped::ScopedSftpState>,admin:State<'_,crate::KnownHostsAdmin>,folder_id:String)->Result<FolderReview,String>{
 source(&window)?;let lease=admin.idle_profile_guard(&app,&sftp);let reason=lease.as_ref().err().cloned();let _lease=lease.ok();let c=store.conn.lock().map_err(|_|"profile storage unavailable")?;preview(&c,folder_id,reason)
}
#[tauri::command]
pub fn profile_folder_delete_reviewed(window:WebviewWindow,store:State<'_,ProfileStore>,app:State<'_,crate::AppState>,sftp:State<'_,crate::sftp_ipc::scoped::ScopedSftpState>,admin:State<'_,crate::KnownHostsAdmin>,req:ReviewedDelete)->Result<Catalog,String>{
 source(&window)?;let _lease=admin.idle_profile_guard(&app,&sftp)?;let mut c=store.conn.lock().map_err(|_|"profile storage unavailable")?;
 // The exclusive lease remains held across snapshot, SQLite IMMEDIATE transaction,
 // second registry proof and commit. No networking or actual vault calls.
 delete_reviewed_under_lease(&mut c,req,|_|crate::known_hosts_admin::registries_idle(&app,&sftp))
}

#[tauri::command]
pub fn profile_folder_probe_requested(window:WebviewWindow)->bool{window.label()=="main"&&crate::ORDINARY_PROBE_BUILD&&std::env::var("TAC_G03_FOLDER_PROBE").as_deref()==Ok("1")}
