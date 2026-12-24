//! Read-only, selected, owned session recent recording stream. Never opens
//! log_path or an arbitrary filesystem path. No export/delete/remote request.
use crate::{AppState,view};
use serde::Serialize;
use std::{collections::VecDeque,time::{Duration,Instant}};
use tac_ssh_core::{LogMode,RecentRecording};
use tauri::{State,WebviewWindow};
use uuid::Uuid;
const MAX_LINES:usize=500;
const MAX_LINE_CHARS:usize=512;
const MAX_TEXT_BYTES:usize=64*1024;
const RENDER_BUDGET:Duration=Duration::from_millis(100);
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct LogSession{id:String,host:String,port:u16,state:&'static str,recording:bool}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct LogSnapshot{session_id:String,lines:Vec<String>,total_bytes:u64,truncated:bool,recording:bool,state:&'static str}

fn display_control(c:char)->char{
    match c {
        '\t'=>'\t',
        '\x1b'=>'␛',
        '\r'=>'␍',
        _ if c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')=>'�',
        _=>c,
    }
}
fn render_tail(snapshot:&RecentRecording)->Result<(Vec<String>,bool),String>{
    let started=Instant::now();let text=String::from_utf8_lossy(&snapshot.bytes);
    let mut rows=VecDeque::<String>::new();let mut line=VecDeque::<char>::new();let mut line_truncated=false;
    let mut truncated=snapshot.truncated;let mut bytes=0usize;
    fn finish_line(rows:&mut VecDeque<String>,line:&mut VecDeque<char>,line_truncated:&mut bool,truncated:&mut bool,bytes:&mut usize){
        let mut s=String::new();
        if *line_truncated{s.push('…');*truncated=true}
        s.extend(line.drain(..));*line_truncated=false;
        *bytes+=s.len();rows.push_back(s);
        while rows.len()>MAX_LINES||*bytes>MAX_TEXT_BYTES{if let Some(old)=rows.pop_front(){*bytes-=old.len();*truncated=true}else{break}}
    }
    let mut iter=text.chars().peekable();let mut count=0usize;
    while let Some(c)=iter.next(){
        count+=1;if count%1024==0&&started.elapsed()>RENDER_BUDGET{return Err("로그 표시 처리 시간이 초과되었습니다. 다시 시도하세요.".into())}
        if c=='\n'||(c=='\r'&&iter.peek()==Some(&'\n')){if c=='\r'{iter.next();}finish_line(&mut rows,&mut line,&mut line_truncated,&mut truncated,&mut bytes);continue}
        if line.len()>=MAX_LINE_CHARS{line.pop_front();line_truncated=true}
        line.push_back(display_control(c));
    }
    if !line.is_empty()||line_truncated{finish_line(&mut rows,&mut line,&mut line_truncated,&mut truncated,&mut bytes)}
    if started.elapsed()>RENDER_BUDGET{return Err("로그 표시 처리 시간이 초과되었습니다. 다시 시도하세요.".into())}
    Ok((rows.into_iter().collect(),truncated))
}
#[tauri::command]
pub fn session_log_list(window:WebviewWindow,state:State<'_,AppState>)->Result<Vec<LogSession>,String>{
    let items=state.items.try_lock().map_err(|_|"세션 목록 사용 중 — 다시 시도하세요.")?;
    let mut result=Vec::new();
    for (id,e) in items.iter(){
        let journal=e.journal.try_lock().map_err(|_|"세션 소유권 확인 중 — 다시 시도하세요.")?;
        if !journal.owns(window.label()){continue}
        result.push(LogSession{id:id.to_string(),host:e.endpoint.host().to_owned(),port:e.endpoint.port(),state:view(e.handle.state()).kind,recording:e.handle.log_mode()==LogMode::Recording});
    }
    result.sort_by(|a,b|a.host.cmp(&b.host).then(a.port.cmp(&b.port)).then(a.id.cmp(&b.id)));
    Ok(result)
}
#[tauri::command]
pub fn session_log_snapshot(window:WebviewWindow,state:State<'_,AppState>,session_id:String)->Result<LogSnapshot,String>{
    let id=Uuid::parse_str(&session_id).map_err(|_|"invalid session id")?;
    // Keep registry and view lease until copying the bounded snapshot. This
    // excludes forgotten sessions and concurrent detach ownership handoff.
    let items=state.items.try_lock().map_err(|_|"세션 목록 사용 중 — 다시 시도하세요.")?;
    let e=items.get(&id).ok_or("선택 세션을 찾을 수 없습니다.")?;
    let journal=e.journal.try_lock().map_err(|_|"세션 소유권 확인 중 — 다시 시도하세요.")?;
    if !journal.owns(window.label()){return Err("선택 세션의 현재 화면 소유권이 없습니다.".into())}
    let lease_epoch=journal.lease_epoch();let tail=e.handle.recent_recording().ok_or("기록 스트림 사용 불가 — 다시 시도하세요.")?;
    let recording=e.handle.log_mode()==LogMode::Recording;let state_kind=view(e.handle.state()).kind;
    drop(journal);drop(items);
    let (lines,truncated)=render_tail(&tail)?;
    // A detach/forget while text was being rendered invalidates the result.
    let final_items=state.items.try_lock().map_err(|_|"세션 목록 사용 중 — 다시 시도하세요.")?;
    let final_entry=final_items.get(&id).ok_or("선택 세션이 닫혔습니다.")?;
    let final_journal=final_entry.journal.try_lock().map_err(|_|"세션 소유권 확인 중 — 다시 시도하세요.")?;
    if !final_journal.owns(window.label())||final_journal.lease_epoch()!=lease_epoch{return Err("선택 세션의 화면 소유권이 변경되었습니다.".into())}
    Ok(LogSnapshot{session_id:id.to_string(),lines,total_bytes:tail.total_bytes,truncated,recording,state:state_kind})
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn inert_controls_and_bounded_lines(){
        let s=RecentRecording{bytes:b"one\r\ntwo\x1b]52;clipboard\x07\rthree\n".to_vec(),total_bytes:34,truncated:false};
        let (rows,t)=render_tail(&s).unwrap();assert!(!t);assert_eq!(rows[0],"one");assert_eq!(rows[1],"two␛]52;clipboard�␍three");
        let s=RecentRecording{bytes:vec![b'a';64*1024],total_bytes:65536,truncated:false};let (rows,t)=render_tail(&s).unwrap();assert!(t);assert_eq!(rows.len(),1);assert_eq!(rows[0].chars().count(),MAX_LINE_CHARS+1);
        let s=RecentRecording{bytes:b"x\n".repeat(700),total_bytes:1400,truncated:false};let (rows,t)=render_tail(&s).unwrap();assert!(t);assert_eq!(rows.len(),MAX_LINES);
    }
}

// Historical access is deliberately generated ordinary-probe only. Normal
// app, child window, fixture and non-Windows/native-disabled builds refuse.
#[tauri::command]
pub fn historical_log_supported(window:WebviewWindow,app:tauri::AppHandle)->bool{
    if window.label()!="main"{return false}
    #[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]{use tauri::Manager;return app.try_state::<std::sync::Arc<crate::secure_log::Factory>>().is_some_and(|f|f.history_supported())}
    #[cfg(not(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe"))))]{let _=app;false}
}
#[tauri::command]
pub fn application_history_probe_requested(window:WebviewWindow,app:tauri::AppHandle)->bool{
    if window.label()!="main"||!crate::ORDINARY_PROBE_BUILD{return false}
    #[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]{use tauri::Manager;return app.try_state::<std::sync::Arc<crate::secure_log::Factory>>().is_some_and(|f|f.generated_application_history())}
    #[cfg(not(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe"))))]{let _=app;false}
}
#[derive(Serialize)]#[serde(rename_all="camelCase")]
pub struct HistoricalRow{id:String,segments:u32,bytes:u64}
#[tauri::command]
pub fn historical_log_list(window:WebviewWindow,app:tauri::AppHandle,state:State<'_,AppState>)->Result<Vec<HistoricalRow>,String>{
    if !historical_log_supported(window,app.clone()){return Err("protected history unavailable".into())}
    #[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]{
        use tauri::Manager;let factory=app.state::<std::sync::Arc<crate::secure_log::Factory>>();let catalog=factory.history_catalog().map_err(|_|"protected history catalogue refused")?;
        let items=state.items.try_lock().map_err(|_|"session registry busy")?;
        Ok(catalog.into_iter().rev().filter(|x|!items.contains_key(&x.session)).map(|x|HistoricalRow{id:x.session.to_string(),segments:x.segments,bytes:x.bytes}).collect())
    }
    #[cfg(not(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe"))))]{let _=state;Err("unsupported history".into())}
}
#[tauri::command]
pub async fn historical_log_snapshot(window:WebviewWindow,app:tauri::AppHandle,state:State<'_,AppState>,session_id:String)->Result<LogSnapshot,String>{
    if !historical_log_supported(window,app.clone()){return Err("protected history unavailable".into())}
    #[cfg(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe")))]{
        use tauri::Manager;let id=Uuid::parse_str(&session_id).map_err(|_|"invalid closed session UUID")?;
        {let items=state.items.try_lock().map_err(|_|"session registry busy")?;if items.contains_key(&id){return Err("retained session requires recent viewer".into())}}
        let factory=app.state::<std::sync::Arc<crate::secure_log::Factory>>().inner().clone();
        let result=tauri::async_runtime::spawn_blocking(move||->Result<LogSnapshot,String>{let tail=factory.history_tail(id).map_err(|_|"protected closed receipt or segment validation refused")?;let total_bytes=tail.total;let record=RecentRecording{bytes:tail.bytes,total_bytes,truncated:tail.truncated};let(lines,truncated)=render_tail(&record)?;Ok(LogSnapshot{session_id:id.to_string(),lines,total_bytes,truncated,recording:false,state:"closed"})}).await.map_err(|_|"historical read task failed")??;
        let items=state.items.try_lock().map_err(|_|"session registry busy")?;if items.contains_key(&id){return Err("session registry changed".into())}Ok(result)
    }
    #[cfg(not(all(windows,feature="secure-log-native",not(feature="private-log-ordinary-probe"))))]{let _=(state,session_id);Err("unsupported history".into())}
}
