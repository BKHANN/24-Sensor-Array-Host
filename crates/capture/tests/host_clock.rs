//! Real elapsed time, public API and no serial hardware. This test deliberately
//! uses the same 1 s clock and 900 ms timeout as the application.
use capture::{Command, Connection, Event, Transport, Worker};
use crossbeam_channel::{Sender, bounded};
use std::{
    fs, io, thread,
    time::{Duration, Instant},
};

struct Device(Sender<Instant>);

struct Link {
    sent: Sender<Instant>,
    requests: usize,
    last: Instant,
    cleared: bool,
}

impl Transport for Device {
    fn ports(&mut self) -> io::Result<Vec<String>> {
        Ok(vec!["SIM".into()])
    }

    fn open(&mut self, port: &str, baud: u32) -> io::Result<Box<dyn Connection>> {
        assert_eq!((port, baud), ("SIM", 9600));
        Ok(Box::new(Link {
            sent: self.0.clone(),
            requests: 0,
            last: Instant::now(),
            cleared: false,
        }))
    }
}

impl Connection for Link {
    fn clear_input(&mut self) -> io::Result<()> {
        self.cleared = true;
        Ok(())
    }

    fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
        assert!(self.cleared);
        self.cleared = false;
        assert_eq!(bytes, b"data\r\n");
        self.last = Instant::now();
        self.sent.try_send(self.last).unwrap();
        self.requests += 1;
        Ok(())
    }

    fn read(&mut self, buffer: &mut [u8], timeout: Duration) -> io::Result<usize> {
        match self.requests {
            1 if self.last.elapsed() < Duration::from_millis(320) => {
                thread::sleep(timeout);
                return Err(io::ErrorKind::TimedOut.into());
            }
            2 => {
                thread::sleep(timeout);
                return Err(io::ErrorKind::TimedOut.into());
            }
            _ => {}
        }
        let response = b"1,-2.5,\r\n";
        buffer[..response.len()].copy_from_slice(response);
        Ok(response.len())
    }
}

#[test]
fn host_seconds_do_not_accumulate_a_delayed_response_or_a_timeout() {
    let dir = tempfile::tempdir_in(env!("CARGO_TARGET_TMPDIR")).unwrap();
    let (sent, times) = bounded(16);
    let (wake, events) = bounded(32);
    let mut worker = Worker::spawn_with_transport(
        move || {
            let _ = wake.try_send(());
        },
        Device(sent),
    );
    let next = |worker: &Worker| {
        events
            .recv_timeout(Duration::from_secs(4))
            .expect("worker wake");
        worker.try_recv().expect("wake should follow enqueue")
    };
    worker.try_send(Command::Refresh).unwrap();
    assert_eq!(next(&worker), Event::Ports(vec!["SIM".into()]));
    worker
        .try_send(Command::Open {
            port: "SIM".into(),
            baud: 9600,
        })
        .unwrap();
    assert!(matches!(next(&worker), Event::Opened { baud: 9600, .. }));

    let start = Instant::now();
    worker
        .try_send(Command::Start {
            directory: dir.path().into(),
            name: "clock".into(),
        })
        .unwrap();
    let Event::Started(path) = next(&worker) else {
        panic!("missing output path")
    };
    for index in 1..=3 {
        let Event::Sample { values, warning } = next(&worker) else {
            panic!("expected sample {index}")
        };
        if index == 2 {
            assert_eq!(values, [0., 0.]);
            assert!(warning.unwrap().contains("超时"));
        } else {
            assert_eq!(values, [1., -2.5]);
            assert!(warning.is_none());
        }
    }
    worker.try_send(Command::Close).unwrap();
    assert_eq!(
        next(&worker),
        Event::Saved {
            path: path.clone(),
            rows: 3
        }
    );
    assert_eq!(next(&worker), Event::Stopped);
    assert_eq!(next(&worker), Event::Closed);
    worker.shutdown();
    let offsets: Vec<_> = times.try_iter().map(|t| t.duration_since(start)).collect();
    eprintln!("Host t0 offsets with 320 ms response delay and 900 ms timeout: {offsets:?}");
    assert_eq!(offsets.len(), 3);
    for (i, offset) in offsets.iter().enumerate() {
        let expected = Duration::from_secs(i as u64 + 1);
        assert!(*offset >= expected && *offset <= expected + Duration::from_millis(250));
    }
    let text = fs::read_to_string(path).unwrap();
    assert_eq!(text.matches("1.0,-2.5\r\n").count(), 2);
    assert_eq!(text.matches("0.0,0.0\r\n").count(), 1);
}
