/*! Test-only secure segmented writer, no product runtime constructor. Uses
native atomic owner DACL files and the existing redactor/ring. */
use std::{fs::File,io::{self,BufWriter,Write}};
use tac_native_handle_fixture::private_log::{PrivateDirectory,ProtectedSegment,fixture_io};
use uuid::Uuid;
use zeroize::Zeroizing;
use crate::logging::RedactingLog;
pub(super) enum LogWriter{Plain(BufWriter<File>),Segmented(SegmentSink)}
impl LogWriter{
 pub(super) fn write_all(&mut self,b:&[u8])->io::Result<()>{match self{Self::Plain(w)=>w.write_all(b),Self::Segmented(w)=>w.write_all(b)}}
 pub(super) fn flush(&mut self)->io::Result<()>{match self{Self::Plain(w)=>w.flush(),Self::Segmented(w)=>w.flush()}}
 pub(super) fn finish(self)->io::Result<()>{match self{Self::Plain(mut w)=>w.flush(),Self::Segmented(mut w)=>w.close()}}
}
pub(super) struct SegmentSink{
 root:PrivateDirectory,session:Uuid,limit:usize,max:usize,index:usize,used:usize,total:usize,writer:Option<BufWriter<ProtectedSegment>>
}
impl SegmentSink{
 fn create(root:PrivateDirectory,session:Uuid,limit:usize,max:usize)->io::Result<Self>{
  if !(8..=64*1024*1024).contains(&limit)||!(1..=64).contains(&max)||limit.checked_mul(max).is_none(){return Err(io::Error::other("private log fixture limits"))}
  let writer=BufWriter::with_capacity(16*1024,fixture_io(root.create_segment(session,1,limit as u64))?);
  Ok(Self{root,session,limit,max,index:1,used:0,total:0,writer:Some(writer)})
 }
 fn flush(&mut self)->io::Result<()>{self.writer.as_mut().ok_or_else(||io::Error::other("private log sink failed or closed"))?.flush()}
 fn close(&mut self)->io::Result<()>{
  let w=self.writer.take().ok_or_else(||io::Error::other("private log sink failed or closed"))?;
  let file=w.into_inner().map_err(|e|e.into_error())?;
  fixture_io(file.finish())
 }
 fn write_all(&mut self,mut bytes:&[u8])->io::Result<()>{
  if self.writer.is_none(){return Err(io::Error::other("private log sink failed or closed"))}
  if bytes.len()>self.limit*self.max-self.total{return Err(io::Error::other("private log segment capacity reached"))}
  while !bytes.is_empty(){
   if self.used==self.limit{
    self.close()?;let next=self.index+1;
    if next>self.max{return Err(io::Error::other("private log cap"))}
    // Exact new segment only, no overwrite or temporary fallback.
    let w=BufWriter::with_capacity(16*1024,fixture_io(self.root.create_segment(self.session,next as u32,self.limit as u64))?);
    self.writer=Some(w);self.index=next;self.used=0;
   }
   let n=bytes.len().min(self.limit-self.used);
   self.writer.as_mut().ok_or_else(||io::Error::other("private log sink failed"))?.write_all(&bytes[..n])?;
   self.used+=n;self.total+=n;bytes=&bytes[n..];
  }Ok(())
 }
}
static TEST_GUARD:std::sync::Mutex<()>=std::sync::Mutex::new(());
#[test]
fn secure_rotation_redaction_pause_partial_and_ring_exact(){
 let _guard=TEST_GUARD.lock().unwrap();let root=PrivateDirectory::generated().unwrap();let id=Uuid::new_v4();
 let sink=SegmentSink::create(root.clone(),id,8,8).unwrap();
 let mut log=RedactingLog::with_writer(crate::logging::LogWriter::Fixture(LogWriter::Segmented(sink)),Zeroizing::new(b"token".to_vec())).unwrap();
 let tail=log.recording_tail();log.output(b"1234567to").unwrap();log.set_paused(true).unwrap();log.output(b"kenHIDDENto").unwrap();
 log.set_paused(false).unwrap();log.output(b"kenABCDEFGHto").unwrap();log.finish().unwrap();
 let expected=b"1234567[REDACTED][REDACTED]ABCDEFGH[REDACTED_PARTIAL]";let count=expected.len().div_ceil(8) as u32;
 let rows=root.preview(id,count).unwrap();assert_eq!(rows.len(),count as usize);assert!(rows.iter().all(|r|r.bytes<=8));
 let actual=root.read_generated_closed(id,count).unwrap();assert_eq!(actual,expected);
 let recent=tail.snapshot().unwrap();assert_eq!(recent.bytes,actual);assert_eq!(recent.total_bytes,actual.len() as u64);assert!(!recent.truncated);
 tail.discard();assert!(tail.snapshot().is_none());assert_eq!(root.read_generated_closed(id,count).unwrap(),actual);
 println!("V028 actual atomic protected segments, 8-byte rotation, split known-secret and partial marker across pause, exact concat = existing redacted ring, nondestructive manifest and discard PASS");
}
#[test]
fn secure_rotation_bounded_and_collision_fail_closed(){
 let _guard=TEST_GUARD.lock().unwrap();let root=PrivateDirectory::generated().unwrap();let id=Uuid::new_v4();
 let sink=SegmentSink::create(root.clone(),id,8,2).unwrap();
 let mut log=RedactingLog::with_writer(crate::logging::LogWriter::Fixture(LogWriter::Segmented(sink)),Zeroizing::new(vec![])).unwrap();
 let tail=log.recording_tail();log.output(b"abcdefghijklmnop").unwrap();assert!(log.output(b"q").is_err());log.finish().unwrap();
 assert_eq!(root.read_generated_closed(id,2).unwrap(),b"abcdefghijklmnop");assert_eq!(tail.snapshot().unwrap().bytes,b"abcdefghijklmnop");
 let next=Uuid::new_v4();let mut existing=root.create_segment(next,2,8).unwrap();existing.write_all(b"sentinel").unwrap();existing.finish().unwrap();
 let mut sink=SegmentSink::create(root.clone(),next,8,2).unwrap();sink.write_all(b"abcdefgh").unwrap();assert!(sink.write_all(b"i").is_err());assert!(sink.write_all(b"retry").is_err());
 assert_eq!(root.read_generated_closed(next,2).unwrap(),b"abcdefghsentinel");
 println!("V028 preflight segment cap refuses whole byte before write; failed next segment collision preserves prior log and sentinel, poisoned sink refuses retry; no deletion PASS");
}