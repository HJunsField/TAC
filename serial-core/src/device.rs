use std::{collections::HashSet,fmt};
use serialport::{self, SerialPortInfo, SerialPortType};
use crate::{ErrorCode, SerialError, SerialResult};
use crate::error::driver_open_error;

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum DeviceKind { Usb, Bluetooth, Pci, Unknown }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum IdentityStrength { UsbSerialReported, ModelOnly, Unknown }
#[derive(Clone, Eq, PartialEq)]
enum Identity {
    Usb { vid:u16, pid:u16, serial: Option<String> },
    Bluetooth, Pci, Unknown,
}

/// Do not expose USB serial number or other private device details through Debug.
/// Descriptions are display-only and bounded, never used as an identity.
#[derive(Clone)]
pub struct DeviceInfo {
    pub port_name: String,
    pub description: String,
    pub kind: DeviceKind,
    pub identity_strength: IdentityStrength,
    identity: Identity,
}
impl fmt::Debug for DeviceInfo {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {
        f.debug_struct("DeviceInfo").field("kind",&self.kind)
            .field("identity_strength",&self.identity_strength).finish_non_exhaustive()
    }
}
fn label(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(120).collect()
}
impl DeviceInfo {
    fn from_os(info: SerialPortInfo) -> Self {
        let (kind,desc,identity,strength)= match info.port_type {
            SerialPortType::UsbPort(u) => {
                let parts=[u.manufacturer.as_deref().unwrap_or(""),u.product.as_deref().unwrap_or("")];
                let mut desc=label(&parts.join(" ").trim());
                if desc.is_empty() { desc="USB serial".into(); }
                let serial=u.serial_number.filter(|s| !s.is_empty());
                let strength=if serial.is_some(){IdentityStrength::UsbSerialReported}else{IdentityStrength::ModelOnly};
                (DeviceKind::Usb,desc,Identity::Usb{vid:u.vid,pid:u.pid,serial},strength)
            }
            SerialPortType::BluetoothPort => (DeviceKind::Bluetooth,"Bluetooth serial".into(),Identity::Bluetooth,IdentityStrength::Unknown),
            SerialPortType::PciPort => (DeviceKind::Pci,"PCI serial".into(),Identity::Pci,IdentityStrength::Unknown),
            _ => (DeviceKind::Unknown,"Serial port (unverified)".into(),Identity::Unknown,IdentityStrength::Unknown),
        };
        Self { port_name:info.port_name,description:desc,kind,identity_strength:strength,identity }
    }
}

/// Read-only native enumeration. No probe/open for each listed device.
#[cfg(not(feature="mock-ui"))]
pub fn list_devices()->SerialResult<Vec<DeviceInfo>> {
    let entries=serialport::available_ports().map_err(driver_open_error)?;
    if entries.len()>1024 {
        return Err(SerialError::new(ErrorCode::TooLarge,"Unexpectedly large system port list; refusing an unbounded device snapshot."));
    }
    let mut devices:Vec<_>=entries.into_iter().map(DeviceInfo::from_os).collect();
    devices.sort_by(|a,b|a.port_name.cmp(&b.port_name));
    Ok(devices)
}

#[derive(Clone,Eq,Hash,PartialEq)]
pub(crate) struct PortKey(pub(crate) String);

/// Normalize Windows COM aliases without opening any device.
pub(crate) fn windows_port_name(name:&str)->SerialResult<String> {
    let up=name.to_ascii_uppercase();
    let raw=up.strip_prefix(r"\\.\").unwrap_or(&up);
    let tail=raw.strip_prefix("COM").ok_or_else(||SerialError::new(ErrorCode::InvalidDevice,"Expected an explicit Windows COM port."))?;
    if tail.is_empty()||!tail.bytes().all(|b|b.is_ascii_digit()) {
        return Err(SerialError::new(ErrorCode::InvalidDevice,"Expected an explicit Windows COM port."));
    }
    let id=tail.parse::<u16>().map_err(|_|SerialError::new(ErrorCode::InvalidDevice,"Windows COM port number out of range."))?;
    if id==0 { return Err(SerialError::new(ErrorCode::InvalidDevice,"Windows COM port number must be positive."));}
    Ok(format!("COM{id}"))
}
#[cfg(windows)]
fn canonical(name:&str)->SerialResult<(PortKey,String)> {
    let p=windows_port_name(name)?;
    Ok((PortKey(p.clone()),p))
}
#[cfg(unix)]
fn canonical(name:&str)->SerialResult<(PortKey,String)> {
    use std::{path::Path,os::unix::fs::FileTypeExt};
    let raw=Path::new(name);
    if !raw.is_absolute()||!raw.starts_with("/dev") {
        return Err(SerialError::new(ErrorCode::InvalidDevice,"Expected an explicit path under /dev."));
    }
    let p=raw.canonicalize().map_err(|_|SerialError::new(ErrorCode::BusyOrUnavailable,"Serial path is unavailable."))?;
    let metadata=p.metadata().map_err(|_|SerialError::new(ErrorCode::BusyOrUnavailable,"Serial path is unavailable."))?;
    if !p.starts_with("/dev")||!metadata.file_type().is_char_device(){
        return Err(SerialError::new(ErrorCode::InvalidDevice,"Not a serial character device under /dev."));
    }
    let n=p.file_name().and_then(|n|n.to_str()).ok_or_else(||SerialError::new(ErrorCode::InvalidDevice,"Serial device name is not valid text."))?;
    // Exclude controlling terminals, virtual text consoles and pseudo terminals
    // from production manual selection. PTY fixtures enter only via test code.
    let serial_tty=n.strip_prefix("tty").is_some_and(|s|!s.is_empty()&&!s.bytes().all(|b|b.is_ascii_digit())&&s!="printk");
    if !serial_tty&&!n.starts_with("cu.")&&!n.starts_with("rfcomm"){
        return Err(SerialError::new(ErrorCode::InvalidDevice,"Path is not an allowed serial port name."));
    }
    let open_name=p.to_str().ok_or_else(||SerialError::new(ErrorCode::InvalidDevice,"Serial device path is not valid text."))?.to_owned();
    #[cfg(target_os="macos")]
    let key=if let Some(s)=n.strip_prefix("cu.").or_else(||n.strip_prefix("tty.")) {format!("mac-pair:{s}")}else{open_name.clone()};
    #[cfg(not(target_os="macos"))]
    let key=open_name.clone();
    Ok((PortKey(key),open_name))
}
#[cfg(not(any(unix,windows)))]
fn canonical(_name:&str)->SerialResult<(PortKey,String)> {
    Err(SerialError::new(ErrorCode::UnsupportedCapability,"This OS has no verified serial adapter."))
}

#[derive(Clone)]
pub struct DeviceSelection {
    reported_name:String,
    key:PortKey,
    open_name:String,
    enumerated_identity:Option<Identity>,
}
impl fmt::Debug for DeviceSelection {
    fn fmt(&self,f:&mut fmt::Formatter<'_>)->fmt::Result {f.debug_struct("DeviceSelection").finish_non_exhaustive()}
}
impl DeviceSelection {
    /// Select a specific row from the current device list, never a remembered
    /// default. Re-enumeration before open rejects changed snapshots.
    pub fn from_device(info:&DeviceInfo)->SerialResult<Self> {
        let(key,open_name)=canonical(&info.port_name)?;
        Ok(Self {reported_name:info.port_name.clone(),key,open_name,enumerated_identity:Some(info.identity.clone())})
    }
    /// Manual selection remains explicit and not identity-verified.
    /// Caller must display this distinction and obtain a fresh open consent.
    pub fn manual(name:&str)->SerialResult<Self> {
        let(key,open_name)=canonical(name)?;
        Ok(Self{reported_name:name.to_owned(),key,open_name,enumerated_identity:None})
    }
    pub fn port_name(&self)->&str { &self.reported_name }
    pub fn is_enumerated(&self)->bool { self.enumerated_identity.is_some() }
    pub(crate) fn key(&self)->PortKey { self.key.clone() }
#[cfg(not(feature="mock-ui"))]
    pub(crate) fn revalidate(&self)->SerialResult<&str> {
        let(key,current)=canonical(&self.reported_name)?;
        if key!=self.key||current!=self.open_name {
            return Err(SerialError::new(ErrorCode::DeviceChanged,"Selected serial path changed; select the device again."));
        }
        if let Some(expected)=&self.enumerated_identity {
            let entries=list_devices()?;
            // Exact alias+identity match only. Re-enumeration failure/missing row
            // means explicit re-selection, never fallback to another same-model port.
            let matched=entries.iter().any(|entry|{
                let same=entry.port_name==self.reported_name
                    || cfg!(windows)&&windows_port_name(&entry.port_name).ok()==windows_port_name(&self.reported_name).ok();
                same && &entry.identity==expected
            });
            if !matched {
                return Err(SerialError::new(ErrorCode::DeviceChanged,"Selected device identity or port listing changed."));
            }
        }
        Ok(&self.open_name)
    }
}

#[derive(Default,Clone)]
pub(crate) struct Registry(pub(crate) std::sync::Arc<std::sync::Mutex<HashSet<PortKey>>>);
pub(crate) struct Reservation { key:PortKey, registry:Registry }
impl Registry {
    pub(crate) fn reserve(&self,key:PortKey)->SerialResult<Reservation> {
        let mut used=self.0.lock().unwrap_or_else(|e|e.into_inner());
        if !used.insert(key.clone()){
            return Err(SerialError::new(ErrorCode::BusyOrUnavailable,"This port is already open or opening in this TAC process."));
        }
        Ok(Reservation{key,registry:self.clone()})
    }
}
impl Drop for Reservation {
    fn drop(&mut self){
        self.registry.0.lock().unwrap_or_else(|e|e.into_inner()).remove(&self.key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn windows_aliases_and_rejection() {
        assert_eq!(windows_port_name("com001").unwrap(),"COM1");
        assert_eq!(windows_port_name(r"\\.\COM42").unwrap(),"COM42");
        for x in ["COM0","COM","COM-1","COMX","COM65536","fooCOM1",r"\\server\COM1"] {
            assert!(windows_port_name(x).is_err(),"{x}");
        }
    }
    #[test] fn reservation_released_only_on_drop() {
        let registry=Registry::default();let k=PortKey("fixture".into());
        let a=registry.reserve(k.clone()).unwrap(); assert!(registry.reserve(k.clone()).is_err());
        drop(a);assert!(registry.reserve(k).is_ok());
    }
    #[cfg(unix)]
    #[test] fn reject_regular_or_unsafe_paths_without_open() {
        for path in ["/tmp/file","/dev/null","/dev/tty","/dev/ptmx","relative"]
        {assert!(canonical(path).is_err(),"{path}")}
    }
}
