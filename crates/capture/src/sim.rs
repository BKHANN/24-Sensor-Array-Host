//! Offline byte streams and storage failures. Each port owns its script and log.
use crate::{
    Connection,
    clock::{Clock, ManualClock},
};
use std::{
    collections::VecDeque,
    io::{self, ErrorKind, Read, Write},
    time::Duration,
};

#[derive(Debug)]
enum Input {
    Bytes(VecDeque<u8>),
    Disconnect,
}

/// A single expected write. All delays are relative to that write.
/// An exchange without any inputs leaves the device silent.
#[derive(Debug)]
pub struct Exchange {
    expected: Vec<u8>,
    inputs: Vec<(Duration, Input)>,
}

impl Exchange {
    pub fn expect(bytes: impl AsRef<[u8]>) -> Self {
        Self {
            expected: bytes.as_ref().to_vec(),
            inputs: Vec::new(),
        }
    }

    pub fn reply_after(mut self, delay: Duration, bytes: impl AsRef<[u8]>) -> Self {
        let bytes = bytes.as_ref();
        if !bytes.is_empty() {
            self.inputs
                .push((delay, Input::Bytes(bytes.to_vec().into())));
        }
        self
    }

    pub fn disconnect_after(mut self, delay: Duration) -> Self {
        self.inputs.push((delay, Input::Disconnect));
        self
    }
}

#[derive(Debug, PartialEq, Eq)]
pub struct TimedWrite {
    pub at: Duration,
    pub bytes: Vec<u8>,
}

/// Reads advance the supplied clock up to the next input or timeout.
/// Give independent workers separate clocks when modelling overlapping waits.
#[derive(Debug)]
pub struct ScriptedPort {
    clock: ManualClock,
    script: VecDeque<Exchange>,
    pending: VecDeque<(Duration, Input)>,
    writes: Vec<TimedWrite>,
}

impl ScriptedPort {
    pub fn new(clock: ManualClock, script: impl IntoIterator<Item = Exchange>) -> Self {
        Self {
            clock,
            script: script.into_iter().collect(),
            pending: VecDeque::new(),
            writes: Vec::new(),
        }
    }

    /// Bytes sent while connected, including unexpected requests.
    pub fn writes(&self) -> &[TimedWrite] {
        &self.writes
    }

    /// Number of expected writes still unmatched.
    pub fn remaining(&self) -> usize {
        self.script.len()
    }

    fn check_connected(&self, now: Duration) -> io::Result<()> {
        if self
            .pending
            .iter()
            .take_while(|(at, _)| *at <= now)
            .any(|(_, input)| matches!(input, Input::Disconnect))
        {
            return Err(ErrorKind::BrokenPipe.into());
        }
        Ok(())
    }
}

impl Connection for ScriptedPort {
    fn clear_input(&mut self) -> io::Result<()> {
        let now = self.clock.now();
        self.check_connected(now)?;
        while self.pending.front().is_some_and(|(at, _)| *at <= now) {
            self.pending.pop_front();
        }
        Ok(())
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        let now = self.clock.now();
        self.check_connected(now)?;
        self.writes.push(TimedWrite {
            at: now,
            bytes: data.to_vec(),
        });
        let Some(next) = self.script.front() else {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("unexpected write {data:?}"),
            ));
        };
        if next.expected != data {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                format!("expected {:?}, got {data:?}", next.expected),
            ));
        }

        // A later request can receive a reply before an earlier one. Preserve
        // script order for input fragments arriving at the same time.
        for (delay, input) in self.script.pop_front().unwrap().inputs {
            let at = now.saturating_add(delay);
            let index = self.pending.partition_point(|(time, _)| *time <= at);
            self.pending.insert(index, (at, input));
        }
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        if buffer.is_empty() {
            return Err(ErrorKind::InvalidInput.into());
        }
        let now = self.clock.now();
        let deadline = now.saturating_add(timeout);
        let Some((at, input)) = self.pending.front_mut().filter(|(at, _)| *at <= deadline) else {
            self.clock.sleep(timeout);
            return Err(ErrorKind::TimedOut.into());
        };
        self.clock.sleep(at.saturating_sub(now));
        let Input::Bytes(bytes) = input else {
            // Keep EOF at the head of the stream for subsequent operations.
            return Ok(0);
        };
        let n = bytes.read(buffer)?;
        if bytes.is_empty() {
            self.pending.pop_front();
        }
        Ok(n)
    }
}

/// In-memory sink with independent, persistent write and flush faults.
#[derive(Debug, Default)]
pub struct FaultWriter {
    bytes: Vec<u8>,
    limit: Option<usize>,
    flush_error: bool,
}

impl FaultWriter {
    /// Accept up to this many bytes in total, including any partial write.
    pub fn fail_after(mut self, total: usize) -> Self {
        self.limit = Some(total);
        self
    }

    pub fn fail_flush(mut self) -> Self {
        self.flush_error = true;
        self
    }

    /// Accepted bytes, even if a later flush failed.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
}

impl Write for FaultWriter {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let remaining = self
            .limit
            .unwrap_or(usize::MAX)
            .saturating_sub(self.bytes.len());
        let n = remaining.min(buf.len());
        if n == 0 && !buf.is_empty() {
            return Err(ErrorKind::StorageFull.into());
        }
        self.bytes.extend_from_slice(&buf[..n]);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.flush_error {
            return Err(io::Error::other("simulated flush failure"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(value: u64) -> Duration {
        Duration::from_millis(value)
    }

    #[test]
    fn fragments_keep_their_arrival_times_across_short_reads_and_timeouts() {
        let clock = ManualClock::default();
        let mut port = ScriptedPort::new(
            clock.clone(),
            [Exchange::expect([0, 255])
                .reply_after(ms(3), b"abc")
                .reply_after(ms(7), b"d")
                .reply_after(ms(7), b"e")],
        );
        let mut buf = [0; 2];
        clock.advance(ms(10));
        port.write_all(&[0, 255]).unwrap();
        assert_eq!(port.writes()[0].at, ms(10));
        assert_eq!(port.read(&mut buf, ms(3)).unwrap(), 2);
        assert_eq!(&buf, b"ab");
        assert_eq!(port.read(&mut buf, ms(0)).unwrap(), 1);
        assert_eq!(buf[0], b'c');
        assert_eq!(clock.now(), ms(13));
        assert_eq!(
            port.read(&mut buf, ms(3)).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        assert_eq!(clock.now(), ms(16));
        for byte in b"de" {
            assert_eq!(port.read(&mut buf, ms(10)).unwrap(), 1);
            assert_eq!(buf[0], *byte);
            assert_eq!(clock.now(), ms(17));
        }
    }

    #[test]
    fn clearing_stale_input_does_not_cancel_a_late_reply() {
        let clock = ManualClock::default();
        let mut port = ScriptedPort::new(
            clock.clone(),
            [
                Exchange::expect(b"a")
                    .reply_after(ms(2), b"stale")
                    .reply_after(ms(20), b"late"),
                Exchange::expect(b"b").reply_after(ms(3), b"new"),
                Exchange::expect(b"c"),
            ],
        );
        let mut buf = [0; 8];
        port.write_all(b"a").unwrap();
        clock.advance(ms(5));
        port.clear_input().unwrap();
        port.write_all(b"b").unwrap();
        let n = port.read(&mut buf, ms(30)).unwrap();
        assert_eq!(&buf[..n], b"new");
        assert_eq!(clock.now(), ms(8));
        port.write_all(b"c").unwrap();
        assert_eq!(
            port.read(&mut buf, ms(10)).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        port.clear_input().unwrap();
        let n = port.read(&mut buf, ms(10)).unwrap();
        assert_eq!(&buf[..n], b"late");
        assert_eq!(clock.now(), ms(20));
        assert_eq!(
            port.read(&mut buf, ms(10)).unwrap_err().kind(),
            ErrorKind::TimedOut
        );
        assert_eq!(clock.now(), ms(30));
    }

    #[test]
    fn unexpected_bytes_do_not_advance_the_script() {
        let mut port = ScriptedPort::new(ManualClock::default(), [Exchange::expect(b"x")]);
        assert_eq!(
            port.write_all(b"z").unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(port.remaining(), 1);
        port.write_all(b"x").unwrap();
        assert_eq!(port.remaining(), 0);
        assert_eq!(
            port.write_all(b"x").unwrap_err().kind(),
            ErrorKind::InvalidData
        );
        assert_eq!(port.writes().len(), 3);
        assert_eq!(port.writes()[0].bytes, b"z");
    }

    #[test]
    fn disconnect_is_permanent_and_cannot_be_flushed_away() {
        let clock = ManualClock::default();
        let mut port = ScriptedPort::new(
            clock.clone(),
            [Exchange::expect(b"x")
                .disconnect_after(ms(5))
                .reply_after(ms(6), b"lost")],
        );
        port.write_all(b"x").unwrap();
        assert_eq!(port.read(&mut [0], ms(10)).unwrap(), 0);
        assert_eq!(
            port.clear_input().unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        assert_eq!(
            port.write_all(b"y").unwrap_err().kind(),
            ErrorKind::BrokenPipe
        );
        assert_eq!(port.read(&mut [0], ms(10)).unwrap(), 0);
        assert_eq!(clock.now(), ms(5));
        assert_eq!(port.writes().len(), 1);
    }

    #[test]
    fn storage_failure_preserves_partial_writes_and_flush_keeps_accepted_bytes() {
        let mut disk = FaultWriter::default().fail_after(4);
        disk.write_all(b"ab").unwrap();
        assert_eq!(disk.write(b"cde").unwrap(), 2);
        assert_eq!(disk.write(b"").unwrap(), 0);
        assert_eq!(
            disk.write_all(b"e").unwrap_err().kind(),
            ErrorKind::StorageFull
        );
        assert_eq!(disk.bytes(), b"abcd");
        disk.flush().unwrap();

        let mut disk = FaultWriter::default().fail_flush();
        disk.write_all(b"abc").unwrap();
        assert!(disk.flush().is_err());
        assert_eq!(disk.bytes(), b"abc");
    }
}
