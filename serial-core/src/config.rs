use std::time::Duration;
use serialport::{self, SerialPort};
use crate::{LineEnding, ErrorCode, SerialError, SerialResult};
use crate::error::{driver_open_error, driver_control_error};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DataBits { Five, Six, Seven, Eight }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Parity { None, Odd, Even, Mark, Space }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum StopBits { One, OnePointFive, Two }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FlowControl { None, RtsCts, XonXoff, DsrDtr }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DtrOnOpen { Preserve, Assert, Deassert }
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RtsOnOpen { Preserve, Assert, Deassert }

/// Opening a physical serial device can affect DTR/RTS and reset some hardware,
/// even with Preserve because kernel/driver behavior differs.
/// This value must originate in an explicit UI action; no automatic reopen.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OpenConsent { NotAcknowledged, AcknowledgedLineChangeRisk }

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PortSettings {
    pub baud_rate: u32,
    pub data_bits: DataBits,
    pub parity: Parity,
    pub stop_bits: StopBits,
    pub flow_control: FlowControl,
    pub local_echo: bool,
    pub line_ending: LineEnding,
    pub dtr_on_open: DtrOnOpen,
    pub rts_on_open: RtsOnOpen,
}

impl Default for PortSettings {
    fn default() -> Self {
        Self {
            baud_rate: 9600, data_bits: DataBits::Eight, parity: Parity::None,
            stop_bits: StopBits::One, flow_control: FlowControl::None,
            local_echo: false, line_ending: LineEnding::None,
            dtr_on_open: DtrOnOpen::Preserve, rts_on_open: RtsOnOpen::Preserve,
        }
    }
}

#[derive(Clone, Copy)]
struct ExactConfig {
    data: serialport::DataBits,
    parity: serialport::Parity,
    stop: serialport::StopBits,
    flow: serialport::FlowControl,
}
impl PortSettings {
    fn exact(&self) -> SerialResult<ExactConfig> {
        use ErrorCode::*;
        if self.baud_rate == 0 {
            return Err(SerialError::new(InvalidSettings, "Baud rate must be positive for a physical serial port."));
        }
        let data = match self.data_bits {
            DataBits::Five => serialport::DataBits::Five, DataBits::Six => serialport::DataBits::Six,
            DataBits::Seven => serialport::DataBits::Seven, DataBits::Eight => serialport::DataBits::Eight,
        };
        let parity = match self.parity {
            Parity::None => serialport::Parity::None, Parity::Odd => serialport::Parity::Odd,
            Parity::Even => serialport::Parity::Even,
            Parity::Mark | Parity::Space => return Err(SerialError::new(
                UnsupportedCapability, "Mark/Space requires a separately verified OS/driver adapter; not silently coerced.")),
        };
        let stop = match self.stop_bits {
            StopBits::One => serialport::StopBits::One, StopBits::Two => serialport::StopBits::Two,
            StopBits::OnePointFive => return Err(SerialError::new(
                UnsupportedCapability, "1.5 stop bits requires a separately verified OS/driver adapter; not silently coerced.")),
        };
        let flow = match self.flow_control {
            FlowControl::None => serialport::FlowControl::None,
            FlowControl::RtsCts => serialport::FlowControl::Hardware,
            FlowControl::XonXoff => serialport::FlowControl::Software,
            FlowControl::DsrDtr => return Err(SerialError::new(
                UnsupportedCapability, "DSR/DTR flow control is a separately approved capability; not enabled.")),
        };
        if self.flow_control == FlowControl::RtsCts && self.rts_on_open != RtsOnOpen::Preserve {
            return Err(SerialError::new(InvalidSettings, "Manual RTS conflicts with RTS/CTS flow control."));
        }
        Ok(ExactConfig { data, parity, stop, flow })
    }
    /// Portable validation is not a guarantee the physical driver/device supports
    /// a particular speed or framing. Exact driver values are checked after open.
    pub fn validate(&self) -> SerialResult<()> { self.exact().map(|_| ()) }

    #[cfg(not(feature="mock-ui"))]
    pub(crate) fn open_exact(&self, name: &str, timeout: Duration, consent: OpenConsent) -> SerialResult<Box<dyn SerialPort>> {
        if consent != OpenConsent::AcknowledgedLineChangeRisk {
            return Err(SerialError::new(ErrorCode::OpeningConsentRequired, "Explicit serial open consent is required because line signals may change."));
        }
        let e = self.exact()?;
        let builder = serialport::new(name, self.baud_rate)
            .data_bits(e.data).parity(e.parity).stop_bits(e.stop)
            .flow_control(e.flow).timeout(timeout);
        // Driver-level open behavior is not an atomic signal guarantee.
        // Start with preserve; explicit requests are applied only after
        // exact configuration and post-open device revalidation.
        let builder = builder.preserve_dtr_on_open();
        #[cfg(unix)]
        let builder = builder.exclusive(true);
        let port = builder.open().map_err(driver_open_error)?;
        // No fallback to similar settings. Readback errors/mismatches close the
        // port via RAII. Physical line timing is still NOT_TESTED at this stage.
        let same = port.baud_rate().map_err(driver_open_error)? == self.baud_rate
            && port.data_bits().map_err(driver_open_error)? == e.data
            && port.parity().map_err(driver_open_error)? == e.parity
            && port.stop_bits().map_err(driver_open_error)? == e.stop
            && port.flow_control().map_err(driver_open_error)? == e.flow;
        if !same {
            return Err(SerialError::new(ErrorCode::InvalidSettings, "Driver readback differs from the requested exact settings; port closed."));
        }
        Ok(port)
    }
    #[cfg(not(feature="mock-ui"))]
    pub(crate) fn apply_initial_signals(&self,port:&mut dyn SerialPort,cancelled:impl Fn()->bool)->SerialResult<()> {
        let stop=||SerialError::new(ErrorCode::Cancelled,"Serial open cancelled before further explicit signal commands.");
        if cancelled(){return Err(stop());}
        match self.dtr_on_open {
            DtrOnOpen::Preserve=>{},
            DtrOnOpen::Assert=>port.write_data_terminal_ready(true).map_err(driver_control_error)?,
            DtrOnOpen::Deassert=>port.write_data_terminal_ready(false).map_err(driver_control_error)?,
        }
        if cancelled(){return Err(stop());}
        match self.rts_on_open {
            RtsOnOpen::Preserve => {},
            RtsOnOpen::Assert => port.write_request_to_send(true).map_err(driver_control_error)?,
            RtsOnOpen::Deassert => port.write_request_to_send(false).map_err(driver_control_error)?,
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test] fn portable_and_gated_options() {
        let mut x = PortSettings::default(); assert!(x.validate().is_ok());
        x.baud_rate = 123456; assert!(x.validate().is_ok()); // driver validation is separate
        x.baud_rate = 0; assert_eq!(x.validate().unwrap_err().code, ErrorCode::InvalidSettings);
        x.baud_rate = 115200; x.parity = Parity::Mark; assert_eq!(x.validate().unwrap_err().code, ErrorCode::UnsupportedCapability);
        x.parity = Parity::Space; assert!(x.validate().is_err()); x.parity = Parity::Even;
        x.stop_bits = StopBits::OnePointFive; assert_eq!(x.validate().unwrap_err().code, ErrorCode::UnsupportedCapability);
        x.stop_bits = StopBits::Two; x.flow_control = FlowControl::DsrDtr; assert!(x.validate().is_err());
        x.flow_control = FlowControl::RtsCts; x.rts_on_open = RtsOnOpen::Assert; assert!(x.validate().is_err());
        x.rts_on_open = RtsOnOpen::Preserve; assert!(x.validate().is_ok());
    }
}
