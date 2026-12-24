// G05 mock-only native bridge. The dependency is compiled with mock-ui,
// so physical connect/list_devices APIs do not exist in this build.
use std::{collections::HashMap,sync::{Arc,Mutex},time::Duration};
use serde::{Deserialize,Serialize};
use tauri::{State,WebviewWindow};
use tac_serial_core::{SerialManager,SerialSession,PortSettings,WorkerLimits,DataBits,Parity,StopBits,FlowControl,LineEnding,Pacing,SessionPhase,DataStream,ReceiptStatus,SignalResult,SendCancellation};
use uuid::Uuid;
use super::fixture_source as source;
struct Entry{fixture:String,session:Mutex<SerialSession>,pending:Mutex<Option<(Uuid,SendCancellation)>>}
struct PendingGuard{entry:Arc<Entry>,id:Uuid}
impl Drop for PendingGuard{
    fn drop(&mut self){
        if let Ok(mut pending)=self.entry.pending.lock(){
            if pending.as_ref().is_some_and(|(id,_)|*id==self.id){*pending=None;}
        }
    }
}
pub struct SerialState{manager:SerialManager,items:Mutex<HashMap<Uuid,Arc<Entry>>>}
impl Default for SerialState{fn default()->Self{Self{manager:SerialManager::default(),items:Mutex::new(HashMap::new())}}}
#[derive(Deserialize)]
pub struct OpenRequest{fixture:String,baud:u32,data_bits:u8,parity:String,stop_bits:u8,flow:String,line_ending:String,local_echo:bool,confirmed:bool,saved_profile_id:Option<String>,saved_generation:Option<String>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct SettingsSnapshot{baud:u32,data_bits:u8,parity:&'static str,stop_bits:&'static str,flow:&'static str,line_ending:&'static str,local_echo:bool}
fn settings_snapshot(c:PortSettings)->SettingsSnapshot{
    SettingsSnapshot{baud:c.baud_rate,data_bits:match c.data_bits{DataBits::Five=>5,DataBits::Six=>6,DataBits::Seven=>7,DataBits::Eight=>8},
        parity:match c.parity{Parity::None=>"none",Parity::Odd=>"odd",Parity::Even=>"even",Parity::Mark=>"mark",Parity::Space=>"space"},
        stop_bits:match c.stop_bits{StopBits::One=>"1",StopBits::OnePointFive=>"1.5",StopBits::Two=>"2"},
        flow:match c.flow_control{FlowControl::None=>"none",FlowControl::RtsCts=>"rtscts",FlowControl::XonXoff=>"xonxoff",FlowControl::DsrDtr=>"dsrdtr"},
        line_ending:match c.line_ending{LineEnding::None=>"none",LineEnding::Cr=>"cr",LineEnding::Lf=>"lf",LineEnding::CrLf=>"crlf"},
        local_echo:c.local_echo}
}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct SerialSnapshot{id:String,fixture:String,settings:SettingsSnapshot,phase:&'static str,detail:String,rx_bytes:u64,tx_bytes:u64,echo_bytes:u64,undelivered_rx:u64,undelivered_echo:u64}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Chunk{stream:&'static str,offset:u64,unix_millis:u64,bytes:Vec<u8>}
#[derive(Serialize)]
pub struct Poll{snapshot:SerialSnapshot,chunks:Vec<Chunk>}
#[derive(Serialize)]
#[serde(rename_all="camelCase")]
pub struct Receipt{status:&'static str,detail:String,bytes_written:usize,total_bytes:usize}
#[derive(Serialize)]
pub struct Pins{cts:Option<bool>,dsr:Option<bool>,ri:Option<bool>,cd:Option<bool>}
fn get(state:&SerialState,id:&str)->Result<Arc<Entry>,String>{
    let id=Uuid::parse_str(id).map_err(|_|"invalid mock session ID")?;
    state.items.lock().map_err(|_|"mock registry unavailable")?.get(&id).cloned().ok_or("unknown mock session".into())
}
fn snapshot(id:String,fixture:String,s:&SerialSession)->SerialSnapshot{
    let v=s.snapshot();let (phase,detail)=match v.phase{SessionPhase::Opening=>("opening","Opening synthetic worker".into()),SessionPhase::PortOpen=>("open","MOCK port open; no physical peer".into()),SessionPhase::Closing=>("closing","Mock worker closing".into()),SessionPhase::Closed=>("closed","Mock worker closed".into()),SessionPhase::Failed(e)=>("failed",format!("{e:?}"))};
    SerialSnapshot{id,fixture,settings:settings_snapshot(s.settings()),phase,detail,rx_bytes:v.rx_bytes,tx_bytes:v.tx_bytes,echo_bytes:v.echo_bytes,undelivered_rx:v.undelivered_rx_bytes(),undelivered_echo:v.undelivered_echo_bytes()}
}
#[tauri::command]
pub fn serial_open(window:WebviewWindow,state:State<'_,SerialState>,profiles:State<'_,crate::profiles::ProfileStore>,req:OpenRequest)->Result<SerialSnapshot,String>{
    source(&window)?;
    if !req.confirmed||!matches!(req.fixture.as_str(),"loopback-1"|"loopback-2"){return Err("explicit mock fixture selection required; no hardware access".into())}
    let c=PortSettings{
        baud_rate:req.baud,
        data_bits:match req.data_bits{5=>DataBits::Five,6=>DataBits::Six,7=>DataBits::Seven,8=>DataBits::Eight,_=>return Err("unsupported data bits".into())},
        parity:match req.parity.as_str(){"none"=>Parity::None,"odd"=>Parity::Odd,"even"=>Parity::Even,_=>return Err("unsupported parity".into())},
        stop_bits:match req.stop_bits{1=>StopBits::One,2=>StopBits::Two,_=>return Err("unsupported stop bits".into())},
        flow_control:match req.flow.as_str(){"none"=>FlowControl::None,"rtscts"=>FlowControl::RtsCts,"xonxoff"=>FlowControl::XonXoff,_=>return Err("unsupported flow control".into())},
        local_echo:req.local_echo,
        line_ending:match req.line_ending.as_str(){"none"=>LineEnding::None,"cr"=>LineEnding::Cr,"lf"=>LineEnding::Lf,"crlf"=>LineEnding::CrLf,_=>return Err("unsupported line ending".into())},
        ..Default::default()
    };
    c.validate().map_err(|e|e.to_string())?;
    match (&req.saved_profile_id,&req.saved_generation){(Some(id),Some(generation))=>crate::profiles::serial::bind(&profiles,id,generation,&req.fixture,&c)?,(None,None)=>{},_=>return Err("incomplete Serial saved profile reference".into())}
    let mut items=state.items.lock().map_err(|_|"mock registry unavailable")?;
    if items.len()>=4{return Err("mock session history cap reached; close finished tab".into())}
    let serial=state.manager.connect_mock(&req.fixture,c,WorkerLimits::default()).map_err(|e|e.to_string())?;
    let id=Uuid::new_v4();let snap=snapshot(id.to_string(),req.fixture.clone(),&serial);
    items.insert(id,Arc::new(Entry{fixture:req.fixture,session:Mutex::new(serial),pending:Mutex::new(None)}));
    Ok(snap)
}
#[tauri::command]
pub fn serial_poll(window:WebviewWindow,state:State<'_,SerialState>,session_id:String)->Result<Poll,String>{
    source(&window)?;let e=get(&state,&session_id)?;
    let s=e.session.try_lock().map_err(|_|"mock session busy")?;
    let mut chunks=Vec::new();
    for _ in 0..4{match s.receive(Duration::ZERO){Ok(c)=>chunks.push(Chunk{stream:match c.stream{DataStream::Received=>"received",DataStream::LocalEcho=>"echo"},offset:c.offset,unix_millis:c.unix_millis,bytes:c.bytes}),Err(_)=>break}}
    Ok(Poll{snapshot:snapshot(session_id,e.fixture.clone(),&s),chunks})
}
fn send_options(mode:&str,ending:LineEnding,byte_delay_ms:Option<u64>,line_delay_ms:Option<u64>,deadline_ms:Option<u64>)->Result<(Pacing,Duration),String>{
    let byte=byte_delay_ms.unwrap_or(0);let line=line_delay_ms.unwrap_or(0);let deadline=deadline_ms.unwrap_or(3000);
    if !matches!(mode,"ascii"|"hex"){return Err("invalid send mode".into())}
    if byte>1000||line>5000||!(50..=120000).contains(&deadline){return Err("mock pacing/deadline outside supported range".into())}
    if line>0&&(mode=="hex"||ending==LineEnding::None){return Err("line delay requires ASCII and CR/LF/CRLF; no implicit HEX separator".into())}
    Ok((Pacing{byte_delay:Duration::from_millis(byte),line_delay:Duration::from_millis(line)},Duration::from_millis(deadline)))
}
#[tauri::command]
pub async fn serial_send(window:WebviewWindow,state:State<'_,SerialState>,session_id:String,mode:String,text:String,request_id:Option<String>,byte_delay_ms:Option<u64>,line_delay_ms:Option<u64>,deadline_ms:Option<u64>)->Result<Receipt,String>{
    source(&window)?;if text.len()>64*1024{return Err("mock send payload exceeds cap".into())}
    let e=get(&state,&session_id)?;
    let id=match request_id{Some(raw)=>Uuid::parse_str(&raw).map_err(|_|"invalid mock send request ID")?,None=>Uuid::new_v4()};
    let (submission,deadline)={
        let mut pending=e.pending.lock().map_err(|_|"mock send registry unavailable")?;
        if pending.is_some(){return Err("another send is in progress for this mock session".into())}
        let s=e.session.lock().map_err(|_|"mock session unavailable")?;
        let (pacing,deadline)=send_options(&mode,s.settings().line_ending,byte_delay_ms,line_delay_ms,deadline_ms)?;
        let ticket=match mode.as_str(){"ascii"=>s.send_ascii(&text,pacing,deadline),"hex"=>s.send_hex(&text,pacing.byte_delay,deadline),_=>return Err("invalid send mode".into())}.map_err(|e|e.to_string())?;
        *pending=Some((id,ticket.cancellation()));(ticket,deadline)
    };
    let guard=PendingGuard{entry:e,id};
    tokio::task::spawn_blocking(move||{
        let _guard=guard;
        let r=match submission.wait(deadline+Duration::from_secs(3)){Ok(r)=>r,Err(_)=>{submission.cancel();return Err("mock send receipt timeout; cancellation requested".into())}};
        let(status,detail)=match r.status{ReceiptStatus::Written=>("written","Mock driver accepted bytes; not wire acknowledgement".into()),ReceiptStatus::Cancelled=>("cancelled","Cancelled".into()),ReceiptStatus::TimedOut=>("timedout","Timed out".into()),ReceiptStatus::Failed(e)=>("failed",format!("{e:?}"))};
        Ok(Receipt{status,detail,bytes_written:r.bytes_written,total_bytes:r.total_bytes})
    }).await.map_err(|_|"mock receipt worker failed")?
}
/// Exact session and request ID: stale cancel cannot affect a later send.
#[tauri::command]
pub fn serial_cancel_send(window:WebviewWindow,state:State<'_,SerialState>,session_id:String,request_id:String)->Result<bool,String>{
    source(&window)?;let e=get(&state,&session_id)?;let id=Uuid::parse_str(&request_id).map_err(|_|"invalid mock send request ID")?;
    let pending=e.pending.lock().map_err(|_|"mock send registry unavailable")?;
    if let Some((active,cancel))=pending.as_ref(){if *active==id{cancel.cancel();return Ok(true)}}
    Ok(false)
}
#[tauri::command]
pub async fn serial_pins(window:WebviewWindow,state:State<'_,SerialState>,session_id:String)->Result<Pins,String>{
    source(&window)?;let e=get(&state,&session_id)?;
    let submission={e.session.lock().map_err(|_|"mock session unavailable")?.line_status().map_err(|e|e.to_string())?};
    tokio::task::spawn_blocking(move||{match submission.wait(Duration::from_secs(3)).map_err(|_|"mock status timeout")?{SignalResult::Status(p)=>Ok(Pins{cts:p.cts,dsr:p.dsr,ri:p.ri,cd:p.cd}),_=>Err("unexpected mock signal result".into())}}).await.map_err(|_|"mock status worker failed")?
}
#[tauri::command]
pub async fn serial_disconnect(window:WebviewWindow,state:State<'_,SerialState>,session_id:String)->Result<SerialSnapshot,String>{
    source(&window)?;let e=get(&state,&session_id)?;
    {e.session.lock().map_err(|_|"mock session unavailable")?.request_disconnect();}
    tokio::task::spawn_blocking(move||{
        let mut s=e.session.lock().map_err(|_|"mock session unavailable")?;
        if !s.wait_closed(Duration::from_secs(3)){return Err("mock worker still closing; reservation retained".into())}
        Ok(snapshot(session_id,e.fixture.clone(),&s))
    }).await.map_err(|_|"mock close worker failed")?
}
#[tauri::command]
pub fn serial_forget(window:WebviewWindow,state:State<'_,SerialState>,session_id:String)->Result<(),String>{
    source(&window)?;let id=Uuid::parse_str(&session_id).map_err(|_|"invalid mock id")?;
    let mut items=state.items.lock().map_err(|_|"mock registry unavailable")?;
    let e=items.get(&id).ok_or("unknown mock session")?;
    {let s=e.session.lock().map_err(|_|"mock session unavailable")?;if !matches!(s.snapshot().phase,SessionPhase::Closed|SessionPhase::Failed(_)){return Err("disconnect mock session first".into())}}
    items.remove(&id);Ok(())
}
#[cfg(test)]
mod pacing_tests{
    use super::*;
    #[test] fn pacing_options_exact_and_legacy_defaults(){
        let (p,d)=send_options("ascii",LineEnding::CrLf,Some(25),Some(250),Some(120000)).unwrap();
        assert_eq!(p.byte_delay,Duration::from_millis(25));assert_eq!(p.line_delay,Duration::from_millis(250));assert_eq!(d,Duration::from_secs(120));
        let (p,d)=send_options("hex",LineEnding::CrLf,None,None,None).unwrap();
        assert_eq!(p,Pacing::default());assert_eq!(d,Duration::from_secs(3));
    }
    #[test] fn invalid_pacing_is_rejected(){
        for (mode,ending,byte,line,deadline) in [("hex",LineEnding::CrLf,0,1,3000),("ascii",LineEnding::None,0,1,3000),("ascii",LineEnding::Cr,1001,0,3000),("ascii",LineEnding::Cr,0,5001,3000),("ascii",LineEnding::Cr,0,0,49),("ascii",LineEnding::Cr,0,0,120001),("invalid",LineEnding::Cr,0,0,3000)]{
            assert!(send_options(mode,ending,Some(byte),Some(line),Some(deadline)).is_err());
        }
    }
    #[test] fn exact_settings_dont_imply_hardware(){
        let s=settings_snapshot(PortSettings{baud_rate:12345,data_bits:DataBits::Seven,parity:Parity::Even,stop_bits:StopBits::Two,flow_control:FlowControl::XonXoff,line_ending:LineEnding::CrLf,local_echo:true,..Default::default()});
        assert_eq!((s.baud,s.data_bits,s.parity,s.stop_bits,s.flow,s.line_ending,s.local_echo),(12345,7,"even","2","xonxoff","crlf",true));
    }
}
