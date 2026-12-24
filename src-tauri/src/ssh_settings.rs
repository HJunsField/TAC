use serde::{Deserialize,Serialize};
use std::time::Duration;
use tac_ssh_core::{AlgorithmPolicy,Endpoint,SessionConfig,SessionKey,TrustChallenge};

/// Closed non-secret profile configuration. No arbitrary algorithm names,
/// credentials, environment inheritance or proxy/external endpoint settings.
#[derive(Clone,Debug,PartialEq,Eq,Serialize,Deserialize)]
#[serde(rename_all="camelCase",deny_unknown_fields)]
pub struct SshSettings{
    pub term:String,
    pub connect_timeout_seconds:u16,
    pub keepalive_seconds:u16,
    pub idle_timeout_seconds:u16,
    pub algorithm_policy:String,
}
impl Default for SshSettings{
    fn default()->Self{Self{term:"xterm-256color".into(),connect_timeout_seconds:15,keepalive_seconds:20,idle_timeout_seconds:0,algorithm_policy:"modern".into()}}
}
impl SshSettings{
    pub fn validate(&self)->Result<(),String>{
        if !matches!(self.term.as_str(),"xterm-256color"|"xterm"|"vt100"|"vt220"|"linux")
            || !(3..=120).contains(&self.connect_timeout_seconds)
            || !(self.keepalive_seconds==0||(5..=300).contains(&self.keepalive_seconds))
            || !(self.idle_timeout_seconds==0||(10..=3600).contains(&self.idle_timeout_seconds))
        {return Err("invalid SSH connection settings".into())}
        self.policy().map(|_|())
    }
    pub fn policy(&self)->Result<AlgorithmPolicy,String>{match self.algorithm_policy.as_str(){
        "modern"=>Ok(AlgorithmPolicy::Modern),
        "curve25519-ed25519-aead"=>Ok(AlgorithmPolicy::Curve25519Ed25519Aead),
        "curve25519-ed25519-ctr-sha2"=>Ok(AlgorithmPolicy::Curve25519Ed25519CtrSha2),
        _=>Err("invalid SSH algorithm policy".into())
    }}
    pub fn config(&self,endpoint:Endpoint,username:String,trust_once:Option<TrustChallenge>)->SessionConfig{
        let dur=|seconds:u16| (seconds>0).then(||Duration::from_secs(seconds.into()));
        SessionConfig{key:SessionKey{endpoint,username},term:self.term.clone(),cols:80,rows:24,
            connect_timeout:Duration::from_secs(self.connect_timeout_seconds.into()),keepalive:dur(self.keepalive_seconds),
            inactivity_timeout:dur(self.idle_timeout_seconds),environment:vec![],trust_once,proxy:None}
    }
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn strict_bounds_and_no_legacy(){
        let default=SshSettings::default();assert!(default.validate().is_ok());
        for bad in [SshSettings{term:"evil".into(),..default.clone()},SshSettings{connect_timeout_seconds:0,..default.clone()},
            SshSettings{keepalive_seconds:1,..default.clone()},SshSettings{idle_timeout_seconds:1,..default.clone()},
            SshSettings{algorithm_policy:"ssh-rsa".into(),..default.clone()}]{assert!(bad.validate().is_err());}
        let valid=SshSettings{term:"vt100".into(),keepalive_seconds:0,idle_timeout_seconds:30,
            algorithm_policy:"curve25519-ed25519-ctr-sha2".into(),..default};
        assert_eq!(valid.policy().unwrap(),AlgorithmPolicy::Curve25519Ed25519CtrSha2);
        let cfg=valid.config(Endpoint::new("127.0.0.1",2222).unwrap(),"fixture-user".into(),None);
        assert!(cfg.validate().is_ok());assert_eq!(cfg.term,"vt100");assert_eq!(cfg.keepalive,None);
        assert_eq!(cfg.inactivity_timeout,Some(Duration::from_secs(30)));
    }
}