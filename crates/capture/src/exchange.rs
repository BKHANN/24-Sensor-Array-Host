//! A single exchange on an exclusively borrowed connection. No automatic
//! retransmission: the coordinator owns budgets and the adapter owns retries.
use crate::{
    Connection,
    clock::{Clock, Monotonic},
};
use devices::{Device, Framing, MAX_FRAME, Sample};
use std::{
    collections::BTreeMap,
    io::{self, ErrorKind},
    ops::Range,
    time::Duration,
};

// Limit cancellation latency even when a device never replies.
const READ_SLICE: Duration = Duration::from_millis(50);

#[derive(Debug)]
pub(crate) enum Reply {
    Frame(Vec<u8>),
    Timeout(Vec<u8>),
    TooLong,
    Cancelled,
}

/// Compatibility entry point for the existing single-device desktop worker.
/// The old timeout starts *after* the write and its parser inspects partial lines.
pub(crate) fn legacy_request(
    link: &mut dyn Connection,
    timeout: Duration,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<Reply> {
    if cancelled() {
        return Ok(Reply::Cancelled);
    }
    link.clear_input()?;
    if cancelled() {
        return Ok(Reply::Cancelled);
    }
    link.write_all(b"data\r\n")?;
    receive(
        link,
        &Monotonic::default(),
        timeout,
        Framing::Line,
        cancelled,
    )
}

/// The caller supplies an absolute deadline in the clock's time domain.
/// Never reset it on a new fragment, a short driver read or a fresh attempt.
/// Clearing buffered input is not proof of identity for an addressless reply.
pub fn transact(
    link: &mut dyn Connection,
    clock: &dyn Clock,
    deadline: Duration,
    request: &[u8],
    framing: Framing,
    cancelled: impl FnMut() -> bool,
) -> io::Result<Vec<u8>> {
    transact_observed(link, clock, deadline, request, framing, cancelled, |_| {})
}

/// The application records the actual write boundary, separately from a
/// successful reply. A failed purge, invalid request or early cancellation
/// produces no write event. A driver can fail after writing a partial frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WriteStage {
    Attempt,
    Written,
}

pub fn transact_observed(
    link: &mut dyn Connection,
    clock: &dyn Clock,
    deadline: Duration,
    request: &[u8],
    framing: Framing,
    mut cancelled: impl FnMut() -> bool,
    mut observe: impl FnMut(WriteStage),
) -> io::Result<Vec<u8>> {
    if request.is_empty()
        || matches!(framing, Framing::Fixed(n) if !(1..=MAX_FRAME).contains(&n))
        || matches!(framing, Framing::LengthByte { index, overhead }
            if index >= overhead || overhead > MAX_FRAME - u8::MAX as usize)
    {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut check = || {
        if cancelled() {
            return Err(io::Error::from(ErrorKind::Interrupted));
        }
        if clock.now() >= deadline {
            return Err(ErrorKind::TimedOut.into());
        }
        Ok(())
    };
    check()?;
    link.clear_input()?;
    check()?;
    observe(WriteStage::Attempt);
    link.write_all(request)?;
    observe(WriteStage::Written);
    match receive(link, clock, deadline, framing, cancelled)? {
        Reply::Frame(frame) if clock.now() < deadline => Ok(frame),
        Reply::Timeout(partial) if framing == Framing::Fixed(2) && partial.len() == 1 => {
            Err(io::Error::new(
                ErrorKind::TimedOut,
                format!("应答不完整，仅收到 0x{:02X}", partial[0]),
            ))
        }
        Reply::Frame(_) | Reply::Timeout(_) => Err(ErrorKind::TimedOut.into()),
        Reply::TooLong => Err(io::Error::new(ErrorKind::InvalidData, "回复超过长度上限")),
        Reply::Cancelled => Err(ErrorKind::Interrupted.into()),
    }
}

/// Binds a read-only protocol to one connection. A timed-out untagged
/// response may still arrive. Do not silently assign it to a later period.
/// Without a verified maximum reply delay only a fresh, synchronized
/// connection can safely clear this ambiguity.
pub struct Reader<'a, C> {
    device: &'a Device,
    connection: C,
    late_bound: Option<Duration>,
    unresolved: BTreeMap<&'static str, Pending>,
}

struct Pending {
    period: Duration,
    until: Duration,
}

impl<'a, C: Connection> Reader<'a, C> {
    pub fn new(device: &'a Device, connection: C) -> Self {
        Self {
            device,
            connection,
            late_bound: None,
            unresolved: BTreeMap::new(),
        }
    }

    /// Only set when the protocol/driver supplies a known upper bound for
    /// trailing bytes after a timeout. Never infer this limit from a sample.
    pub fn with_late_bound(mut self, bound: Duration) -> Self {
        self.late_bound = Some(bound);
        self
    }

    pub fn into_connection(self) -> C {
        self.connection
    }

    /// An owner can serialize a validated write between reads without
    /// constructing a fresh reader (which would lose pending-frame guards).
    pub fn send_once(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.connection.write_all(bytes)
    }

    /// Per-attempt budget is clipped to the shared, half-open period.
    pub fn query(
        &mut self,
        id: &str,
        clock: &dyn Clock,
        period: &Range<Duration>,
        budget: Duration,
        cancelled: impl FnMut() -> bool,
    ) -> io::Result<Sample> {
        self.query_observed(id, clock, period, budget, cancelled, || {})
    }

    pub fn query_observed(
        &mut self,
        id: &str,
        clock: &dyn Clock,
        period: &Range<Duration>,
        budget: Duration,
        cancelled: impl FnMut() -> bool,
        mut started: impl FnMut(),
    ) -> io::Result<Sample> {
        let op = self
            .device
            .query(id)
            .map_err(|msg| io::Error::new(ErrorKind::InvalidInput, msg))?;
        let now = clock.now();
        if !period.contains(&now) || budget.is_zero() {
            return Err(ErrorKind::TimedOut.into());
        }
        if let Some(pending) = self.unresolved.get(op.id) {
            if pending.until < now {
                self.unresolved.remove(op.id);
            } else if pending.period != period.start {
                // Do not create another ambiguous reply. The next permitted
                // transaction will clear already-delivered stale bytes.
                return Err(io::Error::new(
                    ErrorKind::InvalidData,
                    "先前请求超时，回复归属不明",
                ));
            }
        }
        let deadline = period.end.min(now.saturating_add(budget));
        let mut attempted = false;
        let result = transact_observed(
            &mut self.connection,
            clock,
            deadline,
            op.request,
            op.framing,
            cancelled,
            |stage| {
                if stage == WriteStage::Attempt {
                    attempted = true;
                    started();
                }
            },
        );
        if attempted
            && let Err(err) = &result
            && matches!(err.kind(), ErrorKind::TimedOut | ErrorKind::Interrupted)
        {
            let until = self
                .late_bound
                .map_or(Duration::MAX, |d| clock.now().saturating_add(d));
            self.unresolved.insert(
                op.id,
                Pending {
                    period: period.start,
                    until,
                },
            );
        }
        let bytes = result?;
        // Either reply to a same-period retry belongs to the same second.
        // Keep the guard for the other possible reply until it too must be stale.
        if let Some(pending) = self.unresolved.get_mut(op.id)
            && let Some(bound) = self.late_bound
        {
            pending.until = pending.until.max(deadline.saturating_add(bound));
        }
        op.decode(&bytes)
            .map_err(|msg| io::Error::new(ErrorKind::InvalidData, msg))
    }
}

fn receive(
    link: &mut dyn Connection,
    clock: &dyn Clock,
    deadline: Duration,
    framing: Framing,
    mut cancelled: impl FnMut() -> bool,
) -> io::Result<Reply> {
    let mut frame = Vec::with_capacity(256);
    let mut chunk = [0; 1024];
    loop {
        if cancelled() {
            return Ok(Reply::Cancelled);
        }
        let before = clock.now();
        let remaining = deadline.saturating_sub(before);
        if remaining.is_zero() {
            return Ok(Reply::Timeout(frame));
        }
        let slice = remaining.min(READ_SLICE);
        let bytes = match link.read(&mut chunk, slice) {
            Ok(0) => return Err(io::Error::new(ErrorKind::UnexpectedEof, "串口已断开")),
            Ok(n) => chunk.get(..n).ok_or(ErrorKind::InvalidData)?,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                // A driver may round the timeout down or return immediately.
                let rest = slice.saturating_sub(clock.now().saturating_sub(before));
                if !rest.is_zero() {
                    clock.sleep(rest);
                }
                continue;
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => {
                clock.sleep(
                    deadline
                        .saturating_sub(clock.now())
                        .min(Duration::from_millis(1)),
                );
                continue;
            }
            Err(e) => return Err(e),
        };
        if cancelled() {
            return Ok(Reply::Cancelled);
        }
        if clock.now() > deadline {
            return Ok(Reply::Timeout(frame));
        }
        let end = match framing {
            Framing::Line => bytes.iter().position(|&b| b == b'\n').map(|pos| pos + 1),
            Framing::LengthByte { index, overhead } => {
                let length = frame.get(index).or_else(|| bytes.get(index - frame.len()));
                if let Some(&length) = length {
                    let expected = overhead + usize::from(length);
                    if frame.len() + bytes.len() > expected {
                        return Err(io::Error::new(ErrorKind::InvalidData, "变长回复含多余字节"));
                    }
                    (frame.len() + bytes.len() == expected).then_some(bytes.len())
                } else {
                    None
                }
            }
            Framing::Fixed(n) => {
                if bytes.len() + frame.len() > n {
                    return Err(io::Error::new(ErrorKind::InvalidData, "定长回复含多余字节"));
                }
                (bytes.len() + frame.len() == n).then_some(bytes.len())
            }
        };
        let part = &bytes[..end.unwrap_or(bytes.len())];
        if frame.len() + part.len() > MAX_FRAME {
            return Ok(Reply::TooLong);
        }
        frame.extend_from_slice(part);
        if end.is_some() {
            return Ok(Reply::Frame(frame));
        }
    }
}
