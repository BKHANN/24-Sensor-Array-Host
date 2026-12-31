//! Phase 1 offline acceptance. Never enumerate ports, sleep on wall time, or
//! touch the user's data directory.
use capture::{
    clock::{Clock, ManualClock},
    exchange::{Reader, transact},
    session::{Completion, PowerEvent, Session, Stop},
    sim::{Exchange, FaultWriter, ScriptedPort},
};
use devices::{
    Framing, array24, binary_demo,
    mfc::{self, Ack, AckTracker, Input, Limits},
};
use std::{
    io::{ErrorKind, Write},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};

const SECOND: Duration = Duration::from_secs(1);
fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}
fn frame(value: &str, count: usize) -> String {
    format!("{},\r\n", vec![value; count].join(","))
}

#[test]
fn both_ports_progress_independently_with_a_common_deadline() {
    let board = array24();
    let session = Session::start(Duration::ZERO, true, Ok(()));
    let period = session.period(0).unwrap();
    let token = session.token();
    let primary = ManualClock::default();
    let secondary = ManualClock::default();
    let map = mfc::AddressMap::new(33, &[(1, None), (6, None)]).unwrap();
    let code = Limits::default().encode(Input::Percent(12.0)).unwrap().code;
    let gas = mfc::set_flow_frame(map.address(6).unwrap(), code).unwrap();
    let mut bus = ScriptedPort::new(secondary.clone(), [Exchange::expect(gas)]);
    let port = ScriptedPort::new(
        primary.clone(),
        [
            Exchange::expect(b"data\r\n")
                .reply_after(ms(35), b"23.500,")
                .reply_after(ms(45), frame("1", 31)),
            Exchange::expect(b"status\r\n").reply_after(ms(61), frame("4096", 48)),
        ],
    );
    let mut reader = Reader::new(&board, port);
    std::thread::scope(|scope| {
        let mfc = scope.spawn(|| {
            transact(
                &mut bus,
                &secondary,
                period.end,
                &gas,
                Framing::Fixed(2),
                || token.cancelled(),
            )
        });
        let data = reader
            .query("data", &primary, &period, SECOND, || token.cancelled())
            .unwrap();
        assert_eq!(data.csv[0], "23.500");
        let status = reader
            .query("status", &primary, &period, SECOND, || token.cancelled())
            .unwrap();
        assert_eq!(status.values[0], 1250.);
        assert_eq!(status.values[24], 62.5);
        assert_eq!(mfc.join().unwrap().unwrap_err().kind(), ErrorKind::TimedOut);
    });
    let port = reader.into_connection();
    assert_eq!(port.writes()[0].at, Duration::ZERO);
    assert_eq!(port.writes()[1].at, ms(45));
    assert_eq!(primary.now(), ms(106));
    assert_eq!(secondary.now(), SECOND);
    assert_eq!(bus.writes()[0].bytes[0], 38);
    assert_eq!(bus.writes().len(), 1);
}

#[test]
fn binary_frames_can_contain_lf_and_be_fragmented() {
    let clock = ManualClock::default();
    let device = binary_demo();
    let mut reader = Reader::new(
        &device,
        ScriptedPort::new(
            clock.clone(),
            [Exchange::expect([0xa5, 2])
                .reply_after(ms(1), [0xa5, 2, 10])
                .reply_after(ms(80), [0, 0xad])],
        ),
    );
    let period = Duration::ZERO..SECOND;
    assert_eq!(
        reader
            .query("status", &clock, &period, SECOND, || false)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidInput
    );
    let sample = reader
        .query("diagnose", &clock, &period, SECOND, || false)
        .unwrap();
    assert_eq!(sample.values, [10.]);
    assert_eq!(clock.now(), ms(80));
    assert_eq!(reader.into_connection().writes().len(), 1);
}

#[test]
fn shared_deadline_excludes_the_next_second_and_no_implicit_retry_occurs() {
    let clock = ManualClock::default();
    let device = array24();
    let mut reader = Reader::new(
        &device,
        ScriptedPort::new(
            clock.clone(),
            [
                Exchange::expect(b"data\r\n").reply_after(ms(700), frame("1", 32)),
                Exchange::expect(b"status\r\n").reply_after(ms(300), frame("1", 48)),
            ],
        ),
    );
    let period = Duration::ZERO..SECOND;
    reader
        .query("data", &clock, &period, SECOND, || false)
        .unwrap();
    for _ in 0..2 {
        assert_eq!(
            reader
                .query("status", &clock, &period, SECOND, || false)
                .unwrap_err()
                .kind(),
            ErrorKind::TimedOut
        );
    }
    assert_eq!(clock.now(), SECOND);
    assert_eq!(reader.into_connection().writes().len(), 2);
}

#[test]
fn old_untagged_line_cannot_become_a_new_second_or_taint_a_different_query() {
    let clock = ManualClock::default();
    let device = array24();
    let mut reader = Reader::new(
        &device,
        ScriptedPort::new(
            clock.clone(),
            [
                Exchange::expect(b"data\r\n").reply_after(ms(1010), frame("1", 32)),
                Exchange::expect(b"status\r\n").reply_after(ms(10), frame("0", 48)),
                Exchange::expect(b"data\r\n").reply_after(ms(20), frame("2", 32)),
            ],
        ),
    )
    .with_late_bound(ms(20)); // A guarantee of this simulation, not a hardware timeout.
    assert_eq!(
        reader
            .query("data", &clock, &(Duration::ZERO..SECOND), SECOND, || false)
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
    let period = SECOND..2 * SECOND;
    let err = reader
        .query("data", &clock, &period, SECOND, || false)
        .unwrap_err();
    assert!(err.to_string().contains("归属"));
    clock.advance(ms(15));
    reader
        .query("status", &clock, &period, SECOND, || false)
        .unwrap();
    let fresh = reader
        .query("data", &clock, &period, SECOND, || false)
        .unwrap();
    assert_eq!(fresh.values, [2.0; 32]);
    assert_eq!(reader.into_connection().writes().len(), 3);
}

#[test]
fn same_second_retry_through_a_boxed_connection_does_not_clear_late_guard() {
    let clock = ManualClock::default();
    let board = array24();
    let port: Box<dyn capture::Connection> = Box::new(ScriptedPort::new(
        clock.clone(),
        [
            Exchange::expect(b"data\r\n"),
            Exchange::expect(b"data\r\n").reply_after(ms(10), frame("3", 32)),
        ],
    ));
    let mut reader = Reader::new(&board, port);
    let period = Duration::ZERO..SECOND;
    assert_eq!(
        reader
            .query("data", &clock, &period, ms(100), || false)
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
    let sample = reader
        .query("data", &clock, &period, ms(100), || false)
        .unwrap();
    assert_eq!(sample.values, [3.; 32]);
    clock.advance(ms(890));
    let err = reader
        .query("data", &clock, &(SECOND..2 * SECOND), ms(100), || false)
        .unwrap_err();
    assert!(err.to_string().contains("归属"));
}

#[test]
fn split_ack_after_timeout_cannot_be_claimed_by_another_meter() {
    let clock = ManualClock::default();
    let mut ack = AckTracker::default();
    let a = mfc::set_flow_frame(33, 16384).unwrap();
    let b = mfc::set_flow_frame(38, 49152).unwrap();
    let mut bus = ScriptedPort::new(
        clock.clone(),
        [
            Exchange::expect(a)
                .reply_after(ms(60), [6])
                .reply_after(ms(61), [6]),
            Exchange::expect(b),
        ],
    );
    ack.begin(33).unwrap();
    assert_eq!(
        transact(&mut bus, &clock, ms(50), &a, Framing::Fixed(2), || false)
            .unwrap_err()
            .kind(),
        ErrorKind::TimedOut
    );
    assert_eq!(ack.timeout(), Some(33));
    ack.begin(38).unwrap();
    let bytes = transact(&mut bus, &clock, ms(110), &b, Framing::Fixed(2), || false).unwrap();
    assert_eq!(ack.receive(&bytes), Ack::Unattributed);
    assert_eq!(ack.timeout(), Some(38));
}

#[test]
fn length_byte_can_straddle_reads_and_single_byte_nak_is_diagnostic() {
    let clock = ManualClock::default();
    let req = mfc::Query::Information.frame(38).unwrap();
    let ok = [
        6, 0, 2, 0x80, 11, 0x6a, 1, 0xaa, 0xce, 0x4c, 0x4c, 0x11, 0x7d, 0x30, 0x2f, 0x0b, 0, 0,
    ];
    let set = mfc::set_flow_frame(38, 0xc000).unwrap();
    let mut port = ScriptedPort::new(
        clock.clone(),
        [
            Exchange::expect(&req)
                .reply_after(ms(1), &ok[..4])
                .reply_after(ms(2), &ok[4..5])
                .reply_after(ms(3), &ok[5..]),
            Exchange::expect(&req).reply_after(ms(1), [ok.as_slice(), &[6]].concat()),
            Exchange::expect(set).reply_after(ms(1), [0x16]),
        ],
    );
    let raw = transact(&mut port, &clock, ms(100), &req, mfc::REPLY_FRAME, || false).unwrap();
    assert_eq!(raw, ok);
    assert!(mfc::decode_information(&raw).is_ok());
    assert_eq!(
        transact(&mut port, &clock, ms(100), &req, mfc::REPLY_FRAME, || false)
            .unwrap_err()
            .kind(),
        ErrorKind::InvalidData
    );
    let err = transact(&mut port, &clock, ms(180), &set, Framing::Fixed(2), || {
        false
    })
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::TimedOut);
    assert!(err.to_string().contains("0x16"));
}

#[test]
fn cancellation_before_write_and_during_a_partial_line() {
    let clock = ManualClock::default();
    let mut port = ScriptedPort::new(
        clock.clone(),
        [Exchange::expect(b"data\r\n").reply_after(ms(4), b"1,2")],
    );
    let mut checks = 0;
    let err = transact(
        &mut port,
        &clock,
        SECOND,
        b"data\r\n",
        Framing::Line,
        || {
            checks += 1;
            checks == 2
        },
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Interrupted);
    assert!(port.writes().is_empty());
    let err = transact(
        &mut port,
        &clock,
        SECOND,
        b"data\r\n",
        Framing::Line,
        || clock.now() >= ms(4),
    )
    .unwrap_err();
    assert_eq!(err.kind(), ErrorKind::Interrupted);
    assert_eq!(clock.now(), ms(4));
}

struct Lease(Arc<AtomicUsize>);
impl Drop for Lease {
    fn drop(&mut self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[test]
fn refusal_is_a_warning_and_sleep_cancels_only_the_matching_session_once() {
    let mut session = Session::<()>::start(ms(20), false, Err("denied".into()));
    let token = session.token();
    let old = Session::start(Duration::ZERO, false, Ok(())).token();
    assert_eq!(session.warning(), Some("denied"));
    assert_eq!(session.period(1), Some(ms(1020)..ms(2020)));
    assert!(!session.power(&token, PowerEvent::DisplayOff));
    assert!(!session.power(&old, PowerEvent::ResumedFromSleep));
    assert!(!token.cancelled());
    assert!(session.power(&token, PowerEvent::ResumedFromSleep));
    assert!(token.cancelled());
    assert!(!session.power(&token, PowerEvent::ResumedFromSleep));
    assert!(!session.stop(Stop::Requested));
    assert_eq!(session.stop_reason(), Some(Stop::SleepInterrupted));
    assert!(session.period(2).is_none());
}

#[test]
fn disk_failure_stops_both_ports_but_lease_lasts_until_both_results() {
    for (first, last) in [
        (Completion::Devices, Completion::Archive),
        (Completion::Archive, Completion::Devices),
    ] {
        let releases = Arc::new(AtomicUsize::new(0));
        let mut session = Session::start(Duration::ZERO, true, Ok(Lease(releases.clone())));
        let mut file = FaultWriter::default().fail_after(4);
        if file.write_all(b"abcdef").is_err() {
            session.stop(Stop::StorageFailure);
        }
        assert!(session.token().cancelled());
        assert_eq!(file.bytes(), b"abcd");
        session.finished(first);
        session.finished(first);
        assert_eq!(releases.load(Ordering::SeqCst), 0);
        session.finished(last);
        assert_eq!(releases.load(Ordering::SeqCst), 1);
        assert!(session.warning().is_none());
        drop(session);
        assert_eq!(releases.load(Ordering::SeqCst), 1);
    }
    let releases = Arc::new(AtomicUsize::new(0));
    let mut standalone = Session::start(Duration::ZERO, false, Ok(Lease(releases.clone())));
    standalone.stop(Stop::Completed);
    standalone.finished(Completion::Archive);
    assert_eq!(releases.load(Ordering::SeqCst), 1);
}
