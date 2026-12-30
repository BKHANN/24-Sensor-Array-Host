use crate::{
    Command, Connection, Event, Transport,
    csv::Csv,
    exchange::{self, Reply},
    mailbox::Mailbox,
    next_after, protocol,
    recorder::{DEFAULT_INTERVAL, Input, MAX_INTERVAL, Recorder},
    transport::Serial,
};
use chrono::Local;
use crossbeam_channel::{
    Receiver, Sender, TryRecvError, TrySendError, at, bounded, never, select_biased,
};
use std::{
    sync::{Arc, Mutex},
    thread::{self, JoinHandle},
    time::{Duration, Instant},
};

#[cfg(test)]
mod tests;

const COMMAND_CAPACITY: usize = 16;

struct Queued {
    command: Command,
    at: Instant,
}

#[derive(Clone, Copy)]
struct Timing {
    period: Duration,
    timeout: Duration,
}

const DEVICE: Timing = Timing {
    period: Duration::from_secs(1),
    timeout: Duration::from_millis(900),
};

/// A non-blocking controller. While listening, the wake callback runs on
/// the worker thread after enqueueing events and should return promptly.
pub struct Worker {
    commands: Sender<Queued>,
    events: Arc<Mutex<Mailbox>>,
    cancel: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::spawn_with_transport(wake, Serial)
    }

    /// Supply a custom transport without changing the protocol, host clock,
    /// save policy, or worker lifecycle. No physical devices are opened by us.
    pub fn spawn_with_transport(
        wake: impl Fn() + Send + Sync + 'static,
        transport: impl Transport,
    ) -> Self {
        Self::start(wake, transport, DEVICE, at)
    }

    fn start(
        wake: impl Fn() + Send + Sync + 'static,
        transport: impl Transport,
        timing: Timing,
        tick_at: impl Fn(Instant) -> Receiver<Instant> + Send + 'static,
    ) -> Self {
        let (commands, inbox) = bounded(COMMAND_CAPACITY);
        let events = Arc::new(Mutex::new(Mailbox::default()));
        let (cancel, cancelled) = bounded(0);
        let wake = Arc::new(wake);
        let runtime = Runtime {
            transport: Box::new(transport),
            connection: None,
            session: None,
            interval: DEFAULT_INTERVAL,
            timing,
            inbox,
            cancelled,
            output: events.clone(),
            wake: wake.clone(),
        };
        let thread = match thread::Builder::new()
            .name("serial24-capture".into())
            .spawn(move || runtime.run(tick_at))
        {
            Ok(thread) => Some(thread),
            Err(e) => {
                events
                    .lock()
                    .unwrap()
                    .push(Event::Error(format!("采集线程创建失败：{e}")));
                wake();
                None
            }
        };
        Self {
            commands,
            events,
            cancel: Some(cancel),
            thread,
        }
    }

    pub fn try_send(&self, command: Command) -> Result<(), String> {
        let pending = self.events.lock().unwrap();
        if command != Command::Shutdown && pending.backpressure() {
            return Err("采集控制事件队列已满，请先读取状态".into());
        }
        self.commands
            .try_send(Queued {
                command,
                at: Instant::now(),
            })
            .map_err(|e| match e {
                TrySendError::Full(_) => "采集命令队列已满，请稍后重试".into(),
                TrySendError::Disconnected(_) => "采集线程已退出".into(),
            })
    }

    pub fn try_recv(&self) -> Option<Event> {
        self.events.lock().unwrap().pop()
    }

    /// Interrupt waits even under backpressure. Finish outstanding writes,
    /// join both threads and retain final reports for subsequent try_recv.
    pub fn shutdown(&mut self) {
        drop(self.cancel.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

struct Session {
    recorder: Recorder,
    columns: Option<usize>,
    next: Instant,
}

struct Runtime {
    transport: Box<dyn Transport>,
    connection: Option<Box<dyn Connection>>,
    session: Option<Session>,
    interval: Duration,
    timing: Timing,
    inbox: Receiver<Queued>,
    cancelled: Receiver<()>,
    output: Arc<Mutex<Mailbox>>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

fn is_cancelled(signal: &Receiver<()>) -> bool {
    signal.try_recv() != Err(TryRecvError::Empty)
}

impl Runtime {
    fn emit(&self, event: Event) {
        self.output.lock().unwrap().push(event);
        // During synchronous shutdown the UI can be holding its own locks
        // while joining. Its owner drains the final reports after join.
        if !is_cancelled(&self.cancelled) {
            (self.wake)();
        }
    }

    fn run(mut self, tick_at: impl Fn(Instant) -> Receiver<Instant>) {
        let idle = never();
        let mut deferred = None;
        loop {
            let (reports, tick) = match &self.session {
                Some(s) => (&s.recorder.reports, tick_at(s.next)),
                None => (&idle, never()),
            };
            let queued = if let Some(command) = deferred.take() {
                if is_cancelled(&self.cancelled) {
                    break;
                }
                command
            } else {
                select_biased! {
                    recv(self.cancelled) -> _ => break,
                    recv(reports) -> report => {
                        match report {
                            Ok(event @ Event::Saved { .. }) => self.emit(event),
                            other => {
                                if let Ok(event) = other {
                                    self.emit(event);
                                }
                                self.stop();
                            }
                        }
                        continue;
                    },
                    recv(tick) -> alarm => {
                        if alarm.is_err() { break; }
                        // If the host was suspended, discard the stale alarm
                        // itself. Otherwise a request immediately on resume
                        // might be followed by another a few milliseconds later.
                        if self.session.as_ref().is_some_and(|s| s.next.elapsed() >= self.timing.period) {
                            self.schedule_next();
                        } else {
                            deferred = self.sample();
                        }
                        continue;
                    },
                    recv(self.inbox) -> command => match command {
                        Ok(command) => command,
                        Err(_) => break,
                    }
                }
            };
            if queued.command == Command::Shutdown {
                break;
            }
            if let Err(message) = self.command(queued) {
                self.emit(Event::Error(message));
            }
        }
        self.close();
    }

    fn command(&mut self, queued: Queued) -> Result<(), String> {
        match queued.command {
            Command::Refresh => {
                let ports = self
                    .transport
                    .ports()
                    .map_err(|e| format!("串口刷新失败：{e}"))?;
                self.emit(Event::Ports(ports));
            }
            Command::Open { port, baud } => {
                if self.connection.is_some() {
                    return Err("串口已打开，请先关闭".into());
                }
                if port.trim().is_empty() || port.contains('\0') {
                    return Err("请选择串口".into());
                }
                if !matches!(baud, 9600 | 115200) {
                    return Err("仅支持 9600 或 115200 波特率".into());
                }
                self.connection = Some(
                    self.transport
                        .open(&port, baud)
                        .map_err(|e| format!("串口打开失败：{port}，{e}"))?,
                );
                self.emit(Event::Opened { port, baud });
            }
            Command::Start { directory, name } => {
                if self.connection.is_none() {
                    return Err("串口未打开，无法启动采集".into());
                }
                if self.session.is_some() {
                    return Err("正在采集，请先停止".into());
                }
                let csv = Csv::create(&directory, &name)
                    .map_err(|e| format!("CSV 文件创建失败：{}，{e}", directory.display()))?;
                let path = csv.path.clone();
                let recorder = Recorder::start(csv, queued.at, self.interval)
                    .map_err(|e| format!("CSV 写入线程创建失败：{e}"))?;
                self.session = Some(Session {
                    recorder,
                    columns: None,
                    next: next_after(queued.at, Instant::now(), self.timing.period),
                });
                self.emit(Event::Started(path));
            }
            Command::SetSaveInterval(interval) => {
                if !(Duration::from_millis(1)..=MAX_INTERVAL).contains(&interval) {
                    return Err("保存间隔应在 1 毫秒到 5 分钟之间".into());
                }
                self.interval = interval;
                if let Some(session) = &self.session
                    && let Err(err) = session.recorder.submit(Input::Interval(interval))
                {
                    self.emit(Event::Error(err));
                    self.stop();
                }
            }
            Command::Stop => {
                if self.session.is_none() {
                    return Err("当前未采集".into());
                }
                self.stop();
            }
            Command::Close => {
                if self.connection.is_none() {
                    return Err("串口未打开".into());
                }
                self.close();
            }
            Command::Shutdown => unreachable!("handled by run"),
        }
        Ok(())
    }

    fn stop(&mut self) {
        if let Some(session) = self.session.take() {
            session.recorder.finish(|report| self.emit(report));
            self.emit(Event::Stopped);
        }
    }

    fn close(&mut self) {
        self.stop();
        if self.connection.take().is_some() {
            self.emit(Event::Closed);
        }
    }

    fn sample(&mut self) -> Option<Queued> {
        let session = self.session.as_mut()?;
        let connection = self.connection.as_mut()?;
        let mut deferred = None;
        let reply = exchange::legacy_request(&mut **connection, self.timing.timeout, || {
            // Defer one command while reading a line. Only stop/close may
            // cancel a partial response, preserving command order.
            if deferred.is_none() {
                deferred = self.inbox.try_recv().ok();
            }
            is_cancelled(&self.cancelled)
                || matches!(
                    deferred.as_ref().map(|q| &q.command),
                    Some(Command::Stop | Command::Close | Command::Shutdown)
                )
        });
        let parsed = match reply {
            Ok(Reply::Cancelled) => return deferred,
            Ok(Reply::TooLong) => Err("接收数据帧过长，已丢弃".into()),
            Ok(Reply::Frame(line) | Reply::Timeout(line)) => {
                protocol::parse(&line, session.columns)
            }
            Err(err) => {
                self.emit(Event::Error(format!("串口读写错误：{err}，采集已停止")));
                self.close();
                return deferred;
            }
        };
        let (values, warning) = match (parsed, session.columns) {
            (Ok(values), _) => {
                session.columns = Some(values.len());
                (values, None)
            }
            (Err(reason), Some(n)) => (vec![0.0; n], Some(format!("{reason}，本秒数据按0.0记录"))),
            (Err(reason), None) => {
                self.emit(Event::Warning(reason));
                self.schedule_next();
                return deferred;
            }
        };
        let result = session
            .recorder
            .submit(Input::Row(Local::now(), values.clone()));
        self.emit(Event::Sample { values, warning });
        if let Err(err) = result {
            self.emit(Event::Error(err));
            self.stop();
        } else {
            self.schedule_next();
        }
        deferred
    }

    fn schedule_next(&mut self) {
        if let Some(session) = &mut self.session {
            session.next = next_after(session.next, Instant::now(), self.timing.period);
        }
    }
}
