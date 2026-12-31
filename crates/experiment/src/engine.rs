//! Authoritative experiment coordinator. The UI may be minimized or loading
//! history. Neither serial task waits on rendering, disk, or the other port.
use crate::{
    archive::{Write, Writer, Written},
    demo::Demo,
    io::{
        self, Batch, BoardJob, BoardReply, BusRequest, GasJob, GasReply, Gate, Halt, Measurement,
        Report, Scan, Service, ServiceResult, Use,
    },
    model::*,
    platform::{self, Inhibitor},
    script::{Meter, Plan, check_addresses},
};
use capture::{
    Serial, Transport,
    clock::{Clock, Monotonic},
    session::{Completion, Session, Stop},
};
use crossbeam_channel::{Receiver, Sender, TryRecvError, bounded, unbounded};
use devices::{Device, mfc::Input};
use serde_json::json;
use std::{
    path::PathBuf,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

const SECOND: Duration = Duration::from_secs(1);
const HEAT_SLOT: Duration = Duration::from_millis(125);

#[derive(Debug)]
pub enum Action {
    Refresh,
    Connect(Role, Port),
    Disconnect(Role),
    ReadOnly,
    Preview(bool),
    Heat(Heat),
    Manual(Vec<(Meter, Input)>),
    Probe(Vec<Meter>),
    Service(Meter, Service),
    Rules(crate::alarms::Rules),
    Start(Start),
    SaveEvery(u64),
}

/// Identifies the one in-flight UI operation that failed before worker dispatch.
#[derive(Debug, Clone, Copy)]
pub enum Operation {
    Link(Role),
    ReadOnly,
    Heat,
    Manual,
    Probe,
    Service,
}

#[derive(Debug)]
pub enum Notice {
    Blocked(Operation, String),
    Levels([u8; 24]),
    Ports(Vec<String>),
    Link(Role, Option<Port>),
    Test(Vec<String>),
    Preview(Option<Arc<[f64]>>, String),
    Heat(Result<Heat, String>),
    Meter(Batch, Delivery),
    GasDone(Batch, Vec<Delivery>),
    Readings(Option<u64>, Vec<Measurement>),
    Serviced(ServiceResult),
    Started {
        dir: PathBuf,
        info: Box<Meta>,
        origin: Instant,
    },
    Sample(Point),
    Missing(Vec<u8>),
    Log(Event),
    Saved(Vec<Progress>),
    Stopping(Outcome, String),
    Ended(Box<Meta>),
    Rejected(String),
    Error(String),
}

type Callback = Arc<dyn Fn(&Notice) + Send + Sync>;
type Signal = Arc<Mutex<Option<Gate>>>;

#[derive(Clone)]
struct Out(Sender<Notice>, Callback);
impl Out {
    fn send(&self, event: Notice) {
        (self.1)(&event);
        let _ = self.0.send(event);
    }
}

// Bind writes to the experiment and power generation at the instant of the
// user's request. A queued command must never migrate into an idle/new session.
struct Request {
    action: Action,
    gate: Option<Gate>,
}

pub struct Engine {
    commands: Sender<Request>,
    incoming: Receiver<Notice>,
    active: Signal,
    quit: Arc<AtomicBool>,
    join: Option<std::thread::JoinHandle<()>>,
}
impl Engine {
    pub fn new(
        device: Arc<Device>,
        sim: bool,
        wake: impl Fn(&Notice) + Send + Sync + 'static,
    ) -> Self {
        let transport: Box<dyn Transport> = if sim {
            Box::new(Demo(device.clone()))
        } else {
            Box::new(Serial)
        };
        Self::launch(
            device,
            transport,
            sim,
            Arc::new(Monotonic::default()),
            Arc::new(wake),
        )
    }
    fn launch(
        device: Arc<Device>,
        transport: Box<dyn Transport>,
        sim: bool,
        clock: Arc<dyn Clock>,
        wake: Callback,
    ) -> Self {
        let (commands, rx) = bounded(32);
        let (tx, incoming) = unbounded();
        let active = Signal::default();
        let quit = Arc::new(AtomicBool::new(false));
        let worker_active = active.clone();
        let worker_quit = quit.clone();
        let join = std::thread::Builder::new()
            .name("serial24-coordinator".into())
            .spawn(move || {
                let mut worker = Coordinator {
                    device,
                    transport,
                    sim,
                    clock,
                    out: Out(tx, wake),
                    active: worker_active,
                    quit: worker_quit,
                    ports: [None, None],
                    board: None,
                    bus: None,
                    last_heat: None,
                    pending_heat: None,
                    monitor: Default::default(),
                    board_busy: false,
                    manual_busy: false,
                    probe_busy: false,
                    preview: None,
                    run: None,
                    starting: None,
                    idle: Gate::new(),
                };
                worker.execute(rx)
            })
            .expect("coordinator");
        Self {
            commands,
            incoming,
            active,
            quit,
            join: Some(join),
        }
    }
    pub fn send(&self, action: Action) -> Result<(), String> {
        if matches!(action, Action::Start(_)) {
            let mut live = self.active.lock().unwrap();
            if live.is_some() {
                return Err("正在启动、运行或收尾".into());
            }
            *live = Some(Gate::new());
            if self
                .commands
                .try_send(Request { action, gate: None })
                .is_err()
            {
                *live = None;
                return Err("操作队列已满".into());
            }
        } else {
            let gate = matches!(
                action,
                Action::Manual(_) | Action::Heat(_) | Action::Service(..) | Action::Probe(_)
            )
            .then(|| {
                self.active
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(Gate::new)
            });
            self.commands
                .try_send(Request { action, gate })
                .map_err(|_| "操作队列已满".to_owned())?;
        }
        Ok(())
    }
    fn signal(&self, cause: Halt) {
        if let Some(gate) = &*self.active.lock().unwrap() {
            gate.interrupt(cause)
        }
    }
    pub fn stop(&self) {
        self.signal(Halt::Manual)
    }
    pub fn poll(&self) -> Option<Notice> {
        self.incoming.try_recv().ok()
    }
    pub fn recv(&self, timeout: Duration) -> Option<Notice> {
        self.incoming.recv_timeout(timeout).ok()
    }
    pub fn shutdown(&mut self) {
        self.stop();
        self.quit.store(true, Ordering::Release);
        if let Some(handle) = self.join.take() {
            let _ = handle.join();
        }
    }
}
impl Drop for Engine {
    fn drop(&mut self) {
        self.shutdown()
    }
}

struct Worker<J, R> {
    tx: Sender<J>,
    rx: Receiver<R>,
    join: std::thread::JoinHandle<()>,
}
impl<J: Send + 'static, R: Send + 'static> Worker<J, R> {
    fn spawn(
        name: &str,
        run: impl FnOnce(Receiver<J>, Sender<R>) + Send + 'static,
    ) -> Result<Self, String> {
        let (tx, commands) = unbounded();
        let (events, rx) = unbounded();
        let join = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || run(commands, events))
            .map_err(|e| e.to_string())?;
        Ok(Self { tx, rx, join })
    }
    fn close(self) {
        drop(self.tx);
        let _ = self.join.join();
    }
    fn submit(&self, job: J) -> Result<(), String> {
        self.tx.send(job).map_err(|_| "串口任务已退出".into())
    }
}

struct Coordinator {
    device: Arc<Device>,
    transport: Box<dyn Transport>,
    clock: Arc<dyn Clock>,
    sim: bool,
    out: Out,
    quit: Arc<AtomicBool>,
    active: Signal,
    ports: [Option<Port>; 2],
    board: Option<Worker<BoardJob, BoardReply>>,
    bus: Option<Worker<BusRequest, GasReply>>,
    board_busy: bool,
    manual_busy: bool,
    probe_busy: bool,
    preview: Option<Duration>,
    idle: Gate,
    last_heat: Option<Heat>,
    pending_heat: Option<Heat>,
    monitor: crate::alarms::Monitor,
    starting: Option<Start>,
    run: Option<Run>,
}

impl Coordinator {
    fn execute(&mut self, rx: Receiver<Request>) {
        loop {
            if self.quit.load(Ordering::Acquire) {
                self.idle.interrupt(Halt::Manual);
                if self.run.is_none() {
                    break;
                }
            }
            self.process_io();
            if self.starting.is_some() && !self.board_busy && !self.manual_busy && !self.probe_busy
            {
                let spec = self.starting.take().unwrap();
                if let Err(e) = self.start(spec) {
                    *self.active.lock().unwrap() = None;
                    self.out.send(Notice::Rejected(e));
                }
            }
            self.advance();
            if !self.quit.load(Ordering::Acquire) {
                self.idle_tasks();
            }
            let fast = self.run.is_some()
                || self.preview.is_some()
                || self.manual_busy
                || self.probe_busy
                || self.board_busy;
            let wait = Duration::from_millis(if fast { 4 } else { 65 });
            if let Ok(action) = rx.recv_timeout(wait)
                && !self.quit.load(Ordering::Acquire)
            {
                let start = matches!(action.action, Action::Start(_));
                let operation = match &action.action {
                    Action::Connect(role, _) | Action::Disconnect(role) => {
                        Some(Operation::Link(*role))
                    }
                    Action::ReadOnly => Some(Operation::ReadOnly),
                    Action::Heat(_) => Some(Operation::Heat),
                    Action::Manual(_) => Some(Operation::Manual),
                    Action::Probe(_) => Some(Operation::Probe),
                    Action::Service(..) => Some(Operation::Service),
                    _ => None,
                };
                let result = if action.gate.as_ref().is_some_and(Gate::closed) {
                    Err("已取消停止或休眠前排队的设备设置".into())
                } else {
                    self.act(action.action)
                };
                if let Err(msg) = result {
                    if start {
                        *self.active.lock().unwrap() = None;
                        self.out.send(Notice::Rejected(msg));
                    } else if let Some(operation) = operation {
                        self.out.send(Notice::Blocked(operation, msg));
                    } else {
                        self.out.send(Notice::Error(msg))
                    }
                }
            }
        }
        if let Some(worker) = self.board.take() {
            worker.close()
        }
        if let Some(worker) = self.bus.take() {
            worker.close()
        }
    }
    fn close(&mut self, role: Role) {
        match role {
            Role::Board => {
                if let Some(w) = self.board.take() {
                    w.close()
                }
                self.last_heat = None;
                self.board_busy = false;
                self.pending_heat = None;
                self.preview = None;
            }
            Role::Gas => {
                if let Some(w) = self.bus.take() {
                    w.close()
                }
                self.manual_busy = false;
                self.probe_busy = false;
            }
        }
        self.ports[role.index()] = None;
        self.out.send(Notice::Link(role, None))
    }
    fn open(&mut self, role: Role, port: Port) -> Result<(), String> {
        if self.ports[role.index()].is_some() {
            return Err("请先断开原有端口".into());
        }
        if self
            .ports
            .iter()
            .flatten()
            .any(|p| p.name.eq_ignore_ascii_case(&port.name))
        {
            return Err("另一个设备正在使用该端口".into());
        }
        if port.name.is_empty() || port.baud == 0 {
            return Err("请选择端口与波特率".into());
        }
        if role == Role::Gas && self.device.id != "array24" {
            return Err("当前配置没有配气功能".into());
        }
        let link = self
            .transport
            .open(&port.name, port.baud)
            .map_err(|e| format!("打开 {} 失败 · {e}", port.name))?;
        let clock = self.clock.clone();
        let sim = self.sim;
        match role {
            Role::Board => {
                let d = self.device.clone();
                self.board = Some(Worker::spawn("serial24-board", move |rx, tx| {
                    io::board(d, link, clock, sim, rx, tx)
                })?);
            }
            Role::Gas => {
                self.bus = Some(Worker::spawn("serial24-bus", move |rx, tx| {
                    io::bus(link, clock, sim, rx, tx)
                })?)
            }
        }
        self.ports[role.index()] = Some(port.clone());
        self.out.send(Notice::Link(role, Some(port)));
        Ok(())
    }
    fn act(&mut self, a: Action) -> Result<(), String> {
        let busy = self.run.is_some() || self.starting.is_some();
        let locked = self
            .run
            .as_ref()
            .is_some_and(|r| r.stopped || r.gate.closed())
            || self.starting.is_some();
        match a {
            Action::Refresh => {
                if busy {
                    return Err("运行期间暂不刷新端口".into());
                }
                self.out.send(Notice::Ports(
                    self.transport.ports().map_err(|e| e.to_string())?,
                ));
            }
            Action::Connect(..) | Action::Disconnect(_)
                if busy
                    || self.manual_busy
                    || self.probe_busy
                    || self.board_busy
                    || self.pending_heat.is_some() =>
            {
                return Err("请等待设备操作完成后再更换串口".into());
            }
            Action::Connect(role, p) => self.open(role, p)?,
            Action::Disconnect(role) => self.close(role),
            Action::ReadOnly => {
                if busy || self.board_busy || self.pending_heat.is_some() {
                    return Err("请等待采集或设备操作完成".into());
                }
                self.read_idle(Use::Test)?;
            }
            Action::Preview(enable) => {
                self.preview =
                    (enable && !busy && self.device.id == "array24").then_some(self.clock.now());
            }
            Action::Heat(target) => {
                if locked
                    || self.board.is_none()
                    || self.device.id != "array24"
                    || self.pending_heat.is_some()
                {
                    return Err("当前无法发送整板设置".into());
                }
                target.encode()?;
                self.pending_heat = Some(target);
            }
            Action::Probe(meters) => {
                if busy || self.manual_busy || self.probe_busy || meters.is_empty() {
                    return Err("当前无法读取流量计".into());
                }
                check_addresses(&meters)?;
                self.bus
                    .as_ref()
                    .ok_or("流量计未连接")?
                    .submit(BusRequest::Scan(Scan {
                        sec: None,
                        meters: meters.iter().map(|m| (m.id, m.address)).collect(),
                        deadline: self.clock.now() + SECOND,
                        gate: self.idle.clone(),
                    }))?;
                self.probe_busy = true;
            }
            Action::Service(meter, op) => {
                if busy || self.manual_busy || self.probe_busy {
                    return Err("实验或总线操作期间禁止量程和状态操作".into());
                }
                check_addresses(std::slice::from_ref(&meter))?;
                if let Service::SetRange(n) = op {
                    devices::mfc::set_range_frame(meter.address, n)?;
                }
                self.bus
                    .as_ref()
                    .ok_or("流量计未连接")?
                    .submit(BusRequest::Service {
                        meter,
                        op,
                        gate: self.idle.clone(),
                    })?;
                self.manual_busy = true;
            }
            Action::Manual(items) => {
                if locked || self.run.as_ref().is_some_and(|r| r.plan.is_some()) || self.manual_busy
                {
                    return Err("当前禁止手动下发流量".into());
                }
                if items.is_empty() {
                    return Err("没有需要下发的目标".into());
                }
                check_addresses(&items.iter().map(|(m, _)| m.clone()).collect::<Vec<_>>())?;
                let targets = items
                    .iter()
                    .map(|(m, input)| m.check(*input))
                    .collect::<Result<Vec<_>, _>>()?;
                self.bus
                    .as_ref()
                    .ok_or("流量计未连接")?
                    .submit(BusRequest::Write(GasJob {
                        batch: Batch::Manual,
                        targets,
                        sec: None,
                        deadline: Duration::MAX,
                        gate: self
                            .run
                            .as_ref()
                            .map_or_else(|| self.idle.clone(), |r| r.gate.clone()),
                    }))?;
                self.manual_busy = true;
            }
            Action::Start(spec) => {
                if busy || self.manual_busy || self.pending_heat.is_some() {
                    return Err("已有待处理的操作".into());
                }
                self.preview = None;
                self.starting = Some(spec);
            }
            Action::Rules(rules) => self.monitor.replace(rules)?,
            Action::SaveEvery(n) => {
                if ![60, 300].contains(&n) {
                    return Err("保存间隔应为 1 或 5 分钟".into());
                }
                if let Some(r) = &mut self.run {
                    r.interval = n;
                }
            }
        }
        Ok(())
    }
    fn read_idle(&mut self, kind: Use) -> Result<(), String> {
        let now = self.clock.now();
        self.board
            .as_ref()
            .ok_or("主串口未连接")?
            .submit(BoardJob::Read {
                kind,
                sec: 0,
                period: now..now + SECOND,
                gate: self.idle.clone(),
            })?;
        self.board_busy = true;
        Ok(())
    }
    fn idle_tasks(&mut self) {
        if self.idle.closed() {
            if self.run.is_none() && self.pending_heat.take().is_some() {
                self.out
                    .send(Notice::Heat(Err("休眠中断，已取消待发的加热设置".into())));
            }
            if self.board_busy || self.manual_busy || self.probe_busy || platform::suspended() {
                return;
            }
            self.idle = Gate::new();
        }
        if self.board_busy || self.starting.is_some() || platform::suspended() {
            return;
        }
        let now = self.clock.now();
        if self.pending_heat.is_some() {
            let (deadline, gate) = self
                .run
                .as_ref()
                .map_or((now + SECOND, self.idle.clone()), |r| {
                    (r.origin + Duration::from_secs(r.next), r.gate.clone())
                });
            if now + HEAT_SLOT < deadline && !gate.closed() {
                let target = self.pending_heat.take().unwrap();
                match self
                    .board
                    .as_ref()
                    .ok_or("主串口未连接".into())
                    .and_then(|b| {
                        b.submit(BoardJob::Set {
                            target,
                            deadline,
                            gate,
                        })
                    }) {
                    Ok(()) => self.board_busy = true,
                    Err(e) => self.out.send(Notice::Heat(Err(e))),
                }
            }
        } else if self.run.is_none()
            && self.board.is_some()
            && self.preview.is_some_and(|t| now >= t)
        {
            self.preview = Some(now + SECOND);
            if let Err(e) = self.read_idle(Use::Preview) {
                self.out.send(Notice::Error(e))
            }
        }
    }

    fn start(&mut self, spec: Start) -> Result<(), String> {
        let plan = spec.validate()?.map(Arc::new);
        let linked = plan.is_some();
        if self.board.is_none() {
            return Err("请先连接主串口".into());
        }
        if linked && (self.bus.is_none() || self.device.id != "array24") {
            return Err("请先连接阵列板和流量计总线".into());
        }
        let gate = self.active.lock().unwrap().clone().ok_or("缺少启动请求")?;
        if gate.closed() {
            return Err("已取消启动".into());
        }
        let mut info = Meta {
            format: if linked { 2 } else { 1 },
            name: spec.name,
            kind: if linked {
                "联动实验"
            } else {
                "独立采集"
            }
            .into(),
            simulated: self.sim,
            started: stamp(),
            ended: None,
            outcome: Outcome::Running,
            reason: String::new(),
            ports: self.ports.clone(),
            schema: Schema::from_device(&self.device),
            initial_heat: self.last_heat.clone(),
            plan: plan.clone(),
            frontier: Frontier::default(),
            files: vec![],
            finish: vec![],
            events: vec![],
        };
        let writer = Writer::open(&spec.root, info.clone())?;
        let guard = if self.sim {
            Ok(None)
        } else {
            Inhibitor::acquire().map(Some)
        };
        // The file system or the OS power request may have blocked after
        // preflight. No ordinary or Finish target has been authorized yet.
        if gate.closed() || self.quit.load(Ordering::Acquire) {
            let reason = "启动期间已取消，未向设备发送任何实验指令";
            let _ = writer
                .tx
                .send(Write::Stop(Outcome::Stopped, reason.into(), stamp()));
            let _ = writer.tx.send(Write::Final(vec![]));
            while let Ok(msg) = writer.rx.recv() {
                match msg {
                    Written::Ended(meta) => {
                        if meta.files.iter().any(|f| !f.ok()) {
                            return Err(format!(
                                "{reason}，实验信息保存不完整 · {}",
                                writer.dir.display()
                            ));
                        }
                        break;
                    }
                    Written::Error(e) => self.out.send(Notice::Error(e)),
                    _ => {}
                }
            }
            return Err(reason.into());
        }
        let origin = self.clock.now();
        let wall_origin = Instant::now();
        info.started = stamp();
        let session = Session::start(origin, linked, guard);
        let _ = writer.tx.send(Write::Begin(info.started.clone()));
        let dir = writer.dir.clone();
        self.out.send(Notice::Started {
            dir,
            info: Box::new(info),
            origin: wall_origin,
        });
        let r = Run {
            session,
            writer,
            origin,
            gate,
            plan,
            stopped: false,
            finish_sent: false,
            finish: None,
            next: 0,
            interval: spec.interval,
            last_save: 0,
            waiting_step: None,
            stopped_sent: false,
            final_sent: false,
            pending_quality: None,
            pending_row: None,
            readings: None,
            missing_meters: vec![],
            missing: vec![0; self.device.queries().len()],
            out: self.out.clone(),
            reason: String::new(),
            outcome: Outcome::Running,
            ended: String::new(),
            emergency: None,
        };
        if let Some(msg) = r.session.warning() {
            r.log(Event::new(None, "防休眠申请失败", msg));
        }
        if let Some(Err(msg)) = platform::install_result() {
            r.log(Event::new(None, "电源事件警告", msg));
        }
        if let Some(h) = &self.last_heat {
            r.log(
                Event::new(
                    None,
                    "加热初值",
                    "沿用本连接最后一次已发送的整板目标，设备未提供设置确认",
                )
                .detail(json!(h)),
            );
        }
        self.monitor.reset();
        self.run = Some(r);
        Ok(())
    }

    fn process_io(&mut self) {
        while let Some(reply) = self.board.as_ref().map(|b| b.rx.try_recv()) {
            match reply {
                Ok(BoardReply::Read(report)) => {
                    self.board_busy = false;
                    if let Some(msg) = &report.failure {
                        self.out.send(Notice::Error(format!("主串口断开 · {msg}")));
                        self.close(Role::Board);
                    }
                    if report.kind != Use::Test && self.device.id == "array24" {
                        let values = report
                            .row
                            .readings
                            .get(1)
                            .and_then(|r| r.as_ref())
                            .map(|s| s.values.as_slice());
                        let (events, levels) = self.monitor.check(
                            values,
                            (report.kind == Use::Sample).then_some(report.row.sec),
                        );
                        self.out.send(Notice::Levels(levels));
                        for event in events {
                            if let Some(r) = &self.run {
                                r.log(event)
                            } else {
                                self.out.send(Notice::Log(event))
                            }
                        }
                    }
                    match report.kind {
                        Use::Sample => {
                            if let Some(r) = &mut self.run {
                                r.report(report)
                            }
                        }
                        Use::Preview => {
                            let data = report
                                .row
                                .readings
                                .get(1)
                                .and_then(|v| v.as_ref())
                                .map(|s| s.values.clone().into());
                            let msg = report
                                .events
                                .first()
                                .map(|e| e.message.clone())
                                .unwrap_or_default();
                            self.out.send(Notice::Preview(data, msg));
                        }
                        Use::Test => {
                            let status = self
                                .device
                                .queries()
                                .iter()
                                .zip(&report.row.readings)
                                .map(|(q, s)| {
                                    if let Some(s) = s {
                                        format!(
                                            "{} · {} 项有效",
                                            q.id,
                                            if q.id == "status" { 48 } else { s.values.len() }
                                        )
                                    } else {
                                        report
                                            .events
                                            .iter()
                                            .find(|e| e.message.starts_with(q.id))
                                            .map(|e| e.message.clone())
                                            .unwrap_or_else(|| format!("{} 未取得", q.id))
                                    }
                                })
                                .collect();
                            self.out.send(Notice::Test(status));
                        }
                    }
                }
                Ok(BoardReply::Set(heat, result, broken)) => {
                    self.board_busy = false;
                    if let Some(r) = &self.run {
                        let kind = if result.is_ok() {
                            "加热整板已发送"
                        } else {
                            "加热发送失败"
                        };
                        let status = result.as_ref().err().map_or("设备无确认帧", String::as_str);
                        let event =
                            Event::new(r.live_sec(), kind, format!("{} · {status}", heat.mode()))
                                .detail(json!({
                                    "before": self.last_heat,
                                    "after_requested": heat,
                                    "written": result.is_ok()
                                }));
                        r.log(event)
                    }
                    if result.is_ok() {
                        self.last_heat = Some(heat.clone())
                    }
                    self.out.send(Notice::Heat(result.map(|()| heat)));
                    if broken {
                        if let Some(r) = &mut self.run {
                            r.fail(Halt::Fault, "整板写入时主串口断开")
                        }
                        self.close(Role::Board);
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.close(Role::Board);
                    if let Some(r) = &mut self.run {
                        r.fail(Halt::Fault, "主串口任务已退出")
                    }
                    self.out.send(Notice::Error("主串口任务已退出".into()));
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        while let Some(reply) = self.bus.as_ref().map(|b| b.rx.try_recv()) {
            match reply {
                Ok(GasReply::Readings {
                    sec,
                    values,
                    broken,
                }) => {
                    if let Some(k) = sec {
                        if let Some(r) = &mut self.run
                            && Some(k) == r.live_sec()
                        {
                            r.readings = Some(values);
                        }
                    } else {
                        self.probe_busy = false;
                        self.out.send(Notice::Readings(None, values));
                    }
                    if broken {
                        if let Some(r) = &mut self.run
                            && r.plan.is_some()
                        {
                            r.fail(Halt::Fault, "流量计总线断开");
                            r.unavailable_finish();
                        }
                        self.out.send(Notice::Error("流量计总线已断开".into()));
                        self.close(Role::Gas);
                    }
                }
                Ok(GasReply::Serviced(result, broken)) => {
                    self.manual_busy = false;
                    self.out.send(Notice::Serviced(result));
                    if broken {
                        self.close(Role::Gas);
                    }
                }
                Ok(GasReply::Progress(batch, r)) => self.out.send(Notice::Meter(batch, r)),
                Ok(GasReply::Log(mut e)) => {
                    if let Some(r) = &self.run {
                        if r.stopped {
                            e.sec = None
                        }
                        r.log(e)
                    } else {
                        self.out.send(Notice::Log(e))
                    }
                }
                Ok(GasReply::Done {
                    batch,
                    results,
                    broken,
                    at,
                }) => {
                    self.out.send(Notice::GasDone(batch, results.clone()));
                    if batch == Batch::Manual {
                        self.manual_busy = false
                    } else if let Some(r) = &mut self.run {
                        match batch {
                            Batch::Step(_) => {
                                let late =
                                    r.waiting_step.take().is_some_and(|deadline| at >= deadline);
                                if late || results.iter().any(|d| d.status != Receipt::Confirmed) {
                                    r.fail(
                                        Halt::Fault,
                                        if late {
                                            "普通配气步骤到期仍未确认"
                                        } else {
                                            "普通配气补发后仍未确认"
                                        },
                                    );
                                }
                            }
                            Batch::Finish => {
                                if results.iter().any(|d| d.status != Receipt::Confirmed) {
                                    r.log(Event::new(
                                        r.live_sec(),
                                        "收尾未确认",
                                        "请现场核对各台实际流量",
                                    ));
                                }
                                r.finish = Some(results)
                            }
                            Batch::Manual => unreachable!(),
                        }
                        if broken {
                            r.fail(Halt::Fault, "流量计总线断开")
                        }
                    }
                    if broken {
                        // A terminal batch may already be queued behind the
                        // failed step. Do not wait for its reply after closing.
                        if let Some(r) = &mut self.run
                            && r.finish_sent
                            && r.finish.is_none()
                        {
                            r.unavailable_finish();
                        }
                        self.out.send(Notice::Error("流量计总线已断开".into()));
                        self.close(Role::Gas)
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.close(Role::Gas);
                    if let Some(r) = &mut self.run
                        && r.plan.is_some()
                    {
                        r.fail(Halt::Fault, "流量计任务已退出");
                        r.unavailable_finish()
                    }
                    self.out.send(Notice::Error("流量计任务已退出".into()));
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
    }

    fn advance(&mut self) {
        let Some(mut r) = self.run.take() else { return };
        let mut done = None;
        loop {
            match r.writer.rx.try_recv() {
                Ok(Written::Error(e)) => {
                    r.fail(Halt::Disk, &e);
                    self.out.send(Notice::Error(e));
                }
                Ok(Written::Saved(p)) => self.out.send(Notice::Saved(p)),
                Ok(Written::Ended(meta)) => {
                    done = Some(meta);
                    break;
                }
                Err(TryRecvError::Disconnected) => {
                    if r.emergency.is_none() {
                        r.fail(Halt::Disk, "归档线程异常退出");
                        r.emergency = Some("归档线程异常退出，文件保存范围未确认".into());
                    }
                    break;
                }
                Err(TryRecvError::Empty) => break,
            }
        }
        let now = self.clock.now();
        r.commit_row(r.gate.closed() || now >= r.origin + Duration::from_secs(r.next));
        if r.writer.tx.len() > 1024 {
            r.fail(Halt::Disk, "归档积压，正在停止采集并等待保存")
        }
        if !r.stopped {
            r.tick(self, now)
        }
        if !r.stopped && r.gate.closed() {
            if self.pending_heat.take().is_some() {
                self.out
                    .send(Notice::Heat(Err("已取消待发送的加热设置".into())))
            }
            r.stop(self);
        }
        if r.stopped {
            r.commit_row(true);
            if !r.finish_sent {
                r.finish(self, None)
            }
            if !self.board_busy && !r.stopped_sent {
                r.stopped_sent = true;
                let _ = r
                    .writer
                    .tx
                    .send(Write::Stop(r.outcome, r.reason.clone(), r.ended.clone()));
            }
            if r.stopped_sent
                && !r.final_sent
                && (r.finish.is_some() || r.plan.is_none())
                && !(r.outcome == Outcome::Sleep && platform::suspended())
            {
                if r.outcome == Outcome::Sleep {
                    r.log(
                        Event::new(None, "休眠中断", "已停止普通采集，不补发休眠期间步骤")
                            .detail(platform::times()),
                    );
                }
                r.final_sent = true;
                r.session.finished(Completion::Devices);
                let _ = r
                    .writer
                    .tx
                    .send(Write::Final(r.finish.clone().unwrap_or_default()));
            }
            if r.final_sent
                && let Some(msg) = r.emergency.take()
            {
                let mut info =
                    crate::archive::load_json::<Meta>(&r.writer.dir.join(crate::archive::META))
                        .unwrap_or_else(|_| Meta {
                            format: if r.plan.is_some() { 2 } else { 1 },
                            name: "未归档".into(),
                            kind: "未知".into(),
                            simulated: self.sim,
                            started: stamp(),
                            ended: None,
                            outcome: Outcome::Storage,
                            reason: msg.clone(),
                            ports: self.ports.clone(),
                            schema: Schema::from_device(&self.device),
                            initial_heat: None,
                            plan: r.plan.clone(),
                            frontier: Frontier::default(),
                            files: vec![],
                            finish: vec![],
                            events: vec![],
                        });
                info.outcome = Outcome::Storage;
                info.reason = msg.clone();
                info.files.push(Progress {
                    file: "归档".into(),
                    error: Some(msg),
                    ..Default::default()
                });
                info.finish = r.finish.take().unwrap_or_default();
                done = Some(Box::new(info));
            }
        }
        if let Some(info) = done {
            r.session.finished(Completion::Archive);
            *self.active.lock().unwrap() = None;
            self.out.send(Notice::Ended(info));
        } else {
            self.run = Some(r)
        }
    }
}

struct Run {
    session: Session<Option<Inhibitor>>,
    writer: Writer,
    origin: Duration,
    gate: Gate,
    plan: Option<Arc<Plan>>,
    stopped: bool,
    finish_sent: bool,
    finish: Option<Vec<Delivery>>,
    next: u64,
    interval: u64,
    last_save: u64,
    waiting_step: Option<Duration>,
    stopped_sent: bool,
    final_sent: bool,
    pending_quality: Option<Vec<Option<bool>>>,
    pending_row: Option<Row>,
    readings: Option<Vec<Measurement>>,
    missing_meters: Vec<u32>,
    missing: Vec<u8>,
    out: Out,
    reason: String,
    outcome: Outcome,
    ended: String,
    emergency: Option<String>,
}
impl Run {
    fn live_sec(&self) -> Option<u64> {
        if self.stopped {
            None
        } else {
            self.next.checked_sub(1)
        }
    }
    fn log(&self, e: Event) {
        let _ = self.writer.tx.send(Write::Log(e.clone()));
        self.out.send(Notice::Log(e))
    }
    fn fail(&mut self, why: Halt, msg: &str) {
        self.gate.interrupt(why);
        if self.reason.is_empty() && self.gate.state() == why {
            self.reason = msg.to_string();
        }
    }
    fn report(&mut self, r: Report) {
        if let Some(msg) = &r.failure {
            self.fail(Halt::Fault, msg)
        }
        if !r.started && self.gate.closed() {
            if let Some(msg) = r.failure {
                self.log(Event::new(None, "采样前断线", msg));
            }
            return;
        }
        for e in r.events {
            self.log(e)
        }
        self.pending_quality = Some(
            r.row
                .readings
                .iter()
                .zip(r.excluded)
                .map(|(v, cancel)| (!cancel).then_some(v.is_some()))
                .collect(),
        );
        self.pending_row = Some(r.row);
    }
    /// Join by scheduled second, never by arrival order. Expiry and stop
    /// release the board row even if the second port did not respond.
    fn commit_row(&mut self, force: bool) {
        if !force && self.plan.is_some() && self.readings.is_none() {
            return;
        }
        let Some(mut row) = self.pending_row.take() else {
            return;
        };
        if let Some(plan) = &self.plan {
            let mut values = self.readings.take().unwrap_or_default();
            let mut missing = Vec::new();
            for m in &plan.meters {
                let sample = values
                    .iter()
                    .find(|v| v.id == m.id && v.address == m.address);
                if let Some(Ok(value)) = sample.map(|v| &v.value) {
                    row.gas.insert(m.id, *value);
                } else {
                    missing.push(m.id);
                    if !self.missing_meters.contains(&m.id) && !self.gate.closed() {
                        let why = sample
                            .and_then(|v| v.value.as_ref().err())
                            .map_or("本秒未收到实测", String::as_str);
                        self.log(Event::new(
                            Some(row.sec),
                            "配气实测缺失",
                            format!("MFC{} · {why}", m.id),
                        ));
                    }
                    if sample.is_none() {
                        values.push(Measurement {
                            id: m.id,
                            address: m.address,
                            value: Err("本秒未收到实测".into()),
                        });
                    }
                }
            }
            self.out.send(Notice::Readings(Some(row.sec), values));
            self.missing_meters = missing;
        }
        let point = Point::from(&row);
        if self.writer.tx.send(Write::Row(row)).is_err() {
            self.fail(Halt::Disk, "归档任务已退出")
        }
        self.out.send(Notice::Sample(point));
    }
    fn quality(&mut self, device: &Device) {
        if let Some(valid) = self.pending_quality.take() {
            for (count, good) in self.missing.iter_mut().zip(valid) {
                if let Some(good) = good {
                    *count = if good { 0 } else { count.saturating_add(1) }
                }
            }
            self.out.send(Notice::Missing(self.missing.clone()));
            if let Some(idx) = self.missing.iter().position(|&n| n >= 5) {
                self.fail(
                    Halt::Fault,
                    &format!(
                        "{}连续缺测 5 秒",
                        match device.queries()[idx].id {
                            "status" => "加热",
                            "data" => "传感器",
                            name => name,
                        }
                    ),
                );
            }
        }
    }
    fn unavailable_finish(&mut self) {
        if self.finish.is_none()
            && let Some(p) = &self.plan
        {
            self.finish_sent = true;
            self.finish = Some(p.finish().targets.iter().map(io::unsent).collect());
            self.log(Event::new(
                None,
                "收尾未执行",
                "总线不可用，请现场核对流量计状态",
            ));
        }
    }
    fn finish(&mut self, c: &Coordinator, sec: Option<u64>) {
        if self.finish_sent {
            return;
        }
        let Some(p) = &self.plan else { return };
        if platform::suspended() {
            return;
        }
        self.finish_sent = true;
        let job = GasJob {
            batch: Batch::Finish,
            deadline: Duration::MAX,
            sec,
            targets: p.finish().targets.clone(),
            gate: self.gate.clone(),
        };
        self.log(Event::new(sec, "结束步骤", "end, Finish"));
        if c.bus
            .as_ref()
            .is_none_or(|w| w.submit(BusRequest::Write(job)).is_err())
        {
            self.unavailable_finish()
        }
    }
    fn stop(&mut self, c: &Coordinator) {
        let (why, result) = match self.gate.state() {
            Halt::Normal => (Stop::Completed, Outcome::Completed),
            Halt::Sleep => (Stop::SleepInterrupted, Outcome::Sleep),
            Halt::Fault => (Stop::DeviceFailure, Outcome::Fault),
            Halt::Disk => (Stop::StorageFailure, Outcome::Storage),
            _ => (Stop::Requested, Outcome::Stopped),
        };
        self.session.stop(why);
        self.outcome = result;
        self.ended = stamp();
        if self.reason.is_empty() {
            self.reason = result.label().into()
        }
        let mut event = Event::new(self.live_sec(), "停采", &self.reason);
        if result == Outcome::Sleep {
            event = event.detail(platform::times())
        }
        self.stopped = true;
        self.log(event);
        self.out.send(Notice::Stopping(result, self.reason.clone()));
        self.finish(c, None);
    }
    fn tick(&mut self, c: &mut Coordinator, now: Duration) {
        if self.gate.closed() {
            return;
        }
        let elapsed = now.saturating_sub(self.origin).as_secs();
        if elapsed.saturating_sub(self.last_save) >= self.interval {
            self.last_save = elapsed;
            let _ = self.writer.tx.send(Write::Flush);
        }
        if self.waiting_step.is_some_and(|deadline| now >= deadline) {
            self.fail(Halt::Fault, "切步时仍有未确认的流量目标");
            return;
        }
        if elapsed < self.next {
            return;
        }
        self.quality(&c.device);
        if self.gate.closed() {
            return;
        }
        if self.plan.as_ref().is_some_and(|p| elapsed >= p.total()) {
            self.gate.interrupt(Halt::Normal);
            return;
        }
        if c.board_busy {
            return;
        }
        let sec = self.next;
        if elapsed > sec {
            // Never replay stale device settings in a catch-up burst.
            self.fail(Halt::Fault, "错过整秒采样窗口，已停止后续指令");
            return;
        }
        let period = self.session.period(sec).expect("running session");
        if let Some(p) = &self.plan {
            let (step, post) = p.current(sec);
            if !post && step.start == sec {
                if step.finish() {
                    self.finish(c, Some(sec))
                } else {
                    let end = self.origin + Duration::from_secs(step.end());
                    self.waiting_step = Some(end);
                    let job = GasJob {
                        batch: Batch::Step(p.index(sec)),
                        deadline: end,
                        sec: Some(sec),
                        targets: step.targets.clone(),
                        gate: self.gate.clone(),
                    };
                    self.log(Event::new(
                        Some(sec),
                        "计划切步",
                        format!("{} · {}", step.number, step.label),
                    ));
                    if c.bus
                        .as_ref()
                        .is_none_or(|w| w.submit(BusRequest::Write(job)).is_err())
                    {
                        self.fail(Halt::Fault, "配气任务不可用");
                        return;
                    }
                }
            } else if sec == p.finish().end() {
                self.log(Event::new(
                    Some(sec),
                    "额外采集",
                    "post, Extra · 沿用结束目标",
                ));
            }
        }
        if self.gate.closed() {
            return;
        }
        if let Some(plan) = &self.plan {
            self.readings = None;
            let scan = Scan {
                sec: Some(sec),
                meters: plan.meters.iter().map(|m| (m.id, m.address)).collect(),
                gate: self.gate.clone(),
                deadline: period.end.saturating_sub(Duration::from_millis(20)),
            };
            if c.bus
                .as_ref()
                .is_none_or(|w| w.submit(BusRequest::Scan(scan)).is_err())
            {
                self.fail(Halt::Fault, "流量计读取任务不可用");
                return;
            }
        }
        let job = BoardJob::Read {
            kind: Use::Sample,
            sec,
            period,
            gate: self.gate.clone(),
        };
        if c.board.as_ref().is_none_or(|w| w.submit(job).is_err()) {
            self.fail(Halt::Fault, "主串口不可用");
            return;
        }
        self.next += 1;
        c.board_busy = true;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{demo, script::Draft};
    use capture::{Connection, clock::ManualClock};
    use std::io;
    use std::sync::atomic::AtomicUsize;
    type Frames = Arc<Mutex<Vec<Vec<u8>>>>;
    struct Simulation {
        unplug_board: Arc<AtomicBool>,
        hold_data: Arc<AtomicBool>,
        board: Frames,
        gas: Frames,
        fail_at: usize,
        hold: Arc<AtomicBool>,
        drop_ack: bool,
    }
    struct ConnectionStub {
        unplug_board: Arc<AtomicBool>,
        hold_data: Arc<AtomicBool>,
        link: Box<dyn Connection>,
        writes: Frames,
        fail_at: usize,
        hold: Arc<AtomicBool>,
        waiting: bool,
        malformed: bool,
        drop_ack: bool,
    }
    impl Transport for Simulation {
        fn ports(&mut self) -> io::Result<Vec<String>> {
            Ok(vec![demo::BOARD.into(), demo::GAS.into()])
        }
        fn open(&mut self, port: &str, b: u32) -> io::Result<Box<dyn Connection>> {
            let writes = if port == demo::BOARD {
                self.board.clone()
            } else {
                self.gas.clone()
            };
            let link = Demo(Arc::new(devices::array24())).open(port, b)?;
            Ok(Box::new(ConnectionStub {
                unplug_board: self.unplug_board.clone(),
                hold_data: self.hold_data.clone(),
                link,
                writes,
                fail_at: self.fail_at,
                hold: self.hold.clone(),
                waiting: false,
                malformed: false,
                drop_ack: self.drop_ack,
            }))
        }
    }
    impl Connection for ConnectionStub {
        fn clear_input(&mut self) -> io::Result<()> {
            self.link.clear_input()
        }
        fn write_all(&mut self, bytes: &[u8]) -> io::Result<()> {
            let mut log = self.writes.lock().unwrap();
            // This log counts board operations and control writes. The linked
            // readback stream is checked separately against every archived row.
            if bytes.get(4..7) != Some(&[0x6a, 1, 0xaa]) {
                log.push(bytes.to_vec());
            }
            if bytes == b"status\r\n" && self.unplug_board.load(Ordering::Acquire) {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            self.malformed = bytes == b"status\r\n" && log.len() >= self.fail_at
                || bytes.len() == 11 && self.drop_ack;
            self.waiting = (bytes == b"status\r\n" && self.hold.load(Ordering::Acquire))
                || (bytes == b"data\r\n" && self.hold_data.load(Ordering::Acquire));
            self.link.write_all(bytes)
        }
        fn read(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<usize> {
            if self.waiting {
                std::thread::sleep(Duration::from_millis(2));
                return Err(io::ErrorKind::TimedOut.into());
            }
            if self.malformed {
                buf[..2].copy_from_slice(b"X\n");
                return Ok(2);
            }
            self.link.read(buf, timeout)
        }
    }
    struct Rig {
        unplug_board: Arc<AtomicBool>,
        hold_data: Arc<AtomicBool>,
        e: Engine,
        clock: ManualClock,
        root: tempfile::TempDir,
        board: Frames,
        gas: Frames,
        hold: Arc<AtomicBool>,
        faults: Arc<AtomicUsize>,
    }
    fn recipe(extra: u64) -> Recipe {
        let draft = Draft::parse(concat!(
            "MFC_number, 2\n0, First\nTime(s),60\nMFC1,050.00\nMFC6,050.00\n",
            "end, Finish\nTime(s),1\nMFC6,000.00\nMFC1,010.00\n"
        ))
        .unwrap();
        Recipe {
            draft,
            extra,
            meters: vec![Meter::new(1, 33), Meter::new(6, 38)],
            source: "已修改.txt".into(),
            modified: true,
        }
    }
    impl Rig {
        fn new(fail_at: usize, no_ack: bool) -> Self {
            Self::with_hook(fail_at, no_ack, Arc::new(|_| {}))
        }
        fn with_hook(fail_at: usize, no_ack: bool, hook: Callback) -> Self {
            let clock = ManualClock::default();
            let root = tempfile::tempdir().unwrap();
            let board = Frames::default();
            let gas = Frames::default();
            let hold = Arc::new(AtomicBool::new(false));
            let faults = Arc::new(AtomicUsize::new(0));
            let seen = faults.clone();
            let unplug_board = Arc::new(AtomicBool::new(false));
            let hold_data = Arc::new(AtomicBool::new(false));
            let tr = Simulation {
                hold_data: hold_data.clone(),
                unplug_board: unplug_board.clone(),
                board: board.clone(),
                gas: gas.clone(),
                fail_at,
                hold: hold.clone(),
                drop_ack: no_ack,
            };
            let e = Engine::launch(
                Arc::new(devices::array24()),
                Box::new(tr),
                true,
                Arc::new(clock.clone()),
                Arc::new(move |n| {
                    hook(n);
                    if matches!(n,Notice::Stopping(o,_) if o.fault()) {
                        seen.fetch_add(1, Ordering::SeqCst);
                    }
                }),
            );
            let rig = Self {
                hold_data,
                unplug_board,
                e,
                clock,
                root,
                board,
                gas,
                hold,
                faults,
            };
            for (role, p) in [(Role::Board, demo::BOARD), (Role::Gas, demo::GAS)] {
                rig.e
                    .send(Action::Connect(
                        role,
                        Port {
                            name: p.into(),
                            baud: 115200,
                        },
                    ))
                    .unwrap();
                rig.wait(|n| matches!(n, Notice::Link(_, Some(_))));
            }
            rig
        }
        fn start(&self, recipe: Option<Recipe>) -> PathBuf {
            self.e
                .send(Action::Start(Start {
                    root: self.root.path().into(),
                    name: "测试 #1".into(),
                    interval: 60,
                    recipe,
                }))
                .unwrap();
            let Notice::Started { dir, .. } = self.wait(|n| matches!(n, Notice::Started { .. }))
            else {
                unreachable!()
            };
            dir
        }
        fn wait(&self, want: impl Fn(&Notice) -> bool) -> Notice {
            let deadline = Instant::now() + Duration::from_secs(6);
            loop {
                let n = self
                    .e
                    .recv(deadline.saturating_duration_since(Instant::now()))
                    .expect("timeout awaiting coordinator");
                if want(&n) {
                    return n;
                }
                if matches!(n, Notice::Rejected(_) | Notice::Ended(_)) {
                    panic!("unexpected {n:?}")
                }
            }
        }
        fn until(&self, last: u64) {
            for k in 0..=last {
                if k != 0 {
                    self.clock.advance(SECOND)
                }
                self.wait(|n| matches!(n,Notice::Sample(pt) if pt.sec==k));
            }
        }
        fn end(&self) -> Meta {
            let Notice::Ended(meta) = self.wait(|n| matches!(n, Notice::Ended(_))) else {
                unreachable!()
            };
            *meta
        }
    }
    #[test]
    fn linked_61_and_post_2_no_duplicate_writes() {
        let t = Rig::new(usize::MAX, false);
        let dir = t.start(Some(recipe(2)));
        t.until(62);
        t.clock.advance(SECOND);
        let m = t.end();
        assert_eq!(m.frontier.complete, Some(62));
        assert!(m.clean());
        assert_eq!(m.outcome, Outcome::Completed);
        assert_eq!(
            t.gas
                .lock()
                .unwrap()
                .iter()
                .map(|v| v[0])
                .collect::<Vec<_>>(),
            [33, 38, 33, 38]
        );
        let record = crate::replay::open(&dir).unwrap();
        assert!(record.entry.issues.is_empty(), "{:?}", record.entry.issues);
        assert_eq!(record.gas.len(), 2);
        assert_eq!(record.gas[0].end(), 63);
        for sec in 0..63 {
            assert_eq!(record.gas[0].get(4, sec), Some(28.63));
            assert_eq!(
                record.gas[1].get(1, sec),
                Some(if sec < 60 { 99.981689 } else { 0. })
            );
        }
        let text = std::fs::read_to_string(dir.join("mfc.csv")).unwrap();
        assert!(
            text.lines()
                .nth(61)
                .unwrap()
                .contains(",60,end,Finish,10.00,20,0.00,0")
        );
        assert!(
            text.lines()
                .last()
                .unwrap()
                .contains(",62,post,Extra,10.00,20,0.00,0")
        );
        assert_eq!(t.board.lock().unwrap().len(), 126);
        assert_eq!(t.faults.load(Ordering::SeqCst), 0);
    }
    #[test]
    fn linked_run_refuses_configuration_and_manual_probes_without_writing() {
        let t = Rig::new(usize::MAX, false);
        t.start(Some(recipe(0)));
        t.until(0);
        let before = t.gas.lock().unwrap().clone();
        let m = Meter::new(1, 33);
        t.e.send(Action::Service(m.clone(), Service::SetRange(100)))
            .unwrap();
        t.wait(|n| matches!(n, Notice::Blocked(Operation::Service, _)));
        t.e.send(Action::Probe(vec![m])).unwrap();
        t.wait(|n| matches!(n, Notice::Blocked(Operation::Probe, _)));
        assert_eq!(*t.gas.lock().unwrap(), before);
        t.e.stop();
        let _ = t.end();
    }

    #[test]
    fn stop_between_periods_preserves_only_started_rows() {
        let t = Rig::new(usize::MAX, false);
        let dir = t.start(None);
        t.until(1);
        t.e.stop();
        t.e.stop();
        let m = t.end();
        assert_eq!(m.frontier.complete, Some(1));
        assert_eq!(m.files.len(), 3);
        assert!(!dir.join("mfc.csv").exists());
        assert!(t.gas.lock().unwrap().is_empty());
        assert_eq!(m.outcome, Outcome::Stopped);
    }
    #[test]
    fn interrupted_in_status_preserves_sensor_and_one_end_batch() {
        for sleep in [false, true] {
            let t = Rig::new(usize::MAX, false);
            let dir = t.start(Some(recipe(0)));
            let second = if sleep { 58 } else { 12 };
            t.until(second - 1);
            t.hold.store(true, Ordering::Release);
            t.clock.advance(SECOND);
            let deadline = Instant::now() + Duration::from_secs(2);
            while t.board.lock().unwrap().len() < (second as usize + 1) * 2 {
                assert!(Instant::now() < deadline);
                std::thread::sleep(Duration::from_millis(2))
            }
            if sleep {
                let signal = t.e.active.lock().unwrap().clone().unwrap();
                signal.interrupt(Halt::Sleep);
                signal.interrupt(Halt::Sleep);
                t.clock.advance(Duration::from_secs(17))
            }
            t.e.stop();
            let info = t.end();
            assert_eq!(
                info.frontier,
                Frontier {
                    last: Some(second),
                    complete: Some(second - 1),
                    sensor: Some(second),
                    heating: Some(second - 1)
                }
            );
            assert_eq!(
                info.outcome,
                if sleep {
                    Outcome::Sleep
                } else {
                    Outcome::Stopped
                }
            );
            let expected = if sleep {
                "休眠中断"
            } else {
                "停止取消"
            };
            assert!(
                info.events
                    .iter()
                    .any(|e| e.kind == expected && e.message == "status")
            );
            assert_eq!(t.faults.load(Ordering::SeqCst), sleep as usize);
            assert_eq!(t.gas.lock().unwrap().len(), 4);
            assert_eq!(
                std::fs::read_to_string(dir.join("sensor.csv"))
                    .unwrap()
                    .lines()
                    .count(),
                second as usize + 2
            );
            assert!(info.clean());
        }
    }
    #[test]
    fn fifth_missing_is_preserved_until_its_deadline() {
        let t = Rig::new(22, false);
        t.start(Some(recipe(0)));
        t.until(14);
        assert_eq!(t.faults.load(Ordering::SeqCst), 0);
        t.clock.advance(SECOND);
        let m = t.end();
        assert_eq!(
            m.frontier,
            Frontier {
                last: Some(14),
                sensor: Some(14),
                heating: Some(9),
                complete: Some(9)
            }
        );
        assert_eq!(m.outcome, Outcome::Fault);
        assert_eq!(t.board.lock().unwrap().len(), 35);
        assert_eq!(m.reason, "加热连续缺测 5 秒");
        assert_eq!(t.gas.lock().unwrap().len(), 4);
    }
    #[test]
    fn both_rounds_then_single_cleanup_even_if_all_unconfirmed() {
        let t = Rig::new(usize::MAX, true);
        t.start(Some(recipe(0)));
        let m = t.end();
        assert_eq!(m.outcome, Outcome::Fault);
        assert!(!m.clean());
        assert_eq!(
            t.gas
                .lock()
                .unwrap()
                .iter()
                .map(|v| v[0])
                .collect::<Vec<_>>(),
            [33, 38, 33, 38, 33, 38, 33, 38]
        );
        assert!(
            m.finish
                .iter()
                .all(|d| d.status == Receipt::Unconfirmed && d.attempts == 2)
        );
    }
    #[test]
    fn read_only_and_rejected_operations_create_no_experiment_or_partial_write() {
        let t = Rig::new(usize::MAX, false);
        t.e.send(Action::ReadOnly).unwrap();
        t.wait(|n| matches!(n, Notice::Test(_)));
        t.e.send(Action::Manual(vec![
            (Meter::new(1, 33), Input::Percent(0.)),
            (Meter::new(6, 38), Input::Missing),
        ]))
        .unwrap();
        t.wait(|n| matches!(n, Notice::Blocked(Operation::Manual, _)));
        assert_eq!(t.board.lock().unwrap().len(), 2);
        assert!(t.gas.lock().unwrap().is_empty());
        assert!(std::fs::read_dir(t.root.path()).unwrap().next().is_none());
    }
    #[test]
    fn external_disk_damage_stops_and_finishes_independently() {
        let t = Rig::new(usize::MAX, false);
        let dir = t.start(Some(recipe(120)));
        t.until(59);
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join("heating.csv"))
            .unwrap()
            .set_len(1)
            .unwrap();
        t.clock.advance(SECOND);
        let m = t.end();
        assert_eq!(m.outcome, Outcome::Storage);
        assert!(!m.clean());
        assert_eq!(t.gas.lock().unwrap().len(), 4);
        assert!(m.finish.iter().all(|d| d.status == Receipt::Confirmed));
        assert!(dir.join("heating.recovery.csv").exists());
    }

    #[test]
    fn saturated_ui_queue_cannot_delay_stop_or_leak_writes_into_idle() {
        let (ready, wait) = bounded(1);
        let (release, resume) = bounded(1);
        let t = Rig::with_hook(
            usize::MAX,
            false,
            Arc::new(move |notice| {
                if matches!(notice, Notice::Sample(p) if p.sec == 0) {
                    ready.send(()).unwrap();
                    let _ = resume.recv_timeout(Duration::from_secs(3));
                }
            }),
        );
        t.start(None);
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        for _ in 0..30 {
            t.e.send(Action::SaveEvery(60)).unwrap();
        }
        t.e.send(Action::Heat(Heat {
            power: false,
            limit_mw: 500,
            values: vec!["3000".into(); 24],
        }))
        .unwrap();
        t.e.send(Action::Manual(vec![(
            Meter::new(1, 33),
            Input::Percent(5.),
        )]))
        .unwrap();
        assert!(t.e.send(Action::SaveEvery(60)).is_err());
        t.e.stop();
        t.clock.advance(Duration::from_secs(5));
        release.send(()).unwrap();
        let m = t.end();
        assert_eq!(m.frontier.rows(), 1);
        assert_eq!(m.outcome, Outcome::Stopped);
        t.e.send(Action::ReadOnly).unwrap();
        t.wait(|n| matches!(n, Notice::Test(_)));
        assert_eq!(t.board.lock().unwrap().len(), 4);
        assert!(t.gas.lock().unwrap().is_empty());
    }

    #[test]
    fn sleep_in_extra_does_not_replay_finish_or_interrupt_next_run() {
        let t = Rig::new(usize::MAX, false);
        t.start(Some(recipe(20)));
        let old = t.e.active.lock().unwrap().clone().unwrap();
        t.until(61);
        old.interrupt(Halt::Sleep);
        t.clock.advance(Duration::from_secs(58));
        let info = t.end();
        assert_eq!(info.outcome, Outcome::Sleep);
        assert_eq!(info.frontier.rows(), 62);
        assert_eq!(t.gas.lock().unwrap().len(), 4);
        assert!(info.clean());
        t.start(None);
        old.interrupt(Halt::Sleep);
        t.until(2);
        t.e.stop();
        assert_eq!(t.end().outcome, Outcome::Stopped);
        assert_eq!(t.gas.lock().unwrap().len(), 4);
        assert_eq!(t.faults.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn exact_61_seconds_without_extra_and_no_tail_row() {
        let t = Rig::new(usize::MAX, false);
        let dir = t.start(Some(recipe(0)));
        t.until(60);
        t.clock.advance(SECOND);
        let m = t.end();
        assert_eq!(m.frontier.rows(), 61);
        assert_eq!(m.outcome, Outcome::Completed);
        assert_eq!(t.board.lock().unwrap().len(), 122);
        assert_eq!(t.gas.lock().unwrap().len(), 4);
        for (name, _) in m.tables() {
            assert_eq!(
                std::fs::read_to_string(dir.join(name))
                    .unwrap()
                    .lines()
                    .count(),
                62
            );
        }
        assert!(crate::replay::open(&dir).unwrap().entry.issues.is_empty());
    }

    #[test]
    fn unplug_during_last_status_and_archive_fault_still_finish_once() {
        let t = Rig::new(usize::MAX, false);
        let dir = t.start(Some(recipe(0)));
        t.until(11);
        std::fs::OpenOptions::new()
            .write(true)
            .open(dir.join("heating.csv"))
            .unwrap()
            .set_len(2)
            .unwrap();
        t.unplug_board.store(true, Ordering::Release);
        t.clock.advance(SECOND);
        let m = t.end();
        assert_eq!(m.outcome, Outcome::Fault);
        assert_eq!(m.frontier.last, Some(12));
        assert_eq!(m.frontier.sensor, Some(12));
        assert_eq!(m.frontier.heating, Some(11));
        assert_eq!(m.files[0].confirmed, 13);
        assert_eq!(m.files[1].recovered, 13);
        assert!(m.files[1].error.is_some());
        assert_eq!(m.files[2].confirmed, 13);
        assert_eq!(t.gas.lock().unwrap().len(), 4);
        assert_eq!(m.finish.len(), 2);
        assert!(m.finish.iter().all(|d| d.status == Receipt::Confirmed));
        assert!(!m.clean());
    }

    #[test]
    fn stop_and_sleep_distinguish_no_request_from_requested_but_empty_last_row() {
        for (sleep, issued) in [(true, false), (true, true), (false, true)] {
            let t = Rig::new(usize::MAX, false);
            let dir = t.start(Some(recipe(0)));
            let sec = if sleep { 58 } else { 12 };
            t.until(sec - 1);
            if issued {
                t.hold_data.store(true, Ordering::Release);
                t.clock.advance(SECOND);
                let limit = Instant::now() + Duration::from_secs(3);
                while t.board.lock().unwrap().len() <= 2 * sec as usize {
                    assert!(Instant::now() < limit);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            let gate = t.e.active.lock().unwrap().clone().unwrap();
            if sleep {
                gate.interrupt(Halt::Sleep);
                t.clock.advance(Duration::from_secs(17));
            }
            t.e.stop();
            let info = t.end();
            let count = sec + issued as u64;
            assert_eq!(
                info.frontier,
                Frontier {
                    last: Some(count - 1),
                    complete: Some(sec - 1),
                    sensor: Some(sec - 1),
                    heating: Some(sec - 1)
                }
            );
            let cause = if sleep {
                "休眠中断"
            } else {
                "停止取消"
            };
            assert_eq!(
                info.events
                    .iter()
                    .filter(|e| e.sec == Some(sec) && e.kind == cause)
                    .count(),
                2 * issued as usize
            );
            assert_eq!(
                info.outcome,
                if sleep {
                    Outcome::Sleep
                } else {
                    Outcome::Stopped
                }
            );
            assert_eq!(t.gas.lock().unwrap().len(), 4);
            assert_eq!(t.faults.load(Ordering::SeqCst), sleep as usize);
            assert!(info.files.iter().all(|p| p.confirmed == count));
            let history = crate::replay::open(&dir).unwrap();
            assert!(history.entry.issues.is_empty());
            for series in history.series {
                assert_eq!(series.end(), count);
                assert!(series.get(0, sec).is_none());
                assert!(series.get(0, sec - 1).is_some());
            }
        }
    }
}
