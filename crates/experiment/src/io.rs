//! Commands are serialized per physical port. The emergency signal bypasses
//! both queues. An ordinary write is never retried by a generic transport.
mod red;
use crate::{Delivery, Event, Heat, Receipt, Row, platform, script::Setpoint, stamp};
use capture::{
    Connection,
    clock::Clock,
    exchange::{Reader, WriteStage, transact_observed},
};
use crossbeam_channel::{Receiver, Sender};
use devices::{
    Device, Framing,
    mfc::{Ack, AckTracker, set_flow_frame},
};
pub(crate) use red::{BusRequest, Scan};
pub use red::{Measurement, Service, ServiceData, ServiceResult};
use serde_json::json;
use std::{
    io::ErrorKind,
    ops::Range,
    sync::{
        Arc,
        atomic::{AtomicU8, Ordering::SeqCst},
    },
    time::Duration,
};

pub type Link = Box<dyn Connection>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Halt {
    None,
    Manual,
    Sleep,
    Fault,
    Disk,
    Normal,
}

#[derive(Clone)]
pub(crate) struct Gate(Arc<AtomicU8>, platform::Epoch);
impl Gate {
    pub fn new() -> Self {
        Self(Arc::new(AtomicU8::new(0)), platform::Epoch::now())
    }
    pub fn interrupt(&self, cause: Halt) {
        let _ = self.0.compare_exchange(0, cause as u8, SeqCst, SeqCst);
    }
    pub fn state(&self) -> Halt {
        if self.0.load(SeqCst) == 0 && self.1.interrupted() {
            self.interrupt(Halt::Sleep)
        }
        match self.0.load(SeqCst) {
            0 => Halt::None,
            1 => Halt::Manual,
            2 => Halt::Sleep,
            3 => Halt::Fault,
            4 => Halt::Disk,
            _ => Halt::Normal,
        }
    }
    pub fn closed(&self) -> bool {
        self.state() != Halt::None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Use {
    Test,
    Preview,
    Sample,
}
pub(crate) enum BoardJob {
    Read {
        kind: Use,
        sec: u64,
        period: Range<Duration>,
        gate: Gate,
    },
    Set {
        target: Heat,
        deadline: Duration,
        gate: Gate,
    },
}
pub(crate) struct Report {
    pub kind: Use,
    pub row: Row,
    pub events: Vec<Event>,
    pub failure: Option<String>,
    pub started: bool,
    pub excluded: Vec<bool>,
}

pub(crate) enum BoardReply {
    Read(Report),
    Set(Heat, Result<(), String>, bool),
}

const ATTEMPT: Duration = Duration::from_millis(225);
const MIN_START: Duration = Duration::from_millis(105);
fn lost(kind: ErrorKind) -> bool {
    !matches!(
        kind,
        ErrorKind::InvalidData
            | ErrorKind::InvalidInput
            | ErrorKind::Interrupted
            | ErrorKind::TimedOut
            | ErrorKind::WouldBlock
    )
}

struct Read<'a> {
    kind: Use,
    sec: u64,
    period: Range<Duration>,
    gate: &'a Gate,
    clock: &'a dyn Clock,
    device: &'a Device,
}
impl Read<'_> {
    fn run<C: Connection>(self, reader: &mut Reader<'_, C>) -> Report {
        let Self {
            kind,
            sec,
            period,
            gate,
            clock,
            device,
        } = self;
        let queries = device.queries();
        let n = queries.len();
        let mut report = Report {
            kind,
            row: Row {
                sec,
                readings: vec![None; n],
                gas: Default::default(),
            },
            started: false,
            events: vec![],
            failure: None,
            excluded: vec![false; n],
        };
        let mut final_missing = vec![false; n];
        let mut attempted = vec![false; n];
        let mut indices = (0..n)
            .filter(|&i| kind != Use::Preview || queries[i].id == "status")
            .collect::<Vec<_>>();
        if kind == Use::Sample {
            indices.extend_from_within(..);
        }
        for i in indices {
            if report.row.readings[i].is_some() {
                continue;
            }
            let q = &queries[i];
            if gate.closed() || report.failure.is_some() {
                break;
            }
            let remaining = period.end.saturating_sub(clock.now());
            if remaining < MIN_START {
                break;
            }
            let retry = attempted[i];
            let budget = if kind == Use::Sample {
                ATTEMPT
            } else {
                Duration::from_millis(450)
            };
            let mut issued = false;
            let result = reader.query_observed(
                q.id,
                clock,
                &period,
                budget,
                || gate.closed(),
                || {
                    report.started = true;
                    issued = true;
                },
            );
            attempted[i] = true;
            match result {
                Ok(s) => {
                    if retry {
                        report.events.push(Event::new(Some(sec), "重发成功", q.id))
                    }
                    report.row.readings[i] = Some(s);
                }
                Err(e) if e.kind() == ErrorKind::Interrupted && gate.closed() => break,
                Err(e) => {
                    let message = format!("{} · {e}", q.id);
                    if lost(e.kind()) {
                        report.failure = Some(message.clone())
                    }
                    final_missing[i] = retry || report.failure.is_some();
                    report.events.push(Event::new(
                        Some(sec),
                        if !issued {
                            "未能查询"
                        } else if retry {
                            "重发失败"
                        } else {
                            "查询异常"
                        },
                        message,
                    ));
                }
            }
        }
        for (i, q) in queries.iter().enumerate() {
            if kind == Use::Preview && q.id != "status" || report.row.readings[i].is_some() {
                continue;
            }
            let why = if !final_missing[i] && gate.closed() {
                report.excluded[i] = true;
                if gate.state() == Halt::Sleep {
                    "休眠中断"
                } else {
                    "停止取消"
                }
            } else {
                "缺测"
            };
            report.events.push(Event::new(Some(sec), why, q.id));
        }
        report
    }
}

pub(crate) fn board(
    device: Arc<Device>,
    link: Link,
    clock: Arc<dyn Clock>,
    sim: bool,
    rx: Receiver<BoardJob>,
    tx: Sender<BoardReply>,
) {
    let mut reader = Reader::new(&device, link);
    if sim {
        reader = reader.with_late_bound(Duration::ZERO)
    }
    for task in rx {
        let reply = match task {
            BoardJob::Read {
                kind,
                sec,
                period,
                gate,
            } => BoardReply::Read(
                Read {
                    kind,
                    sec,
                    period,
                    gate: &gate,
                    clock: &*clock,
                    device: &device,
                }
                .run(&mut reader),
            ),
            BoardJob::Set {
                target,
                deadline,
                gate,
            } => {
                let mut broken = false;
                let result = target.encode().and_then(|bytes| {
                    if device.id != "array24" {
                        return Err("设备不支持加热".into());
                    }
                    if gate.closed() || clock.now() + MIN_START >= deadline {
                        return Err("加热设置已取消，未写入".into());
                    }
                    reader.send_once(&bytes).map_err(|e| {
                        broken = true;
                        format!("整板发送失败 · {e}")
                    })
                });
                BoardReply::Set(target, result, broken)
            }
        };
        if tx.send(reply).is_err() {
            break;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Batch {
    Manual,
    Step(usize),
    Finish,
}
pub(crate) struct GasJob {
    pub batch: Batch,
    pub deadline: Duration,
    pub sec: Option<u64>,
    pub targets: Vec<Setpoint>,
    pub gate: Gate,
}

pub(crate) enum GasReply {
    Readings {
        sec: Option<u64>,
        values: Vec<Measurement>,
        broken: bool,
    },
    Serviced(ServiceResult, bool),
    Progress(Batch, Delivery),
    Log(Event),
    Done {
        batch: Batch,
        results: Vec<Delivery>,
        broken: bool,
        at: Duration,
    },
}
pub(crate) fn unsent(t: &Setpoint) -> Delivery {
    Delivery {
        id: t.id,
        address: t.address,
        percent: t.percent.clone(),
        attempts: 0,
        sent_at: None,
        result_at: None,
        status: Receipt::Unsent,
        message: String::new(),
    }
}

const GAS_WAIT: Duration = Duration::from_millis(180);
struct Bus<'a> {
    clock: &'a dyn Clock,
    link: Link,
    sender: Sender<GasReply>,
    tracker: AckTracker,
    uncertain: red::Uncertain,
    sim: bool,
    broken: bool,
}
impl Bus<'_> {
    fn batch(&mut self, job: GasJob) {
        let mut deliveries = job.targets.iter().map(unsent).collect::<Vec<_>>();
        let stop = || {
            job.batch != Batch::Finish && (job.gate.closed() || self.clock.now() >= job.deadline)
        };
        'round: for attempt in 1..=2 {
            for (result, t) in deliveries.iter_mut().zip(&job.targets) {
                if result.status == Receipt::Confirmed {
                    continue;
                }
                if self.broken || stop() {
                    break 'round;
                }
                while platform::suspended() && job.batch == Batch::Finish {
                    std::thread::sleep(Duration::from_millis(20));
                }
                let Ok(bytes) = set_flow_frame(t.address, t.code) else {
                    result.message = "目标编码无效".into();
                    continue;
                };
                let deadline = (self.clock.now() + GAS_WAIT).min(job.deadline);
                if deadline.saturating_sub(self.clock.now()) < MIN_START {
                    break 'round;
                }
                let mut active = self.tracker.clone();
                if active.begin(t.address).is_err() {
                    break 'round;
                }
                let mut attempted_at = None;
                let mut sent = None;
                let reply = transact_observed(
                    &mut *self.link,
                    self.clock,
                    deadline,
                    &bytes,
                    Framing::Fixed(2),
                    stop,
                    |stage| match stage {
                        WriteStage::Attempt => {
                            attempted_at = Some(stamp());
                            result.attempts += 1;
                        }
                        WriteStage::Written => {
                            sent = Some(stamp());
                            result.sent_at = sent.clone();
                            result.result_at = None;
                            result.status = Receipt::Waiting;
                            let _ = self
                                .sender
                                .send(GasReply::Progress(job.batch, result.clone()));
                        }
                    },
                );
                if attempted_at.is_some() {
                    self.tracker = active;
                }
                let received = stamp();
                if attempted_at.is_some() {
                    result.result_at = Some(received.clone());
                    result.sent_at = sent.clone();
                }
                let confirmed = match reply {
                    Ok(ack) => match self.tracker.receive(&ack) {
                        Ack::Confirmed(address) if address == t.address => {
                            result.message = "收到 06 06".into();
                            true
                        }
                        Ack::Invalid => {
                            result.message = format!("非预期应答 {ack:02X?}");
                            false
                        }
                        _ => {
                            result.message = "收到 06 06，归属不明".into();
                            false
                        }
                    },
                    Err(e) => {
                        self.broken = lost(e.kind());
                        result.message = if e.kind() == ErrorKind::Interrupted {
                            "普通指令取消".into()
                        } else {
                            e.to_string()
                        };
                        false
                    }
                };
                if !confirmed && attempted_at.is_some() {
                    self.tracker.timeout();
                    // Only the simulator guarantees that a timed-out request
                    // cannot still produce a late, indistinguishable ACK.
                    if self.sim {
                        self.tracker = AckTracker::default()
                    }
                }
                result.status = if result.attempts == 0 {
                    Receipt::Unsent
                } else if confirmed {
                    Receipt::Confirmed
                } else if attempt == 1 && !self.broken && !stop() {
                    Receipt::Retry
                } else {
                    Receipt::Unconfirmed
                };
                let _ = self
                    .sender
                    .send(GasReply::Progress(job.batch, result.clone()));
                let kind = match job.batch {
                    Batch::Finish => "配气收尾",
                    Batch::Step(_) => "配气指令",
                    Batch::Manual => "手动配气",
                };
                let msg = format!(
                    "MFC{} · 地址 {} · {}% · {} · {} · {}",
                    t.id,
                    t.address,
                    t.percent,
                    if attempted_at.is_none() {
                        "未发出"
                    } else if attempt == 1 {
                        "首发"
                    } else {
                        "补发"
                    },
                    result.status.label(),
                    result.message
                );
                let e = Event::new(job.sec, kind, msg).detail(json!({"target":t,"attempt":attempt,
                    "attempted_at":attempted_at,"sent":sent,"result_at":received,"delivery":result}));
                let _ = self.sender.send(GasReply::Log(e));
            }
        }
        for r in &mut deliveries {
            if r.status == Receipt::Retry || r.status == Receipt::Waiting {
                r.status = Receipt::Unconfirmed
            }
        }
        let _ = self.sender.send(GasReply::Done {
            batch: job.batch,
            results: deliveries,
            broken: self.broken,
            at: self.clock.now(),
        });
    }
}
pub(crate) fn bus(
    link: Link,
    clock: Arc<dyn Clock>,
    sim: bool,
    rx: Receiver<BusRequest>,
    tx: Sender<GasReply>,
) {
    let mut bus = Bus {
        clock: &*clock,
        link,
        sender: tx,
        tracker: AckTracker::default(),
        uncertain: Default::default(),
        sim,
        broken: false,
    };
    for job in rx {
        match job {
            BusRequest::Write(job) => bus.batch(job),
            BusRequest::Scan(job) => bus.scan(job),
            BusRequest::Service { meter, op, gate } => bus.service(meter, op, gate),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::script::Meter;
    use capture::{
        clock::ManualClock,
        sim::{Exchange, ScriptedPort},
    };
    use crossbeam_channel::unbounded;
    use devices::mfc::Input;
    use std::io;

    fn targets() -> Vec<Setpoint> {
        [1, 2, 6]
            .map(|id| {
                Meter::new(id, 32 + id as u8)
                    .check(Input::Percent(12.))
                    .unwrap()
            })
            .to_vec()
    }
    fn ack(t: &Setpoint, reply: bool) -> Exchange {
        let expect = Exchange::expect(set_flow_frame(t.address, t.code).unwrap());
        if reply {
            expect.reply_after(Duration::from_millis(2), [6, 6])
        } else {
            expect
        }
    }

    fn execute(
        batch: Batch,
        port: Link,
        clock: &ManualClock,
        gate: Gate,
        deadline: Duration,
        sim: bool,
    ) -> (Vec<Event>, Vec<Delivery>) {
        let (sender, output) = unbounded();
        let mut bus = Bus {
            clock,
            link: port,
            sender,
            tracker: Default::default(),
            uncertain: Default::default(),
            sim,
            broken: false,
        };
        bus.batch(GasJob {
            batch,
            deadline,
            gate,
            sec: Some(0),
            targets: targets(),
        });
        let mut events = vec![];
        for reply in output.try_iter() {
            match reply {
                GasReply::Log(e) => events.push(e),
                GasReply::Done { results, .. } => return (events, results),
                _ => (),
            }
        }
        panic!("missing completion")
    }

    #[test]
    fn all_three_batch_types_finish_round_one_then_retry_only_unconfirmed() {
        for batch in [Batch::Step(0), Batch::Manual, Batch::Finish] {
            let t = targets();
            let clock = ManualClock::default();
            let link = ScriptedPort::new(
                clock.clone(),
                [
                    ack(&t[0], false),
                    ack(&t[1], true),
                    ack(&t[2], false),
                    ack(&t[0], false),
                    ack(&t[2], true),
                ],
            );
            let gate = Gate::new();
            if batch == Batch::Finish {
                gate.interrupt(Halt::Sleep)
            }
            let (events, res) = execute(
                batch,
                Box::new(link),
                &clock,
                gate,
                Duration::from_secs(60),
                true,
            );
            assert_eq!(
                events
                    .iter()
                    .map(|e| e.detail["target"]["address"].as_u64().unwrap())
                    .collect::<Vec<_>>(),
                [33, 34, 38, 33, 38]
            );
            assert!(
                events
                    .iter()
                    .all(|e| e.detail["sent"].is_string() && e.detail["result_at"].is_string())
            );
            assert_eq!(
                res.iter()
                    .map(|d| (d.status, d.attempts))
                    .collect::<Vec<_>>(),
                [
                    (Receipt::Unconfirmed, 2),
                    (Receipt::Confirmed, 1),
                    (Receipt::Confirmed, 2)
                ]
            );
        }
    }

    #[test]
    fn expired_step_cancels_the_rest_of_the_old_batch() {
        let t = targets();
        let clock = ManualClock::default();
        let link = ScriptedPort::new(
            clock.clone(),
            [
                ack(&t[0], false),
                ack(&t[1], true),
                ack(&t[2], false),
                ack(&t[0], false),
            ],
        );
        let deadline = Duration::from_millis(500);
        let (events, res) = execute(
            Batch::Step(0),
            Box::new(link),
            &clock,
            Gate::new(),
            deadline,
            true,
        );
        assert_eq!(clock.now(), deadline);
        assert_eq!(events.len(), 4);
        assert_eq!(res[0].attempts, 2);
        assert_eq!(res[2].attempts, 1);
        assert_eq!(res[2].status, Receipt::Unconfirmed);
    }
    #[test]
    fn late_addressless_ack_is_not_attributed_to_the_next_meter() {
        let t = targets();
        let clock = ManualClock::default();
        let link = ScriptedPort::new(
            clock.clone(),
            [
                ack(&t[0], false).reply_after(GAS_WAIT + Duration::from_millis(2), [6, 6]),
                ack(&t[1], false),
                ack(&t[2], true),
                ack(&t[0], true),
                ack(&t[1], true),
                ack(&t[2], true),
            ],
        );
        let (logs, res) = execute(
            Batch::Step(0),
            Box::new(link),
            &clock,
            Gate::new(),
            Duration::from_secs(10),
            false,
        );
        assert!(logs[1].message.contains("归属不明"));
        assert!(
            res.iter()
                .all(|d| d.status == Receipt::Unconfirmed && d.attempts == 2)
        );
    }
    struct EarlyStop(Option<Gate>);
    impl Connection for EarlyStop {
        fn clear_input(&mut self) -> io::Result<()> {
            if let Some(gate) = &self.0 {
                gate.interrupt(Halt::Manual);
                Ok(())
            } else {
                Err(io::ErrorKind::BrokenPipe.into())
            }
        }
        fn write_all(&mut self, _: &[u8]) -> io::Result<()> {
            panic!("should never write")
        }
        fn read(&mut self, _: &mut [u8], _: Duration) -> io::Result<usize> {
            panic!("should never read")
        }
    }
    #[test]
    fn cancellation_or_disconnect_before_write_is_not_a_send() {
        for abort in [true, false] {
            let gate = Gate::new();
            let link = Box::new(EarlyStop(abort.then_some(gate.clone())));
            let (e, results) = execute(
                Batch::Step(0),
                link,
                &ManualClock::default(),
                gate,
                Duration::from_secs(1),
                false,
            );
            assert!(
                results
                    .iter()
                    .all(|d| d.status == Receipt::Unsent && d.attempts == 0)
            );
            assert_eq!(e.len(), 1);
            assert!(e[0].detail["sent"].is_null());
        }
    }
    #[test]
    fn stop_during_first_purge_does_not_create_a_sample_row() {
        let clock = ManualClock::default();
        let d = devices::array24();
        let gate = Gate::new();
        let mut reader = Reader::new(&d, EarlyStop(Some(gate.clone())));
        let r = Read {
            kind: Use::Sample,
            sec: 58,
            period: Duration::ZERO..Duration::from_secs(1),
            gate: &gate,
            clock: &clock,
            device: &d,
        }
        .run(&mut reader);
        assert!(!r.started);
        assert_eq!(r.excluded, [true, true]);
    }
    #[test]
    fn both_board_queries_share_one_period_and_retry_in_second_pass() {
        let clock = ManualClock::default();
        let d = devices::array24();
        let gate = Gate::new();
        let link = ScriptedPort::new(
            clock.clone(),
            [
                Exchange::expect(b"data\r\n"),
                Exchange::expect(b"status\r\n"),
                Exchange::expect(b"data\r\n").reply_after(
                    Duration::from_millis(208),
                    format!("{}\r\n", ["0"; 32].join(",")),
                ),
                Exchange::expect(b"status\r\n").reply_after(
                    Duration::from_millis(219),
                    format!("{},\r\n", ["50"; 48].join(",")),
                ),
            ],
        );
        let mut reader = Reader::new(&d, link);
        let r = Read {
            kind: Use::Sample,
            sec: 0,
            period: Duration::ZERO..Duration::from_secs(1),
            gate: &gate,
            clock: &clock,
            device: &d,
        }
        .run(&mut reader);
        assert!(r.row.readings.iter().all(Option::is_some));
        assert_eq!(clock.now(), Duration::from_millis(877));
        assert_eq!(reader.into_connection().remaining(), 0);
        assert_eq!(r.events.iter().filter(|e| e.kind == "重发成功").count(), 2);
    }
}
