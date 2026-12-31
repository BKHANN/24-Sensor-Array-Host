//! Exercise the system serial driver with two newly allocated PTYs only.
//! Neither the serial device list nor physical ports are consulted.
#![cfg(target_os = "macos")]
use devices::mfc::{Input, set_flow_frame};
use experiment::{
    Action, Engine, Heat, Notice, Outcome, Port, Recipe, Role, Start, replay,
    script::{Draft, Meter},
};
use serialport::{SerialPort, TTYPort};
use std::{
    io::{ErrorKind, Read, Write},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

fn wait(engine: &Engine, secs: u64, ready: impl Fn(&Notice) -> bool) -> Notice {
    let limit = Instant::now() + Duration::from_secs(secs);
    loop {
        let e = engine
            .recv(limit.saturating_duration_since(Instant::now()))
            .expect("serial operation timed out");
        if let Notice::Error(msg) | Notice::Rejected(msg) | Notice::Blocked(_, msg) = &e {
            panic!("device error {msg}")
        }
        if ready(&e) {
            return e;
        }
    }
}

fn connect(engine: &Engine, role: Role) -> TTYPort {
    let (master, slave) = TTYPort::pair().unwrap();
    let name = slave.name().unwrap();
    assert!(name.starts_with("/dev/ttys"));
    drop(slave);
    engine
        .send(Action::Connect(role, Port { name, baud: 115200 }))
        .unwrap();
    wait(
        engine,
        4,
        |e| matches!(e,Notice::Link(r,Some(_)) if *r==role),
    );
    master
}

fn board(mut port: TTYPort, stop: Arc<AtomicBool>) -> thread::JoinHandle<Vec<(Instant, Vec<u8>)>> {
    thread::spawn(move || {
        let mut commands = vec![];
        let mut line = vec![];
        let mut reads = 0;
        let mut bytes = [0; 256];
        while !stop.load(Ordering::Acquire) {
            let n = match port.read(&mut bytes) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::TimedOut => continue,
                Err(e) => panic!("board read {e}"),
            };
            for &b in &bytes[..n] {
                line.push(b);
                if b != b'\n' {
                    continue;
                }
                let req = std::mem::take(&mut line);
                commands.push((Instant::now(), req.clone()));
                let reply = match req.as_slice() {
                    b"data\r\n" => {
                        reads += 1;
                        match reads {
                            // The read-only test succeeds, then the first
                            // acquisition frame is malformed and needs retry.
                            2 => "1,2,3,\r\n".into(),
                            n => format!(
                                "{}{}\r\n",
                                (1..=32)
                                    .map(|k| k.to_string())
                                    .collect::<Vec<_>>()
                                    .join(","),
                                if n % 2 == 0 { "," } else { "" }
                            ),
                        }
                    }
                    b"status\r\n" => {
                        format!("{}{}\r\n", "8192,".repeat(24), ["4096"; 24].join(","))
                    }
                    _ => {
                        assert_eq!(req, format!("{}voltage\r\n", "0,".repeat(24)).as_bytes());
                        continue;
                    }
                };
                let (a, b) = reply.as_bytes().split_at(4);
                port.write_all(a).unwrap();
                thread::sleep(Duration::from_millis(3));
                port.write_all(b).unwrap();
            }
        }
        commands
    })
}

fn gas(mut port: TTYPort, stop: Arc<AtomicBool>) -> thread::JoinHandle<Vec<Vec<u8>>> {
    thread::spawn(move || {
        let mut commands = vec![];
        let mut frame = Vec::new();
        let mut buf = [0u8; 64];
        while !stop.load(Ordering::Acquire) {
            let n = match port.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == ErrorKind::TimedOut => continue,
                Err(e) => panic!("gas read {e}"),
            };
            for &b in &buf[..n] {
                frame.push(b);
                if frame.len() < 4 || frame.len() != 6 + usize::from(frame[3]) {
                    continue;
                }
                assert!(matches!(frame[0], 33 | 38));
                let reply = if frame[2] == 0x81 {
                    assert_eq!(&frame[1..7], &[2, 0x81, 5, 0x69, 1, 0xa4]);
                    vec![6, 6]
                } else {
                    assert_eq!(&frame[1..], &[2, 0x80, 3, 0x6a, 1, 0xaa, 0, 0x9a]);
                    // First meter replies with the supplied trace, the second
                    // with 100% to exercise codes above the signed i16 limit.
                    let mut bytes = vec![
                        6, 0, 2, 0x80, 11, 0x6a, 1, 0xaa, 0xce, 0x4c, 0x4c, 0x11, 0x7d, 0x30, 0x2f,
                        0x0b, 0, 0,
                    ];
                    if frame[0] == 38 {
                        bytes[8..10].copy_from_slice(&[0, 0xc0]);
                        bytes[17] = 0xa6;
                    }
                    bytes
                };
                commands.push(std::mem::take(&mut frame));
                port.write_all(&reply[..1]).unwrap();
                thread::sleep(Duration::from_millis(3));
                port.write_all(&reply[1..]).unwrap();
            }
        }
        commands
    })
}

fn run(regular: u64, extra: u64) {
    let tmp = tempfile::tempdir().unwrap();
    let mut engine = Engine::new(Arc::new(devices::array24()), false, |_| {});
    let cancel = Arc::new(AtomicBool::new(false));
    let board = board(connect(&engine, Role::Board), cancel.clone());
    let bus = gas(connect(&engine, Role::Gas), cancel.clone());
    engine.send(Action::ReadOnly).unwrap();
    let Notice::Test(test) = wait(&engine, 3, |e| matches!(e, Notice::Test(_))) else {
        unreachable!()
    };
    assert_eq!(test.len(), 2);
    assert!(test.iter().all(|s| s.contains("有效")));
    engine
        .send(Action::Heat(Heat {
            power: false,
            limit_mw: 500,
            values: vec!["0".to_string(); 24],
        }))
        .unwrap();
    assert!(matches!(
        wait(&engine, 3, |e| matches!(e, Notice::Heat(_))),
        Notice::Heat(Ok(_))
    ));
    let text = format!(
        "MFC_number, 2\r\n0, 双口联动\r\nTime(s),{regular}\r\nMFC6,012.00\r\nMFC1,005.00\r\nend, Finish\r\nTime(s),1\r\nMFC1,010.00\r\nMFC6,000.00\r\n"
    );
    let recipe = Recipe {
        draft: Draft::parse(&text).unwrap(),
        source: "PTY.txt".into(),
        modified: false,
        meters: vec![Meter::new(1, 33), Meter::new(6, 38)],
        extra,
    };
    let plan = recipe.plan().unwrap();
    let rows = plan.total();
    engine
        .send(Action::Start(Start {
            root: tmp.path().join("测试 串口"),
            name: "虚拟设备".into(),
            interval: 60,
            recipe: Some(recipe),
        }))
        .unwrap();
    let Notice::Started { dir, origin, .. } =
        wait(&engine, 4, |e| matches!(e, Notice::Started { .. }))
    else {
        unreachable!()
    };
    let mut saved = false;
    let mut next = 0;
    let limit = origin + Duration::from_secs(rows + 6);
    let info = loop {
        match engine
            .recv(limit.saturating_duration_since(Instant::now()))
            .expect("no end notice")
        {
            Notice::Ended(m) => break m,
            Notice::Sample(p) => {
                assert_eq!(p.sec, next);
                next += 1;
                assert_eq!(p.value(0, 31), Some(32.));
                assert_eq!(p.value(1, 48), Some(156.25));
            }
            Notice::Saved(files) if files.iter().all(|p| p.confirmed == 60) => {
                saved = true;
            }
            Notice::Error(e) => panic!("{e}"),
            _ => (),
        }
    };
    cancel.store(true, Ordering::Release);
    let requests = board.join().unwrap();
    let frames = bus.join().unwrap();
    engine.shutdown();
    assert_eq!(info.outcome, Outcome::Completed, "{info:?}");
    assert_eq!(info.frontier.complete, Some(rows - 1));
    assert!(info.clean() && info.initial_heat.is_some());
    if rows > 60 {
        assert!(saved);
    }
    assert_eq!(next, rows);
    assert_eq!(
        info.events.iter().filter(|e| e.kind == "重发成功").count(),
        1
    );
    let expected = plan
        .steps
        .iter()
        .flat_map(|s| s.targets.iter())
        .map(|t| set_flow_frame(t.address, t.code).unwrap())
        .collect::<Vec<_>>();
    let writes = frames
        .iter()
        .filter(|p| p[2] == 0x81)
        .cloned()
        .collect::<Vec<_>>();
    assert_eq!(writes, expected);
    assert_eq!(writes[0][0], 33);
    assert_eq!(writes[1][0], 38);
    let read_addresses = frames
        .iter()
        .filter(|p| p[2] == 0x80)
        .map(|p| p[0])
        .collect::<Vec<_>>();
    assert_eq!(read_addresses, [33, 38].repeat(rows as usize));
    assert_eq!(
        plan.finish().targets[0].code,
        Meter::new(1, 33).check(Input::Percent(10.)).unwrap().code
    );
    assert_eq!(requests.len(), 4 + 2 * rows as usize);
    assert_eq!(requests[3].1, b"data\r\n");
    assert_eq!(requests[4].1, b"status\r\n");
    assert_eq!(requests[5].1, b"data\r\n");
    let mut lag = vec![];
    for k in 0..rows as usize {
        let n = if k == 0 { 3 } else { 4 + k * 2 };
        let expected = origin + Duration::from_secs(k as u64);
        assert_eq!(requests[n].1, b"data\r\n");
        assert_eq!(requests[n + 1].1, b"status\r\n");
        assert!(requests[n].0 >= expected && requests[n + 1].0 < expected + Duration::from_secs(1));
        lag.push(requests[n].0.duration_since(expected).as_micros());
    }
    lag.sort_unstable();
    let record = replay::open(&dir).unwrap();
    assert!(record.entry.issues.is_empty(), "{:?}", record.entry.issues);
    assert_eq!(record.series[0].end(), rows);
    for sec in 0..rows {
        assert_eq!(record.gas[0].get(1, sec), Some(20.007324));
        assert_eq!(record.gas[1].get(0, sec), Some(100.));
    }
    assert_eq!(record.series[1].get(72, rows - 1), Some(8192.));
    println!(
        "macOS PTY x2, rows={rows}, main_writes={}, gas_writes={}, measurements={}, data request lag in us p50={} p95={} max={}, minute_flush={saved}",
        requests.len(),
        writes.len(),
        read_addresses.len(),
        lag[lag.len() / 2],
        lag[lag.len() * 95 / 100],
        lag.last().unwrap()
    );
}

#[test]
fn red_meter_pty_distinguishes_received_16_from_transmitted_checksum() {
    use experiment::{Batch, Receipt, Service, ServiceData};
    let mut engine = Engine::new(Arc::new(devices::array24()), false, |_| {});
    let mut port = connect(&engine, Role::Gas);
    port.set_timeout(Duration::from_secs(2)).unwrap();
    // Independent byte strings, including the checksum and split replies.
    let exchange = |port: &mut TTYPort, tx: &[u8], rx: &[u8]| {
        let mut got = vec![0; tx.len()];
        port.read_exact(&mut got).unwrap();
        println!("TX {got:02X?}   RX {rx:02X?}");
        assert_eq!(got, tx);
        port.write_all(&rx[..1]).unwrap();
        if rx.len() > 1 {
            thread::sleep(Duration::from_millis(2));
            port.write_all(&rx[1..]).unwrap();
        }
    };
    let ok = [6, 0, 2, 0x80, 5, 0xa2, 0, 0xa2, 0x4f, 0x4b, 0, 0x65];
    engine
        .send(Action::Service(Meter::new(1, 33), Service::SetRange(100)))
        .unwrap();
    exchange(
        &mut port,
        &[
            0x21, 2, 0x80, 13, 0xa2, 0, 0xa2, 0x27, 0x21, 0x2b, 0x52, 0x45, 0x56, 0x45, 0x52, 0x53,
            0x45, 0, 0x62,
        ],
        &ok,
    );
    exchange(
        &mut port,
        &[
            0x21, 2, 0x80, 9, 0xa2, 0, 0xa2, 0x41, 0x49, 0x46, 0x31, 0x30, 0x30, 0, 0x30,
        ],
        &ok,
    );
    exchange(
        &mut port,
        &[0x21, 2, 0x80, 6, 0xa2, 0, 0xa2, 0x52, 0x49, 0x56, 0, 0xbd],
        &[
            6, 0, 2, 0x80, 10, 0xa2, 0, 0xa2, 0x31, 0x2c, 0x31, 0x30, 0x30, 0x2c, 0x42, 0, 0x2c,
        ],
    );
    let Notice::Serviced(r) = wait(&engine, 3, |n| matches!(n, Notice::Serviced(_))) else {
        unreachable!()
    };
    assert!(matches!(r.result, Ok(ServiceData::Range(v)) if v.value == 100.));

    let set = |pct| {
        engine
            .send(Action::Manual(vec![(
                Meter::new(6, 38),
                Input::Percent(pct),
            )]))
            .unwrap()
    };
    let delivery = || {
        let Notice::GasDone(Batch::Manual, rows) =
            wait(&engine, 3, |n| matches!(n, Notice::GasDone(..)))
        else {
            unreachable!()
        };
        assert_eq!(rows.len(), 1);
        rows.into_iter().next().unwrap()
    };
    set(100.);
    exchange(
        &mut port,
        &[0x26, 2, 0x81, 5, 0x69, 1, 0xa4, 0, 0xc0, 0, 0x56],
        &[6, 6],
    );
    assert_eq!(delivery().status, Receipt::Confirmed);
    set(50.);
    for _ in 0..2 {
        exchange(
            &mut port,
            &[0x26, 2, 0x81, 5, 0x69, 1, 0xa4, 0, 0x80, 0, 0x16],
            &[0x16],
        );
    }
    let reply = delivery();
    assert_eq!(reply.status, Receipt::Unconfirmed);
    assert_eq!(reply.attempts, 2);
    assert!(reply.message.contains("0x16"), "{}", reply.message);
    engine.shutdown();
}

#[test]
fn two_native_ports_retries_and_normal_end() {
    run(1, 1)
}

#[test]
#[ignore = "63 second native timing and automatic save test"]
fn two_native_ports_over_a_minute() {
    run(60, 2)
}
