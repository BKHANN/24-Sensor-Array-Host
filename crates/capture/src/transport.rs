use serialport::{ClearBuffer, DataBits, FlowControl, Parity, SerialPort, StopBits};
use std::{
    io::{self, Read, Write},
    time::Duration,
};

/// Serial port enumeration and opening. Both run on the worker thread.
pub trait Transport: Send + 'static {
    fn ports(&mut self) -> io::Result<Vec<String>>;
    fn open(&mut self, port: &str, baud: u32) -> io::Result<Box<dyn Connection>>;
}

/// A single connection, exclusively owned by the worker. Implementations
/// should bound their I/O waits. A read returning zero signals disconnection,
/// while a timeout is reported as io::ErrorKind::TimedOut.
pub trait Connection: Send {
    fn clear_input(&mut self) -> io::Result<()>;
    fn write_all(&mut self, data: &[u8]) -> io::Result<()>;
    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize>;
}

// Transport::open returns a boxed connection; run the identical reader for
// those connections and concrete simulated ports.
impl<C: Connection + ?Sized> Connection for Box<C> {
    fn clear_input(&mut self) -> io::Result<()> {
        (**self).clear_input()
    }
    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        (**self).write_all(data)
    }
    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        (**self).read(buffer, timeout)
    }
}

pub struct Serial;
struct Port(Box<dyn SerialPort>);

const WRITE_TIMEOUT: Duration = Duration::from_millis(100);

impl Transport for Serial {
    fn ports(&mut self) -> io::Result<Vec<String>> {
        Ok(serialport::available_ports()?
            .into_iter()
            .map(|p| p.port_name)
            .collect())
    }

    fn open(&mut self, port: &str, baud: u32) -> io::Result<Box<dyn Connection>> {
        // macOS PTYs have no line speed and reject IOSSIOSPEED with ENOTTY.
        // serialport uses zero to skip that ioctl only for a pseudo-terminal.
        // Physical /dev/cu.* and /dev/tty.* devices retain the requested rate.
        #[cfg(target_os = "macos")]
        let baud = if port
            .strip_prefix("/dev/ttys")
            .is_some_and(|suffix| suffix.len() >= 3 && suffix.bytes().all(|c| c.is_ascii_digit()))
        {
            0
        } else {
            baud
        };
        let port = serialport::new(port, baud)
            .data_bits(DataBits::Eight)
            .flow_control(FlowControl::None)
            .parity(Parity::None)
            .stop_bits(StopBits::One)
            .timeout(WRITE_TIMEOUT)
            .open()?;
        Ok(Box::new(Port(port)))
    }
}

impl Connection for Port {
    fn clear_input(&mut self) -> io::Result<()> {
        self.0.clear(ClearBuffer::Input)?;
        Ok(())
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        if self.0.timeout() != WRITE_TIMEOUT {
            self.0.set_timeout(WRITE_TIMEOUT)?;
        }
        self.0.write_all(data)
    }

    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        // Both supported native drivers use millisecond timeouts.
        let timeout = timeout.max(Duration::from_millis(1));
        if self.0.timeout() != timeout {
            self.0.set_timeout(timeout)?;
        }
        self.0.read(buffer)
    }
}
