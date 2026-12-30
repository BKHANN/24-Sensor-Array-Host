use crate::{
    Event,
    csv::{Batch, Csv},
    next_after,
};
use chrono::{DateTime, Local};
use crossbeam_channel::{Receiver, RecvTimeoutError, Sender, bounded};
use std::{
    io,
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

pub(crate) const DEFAULT_INTERVAL: Duration = Duration::from_secs(60);
pub(crate) const MAX_INTERVAL: Duration = Duration::from_secs(300);
// In addition to the current batch, absorb more than two complete 5 min
// periods at 1 Hz during a stalled disk operation. Stop before losing a row.
const CAPACITY: usize = 640;

pub(crate) enum Input {
    Row(DateTime<Local>, Vec<f64>),
    Interval(Duration),
}

pub(crate) struct Recorder {
    input: Sender<Input>,
    pub reports: Receiver<Event>,
    thread: JoinHandle<()>,
}

impl Recorder {
    pub fn start(csv: Csv, start: Instant, interval: Duration) -> io::Result<Self> {
        let (input, pending) = bounded(CAPACITY);
        let (out, reports) = bounded(4);
        let thread = thread::Builder::new()
            .name("serial24-csv".into())
            .spawn(move || write_loop(csv, pending, out, Schedule::new(start, interval)))?;
        Ok(Self {
            input,
            reports,
            thread,
        })
    }

    /// This is the only producer. Once the last slot is used, the worker
    /// stops sampling and finishes this queue, including that final item.
    pub fn submit(&self, input: Input) -> Result<(), String> {
        self.input
            .try_send(input)
            .map_err(|_| "CSV 写入线程不可用，数据可能不完整")?;
        if self.input.is_full() {
            return Err("CSV 写入队列已满，采集停止，等待补写缓冲数据".into());
        }
        Ok(())
    }

    pub fn finish(self, mut report: impl FnMut(Event)) {
        // Closing the input orders the final save after every accepted row.
        // Drain reports *before* joining so a full return queue cannot deadlock.
        drop(self.input);
        for event in self.reports {
            report(event);
        }
        if self.thread.join().is_err() {
            report(Event::Error("CSV 写入线程异常退出，数据可能不完整".into()));
        }
    }
}

struct Schedule {
    last_save: Instant,
    interval: Duration,
    due: Instant,
}

impl Schedule {
    fn new(start: Instant, interval: Duration) -> Self {
        Self {
            last_save: start,
            interval,
            due: start + interval,
        }
    }

    fn change(&mut self, interval: Duration, now: Instant) {
        if self.interval == interval {
            return;
        }
        self.interval = interval;
        // Shortening an overdue interval saves immediately and starts a
        // new grid. Otherwise count from the previous batch's scheduled time.
        self.due = (self.last_save + interval).max(now);
    }

    fn advance(&mut self, now: Instant, saved: bool) {
        if saved {
            self.last_save = self.due;
        }
        // Do not add the duration of sync_data to every following interval.
        self.due = next_after(self.due, now, self.interval);
    }
}

fn write_loop(mut csv: Csv, pending: Receiver<Input>, out: Sender<Event>, mut schedule: Schedule) {
    let mut batch = Batch::default();
    loop {
        let ending = match pending.recv_deadline(schedule.due) {
            Ok(Input::Row(time, values)) => {
                batch.push(time, &values);
                continue;
            }
            Ok(Input::Interval(interval)) => {
                schedule.change(interval, Instant::now());
                continue;
            }
            Err(RecvTimeoutError::Timeout) => false,
            Err(RecvTimeoutError::Disconnected) => true,
        };
        let has_rows = batch.rows > 0;
        if has_rows {
            if let Err(err) = csv.save(&mut batch) {
                // Signal the worker to stop and close the input queue, then
                // recover the failed batch and any rows received during I/O.
                let _ = out.send(Event::Error(format!(
                    "CSV 写入失败：{}，{err}，正在尝试恢复",
                    csv.path.display()
                )));
                for input in pending {
                    if let Input::Row(time, values) = input {
                        batch.push(time, &values);
                    }
                }
                let count = batch.rows;
                let message = match csv.recover(&mut batch) {
                    Ok(path) => format!(
                        "{count} 行未写入原文件，已另存到 {}，请核对原文件末尾",
                        path.display()
                    ),
                    Err(e) => format!(
                        "{} 有 {count} 行未写入，恢复文件写入失败：{e}，这些数据可能丢失",
                        csv.path.display()
                    ),
                };
                let _ = out.send(Event::Error(message));
                return;
            }
            let _ = out.send(Event::Saved {
                path: csv.path.clone(),
                rows: csv.rows,
            });
        }
        if ending {
            return;
        }
        schedule.advance(Instant::now(), has_rows);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn switching_minutes_uses_start_then_the_last_save_deadline() {
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut clock = Schedule::new(start, DEFAULT_INTERVAL);
        assert_eq!(clock.due, at(60));
        clock.change(MAX_INTERVAL, at(10));
        assert_eq!(clock.due, at(300));
        clock.advance(at(300), false); // no valid samples yet
        clock.change(DEFAULT_INTERVAL, at(312));
        assert_eq!(clock.due, at(312)); // overdue, save immediately and re-anchor
        clock.advance(at(315), true);
        assert_eq!(clock.due, at(372));
        clock.change(MAX_INTERVAL, at(317));
        assert_eq!(clock.due, at(612));
        clock.change(DEFAULT_INTERVAL, at(320));
        assert_eq!(clock.due, at(372));
    }

    #[test]
    fn periodic_saves_do_not_drift_and_skip_deadlines_missed_by_a_slow_disk() {
        let start = Instant::now();
        let at = |sec| start + Duration::from_secs(sec);
        let mut clock = Schedule::new(start, DEFAULT_INTERVAL);
        assert_eq!(clock.due, at(60));
        clock.advance(at(63), true);
        assert_eq!(clock.due, at(120));
        clock.advance(at(127), true);
        assert_eq!(clock.due, at(180));
        clock.advance(at(375), true);
        assert_eq!(clock.due, at(420)); // skips 240, 300, 360
        clock.advance(at(480), true);
        assert_eq!(clock.due, at(540)); // never issue a second write immediately
    }

    #[test]
    fn queued_rows_are_saved_once_if_interval_becomes_overdue() {
        let dir = crate::test_directory();
        let csv = Csv::create(dir.path(), "test").unwrap();
        let path = csv.path.clone();
        let recorder = Recorder::start(csv, Instant::now(), MAX_INTERVAL).unwrap();
        recorder
            .submit(Input::Row(Local::now(), vec![1.0]))
            .unwrap();
        recorder
            .submit(Input::Row(Local::now(), vec![2.0]))
            .unwrap();
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(fs::metadata(&path).unwrap().len(), 0);
        recorder
            .submit(Input::Interval(Duration::from_millis(10)))
            .unwrap();
        let report = recorder
            .reports
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_eq!(
            report,
            Event::Saved {
                path: path.clone(),
                rows: 2
            }
        );
        recorder
            .submit(Input::Row(Local::now(), vec![3.0]))
            .unwrap();
        let mut reports = Vec::new();
        recorder.finish(|event| reports.push(event));
        assert_eq!(
            reports,
            [Event::Saved {
                path: path.clone(),
                rows: 3
            }]
        );
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(text.matches("Time,data1\r\n").count(), 1);
        assert_eq!(text.lines().count(), 4);
    }

    #[test]
    fn a_stalled_writer_accepts_the_last_slot_then_finishes_every_row() {
        let dir = crate::test_directory();
        let csv = Csv::create(dir.path(), "stalled").unwrap();
        let path = csv.path.clone();
        let (input, pending) = bounded(CAPACITY);
        let (out, reports) = bounded(1);
        let (release, gate) = bounded(1);
        let thread = thread::spawn(move || {
            // Hold all disk operations while the producer fills the queue.
            gate.recv_timeout(Duration::from_secs(3)).unwrap();
            write_loop(
                csv,
                pending,
                out,
                Schedule::new(Instant::now(), DEFAULT_INTERVAL),
            );
        });
        let recorder = Recorder {
            input,
            reports,
            thread,
        };
        for n in 1..=CAPACITY {
            let result = recorder.submit(Input::Row(Local::now(), vec![n as f64]));
            if n == CAPACITY {
                assert!(result.unwrap_err().contains("队列已满"));
            } else {
                result.unwrap();
            }
        }
        release.send(()).unwrap();
        let mut events = Vec::new();
        recorder.finish(|event| events.push(event));
        assert_eq!(
            events,
            [Event::Saved {
                path: path.clone(),
                rows: CAPACITY as u64
            }]
        );
        let text = fs::read_to_string(path).unwrap();
        assert_eq!(text.lines().count(), CAPACITY + 1);
        assert!(text.ends_with(&format!(",{CAPACITY}.0\r\n")));
    }

    #[test]
    fn unavailable_recovery_directory_is_reported_without_acknowledging_rows() {
        let dir = crate::test_directory();
        let mut csv = Csv::create(dir.path(), "test").unwrap();
        csv.path = csv.path.join("no-directory.csv");
        let recorder = Recorder::start(csv, Instant::now(), DEFAULT_INTERVAL).unwrap();
        recorder
            .submit(Input::Row(Local::now(), vec![1.0]))
            .unwrap();
        let mut reports = Vec::new();
        recorder.finish(|event| reports.push(event));
        assert!(
            matches!(reports.as_slice(), [Event::Error(first), Event::Error(second)]
            if first.contains("写入失败") && second.contains("1 行未写入") && second.contains("可能丢失"))
        );
    }

    #[test]
    fn a_failed_periodic_save_recovers_also_the_queued_tail_without_success_event() {
        let dir = crate::test_directory();
        let csv = Csv::create(dir.path(), "test").unwrap();
        let path = csv.path.clone();
        let recorder = Recorder::start(csv, Instant::now(), MAX_INTERVAL).unwrap();
        fs::write(&path, b"other").unwrap();
        recorder
            .submit(Input::Row(Local::now(), vec![1.0]))
            .unwrap();
        recorder
            .submit(Input::Interval(Duration::from_millis(5)))
            .unwrap();
        let err = recorder
            .reports
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert!(matches!(err, Event::Error(s) if s.contains("写入失败")));
        recorder
            .submit(Input::Row(Local::now(), vec![2.0]))
            .unwrap();
        let mut reports = Vec::new();
        recorder.finish(|event| reports.push(event));
        let backup = path.with_file_name(format!(
            "{}_recovery.csv",
            path.file_stem().unwrap().to_string_lossy()
        ));
        assert!(matches!(reports.as_slice(), [Event::Error(s)]
            if s.contains("2 行") && s.contains(&backup.display().to_string())));
        let data = fs::read_to_string(backup).unwrap();
        assert!(data.contains(",1.0\r\n"));
        assert!(data.ends_with(",2.0\r\n"));
        assert_eq!(fs::read(path).unwrap(), b"other");
    }
}
