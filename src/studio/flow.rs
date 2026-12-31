use super::*;
mod meter;
use devices::mfc::{FIRST_ADDRESS, Input, LAST_ADDRESS, MAX_METERS};
use experiment::{
    Batch, Delivery,
    script::{Meter, check_addresses},
};
// Keep unconfirmed changes available to "send modified" without describing
// an attempted write as a draft that never left the application.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum EditState {
    #[default]
    Clean,
    Unsent,
    Attempted,
}
#[derive(Default)]
pub(super) struct Row {
    pct: String,
    flow: String,
    sccm: bool,
    limit: f64,
    edit: EditState,
    missing: bool,
    pub delivery: Option<Delivery>,
    batch: Option<Batch>,
    last_sent: Option<(u8, String, String)>,
    measured: Option<Result<devices::mfc::Reading, String>>,
    observed_at: String,
}
impl Row {
    fn empty() -> Self {
        Self {
            limit: 100.,
            ..Default::default()
        }
    }
    fn input(&self) -> Input {
        let text = if self.sccm { &self.flow } else { &self.pct };
        if text.is_empty() {
            return Input::Missing;
        }
        let n = text.parse().unwrap_or(f64::NAN);
        if self.sccm {
            Input::Sccm(n)
        } else {
            Input::Percent(n)
        }
    }
    fn validated(&self, m: &Meter) -> Result<experiment::script::Setpoint, String> {
        m.parse_target(if self.sccm { &self.flow } else { &self.pct }, self.sccm)
    }
    fn update(&mut self, m: &Meter) {
        let t = self.validated(m).ok();
        if self.sccm {
            self.pct = t.map_or_else(String::new, |t| {
                format!("{:.2}", t.percent.parse::<f64>().unwrap_or_default())
            });
        } else {
            self.flow = t.map_or_else(String::new, |t| format!("{:.2}", t.sccm));
        }
        // A new draft must never inherit a previous command's receipt.
        // Keep the previous command available in the separate history column.
        self.missing = false;
        self.edit = EditState::Unsent
    }
}
fn check_local_meters(meters: &[Meter]) -> Result<(), String> {
    check_addresses(meters)?;
    if let Some(m) = meters
        .iter()
        .find(|m| !m.full_scale.is_finite() || m.full_scale <= 0.)
    {
        return Err(format!("MFC{} 的额定满量程必须大于 0", m.id));
    }
    Ok(())
}
fn source(batch: Batch) -> String {
    match batch {
        Batch::Manual => "手动".into(),
        Batch::Finish => "收尾".into(),
        Batch::Step(i) => format!("步骤 {}", i + 1),
    }
}
impl Row {
    fn modified(&self) -> bool {
        self.edit != EditState::Clean
    }
    pub(super) fn has_reading(&self) -> bool {
        matches!(self.measured, Some(Ok(_)))
    }
    fn draft_note(&self, id: u32) -> Option<String> {
        if self.delivery.is_none() || self.input() == Input::Missing {
            return None;
        }
        if self.edit == EditState::Unsent {
            Some(format!("MFC{id} 手动目标未下发 · 上方回执仅对应最近指令"))
        } else if self.batch != Some(Batch::Manual) {
            Some(format!("MFC{id} 保留上次手动输入 · 回执对应最近的脚本指令"))
        } else {
            None
        }
    }
    fn reset_receipt(&mut self) {
        self.delivery = None;
        self.batch = None;
        self.last_sent = None;
    }
    fn status(
        &self,
        s: Skin,
        current: Option<Batch>,
        linked: bool,
        address: u8,
    ) -> (String, String, Color32, String) {
        if linked && current.is_none() {
            return ("—".into(), "未参与".into(), s.muted, String::new());
        }
        if let Some(batch) = current
            && self.batch != Some(batch)
        {
            return (source(batch), "待下发".into(), s.warn, String::new());
        }
        if self.last_sent.is_some() && self.batch.is_none() {
            return (
                source(Batch::Manual),
                "待下发".into(),
                s.warn,
                String::new(),
            );
        }
        let Some((batch, d)) = self
            .batch
            .zip(self.delivery.as_ref())
            .filter(|(_, d)| d.address == address)
        else {
            return (
                "—".into(),
                if self.edit == EditState::Unsent {
                    "未下发"
                } else {
                    "未验证"
                }
                .into(),
                s.muted,
                String::new(),
            );
        };
        let label = match (d.status, d.attempts) {
            (Receipt::Waiting, 2) => "补发中",
            (Receipt::Confirmed, 2) => "补发已应答",
            _ => d.status.label(),
        };
        let color = match d.status {
            Receipt::Confirmed => s.ok,
            Receipt::Unconfirmed => s.bad,
            Receipt::Retry => s.warn,
            Receipt::Waiting => s.focus,
            Receipt::Unsent => s.muted,
        };
        let command = format!("{} · {}%", source(batch), d.percent);
        let detail = format!(
            "MFC{}  地址 {}  {}  尝试 {} 次\n发送    {}\n结果    {}\n{}",
            d.id,
            d.address,
            command,
            d.attempts,
            d.sent_at.as_deref().unwrap_or("—"),
            d.result_at.as_deref().unwrap_or("—"),
            d.message
        );
        (command, label.into(), color, detail)
    }
}
pub(super) struct Panel {
    pub rows: Vec<Row>,
    pub configuring: bool,
    pub busy: bool,
    pub probing: bool,
    pub monitoring: bool,
    pub servicing: bool,
    show_details: bool,
    last_probe: Option<Instant>,
    device: meter::DevicePanel,
    problem: String,
    first: u8,
    rebuild_addresses: bool,
    count: usize,
}
impl Panel {
    pub fn new(config: &Settings) -> Self {
        Self {
            rows: config.meters.iter().map(|_| Row::empty()).collect(),
            busy: false,
            probing: false,
            monitoring: false,
            servicing: false,
            show_details: false,
            last_probe: None,
            device: Default::default(),
            configuring: false,
            problem: String::new(),
            first: config.first,
            rebuild_addresses: false,
            count: config.meters.len(),
        }
    }
    pub fn reset_status(&mut self) {
        for row in &mut self.rows {
            row.reset_receipt();
            row.measured = None;
        }
        self.probing = false;
        self.monitoring = false;
        self.servicing = false;
        self.device = Default::default();
        self.busy = false
    }
    pub fn finish_manual(&mut self) {
        self.busy = false;
        for r in &mut self.rows {
            r.last_sent = None;
        }
    }
    pub fn begin_plan(&mut self, plan: &experiment::script::Plan) {
        self.monitoring = false;
        for row in &mut self.rows {
            row.measured = None;
        }
        for meter in &plan.meters {
            if let Some(row) = self.rows.get_mut(meter.id.saturating_sub(1) as usize) {
                row.reset_receipt();
            }
        }
    }
    pub fn receipt(&mut self, batch: Batch, d: Delivery) {
        if let Some(r) =
            d.id.checked_sub(1)
                .and_then(|i| self.rows.get_mut(i as usize))
        {
            if batch == Batch::Manual
                && self.busy
                && r.last_sent.as_ref().is_some_and(|(address, pct, flow)| {
                    *address == d.address && pct == &r.pct && flow == &r.flow
                })
            {
                if d.status == Receipt::Confirmed {
                    r.edit = EditState::Clean;
                } else if d.attempts > 0 && r.modified() {
                    r.edit = EditState::Attempted;
                }
            }
            r.batch = Some(batch);
            if d.sent_at.is_some() {
                r.measured = None;
            }
            r.delivery = Some(d)
        }
    }
}

impl Studio {
    pub(super) fn meters(&self) -> Vec<Meter> {
        self.config
            .meters
            .iter()
            .zip(&self.gas.rows)
            .map(|(m, r)| m.meter(r.limit))
            .collect()
    }
    fn send_manual(&mut self, which: Vec<usize>) {
        let meters = self.meters();
        let mut empty = vec![];
        for (i, r) in self.gas.rows.iter_mut().enumerate() {
            r.missing = which.contains(&i) && r.input() == Input::Missing;
            if r.missing {
                empty.push(i + 1);
            }
        }
        if !empty.is_empty() {
            let list = if empty.len() > 1 && empty.windows(2).all(|p| p[0] + 1 == p[1]) {
                format!("MFC{} 至 MFC{}", empty[0], empty.last().unwrap())
            } else {
                empty
                    .iter()
                    .map(|n| format!("MFC{n}"))
                    .collect::<Vec<_>>()
                    .join("、")
            };
            self.gas.problem = format!("{list} 尚未填写，本次未发送");
            return;
        }
        let validate = || -> Result<Vec<(Meter, Input)>, String> {
            check_addresses(&meters)?;
            if which.is_empty() {
                return Err("没有已修改的手动目标".into());
            }
            let mut items = vec![];
            for &i in &which {
                let m = &meters[i];
                let input = self.gas.rows[i].input();
                self.gas.rows[i].validated(m)?;
                items.push((m.clone(), input));
            }
            Ok(items)
        };
        match validate() {
            Ok(items) => {
                if self.send(Action::Manual(items)) {
                    for i in which {
                        let r = &mut self.gas.rows[i];
                        r.reset_receipt();
                        r.last_sent = Some((meters[i].address, r.pct.clone(), r.flow.clone()));
                    }
                    self.gas.busy = true;
                    self.gas.problem.clear()
                }
            }
            Err(e) => self.gas.problem = e,
        }
    }
    pub(super) fn flow(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let linked = self.live.linked();
        let edit = !linked && !self.live.pending && !self.live.stopping && !self.gas.busy;
        let configure = edit && !self.live.busy() && !self.gas.probing;
        let can_send = edit && !self.gas.configuring && self.open[1].is_some();
        let editing = configure && self.gas.configuring;
        let width = ui.available_width();
        let compact = width < 1100.;
        let mut send = None;
        let mut changed = false;
        ui.horizontal(|ui| {
            ui.label(
                s.text(
                    if linked {
                        "脚本流量"
                    } else {
                        "手动流量"
                    },
                    15.,
                )
                .strong(),
            );
            ui.label(s.sub(format!(
                "{} 台  ·  {}",
                self.gas.rows.len(),
                if linked {
                    "脚本控制中"
                } else if self.open[1].is_some() {
                    "总线已打开"
                } else {
                    "总线未连接"
                }
            )));
            right(ui, |ui| {
                if s.button(ui, &format!("全部下发  {}", self.gas.rows.len()), can_send)
                    .clicked()
                {
                    send = Some((0..self.gas.rows.len()).collect())
                }
                let changed = self.gas.rows.iter().filter(|r| r.modified()).count();
                if s.primary(
                    ui,
                    &format!("下发已修改项  {changed}"),
                    can_send && changed > 0,
                )
                .clicked()
                {
                    send = Some(
                        self.gas
                            .rows
                            .iter()
                            .enumerate()
                            .filter_map(|(i, r)| r.modified().then_some(i))
                            .collect(),
                    );
                }
                if s.button(
                    ui,
                    if editing {
                        "完成配置"
                    } else {
                        "编辑设备配置"
                    },
                    configure,
                )
                .clicked()
                {
                    let result = check_local_meters(&self.meters());
                    if editing && let Err(e) = result {
                        self.gas.problem = e;
                    } else {
                        self.gas.configuring = !editing;
                        self.gas.problem.clear();
                    }
                }
                if s.button(ui, "设备数量与地址", configure).clicked() {
                    self.gas.first = self.config.first;
                    self.gas.rebuild_addresses = false;
                    self.gas.count = self.config.meters.len();
                    self.dialog = Some(Dialog::Addresses)
                }
            });
        });
        if linked {
            ui.label(s.sub(
                "只读 · 目标取自本次脚本，结束步骤沿用启动时确认的版本。手动目标不会覆盖脚本。",
            ));
        }
        let issues = check_local_meters(&self.meters()).err();
        if let Some(ref e) = issues {
            ui.colored_label(s.bad, e);
        }
        if !self.gas.problem.is_empty() {
            ui.colored_label(s.bad, &self.gas.problem);
        }
        self.meter_tools(ui, issues.is_none() && !editing);
        ui.add_space(5.);
        let step = self.live.plan().filter(|_| linked).map(|p| {
            let index = p.index(self.live.elapsed());
            if self.live.stopping || p.steps[index].finish() {
                (Batch::Finish, p.finish())
            } else {
                (Batch::Step(index), &p.steps[index])
            }
        });
        let gap = if compact { 4. } else { 8. };
        let pad = if compact { 8 } else { 14 };
        let mut widths = [55., 80., 52., 70., 62., 75., 87., 89., 115., 90., 86.];
        let free =
            (width - (2 * pad) as f32 - 20. - gap * 10. - widths.iter().sum::<f32>()).max(0.);
        for (i, w) in widths.iter_mut().enumerate() {
            *w += free
                * match i {
                    1 => 0.24,
                    8 => 0.22,
                    5 | 6 => 0.095,
                    _ => 0.05,
                };
        }
        let label = |ui: &mut Ui, msg: &str, i: usize| {
            let value = if matches!(i, 2..=6) && msg.parse::<f64>().is_ok() {
                s.sub(msg).monospace()
            } else {
                s.sub(msg)
            };
            ui.add_sized([widths[i], 28.], Label::new(value).truncate())
                .on_hover_text(msg);
        };
        s.panel(pad).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal(|ui| {
                for (i, t) in [
                    "编号",
                    "名称",
                    "地址",
                    "满量程",
                    "上限 %",
                    if linked { "脚本 %" } else { "手动 %" },
                    "目标 sccm",
                    "实测 sccm",
                    "最近指令",
                    "指令应答",
                    "操作",
                ]
                .into_iter()
                .enumerate()
                {
                    label(ui, t, i)
                }
            });
            ui.separator();
            ScrollArea::vertical()
                .auto_shrink([false, true])
                .max_height((ui.available_height() - 22.).max(75.))
                .show(ui, |ui| {
                    for (i, (cfg, r)) in self
                        .config
                        .meters
                        .iter_mut()
                        .zip(&mut self.gas.rows)
                        .enumerate()
                    {
                        ui.push_id(i, |ui| {
                            let target = step
                                .and_then(|(_, step)| step.targets.iter().find(|t| t.id == cfg.id));
                            ui.horizontal(|ui| {
                                ui.add_sized(
                                    [widths[0], 30.],
                                    Label::new(s.text(format!("MFC{}", cfg.id), 12.)),
                                );
                                let old = (cfg.address, cfg.full_scale, r.limit);
                                if editing {
                                    ui.add_sized(
                                        [widths[1], s.height()],
                                        s.field(&mut cfg.name).font(TextStyle::Button),
                                    );
                                    ui.add_sized(
                                        [widths[2], s.height()],
                                        DragValue::new(&mut cfg.address)
                                            .range(FIRST_ADDRESS..=LAST_ADDRESS)
                                            .clamp_existing_to_range(false)
                                            .speed(0.1),
                                    )
                                    .on_hover_text("十进制地址 33–39，对应设备号 1–7");
                                    ui.add_sized(
                                        [widths[3], s.height()],
                                        DragValue::new(&mut cfg.full_scale)
                                            .speed(0.25)
                                            .max_decimals(6),
                                    )
                                    .on_hover_text("额定满量程（100%）· sccm");
                                    ui.add_sized(
                                        [widths[4], s.height()],
                                        DragValue::new(&mut r.limit)
                                            .range(100.0..=150.0)
                                            .speed(0.2),
                                    );
                                } else {
                                    label(ui, &cfg.name, 1);
                                    label(ui, &cfg.address.to_string(), 2);
                                    label(ui, &cfg.full_scale.to_string(), 3);
                                    label(ui, &r.limit.to_string(), 4);
                                }
                                let meter = cfg.meter(r.limit);
                                if old != (cfg.address, cfg.full_scale, r.limit) {
                                    changed = true;
                                    r.reset_receipt();
                                    r.measured = None;
                                    if r.input() != Input::Missing {
                                        r.update(&meter)
                                    }
                                }
                                if linked {
                                    label(
                                        ui,
                                        &target.map_or_else(|| "—".into(), |t| t.percent.clone()),
                                        5,
                                    );
                                    label(
                                        ui,
                                        &target.map_or_else(
                                            || "—".into(),
                                            |t| format!("{:.2}", t.sccm),
                                        ),
                                        6,
                                    );
                                } else {
                                    ui.add_enabled_ui(edit && !editing, |ui| {
                                        for j in 0..2 {
                                            let text =
                                                if j == 0 { &mut r.pct } else { &mut r.flow };
                                            let resp = ui.add_sized(
                                                [widths[j + 5], s.height()],
                                                s.field(text)
                                                    .font(TextStyle::Monospace)
                                                    .horizontal_align(Align::Center)
                                                    .hint_text("—"),
                                            );
                                            name_control(&resp, || {
                                                format!(
                                                    "MFC{} 手动目标，{}",
                                                    cfg.id,
                                                    if j == 0 {
                                                        "满量程百分比"
                                                    } else {
                                                        "sccm"
                                                    }
                                                )
                                            });
                                            if resp.changed() {
                                                changed = true;
                                                r.sccm = j == 1;
                                                r.update(&meter)
                                            }
                                        }
                                    });
                                }
                                r.measured_cell(ui, s, widths[7], cfg.full_scale);
                                let current = target.and(step.map(|(batch, _)| batch));
                                let (command, text, c, detail) =
                                    r.status(s, current, linked, cfg.address);
                                ui.add_sized(
                                    [widths[8], 30.],
                                    Label::new(s.sub(command)).truncate(),
                                )
                                .on_hover_text(&detail);
                                ui.add_sized(
                                    [widths[9], 30.],
                                    Label::new(s.sub(text).color(c)).truncate(),
                                )
                                .on_hover_text(detail);
                                if ui
                                    .add_enabled(
                                        can_send && issues.is_none(),
                                        Button::new(s.text("本行下发", 13.))
                                            .stroke(s.button_edge())
                                            .min_size(vec2(widths[10], s.height())),
                                    )
                                    .clicked()
                                {
                                    send = Some(vec![i]);
                                }
                            });
                            if self.gas.show_details && r.measured.is_some() {
                                r.details(ui, s, cfg.full_scale);
                            }
                            if !linked && let Some(note) = r.draft_note(cfg.id) {
                                ui.label(s.sub(note).color(s.warn));
                            }
                            if !linked
                                && (r.missing
                                    || r.input() != Input::Missing
                                    || cfg.full_scale <= 0.)
                                && let Err(e) = r.validated(&cfg.meter(r.limit))
                            {
                                ui.label(s.sub(e).color(s.bad));
                            }
                            ui.separator();
                        });
                    }
                });
        });
        if changed {
            self.gas.problem.clear();
        }
        if let Some(v) = send {
            self.send_manual(v)
        }
    }
    pub(super) fn addresses(&mut self, ui: &mut Ui) {
        let s = self.skin;
        ui.horizontal(|ui| {
            ui.label("设备数量");
            ui.add(
                DragValue::new(&mut self.gas.count)
                    .range(1..=MAX_METERS)
                    .clamp_existing_to_range(false),
            );
        });
        ui.horizontal(|ui| {
            ui.label("首地址（十进制）");
            ui.add(
                DragValue::new(&mut self.gas.first)
                    .range(FIRST_ADDRESS..=LAST_ADDRESS)
                    .clamp_existing_to_range(false),
            );
            if s.button(ui, "默认地址", true).clicked() {
                self.gas.first = FIRST_ADDRESS;
                self.gas.rebuild_addresses = true;
            }
        });
        let n = self.gas.count;
        let first = self.gas.first;
        let valid = (1..=MAX_METERS).contains(&n)
            && first >= FIRST_ADDRESS
            && n + first as usize <= LAST_ADDRESS as usize + 1;
        if !valid {
            ui.colored_label(
                s.bad,
                "红色流量计仅支持 33–39（0x21–0x27），请核对数量和首地址。",
            );
        }
        let rebuild = self.gas.rebuild_addresses || first != self.config.first;
        if rebuild && valid {
            ui.colored_label(
                s.warn,
                format!("应用后将从 {first} 开始按编号连续分配，替换自定义地址。"),
            );
        } else {
            ui.label(s.sub("保留已有地址。更改首地址或选择默认地址可重新连续分配。"));
        }
        if n < self.config.meters.len() {
            ui.colored_label(s.warn, "缩减数量将移除末尾设备的配置与未发送目标。");
        }
        ui.horizontal(|ui| {
            if s.button(ui, "取消", true).clicked() {
                self.dialog = None
            }
            if s.primary(ui, "应用配置", valid && !self.live.busy())
                .clicked()
            {
                self.config.meters.truncate(n);
                self.gas.rows.truncate(n);
                for i in self.config.meters.len()..n {
                    self.config
                        .meters
                        .push(config::MeterConfig::new(i as u32 + 1, first + i as u8));
                    self.gas.rows.push(Row::empty());
                }
                if rebuild {
                    for (i, m) in self.config.meters.iter_mut().enumerate() {
                        m.address = first + i as u8
                    }
                    self.config.first = first;
                }
                self.gas.reset_status();
                self.gas.problem.clear();
                self.dialog = None
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn attempted_manual_target_is_not_labeled_as_unsent() {
        let cfg = Settings::default();
        let s = Skin::new(0, false, 0, false);
        let mut panel = Panel::new(&cfg);
        let m = cfg.meters[0].meter(100.);
        let row = &mut panel.rows[0];
        row.pct = "12".into();
        row.update(&m);
        row.last_sent = Some((m.address, row.pct.clone(), row.flow.clone()));
        panel.busy = true;
        let mut d = Delivery {
            id: m.id,
            address: m.address,
            percent: "12".into(),
            attempts: 1,
            sent_at: None,
            result_at: None,
            status: Receipt::Waiting,
            message: String::new(),
        };
        for (status, attempts, text) in [
            (Receipt::Waiting, 1, "等待应答"),
            (Receipt::Retry, 1, "待补发"),
            (Receipt::Waiting, 2, "补发中"),
            (Receipt::Unconfirmed, 2, "未确认"),
        ] {
            d.attempts = attempts;
            d.status = status;
            panel.receipt(Batch::Manual, d.clone());
            let row = &panel.rows[0];
            assert_eq!(row.status(s, None, false, m.address).1, text);
            assert!(row.modified() && row.draft_note(m.id).is_none());
        }
        panel.finish_manual();
        let row = &mut panel.rows[0];
        assert!(row.draft_note(m.id).is_none());
        row.pct = "25".into();
        row.update(&m);
        assert!(row.draft_note(m.id).unwrap().contains("手动目标未下发"));
        let (command, result, ..) = row.status(s, None, false, m.address);
        assert_eq!(
            (command.as_str(), result.as_str()),
            ("手动 · 12%", "未确认")
        );
    }
    #[test]
    fn manual_send_preflights_every_row_and_distinguishes_blank_from_zero() {
        let dir = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let mut app = Studio::new(&ctx, dir.path(), true);
        assert!(app.send(Action::Connect(
            Role::Gas,
            Port {
                name: experiment::demo::GAS.into(),
                baud: 115200
            }
        )));
        while app.open[1].is_none() {
            app.dispatch(app.engine.recv(Duration::from_secs(3)).unwrap());
        }
        let m = app.meters();
        assert_eq!(m.len(), 6);
        assert_eq!(m[5].address, 38);
        let row = &mut app.gas.rows[0];
        row.pct = "12".into();
        row.update(&m[0]);
        assert_eq!(row.flow, "24.00");
        app.send_manual((0..6).collect());
        assert!(!app.gas.busy && app.gas.problem.contains("本次未发送"));
        assert!(app.gas.rows[1..].iter().all(|row| row.missing));
        assert!(app.engine.recv(Duration::from_millis(40)).is_none());
        let row = &mut app.gas.rows[5];
        row.sccm = true;
        row.flow = "0".into();
        row.update(&m[5]);
        assert_eq!(row.pct, "0.00");
        app.send_manual(vec![0, 5]);
        assert!(app.gas.busy);
        while app.gas.busy {
            app.dispatch(app.engine.recv(Duration::from_secs(3)).unwrap());
        }
        for i in [0, 5] {
            let row = &app.gas.rows[i];
            let receipt = row.delivery.as_ref().unwrap();
            assert_eq!(receipt.status, Receipt::Confirmed);
            assert_eq!(receipt.address, m[i].address);
            assert!(!row.modified());
        }
        assert!(app.gas.rows[1..5].iter().all(|r| r.delivery.is_none()));
        let row = &mut app.gas.rows[5];
        row.flow = "300".into();
        row.update(&m[5]);
        assert!(row.pct.is_empty() && row.modified());
        assert_eq!(row.delivery.as_ref().unwrap().percent, "0");
        row.limit = 150.;
        row.update(&app.config.meters[5].meter(row.limit));
        assert_eq!(row.pct, "150.00");
        assert_eq!(
            row.validated(&app.config.meters[5].meter(row.limit))
                .unwrap()
                .code,
            65535
        );
        app.finish();
        let fresh = Studio::new(&ctx, dir.path(), true);
        assert!(
            fresh
                .gas
                .rows
                .iter()
                .all(|r| r.input() == Input::Missing && r.limit == 100.)
        );
    }
}
