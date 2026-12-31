//! The same single bus worker owns flow batches, readbacks and range changes.
//! A scheduled read has a hard deadline. It cannot spill into the next step.
use super::{Bus, GasJob, GasReply, Gate, lost};
use crate::script::Meter;
use capture::exchange::{WriteStage, transact_observed};
use devices::mfc::{self, Query, RangeInfo, Reading};
use std::{io::ErrorKind, time::Duration};

pub(crate) enum BusRequest {
    Write(GasJob),
    Scan(Scan),
    Service {
        meter: Meter,
        op: Service,
        gate: Gate,
    },
}

pub(crate) struct Scan {
    pub sec: Option<u64>,
    pub meters: Vec<(u32, u8)>,
    pub gate: Gate,
    pub deadline: Duration,
}

#[derive(Debug, Clone)]
pub struct Measurement {
    pub id: u32,
    pub address: u8,
    pub value: Result<Reading, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Service {
    Status,
    Range,
    SetRange(u32),
}

#[derive(Debug)]
pub enum ServiceData {
    Status([u16; 6]),
    Range(RangeInfo),
}

#[derive(Debug)]
pub struct ServiceResult {
    pub id: u32,
    pub address: u8,
    pub op: Service,
    pub result: Result<ServiceData, String>,
}

// There is no address in a reply. An incomplete transaction leaves that
// reply class ambiguous, independently of the distinct 06 06 flow ACK.
#[derive(Default)]
pub(super) struct Uncertain {
    information: bool,
    status: bool,
    configuration: bool,
}

#[derive(Clone, Copy)]
enum Op {
    Read(Query),
    Prepare,
    Apply(u32),
}

impl Bus<'_> {
    fn exchange<T>(
        &mut self,
        address: u8,
        op: Op,
        deadline: Duration,
        gate: &Gate,
        decode: fn(&[u8]) -> Result<T, String>,
    ) -> Result<T, String> {
        if self.broken {
            return Err("流量计总线已断开".into());
        }
        let uncertain = match op {
            Op::Read(Query::Information) => &mut self.uncertain.information,
            Op::Read(Query::Status) => &mut self.uncertain.status,
            _ => &mut self.uncertain.configuration,
        };
        if *uncertain {
            return Err("前次无地址回复归属不明，请核对设备并重新连接总线".into());
        }
        let bytes = match op {
            Op::Read(query) => query.frame(address),
            Op::Prepare => mfc::prepare_range_frame(address),
            Op::Apply(n) => mfc::set_range_frame(address, n),
        }?;
        let mut attempted = false;
        let result = transact_observed(
            &mut *self.link,
            self.clock,
            deadline,
            &bytes,
            mfc::REPLY_FRAME,
            || gate.closed(),
            |stage| attempted |= stage == WriteStage::Attempt,
        );
        let reply = result
            .map_err(|e| {
                self.broken |= lost(e.kind());
                match e.kind() {
                    ErrorKind::TimedOut => "读取超时".to_string(),
                    ErrorKind::Interrupted => "操作已中止".to_string(),
                    _ => e.to_string(),
                }
            })
            .and_then(|frame| decode(&frame));
        // Even a complete frame may be from a different operation. If the
        // expected reply is still in flight it must not match the next meter.
        if attempted && !self.sim && reply.is_err() {
            *uncertain = true;
        }
        reply
    }

    pub(super) fn scan(&mut self, job: Scan) {
        let mut values = Vec::with_capacity(job.meters.len());
        for (id, address) in job.meters {
            let now = self.clock.now();
            let value = if job.gate.closed() {
                Err("停止采集".into())
            } else if now + Duration::from_millis(20) >= job.deadline {
                Err("本秒读取时间不足".into())
            } else {
                let end = job.deadline.min(now + Duration::from_millis(125));
                self.exchange(
                    address,
                    Op::Read(Query::Information),
                    end,
                    &job.gate,
                    mfc::decode_information,
                )
            };
            values.push(Measurement { id, address, value });
        }
        let _ = self.sender.send(GasReply::Readings {
            sec: job.sec,
            values,
            broken: self.broken,
        });
    }

    fn perform(&mut self, address: u8, op: Service, gate: &Gate) -> Result<ServiceData, String> {
        const WAIT: Duration = Duration::from_millis(500);
        let deadline = || self.clock.now() + WAIT;
        match op {
            Service::Status => self
                .exchange(
                    address,
                    Op::Read(Query::Status),
                    deadline(),
                    gate,
                    mfc::decode_status,
                )
                .map(ServiceData::Status),
            Service::Range => self
                .exchange(
                    address,
                    Op::Read(Query::Range),
                    deadline(),
                    gate,
                    mfc::decode_range,
                )
                .map(ServiceData::Range),
            Service::SetRange(n) => {
                // Validate before even the preparation command. Keep both OKs and
                // the independent readback together. Never auto-retry either write.
                mfc::set_range_frame(address, n)?;
                self.exchange(address, Op::Prepare, deadline(), gate, mfc::expect_ok)
                    .map_err(|e| format!("准备未确认，未发送 AIF · {e}"))?;
                self.exchange(address, Op::Apply(n), deadline(), gate, mfc::expect_ok)
                    .map_err(|e| format!("AIF 写入未确认，请核对设备量程 · {e}"))?;
                let range = self
                    .exchange(
                        address,
                        Op::Read(Query::Range),
                        deadline(),
                        gate,
                        mfc::decode_range,
                    )
                    .map_err(|e| format!("AIF 已应答，量程回读失败，请核对设备 · {e}"))?;
                if range.value != f64::from(n) {
                    return Err(format!(
                        "写入 {n} 后量程回读为 {}，请核对设备，未更新本地量程",
                        range.raw
                    ));
                }
                Ok(ServiceData::Range(range))
            }
        }
    }

    pub(super) fn service(&mut self, meter: Meter, op: Service, gate: Gate) {
        let result = self.perform(meter.address, op, &gate);
        let _ = self.sender.send(GasReply::Serviced(
            ServiceResult {
                id: meter.id,
                address: meter.address,
                op,
                result,
            },
            self.broken,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use capture::{
        Connection,
        clock::ManualClock,
        sim::{Exchange, ScriptedPort},
    };
    use crossbeam_channel::unbounded;
    use std::{
        io,
        sync::{Arc, Mutex},
    };

    const OK: &[u8] = &[6, 0, 2, 0x80, 5, 0xa2, 0, 0xa2, 0x4f, 0x4b, 0, 0x65];
    const RANGE_752: &[u8] = &[
        6, 0, 2, 0x80, 10, 0xa2, 0, 0xa2, 0x31, 0x2c, 0x37, 0x35, 0x32, 0x2c, 0x42, 0, 0x39,
    ];
    type Writes = Arc<Mutex<Vec<Vec<u8>>>>;
    struct Record(ScriptedPort, Writes);
    impl Connection for Record {
        fn clear_input(&mut self) -> io::Result<()> {
            self.0.clear_input()
        }
        fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
            self.1.lock().unwrap().push(data.to_vec());
            self.0.write_all(data)
        }
        fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            self.0.read(buf, timeout)
        }
    }
    fn sample_bus(clock: &ManualClock, script: Vec<Exchange>) -> (Bus<'_>, Writes) {
        let writes = Writes::default();
        (
            Bus {
                clock,
                link: Box::new(Record(
                    ScriptedPort::new(clock.clone(), script),
                    writes.clone(),
                )),
                sender: unbounded().0,
                tracker: Default::default(),
                uncertain: Default::default(),
                sim: false,
                broken: false,
            },
            writes,
        )
    }
    fn reply(request: Vec<u8>, bytes: &[u8]) -> Exchange {
        Exchange::expect(request).reply_after(Duration::from_millis(3), bytes)
    }

    #[test]
    fn range_write_requires_both_ok_frames_no_retries_and_an_independent_matching_read() {
        let prepare = mfc::prepare_range_frame(33).unwrap();
        let apply = mfc::set_range_frame(33, 100).unwrap();
        let query = Query::Range.frame(33).unwrap();
        let mut bad = OK.to_vec();
        bad[11] ^= 1;
        let clock = ManualClock::default();
        for (responses, reason) in [
            (vec![reply(prepare.clone(), &bad)], "准备未确认"),
            (
                vec![reply(prepare.clone(), OK), reply(apply.clone(), &[6, 6])],
                "AIF 写入未确认",
            ),
            (
                vec![
                    reply(prepare.clone(), OK),
                    reply(apply.clone(), OK),
                    reply(query.clone(), RANGE_752),
                ],
                "1,752,B",
            ),
        ] {
            let count = responses.len();
            let (mut bus, writes) = sample_bus(&clock, responses);
            let err = bus
                .perform(33, Service::SetRange(100), &Gate::new())
                .unwrap_err();
            assert!(err.contains(reason), "{err}");
            assert_eq!(writes.lock().unwrap().len(), count);
        }
        let (mut bus, writes) = sample_bus(
            &clock,
            vec![
                reply(prepare.clone(), OK),
                reply(mfc::set_range_frame(33, 752).unwrap(), OK),
                reply(query, RANGE_752),
            ],
        );
        assert!(bus.perform(33, Service::SetRange(0), &Gate::new()).is_err());
        assert!(
            bus.perform(43, Service::SetRange(752), &Gate::new())
                .is_err()
        );
        assert!(writes.lock().unwrap().is_empty());
        let r = bus
            .perform(33, Service::SetRange(752), &Gate::new())
            .unwrap();
        assert!(matches!(r,ServiceData::Range(v) if v.value==752.));
        assert_eq!(writes.lock().unwrap().len(), 3);
    }

    #[test]
    fn wrong_complete_reply_cannot_unlock_a_later_config_write() {
        let clock = ManualClock::default();
        let (mut bus, writes) =
            sample_bus(&clock, vec![reply(Query::Range.frame(33).unwrap(), OK)]);
        let gate = Gate::new();
        assert!(bus.perform(33, Service::Range, &gate).is_err());
        assert!(
            bus.perform(38, Service::SetRange(100), &gate)
                .unwrap_err()
                .contains("归属不明")
        );
        assert_eq!(writes.lock().unwrap().len(), 1);
    }

    #[test]
    fn no_late_query_can_be_attributed_to_another_meter_and_expired_scan_writes_nothing() {
        let clock = ManualClock::default();
        let (mut bus, writes) = sample_bus(
            &clock,
            vec![
                Exchange::expect(Query::Information.frame(33).unwrap()).reply_after(
                    Duration::from_millis(130),
                    [
                        6, 0, 2, 0x80, 11, 0x6a, 1, 0xaa, 0xce, 0x4c, 0x4c, 0x11, 0x7d, 0x30, 0x2f,
                        0xb, 0, 0,
                    ],
                ),
            ],
        );
        let (tx, rx) = unbounded();
        bus.sender = tx;
        let scan = |deadline| Scan {
            sec: Some(0),
            meters: vec![(1, 33), (6, 38)],
            gate: Gate::new(),
            deadline,
        };
        bus.scan(scan(Duration::ZERO));
        let _ = rx.recv().unwrap();
        assert!(writes.lock().unwrap().is_empty());
        bus.scan(scan(Duration::from_secs(1)));
        let GasReply::Readings { values, broken, .. } = rx.recv().unwrap() else {
            panic!()
        };
        assert!(!broken);
        assert!(values[0].value.as_ref().unwrap_err().contains("超时"));
        assert!(values[1].value.as_ref().unwrap_err().contains("归属不明"));
        assert_eq!(writes.lock().unwrap().len(), 1);
    }
}
