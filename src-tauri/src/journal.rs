// Bounded, acknowledged ownership journal for one SSH channel.
// A child gets the existing byte history, never opens an SSH connection.
// If history was truncated before detach, refuse: replaying incomplete ANSI
// state would silently misrepresent the terminal. Detached overflow backpressures
// the source instead of dropping bytes needed by the original main terminal.
use std::collections::VecDeque;
pub const CAP: usize=1024*1024;
pub const MAX_CHUNK: usize=16*1024;
#[derive(Clone,Debug)]
pub struct Record {pub seq:u64,pub bytes:Vec<u8>}
#[derive(Default)]
struct Cursor {ack:Option<u64>,delivered:Option<u64>}
pub struct Journal {
    owner:Option<String>, title:String, lease_epoch:uuid::Uuid, closing:bool,
    main:Cursor, child:Cursor,
    records:VecDeque<Record>, bytes:usize,
    next:u64, complete:bool,
}
impl Default for Journal {
    fn default()->Self{Self{owner:None,title:String::new(),lease_epoch:uuid::Uuid::nil(),closing:false,main:Cursor::default(),child:Cursor::default(),records:VecDeque::new(),bytes:0,next:0,complete:true}}
}
impl Journal {
    pub fn is_main(&self)->bool{self.owner.is_none()}
    pub fn owner(&self)->Option<&str>{self.owner.as_deref()} pub fn lease_epoch(&self)->uuid::Uuid{self.lease_epoch}
    pub fn title(&self)->&str{&self.title}
    pub fn closing(&self)->bool{self.closing}
    pub fn begin_close(&mut self,label:&str,expected:Option<uuid::Uuid>)->Result<(),&'static str>{if !self.owns(label)||expected.is_some_and(|e|e!=self.lease_epoch){return Err("wrong or stale close lease")}self.closing=true;Ok(())}
    pub fn owns(&self,label:&str)->bool{match self.owner(){None=>label=="main",Some(child)=>label==child}}
    fn cursor(&mut self,label:&str)->Result<&mut Cursor,&'static str>{
        if label=="main"{Ok(&mut self.main)}else if self.owner()==Some(label){Ok(&mut self.child)}else{Err("wrong session owner")}
    }
    pub fn acknowledge(&mut self,label:&str,ack:Option<u64>)->Result<(),&'static str>{
        let c=self.cursor(label)?;
        if let Some(a)=ack {
            if c.delivered.is_none_or(|d|a>d)||c.ack.is_some_and(|old|a<old){return Err("invalid output acknowledgement")}
            c.ack=Some(a);
        }
        Ok(())
    }
    pub fn record_for(&mut self,label:&str)->Result<Option<Record>,&'static str>{
        if !self.owns(label){return Ok(None)}
        let ack=self.cursor(label)?.ack;
        let next=self.records.iter().find(|r|ack.is_none_or(|a|r.seq>a)).cloned();
        if let Some(r)=&next {let c=self.cursor(label)?;c.delivered=Some(r.seq);}
        Ok(next)
    }
    pub fn can_receive(&mut self)->bool{
        if self.bytes+MAX_CHUNK<=CAP{return true}
        if self.owner.is_some(){return false}
        // With main as owner, evict only already acknowledged records.
        while self.bytes+MAX_CHUNK>CAP {
            if !self.records.front().is_some_and(|r|self.main.ack.is_some_and(|a|r.seq<=a)){return false}
            if let Some(r)=self.records.pop_front(){self.bytes-=r.bytes.len();self.complete=false;}
        }
        true
    }
    pub fn push(&mut self,bytes:Vec<u8>)->Result<(),&'static str>{
        if bytes.len()>MAX_CHUNK||self.bytes+bytes.len()>CAP{return Err("journal capacity")}
        let seq=self.next;self.next=self.next.checked_add(1).ok_or("journal sequence exhausted")?;
        self.bytes+=bytes.len();self.records.push_back(Record{seq,bytes});Ok(())
    }
    pub fn detach(&mut self,label:String,title:String)->Result<(),&'static str>{
        if self.closing{return Err("session closing")}
        if self.owner.is_some(){return Err("session already detached")}
        if !self.complete{return Err("terminal replay history exceeded capacity; detach unavailable")}
        self.owner=Some(label);self.lease_epoch=uuid::Uuid::new_v4();self.title=title;self.child=Cursor::default();Ok(())
    }
    pub fn reattach(&mut self,label:&str)->bool{
        if self.owner()!=Some(label){return false}
        self.owner=None;self.lease_epoch=uuid::Uuid::new_v4();self.title.clear();self.child=Cursor::default();true
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]fn close_reservation_blocks_detach_and_stale_lease(){let mut j=Journal::default();let initial=j.lease_epoch();j.detach("tac-child-test".into(),"title".into()).unwrap();assert!(j.begin_close("main",Some(initial)).is_err());assert!(j.reattach("tac-child-test"));assert_ne!(j.lease_epoch(),initial);assert!(j.begin_close("main",Some(initial)).is_err());let epoch=j.lease_epoch();j.begin_close("main",Some(epoch)).unwrap();assert!(j.closing());assert!(j.detach("tac-child-new".into(),"title".into()).is_err());assert!(j.begin_close("tac-child-test",Some(epoch)).is_err())}
    #[test]fn same_session_replay_and_return_without_loss(){
      let mut j=Journal::default();j.push(b"first".to_vec()).unwrap();
      assert_eq!(j.record_for("main").unwrap().unwrap().bytes,b"first");
      j.acknowledge("main",Some(0)).unwrap();
      j.detach("tac-child-good".into(),"Title".into()).unwrap();
      assert!(!j.owns("main"));assert!(j.owns("tac-child-good"));assert!(!j.owns("tac-child-other"));
      assert!(j.acknowledge("tac-child-other",None).is_err());
      assert!(j.record_for("main").unwrap().is_none());
      let r=j.record_for("tac-child-good").unwrap().unwrap();assert_eq!(r.bytes,b"first");
      j.acknowledge("tac-child-good",Some(r.seq)).unwrap();
      j.push(b"second".to_vec()).unwrap();let r=j.record_for("tac-child-good").unwrap().unwrap();
      assert_eq!(r.bytes,b"second"); // close before ack, still recoverable in main
      assert!(!j.reattach("different"));assert!(j.reattach("tac-child-good"));
      let r=j.record_for("main").unwrap().unwrap();assert_eq!(r.bytes,b"second");
      j.acknowledge("main",Some(r.seq)).unwrap();assert!(j.record_for("main").unwrap().is_none());
      assert!(j.acknowledge("main",Some(200)).is_err());
    }
    #[test]fn bounded_capacity_and_no_silent_truncation(){
      let mut j=Journal::default();for _ in 0..CAP/MAX_CHUNK{j.push(vec![1;MAX_CHUNK]).unwrap();}
      j.detach("child".into(),"Title".into()).unwrap();assert!(!j.can_receive());
      assert!(j.push(vec![1]).is_err());assert!(j.reattach("child"));
      // Main has not acknowledged data yet: cannot evict.
      assert!(!j.can_receive());
      let seq=j.record_for("main").unwrap().unwrap().seq;j.acknowledge("main",Some(seq)).unwrap();
      assert!(j.can_receive());assert!(j.detach("child2".into(),"Title".into()).is_err());
    }
    #[test]fn detach_during_unacknowledged_main_pull_preserves_bytes(){
      let mut j=Journal::default();j.push(b"out".to_vec()).unwrap();let r=j.record_for("main").unwrap().unwrap();
      j.detach("child".into(),"Title".into()).unwrap();j.acknowledge("main",Some(r.seq)).unwrap();
      assert_eq!(j.record_for("child").unwrap().unwrap().bytes,b"out");
      j.push(b"later".to_vec()).unwrap();assert!(j.reattach("child"));assert_eq!(j.record_for("main").unwrap().unwrap().bytes,b"later");
    }
    #[test]fn ownership_epoch_invalidates_return_to_same_label(){
      let mut j=Journal::default();let main=j.lease_epoch();
      j.detach("child".into(),"Title".into()).unwrap();let child=j.lease_epoch();assert_ne!(main,child);
      assert!(!j.reattach("foreign"));assert_eq!(child,j.lease_epoch());
      assert!(j.reattach("child"));assert!(j.owns("main"));assert_ne!(main,j.lease_epoch());assert_ne!(child,j.lease_epoch());
    }
}