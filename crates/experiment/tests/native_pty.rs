//! Exercise the system serial driver with two newly allocated PTYs only.
//! Neither the serial device list nor physical ports are consulted.
#![cfg(target_os = "macos")]
use devices::mfc::{Input, reference_frame};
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

fn gas(mut port: TTYPort, stop: Arc<AtomicBool>) -> thread::JoinHandle<Vec<[u8; 9]>> {
    thread::spawn(move || {
        let mut commands = vec![];
        let mut frame = [0; 9];
        let mut used = 0;
        while !stop.load(Ordering::Acquire) {
            match port.read(&mut frame[used..]) {
                Ok(0) => break,
                Ok(n) => used += n,
                Err(e) if e.kind() == ErrorKind::TimedOut => continue,
                Err(e) => panic!("gas read {e}"),
            }
            if used == 9 {
                commands.push(frame);
                used = 0;
                port.write_all(&[6]).unwrap();
                thread::sleep(Duration::from_millis(4));
                port.write_all(&[6]).unwrap();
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
        meters: vec![Meter::new(1, 38), Meter::new(6, 43)],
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
        .map(|t| reference_frame(t.address, t.code).unwrap())
        .collect::<Vec<_>>();
    assert_eq!(frames, expected);
    assert_eq!(frames[0][0], 38);
    assert_eq!(frames[1][0], 43);
    assert_eq!(
        plan.finish().targets[0].code,
        Meter::new(1, 38).check(Input::Percent(10.)).unwrap().code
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
    assert_eq!(record.series[1].get(72, rows - 1), Some(8192.));
    println!(
        "macOS PTY x2, rows={rows}, main_writes={}, gas_writes={}, data request lag in us p50={} p95={} max={}, minute_flush={saved}",
        requests.len(),
        frames.len(),
        lag[lag.len() / 2],
        lag[lag.len() * 95 / 100],
        lag.last().unwrap()
    );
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
