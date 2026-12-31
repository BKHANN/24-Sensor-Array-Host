//! Native Serial24 workstation. Only Engine owns devices. Work that may
//! wait for files, native pickers, export or history uses independent tasks.
mod charts;
mod config;
mod export;
mod feedback;
mod flow;
mod heating;
mod history_view;
mod launch;
mod plot;
mod script;
mod settings;
mod shell;
mod skin;
#[cfg(test)]
mod tests;

use charts::Charts;
use config::{Curves, Settings};
use egui::*;
use experiment::{
    Action, Engine, Event as Log, Meta, Notice, Outcome, Port, Progress, Receipt, Role, Schema,
    archive, replay,
};
use history::Traces;
use skin::*;
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, Sender},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Page {
    Overview,
    Devices,
    Heating,
    Flow,
    Script,
    History,
    Settings,
    Detail,
}
impl Page {
    fn title(self) -> &'static str {
        match self {
            Self::Overview => "实验总览",
            Self::Devices => "设备连接",
            Self::Heating => "加热控制",
            Self::Flow => "流量计控制",
            Self::Script => "配气脚本",
            Self::History => "全部记录",
            Self::Settings => "设置",
            Self::Detail => "历史回放",
        }
    }
    fn icon(self) -> Icon {
        match self {
            Self::Overview => Icon::Wave,
            Self::Devices => Icon::Plug,
            Self::Heating => Icon::Heat,
            Self::Flow => Icon::Gas,
            Self::Script => Icon::Script,
            Self::History | Self::Detail => Icon::Clock,
            Self::Settings => Icon::Settings,
        }
    }
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Dialog {
    Start,
    Heat,
    Limit,
    Alerts,
    Events,
    Results,
    Export,
    ExitRunning,
    ExitPending,
    ExitFailed,
    ExitDraft,
    Recover,
    Replace,
    Participants,
    Addresses,
    Meter,
    ConfirmRange,
    Profile,
}
#[derive(Clone, Copy, PartialEq, Eq)]
enum Picker {
    Root,
    RunRoot,
    Profile,
    Script,
    SaveScript,
    History,
    Image,
}

enum Task {
    Picked(Picker, Option<PathBuf>),
    Scanned(u64, Vec<replay::Entry>),
    Loaded(Result<Box<replay::Replay>, String>),
    Exported(Result<PathBuf, String>),
    Stored(Result<(), String>),
}
#[derive(Default)]
struct Live {
    meta: Option<Box<Meta>>,
    dir: PathBuf,
    origin: Option<Instant>,
    pending: bool,
    stopping: bool,
    data: Vec<Traces>,
    missing: Vec<u8>,
    gaps: u64,
    events: Vec<Log>,
    saved: Vec<Progress>,
    finish: std::collections::BTreeMap<u32, experiment::Delivery>,
    example: bool,
}
impl Live {
    fn new(schema: &Schema) -> Self {
        let data = schema
            .groups
            .iter()
            .map(|g| {
                let slots = if g.query == "status" {
                    18_000_000
                } else {
                    24_000_000
                };
                Traces::new(g.fields.len(), (slots / g.fields.len().max(1)).min(500_000))
            })
            .collect();
        Self {
            data,
            ..Default::default()
        }
    }
    fn busy(&self) -> bool {
        self.pending || self.origin.is_some() || self.stopping
    }
    fn linked(&self) -> bool {
        !self.pending && self.busy() && self.plan().is_some()
    }
    fn plan(&self) -> Option<&experiment::script::Plan> {
        self.meta.as_ref()?.plan.as_deref()
    }
    fn rows(&self) -> u64 {
        self.data.first().map_or(0, Traces::end)
    }
    fn name(&self) -> &str {
        self.meta.as_ref().map_or(
            if self.example {
                "模拟曲线"
            } else {
                "未开始实验"
            },
            |m| m.name.as_str(),
        )
    }
    fn start(&self) -> &str {
        self.meta.as_ref().map_or("", |m| &m.started)
    }
    fn elapsed(&self) -> u64 {
        self.origin
            .map_or_else(|| self.rows(), |v| v.elapsed().as_secs())
    }
    fn committed(&self) -> u64 {
        self.saved
            .iter()
            .filter(|p| p.file.ends_with(".csv"))
            .map(|p| p.confirmed)
            .min()
            .unwrap_or(0)
    }
}

pub(crate) struct Studio {
    ctx: Context,
    home: PathBuf,
    sim: bool,
    engine: Engine,
    schema: Schema,
    config: Settings,
    disk: Settings,
    dirty_at: Option<Instant>,
    store_pending: bool,
    writes: Vec<std::thread::JoinHandle<()>>,
    skin: Skin,
    sidebar_art: shell::SidebarArt,
    page: Page,
    dialog: Option<Dialog>,
    dialog_focus: Option<(Dialog, Option<Id>)>,
    tx: Sender<Task>,
    rx: Receiver<Task>,
    message: String,
    error: bool,
    expires: Instant,
    picker: bool,
    exit_requested: bool,
    allow_close: bool,
    finished: bool,
    ports: Vec<String>,
    open: [Option<Port>; 2],
    test: Vec<String>,
    test_time: String,
    connecting: [bool; 2],
    testing: bool,
    live: Live,
    charts: Charts,
    heater: heating::Panel,
    gas: flow::Panel,
    editor: script::Editor,
    library: history_view::Library,
    form: launch::Form,
    settings_tab: usize,
    settings_logo: Option<settings::OrganizationLogo>,
    export: Option<export::Form>,
    profile_choice: Option<PathBuf>,
    progress_open: bool,
}

pub(super) fn viewport(root: &Path, sim: bool) -> ViewportBuilder {
    let cfg = Settings::read(&config::home(root, sim));
    let mut builder = crate::theme::viewport()
        .with_title("Serial24")
        .with_inner_size(cfg.size)
        .with_min_inner_size([1036., 476.])
        .with_max_inner_size([3400., 4700.]);
    if let Some(pos) = cfg.position {
        builder = builder.with_position(pos)
    }
    builder
}

impl Studio {
    fn engine(ctx: &Context, device: Arc<devices::Device>, sim: bool) -> Engine {
        let wake = ctx.clone();
        let mut notify = feedback::Notifier::new(sim, ctx.clone());
        let state = std::sync::Mutex::new(move |e: &Notice| notify.receive(e));
        Engine::new(device, sim, move |e| {
            if let Ok(mut on_notice) = state.lock() {
                on_notice(e)
            }
            wake.request_repaint()
        })
    }
    pub(crate) fn new(ctx: &Context, root: &Path, sim: bool) -> Self {
        crate::theme::install(ctx);
        if !cfg!(test) {
            let _ = experiment::platform::install_power_events();
        }
        let home = config::home(root, sim);
        let mut config = Settings::read(&home);
        let mut profile_error = None;
        let device = config
            .device
            .as_ref()
            .and_then(|p| match settings::load_profile(p, sim) {
                Ok(d) => Some(d),
                Err(msg) => {
                    profile_error = Some(msg);
                    None
                }
            })
            .unwrap_or_else(devices::array24);
        if profile_error.is_some() {
            config.device = None
        }
        let device = Arc::new(device);
        let schema = Schema::from_device(&device);
        let engine = Self::engine(ctx, device.clone(), sim);
        let (tx, rx) = mpsc::channel();
        let skin = Skin::new(config.palette, false, config.scale, false);
        skin.apply(ctx);
        let charts = Charts::new(&schema, &config);
        let gas = flow::Panel::new(&config);
        let editor = script::Editor::new(&home, &config);
        let dialog = editor.recovery.as_ref().map(|_| Dialog::Recover);
        let live = Live::new(&schema);
        let profile_choice = config.device.clone();
        let mut app = Self {
            ctx: ctx.clone(),
            engine,
            home,
            sim,
            schema,
            disk: config.clone(),
            config,
            skin,
            sidebar_art: shell::SidebarArt::load(ctx),
            dirty_at: None,
            store_pending: false,
            writes: Vec::new(),
            page: Page::Overview,
            dialog,
            dialog_focus: None,
            tx,
            rx,
            message: String::new(),
            error: false,
            expires: Instant::now(),
            picker: false,
            exit_requested: false,
            allow_close: false,
            finished: false,
            ports: vec![],
            open: [None, None],
            test: vec![],
            test_time: String::new(),
            connecting: [false; 2],
            testing: false,
            live,
            charts,
            heater: Default::default(),
            gas,
            editor,
            library: Default::default(),
            form: Default::default(),
            settings_tab: 0,
            settings_logo: None,
            export: None,
            profile_choice,
            progress_open: true,
        };
        if sim {
            app.config.ports[0].name = experiment::demo::BOARD.into();
            app.config.ports[1].name = experiment::demo::GAS.into();
            app.show_example(&device);
            if app.schema.array() && app.config.recent.is_none() {
                app.editor.show_example();
            }
        }
        app.send(Action::Refresh);
        app.scan();
        if let Some(e) = profile_error {
            app.fail(format!("设备配置不可用，已回到阵列板 · {e}"))
        }
        app
    }
    fn show_example(&mut self, device: &Arc<devices::Device>) {
        // Offline illustration only. No Engine connection or experiment files.
        use capture::Transport;
        let mut mock = experiment::demo::Demo(device.clone());
        let Ok(mut port) = mock.open(experiment::demo::BOARD, 115200) else {
            return;
        };
        for _ in 0..=300 {
            for (i, q) in device.queries().iter().enumerate() {
                let now = capture::clock::Monotonic::default();
                let frame = capture::exchange::transact(
                    &mut *port,
                    &now,
                    Duration::from_secs(1),
                    q.request,
                    q.framing,
                    || false,
                );
                let values = frame.ok().and_then(|f| q.decode(&f).ok());
                self.live.data[i].append(values.as_ref().map(|s| s.values.as_slice()));
            }
        }
        self.live.example = true;
        if !self.config.curves.contains_key(&self.schema.id) {
            self.charts.curves.on.extend(
                self.schema.groups[0]
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| {
                        if self.schema.array() {
                            [0, 1, 2, 3, 6, 7, 14, 15, 22, 23, 30, 31].contains(i)
                        } else {
                            *i < 8
                        }
                    })
                    .map(|(_, f)| f.key.clone()),
            );
        }
    }
    fn send(&mut self, a: Action) -> bool {
        match self.engine.send(a) {
            Ok(()) => true,
            Err(e) => {
                self.fail(e);
                false
            }
        }
    }
    fn flash(&mut self, msg: impl Into<String>) {
        self.set_message(msg.into(), false)
    }
    fn fail(&mut self, msg: impl Into<String>) {
        self.set_message(msg.into(), true)
    }
    fn set_message(&mut self, msg: String, error: bool) {
        if !error && self.error && Instant::now() < self.expires {
            return;
        }
        self.message = msg;
        self.error = error;
        self.expires = Instant::now() + Duration::from_secs(if error { 12 } else { 4 });
        self.ctx.request_repaint();
        self.ctx
            .request_repaint_after(Duration::from_secs(if error { 12 } else { 4 }));
    }
    fn go(&mut self, page: Page) {
        if page == self.page {
            return;
        }
        if self.page == Page::Heating && self.heater.preview {
            self.send(Action::Preview(false));
            self.heater.preview = false;
        }
        if self.page == Page::Flow {
            self.gas.monitoring = false;
        }
        if self.page == Page::Overview && !self.charts.pinned {
            self.charts.panel = false;
        }
        self.page = page;
        if page == Page::Heating
            && !self.live.busy()
            && self.open[0].is_some()
            && !self.heater.suspended
        {
            self.preview()
        }
        if page == Page::History {
            self.scan()
        }
    }
    fn scan(&mut self) {
        self.library.batch += 1;
        let batch = self.library.batch;
        let root = self.config.root.clone();
        let others = self.config.extra_dirs.clone();
        self.task(move || Task::Scanned(batch, replay::scan(&root, &others)));
    }
    fn task(&self, work: impl FnOnce() -> Task + Send + 'static) {
        drop(self.spawn(work));
    }
    fn write_task(&mut self, work: impl FnOnce() -> Task + Send + 'static) {
        self.writes.retain(|h| !h.is_finished());
        self.writes.push(self.spawn(work));
    }
    fn spawn(&self, work: impl FnOnce() -> Task + Send + 'static) -> std::thread::JoinHandle<()> {
        let tx = self.tx.clone();
        let ctx = self.ctx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        })
    }
    fn pick(&mut self, kind: Picker) {
        if self.picker {
            return;
        }
        self.picker = true;
        let name = self
            .export
            .as_ref()
            .map(|f| f.filename())
            .unwrap_or_default();
        let home = self.config.root.clone();
        self.task(move || {
            let d = rfd::FileDialog::new();
            let file = match kind {
                Picker::Root | Picker::RunRoot | Picker::History => {
                    d.set_directory(home).pick_folder()
                }
                Picker::Profile => d.add_filter("设备定义", &["json"]).pick_file(),
                Picker::Script => d.add_filter("配气脚本", &["txt"]).pick_file(),
                Picker::SaveScript => d
                    .add_filter("配气脚本", &["txt"])
                    .set_file_name("配气脚本.txt")
                    .save_file(),
                Picker::Image => d.set_file_name(name).save_file(),
            };
            Task::Picked(kind, file)
        });
    }
    fn handle_tasks(&mut self) {
        while let Ok(work) = self.rx.try_recv() {
            match work {
                Task::Picked(k, f) => {
                    self.picker = false;
                    if let Some(p) = f {
                        match k {
                            Picker::Profile => {
                                self.profile_choice = Some(p);
                                self.dialog = Some(Dialog::Profile)
                            }
                            Picker::RunRoot => {
                                if self.dialog == Some(Dialog::Start) {
                                    self.form.root = p.to_string_lossy().into_owned()
                                }
                            }
                            Picker::Root => {
                                self.config.root = p;
                                self.scan();
                            }
                            Picker::History => self.open_history(p),
                            Picker::Script => self.import_script(&p),
                            Picker::SaveScript => self.save_script(p, true),
                            Picker::Image => {
                                if let Some(f) = &mut self.export {
                                    f.path = p.to_string_lossy().into_owned()
                                }
                            }
                        }
                    }
                }
                Task::Scanned(n, v) => {
                    if n == self.library.batch {
                        self.library.records = v
                    }
                }
                Task::Loaded(r) => {
                    self.library.loading = false;
                    match r {
                        Ok(v) => self.loaded_history(*v),
                        Err(e) => self.fail(e),
                    }
                }
                Task::Exported(result) => self.export_result(result),
                Task::Stored(result) => {
                    self.store_pending = false;
                    if let Err(e) = result {
                        self.fail(e)
                    }
                }
            }
        }
    }

    fn dispatch(&mut self, n: Notice) {
        match n {
            Notice::Ports(list) => self.ports = list,
            Notice::Link(role, p) => {
                self.connecting[role.index()] = false;
                self.open[role.index()] = p;
                if role == Role::Board {
                    self.heater.disconnect();
                    self.test.clear();
                    self.testing = false;
                    self.test_time.clear();
                } else {
                    self.gas.reset_status()
                }
                self.flash(format!(
                    "{}{}",
                    role.label(),
                    if self.open[role.index()].is_some() {
                        "已打开"
                    } else {
                        "已断开"
                    }
                ));
            }
            Notice::Test(results) => {
                self.test = results;
                self.test_time = chrono::Local::now().format("%H:%M:%S").to_string();
                self.testing = false;
            }
            Notice::Preview(frame, msg) => {
                if self.heater.preview && !self.live.busy() {
                    self.heater.read(frame, true, &msg)
                }
            }
            Notice::Levels(levels) => self.heater.levels = levels,
            Notice::Readings(sec, values) => self.meter_readings(sec, values),
            Notice::Serviced(result) => self.meter_result(result),
            Notice::Heat(result) => {
                self.heater.waiting = false;
                match result {
                    Ok(h) => {
                        self.heater.sent = Some(h);
                        self.flash("24 路已发送，设备未提供设置确认")
                    }
                    Err(e) => self.fail(e),
                }
            }
            Notice::Meter(batch, d) => {
                if batch == experiment::Batch::Finish {
                    self.live.finish.insert(d.id, d.clone());
                }
                self.gas.receipt(batch, d)
            }
            Notice::GasDone(batch, results) => {
                let mut failed = vec![];
                for d in results {
                    if batch == experiment::Batch::Finish {
                        self.live.finish.insert(d.id, d.clone());
                    }
                    if d.status != Receipt::Confirmed {
                        failed.push(format!("MFC{}", d.id))
                    }
                    self.gas.receipt(batch, d)
                }
                if batch == experiment::Batch::Manual {
                    self.gas.finish_manual();
                }
                if !failed.is_empty() {
                    self.fail(format!("{} 未确认，请检查流量计", failed.join("、")))
                } else if batch == experiment::Batch::Manual {
                    self.flash("手动目标已应答，请核对实测流量")
                }
            }
            Notice::Started { dir, info, origin } => {
                self.dialog = None;
                self.form.name.clear();
                self.live = Live::new(&self.schema);
                self.live.dir = dir;
                self.live.origin = Some(origin);
                if let Some(plan) = info.plan.as_deref() {
                    self.gas.begin_plan(plan);
                }
                self.live.meta = Some(info);
                self.heater.begin();
                self.charts.view.reset();
                self.editor.follow = true;
                self.go(Page::Overview);
            }
            Notice::Sample(point) => {
                if self.schema.array() {
                    let data = point.values.get(1).and_then(|v| v.clone());
                    self.heater.read(data, false, "缺测")
                }
                if point.values.iter().any(Option::is_none) {
                    self.live.gaps += 1;
                }
                for (t, val) in self.live.data.iter_mut().zip(&point.values) {
                    t.append(val.as_deref());
                }
                if let Some(m) = self.live.meta.as_mut() {
                    let f = &mut m.frontier;
                    f.last = Some(point.sec);
                    if point.values.iter().all(Option::is_some) {
                        f.complete = f.last
                    }
                    if point.values.first().is_some_and(Option::is_some) {
                        f.sensor = f.last
                    }
                    if point.values.get(1).is_some_and(Option::is_some) {
                        f.heating = f.last
                    }
                }
            }
            Notice::Missing(m) => self.live.missing = m,
            Notice::Log(e) => {
                if e.kind == "加热告警" {
                    self.fail(e.message.clone())
                }
                self.live.events.push(e);
            }
            Notice::Saved(p) => self.live.saved = p,
            Notice::Stopping(outcome, why) => {
                self.live.stopping = true;
                self.live.origin = None;
                self.heater.suspended = true;
                self.heater.preview = false;
                if let Some(m) = self.live.meta.as_mut() {
                    m.outcome = outcome;
                    m.reason = why.clone()
                }
                self.dialog = Some(Dialog::ExitPending);
                if outcome.fault() {
                    self.fail(why)
                }
            }
            Notice::Ended(m) => {
                self.live.stopping = false;
                self.live.pending = false;
                self.live.origin = None;
                self.live.saved = m.files.clone();
                self.live.events = m.events.clone();
                let clean = m.clean();
                let label = m.outcome.label();
                let failure = m.outcome.fault() || !clean;
                self.live.meta = Some(m);
                self.scan();
                if self.exit_requested {
                    if clean {
                        self.draft_or_close()
                    } else {
                        self.dialog = Some(Dialog::ExitFailed)
                    }
                } else {
                    self.dialog = Some(Dialog::Results);
                    if failure {
                        self.fail("采集已停止，请检查收尾与文件结果")
                    } else {
                        self.flash(label)
                    }
                }
            }
            Notice::Blocked(which, e) => {
                use experiment::Operation;
                match which {
                    Operation::Link(role) => self.connecting[role.index()] = false,
                    Operation::ReadOnly => self.testing = false,
                    Operation::Heat => self.heater.waiting = false,
                    Operation::Manual => self.gas.finish_manual(),
                    Operation::Probe => self.gas.probing = false,
                    Operation::Service => {
                        self.gas.servicing = false;
                        self.gas.busy = false;
                    }
                }
                self.dispatch(Notice::Error(e));
            }
            Notice::Rejected(e) => {
                self.exit_requested = false;
                self.live.pending = false;
                self.heater.preview = false;
                self.form.problem = e.clone();
                self.form.checked = None;
                self.dialog = Some(Dialog::Start);
                self.fail(e)
            }
            Notice::Error(e) => {
                self.live.events.push(Log::new(None, "操作异常", &e));
                self.fail(e)
            }
        }
    }
    fn persist(&mut self) {
        self.config
            .curves
            .insert(self.schema.id.clone(), self.charts.curves.clone());
        self.config.split = self.charts.split;
        self.config.climate = self.charts.climate;
        self.config.pinned = self.charts.pinned;
        self.config.marks = self.charts.marks;
        if self.disk != self.config && !self.store_pending {
            let since = *self.dirty_at.get_or_insert_with(Instant::now);
            if since.elapsed() > Duration::from_millis(420) {
                self.disk = self.config.clone();
                self.dirty_at = None;
                self.store_pending = true;
                let home = self.home.clone();
                let save = self.disk.clone();
                self.write_task(move || Task::Stored(save.save(&home)))
            } else {
                self.ctx.request_repaint_after(Duration::from_millis(440))
            }
        }
    }
    pub(crate) fn draw(&mut self, ctx: &Context) {
        self.handle_tasks();
        while let Some(n) = self.engine.poll() {
            self.dispatch(n)
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.try_close()
        }
        if self.allow_close {
            ctx.send_viewport_cmd(ViewportCommand::Close)
        }
        let area = ctx.content_rect();
        let dark = match self.config.appearance {
            1 => true,
            2 => ctx.input(|i| i.raw.system_theme == Some(Theme::Dark)),
            _ => false,
        };
        let skin = Skin::new(
            self.config.palette,
            dark,
            self.config.scale,
            area.height() < 690. || area.width() < 1180.,
        );
        if self.skin != skin {
            self.skin = skin;
            skin.apply(ctx)
        }
        ctx.input(|i| {
            let vp = i.viewport();
            if !vp.maximized.unwrap_or(false)
                && !vp.minimized.unwrap_or(false)
                && !vp.fullscreen.unwrap_or(false)
            {
                if let Some(rect) = vp.inner_rect
                    && rect.width() >= 1035.
                    && rect.height() >= 475.
                {
                    self.config.size = rect.size().into()
                }
                if let Some(rect) = vp.outer_rect
                    && rect.min.is_finite()
                    && rect.left() > -30000.
                    && rect.top() > -30000.
                {
                    self.config.position = Some(rect.min.into());
                }
            }
        });
        self.chrome(ctx);
        self.windows(ctx);
        self.persist();
        self.autosave_draft();
        if self.live.busy() || self.heater.preview {
            ctx.request_repaint_after(Duration::from_millis(220))
        }
    }
    pub(crate) fn stats(&self) -> (Option<Rect>, usize, usize) {
        (
            self.charts.view.plot,
            self.charts.curves.on.len(),
            self.live.rows() as usize,
        )
    }
    pub(crate) fn finish(&mut self) {
        if self.finished {
            return;
        }
        self.finished = true;
        self.engine.shutdown();
        // Never race a previous preferences write or drop an export after
        // the native window closes. Reads and file pickers need not block exit.
        for handle in self.writes.drain(..) {
            if handle.join().is_err() {
                eprintln!("后台文件任务异常退出");
            }
        }
        if let Err(e) = self.config.save(&self.home) {
            eprintln!("{e}")
        }
        self.flush_draft();
    }
}
impl Drop for Studio {
    fn drop(&mut self) {
        self.finish()
    }
}
