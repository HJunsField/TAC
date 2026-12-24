use std::{
    io::{self, Read, Write},
    sync::{Arc, Mutex, atomic::{AtomicBool, Ordering}, mpsc::{
        self, Receiver, RecvTimeoutError, SyncSender, TryRecvError, TrySendError,
    }},
    thread::{self, JoinHandle},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};
use serialport::SerialPort;
use crate::{
    codec::{decode_hex,encode_ascii,LineEnding}, config::{OpenConsent,PortSettings,FlowControl},
    device::{DeviceSelection,PortKey,Registry,Reservation}, error::{temporary_io,io_fault,driver_control_error},
    ErrorCode, SerialError, SerialResult,
};

pub const MAX_READ_BYTES:usize=4096;
pub const MAX_SEND_BYTES:usize=64*1024;
const IO_SLICE:Duration=Duration::from_millis(25);
const IDLE_YIELD:Duration=Duration::from_millis(2);
const BACKPRESSURE_YIELD:Duration=Duration::from_millis(5);

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum SessionPhase { Opening, PortOpen, Closing, Closed, Failed(ErrorCode) }

#[derive(Clone,Debug,Eq,PartialEq)]
pub struct SessionSnapshot {
    pub phase:SessionPhase,
    /// Bytes actually returned by the driver; NOT proof of application/host response.
    pub rx_bytes:u64,
    pub published_rx_bytes:u64,
    /// Bytes the driver reported written; NOT a wire acknowledgement.
    pub tx_bytes:u64,
    pub echo_bytes:u64,
    pub published_echo_bytes:u64,
}
impl SessionSnapshot {
    pub fn received_bytes(&self)->bool { self.rx_bytes>0 }
    pub fn undelivered_rx_bytes(&self)->u64 { self.rx_bytes.saturating_sub(self.published_rx_bytes) }
    pub fn undelivered_echo_bytes(&self)->u64 { self.echo_bytes.saturating_sub(self.published_echo_bytes) }
}
struct Shared {
    snapshot:Mutex<SessionSnapshot>,
    stop:AtomicBool,
}
impl Shared {
    fn new()->Self {
        Self { snapshot:Mutex::new(SessionSnapshot{phase:SessionPhase::Opening,rx_bytes:0,published_rx_bytes:0,tx_bytes:0,echo_bytes:0,published_echo_bytes:0}),stop:AtomicBool::new(false) }
    }
    fn update<R>(&self,f:impl FnOnce(&mut SessionSnapshot)->R)->R{
        let mut s=self.snapshot.lock().unwrap_or_else(|e|e.into_inner());f(&mut s)
    }
    fn snapshot(&self)->SessionSnapshot { self.update(|s|s.clone()) }
    fn cancelled(&self)->bool { self.stop.load(Ordering::Acquire) }
    fn request_stop(&self){
        self.stop.store(true,Ordering::Release);
        self.update(|s|if matches!(s.phase,SessionPhase::Opening|SessionPhase::PortOpen){s.phase=SessionPhase::Closing});
    }
    fn final_phase(&self,p:SessionPhase){self.update(|s|s.phase=p)}
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum DataStream { Received, LocalEcho }
/// No Debug derive: avoid accidental payload disclosure from native logs.
pub struct DataChunk {
    pub stream:DataStream,
    pub offset:u64,
    pub unix_millis:u64,
    pub bytes:Vec<u8>,
}

fn unix_millis()->u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d|d.as_millis().min(u64::MAX as u128) as u64).unwrap_or(0)
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct WorkerLimits {
    pub command_slots:usize,
    pub event_slots:usize,
    pub backpressure_timeout:Duration,
}
impl Default for WorkerLimits {
    fn default()->Self{
        Self{command_slots:8,event_slots:64,backpressure_timeout:Duration::from_secs(2)}
    }
}
impl WorkerLimits {
    fn validate(self)->SerialResult<()>{
        if !(1..=16).contains(&self.command_slots)||!(1..=128).contains(&self.event_slots)
            ||self.backpressure_timeout<Duration::from_millis(50)||self.backpressure_timeout>Duration::from_secs(10){
            return Err(SerialError::new(ErrorCode::InvalidSettings,"Worker queues or backpressure timeout outside the bounded range."));
        }
        Ok(())
    }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct Pacing {
    pub byte_delay:Duration,
    pub line_delay:Duration,
}
impl Default for Pacing {
    fn default()->Self{Self{byte_delay:Duration::ZERO,line_delay:Duration::ZERO}}
}
impl Pacing {
    fn validate(self)->SerialResult<()>{
        if self.byte_delay>Duration::from_secs(1)||self.line_delay>Duration::from_secs(5){
            return Err(SerialError::new(ErrorCode::InvalidSettings,"Pacing delay exceeds bounded range."));
        }
        Ok(())
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum ReceiptStatus { Written, Cancelled, TimedOut, Failed(ErrorCode) }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct SendReceipt {
    pub bytes_written:usize,
    pub total_bytes:usize,
    pub status:ReceiptStatus,
}
/// A cloneable cancellation capability; contains no receiver, data, or device path.
#[derive(Clone)]
pub struct SendCancellation(Arc<AtomicBool>);
impl SendCancellation {
    pub fn cancel(&self) { self.0.store(true,Ordering::Release); }
}
pub struct SendSubmission {
    cancel:Arc<AtomicBool>,
    receipt:Receiver<SendReceipt>,
}
impl SendSubmission {
    /// Stops future writes for this particular job. Already-written bytes cannot
    /// be recalled; the eventual receipt reports the actual accepted count.
    pub fn cancel(&self) { self.cancel.store(true,Ordering::Release); }
    pub fn cancellation(&self)->SendCancellation { SendCancellation(self.cancel.clone()) }
    pub fn wait(&self,timeout:Duration)->Result<SendReceipt,RecvTimeoutError> { self.receipt.recv_timeout(timeout) }
}

#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum Signal { Dtr(bool), Rts(bool), BreakPulse(Duration) }
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub struct LineStatus {
    pub cts:Option<bool>,pub dsr:Option<bool>,pub ri:Option<bool>,pub cd:Option<bool>,
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum SignalResult { Applied, Status(LineStatus), Failed(ErrorCode), Cancelled }
pub struct SignalSubmission { receipt:Receiver<SignalResult> }
impl SignalSubmission {
    pub fn wait(&self,timeout:Duration)->Result<SignalResult,RecvTimeoutError>{self.receipt.recv_timeout(timeout)}
}

struct SendJob {
    bytes:Vec<u8>,
    pacing:Pacing,
    delimiter:LineEnding,
    deadline:Instant,
    cancel:Arc<AtomicBool>,
    receipt:SyncSender<SendReceipt>,
    written:usize,
    due:Instant,
}
impl SendJob {
    fn finish(self,status:ReceiptStatus) {
        let _=self.receipt.try_send(SendReceipt{bytes_written:self.written,total_bytes:self.bytes.len(),status});
    }
    fn cancel_status(&self,now:Instant)->Option<ReceiptStatus> {
        if self.cancel.load(Ordering::Acquire){Some(ReceiptStatus::Cancelled)}
        else if now>=self.deadline{Some(ReceiptStatus::TimedOut)}else{None}
    }
    // A typed/pasted LF, CR or CRLF is a logical boundary. Never normalize,
    // append extra bytes or split CRLF into two delays. The selected EOL still
    // controls only the explicitly appended ASCII suffix.
    fn line_boundary(&self,end:usize)->bool {
        if self.delimiter==LineEnding::None{return false}
        LineEnding::Lf.at_end(&self.bytes,end)
          || (LineEnding::Cr.at_end(&self.bytes,end)&&self.bytes.get(end)!=Some(&b'\n'))
    }
    fn next_slice_len(&self)->usize {
        let remaining=self.bytes.len()-self.written;
        let max=if !self.pacing.byte_delay.is_zero(){remaining.min(1)}
            else{remaining.min(MAX_READ_BYTES)};
        if !self.pacing.line_delay.is_zero()&&self.delimiter!=LineEnding::None{
            for n in 1..=max {
                if self.line_boundary(self.written+n){return n}
            }
        }
        max
    }
    fn advance(&mut self,n:usize,now:Instant) {
        self.written+=n;
        let after_line=if self.line_boundary(self.written){self.pacing.line_delay}else{Duration::ZERO};
        self.due=now+self.pacing.byte_delay+after_line;
    }
}
enum Command {
    Send(SendJob),
    Signal(Signal,SyncSender<SignalResult>),
    Status(SyncSender<SignalResult>),
}

pub struct SerialSession {
    settings:PortSettings,
    commands:SyncSender<Command>,
    events:Receiver<DataChunk>,
    shared:Arc<Shared>,
    thread:Option<JoinHandle<()>>,
}
impl SerialSession {
    pub fn snapshot(&self)->SessionSnapshot { self.shared.snapshot() }
    pub fn settings(&self)->PortSettings { self.settings }
    pub fn receive(&self,timeout:Duration)->Result<DataChunk,RecvTimeoutError>{self.events.recv_timeout(timeout)}
    fn ensure_open(&self)->SerialResult<()>{
        if self.shared.cancelled()||self.snapshot().phase!=SessionPhase::PortOpen{
            return Err(SerialError::new(ErrorCode::NotOpen,"Serial port is not open."));
        }
        Ok(())
    }
    fn enqueue(&self,command:Command)->SerialResult<()>{
        self.ensure_open()?;
        self.commands.try_send(command).map_err(|err|match err{
            TrySendError::Full(_)=>SerialError::new(ErrorCode::QueueFull,"Serial command queue is full; wait or cancel existing send."),
            TrySendError::Disconnected(_)=>SerialError::new(ErrorCode::NotOpen,"Serial actor is no longer open."),
        })
    }
    fn send_bytes(&self,bytes:Vec<u8>,pacing:Pacing,delimiter:LineEnding,deadline:Duration)->SerialResult<SendSubmission>{
        pacing.validate()?;
        if bytes.is_empty(){return Err(SerialError::new(ErrorCode::InvalidPayload,"Cannot submit an empty serial payload."))}
        if bytes.len()>MAX_SEND_BYTES{return Err(SerialError::new(ErrorCode::TooLarge,"Serial send exceeds the bounded size."))}
        if deadline<Duration::from_millis(50)||deadline>Duration::from_secs(120){
            return Err(SerialError::new(ErrorCode::InvalidSettings,"Send deadline must be between 50 ms and 120 s."));
        }
        let (receipt,rx)=mpsc::sync_channel(1);let cancel=Arc::new(AtomicBool::new(false));let now=Instant::now();
        self.enqueue(Command::Send(SendJob{bytes,pacing,delimiter,deadline:now+deadline,cancel:cancel.clone(),receipt,written:0,due:now}))?;
        Ok(SendSubmission{cancel,receipt:rx})
    }
    /// Text mode strictly validates ASCII, respects configured line ending and
    /// explicit pacing. Binary HEX mode never appends any suffix.
    pub fn send_ascii(&self,text:&str,pacing:Pacing,deadline:Duration)->SerialResult<SendSubmission>{
        let ending=self.settings.line_ending;self.send_bytes(encode_ascii(text,ending)?,pacing,ending,deadline)
    }
    pub fn send_hex(&self,text:&str,byte_delay:Duration,deadline:Duration)->SerialResult<SendSubmission>{
        self.send_bytes(decode_hex(text)?,Pacing{byte_delay,line_delay:Duration::ZERO},LineEnding::None,deadline)
    }
    /// Deliberately not an implicit file transfer API (C05 separate approval).
    pub fn send_raw_bytes(&self,bytes:&[u8],byte_delay:Duration,deadline:Duration)->SerialResult<SendSubmission>{
        if bytes.len()>MAX_SEND_BYTES{return Err(SerialError::new(ErrorCode::TooLarge,"Raw serial command is too large."))}
        self.send_bytes(bytes.to_vec(),Pacing{byte_delay,line_delay:Duration::ZERO},LineEnding::None,deadline)
    }
    /// Line signals can reset or affect attached hardware. Each call requires
    /// an explicit acknowledged UI action, and BREAK is always time-bounded.
    pub fn line_signal(&self,signal:Signal,consent:OpenConsent)->SerialResult<SignalSubmission>{
        if consent!=OpenConsent::AcknowledgedLineChangeRisk{
            return Err(SerialError::new(ErrorCode::SignalConsentRequired,"Explicit line-signal risk acknowledgement required."));
        }
        match signal {
            Signal::Rts(_) if self.settings.flow_control==FlowControl::RtsCts =>
                return Err(SerialError::new(ErrorCode::InvalidSettings,"Manual RTS conflicts with RTS/CTS flow control.")),
            Signal::BreakPulse(d) if d<Duration::from_millis(10)||d>Duration::from_secs(1) =>
                return Err(SerialError::new(ErrorCode::InvalidSettings,"BREAK duration must be 10–1000 ms.")),
            _=>{}
        }
        let(tx,rx)=mpsc::sync_channel(1);self.enqueue(Command::Signal(signal,tx))?;Ok(SignalSubmission{receipt:rx})
    }
    /// Explicit, non-polling line-status read. Unknown/unsupported status remains
    /// None; it is never represented as a deasserted false pin.
    pub fn line_status(&self)->SerialResult<SignalSubmission>{
        let(tx,rx)=mpsc::sync_channel(1);self.enqueue(Command::Status(tx))?;Ok(SignalSubmission{receipt:rx})
    }
    /// Nonblocking cancellation even if either bounded queue is full.
    pub fn request_disconnect(&self){self.shared.request_stop()}
    /// Join only after the worker reports finished. If a driver operation exceeds
    /// timeout, the caller gets false and the port reservation stays held.
    pub fn wait_closed(&mut self,timeout:Duration)->bool{
        self.request_disconnect();let start=Instant::now();
        while self.thread.as_ref().is_some_and(|t|!t.is_finished()){
            if start.elapsed()>=timeout{return false} thread::sleep(Duration::from_millis(2));
        }
        if let Some(handle)=self.thread.take(){
            if handle.join().is_err(){self.shared.final_phase(SessionPhase::Failed(ErrorCode::WorkerFailed));}
        }
        true
    }
}
impl Drop for SerialSession {
    fn drop(&mut self){self.request_disconnect();}
}

#[derive(Default,Clone)]
pub struct SerialManager { registry:Registry }
impl SerialManager {
    /// Returns an Opening session without blocking the UI on a driver open.
    /// The worker revalidates the device selection immediately before use.
    #[cfg(not(feature="mock-ui"))]
    pub fn connect(&self,selection:DeviceSelection,settings:PortSettings,consent:OpenConsent,limits:WorkerLimits)->SerialResult<SerialSession>{
        settings.validate()?;limits.validate()?;
        if consent!=OpenConsent::AcknowledgedLineChangeRisk{
            return Err(SerialError::new(ErrorCode::OpeningConsentRequired,"Confirm serial line-change/reset risk before opening."));
        }
        let key=selection.key();
        self.spawn(key,settings,limits,move |shared|{
            let name=selection.revalidate()?;
            if shared.cancelled(){return Err(SerialError::new(ErrorCode::Cancelled,"Serial open cancelled."))}
            let mut port=settings.open_exact(name,IO_SLICE,consent)?;
            // The OS may have changed line state while opening; do not issue
            // additional explicit signals if device identity changed meanwhile.
            selection.revalidate()?;
            settings.apply_initial_signals(port.as_mut(),||shared.cancelled())?;
            Ok(Box::new(NativeTransport::new(port)))
        })
    }
    fn spawn<F>(&self,key:PortKey,settings:PortSettings,limits:WorkerLimits,open:F)->SerialResult<SerialSession>
    where F: FnOnce(&Shared)->SerialResult<Box<dyn Transport>>+Send+'static {
        settings.validate()?;limits.validate()?;
        let reservation=self.registry.reserve(key)?;
        let(cmd_tx,cmd_rx)=mpsc::sync_channel(limits.command_slots);
        let(evt_tx,evt_rx)=mpsc::sync_channel(limits.event_slots);
        let shared=Arc::new(Shared::new());let worker_shared=shared.clone();
        let worker=thread::Builder::new().name("tac-serial".into()).spawn(move ||{
            worker_entry(open,reservation,cmd_rx,evt_tx,worker_shared,settings,limits);
        }).map_err(|_|SerialError::new(ErrorCode::WorkerFailed,"Unable to allocate serial worker."))?;
        Ok(SerialSession{settings,commands:cmd_tx,events:evt_rx,shared,thread:Some(worker)})
    }
}

// One worker owns exactly one driver handle; never clone it between tasks.
trait Transport: Read+Write+Send {
    fn set_dtr(&mut self,value:bool)->SerialResult<()>;
    fn set_rts(&mut self,value:bool)->SerialResult<()>;
    fn set_break(&mut self)->SerialResult<()>;
    fn clear_break(&mut self)->SerialResult<()>;
    fn read_status(&mut self)->LineStatus;
}
#[cfg(not(feature="mock-ui"))]
struct NativeTransport { port:Box<dyn SerialPort>, break_active:bool }
#[cfg(not(feature="mock-ui"))]
impl NativeTransport { fn new(port:Box<dyn SerialPort>)->Self{Self{port,break_active:false}} }
#[cfg(not(feature="mock-ui"))]
impl Drop for NativeTransport {
    fn drop(&mut self){if self.break_active{let _=self.port.clear_break();}}
}
#[cfg(not(feature="mock-ui"))]
impl Read for NativeTransport {
    fn read(&mut self,buf:&mut [u8])->io::Result<usize>{self.port.read(buf)}
}
#[cfg(not(feature="mock-ui"))]
impl Write for NativeTransport {
    fn write(&mut self,buf:&[u8])->io::Result<usize>{self.port.write(buf)}
    fn flush(&mut self)->io::Result<()> { self.port.flush() }
}
#[cfg(not(feature="mock-ui"))]
impl Transport for NativeTransport {
    fn set_dtr(&mut self,v:bool)->SerialResult<()> {self.port.write_data_terminal_ready(v).map_err(driver_control_error)}
    fn set_rts(&mut self,v:bool)->SerialResult<()> {self.port.write_request_to_send(v).map_err(driver_control_error)}
    fn set_break(&mut self)->SerialResult<()> {
        self.port.set_break().map_err(driver_control_error)?;self.break_active=true;Ok(())
    }
    fn clear_break(&mut self)->SerialResult<()> {
        self.port.clear_break().map_err(driver_control_error)?;self.break_active=false;Ok(())
    }
    fn read_status(&mut self)->LineStatus {
        LineStatus{cts:self.port.read_clear_to_send().ok(),dsr:self.port.read_data_set_ready().ok(),
            ri:self.port.read_ring_indicator().ok(),cd:self.port.read_carrier_detect().ok()}
    }
}

fn reject(command:Command,status:ReceiptStatus){
    match command{
        Command::Send(j)=>j.finish(status),
        Command::Signal(_,tx)|Command::Status(tx)=>{
            let result=match status{ReceiptStatus::Failed(e)=>SignalResult::Failed(e),_=>SignalResult::Cancelled};
            let _=tx.try_send(result);
        }
    }
}
fn worker_entry<F>(open:F,_reservation:Reservation,commands:Receiver<Command>,events:SyncSender<DataChunk>,shared:Arc<Shared>,settings:PortSettings,limits:WorkerLimits)
where F:FnOnce(&Shared)->SerialResult<Box<dyn Transport>>{
    // Panic does not free the reservation until native worker exits; do not
    // propagate payload or driver description. Driver panics are not expected.
    let final_phase=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||{
        if shared.cancelled(){return SessionPhase::Closed}
        match open(&shared){
            Ok(port)=>{
                if shared.cancelled(){drop(port);return SessionPhase::Closed}
                let opened=shared.update(|s|{
                    if matches!(s.phase,SessionPhase::Opening){
                        s.phase=SessionPhase::PortOpen;true
                    }else{false}
                });
                if !opened{drop(port);return SessionPhase::Closed}
                run(port,&commands,&events,&shared,settings,limits)
            }
            Err(e)=>if shared.cancelled(){SessionPhase::Closed}else{SessionPhase::Failed(e.code)},
        }
    })).unwrap_or(SessionPhase::Failed(ErrorCode::WorkerFailed));
    // No queued command can silently report success after a failure or stop.
    let status=match final_phase{SessionPhase::Failed(e)=>ReceiptStatus::Failed(e),_=>ReceiptStatus::Cancelled};
    // Drop command receiver after best-effort rejection. Concurrent late submit
    // sees disconnected or a closed receipt; never a Written result.
    shared.final_phase(final_phase);
    while let Ok(c)=commands.try_recv(){reject(c,status)}
}

struct BreakGuard { end:Instant, receipt:SyncSender<SignalResult> }
fn signal_reply(tx:SyncSender<SignalResult>,result:SerialResult<()>){
    let msg=match result{Ok(())=>SignalResult::Applied,Err(e)=>SignalResult::Failed(e.code)};
    let _=tx.try_send(msg);
}
fn publish(events:&SyncSender<DataChunk>,shared:&Shared,chunk:DataChunk)->Result<(),TrySendError<DataChunk>>{
    let stream=chunk.stream;let n=chunk.bytes.len() as u64;
    events.try_send(chunk)?;
    shared.update(|s|match stream{
        DataStream::Received=>s.published_rx_bytes=s.published_rx_bytes.saturating_add(n),
        DataStream::LocalEcho=>s.published_echo_bytes=s.published_echo_bytes.saturating_add(n),
    });
    Ok(())
}

fn run(mut port:Box<dyn Transport>,commands:&Receiver<Command>,events:&SyncSender<DataChunk>,shared:&Shared,settings:PortSettings,limits:WorkerLimits)->SessionPhase{
    let mut current:Option<SendJob>=None;
    let mut break_guard:Option<BreakGuard>=None;
    let mut pending:Option<(DataChunk,Instant)>=None;
    let mut read_buf=[0u8;MAX_READ_BYTES];
    let final_phase='worker: loop {
        if shared.cancelled(){break SessionPhase::Closed}
        let now=Instant::now();

        // Timed BREAK cleanup and send cancellation/deadlines must proceed even
        // when the UI output queue stays full.
        if break_guard.as_ref().is_some_and(|g|now>=g.end){
            let g=break_guard.take().expect("guard exists");
            let result=port.clear_break();
            let error=result.as_ref().err().map(|e|e.code);
            signal_reply(g.receipt,result);
            if let Some(code)=error{break SessionPhase::Failed(code)}
        }
        if let Some(status)=current.as_ref().and_then(|j|j.cancel_status(now)){
            current.take().expect("job exists").finish(status);
        }

        if let Some((chunk,since))=pending.take(){
            match publish(events,shared,chunk){
                Ok(())=>{},
                Err(TrySendError::Full(chunk))=>{
                    pending=Some((chunk,since));
                    if now.saturating_duration_since(since)>=limits.backpressure_timeout{
                        break SessionPhase::Failed(ErrorCode::Backpressure);
                    }
                    thread::sleep(BACKPRESSURE_YIELD);continue
                },
                Err(TrySendError::Disconnected(_))=>break SessionPhase::Closed,
            }
        }
        if current.is_none()&&break_guard.is_none(){
            match commands.try_recv(){
                Ok(c) if shared.cancelled()=>{reject(c,ReceiptStatus::Cancelled);break SessionPhase::Closed},
                Ok(Command::Send(j))=>{
                    if let Some(status)=j.cancel_status(now){j.finish(status)}else{current=Some(j)}
                },
                Ok(Command::Signal(signal,tx))=>match signal{
                    Signal::Dtr(v)=>{
                        let result=port.set_dtr(v);let disconnected=matches!(result,Err(e) if e.code==ErrorCode::Disconnected);
                        signal_reply(tx,result);if disconnected{break SessionPhase::Failed(ErrorCode::Disconnected)}
                    },
                    Signal::Rts(v)=>{
                        let result=port.set_rts(v);let disconnected=matches!(result,Err(e) if e.code==ErrorCode::Disconnected);
                        signal_reply(tx,result);if disconnected{break SessionPhase::Failed(ErrorCode::Disconnected)}
                    },
                    Signal::BreakPulse(d)=>match port.set_break(){
                        Ok(())=>break_guard=Some(BreakGuard{end:Instant::now()+d,receipt:tx}),
                        Err(e)=>{let _=tx.try_send(SignalResult::Failed(e.code));if e.code==ErrorCode::Disconnected{break SessionPhase::Failed(e.code)}}
                    },
                },
                Ok(Command::Status(tx))=>{let _=tx.try_send(SignalResult::Status(port.read_status()));},
                Err(TryRecvError::Disconnected)=>break SessionPhase::Closed,
                Err(TryRecvError::Empty)=>{},
            }
        }

        if shared.cancelled(){break SessionPhase::Closed}
        if let Some(j)=current.as_mut(){
            let now=Instant::now();
            if let Some(status)=j.cancel_status(now){current.take().expect("job exists").finish(status);}
            else if now>=j.due{
                let start=j.written;let len=j.next_slice_len();
                match port.write(&j.bytes[start..start+len]){
                    Ok(0)=>{}, // no progress; absolute job deadline still bounds retries
                    Ok(n) if n<=len=>{
                        let offset=shared.update(|s|{let old=s.tx_bytes;s.tx_bytes=s.tx_bytes.saturating_add(n as u64);old});
                        j.advance(n,Instant::now());
                        if settings.local_echo{
                            shared.update(|s|s.echo_bytes=s.echo_bytes.saturating_add(n as u64));
                            let chunk=DataChunk{stream:DataStream::LocalEcho,offset,unix_millis:unix_millis(),bytes:j.bytes[start..start+n].to_vec()};
                            match publish(events,shared,chunk){
                                Ok(())=>{},
                                Err(TrySendError::Full(chunk))=>pending=Some((chunk,Instant::now())),
                                Err(TrySendError::Disconnected(_))=>break 'worker SessionPhase::Closed,
                            }
                        }
                        let terminal=if shared.cancelled(){Some(ReceiptStatus::Cancelled)}
                            else{j.cancel_status(Instant::now()).or_else(||(j.written==j.bytes.len()).then_some(ReceiptStatus::Written))};
                        if let Some(status)=terminal{current.take().expect("job exists").finish(status)}
                    },
                    Ok(_)=>break SessionPhase::Failed(ErrorCode::Io), // malformed driver result
                    Err(ref e) if temporary_io(e)=>{},
                    Err(e)=>break SessionPhase::Failed(io_fault(&e).code),
                }
            }
        }
        if pending.is_some(){continue}
        if shared.cancelled(){break SessionPhase::Closed}
        match port.read(&mut read_buf){
            Ok(0)=>thread::sleep(IDLE_YIELD), // no data != a failed physical device
            Ok(n) if n<=read_buf.len()=>{
                let offset=shared.update(|s|{let old=s.rx_bytes;s.rx_bytes=s.rx_bytes.saturating_add(n as u64);old});
                let chunk=DataChunk{stream:DataStream::Received,offset,unix_millis:unix_millis(),bytes:read_buf[..n].to_vec()};
                match publish(events,shared,chunk){
                    Ok(())=>{},
                    Err(TrySendError::Full(chunk))=>pending=Some((chunk,Instant::now())),
                    Err(TrySendError::Disconnected(_))=>break SessionPhase::Closed,
                }
            },
            Ok(_)=>break SessionPhase::Failed(ErrorCode::Io),
            Err(ref e) if temporary_io(e)=>thread::sleep(IDLE_YIELD),
            Err(e)=>break SessionPhase::Failed(io_fault(&e).code),
        }
    };
    // Explicit clear on cancellation or failure. If clearing fails, state is
    // failed rather than asserting that the physical line was safely cleared.
    let mut final_phase=final_phase;
    if let Some(g)=break_guard.take(){
        match port.clear_break(){
            Ok(())=>{let _=g.receipt.try_send(SignalResult::Cancelled);},
            Err(e)=>{let _=g.receipt.try_send(SignalResult::Failed(e.code));final_phase=SessionPhase::Failed(e.code);}
        }
    }
    if let Some(j)=current.take(){
        let status=match final_phase{SessionPhase::Failed(e)=>ReceiptStatus::Failed(e),_=>ReceiptStatus::Cancelled};
        j.finish(status);
    }
    // No flush/clear during close: both may block or discard device data.
    drop(port);
    final_phase
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Barrier;

    #[derive(Default)]
    struct MockState {
        rx:VecDeque<u8>,tx:Vec<u8>,read_max:usize,write_max:usize,
        write_timeout:bool,read_fault:bool,closed:bool,signals:Vec<&'static str>,
    }
    struct Mock(Arc<Mutex<MockState>>);
    impl Drop for Mock {
        fn drop(&mut self){self.0.lock().unwrap().closed=true}
    }
    impl Read for Mock {
        fn read(&mut self,buf:&mut [u8])->io::Result<usize>{
            let mut m=self.0.lock().unwrap();
            if m.read_fault{return Err(io::Error::from(io::ErrorKind::BrokenPipe))}
            let n=buf.len().min(m.rx.len()).min(if m.read_max==0{MAX_READ_BYTES}else{m.read_max});
            for b in &mut buf[..n]{*b=m.rx.pop_front().unwrap()}
            if n==0{drop(m);thread::sleep(Duration::from_millis(2));Err(io::Error::from(io::ErrorKind::TimedOut))}
            else{Ok(n)}
        }
    }
    impl Write for Mock {
        fn write(&mut self,buf:&[u8])->io::Result<usize>{
            let mut m=self.0.lock().unwrap();
            if m.write_timeout{return Err(io::Error::from(io::ErrorKind::TimedOut))}
            let n=buf.len().min(if m.write_max==0{MAX_READ_BYTES}else{m.write_max});
            m.tx.extend_from_slice(&buf[..n]);Ok(n)
        }
        fn flush(&mut self)->io::Result<()> {Ok(())}
    }
    impl Transport for Mock {
        fn set_dtr(&mut self,v:bool)->SerialResult<()>{self.0.lock().unwrap().signals.push(if v{"dtr-on"}else{"dtr-off"});Ok(())}
        fn set_rts(&mut self,v:bool)->SerialResult<()>{self.0.lock().unwrap().signals.push(if v{"rts-on"}else{"rts-off"});Ok(())}
        fn set_break(&mut self)->SerialResult<()>{self.0.lock().unwrap().signals.push("break-on");Ok(())}
        fn clear_break(&mut self)->SerialResult<()>{self.0.lock().unwrap().signals.push("break-off");Ok(())}
        fn read_status(&mut self)->LineStatus {LineStatus{cts:Some(true),dsr:Some(false),ri:None,cd:None}}
    }
    const WAIT:Duration=Duration::from_secs(3);
    fn until(f:impl Fn()->bool){
        let start=Instant::now();
        while !f(){assert!(start.elapsed()<WAIT,"fixture wait timed out");thread::sleep(Duration::from_millis(2))}
    }
    fn mock(manager:&SerialManager,key:&str,state:Arc<Mutex<MockState>>,settings:PortSettings,limits:WorkerLimits)->SerialResult<SerialSession>{
        manager.spawn(PortKey(key.into()),settings,limits,move |_|Ok(Box::new(Mock(state))))
    }
    fn opened(s:&SerialSession){until(||s.snapshot().phase==SessionPhase::PortOpen)}
    fn model()->Arc<Mutex<MockState>>{Arc::new(Mutex::new(MockState::default()))}

    #[test]
    fn partial_writes_binary_text_and_distinct_echo() {
        let m=SerialManager::default();let state=model();state.lock().unwrap().write_max=2;
        let settings=PortSettings{local_echo:true,line_ending:LineEnding::CrLf,..PortSettings::default()};
        let mut s=mock(&m,"fixture-a",state.clone(),settings,WorkerLimits::default()).unwrap();opened(&s);
        let a=s.send_ascii("abc",Pacing::default(),WAIT).unwrap().wait(WAIT).unwrap();
        assert_eq!(a,SendReceipt{bytes_written:5,total_bytes:5,status:ReceiptStatus::Written});
        let b=s.send_hex("00 FF",Duration::ZERO,WAIT).unwrap().wait(WAIT).unwrap();
        assert_eq!(b.bytes_written,2);assert_eq!(b.status,ReceiptStatus::Written);
        assert_eq!(state.lock().unwrap().tx,b"abc\r\n\x00\xff");
        let mut bytes=Vec::new();
        while bytes.len()<7 {
            let chunk=s.receive(WAIT).unwrap();assert_eq!(chunk.stream,DataStream::LocalEcho);
            assert_eq!(chunk.offset,bytes.len() as u64);bytes.extend(chunk.bytes);
        }
        assert_eq!(bytes,b"abc\r\n\x00\xff");
        assert_eq!(s.snapshot().rx_bytes,0);assert!(!s.snapshot().received_bytes());
        assert_eq!(s.snapshot().tx_bytes,7);assert!(s.wait_closed(WAIT));assert!(state.lock().unwrap().closed);
    }

    #[test]
    fn rx_offsets_nonprintable_bytes_and_zero_echo() {
        let m=SerialManager::default();let state=model();
        {let mut st=state.lock().unwrap();st.rx=vec![0,13,10,255,b'A',b'B',b'C'].into();st.read_max=3;}
        let mut s=mock(&m,"rx",state.clone(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&s);
        let mut bytes=Vec::new();while bytes.len()<7{
            let c=s.receive(WAIT).unwrap();assert_eq!(c.stream,DataStream::Received);assert_eq!(c.offset,bytes.len() as u64);bytes.extend(c.bytes);
        }
        assert_eq!(bytes,[0,13,10,255,b'A',b'B',b'C']);
        assert!(s.snapshot().received_bytes());assert_eq!(s.snapshot().rx_bytes,7);
        until(||s.snapshot().published_rx_bytes==7);assert_eq!(s.snapshot().echo_bytes,0);
        assert!(s.wait_closed(WAIT))
    }

    #[test]
    fn write_timeout_is_not_a_wire_ack_or_disconnect() {
        let m=SerialManager::default();let state=model();state.lock().unwrap().write_timeout=true;
        let mut s=mock(&m,"timeout",state.clone(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&s);
        let r=s.send_hex("aabb",Duration::ZERO,Duration::from_millis(80)).unwrap().wait(WAIT).unwrap();
        assert_eq!(r.status,ReceiptStatus::TimedOut);assert_eq!(r.bytes_written,0);
        assert_eq!(s.snapshot().phase,SessionPhase::PortOpen);
        state.lock().unwrap().write_timeout=false;
        let r=s.send_hex("cc",Duration::ZERO,WAIT).unwrap().wait(WAIT).unwrap();
        assert_eq!(r.bytes_written,1);assert_eq!(r.status,ReceiptStatus::Written);
        assert_eq!(state.lock().unwrap().tx,[0xcc]);assert!(s.wait_closed(WAIT))
    }

    #[test]
    fn paced_send_cancel_reports_actual_partial_count() {
        let m=SerialManager::default();let state=model();
        let mut s=mock(&m,"pace",state.clone(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&s);
        let p=Pacing{byte_delay:Duration::from_millis(100),line_delay:Duration::ZERO};
        let job=s.send_ascii("abcdefgh",p,WAIT).unwrap();
        until(||!state.lock().unwrap().tx.is_empty());
        let cancellation=job.cancellation();cancellation.cancel();let r=job.wait(WAIT).unwrap();
        assert_eq!(r.status,ReceiptStatus::Cancelled);
        assert!(r.bytes_written>=1&&r.bytes_written<8);
        let retained=state.lock().unwrap().tx.clone();
        assert_eq!(retained,b"abcdefgh"[..r.bytes_written]);
        thread::sleep(Duration::from_millis(130));assert_eq!(state.lock().unwrap().tx,retained);
        assert!(s.wait_closed(WAIT))
    }

    #[test]
    fn line_pacing_boundaries_preserve_lf_cr_crlf_bytes(){
        let (tx,_rx)=mpsc::sync_channel(1);
        let now=Instant::now();let pause=Duration::from_millis(20);
        let mut j=SendJob{bytes:b"a\nb\r\nc\r".to_vec(),pacing:Pacing{byte_delay:Duration::ZERO,line_delay:pause},delimiter:LineEnding::CrLf,deadline:now+WAIT,cancel:Arc::new(AtomicBool::new(false)),receipt:tx,written:0,due:now};
        assert_eq!(j.next_slice_len(),2);j.advance(2,now);assert_eq!(j.due,now+pause);
        assert_eq!(j.next_slice_len(),3);j.advance(3,now);assert_eq!(j.due,now+pause);
        assert_eq!(j.next_slice_len(),2);j.advance(2,now);assert_eq!(j.due,now+pause);
        assert_eq!(j.bytes,b"a\nb\r\nc\r");
    }

    #[test]
    fn queue_full_and_disconnect_do_not_wait_for_ack_consumers() {
        let m=SerialManager::default();let state=model();state.lock().unwrap().write_timeout=true;
        let limits=WorkerLimits{command_slots:1,..WorkerLimits::default()};
        let mut s=mock(&m,"queue",state,PortSettings::default(),limits).unwrap();opened(&s);
        let _active=s.send_hex("11",Duration::ZERO,WAIT).unwrap();
        // Either first send is still queued or actively stalled. Retry briefly
        // to deterministically fill exactly the one remaining queue slot.
        let start=Instant::now();let queued=loop {
            match s.send_hex("22",Duration::ZERO,WAIT){
                Ok(j)=>break j,
                Err(e) if e.code==ErrorCode::QueueFull=>{assert!(start.elapsed()<WAIT);thread::sleep(Duration::from_millis(2))},
                Err(e)=>panic!("unexpected error: {:?}",e.code),
            }
        };
        let e=match s.send_hex("33",Duration::ZERO,WAIT){Ok(_)=>panic!("expected full bounded queue"),Err(e)=>e};
        assert_eq!(e.code,ErrorCode::QueueFull);
        s.request_disconnect();assert!(s.wait_closed(WAIT));
        assert_eq!(queued.wait(WAIT).unwrap().status,ReceiptStatus::Cancelled)
    }

    #[test]
    fn output_backpressure_fault_is_explicit_and_counts_gap() {
        let m=SerialManager::default();let state=model();
        let limits=WorkerLimits{event_slots:1,backpressure_timeout:Duration::from_millis(100),..WorkerLimits::default()};
        // Prevent opening-state race from obscuring the fault: feed after open.
        let mut s=mock(&m,"backpressure",state.clone(),PortSettings::default(),limits).unwrap();opened(&s);
        state.lock().unwrap().rx=vec![0x55; MAX_READ_BYTES*4].into();
        until(||s.snapshot().phase==SessionPhase::Failed(ErrorCode::Backpressure));
        let snap=s.snapshot();assert_eq!(snap.published_rx_bytes,MAX_READ_BYTES as u64);
        assert_eq!(snap.undelivered_rx_bytes(),MAX_READ_BYTES as u64);
        assert!(s.wait_closed(WAIT));assert!(state.lock().unwrap().closed)
    }

    #[test]
    fn duplicate_port_rejected_distinct_sessions_independent() {
        let m=SerialManager::default();let a=model();let b=model();
        let mut first=mock(&m,"same",a.clone(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&first);
        let e=match mock(&m,"same",model(),PortSettings::default(),WorkerLimits::default()){Ok(_)=>panic!("duplicate port"),Err(e)=>e};
        assert_eq!(e.code,ErrorCode::BusyOrUnavailable);
        let mut second=mock(&m,"other",b.clone(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&second);
        assert!(first.wait_closed(WAIT));
        let r=second.send_hex("42",Duration::ZERO,WAIT).unwrap().wait(WAIT).unwrap();
        assert_eq!(r.status,ReceiptStatus::Written);assert_eq!(b.lock().unwrap().tx,[0x42]);
        assert!(a.lock().unwrap().tx.is_empty());assert!(a.lock().unwrap().closed);
        let mut replacement=mock(&m,"same",model(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&replacement);
        assert!(replacement.wait_closed(WAIT));assert!(second.wait_closed(WAIT));
    }

    #[test]
    fn opening_cancellation_retains_reservation_until_worker_exit() {
        let m=SerialManager::default();let state=model();let held=state.clone();let barrier=Arc::new(Barrier::new(2));let sync=barrier.clone();
        let started=Arc::new(AtomicBool::new(false));let started_worker=started.clone();
        let mut s=m.spawn(PortKey("opening".into()),PortSettings::default(),WorkerLimits::default(),move |_|{
            started_worker.store(true,Ordering::Release);sync.wait();Ok(Box::new(Mock(held)))
        }).unwrap();
        until(||started.load(Ordering::Acquire));
        s.request_disconnect();assert_eq!(s.snapshot().phase,SessionPhase::Closing);
        let e=match mock(&m,"opening",model(),PortSettings::default(),WorkerLimits::default()){Ok(_)=>panic!("reservation released too early"),Err(e)=>e};
        assert_eq!(e.code,ErrorCode::BusyOrUnavailable);
        assert!(!s.wait_closed(Duration::from_millis(15)));barrier.wait();
        assert!(s.wait_closed(WAIT));assert_eq!(s.snapshot().phase,SessionPhase::Closed);
        assert!(state.lock().unwrap().closed);assert!(state.lock().unwrap().tx.is_empty());
    }

    #[test]
    fn line_signals_explicit_unknown_pins_and_timed_break_cleanup() {
        let m=SerialManager::default();let state=model();
        let settings=PortSettings{flow_control:FlowControl::RtsCts,..PortSettings::default()};
        let mut s=mock(&m,"lines",state.clone(),settings,WorkerLimits::default()).unwrap();opened(&s);
        let no=match s.line_signal(Signal::Dtr(true),OpenConsent::NotAcknowledged){Ok(_)=>panic!("unconsented line command"),Err(e)=>e};assert_eq!(no.code,ErrorCode::SignalConsentRequired);
        let rts=match s.line_signal(Signal::Rts(true),OpenConsent::AcknowledgedLineChangeRisk){Ok(_)=>panic!("RTS flow conflict"),Err(e)=>e};assert_eq!(rts.code,ErrorCode::InvalidSettings);
        assert_eq!(s.line_status().unwrap().wait(WAIT).unwrap(),SignalResult::Status(LineStatus{cts:Some(true),dsr:Some(false),ri:None,cd:None}));
        let break_job=s.line_signal(Signal::BreakPulse(Duration::from_millis(35)),OpenConsent::AcknowledgedLineChangeRisk).unwrap();
        assert_eq!(break_job.wait(WAIT).unwrap(),SignalResult::Applied);
        assert_eq!(state.lock().unwrap().signals,["break-on","break-off"]);
        let break_cancel=s.line_signal(Signal::BreakPulse(Duration::from_secs(1)),OpenConsent::AcknowledgedLineChangeRisk).unwrap();
        until(||state.lock().unwrap().signals.len()>=3);
        s.request_disconnect();assert!(s.wait_closed(WAIT));
        assert_eq!(break_cancel.wait(WAIT).unwrap(),SignalResult::Cancelled);
        assert_eq!(state.lock().unwrap().signals,["break-on","break-off","break-on","break-off"])
    }

    #[test]
    fn fatal_mock_driver_error_does_not_reconnect() {
        let m=SerialManager::default();let state=model();
        let mut s=mock(&m,"failure",state.clone(),PortSettings::default(),WorkerLimits::default()).unwrap();opened(&s);
        state.lock().unwrap().read_fault=true;
        until(||s.snapshot().phase==SessionPhase::Failed(ErrorCode::Disconnected));
        assert!(s.wait_closed(WAIT));assert!(state.lock().unwrap().closed);
        assert_eq!(s.snapshot().phase,SessionPhase::Failed(ErrorCode::Disconnected));
    }

    #[cfg(all(target_os="linux",not(feature="mock-ui")))]
    #[test]
    fn linux_pty_pair_actual_bidirectional_binary_no_hardware() {
        // TTYPort::pair creates a fresh POSIX pseudo-terminal pair. Never opens
        // any enumerated physical port. Does not prove UART baud/parity/flow/pins.
        let(mut master,mut slave)=serialport::TTYPort::pair().expect("POSIX PTY pair unavailable");
        master.set_timeout(Duration::from_millis(500)).unwrap();
        slave.set_timeout(IO_SLICE).unwrap();
        let m=SerialManager::default();
        let mut s=m.spawn(PortKey("test-pty-fixture-only".into()),PortSettings::default(),WorkerLimits::default(),
            move |_|Ok(Box::new(NativeTransport::new(Box::new(slave))))).unwrap();opened(&s);
        master.write_all(b"\x00\xffPTY\r\n").unwrap();
        let mut rx=Vec::new();
        while rx.len()<7 {let c=s.receive(WAIT).unwrap();assert_eq!(c.stream,DataStream::Received);rx.extend(c.bytes)}
        assert_eq!(rx,b"\x00\xffPTY\r\n");let written=s.send_hex("00 FE 11 0D 0A",Duration::ZERO,WAIT).unwrap().wait(WAIT).unwrap();
        assert_eq!(written.bytes_written,5);assert_eq!(written.status,ReceiptStatus::Written);
        let mut wire=[0u8;5];master.read_exact(&mut wire).unwrap();assert_eq!(wire,[0,254,17,13,10]);
        assert!(s.wait_closed(WAIT));
    }
}

#[cfg(feature="mock-ui")]
impl SerialManager {
    /// Synthetic loopback only: the native connect API is not compiled in this build.
    ///
    /// ```compile_fail
    /// let _ = tac_serial_core::SerialManager::connect;
    /// ```
    /// ```compile_fail
    /// let _ = tac_serial_core::list_devices;
    /// ```
    pub fn connect_mock(&self, fixture_id:&str, settings:PortSettings, limits:WorkerLimits)->SerialResult<SerialSession> {
        if !matches!(fixture_id,"loopback-1"|"loopback-2") {
            return Err(SerialError::new(ErrorCode::InvalidDevice,"Select loopback-1 or loopback-2; physical devices are disabled."));
        }
        self.spawn(PortKey(format!("mock-{fixture_id}")),settings,limits,move |_|Ok(Box::new(UiMock{rx:std::collections::VecDeque::new()})))
    }
}
// Separate in-memory bounded loopback: never accesses serialport::new, OS handles,
// physical enumeration, or device paths. Accepted data loops back as synthetic RX.
#[cfg(feature="mock-ui")]
struct UiMock { rx:std::collections::VecDeque<u8> }
#[cfg(feature="mock-ui")]
impl Read for UiMock {
    fn read(&mut self,buf:&mut [u8])->io::Result<usize> {
        let n=buf.len().min(self.rx.len());
        if n==0{return Err(io::Error::from(io::ErrorKind::TimedOut))}
        for b in &mut buf[..n] {*b=self.rx.pop_front().expect("bounded FIFO")}
        Ok(n)
    }
}
#[cfg(feature="mock-ui")]
impl Write for UiMock {
    fn write(&mut self,buf:&[u8])->io::Result<usize> {
        if buf.is_empty(){return Ok(0)}
        let n=buf.len().min(MAX_READ_BYTES).min(MAX_SEND_BYTES.saturating_sub(self.rx.len()));
        if n==0{return Err(io::Error::from(io::ErrorKind::WouldBlock))}
        self.rx.extend(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self)->io::Result<()> {Ok(())}
}
#[cfg(feature="mock-ui")]
impl Transport for UiMock {
    // Synthetic receipt only; callers must label it simulation.
    fn set_dtr(&mut self,_:bool)->SerialResult<()> {Ok(())}
    fn set_rts(&mut self,_:bool)->SerialResult<()> {Ok(())}
    fn set_break(&mut self)->SerialResult<()> {Ok(())}
    fn clear_break(&mut self)->SerialResult<()> {Ok(())}
    fn read_status(&mut self)->LineStatus {LineStatus{cts:None,dsr:None,ri:None,cd:None}}
}
