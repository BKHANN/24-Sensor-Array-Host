use super::*;
use std::{
    collections::VecDeque,
    fs, io,
    path::{Path, PathBuf},
};

const WAIT: Duration = Duration::from_secs(3);
const FAST: Timing = Timing {
    period: Duration::from_millis(100),
    timeout: Duration::from_millis(25),
};

/// A scripted device. Each write advances one response. Clear discards
/// any stale bytes and read splits even valid replies into short fragments.
struct Fake {
    responses: VecDeque<Vec<u8>>,
    requests: Sender<Instant>,
}

impl Transport for Fake {
    fn ports(&mut self) -> io::Result<Vec<String>> {
        Ok(vec![])
    }

    fn open(&mut self, port: &str, baud: u32) -> io::Result<Box<dyn Connection>> {
        if port != "SIM" || baud != 115200 {
            return Err(io::ErrorKind::NotFound.into());
        }
        Ok(Box::new(FakePort {
            responses: std::mem::take(&mut self.responses),
            requests: self.requests.clone(),
            cleared: false,
            frame: Some(b"999,999\r\n".to_vec()),
            offset: 0,
        }))
    }
}

struct FakePort {
    responses: VecDeque<Vec<u8>>,
    requests: Sender<Instant>,
    cleared: bool,
    frame: Option<Vec<u8>>,
    offset: usize,
}

impl Connection for FakePort {
    fn clear_input(&mut self) -> io::Result<()> {
        self.frame = None;
        self.cleared = true;
        Ok(())
    }

    fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
        if !self.cleared || data != b"data\r\n" {
            return Err(io::Error::other("wrong request or missing clear"));
        }
        self.requests.try_send(Instant::now()).unwrap();
        self.cleared = false;
        self.frame = self.responses.pop_front();
        self.offset = 0;
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8], _: Duration) -> io::Result<usize> {
        let frame = self.frame.as_ref().ok_or(io::ErrorKind::BrokenPipe)?;
        let bytes = &frame[self.offset..];
        if bytes.is_empty() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let n = bytes.len().min(buffer.len()).min(4);
        buffer[..n].copy_from_slice(&bytes[..n]);
        self.offset += n;
        Ok(n)
    }
}

struct TestApp {
    worker: Worker,
    wakes: Receiver<()>,
    requests: Receiver<Instant>,
    directory: tempfile::TempDir,
}

impl TestApp {
    fn new(frames: &[&[u8]]) -> Self {
        Self::with_timing(frames, FAST)
    }

    fn with_timing(frames: &[&[u8]], timing: Timing) -> Self {
        Self::with_ticks(frames, timing, at)
    }

    // Disk tests drive one sample at a time. Neither fsync nor the test
    // thread's wake-up is guaranteed to fit between two 100 ms alarms.
    fn stepped(frames: &[&[u8]]) -> (Sender<Instant>, Self) {
        let (advance, ticks) = bounded(1);
        let timing = Timing {
            period: WAIT,
            ..DEVICE
        };
        (
            advance,
            Self::with_ticks(frames, timing, move |_| ticks.clone()),
        )
    }

    fn with_ticks(
        frames: &[&[u8]],
        timing: Timing,
        tick_at: impl Fn(Instant) -> Receiver<Instant> + Send + 'static,
    ) -> Self {
        let (tx, requests) = bounded(1024);
        let (wake, wakes) = bounded(1);
        let fake = Fake {
            responses: frames.iter().map(|v| v.to_vec()).collect(),
            requests: tx,
        };
        Self {
            worker: Worker::start(
                move || {
                    let _ = wake.try_send(());
                },
                fake,
                timing,
                tick_at,
            ),
            wakes,
            requests,
            directory: crate::test_directory(),
        }
    }

    fn send(&self, command: Command) {
        self.worker.try_send(command).unwrap();
    }

    fn event(&self) -> Event {
        let deadline = Instant::now() + WAIT;
        loop {
            if let Some(event) = self.worker.try_recv() {
                return event;
            }
            self.wakes.recv_deadline(deadline).unwrap();
        }
    }

    fn open(&self) {
        self.send(Command::Open {
            port: "SIM".into(),
            baud: 115200,
        });
        assert_eq!(
            self.event(),
            Event::Opened {
                port: "SIM".into(),
                baud: 115200
            }
        );
    }

    fn start_command(&self) -> Command {
        Command::Start {
            directory: self.directory.path().to_owned(),
            name: "测试".into(),
        }
    }

    fn start(&self) -> PathBuf {
        self.send(self.start_command());
        let Event::Started(path) = self.event() else {
            panic!("Start failed")
        };
        path
    }

    fn sample(&self, expected: &[f64]) {
        assert_eq!(
            self.event(),
            Event::Sample {
                values: expected.to_vec(),
                warning: None
            }
        );
    }

    fn saved(&self, path: &Path, rows: u64) {
        assert_eq!(
            self.event(),
            Event::Saved {
                path: path.to_owned(),
                rows
            }
        );
    }
}

#[test]
fn disconnected_refresh_open_failure_and_bad_paths_do_not_enable_recording() {
    let app = TestApp::new(&[]);
    app.send(Command::Refresh);
    assert_eq!(app.event(), Event::Ports(vec![]));
    for (port, baud) in [("unknown", 115200), ("", 115200), ("SIM", 123)] {
        app.send(Command::Open {
            port: port.into(),
            baud,
        });
        assert!(matches!(app.event(), Event::Error(_)));
        app.send(app.start_command());
        assert!(matches!(app.event(), Event::Error(s) if s.contains("串口未打开")));
    }
    app.open();
    for command in [
        Command::Stop,
        Command::SetSaveInterval(Duration::ZERO),
        Command::Start {
            directory: app.directory.path().to_owned(),
            name: "../outside".into(),
        },
        Command::Open {
            port: "SIM".into(),
            baud: 115200,
        },
    ] {
        app.send(command);
        assert!(matches!(app.event(), Event::Error(_)));
    }
    assert!(app.requests.is_empty());
    assert_eq!(fs::read_dir(app.directory.path()).unwrap().count(), 0);
    app.send(Command::Close);
    assert_eq!(app.event(), Event::Closed);
}

#[test]
fn smoke_bad_first_frames_zero_fill_recovery_and_disconnect() {
    let oversized = vec![b'1'; 16 * 1024 + 64];
    let app = TestApp::new(&[
        b"\xff\xfe\r\n",
        b"\xff\xfe\r\n",
        b"",
        b"3,4",
        b"1.1,2.2,\r\n123,456\r\n",
        b"",
        b"",
        b"\xff\xfe\r\n",
        b"abc,def\r\n",
        b"9.9\r\n",
        b"1,2,3\r\n",
        b"\r\n",
        b"6,7",
        b"nan,2\r\n",
        &oversized,
        b"3.3,4.4\r\n",
    ]);
    app.open();
    let path = app.start();
    for issue in ["解码失败", "解码失败", "超时", "不完整"] {
        assert!(matches!(app.event(), Event::Warning(s) if s.contains(issue)));
    }
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    app.sample(&[1.1, 2.2]);
    for issue in [
        "超时",
        "超时",
        "解码失败",
        "解析失败",
        "列数",
        "列数",
        "空数据帧",
        "不完整",
        "解析失败",
        "过长",
    ] {
        let Event::Sample {
            values,
            warning: Some(warning),
        } = app.event()
        else {
            panic!("expected a substituted frame");
        };
        assert_eq!(values, [0.0, 0.0]);
        assert!(warning.contains(issue), "{warning}");
        assert!(warning.contains("按0.0记录"));
        assert!(!warning.contains('\n'));
    }
    app.sample(&[3.3, 4.4]);
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    assert!(matches!(app.event(), Event::Error(s) if s.contains("串口读写错误")));
    app.saved(&path, 12);
    assert_eq!(app.event(), Event::Stopped);
    assert_eq!(app.event(), Event::Closed);
    let csv = fs::read_to_string(path).unwrap();
    assert!(csv.starts_with("Time,data1,data2\r\n"));
    assert_eq!(csv.matches(",0.0,0.0\r\n").count(), 10);
    assert!(csv.ends_with(",3.3,4.4\r\n"));
    assert_eq!(csv.lines().count(), 13);
    for line in csv.lines().skip(1) {
        chrono::NaiveDateTime::parse_from_str(&line[..19], "%Y/%m/%d %H:%M:%S").unwrap();
    }
    app.open();
    app.send(Command::Close);
    assert_eq!(app.event(), Event::Closed);
}

#[test]
fn restart_resets_header_and_close_flushes_the_new_session_first() {
    let app = TestApp::new(&[b"1,2\r\n", b"x\r\n", b"3.5\r\n"]);
    app.open();
    let first = app.start();
    app.sample(&[1., 2.]);
    app.send(Command::Stop);
    app.saved(&first, 1);
    assert_eq!(app.event(), Event::Stopped);
    let second = app.start();
    assert_ne!(first, second);
    assert!(matches!(app.event(), Event::Warning(_)));
    app.sample(&[3.5]);
    app.send(Command::Close);
    app.saved(&second, 1);
    assert_eq!(app.event(), Event::Stopped);
    assert_eq!(app.event(), Event::Closed);
    let first = fs::read_to_string(first).unwrap();
    let second = fs::read_to_string(second).unwrap();
    assert!(first.starts_with("Time,data1,data2\r\n"));
    assert!(first.ends_with(",1.0,2.0\r\n"));
    assert!(second.starts_with("Time,data1\r\n"));
    assert!(second.ends_with(",3.5\r\n"));
    assert_eq!(second.lines().count(), 2);
}

#[test]
fn no_valid_frame_means_no_header_and_no_false_save_confirmation() {
    let app = TestApp::new(&[b"bad\r\n", b"bad\r\n"]);
    app.open();
    let path = app.start();
    assert!(matches!(app.event(), Event::Warning(_)));
    app.send(Command::Shutdown);
    assert_eq!(app.event(), Event::Stopped);
    assert_eq!(app.event(), Event::Closed);
    assert!(fs::read(path).unwrap().is_empty());
}

#[test]
fn interval_changes_save_pending_rows_then_stop_only_flushes_the_tail() {
    let (tick, app) = TestApp::stepped(&[b"1\r\n", b"2\r\n", b"3\r\n"]);
    app.send(Command::SetSaveInterval(Duration::from_secs(300)));
    app.open();
    let path = app.start();
    tick.send(Instant::now()).unwrap();
    app.sample(&[1.]);
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    app.send(Command::SetSaveInterval(Duration::from_millis(50)));
    app.saved(&path, 1);
    let first = fs::read_to_string(&path).unwrap();
    assert!(first.ends_with(",1.0\r\n"));
    app.send(Command::SetSaveInterval(Duration::from_secs(60)));
    // A reply to the next command proves the interval change was forwarded
    // to the writer before submitting any more rows.
    app.send(Command::Refresh);
    assert_eq!(app.event(), Event::Ports(vec![]));
    tick.send(Instant::now()).unwrap();
    app.sample(&[2.]);
    tick.send(Instant::now()).unwrap();
    app.sample(&[3.]);
    assert_eq!(fs::read_to_string(&path).unwrap(), first);
    app.send(Command::Stop);
    app.saved(&path, 3);
    assert_eq!(app.event(), Event::Stopped);
    let complete = fs::read_to_string(path).unwrap();
    assert!(complete.starts_with(&first));
    assert_eq!(complete.lines().count(), 4);
}

#[test]
fn disk_error_reports_the_recovery_path_and_keeps_the_port_open() {
    let (tick, app) = TestApp::stepped(&[b"1\r\n"]);
    app.open();
    let path = app.start();
    tick.send(Instant::now()).unwrap();
    app.sample(&[1.]);
    fs::write(&path, "modified").unwrap();
    app.send(Command::Stop);
    assert!(
        matches!(app.event(), Event::Error(s) if s.contains("写入失败") && !s.contains("已保存"))
    );
    assert!(
        matches!(app.event(), Event::Error(s) if s.contains("_recovery.csv") && s.contains("1 行"))
    );
    assert_eq!(app.event(), Event::Stopped);
    assert_eq!(fs::read_to_string(path).unwrap(), "modified");
    app.send(Command::Close);
    assert_eq!(app.event(), Event::Closed);
}

#[test]
fn shutdown_interrupts_missing_response_and_still_saves_the_last_complete_frame() {
    let mut app = TestApp::with_timing(
        &[b"1\r\n", b""],
        Timing {
            period: Duration::from_millis(100),
            ..DEVICE
        },
    );
    app.open();
    let path = app.start();
    app.sample(&[1.]);
    app.requests.recv_timeout(WAIT).unwrap();
    app.requests.recv_timeout(WAIT).unwrap();
    thread::sleep(Duration::from_millis(10));
    let start = Instant::now();
    app.worker.shutdown();
    let elapsed = start.elapsed();
    eprintln!("Shutdown with an unanswered request and CSV tail: {elapsed:?}");
    // This includes sync_data. Leave margin for slower local file systems
    // while still detecting a full uninterruptible 900 ms read.
    assert!(elapsed < Duration::from_millis(800));
    app.saved(&path, 1);
    assert_eq!(app.event(), Event::Stopped);
    assert_eq!(app.event(), Event::Closed);
    assert!(app.worker.try_send(Command::Refresh).is_err());
    assert!(fs::read_to_string(path).unwrap().ends_with(",1.0\r\n"));
    app.worker.shutdown(); // idempotent
}

#[test]
fn shutdown_bypasses_control_backpressure_and_still_flushes() {
    let app = TestApp::new(&[b"9\r\n", b"10\r\n"]);
    app.open();
    let path = app.start();
    app.sample(&[9.]);
    let until = Instant::now() + WAIT;
    while !app.worker.events.lock().unwrap().backpressure() {
        assert!(Instant::now() < until);
        let _ = app.worker.try_send(Command::Refresh);
        if app.worker.commands.is_full() {
            thread::sleep(Duration::from_millis(1));
        }
    }
    while app.worker.try_send(Command::Refresh).is_ok() {}
    assert!(
        app.worker
            .try_send(Command::Refresh)
            .unwrap_err()
            .contains("已满")
    );
    let (done, finished) = bounded(1);
    let mut worker = app.worker;
    let start = Instant::now();
    let handle = thread::spawn(move || {
        worker.shutdown();
        done.send(()).unwrap();
    });
    finished
        .recv_timeout(WAIT)
        .expect("shutdown blocked by full queues");
    handle.join().unwrap();
    eprintln!("Shutdown under control backpressure: {:?}", start.elapsed());
    assert!(fs::read_to_string(path).unwrap().contains(",9.0\r\n"));
}

#[test]
fn hidden_window_does_not_pause_serial_or_periodic_saves() {
    const N: usize = 192;
    let mut frames = vec![b"1,2,3,4,5,6,7,8,9,10\r\n".as_slice(); N];
    frames.push(b""); // wait here while closing
    let mut app = TestApp::with_timing(
        &frames,
        Timing {
            period: Duration::from_millis(20),
            ..DEVICE
        },
    );
    app.open();
    app.send(Command::SetSaveInterval(Duration::from_millis(100)));
    let path = app.start();
    // No UI event consumption at all until after the worker has shut down.
    for _ in 0..=N {
        app.requests
            .recv_timeout(WAIT)
            .expect("device stopped while hidden");
    }
    app.worker.shutdown();
    let mut samples = 0;
    let mut saves = 0;
    let mut persisted = 0;
    let mut final_events = Vec::new();
    while let Some(event) = app.worker.try_recv() {
        match event {
            Event::Sample {
                values,
                warning: None,
            } => {
                assert_eq!(values.len(), 10);
                samples += 1;
            }
            Event::Saved { rows, .. } => {
                assert!(rows <= samples && rows > persisted);
                persisted = rows;
                saves += 1;
            }
            other => final_events.push(other),
        }
    }
    assert_eq!(samples, N as u64);
    assert_eq!(persisted, samples);
    assert!(saves >= 2);
    assert_eq!(final_events, [Event::Stopped, Event::Closed]);
    let csv = fs::read_to_string(path).unwrap();
    assert_eq!(csv.lines().count(), N + 1);
    assert_eq!(csv.matches(",9.0,10.0\r\n").count(), N);
}

#[test]
fn final_save_errors_remain_readable_after_shutdown_under_backpressure() {
    let mut app = TestApp::with_timing(
        &[b"1\r\n", b""],
        Timing {
            period: Duration::from_millis(120),
            ..DEVICE
        },
    );
    app.open();
    let path = app.start();
    app.sample(&[1.]);
    fs::write(&path, b"modified").unwrap();
    let until = Instant::now() + WAIT;
    while !app.worker.events.lock().unwrap().backpressure() {
        assert!(Instant::now() < until);
        if app.worker.try_send(Command::Refresh).is_err() {
            thread::sleep(Duration::from_millis(1));
        }
    }
    app.worker.shutdown();
    let remaining: Vec<_> = std::iter::from_fn(|| app.worker.try_recv())
        .filter(|event| !matches!(event, Event::Ports(_)))
        .collect();
    assert!(matches!(remaining.as_slice(), [
        Event::Error(first), Event::Error(second), Event::Stopped, Event::Closed
    ] if first.contains("写入失败") && second.contains("_recovery.csv")));
}

#[test]
fn an_expired_alarm_does_not_send_a_burst_after_host_suspension() {
    let dir = crate::test_directory();
    let (sent, times) = bounded(8);
    let (pause, resume) = bounded(1);
    let (started, ready) = bounded(1);
    let fake = Fake {
        responses: VecDeque::from([b"1\r\n".to_vec(), b"2\r\n".to_vec()]),
        requests: sent,
    };
    // Pause the worker after publishing Started, before its first timer.
    let counter = std::sync::atomic::AtomicUsize::new(0);
    let mut worker = Worker::start(
        move || {
            if counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed) == 1 {
                started.send(()).unwrap();
                resume.recv_timeout(WAIT).unwrap();
            }
        },
        fake,
        Timing {
            period: Duration::from_millis(100),
            ..FAST
        },
        at,
    );
    worker
        .try_send(Command::Open {
            port: "SIM".into(),
            baud: 115200,
        })
        .unwrap();
    let start = Instant::now();
    worker
        .try_send(Command::Start {
            directory: dir.path().into(),
            name: "paused".into(),
        })
        .unwrap();
    ready.recv_timeout(WAIT).unwrap();
    thread::sleep(Duration::from_millis(340).saturating_sub(start.elapsed()));
    pause.send(()).unwrap();
    let first = times.recv_timeout(WAIT).unwrap();
    let second = times.recv_timeout(WAIT).unwrap();
    assert!(first.duration_since(start) >= Duration::from_millis(400));
    assert!(second.duration_since(start) >= Duration::from_millis(500));
    worker.shutdown();
}

#[test]
fn schedule_is_anchored_skips_missed_periods_and_never_catches_up() {
    let start = Instant::now();
    let period = DEVICE.period;
    let mut due = next_after(start, start, period);
    for (elapsed_ms, next_ms) in [
        (1_187, 2_000),
        (2_900, 3_000),
        (3_952, 4_000),
        (4_999, 5_000),
        (6_000, 7_000),
        (18_521, 19_000),
        (123_456_789, 123_457_000),
    ] {
        let now = start + Duration::from_millis(elapsed_ms);
        due = next_after(due, now, period);
        assert_eq!(due.duration_since(start), Duration::from_millis(next_ms));
        assert!(due > now && due.duration_since(now) <= period);
    }
}
