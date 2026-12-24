//! Bounded nonsecret saved-profile recency. Only the native newly created SSH
//! SessionHandle's observed Active state may commit a marker. No renderer IPC
//! to record recency, no password/key/file path, no automatic connection.
use super::*;
use rusqlite::TransactionBehavior;
use tac_ssh_core::{Endpoint,SessionHandle,SessionState,Stage};
use tauri::{AppHandle,Emitter,Manager};
const REV_CAP:i64=9_007_199_254_740_991;
#[derive(Clone,Debug,Serialize)]
#[serde(rename_all="camelCase")]
pub struct RecentRow{profile_id:String,order:i64}
#[derive(Clone)]
pub(crate) struct Binding{id:String,host:String,port:u16,username:String,identity_epoch:i64}
fn db<T>(r:rusqlite::Result<T>)->Result<T,String>{r.map_err(|_|"profile recent storage failed".into())}
pub(super) fn migrate(conn:&Connection)->Result<(),String>{
    let result=conn.execute_batch("BEGIN IMMEDIATE;
     CREATE TABLE IF NOT EXISTS profile_recent(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,seq INTEGER NOT NULL UNIQUE CHECK(seq BETWEEN 1 AND 9007199254740991));
     CREATE TABLE IF NOT EXISTS profile_recent_sequence(only_id INTEGER PRIMARY KEY CHECK(only_id=1),seq INTEGER NOT NULL CHECK(seq BETWEEN 0 AND 9007199254740991));
     INSERT OR IGNORE INTO profile_recent_sequence VALUES(1,0);CREATE TABLE IF NOT EXISTS profile_recent_identity_epoch(profile_id TEXT PRIMARY KEY NOT NULL REFERENCES profiles(id) ON DELETE CASCADE,epoch INTEGER NOT NULL CHECK(epoch BETWEEN 1 AND 9007199254740991));COMMIT;");
    if result.is_err(){let _=conn.execute_batch("ROLLBACK");return Err("profile recent migration failed".into())}
    Ok(())
}
pub(super) fn snapshot(conn:&Connection)->Result<(i64,Vec<RecentRow>),String>{
    let seq=db(conn.query_row("SELECT seq FROM profile_recent_sequence WHERE only_id=1",[],|r|r.get::<_,i64>(0)))?;
    if !(0..=REV_CAP).contains(&seq){return Err("profile recent sequence invalid".into())}
    let mut q=db(conn.prepare("SELECT profile_id,seq FROM profile_recent ORDER BY seq DESC LIMIT 65"))?;
    let rows=db(db(q.query_map([],|r|Ok(RecentRow{profile_id:r.get(0)?,order:r.get(1)?})))?.collect::<rusqlite::Result<Vec<_>>>())?;
    if rows.len()>CAP as usize||rows.iter().any(|r|r.order<1||r.order>seq){return Err("profile recent metadata invalid".into())}
    Ok((seq,rows))
}
fn identity_epoch(conn:&Connection,id:&str)->Result<i64,String>{
    let v=db(conn.query_row("SELECT epoch FROM profile_recent_identity_epoch WHERE profile_id=?1",params![id],|r|r.get::<_,i64>(0)).optional())?.unwrap_or(0);
    if !(0..=REV_CAP).contains(&v){return Err("profile identity epoch invalid".into())}Ok(v)
}
/// Structural endpoint identity change, same transaction as profile_save.
/// Prevents A->B->A ABA after a native pre-connect binding was captured.
pub(super) fn clear(conn:&Connection,id:&str)->Result<(),String>{
    let next=identity_epoch(conn,id)?.checked_add(1).filter(|n|*n<=REV_CAP).ok_or("profile identity epoch exhausted")?;
    db(conn.execute("INSERT INTO profile_recent_identity_epoch(profile_id,epoch) VALUES (?1,?2) ON CONFLICT(profile_id) DO UPDATE SET epoch=excluded.epoch",params![id,next]))?;
    db(conn.execute("DELETE FROM profile_recent WHERE profile_id=?1",params![id]))?;Ok(())
}
pub(super) fn schema_safe(conn:&Connection)->Result<bool,String>{
    for (table,expected) in [("profile_recent",vec!["profile_id","seq"]),("profile_recent_sequence",vec!["only_id","seq"]),("profile_recent_identity_epoch",vec!["profile_id","epoch"])]{
        let mut q=db(conn.prepare(&format!("PRAGMA table_info({table})")))?;
        let cols=db(db(q.query_map([],|r|r.get::<_,String>(1)))?.collect::<rusqlite::Result<Vec<_>>>())?;
        if cols!=expected{return Ok(false)}
    }Ok(true)
}
/// Explicit saved-profile ID, matched against the exact normalized endpoint and
/// username already validated for the requested native connection.
pub(crate) fn bind(store:&ProfileStore,id:Option<&str>,endpoint:&Endpoint,username:&str)->Result<Option<Binding>,String>{
    let Some(id)=id else{return Ok(None)};
    Uuid::parse_str(id).map_err(|_|"invalid saved profile id")?;
    let conn=store.conn.lock().map_err(|_|"profile storage unavailable")?;
    let b=Binding{id:id.to_owned(),host:endpoint.host().to_owned(),port:endpoint.port(),username:username.to_owned(),identity_epoch:identity_epoch(&conn,id)?};
    if !matches_identity(&conn,&b)?{return Err("저장 프로필 주소가 변경되었습니다. 프로필을 다시 선택하세요.".into())}
    Ok(Some(b))
}
fn matches_identity(conn:&Connection,b:&Binding)->Result<bool,String>{
    Ok(identity_epoch(conn,&b.id)?==b.identity_epoch&&db(conn.query_row("SELECT 1 FROM profiles WHERE id=?1 AND host=?2 AND port=?3 AND username=?4",params![b.id,b.host,b.port,b.username],|r|r.get::<_,i64>(0)).optional())?.is_some())
}
/// No catalog revision bump: recency is connection activity, not a structural
/// edit. Separate monotonic native sequence protects concurrent recent sorting.
fn record(conn:&mut Connection,b:&Binding)->Result<bool,String>{
    let tx=db(conn.transaction_with_behavior(TransactionBehavior::Immediate))?;
    if !matches_identity(&tx,b)?{return Ok(false)} // edited/deleted since open
    let previous=db(tx.query_row("SELECT seq FROM profile_recent_sequence WHERE only_id=1",[],|r|r.get::<_,i64>(0)))?;
    let next=previous.checked_add(1).filter(|n|*n<=REV_CAP&&*n>0).ok_or("recent sequence exhausted")?;
    if db(tx.execute("UPDATE profile_recent_sequence SET seq=?1 WHERE only_id=1 AND seq=?2",params![next,previous]))?!=1{return Err("recent sequence changed".into())}
    db(tx.execute("INSERT INTO profile_recent(profile_id,seq) VALUES(?1,?2) ON CONFLICT(profile_id) DO UPDATE SET seq=excluded.seq",params![b.id,next]))?;
    db(tx.commit())?;Ok(true)
}
/// Wait on native state notifications (no polling). Each newly created session
/// gets at most one observer and one commit. Failed/unknown/pending/closed
/// without an observed Active state never count. Connection actor controls its
/// own timeouts; watcher stops on terminal state or closed watch channel.
pub(crate) fn observe_new(app:AppHandle,handle:&SessionHandle,binding:Option<Binding>){
    let Some(binding)=binding else{return};
    let mut states=handle.states();
    tokio::spawn(async move{
        loop{
            let current=states.borrow().clone();
            match current{
                SessionState::Stage(Stage::Active)=>break,
                SessionState::Stage(_)=>{},
                _=>return,
            }
            if states.changed().await.is_err(){return}
        }
        // SQLite writer is synchronous and bounded; do not block SSH output.
        let notification=app.clone();
        let result=tokio::task::spawn_blocking(move||{
            let store=app.try_state::<ProfileStore>().ok_or("profile storage unavailable")?;
            let mut conn=store.conn.lock().map_err(|_|"profile storage unavailable")?;
            record(&mut conn,&binding)
        }).await;
        match result{
            Ok(Ok(true))=>{let _=notification.emit_to("main","tac-profile-recent",true);}
            Ok(Ok(false))=>{},
            _=>{let _=notification.emit_to("main","tac-profile-recent",false);}
        }
    });
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn recent_migration_cas_identity_and_delete(){
        let mut c=Connection::open_in_memory().unwrap();super::super::migrate(&c).unwrap();super::super::migrate(&c).unwrap();
        let a=Uuid::new_v4().to_string();let b=Uuid::new_v4().to_string();
        c.execute("INSERT INTO profiles VALUES (?1,'A','127.0.0.1',2201,'fixture-user'),(?2,'B','127.0.0.1',2202,'fixture-user')",params![a,b]).unwrap();
        let bind=|id:&str,port|Binding{id:id.into(),host:"127.0.0.1".into(),port,username:"fixture-user".into(),identity_epoch:0};
        let revision=organization::rev(&c).unwrap();
        assert!(record(&mut c,&bind(&a,2201)).unwrap());assert!(record(&mut c,&bind(&b,2202)).unwrap());
        let (seq,rows)=snapshot(&c).unwrap();assert_eq!(seq,2);assert_eq!(rows[0].profile_id,b);assert_eq!(rows[1].profile_id,a);
        assert_eq!(organization::rev(&c).unwrap(),revision);
        assert!(!record(&mut c,&bind(&a,9999)).unwrap());assert_eq!(snapshot(&c).unwrap().0,2);
        assert!(record(&mut c,&bind(&a,2201)).unwrap());assert_eq!(snapshot(&c).unwrap().1[0].profile_id,a);
        c.execute("UPDATE profiles SET port=2203 WHERE id=?1",params![a]).unwrap();clear(&c,&a).unwrap();
        assert!(!record(&mut c,&bind(&a,2201)).unwrap());assert_eq!(snapshot(&c).unwrap().0,3);
        c.execute("UPDATE profiles SET port=2201 WHERE id=?1",params![a]).unwrap();clear(&c,&a).unwrap();
        assert_eq!(identity_epoch(&c,&a).unwrap(),2);
        assert!(!record(&mut c,&bind(&a,2201)).unwrap());assert_eq!(snapshot(&c).unwrap().0,3);
        let fresh=Binding{identity_epoch:2,..bind(&a,2201)};
        assert!(record(&mut c,&fresh).unwrap());assert_eq!(snapshot(&c).unwrap().0,4);
        c.execute("DELETE FROM profiles WHERE id IN (?1,?2)",params![a,b]).unwrap();
        assert!(!record(&mut c,&bind(&b,2202)).unwrap());assert!(!record(&mut c,&fresh).unwrap());assert!(snapshot(&c).unwrap().1.is_empty());assert_eq!(identity_epoch(&c,&a).unwrap(),0);assert!(schema_safe(&c).unwrap());
    }
}
