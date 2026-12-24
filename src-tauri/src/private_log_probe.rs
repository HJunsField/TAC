#![cfg(all(windows,feature="private-log-ordinary-probe"))]
use std::{io::{self,Write},path::Path,sync::{Arc,Mutex}};
use tac_ssh_core::logging::{LogFactory,LogSink};
use tac_native_handle_fixture::private_log::{ProbeParent,PrivateDirectory,ProtectedSegment,fixture_io};
use uuid::Uuid;
const SEGMENT:usize=32; // intentional small generated-test value, NOT product limit
const MAX:usize=64;
#[derive(Default,Clone)]struct Stats{created:usize,closed:usize,segments:usize,bytes:usize,echo:usize,redacted:usize,resumed:usize,delayed:usize}
pub struct Factory{parent:ProbeParent,stats:Arc<Mutex<Stats>>}
impl Factory{
 pub fn new(path:&Path)->io::Result<Self>{Ok(Self{parent:fixture_io(ProbeParent::acquire(path))?,stats:Arc::new(Mutex::new(Stats::default()))})}
 pub fn receipt(&self,verify_phase:bool)->io::Result<String>{
  let s=self.stats.lock().map_err(|_|io::Error::other("private log receipt"))?;
  if s.created==0||s.created!=s.closed||s.echo==0||s.segments<=s.closed||(!verify_phase&&(s.redacted!=1||s.resumed!=1||s.delayed!=1)){return Err(io::Error::other("private log closure incomplete"))}
  Ok(format!("PRIVATE LOG PROTECTED ACTUAL SSH PASS sessions={} segments={} bytes={} echo_sessions={} redacted_sessions={} resumed_sessions={} delayed_final_sessions={}",s.closed,s.segments,s.bytes,s.echo,s.redacted,s.resumed,s.delayed))
 }
}
struct Sink{root:PrivateDirectory,id:Uuid,stats:Arc<Mutex<Stats>>,writer:Option<ProtectedSegment>,index:u32,used:usize,expected:Vec<u8>,poisoned:bool}
impl LogFactory for Factory{
 fn create(&self,id:Uuid)->io::Result<Box<dyn LogSink>>{
  let root=fixture_io(self.parent.session())?;let writer=fixture_io(root.create_segment(id,1,SEGMENT as u64))?;
  self.stats.lock().map_err(|_|io::Error::other("private log stats"))?.created+=1;
  Ok(Box::new(Sink{root,id,stats:self.stats.clone(),writer:Some(writer),index:1,used:0,expected:Vec::new(),poisoned:false}))
 }
}
impl Sink{
 fn end_segment(&mut self)->io::Result<()>{
  let w=self.writer.take().ok_or_else(||io::Error::other("private log segment unavailable"))?;
  fixture_io(w.finish())
 }
 fn rotate(&mut self)->io::Result<()>{
  self.end_segment()?;let i=self.index+1;if i as usize>MAX{return Err(io::Error::other("generated log capacity"))}
  self.writer=Some(fixture_io(self.root.create_segment(self.id,i,SEGMENT as u64))?);self.index=i;self.used=0;Ok(())
 }
}
impl Write for Sink{
 fn write(&mut self,b:&[u8])->io::Result<usize>{
  if self.poisoned||b.len()>SEGMENT*MAX-self.expected.len(){self.poisoned=true;return Err(io::Error::other("generated log capacity or failed sink"))}
  if b.is_empty(){return Ok(0)}
  if self.used==SEGMENT{if let Err(e)=self.rotate(){self.poisoned=true;return Err(e)}}
  let len=b.len().min(SEGMENT-self.used);
  let n=match self.writer.as_mut().ok_or_else(||io::Error::other("private log unavailable"))?.write(&b[..len]){Ok(n)=>n,Err(e)=>{self.poisoned=true;return Err(e)}};
  self.expected.extend_from_slice(&b[..n]);self.used+=n;Ok(n)
 }
 fn flush(&mut self)->io::Result<()>{if self.poisoned{return Err(io::Error::other("private log failed"))}self.writer.as_mut().ok_or_else(||io::Error::other("private log unavailable"))?.flush()}
}
impl LogSink for Sink{
 fn finish(mut self:Box<Self>)->io::Result<()>{
  if self.poisoned{return Err(io::Error::other("private log failed"))}
  self.end_segment()?;let bytes=fixture_io(self.root.read_generated_closed(self.id,self.index))?;
  if bytes!=self.expected||bytes.windows(b"g03-synthetic-only".len()).any(|w|w==b"g03-synthetic-only")||bytes.windows(b"G03-LOG-PAUSED".len()).any(|w|w==b"G03-LOG-PAUSED"){return Err(io::Error::other("private log equivalence or secret exclusion failed"))}
  let delayed=bytes.windows(b"G03-REDACTION [REDACTED]".len()).any(|w|w==b"G03-REDACTION [REDACTED]")&&bytes.windows(b"G03-UI-echo".len()).any(|w|w==b"G03-UI-echo");
  // Generated private-log-only fixture: intentionally hold final ACK beyond
  // old frontend 3-second EOF cutoff. No production log factory uses this.
  if delayed{std::thread::sleep(std::time::Duration::from_millis(4500));}
  let mut s=self.stats.lock().map_err(|_|io::Error::other("private log stats"))?;if delayed{s.delayed+=1;}
  s.closed+=1;s.segments+=self.index as usize;s.bytes+=bytes.len();if bytes.windows(b"G03-UI-echo".len()).any(|w|w==b"G03-UI-echo"){s.echo+=1}if bytes.windows(b"G03-REDACTION [REDACTED]".len()).any(|w|w==b"G03-REDACTION [REDACTED]"){s.redacted+=1}if bytes.windows(b"G03-LOG-RESUMED".len()).any(|w|w==b"G03-LOG-RESUMED"){s.resumed+=1}Ok(())
 }
}