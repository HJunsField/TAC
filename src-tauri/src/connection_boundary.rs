use std::net::IpAddr;
use tac_ssh_core::Endpoint;

#[cfg(all(feature="fixture-test",feature="ordinary-probe"))]
compile_error!("fixture-test and ordinary-probe are mutually exclusive");
#[cfg(all(any(feature="fixture-test",feature="ordinary-probe"),not(debug_assertions)))]
compile_error!("test modes cannot be built into a release application");

pub const FIXTURE_BUILD:bool=cfg!(all(feature="fixture-test",debug_assertions));
pub const ORDINARY_PROBE_BUILD:bool=cfg!(all(feature="ordinary-probe",debug_assertions));
pub fn valid_port_env(name:&str)->Option<u16>{std::env::var(name).ok()?.parse::<u16>().ok().filter(|p|*p>0)}
pub fn fixture_port(name:&str)->Option<u16>{if !FIXTURE_BUILD{return None}valid_port_env(name)}
pub fn fixture_active()->bool{fixture_port("TAC_G03_SELFTEST_PORT").is_some()}
pub fn ordinary_probe_port_value()->Option<u16>{if !ORDINARY_PROBE_BUILD{return None}valid_port_env("TAC_G03_ORDINARY_PROBE_PORT")}
pub fn validated_endpoint(host:&str,port:u16,username:&str)->Result<Endpoint,String>{
    if username.is_empty()||username.len()>256||username.trim()!=username||
        username.chars().any(|c|c.is_control()||matches!(c,'\u{061c}'|'\u{200e}'|'\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}')){
        return Err("invalid SSH username".into())
    }
    Endpoint::new(host.trim(),port).map_err(|e|e.to_string())
}
pub fn profile_endpoint(host:&str,port:u16,username:&str)->Result<Endpoint,String>{
    let ep=validated_endpoint(host,port,username)?;
    if FIXTURE_BUILD&&(!ep.host().parse::<IpAddr>().is_ok_and(|ip|ip.is_loopback())||username!="fixture-user"){
        return Err("fixture profiles accept synthetic loopback identity only".into())
    }
    Ok(ep)
}
pub fn connection_endpoint(host:&str,port:u16,username:&str,confirmed:bool)->Result<Endpoint,String>{
    if !confirmed{return Err("explicit connection confirmation required".into())}
    let ep=validated_endpoint(host,port,username)?;
    if FIXTURE_BUILD&&(!ep.host().parse::<IpAddr>().is_ok_and(|ip|ip.is_loopback())||username!="fixture-user"||
        ![fixture_port("TAC_G03_SELFTEST_PORT"),fixture_port("TAC_G03_SELFTEST_SECOND_PORT")].contains(&Some(port))){
        return Err("fixture build accepts only declared synthetic loopback endpoints".into())
    }
    if ORDINARY_PROBE_BUILD&&(!ep.host().parse::<IpAddr>().is_ok_and(|ip|ip.is_loopback())||
        ordinary_probe_port_value()!=Some(port)||username!="fixture-user"){
        return Err("ordinary probe permits protocol connection only to declared synthetic loopback".into())
    }
    Ok(ep)
}
#[cfg(test)]
mod tests{
    use super::*;
    #[test]fn validation_normalizes_and_rejects_without_network(){
        for (host,expected) in [("Example.TEST.","example.test"),("192.0.2.1","192.0.2.1"),("[2001:db8::1]","2001:db8::1"),("::1","::1")]{
            assert_eq!(validated_endpoint(host,2222,"domain\\user").unwrap().host(),expected);
        }
        for host in ["","http://example.test","../bad","bad host","-bad.test","host:22","[127.0.0.1]"]{assert!(validated_endpoint(host,22,"u").is_err())}
        for u in [""," name","bad\nuser","bad\u{202e}user"]{assert!(validated_endpoint("example.test",22,u).is_err())}
        assert!(validated_endpoint("example.test",0,"u").is_err());
        assert!(connection_endpoint("example.test",22,"u",false).is_err());
        if !FIXTURE_BUILD&&!ORDINARY_PROBE_BUILD{assert_eq!(connection_endpoint("example.test",22,"u",true).unwrap().host(),"example.test")}
    }
    #[test]fn compile_gate_bypasses_runtime_env_in_default(){
        if !FIXTURE_BUILD{assert_eq!(fixture_port("TAC_G03_SELFTEST_PORT"),None)}
        if !ORDINARY_PROBE_BUILD{assert_eq!(ordinary_probe_port_value(),None)}
    }
}