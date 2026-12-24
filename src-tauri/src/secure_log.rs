#![cfg(all(windows,feature="secure-log-native"))]
use std::{io::{self,Write,BufWriter},path::Path,sync::{Arc,Mutex}};
use tac_ssh_core::logging::{LogFactory,LogSink};
use tac_native_handle_fixture::private_log::{ApplicationParent,PrivateDirectory,ProtectedSegment,fixture_io};
use uuid::Uuid;
const SEGMENT:usize=16*1024*1024;
const MAX:usize=16;
enum Parent{App(Arc<ApplicationParent>),Generated(Arc<ApplicationParent>),GeneratedApp(Arc<ApplicationParent>)}
#[derive(Default)]struct Stats{created:usize,closed:usize,segments:usize,bytes:usize,echo:usize,redacted:usize,resumed:usize}
pub struct Factory{parent:Parent,stats:Arc<Mutex<Stats>>,generated:bool,history_enabled:bool}
impl Factory{
 pub fn normal(path:&Path)->io::Result<Self>{Ok(Self{parent:Parent::App(Arc::new(fixture_io(ApplicationParent::prepare(path))?)),stats:Arc::new(Mutex::new(Stats::default())),generated:false,history_enabled:true})}
 pub fn generated(path:&Path)->io::Result<Self>{let app_format=std::env::var("TAC_G03_APPLICATION_HISTORY_PROBE").as_deref()==Ok("1");
  let parent=if app_format{Parent::GeneratedApp(Arc::new(fixture_io(ApplicationParent::generated_application_probe(path))?))}else{Parent::Generated(Arc::new(fixture_io(ApplicationParent::generated_probe(path))?))};
  Ok(Self{parent,stats:Arc::new(Mutex::new(Stats::default())),generated:true,history_enabled:app_format||std::env::var("TAC_G03_HISTORY_PROBE").as_deref()==Ok("1")})}
 pub fn history_supported(&self)->bool{self.history_enabled}
 pub fn generated_application_history(&self)->bool{matches!(&self.parent,Parent::GeneratedApp(_))&&self.history_enabled}
 pub fn history_catalog(&self)->io::Result<Vec<tac_native_handle_fixture::private_log::history::ClosedLog>>{if !self.history_supported(){return Err(io::Error::other("protected history disabled"))}match &self.parent{Parent::Generated(p)=>fixture_io(p.generated_closed_catalog()),Parent::App(p)|Parent::GeneratedApp(p)=>fixture_io(p.application_closed_catalog())}}
 pub fn history_tail(&self,id:Uuid)->io::Result<tac_native_handle_fixture::private_log::history::HistoricalTail>{if !self.history_supported(){return Err(io::Error::other("protected history disabled"))}match &self.parent{Parent::Generated(p)=>fixture_io(p.read_generated_history(id)),Parent::App(p)|Parent::GeneratedApp(p)=>fixture_io(p.read_application_history(id))}}
 pub fn receipt(&self,verify:bool)->io::Result<String>{
  if !self.generated{return Err(io::Error::other("probe only"))}
  let s=self.stats.lock().map_err(|_|io::Error::other("secure log receipt"))?;
  if s.created==0||s.created!=s.closed||s.echo==0||s.segments<=s.closed||(!verify&&(s.redacted!=1||s.resumed!=1)){return Err(io::Error::other("secure log receipt incomplete"))}
  Ok(format!("DEFAULT SECURE LOG ACTUAL SSH PASS sessions={} segments={} bytes={} echo_sessions={} redacted_sessions={} resumed_sessions={}",s.closed,s.segments,s.bytes,s.echo,s.redacted,s.resumed))
 }
}
struct Sink{root:PrivateDirectory,id:Uuid,stats:Arc<Mutex<Stats>>,writer:Option<BufWriter<ProtectedSegment>>,index:u32,used:usize,total:usize,limit:usize,max:usize,expected:Option<Vec<u8>>,poisoned:bool,history:Option<(Arc<ApplicationParent>,bool)>}
impl LogFactory for Factory{
 fn create(&self,id:Uuid)->io::Result<Box<dyn LogSink>>{
  let root=fixture_io(match &self.parent{Parent::App(p)|Parent::Generated(p)|Parent::GeneratedApp(p)=>p.session(id)})?;
  let history=if self.history_supported(){match &self.parent{Parent::Generated(p)=>Some((p.clone(),false)),Parent::App(p)|Parent::GeneratedApp(p)=>Some((p.clone(),true))}}else{None};
  let (limit,max)=if self.generated{(32,64)}else{(SEGMENT,MAX)};
  let writer=BufWriter::with_capacity(16*1024,fixture_io(root.create_segment(id,1,limit as u64))?);
  if self.generated{self.stats.lock().map_err(|_|io::Error::other("secure log stats"))?.created+=1}
  Ok(Box::new(Sink{root,id,stats:self.stats.clone(),writer:Some(writer),index:1,used:0,total:0,limit,max,expected:self.generated.then(Vec::new),poisoned:false,history}))
 }
}
impl Sink{
 fn end_segment(&mut self)->io::Result<()>{
  let w=self.writer.take().ok_or_else(||io::Error::other("secure log segment unavailable"))?;
  fixture_io(w.into_inner().map_err(|e|e.into_error())?.finish())
 }
 fn rotate(&mut self)->io::Result<()>{
  self.end_segment()?;let i=self.index+1;if i as usize>self.max{return Err(io::Error::other("secure log capacity reached"))}
  self.writer=Some(BufWriter::with_capacity(16*1024,fixture_io(self.root.create_segment(self.id,i,self.limit as u64))?));self.index=i;self.used=0;Ok(())
 }
}
impl Write for Sink{
 fn write(&mut self,b:&[u8])->io::Result<usize>{
  if self.poisoned||b.len()>self.limit*self.max-self.total{self.poisoned=true;return Err(io::Error::other("secure log capacity or failed sink"))}
  if b.is_empty(){return Ok(0)}
  if self.used==self.limit{if let Err(e)=self.rotate(){self.poisoned=true;return Err(e)}}
  let len=b.len().min(self.limit-self.used);
  let n=match self.writer.as_mut().ok_or_else(||io::Error::other("secure log unavailable"))?.write(&b[..len]){Ok(n)=>n,Err(e)=>{self.poisoned=true;return Err(e)}};
  if let Some(expected)=self.expected.as_mut(){expected.extend_from_slice(&b[..n])}
  self.used+=n;self.total+=n;Ok(n)
 }
 fn flush(&mut self)->io::Result<()>{if self.poisoned{return Err(io::Error::other("secure log failed"))}self.writer.as_mut().ok_or_else(||io::Error::other("secure log unavailable"))?.flush()}
}
impl LogSink for Sink{
 fn finish(mut self:Box<Self>)->io::Result<()>{
  if self.poisoned{return Err(io::Error::other("secure log failed"))}
  self.end_segment()?;
  if let Some((parent,app_format))=self.history.as_ref(){if *app_format{fixture_io(parent.seal_application_closed(&self.root,self.id,self.index))?;}else{fixture_io(parent.seal_generated_closed(&self.root,self.id,self.index))?;}}
  // Generated test-only complete byte readback. Normal close uses the incremental digest and exact closed identity; historical reads are explicit.
  if let Some(expected)=self.expected.as_ref(){
   let bytes=fixture_io(self.root.read_generated_closed(self.id,self.index))?;
   let contains=|n:&[u8]|bytes.windows(n.len()).any(|w|w==n);
   if &bytes!=expected||contains(b"g03-synthetic-only")||contains(b"G03-LOG-PAUSED"){return Err(io::Error::other("secure log equivalence or exclusion failed"))}
   let mut s=self.stats.lock().map_err(|_|io::Error::other("secure log stats"))?;
   s.closed+=1;s.segments+=self.index as usize;s.bytes+=bytes.len();if contains(b"G03-UI-echo"){s.echo+=1}if contains(b"G03-REDACTION [REDACTED]"){s.redacted+=1}if contains(b"G03-LOG-RESUMED"){s.resumed+=1}
  }
  Ok(())
 }
}