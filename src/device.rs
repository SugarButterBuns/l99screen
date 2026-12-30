//! Finding and opening the keyboard's serial port.

use std::io::{self, Read, Write};
use std::thread;
use std::time::Duration;

use serialport::{ClearBuffer, ErrorKind, SerialPort, SerialPortType};

use crate::protocol::{Error, REPLY_TIMEOUT, Screen};

/// USB identity of the screen inside the keyboard.
pub const VID: u16 = 0xEEEF;
pub const PID: u16 = 0x268A;
const BAUD: u32 = 115_200;

/// The serial ports of this computer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Ports {
    pub all: Vec<String>,
    /// The one that belongs to the keyboard's screen.
    pub screen: Option<String>,
}

impl Ports {
    pub fn scan() -> Self {
        let mut ports = Self::default();
        for port in serialport::available_ports().unwrap_or_default() {
            if let SerialPortType::UsbPort(usb) = &port.port_type
                && (usb.vid, usb.pid) == (VID, PID)
                && ports.screen.is_none()
            {
                ports.screen = Some(port.port_name.clone());
            }
            ports.all.push(port.port_name);
        }
        ports
    }
}

/// An open serial port that lowers DTR again when it is dropped.
pub struct Port(Box<dyn SerialPort>);

impl Read for Port {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.read(buf)
    }
}

impl Write for Port {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.0.write(buf)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

impl Drop for Port {
    fn drop(&mut self) {
        // Nothing useful to do on failure: the keyboard may just have been unplugged.
        let _ = self.0.write_data_terminal_ready(false);
    }
}

/// Which port to open: the given one, or else the keyboard's.
pub fn resolve(port: Option<&str>) -> Result<String, Error> {
    match port {
        Some(port) => Ok(port.to_owned()),
        None => Ports::scan().screen.ok_or(Error::NotFound),
    }
}

pub fn open(port: &str) -> Result<Screen<Port>, Error> {
    let serial = serialport::new(port, BAUD)
        .timeout(REPLY_TIMEOUT)
        .open()
        .map_err(|e| open_error(port, &e))?;
    let mut port = Port(serial);
    // Best effort: a port that can't do this shows it by not answering.
    let _ = port.0.write_data_terminal_ready(true);
    let _ = port.0.write_request_to_send(true);
    thread::sleep(Duration::from_millis(50));
    let _ = port.0.clear(ClearBuffer::Input);
    Ok(Screen::new(port, REPLY_TIMEOUT))
}

fn open_error(port: &str, error: &serialport::Error) -> Error {
    let port = port.to_owned();
    match error.kind() {
        ErrorKind::Io(io::ErrorKind::PermissionDenied) => Error::PermissionDenied { port },
        // serialport reports a port that is in use as missing. If it is there, it is in use.
        ErrorKind::NoDevice if Ports::scan().all.contains(&port) => Error::Busy { port },
        _ => Error::Open {
            port,
            reason: error.to_string(),
        },
    }
}
