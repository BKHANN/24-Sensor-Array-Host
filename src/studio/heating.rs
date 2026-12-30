use super::*;
use devices::heating::{DEFAULT_POWER_LIMIT_MW, MAX_POWER_MW};
use experiment::{Heat, alarms::Rules};
/// The board is mounted with channel 01 in the upper right. This transform is
/// its own inverse. Wire order and the stored vector always stay logical.
fn mounted(index: usize) -> usize {
    index / 6 * 6 + (5 - index % 6)
}

pub(super) struct Panel {
    power: bool,
    targets: [Vec<String>; 2],
    limit: u16,
    edit_limit: String,
    value: String,
    unapplied: bool,
    pub sent: Option<Heat>,
    pub waiting: bool,
    pub preview: bool,
    pub suspended: bool,
    pub(super) actual: Option<Arc<[f64]>>,
    seen: Option<Instant>,
    last_time: String,
    problem: String,
    pub levels: [u8; 24],
    rules: Rules,
    temp: Rules,
    alert_index: usize,
    selected: [bool; 24],
    lock: Option<[bool; 24]>,
    quantity: usize,
    expanded: Option<bool>,
    drag_start: Option<Pos2>,
    drag_base: [bool; 24],
    rule_error: String,
    readings: Traces,
    view: plot::View,
    hover: Option<usize>,
}
impl Default for Panel {
    fn default() -> Self {
        Self {
            power: false,
            targets: std::array::from_fn(|_| vec!["0".to_string(); 24]),
            limit: DEFAULT_POWER_LIMIT_MW,
            edit_limit: String::new(),
            value: "0".into(),
            unapplied: false,
            sent: None,
            waiting: false,
            preview: false,
            suspended: false,
            actual: None,
            seen: None,
            last_time: String::new(),
            problem: String::new(),
            levels: [0; 24],
            rules: Rules::default(),
            temp: Rules::default(),
            alert_index: 0,
            selected: [false; 24],
            lock: None,
            quantity: 2,
            expanded: None,
            drag_start: None,
            drag_base: [false; 24],
            rule_error: String::new(),
            readings: Traces::new(120, 7200),
            view: plot::View::default(),
            hover: None,
        }
    }
}
impl Panel {
    pub fn disconnect(&mut self) {
        // Do not carry the previous board's preview or unsent levels to a
        // new connection. Alarm rules are independent of setpoint drafts.
        self.targets = std::array::from_fn(|_| vec!["0".into(); 24]);
        self.value = "0".into();
        self.unapplied = false;
        self.power = false;
        self.readings = Traces::new(120, 7200);
        self.view.reset();
        self.last_time.clear();
        self.sent = None;
        self.actual = None;
        self.preview = false;
        self.seen = None;
        self.suspended = false;
        self.levels = [0; 24];
        self.problem.clear();
        self.waiting = false;
    }
    pub fn begin(&mut self) {
        self.seen = None;
        self.actual = None;
        self.preview = false;
        self.suspended = false;
        self.view.reset();
        self.levels = [0; 24];
        self.problem.clear();
    }
    pub fn read(&mut self, data: Option<Arc<[f64]>>, preview: bool, msg: &str) {
        if preview {
            self.readings.append(data.as_deref())
        }
        if data.is_some() {
            self.last_time = chrono::Local::now().format("%H:%M:%S").to_string();
            self.problem.clear();
        } else {
            self.problem = msg.to_owned()
        }
        self.seen = Some(Instant::now());
        self.actual = data;
    }
    fn target(&self) -> Heat {
        Heat {
            power: self.power,
            limit_mw: self.limit,
            values: self.targets[self.power as usize].clone(),
        }
    }
    fn selected_count(&self) -> usize {
        self.selected.iter().filter(|&&b| b).count()
    }
    fn toggle(&mut self, ids: &[usize]) {
        let value = ids.iter().any(|&i| !self.selected[i]);
        for &i in ids {
            self.selected[i] = value
        }
    }
    fn valid_value(&self, text: &str) -> bool {
        let max = if self.power { self.limit } else { 10_000 };
        !text.is_empty()
            && text.bytes().all(|b| b.is_ascii_digit())
            && text.parse::<u16>().is_ok_and(|v| v <= max)
    }
    fn apply_selected(&mut self) {
        if !self.valid_value(&self.value) || self.selected_count() == 0 {
            return;
        }
        for (target, selected) in self.targets[self.power as usize]
            .iter_mut()
            .zip(self.selected)
        {
            if selected {
                target.clone_from(&self.value);
            }
        }
        self.unapplied = false;
    }
    fn ready(&self) -> bool {
        !self.unapplied && self.target().encode().is_ok()
    }
    fn change_mode(&mut self, power: bool) {
        self.unapplied = false;
        self.power = power;
        self.value = self
            .selected
            .iter()
            .position(|&x| x)
            .map_or_else(|| "0".into(), |i| self.targets[power as usize][i].clone());
    }
    fn stale(&self) -> bool {
        self.seen
            .is_some_and(|at| at.elapsed() > Duration::from_millis(2350))
    }
    fn grid(&mut self, ui: &mut Ui, r: Rect, s: Skin, online: bool, active: bool) {
        let gap = if s.small { 4. } else { 7. };
        let control = if s.small { 25. } else { 28. };
        let w = (r.width() - control - gap * 5.) / 6.;
        let h = (r.height() - control - gap * 3.) / 4.;
        let origin = r.min + Vec2::splat(control);
        let card = |n: usize| {
            Rect::from_min_size(
                origin
                    + vec2(
                        (mounted(n) % 6) as f32 * (w + gap),
                        (n / 6) as f32 * (h + gap),
                    ),
                vec2(w, h),
            )
        };
        let toggle = |id: usize, rect: Rect, title: &str, help: &str| {
            let a = ui.interact(rect, ui.id().with(("axis", id)), Sense::click());
            if a.hovered() {
                ui.painter().rect_filled(rect, 4, s.hover);
            }
            ui.painter().text(
                rect.center(),
                Align2::CENTER_CENTER,
                title,
                FontId::proportional(s.size(12.)),
                s.muted,
            );
            let help = format!("{help} {}", if id < 6 { id + 1 } else { id - 5 });
            a.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, &help));
            focus(ui, &a, s);
            a.on_hover_text(help)
                .on_hover_cursor(CursorIcon::PointingHand)
                .clicked()
        };
        for n in 0..6 {
            let top = card(5 - n);
            let rect = Rect::from_min_size(pos2(top.left(), r.top()), vec2(w, control - 1.));
            if toggle(n, rect, &format!("列 {}", n + 1), "选择或取消整列") {
                self.toggle(&[5 - n, 11 - n, 17 - n, 23 - n]);
            }
        }
        for n in 0..4 {
            let rect =
                Rect::from_min_size(pos2(r.left(), card(n * 6).top()), vec2(control - 1., h));
            if toggle(n + 6, rect, &(n + 1).to_string(), "选择或取消整行") {
                self.toggle(&(6 * n..6 * n + 6).collect::<Vec<_>>())
            }
        }
        self.hover = None;
        let add = ui.input(|i| i.modifiers.command || i.modifiers.ctrl);
        let ptr = ui.input(|i| i.pointer.interact_pos());
        let mut drag = None;
        if let Some(start) = self.drag_start
            && let Some(pos) = ptr
        {
            let region = Rect::from_two_pos(start, r.clamp(pos));
            for n in 0..24 {
                self.selected[n] = region.intersects(card(n)) || self.drag_base[n]
            }
            drag = Some(region);
            if !ui.input(|i| i.pointer.primary_down()) {
                self.drag_start = None
            }
        }
        let stale = self.stale() || !active;
        let empty = if !online {
            "已断开"
        } else if self.seen.is_none() {
            "未回读"
        } else if stale {
            "已过期"
        } else {
            "缺测"
        };
        for n in 0..24 {
            let tile = card(n);
            let resp = ui.interact(tile, ui.id().with(("heater", n)), Sense::click_and_drag());
            if resp.drag_started() {
                self.drag_start = ui.input(|i| i.pointer.press_origin());
                self.drag_base = if add { self.selected } else { [false; 24] };
            }
            if resp.clicked() {
                if !add {
                    self.selected = [false; 24]
                }
                self.selected[n] = !self.selected[n];
                if !self.unapplied {
                    self.value = self.targets[self.power as usize][n].clone();
                }
            }
            let selected = self.selected[n];
            let target = &self.targets[self.power as usize][n];
            let valid = self.valid_value(target);
            let alarm = if stale { 0 } else { self.levels[n] };
            let edge = if !valid || alarm == 2 {
                s.bad
            } else if alarm == 1 {
                s.warn
            } else if selected {
                s.primary
            } else if resp.hovered() {
                s.edge
            } else {
                s.grid
            };
            let fill = if selected {
                tint(s.paper, s.primary, 0.068)
            } else if resp.hovered() {
                tint(s.paper, s.muted, 0.045)
            } else {
                s.paper
            };
            let p = ui.painter().with_clip_rect(tile);
            p.rect(
                tile,
                7,
                fill,
                stroke(
                    if !valid || selected || alarm > 0 {
                        1.65
                    } else {
                        1.
                    },
                    edge,
                ),
                StrokeKind::Inside,
            );
            let left = tile.left() + if w < 120. { 5. } else { 10. };
            let right = tile.right() - if w < 120. { 5. } else { 10. };
            let top = tile.top() + h * 0.19;
            let fs = if w < 116. { 12. } else { s.size(12.) };
            let target_unit = if self.power { "mW" } else { "mV" };
            p.text(
                pos2(left, top),
                Align2::LEFT_CENTER,
                format!("{:02}", n + 1),
                FontId::monospace(fs),
                if selected { s.primary } else { s.muted },
            );
            if selected {
                icon(&p, pos2(left + 22., top), Icon::Check, 12., s.primary)
            }
            if alarm > 0 || !valid {
                icon(
                    &p,
                    pos2(left + if selected { 36. } else { 23. }, top),
                    Icon::Warn,
                    12.,
                    edge,
                )
            }
            let tar = if w > 130. {
                format!("设 {target} {target_unit}")
            } else {
                format!("{target} {target_unit}")
            };
            p.text(
                pos2(right, top),
                Align2::RIGHT_CENTER,
                tar,
                FontId::monospace(fs),
                if valid { s.muted } else { s.bad },
            );
            let v = self.actual.as_deref().filter(|_| online && !stale);
            let unit = |v: f64, k: usize| match k {
                0 => format!("{v:.1}"),
                _ => format!("{v:.2}"),
            };
            let value = |k: usize| v.map_or_else(|| "—".into(), |d| unit(d[n + 24 * k], k));
            let volt = value(0);
            let mw = value(2);
            let ma = value(1);
            let main_col = if alarm > 0 { edge } else { s.ink };
            // Keep tabular digits while matching the unit text to the controls.
            let small = w < 144.;
            let reading = |number: &str, unit: &str, font: f32, space: f32, color: Color32| {
                let mut job = text::LayoutJob::default();
                let mut push = |txt: &str, font_id, gap| {
                    let mut fmt = TextFormat::simple(font_id, color);
                    fmt.valign = Align::Center;
                    job.append(txt, gap, fmt);
                };
                let available = if small { space } else { space - 26. };
                let px = font
                    .min(available / (number.chars().count() as f32 * 0.608))
                    .max(12.);
                push(number, FontId::monospace(px), 0.);
                if !small {
                    push(unit, FontId::proportional(s.size(13.)), 5.);
                }
                p.layout_job(job)
            };
            let width = right - left;
            let half = (width - 7.) * 0.5;
            let power_color = if alarm > 0 { edge } else { s.primary };
            let power = reading(&mw, "mW", s.size(13.), half, power_color);
            let current = reading(&ma, "mA", fs, half, s.muted);
            let stacked = v.is_some() && power.size().x + current.size().x + 6. > width;
            let middle = tile.top() + h * if stacked { 0.408 } else { 0.495 };
            let bottom = tile.top() + h * if stacked { 0.655 } else { 0.79 };
            let voltage = reading(
                &volt,
                "mV",
                s.size(14.),
                if small { width - 24. } else { width },
                main_col,
            );
            p.galley(
                pos2(left, middle - voltage.size().y * 0.5),
                voltage,
                main_col,
            );
            if small {
                // The short bottom row uses the shared key above the array.
                p.text(
                    pos2(right, middle),
                    Align2::RIGHT_CENTER,
                    "mV",
                    FontId::proportional(s.size(12.)),
                    s.muted,
                );
            }
            p.galley(
                pos2(left, bottom - power.size().y * 0.5),
                power,
                power_color,
            );
            if v.is_some() {
                let at = pos2(
                    right,
                    if stacked {
                        tile.top() + h * 0.875
                    } else {
                        bottom
                    },
                );
                p.galley(
                    Align2::RIGHT_CENTER.anchor_size(at, current.size()).min,
                    current,
                    s.muted,
                );
            } else {
                p.text(
                    pos2(right, bottom),
                    Align2::RIGHT_CENTER,
                    empty,
                    FontId::proportional(fs),
                    s.muted,
                );
            }
            if resp.hovered() {
                self.hover = Some(n)
            }
            focus(ui, &resp, s);
            let mut tip = format!(
                "{:02} 路 · 目标 {target} {target_unit}\n{volt} mV    {ma} mA    {mw} mW",
                n + 1
            );
            if let Some(data) = v {
                tip += &format!("\nADC  V {:.0}    I {:.0}", data[72 + n], data[96 + n]);
            }
            for (k, rule) in self.rules.0[n].iter().enumerate() {
                if rule.enabled {
                    tip += &format!(
                        "\n{}  {}–{}  ·  连续 {} 次",
                        ["电压", "功耗"][k],
                        rule.low,
                        rule.high,
                        rule.consecutive
                    )
                }
            }
            resp.widget_info(|| WidgetInfo::selected(WidgetType::Checkbox, true, selected, &tip));
            resp.on_hover_text(tip)
                .on_hover_cursor(CursorIcon::PointingHand);
        }
        if let Some(r) = drag {
            ui.painter().rect(
                r,
                0,
                s.focus.gamma_multiply(0.095),
                stroke(1., s.focus),
                StrokeKind::Inside,
            );
        }
    }
}

impl Studio {
    pub(super) fn preview(&mut self) {
        if self.send(Action::Preview(true)) {
            let h = &mut self.heater;
            h.preview = true;
            h.suspended = false;
            h.seen = None;
            h.actual = None;
            h.readings = Traces::new(120, 7200);
            h.view.reset();
        }
    }
    pub(super) fn heating(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let online = self.open[0].is_some();
        let busy = self.live.busy();
        let active = self.live.origin.is_some() || self.heater.preview;
        let panel = ui.available_rect_before_wrap();
        let small = panel.height() < 555.;
        let top = if small { 32. } else { 43. };
        let h = &mut self.heater;
        let max = if h.power { h.limit } else { 10_000 };
        let unit = if h.power { "mW" } else { "mV" };
        let info = if !online {
            "未连接"
        } else if h.preview {
            "预览中 · 1 Hz"
        } else if self.live.origin.is_some() {
            "采集中 · 1 Hz"
        } else {
            "未预览"
        };
        within(
            ui,
            "heat-input",
            Rect::from_min_size(panel.min, vec2(panel.width(), top)),
            |ui| {
                ui.horizontal_centered(|ui| {
                    for (power, name) in [(false, "恒电压"), (true, "恒功率")] {
                        if ui
                            .add_enabled(
                                !h.unapplied,
                                Button::selectable(h.power == power, s.text(name, 13.)),
                            )
                            .clicked()
                        {
                            h.change_mode(power)
                        }
                    }
                    ui.separator();
                    let help = format!("0–{max} {unit}，限非负整数");
                    let input = ui
                        .add_sized(
                            [78., s.height()],
                            s.field(&mut h.value)
                                .font(TextStyle::Monospace)
                                .horizontal_align(Align::Center),
                        )
                        .on_hover_text(&help);
                    name_control(&input, || format!("选中通道加热目标，{help}"));
                    if input.changed() {
                        h.unapplied = true;
                    }
                    ui.label(s.sub(unit));
                    let n = h.selected_count();
                    if s.button(
                        ui,
                        &format!("应用到选中  {n}"),
                        n > 0 && h.valid_value(&h.value),
                    )
                    .on_hover_text(&help)
                    .clicked()
                    {
                        h.apply_selected();
                    }
                    if h.unapplied {
                        if s.button(ui, "放弃输入", true).clicked() {
                            h.change_mode(h.power);
                        }
                    } else if !small {
                        ui.label(s.sub(help));
                    }
                    right(ui, |ui| {
                        let ok = h.ready();
                        if s.primary(
                            ui,
                            if h.waiting {
                                "等待发送"
                            } else {
                                "整板下发"
                            },
                            ok && h.valid_value(&h.value)
                                && online
                                && !h.waiting
                                && !self.live.stopping
                                && !self.live.pending,
                        )
                        .clicked()
                        {
                            self.dialog = Some(Dialog::Heat)
                        }
                        if s.button(ui, &format!("功率上限 {} mW", h.limit), !busy)
                            .on_hover_text("空闲时调整，重启后恢复 500 mW")
                            .clicked()
                        {
                            h.edit_limit = h.limit.to_string();
                            self.dialog = Some(Dialog::Limit);
                        }
                        if s.button(ui, "异常提示", true).clicked() {
                            h.temp = h.rules.clone();
                            h.alert_index = h.selected.iter().position(|&on| on).unwrap_or(0);
                            h.rule_error.clear();
                            self.dialog = Some(Dialog::Alerts)
                        }
                    });
                });
            },
        );
        let mut preview = false;
        let mut row = Rect::from_min_size(
            panel.min + vec2(0., top),
            vec2(panel.width(), if small { 26. } else { 35. }),
        );
        within(ui, "heater-ops", row, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().interact_size.y = 24.;
                s.dot(ui, if active { s.ok } else { s.muted }, info);
                if !busy && !h.preview && online && s.compact_button(ui, "重新预览").clicked() {
                    preview = true
                }
                if !h.last_time.is_empty() {
                    ui.label(s.sub(format!("上次回读 {}", h.last_time)));
                }
                if !h.valid_value(&h.value) {
                    ui.label(s.sub(format!("请输入 0–{max} 的整数")).color(s.bad));
                } else if h.unapplied {
                    ui.label(
                        s.sub(if h.selected_count() == 0 {
                            "输入未应用，请选择通道"
                        } else {
                            "输入未应用，请应用或放弃"
                        })
                        .color(s.warn),
                    );
                } else if let Err(e) = h.target().encode() {
                    ui.label(s.sub(e).color(s.bad));
                } else if active && !h.problem.is_empty() {
                    ui.label(s.sub("加热回读缺测").color(s.warn))
                        .on_hover_text(&h.problem);
                } else if active && h.stale() {
                    ui.label(s.sub("读数过期").color(s.warn));
                } else {
                    let state = if h.waiting {
                        "等待发送"
                    } else if h.sent.as_ref().is_some_and(|x| {
                        x.power == h.power && x.values == h.targets[h.power as usize]
                    }) {
                        "已发送，设备未确认"
                    } else {
                        "待下发"
                    };
                    ui.label(s.sub(state));
                    if !small {
                        ui.label(s.sub("写入 0 时实际电压仍可能约 1 V"));
                    }
                }
                right(ui, |ui| {
                    if ui
                        .add(Button::new(s.text("取消选择", 12.)).min_size(vec2(0., 24.)))
                        .clicked()
                    {
                        h.selected = [false; 24]
                    }
                    if ui
                        .add(Button::new(s.text("反选", 12.)).min_size(vec2(0., 24.)))
                        .clicked()
                    {
                        h.selected = h.selected.map(|v| !v)
                    }
                    if ui
                        .add(Button::new(s.text("全选", 12.)).min_size(vec2(0., 24.)))
                        .clicked()
                    {
                        h.selected = [true; 24]
                    }
                    if small {
                        ui.label(s.sub("电压 mV   功率 mW   电流 mA"));
                    }
                });
            });
        });
        let open = h.expanded.unwrap_or(!small);
        let right_side = open && small;
        let gap = if small { 4. } else { 10. };
        let footer = if small { 27. } else { 34. };
        let chart_h = if open && !small {
            (panel.height() * 0.275).max(145.)
        } else {
            0.
        };
        let mut grid = panel;
        grid.set_top(row.bottom() + gap);
        grid.set_bottom(panel.bottom() - footer - chart_h - gap);
        if right_side {
            grid.set_right(panel.right() - panel.width() * 0.305 - gap)
        }
        h.grid(ui, grid, s, online, active);
        row = Rect::from_min_size(
            pos2(panel.left(), grid.bottom() + gap),
            vec2(panel.width(), footer),
        );
        let observing = h.lock.unwrap_or(h.selected);
        let count = observing.iter().filter(|&&on| on).count();
        let readings = if h.preview {
            &h.readings
        } else {
            &self.live.data[1]
        };
        within(ui, "trend-bar", row, |ui| {
            ui.horizontal_centered(|ui| {
                ui.spacing_mut().interact_size.y = 24.;
                if ui
                    .add(
                        Button::new(
                            s.text(
                                if open {
                                    "−  加热趋势"
                                } else {
                                    "+  加热趋势"
                                },
                                13.,
                            )
                            .strong(),
                        )
                        .frame(false),
                    )
                    .clicked()
                {
                    h.expanded = Some(!open)
                }
                for (index, name) in ["电压", "电流", "功率"].iter().enumerate() {
                    ui.selectable_value(&mut h.quantity, index, s.text(*name, 12.));
                }
                let mut locked = h.lock.is_some();
                if ui
                    .checkbox(&mut locked, s.text("锁定趋势通道", 12.))
                    .changed()
                {
                    h.lock = locked.then_some(h.selected)
                }
                let names = observing
                    .iter()
                    .enumerate()
                    .filter_map(|(n, &on)| on.then_some(format!("{:02}", n + 1)))
                    .collect::<Vec<_>>()
                    .join("、");
                ui.label(s.sub(if count == 0 {
                    "未选通道".into()
                } else if count <= 3 {
                    names.clone()
                } else {
                    format!("{count} 路")
                }))
                .on_hover_text(names);
                right(ui, |ui| {
                    if open {
                        if s.compact_button(
                            ui,
                            if h.view.x.is_some() {
                                "回到实时"
                            } else {
                                "暂停跟随"
                            },
                        )
                        .clicked()
                        {
                            if h.view.x.is_some() {
                                h.view.reset()
                            } else {
                                h.view.x = Some(plot::Span::auto(readings))
                            }
                        }
                        ui.label(s.sub(["mV", "mA", "mW"][h.quantity]));
                    }
                });
            });
        });
        if open {
            let rect = if right_side {
                Rect::from_min_max(
                    grid.right_top() + vec2(gap, 0.),
                    pos2(panel.right(), grid.bottom()),
                )
            } else {
                Rect::from_min_max(row.left_bottom(), panel.max)
            };
            let pens = plot::pens(&self.schema, 1, &self.charts.curves, s)
                .into_iter()
                .filter(|p| p.field / 24 == h.quantity && observing[p.field % 24])
                .collect::<Vec<_>>();
            ui.painter()
                .rect(rect, 8, s.paper, stroke(1., s.grid), StrokeKind::Inside);
            let graph = plot::Graph {
                data: readings,
                pens: &pens,
                plan: if h.preview { None } else { self.live.plan() },
                marks: self.charts.marks,
                dual: false,
                chart: 2,
                empty: "",
            };
            let body = rect.shrink(5.);
            h.view.hover = None;
            graph.interact(ui, body, &mut h.view);
            let mut d = plot::Drawing::default();
            graph.paint(&mut d, s, body, &h.view, false);
            d.draw(&ui.painter().with_clip_rect(rect));
            graph.overlay(
                ui,
                s,
                body,
                &h.view,
                if h.preview { "" } else { self.live.start() },
                &self.live.events,
            );
        }
        if preview {
            self.preview()
        }
    }

    pub(super) fn heat_dialog(&mut self, ui: &mut Ui, dialog: Dialog) {
        let s = self.skin;
        let h = &mut self.heater;
        match dialog {
            Dialog::Heat => {
                let target = h.target();
                if self.live.linked() {
                    ui.colored_label(
                        s.warn,
                        "正在执行联动实验，确认后会在采集间隙改变整板加热目标并记录变更。",
                    );
                }
                let changed = |i: usize| {
                    h.sent.as_ref().is_none_or(|old| {
                        old.power != target.power
                            || old.values[i].parse::<u16>().ok()
                                != target.values[i].parse::<u16>().ok()
                    })
                };
                let n = (0..24).filter(|&i| changed(i)).count();
                let description = if h.sent.is_none() {
                    "首次写入 · 上次目标未知".into()
                } else {
                    format!("修改 {n} 路 · 其余 {} 路也将写入", 24 - n)
                };
                ui.label(
                    s.text(
                        format!(
                            "{} · {}   /   整板 24 路    {description}",
                            target.mode(),
                            target.unit()
                        ),
                        14.,
                    )
                    .strong(),
                );
                ui.label(
                    s.sub("与阵列位置一致。上行为本次目标，下行为上次发送值。未选通道也会写入。"),
                );
                ui.scope(|ui| {
                    ui.spacing_mut().item_spacing = vec2(5., 4.);
                    let width = (ui.available_width() - 25.) / 6.;
                    for row in 0..4 {
                        ui.horizontal(|ui| {
                            for col in 0..6 {
                                let i = mounted(row * 6 + col);
                                let accent =
                                    changed(i) && (h.sent.is_some() || target.values[i] != "0");
                                let previous =
                                    h.sent.as_ref().map_or("上次 —".to_owned(), |t| {
                                        format!("上次 {} {}", t.values[i], t.unit())
                                    });
                                let r = ui
                                    .allocate_exact_size(
                                        vec2(width, if s.small { 42. } else { 54. }),
                                        Sense::hover(),
                                    )
                                    .0;
                                ui.painter().rect(
                                    r,
                                    5,
                                    if accent {
                                        tint(s.paper, s.primary, 0.09)
                                    } else {
                                        s.back
                                    },
                                    stroke(1., if accent { s.primary } else { s.grid }),
                                    StrokeKind::Inside,
                                );
                                within(ui, ("preview", i), r, |ui| {
                                    let center = r.center();
                                    let current = format!("{:02}   {:>5}", i + 1, target.values[i]);
                                    ui.painter().text(
                                        center - vec2(0., 9.),
                                        Align2::CENTER_CENTER,
                                        current,
                                        FontId::monospace(s.size(13.)),
                                        if accent { s.primary } else { s.ink },
                                    );
                                    ui.painter().text(
                                        center + vec2(0., 9.),
                                        Align2::CENTER_CENTER,
                                        &previous,
                                        FontId::proportional(s.size(12.)),
                                        s.muted,
                                    );
                                    let response =
                                        ui.interact(r, ui.id().with("label"), Sense::hover());
                                    response.widget_info(|| {
                                        WidgetInfo::labeled(
                                            WidgetType::Label,
                                            true,
                                            format!(
                                                "{} 路 {} {}，{previous}",
                                                i + 1,
                                                target.values[i],
                                                target.unit()
                                            ),
                                        )
                                    });
                                });
                            }
                        });
                    }
                });
                ui.label(
                    s.sub("设备不提供设置确认。写入 0 后实际电压可能仍约 1 V，请以实测值为准。")
                        .color(s.warn),
                );
                let can_send =
                    h.ready() && !h.waiting && !self.live.stopping && self.open[0].is_some();
                ui.horizontal(|ui| {
                    if s.button(ui, "取消", true).clicked() {
                        self.dialog = None
                    }
                    if s.primary(ui, "确认整板下发", can_send).clicked() {
                        self.dialog = None;
                        self.heater.waiting = self.send(Action::Heat(target));
                    }
                });
            }
            Dialog::Limit => {
                ui.label("24 路共用功率上限，软件重启后恢复 500 mW。");
                ui.horizontal(|ui| {
                    ui.add(s.field(&mut h.edit_limit).desired_width(115.));
                    ui.label("mW / 路");
                });
                let value = h.edit_limit.parse::<u16>().ok().filter(|v| {
                    h.edit_limit.bytes().all(|c| c.is_ascii_digit()) && *v <= MAX_POWER_MW
                });
                if value.is_none() {
                    ui.colored_label(s.bad, format!("请输入 0–{MAX_POWER_MW} 的整数"));
                }
                ui.label(
                    s.sub("固件可表示范围不等于器件额定范围。修改上限不改变现有目标或设备输出。"),
                );
                ui.horizontal(|ui| {
                    if s.button(ui, "取消", true).clicked() {
                        self.dialog = None
                    }
                    if s.primary(ui, "保存上限", value.is_some() && !self.live.busy())
                        .clicked()
                    {
                        h.limit = value.unwrap();
                        self.dialog = None
                    }
                });
            }
            Dialog::Alerts => {
                ui.label("仅提示有效读数连续越界，不改变输出或中断采集。");
                ui.horizontal(|ui| {
                    ComboBox::from_id_salt("alert-idx")
                        .selected_text(format!("通道 {:02}", h.alert_index + 1))
                        .show_ui(ui, |ui| {
                            for n in 0..24 {
                                ui.selectable_value(
                                    &mut h.alert_index,
                                    n,
                                    format!("通道 {:02}", n + 1),
                                );
                            }
                        });
                    if s.button(ui, "复制到选区", h.selected_count() > 0).clicked() {
                        for i in 0..24 {
                            if h.selected[i] {
                                h.temp.0[i] = h.temp.0[h.alert_index]
                            }
                        }
                    }
                    if s.button(ui, "复制到所有通道", true).clicked() {
                        let v = h.temp.0[h.alert_index];
                        h.temp.0.fill(v)
                    }
                });
                for (k, r) in h.temp.0[h.alert_index].iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut r.enabled, ["电压 mV", "功耗 mW"][k]);
                        ui.label("下限");
                        ui.add(DragValue::new(&mut r.low).speed(0.5));
                        ui.label("上限");
                        ui.add(DragValue::new(&mut r.high).speed(0.5));
                        ui.label("连续");
                        ui.add(DragValue::new(&mut r.consecutive).range(1..=u16::MAX));
                        ui.label("次");
                    });
                }
                if let Some(i) = h.temp.0.iter().position(|v| v.iter().any(|r| !r.valid())) {
                    h.rule_error = format!("{:02} 路上下限设置不正确", i + 1)
                } else {
                    h.rule_error.clear()
                }
                if !h.rule_error.is_empty() {
                    ui.colored_label(s.bad, &h.rule_error);
                }
                ui.horizontal(|ui| {
                    if s.button(ui, "取消", true).clicked() {
                        self.dialog = None
                    }
                    if s.primary(ui, "应用提示规则", h.rule_error.is_empty())
                        .clicked()
                    {
                        h.rules = h.temp.clone();
                        h.levels = [0; 24];
                        let _ = self.engine.send(Action::Rules(h.rules.clone()));
                        self.dialog = None;
                    }
                });
            }
            _ => (),
        }
    }
}

#[test]
fn separate_mode_buffers_revalidate_lower_limits_without_clamping_or_persisting() {
    let mut h = Panel::default();
    assert!(h.valid_value("0") && h.valid_value("10000"));
    assert!(
        ["10001", "-1", "1.0", "1e2", ""]
            .iter()
            .all(|v| !h.valid_value(v))
    );
    h.targets[0][5] = "2400".into();
    h.change_mode(true);
    assert!(h.target().values.iter().all(|v| v == "0"));
    assert_eq!(h.limit, 500);
    h.targets[1][5] = "501".into();
    assert!(h.target().encode().is_err());
    h.limit = 600;
    assert!(h.target().encode().is_ok());
    h.limit = 500;
    assert_eq!(h.targets[1][5], "501");
    assert!(h.target().encode().is_err());
    h.change_mode(false);
    assert_eq!(h.target().values[5], "2400");
    assert!(h.target().encode().is_ok());
    assert!(h.sent.is_none());
    assert_eq!(Panel::default().target().values[5], "0");
}
