//! Discover USB hubs and control the power on their ports.
//!
//! The same USB permissions as for the uhubctl CLI apply.
//!
//! ```no_run
//! # fn main() -> Result<(), uhubctl::Error> {
//! for hub in uhubctl::list_hubs()? {
//!     println!("{}: {} ({} ports)", hub.location, hub.description, hub.port_count);
//! }
//! # Ok(())
//! # }
//! ```

use std::ffi::{CStr, CString, NulError, c_void};
use std::time::Duration;

use thiserror::Error;
use uhubctl_sys as sys;

/// An accessible hub that supports per-port power switching.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HubInfo {
    /// USB location in uhubctl's format, for example `3-2.4`.
    pub location: String,
    /// Device description. Invalid UTF-8 is replaced with the replacement character.
    pub description: String,
    /// Number of ports reported by the hub. The power functions support ports 1 to 14.
    pub port_count: u8,
    /// Upstream connection, or `None` for a USB root hub.
    pub parent: Option<ParentPort>,
}

/// The port on the immediate upstream hub.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParentPort {
    /// Parent hub location. The parent may be absent from the discovery results.
    pub location: String,
    /// One-based port number on the parent hub.
    pub port: u8,
}

/// The reported power state of a USB hub port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PortPower {
    Off,
    On,
}

/// The power and connection state reported by a USB hub port.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PortStatus {
    pub power: PortPower,
    /// Whether the hub detects a USB connection on the port.
    pub connected: bool,
}

/// Port status with an optional description of the attached device.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PortInfo {
    pub status: PortStatus,
    /// The attached device's description, if the device could be identified.
    pub device_description: Option<String>,
}

/// A hub and its port readings from a shared USB discovery pass.
#[derive(Debug)]
pub struct HubWithPorts {
    pub hub: HubInfo,
    /// Results in port order, starting with port 1.
    pub ports: Vec<Result<PortInfo, Error>>,
}

/// An error returned by discovery or a power operation.
#[derive(Debug, Error)]
pub enum Error {
    /// The location contains an interior NUL byte.
    #[error("invalid hub location: {0}")]
    InvalidLocation(#[from] NulError),
    /// The cycle delay exceeds the maximum accepted by the C API.
    #[error("power cycle delay exceeds i32::MAX milliseconds")]
    DelayOutOfRange,
    /// An error code returned by the C API.
    #[error("uhubctl returned libusb error {0}")]
    Libusb(i32),
    /// The C API returned an unrecognized power state.
    #[error("uhubctl returned an unrecognized power state")]
    UnexpectedPowerState,
}

/// List accessible hubs with per-port power switching.
///
/// USB 2 and USB 3 companions appear under their respective locations.
pub fn list_hubs() -> Result<Vec<HubInfo>, Error> {
    let mut hubs = Vec::new();
    // The C library invokes the callback synchronously and keeps no pointer to the vector.
    let status = unsafe { sys::uhubctl_list_hubs((&raw mut hubs).cast(), Some(collect_hub)) };
    check_status(status)?;
    Ok(hubs)
}

/// List accessible hubs and read all their ports in one USB discovery pass.
pub fn list_hubs_with_ports() -> Result<Vec<HubWithPorts>, Error> {
    let mut hubs = Vec::new();
    // Both callbacks are synchronous and the C library keeps no pointer to the vector.
    let status = unsafe {
        sys::uhubctl_list_hubs_with_ports((&raw mut hubs).cast(), Some(collect_hub_with_ports))
    };
    check_status(status)?;
    Ok(hubs)
}

unsafe extern "C" fn collect_hub(userdata: *mut c_void, hub: *const sys::uhubctl_hub_info) {
    // The vector and the hub record are valid for the duration of the callback.
    unsafe {
        let hubs = &mut *userdata.cast::<Vec<HubInfo>>();
        hubs.push(decode_hub_info(&*hub));
    }
}

unsafe extern "C" fn collect_hub_with_ports(
    userdata: *mut c_void,
    hub: *const sys::uhubctl_hub_info,
    ports: *const sys::uhubctl_port_result,
) {
    // The vector, hub record, and port array are valid for the callback's duration.
    unsafe {
        let hubs = &mut *userdata.cast::<Vec<HubWithPorts>>();
        let hub = decode_hub_info(&*hub);
        let ports = if hub.port_count == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(ports, usize::from(hub.port_count))
                .iter()
                .map(|port| check_status(port.result).and_then(|()| decode_port_info(&port.info)))
                .collect()
        };
        hubs.push(HubWithPorts { hub, ports });
    }
}

unsafe fn decode_hub_info(hub: &sys::uhubctl_hub_info) -> HubInfo {
    // The hub callback supplies NUL-terminated strings. Both port fields fit in a USB byte.
    unsafe {
        HubInfo {
            location: CStr::from_ptr(hub.location).to_string_lossy().into_owned(),
            description: CStr::from_ptr(hub.description)
                .to_string_lossy()
                .into_owned(),
            port_count: hub.port_count as u8,
            parent: (!hub.parent_location.is_null()).then(|| ParentPort {
                location: CStr::from_ptr(hub.parent_location)
                    .to_string_lossy()
                    .into_owned(),
                port: hub.parent_port as u8,
            }),
        }
    }
}

/// Read the power state of a one-based port on the named hub.
pub fn get_port_power(location: &str, port: u8) -> Result<PortPower, Error> {
    let location = CString::new(location)?;
    let mut power = sys::UHUBCTL_PORT_POWER_OFF;
    // The location and output pointer remain valid for the duration of the call.
    let rc = unsafe { sys::uhubctl_get_port_power(location.as_ptr(), port.into(), &mut power) };
    check_status(rc)?;
    decode_port_power(power)
}

/// Read the power and connection state of a one-based port.
pub fn get_port_status(location: &str, port: u8) -> Result<PortStatus, Error> {
    let location = CString::new(location)?;
    let mut status = sys::uhubctl_port_status {
        power: sys::UHUBCTL_PORT_POWER_OFF,
        connected: 0,
    };
    // The location and output pointer remain valid for the duration of the call.
    let rc = unsafe { sys::uhubctl_get_port_status(location.as_ptr(), port.into(), &mut status) };
    check_status(rc)?;
    decode_port_status(status)
}

/// Read a one-based port's status and the attached device's description, if available.
pub fn get_port_info(location: &str, port: u8) -> Result<PortInfo, Error> {
    let location = CString::new(location)?;
    let mut info = sys::uhubctl_port_info {
        status: sys::uhubctl_port_status {
            power: sys::UHUBCTL_PORT_POWER_OFF,
            connected: 0,
        },
        device_description: [0; 512],
    };
    // The location and output pointer remain valid for the duration of the call.
    let rc = unsafe { sys::uhubctl_get_port_info(location.as_ptr(), port.into(), &mut info) };
    check_status(rc)?;
    // The C library writes a valid port record on success.
    unsafe { decode_port_info(&info) }
}

unsafe fn decode_port_info(info: &sys::uhubctl_port_info) -> Result<PortInfo, Error> {
    // A successful C port record contains a NUL-terminated description buffer.
    let description = unsafe { CStr::from_ptr(info.device_description.as_ptr()) };
    Ok(PortInfo {
        status: decode_port_status(info.status)?,
        device_description: (!description.is_empty())
            .then(|| description.to_string_lossy().into_owned()),
    })
}

fn decode_port_status(status: sys::uhubctl_port_status) -> Result<PortStatus, Error> {
    Ok(PortStatus {
        power: decode_port_power(status.power)?,
        connected: status.connected != 0,
    })
}

fn decode_port_power(power: sys::uhubctl_port_power) -> Result<PortPower, Error> {
    match power {
        sys::UHUBCTL_PORT_POWER_OFF => Ok(PortPower::Off),
        sys::UHUBCTL_PORT_POWER_ON => Ok(PortPower::On),
        _ => Err(Error::UnexpectedPowerState),
    }
}

/// Set the power state of a one-based port and its matched USB 2/3 companion.
///
/// Coordinate calls that write to the same physical port, including through either companion.
pub fn set_port_power(location: &str, port: u8, power: PortPower) -> Result<(), Error> {
    let location = CString::new(location)?;
    let power = match power {
        PortPower::Off => sys::UHUBCTL_PORT_POWER_OFF,
        PortPower::On => sys::UHUBCTL_PORT_POWER_ON,
    };
    // The location remains valid for the duration of the call, and power is a C enum value.
    check_status(unsafe { sys::uhubctl_set_port_power(location.as_ptr(), port.into(), power) })
}

/// Turn power off, wait, then turn it back on for a port and its matched USB 2/3 companion.
///
/// The delay rounds up to whole milliseconds. Coordinate concurrent writes to the same
/// physical port.
pub fn cycle_port_power(location: &str, port: u8, delay: Duration) -> Result<(), Error> {
    let location = CString::new(location)?;
    let delay_ms =
        i32::try_from(delay.as_nanos().div_ceil(1_000_000)).map_err(|_| Error::DelayOutOfRange)?;
    // The location remains valid for the duration of the call, and the delay fits a C int.
    check_status(unsafe { sys::uhubctl_cycle_port_power(location.as_ptr(), port.into(), delay_ms) })
}

fn check_status(status: i32) -> Result<(), Error> {
    if status == 0 {
        Ok(())
    } else {
        Err(Error::Libusb(status))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_hub_info_during_callback() {
        let mut hubs = Vec::<HubInfo>::new();
        {
            let location = CString::new("3-2.4").unwrap();
            let description = CString::new(b"VIA \xff".as_slice()).unwrap();
            let parent = CString::new("3-2").unwrap();
            let mut hub = sys::uhubctl_hub_info {
                location: location.as_ptr(),
                description: description.as_ptr(),
                port_count: 4,
                parent_location: parent.as_ptr(),
                parent_port: 4,
            };
            // Both calls receive a live vector and a valid record.
            unsafe { collect_hub((&raw mut hubs).cast(), &hub) };
            hub.parent_location = std::ptr::null();
            hub.parent_port = 0;
            unsafe { collect_hub((&raw mut hubs).cast(), &hub) };
        }
        assert_eq!(hubs[0].location, "3-2.4");
        assert_eq!(hubs[0].description, "VIA \u{fffd}");
        assert_eq!(hubs[0].port_count, 4);
        assert_eq!(
            hubs[0].parent,
            Some(ParentPort {
                location: "3-2".into(),
                port: 4,
            })
        );
        assert_eq!(hubs[1].parent, None);
    }

    #[test]
    fn returns_input_errors_without_opening_usb() {
        assert!(matches!(
            get_port_power("3-2\0.4", 1),
            Err(Error::InvalidLocation(_))
        ));
        let too_long = Duration::from_millis(i32::MAX as u64) + Duration::from_nanos(1);
        assert!(matches!(
            cycle_port_power("3-2", 1, too_long),
            Err(Error::DelayOutOfRange)
        ));
        assert!(matches!(
            set_port_power("3-2", 0, PortPower::Off),
            Err(Error::Libusb(-2))
        ));
        assert!(matches!(
            cycle_port_power("3-2", 0, Duration::ZERO),
            Err(Error::Libusb(-2))
        ));
    }
}
