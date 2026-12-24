use super::*;
use crate::profiles::{ProfileStore,sftp_navigation::{self as locations,Binding,LocationEdit,Locations,Destination}};

#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub(crate) struct LocationCatalog{locations:Locations,can_save_current:bool}

/// Snapshot key outside store lock, then lock ProfileStore first; registry
/// lease is acquired *inside* the store callback and held through commit.
/// No await while holding either std mutex. The nav async lock is already held.
fn with_saved<R>(state:&ScopedSftpState,profiles:&ProfileStore,active:&Active,id:Uuid,owner:&str,run:impl FnOnce(&mut rusqlite::Connection,&Binding)->Result<R,String>)->Result<R,String>{
 let key={let r=state.lock()?;let record=r.owned(id,owner)?;r.active(id,owner)?;record.lease.key.clone()};
 let binding=Binding::from_profile_ref(key.profile_ref.as_deref().ok_or("saved SFTP profile required")?)?;
 locations::with_bound(profiles,&binding,&key.endpoint,&key.username,|c|{
  let r=state.lock()?;let current=r.active(id,owner)?;
  if r.owned(id,owner)?.lease.key!=key||!Arc::ptr_eq(&current.nav,&active.nav){return Err("stale SFTP owner or session".into())}
  run(c,&binding)
 })
}
fn catalogue(v:Locations,nav:&Navigation)->LocationCatalog{LocationCatalog{locations:v,can_save_current:nav.exact_path.is_some()}}
#[tauri::command]
pub(crate) async fn sftp_location_catalog(window:WebviewWindow,state:State<'_,ScopedSftpState>,profiles:State<'_,ProfileStore>,session_id:String,page_epoch:String,expected_lease:Option<String>)->Result<LocationCatalog,String>{
 let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let nav=active.nav.lock().await;nav.check(parse_id(&page_epoch)?)?;
 let v=with_saved(&state,&profiles,&active,id,&owner,|c,b|locations::read(c,b))?;
 Ok(catalogue(v,&nav))
}
#[tauri::command]
pub(crate) async fn sftp_location_apply(window:WebviewWindow,state:State<'_,ScopedSftpState>,profiles:State<'_,ProfileStore>,session_id:String,page_epoch:String,expected_revision:String,edit:LocationEdit,confirmed:bool,expected_lease:Option<String>)->Result<LocationCatalog,String>{
 let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let nav=active.nav.lock().await;nav.check(parse_id(&page_epoch)?)?;
 let v=with_saved(&state,&profiles,&active,id,&owner,|c,b|locations::apply(c,b,&expected_revision,edit,nav.exact_path.as_deref(),confirmed))?;
 Ok(catalogue(v,&nav))
}
pub(super) fn remember_after_page(state:&ScopedSftpState,profiles:&ProfileStore,active:&Active,id:Uuid,owner:&str,nav:&Navigation,was_seen:bool)->Option<String>{
 if !was_seen||nav.exact_path.is_none(){return None}
 let saved={let r=state.lock().ok()?;r.owned(id,owner).ok()?.lease.key.profile_ref.as_ref().is_some_and(|v|v.starts_with("saved:"))};
 if !saved{return None}
 if let Err(e)=with_saved(state,profiles,active,id,owner,|c,b|locations::remember(c,b,nav.exact_path.as_deref())){return Some(e)}
 None
}
#[tauri::command]
pub(crate) async fn sftp_location_open(window:WebviewWindow,state:State<'_,ScopedSftpState>,profiles:State<'_,ProfileStore>,session_id:String,page_epoch:String,expected_revision:String,target:Destination,confirmed:bool,expected_lease:Option<String>)->Result<ScopedPage,String>{
 if !confirmed{return Err("explicit saved location navigation required".into())}
 let owner=scoped_owner(&window)?;let id=parse_id(&session_id)?;let active=state.active_epoch(id,&owner,expected_lease.as_deref())?;let mut nav=active.nav.lock().await;nav.check(parse_id(&page_epoch)?)?;
 let path=with_saved(&state,&profiles,&active,id,&owner,|c,b|locations::resolve(c,b,&expected_revision,target))?;
 // The path enters this typed target ONLY from confirmed saved metadata.
 // No new connection or remote writes. Reuse core directory prechecks.
 let p=navigate_under_lock(&state,&profiles,&active,&mut nav,id,&owner,Target::Stored(path)).await?;
 // Profile may have been edited while actual directory I/O was in flight.
 // Discard page and native entry capabilities on stale generation.
 if let Err(e)=with_saved(&state,&profiles,&active,id,&owner,|c,b|locations::read(c,b)){nav.invalidate();return Err(e)}
 Ok(p)
}
