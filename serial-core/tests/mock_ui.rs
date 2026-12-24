#![cfg(feature="mock-ui")]
use tac_serial_core::*;
use std::{thread,time::{Duration,Instant}};
const WAIT:Duration=Duration::from_secs(3);
fn open(s:&SerialSession){
    let start=Instant::now();
    while s.snapshot().phase==SessionPhase::Opening {
        assert!(start.elapsed()<WAIT,"open timed out");
        thread::sleep(Duration::from_millis(2));
    }
    assert_eq!(s.snapshot().phase,SessionPhase::PortOpen);
}
fn rx(s:&SerialSession,expected:&[u8],expect_echo:bool){
    let mut received=Vec::new();let mut echo=Vec::new();
    while received.len()<expected.len() || (expect_echo && echo.len()<expected.len()){
        let c=s.receive(WAIT).expect("synthetic event");
        match c.stream {
            DataStream::Received=>{received.extend(c.bytes);}
            DataStream::LocalEcho=>{assert!(expect_echo,"unexpected local echo");echo.extend(c.bytes);}
        }
    }
    assert_eq!(received,expected);
    if expect_echo{assert_eq!(echo,expected)}else{assert!(echo.is_empty())}
}
#[test]
fn public_mock_ascii_hex_echo_and_unknown_line_status(){
    let manager=SerialManager::default();
    let settings=PortSettings{line_ending:LineEnding::CrLf,local_echo:true,..Default::default()};
    let mut s=manager.connect_mock("loopback-1",settings,WorkerLimits::default()).unwrap();open(&s);
    let r=s.send_ascii("abc",Pacing::default(),WAIT).unwrap().wait(WAIT).unwrap();
    assert_eq!(r.status,ReceiptStatus::Written);assert_eq!(r.bytes_written,5);rx(&s,b"abc\r\n",true);
    let r=s.send_hex("00 FF 0D 0A",Duration::ZERO,WAIT).unwrap().wait(WAIT).unwrap();
    assert_eq!(r.bytes_written,4);rx(&s,&[0,255,13,10],true);
    assert!(s.send_hex("F",Duration::ZERO,WAIT).is_err());
    assert!(s.send_ascii("é",Pacing::default(),WAIT).is_err());
    let status=s.line_status().unwrap().wait(WAIT).unwrap();
    assert_eq!(status,SignalResult::Status(LineStatus{cts:None,dsr:None,ri:None,cd:None}));
    assert!(s.wait_closed(WAIT));
    assert_eq!(s.snapshot().phase,SessionPhase::Closed);
}
#[test]
fn public_mock_fixture_allowlist_duplicate_and_independent_disconnect(){
    let m=SerialManager::default();let c=PortSettings::default();let l=WorkerLimits::default();
    assert!(m.connect_mock("COM3",c,l).is_err());
    assert!(m.connect_mock("/dev/ttyUSB0",c,l).is_err());
    assert!(m.connect_mock("loopback-3",c,l).is_err());
    assert!(m.connect_mock("loopback-1",PortSettings{parity:Parity::Mark,..c},l).is_err());
    assert!(m.connect_mock("loopback-1",PortSettings{stop_bits:StopBits::OnePointFive,..c},l).is_err());
    let mut a=m.connect_mock("loopback-1",c,l).unwrap();open(&a);
    assert!(m.connect_mock("loopback-1",c,l).is_err());
    let mut b=m.connect_mock("loopback-2",c,l).unwrap();open(&b);
    a.send_ascii("one",Pacing::default(),WAIT).unwrap().wait(WAIT).unwrap();rx(&a,b"one",false);
    b.send_hex("AA BB",Duration::ZERO,WAIT).unwrap().wait(WAIT).unwrap();rx(&b,&[170,187],false);
    assert!(a.wait_closed(WAIT));assert_eq!(b.snapshot().phase,SessionPhase::PortOpen);
    let mut again=m.connect_mock("loopback-1",c,l).unwrap();open(&again);assert!(again.wait_closed(WAIT));
    assert!(b.wait_closed(WAIT));
}
