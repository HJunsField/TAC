//! Bounded observer of precisely the visible redacted bytes accepted by the
//! existing recording writer; no file reopen, seek, raw input or new I/O.
use std::sync::{Arc,Mutex};
use zeroize::Zeroize;
pub const MAX_RECENT_RECORDING_BYTES:usize=64*1024;
#[derive(Debug)]
pub struct RecentRecording{
    pub bytes:Vec<u8>,
    pub total_bytes:u64,
    pub truncated:bool,
}
impl Drop for RecentRecording{fn drop(&mut self){self.bytes.zeroize()}}
struct Inner{bytes:Option<Box<[u8]>>,start:usize,len:usize,total:u64,discarded:bool}
impl Inner{
    fn erase_all(&mut self){if let Some(mut bytes)=self.bytes.take(){bytes.zeroize()}self.start=0;self.len=0;}
}
impl Drop for Inner{fn drop(&mut self){self.erase_all()}}
#[derive(Clone)]
pub(crate) struct RecordingTail(Arc<Mutex<Inner>>);
impl RecordingTail{
    pub(crate) fn new()->Self{Self(Arc::new(Mutex::new(Inner{bytes:None,start:0,len:0,total:0,discarded:false})))}
    /// Observer failures never alter primary recording results. Allocate at
    /// most one fixed-size zeroed buffer, only once the first byte is recorded.
    pub(crate) fn append(&self,bytes:&[u8]){
        if bytes.is_empty(){return}
        let Ok(mut inner)=self.0.lock() else{return};
        if inner.discarded{return}
        let cap=MAX_RECENT_RECORDING_BYTES;
        inner.total=inner.total.saturating_add(bytes.len() as u64);
        let (start,len)=(inner.start,inner.len);
        let ring=inner.bytes.get_or_insert_with(||vec![0;cap].into_boxed_slice());
        if bytes.len()>=cap{
            ring.copy_from_slice(&bytes[bytes.len()-cap..]);inner.start=0;inner.len=cap;
        }else{
            let write=(start+len)%cap;
            let first=bytes.len().min(cap-write);
            ring[write..write+first].copy_from_slice(&bytes[..first]);
            ring[..bytes.len()-first].copy_from_slice(&bytes[first..]);
            let excess=(len+bytes.len()).saturating_sub(cap);
            inner.start=(start+excess)%cap;inner.len=(len+bytes.len()).min(cap);
        }
    }
    /// Nonblocking reader. Contention/poison/discard is explicit unavailable.
    pub(crate) fn snapshot(&self)->Option<RecentRecording>{
        let inner=self.0.try_lock().ok()?;
        if inner.discarded{return None}
        let mut bytes=Vec::with_capacity(inner.len);
        if let Some(ring)=&inner.bytes{
            let first=inner.len.min(MAX_RECENT_RECORDING_BYTES-inner.start);
            bytes.extend_from_slice(&ring[inner.start..inner.start+first]);bytes.extend_from_slice(&ring[..inner.len-first]);
        }
        Some(RecentRecording{bytes,total_bytes:inner.total,truncated:inner.total>inner.len as u64})
    }
    /// Forgotten terminal tab never exposes prior log tail again, even if a
    /// core registry retains disconnected handle. Zero/release fixed buffer.
    /// Disk stays untouched and later recording writes remain unchanged.
    pub(crate) fn discard(&self){
        let mut inner=self.0.lock().unwrap_or_else(|e|e.into_inner());
        inner.erase_all();inner.total=0;inner.discarded=true;
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn cap_suffix_and_discard_no_repopulation(){
        let t=RecordingTail::new();t.append(&vec![b'x';MAX_RECENT_RECORDING_BYTES]);t.append(b"last");
        let s=t.snapshot().unwrap();assert_eq!(s.bytes.len(),MAX_RECENT_RECORDING_BYTES);assert!(s.bytes.ends_with(b"last"));assert!(s.truncated);assert_eq!(s.total_bytes,MAX_RECENT_RECORDING_BYTES as u64+4);
        t.append(&vec![b'z';MAX_RECENT_RECORDING_BYTES+10]);assert!(t.snapshot().unwrap().bytes.iter().all(|x|*x==b'z'));
        let clone=t.clone();t.discard();assert!(clone.snapshot().is_none());clone.append(b"late");assert!(clone.snapshot().is_none());assert!(clone.0.lock().unwrap().bytes.is_none());
    }
    #[test]fn observer_is_nonblocking_when_contended(){
        let t=RecordingTail::new();t.append(b"safe");let guard=t.0.lock().unwrap();assert!(t.snapshot().is_none());drop(guard);assert_eq!(t.snapshot().unwrap().bytes,b"safe");
    }
}
