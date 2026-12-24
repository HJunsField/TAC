// Generated, local test files only. Existing writer and core redaction exercised.
use crate::logging::RedactingLog;
use zeroize::Zeroizing;
#[test]
fn observer_equals_real_redacted_log_and_excludes_paused_bytes(){
    let path=std::env::temp_dir().join(format!("tac-log-tail-fixture-{}.log",uuid::Uuid::new_v4()));
    let mut log=RedactingLog::create(&path,Zeroizing::new(b"dummy-known-secret".to_vec())).unwrap();
    let tail=log.recording_tail();
    log.output(b"before dummy-known-").unwrap();log.output(b"secret\n").unwrap();
    log.set_paused(true).unwrap();
    let before=tail.snapshot().unwrap().bytes.clone();
    log.output(b"PAUSED-FIXTURE-BYTES").unwrap();
    assert_eq!(tail.snapshot().unwrap().bytes,before);
    log.set_paused(false).unwrap();log.output(b"after\n dummy-known-").unwrap();
    log.finish().unwrap();
    let file=std::fs::read(&path).unwrap();let observed=tail.snapshot().unwrap();
    assert_eq!(observed.bytes,file);assert!(!file.windows(b"dummy-known-secret".len()).any(|w|w==b"dummy-known-secret"));
    assert!(!file.windows(b"PAUSED-FIXTURE-BYTES".len()).any(|w|w==b"PAUSED-FIXTURE-BYTES"));
    assert!(file.windows(b"[REDACTED]".len()).any(|w|w==b"[REDACTED]"));
    assert!(file.windows(b"[REDACTED_PARTIAL]".len()).any(|w|w==b"[REDACTED_PARTIAL]"));
    tail.discard();assert!(tail.snapshot().is_none());assert_eq!(std::fs::read(&path).unwrap(),file);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn observer_no_secret_large_suffix_matches_generated_file(){
    let path=std::env::temp_dir().join(format!("tac-log-tail-fixture-{}.log",uuid::Uuid::new_v4()));
    let mut log=RedactingLog::create(&path,Zeroizing::new(vec![])).unwrap();
    let tail=log.recording_tail();
    log.output(b"first\n").unwrap();
    let huge=b"bounded text\r\n".repeat(6000);
    log.output(&huge).unwrap();log.output(b"last\n").unwrap();log.finish().unwrap();
    let file=std::fs::read(&path).unwrap();let observed=tail.snapshot().unwrap();
    assert!(observed.truncated);assert_eq!(observed.total_bytes,file.len() as u64);
    assert_eq!(observed.bytes,&file[file.len()-64*1024..]);
    tail.discard();assert!(tail.snapshot().is_none());assert_eq!(std::fs::read(&path).unwrap(),file);
    std::fs::remove_file(path).unwrap();
}