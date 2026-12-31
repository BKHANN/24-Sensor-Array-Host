use super::*;
use experiment::Heat;
use experiment::replay::{Entry, Replay};
#[derive(Default)]
pub(super) struct Library {
    pub batch: u64,
    pub loading: bool,
    pub records: Vec<Entry>,
    pub detail: Option<Box<Detail>>,
    query: String,
    date: String,
    kind: usize,
    state: usize,
}
pub(super) struct Detail {
    pub replay: Replay,
    pub charts: Charts,
    pub tab: usize,
    heat_channels: [bool; 24],
    heat_quantity: usize,
}

fn flag(s: Skin, o: Outcome) -> Color32 {
    if o == Outcome::Completed {
        s.ok
    } else if o.fault() {
        s.bad
    } else {
        s.muted
    }
}
pub(super) fn summary(ui: &mut Ui, s: Skin, m: &Meta, dir: &Path) {
    ui.horizontal_wrapped(|ui| {
        ui.label(s.text(&m.name, 15.).strong());
        s.pill(ui, &m.kind, s.muted);
        if m.simulated {
            s.pill(ui, "模拟", s.warn)
        }
        s.pill(ui, m.outcome.label(), flag(s, m.outcome));
        let end = m.ended.as_deref().unwrap_or("尚无结束记录");
        ui.label(s.sub(format!(
            "{}  →  {end}    ·    {} 行",
            m.started,
            m.frontier.rows()
        )));
    });
    ui.label(s.sub(format!(
        "{}    ·    {} v{}    ·    {}",
        dir.display(),
        m.schema.id,
        m.schema.revision,
        m.reason
    )));
    ui.horizontal_wrapped(|ui| {
        for (port, label) in m.ports.iter().zip(["主串口", "流量计总线"]) {
            if let Some(p) = port {
                ui.label(s.sub(format!("{label}  {}  ·  {} baud", p.name, p.baud)));
            }
        }
    });
    ui.separator();
    let f = m.frontier;
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(207.);
            ui.label(s.text("采样序号", 14.).strong());
            for (label, v) in [
                ("最后采样", f.last),
                ("最后完整有效", f.complete),
                ("传感器最后有效", f.sensor),
                ("加热最后有效", f.heating),
            ] {
                if !m.schema.array() && label == "加热最后有效" {
                    continue;
                }
                ui.horizontal(|ui| {
                    ui.label(s.sub(label));
                    right(ui, |ui| ui.monospace(count_opt(v)));
                });
            }
        });
        // A vertical separator otherwise fills the entire scrollable height.
        ui.add_space(14.);
        ui.vertical(|ui| {
            ui.label(s.text("文件保存", 14.).strong());
            for file in &m.files {
                ui.horizontal_wrapped(|ui| {
                    cell(
                        ui,
                        148.,
                        22.,
                        Align::Min,
                        Label::new(s.text(&file.file, 13.).monospace()).truncate(),
                    );
                    let label = if file.file == archive::META && file.ok() {
                        "已保存".into()
                    } else {
                        format!("已确认 {} 行", file.confirmed)
                    };
                    ui.label(s.sub(label).color(if file.ok() { s.ok } else { s.bad }));
                });
                if let Some(err) = &file.error {
                    let detail =
                        if file.file.ends_with(".csv") && file.confirmed < m.frontier.rows() {
                            format!(
                                "第 {}–{} 秒未确认 · {err}",
                                file.confirmed,
                                m.frontier.rows() - 1
                            )
                        } else {
                            err.clone()
                        };
                    ui.label(s.sub(detail).color(s.bad));
                }
                if let Some(path) = &file.recovery {
                    ui.label(
                        s.sub(format!("恢复文件    {path}    {} 行", file.recovered))
                            .color(s.warn),
                    );
                }
                if let Some(err) = &file.recovery_error {
                    ui.label(s.sub(format!("恢复失败    {err}")).color(s.bad));
                }
            }
        });
    });
    if let Some(plan) = &m.plan {
        ui.separator();
        ui.label(s.text("流量计收尾", 14.).strong());
        if m.finish.is_empty() {
            ui.label(s.sub("收尾尚无确认结果"));
        }
        for r in &m.finish {
            ui.horizontal_wrapped(|ui| {
                ui.label(s.text(
                    format!(
                        "MFC{}   地址 {}   目标 {}%   ·   {} 次",
                        r.id, r.address, r.percent, r.attempts
                    ),
                    13.,
                ));
                ui.label(
                    s.sub(r.status.label())
                        .color(if r.status == Receipt::Confirmed {
                            s.ok
                        } else {
                            s.bad
                        }),
                );
                ui.label(s.sub(&r.message));
            });
        }
        ui.label(s.sub(format!(
            "{}   ·   {} 步   ·   加热设定保持不变",
            plan.source,
            plan.steps.len()
        )));
    }
}
pub(super) fn events(ui: &mut Ui, s: Skin, log: &[Log], allow_seek: bool) -> Option<u64> {
    let mut seek = None;
    if log.is_empty() {
        ui.label(s.sub("尚无事件"));
    }
    for e in log.iter().rev() {
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 22.;
            cell(
                ui,
                185.,
                22.,
                Align::Min,
                Label::new(s.sub(&e.at).monospace()).truncate(),
            );
            if allow_seek && let Some(sec) = e.sec {
                if cell(
                    ui,
                    78.,
                    22.,
                    Align::Max,
                    Link::new(s.sub(format!("{sec} s")).monospace().color(s.focus)),
                )
                .clicked()
                {
                    seek = Some(sec)
                }
            } else {
                cell(
                    ui,
                    78.,
                    22.,
                    Align::Max,
                    Label::new(
                        s.sub(e.sec.map_or_else(|| "—".into(), |v| format!("{v} s")))
                            .monospace(),
                    )
                    .truncate(),
                );
            }
            cell(
                ui,
                90.,
                22.,
                Align::Min,
                Label::new(s.text(&e.kind, 13.).strong()).truncate(),
            )
            .on_hover_text(&e.kind);
            ui.add(Label::new(s.text(&e.message, 13.)).wrap())
                .on_hover_text(if e.detail.is_null() {
                    e.message.clone()
                } else {
                    e.detail.to_string()
                });
        });
        ui.separator();
    }
    seek
}

fn meter_schedule(
    ui: &mut Ui,
    s: Skin,
    m: &Meta,
    plan: &experiment::script::Plan,
    current: &experiment::script::Step,
    readings: &[Traces],
    sec: u64,
) -> Option<u64> {
    let mut jump = None;
    let label = |ui: &mut Ui, w, align, text: RichText| {
        let full = text.text().to_owned();
        cell(ui, w, 24., align, Label::new(text).truncate()).on_hover_text(full);
    };
    for (i, meter) in plan.meters.iter().enumerate() {
        let target = current.targets.iter().find(|t| t.id == meter.id);
        ui.horizontal(|ui| {
            ui.spacing_mut().interact_size.y = 24.;
            label(ui, 62., Align::Min, s.sub(format!("MFC{}", meter.id)));
            label(
                ui,
                70.,
                Align::Min,
                s.sub(format!("地址 {}", meter.address)),
            );
            label(
                ui,
                160.,
                Align::Max,
                s.sub(format!("{} sccm 满量程", meter.full_scale)),
            );
            if let Some(t) = target {
                label(
                    ui,
                    117.,
                    Align::Max,
                    s.sub(format!("目标 {}%", t.percent)).monospace(),
                );
                label(
                    ui,
                    117.,
                    Align::Max,
                    s.sub(format!("{:.2} sccm", t.sccm)).monospace(),
                );
            }
        });
        if let Some(data) = readings.get(i) {
            if let [
                Some(pct),
                Some(flow),
                Some(pressure),
                Some(valve),
                Some(temp),
            ] = [0, 1, 2, 3, 4].map(|k| data.get(k, sec))
            {
                ui.label(s.sub(format!("实测 {pct:.2} %  ·  {flow:.2} sccm    入口压力 {pressure:.2} kPa    阀门开度 {valve:.2} %    气路温度 {temp:.2} °C")));
            } else {
                ui.label(s.sub("该秒实测缺失").color(s.warn));
            }
        }
    }
    ui.separator();
    ui.label(s.text("计划步骤与指令记录", 14.).strong());
    ui.label(s.sub("秒数为脚本计划时刻，提前收尾以实际指令记录为准。"));
    let observed = m
        .events
        .iter()
        .filter(|e| e.kind == "配气指令")
        .filter_map(|e| e.sec)
        .collect::<std::collections::BTreeSet<_>>();
    let widths = [106., 78., 64., 76.];
    let value_w = 76.;
    let gap = if s.small { 5. } else { 8. };
    let fixed = widths.iter().sum::<f32>() + 4. * gap + plan.meters.len() as f32 * (value_w + gap);
    let name_w = (ui.available_width() - fixed - 6.).clamp(120., 470.);
    ScrollArea::horizontal()
        .id_salt("history-meters")
        .show(ui, |ui| {
            ui.spacing_mut().interact_size.y = 24.;
            ui.spacing_mut().item_spacing.x = gap;
            ui.horizontal(|ui| {
                for (caption, width, align) in [
                    ("指令状态", widths[0], Align::Min),
                    ("计划时刻", widths[1], Align::Max),
                    ("编号", widths[2], Align::Center),
                    ("标签", name_w, Align::Min),
                    ("时长 s", widths[3], Align::Max),
                ] {
                    label(ui, width, align, s.sub(caption));
                }
                for meter in &plan.meters {
                    label(ui, value_w, Align::Max, s.sub(format!("MFC{} %", meter.id)));
                }
            });
            for step in &plan.steps {
                let (status, color) = if step.finish() && !m.finish.is_empty() {
                    if m.finish.len() == step.targets.len()
                        && m.finish.iter().all(|d| d.status == Receipt::Confirmed)
                    {
                        ("收尾已应答", s.ok)
                    } else {
                        ("收尾未全部确认", s.warn)
                    }
                } else if observed.contains(&step.start) {
                    ("有指令记录", s.ink)
                } else if step.start >= m.frontier.rows() {
                    ("仅计划", s.muted)
                } else {
                    ("无指令记录", s.warn)
                };
                ui.horizontal(|ui| {
                    label(ui, widths[0], Align::Min, s.sub(status).color(color));
                    let at = s.sub(format!("{} s", step.start)).monospace();
                    if step.start < m.frontier.rows() {
                        if cell(ui, widths[1], 24., Align::Max, Link::new(at.color(s.focus)))
                            .clicked()
                        {
                            jump = Some(step.start);
                        }
                    } else {
                        label(ui, widths[1], Align::Max, at);
                    }
                    label(
                        ui,
                        widths[2],
                        Align::Center,
                        s.text(&step.number, 13.).monospace(),
                    );
                    label(ui, name_w, Align::Min, s.text(&step.label, 13.));
                    label(
                        ui,
                        widths[3],
                        Align::Max,
                        s.text(step.duration.to_string(), 13.).monospace(),
                    );
                    for meter in &plan.meters {
                        let pct = step
                            .targets
                            .iter()
                            .find(|t| t.id == meter.id)
                            .map_or("—", |t| t.percent.as_str());
                        label(ui, value_w, Align::Max, s.text(pct, 13.).monospace());
                    }
                });
            }
        });
    jump
}

impl Studio {
    pub(super) fn open_history(&mut self, path: PathBuf) {
        if self.library.loading {
            return;
        }
        self.library.loading = true;
        self.task(move || Task::Loaded(replay::open(&path).map(Box::new)))
    }
    pub(super) fn loaded_history(&mut self, replay: Replay) {
        let entry = &replay.entry;
        if entry.dir.parent() != Some(&self.config.root)
            && !self.config.extra_dirs.contains(&entry.dir)
        {
            self.config.extra_dirs.push(entry.dir.clone());
            self.scan()
        }
        let mut charts = Charts::new(&entry.info.schema, &self.config);
        charts.history = true;
        let last = entry.info.frontier.last.unwrap_or_default();
        charts.view.x = Some(plot::Span(0., last.max(1) as f64));
        charts.view.select = Some(last);
        self.library.detail = Some(Box::new(Detail {
            replay,
            charts,
            tab: 0,
            heat_channels: std::array::from_fn(|i| i == 0),
            heat_quantity: 2,
        }));
        self.go(Page::Detail);
    }
    pub(super) fn all_records(&mut self, ui: &mut Ui) {
        let s = self.skin;
        ui.horizontal(|ui| {
            ui.add(
                s.field(&mut self.library.query)
                    .hint_text("搜索实验名称")
                    .desired_width(173.),
            );
            ui.add(
                s.field(&mut self.library.date)
                    .hint_text("日期  YYYY-MM-DD")
                    .desired_width(153.),
            );
            let types = ["全部类型", "独立采集", "联动实验"];
            let states = ["全部状态", "正常完成", "手动停止", "异常中止", "记录不完整"];
            ComboBox::from_id_salt("kind")
                .selected_text(types[self.library.kind])
                .show_ui(ui, |ui| {
                    for (i, t) in types.iter().enumerate() {
                        ui.selectable_value(&mut self.library.kind, i, *t);
                    }
                });
            ComboBox::from_id_salt("state")
                .selected_text(states[self.library.state])
                .show_ui(ui, |ui| {
                    for (i, t) in states.iter().enumerate() {
                        ui.selectable_value(&mut self.library.state, i, *t);
                    }
                });
            right(ui, |ui| {
                if s.primary(ui, "打开实验目录", !self.picker)
                    .on_hover_text("也可重新定位移动过的目录")
                    .clicked()
                {
                    self.pick(Picker::History)
                }
                if s.button(ui, "刷新", true).clicked() {
                    self.scan()
                }
            });
        });
        ui.add_space(5.);
        if self.library.loading {
            ui.label("正在载入历史记录…");
        }
        let mut selected = None;
        let q = self.library.query.to_lowercase();
        let records = self
            .library
            .records
            .iter()
            .filter(|e| {
                let m = &e.info;
                m.name.to_lowercase().contains(&q)
                    && m.started.starts_with(self.library.date.trim())
                    && match self.library.kind {
                        1 => m.plan.is_none(),
                        2 => m.plan.is_some(),
                        _ => true,
                    }
                    && match self.library.state {
                        1 => m.outcome == Outcome::Completed,
                        2 => m.outcome == Outcome::Stopped,
                        3 => m.outcome.fault(),
                        4 => !e.issues.is_empty(),
                        _ => true,
                    }
            })
            .collect::<Vec<_>>();
        if records.is_empty() {
            s.panel(21).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(s.text("未找到新版实验记录", 15.).strong());
                ui.label(s.sub(self.config.root.display().to_string()));
                ui.label(s.sub("可选择包含 experiment.json 的实验文件夹，或调整筛选条件。"));
            });
        } else {
            s.panel(12).show(ui, |ui| {
                ui.set_width(ui.available_width());
                let widths = [
                    (ui.available_width() - 621.).max(135.),
                    172.,
                    92.,
                    104.,
                    115.,
                ];
                ui.horizontal(|ui| {
                    for (i, title) in ["实验名称", "开始时间", "采样时长", "类型", "状态"]
                        .iter()
                        .enumerate()
                    {
                        ui.add_sized([widths[i], 26.], Label::new(s.sub(*title)));
                    }
                });
                ui.separator();
                ScrollArea::vertical().show(ui, |ui| {
                    for e in records {
                        let m = &e.info;
                        let name = if m.simulated {
                            format!("{}  ·  模拟", m.name)
                        } else {
                            m.name.clone()
                        };
                        ui.horizontal(|ui| {
                            let status = if !e.issues.is_empty() && m.outcome != Outcome::Running {
                                "记录不完整"
                            } else {
                                m.outcome.label()
                            };
                            for (i, label) in [
                                name,
                                m.started.chars().take(19).collect(),
                                hms(m.frontier.rows()),
                                m.kind.clone(),
                                status.into(),
                            ]
                            .into_iter()
                            .enumerate()
                            {
                                let color = if i == 4 {
                                    if status == "记录不完整" {
                                        s.bad
                                    } else {
                                        flag(s, m.outcome)
                                    }
                                } else {
                                    s.ink
                                };
                                ui.add_sized(
                                    [widths[i], 34.],
                                    Label::new(s.text(&label, 13.).color(color)).truncate(),
                                )
                                .on_hover_text(label);
                            }
                            right(ui, |ui| {
                                if s.button(ui, "查看详情", !self.library.loading).clicked() {
                                    selected = Some(e.dir.clone())
                                }
                                if tool(ui, s, Icon::Open, "打开文件夹").clicked() {
                                    feedback::folder(&e.dir);
                                }
                            });
                        });
                        ui.separator();
                    }
                });
            });
        }
        if let Some(dir) = selected {
            self.open_history(dir)
        }
    }

    pub(super) fn detail(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let Some(d) = self.library.detail.as_mut() else {
            self.page = Page::History;
            return;
        };
        let m = &d.replay.entry.info;
        let dir = &d.replay.entry.dir;
        let mut export = false;
        let mut back = false;
        let mut refresh = None;
        ui.horizontal(|ui| {
            ui.label(
                s.text(m.name.chars().take(24).collect::<String>(), 15.)
                    .strong(),
            );
            s.pill(ui, "只读", s.focus);
            ui.label(s.sub(m.started.chars().take(19).collect::<String>()));
            right(ui, |ui| {
                if s.button(ui, "返回列表", true).clicked() {
                    back = true
                }
                if s.button(ui, "重新加载", !self.library.loading).clicked() {
                    refresh = Some(dir.clone())
                }
                if s.button(ui, "打开文件夹", true).clicked() {
                    feedback::folder(dir);
                }
            });
        });
        if !d.replay.entry.issues.is_empty() {
            ui.label(
                s.sub(format!(
                    "记录不完整    {}",
                    d.replay.entry.issues.join("    ")
                ))
                .color(s.bad),
            );
        }
        ui.horizontal(|ui| {
            for (i, name) in ["实验信息", "传感器", "加热", "配气", "事件记录"]
                .iter()
                .enumerate()
            {
                if i == 3 && m.plan.is_none() || i == 2 && !m.schema.array() {
                    continue;
                }
                ui.selectable_value(&mut d.tab, i, *name);
            }
            right(ui, |ui| {
                let mut sec = d.charts.view.select.or(m.frontier.last).unwrap_or(0);
                ui.label(s.sub("秒"));
                if ui
                    .add(DragValue::new(&mut sec).range(0..=m.frontier.last.unwrap_or(0)))
                    .changed()
                {
                    d.charts.view.locate(sec)
                }
                ui.label(s.sub("查看时刻"));
            });
        });
        ui.add_space(4.);
        let sec = d.charts.view.select.or(m.frontier.last).unwrap_or(0);
        match d.tab {
            1 => {
                let source = charts::ChartSource {
                    schema: &m.schema,
                    data: &d.replay.series,
                    start: &m.started,
                    plan: m.plan.as_deref(),
                    events: &m.events,
                };
                export = d
                    .charts
                    .show(ui, s, source, &mut self.config.hover_readings)
            }
            2 => d.heat(ui, s, self.config.hover_readings),
            tab => {
                let mut jump = None;
                ScrollArea::vertical()
                    .id_salt(("details", tab))
                    .show(ui, |ui| {
                        s.panel(if s.small { 10 } else { 17 }).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            match tab {
                                0 => {
                                    summary(ui, s, m, dir);
                                    ui.add_space(8.);
                                    ui.separator();
                                    ui.label(s.text("末尾采样", 14.).strong());
                                    for k in m.frontier.rows().saturating_sub(5)..m.frontier.rows()
                                    {
                                        ui.horizontal(|ui| {
                                            ui.monospace(format!("{k:>5} s"));
                                            for (n, g) in m.schema.groups.iter().enumerate() {
                                                let state =
                                                    if d.replay.series[n].get(0, k).is_some() {
                                                        "有效"
                                                    } else {
                                                        m.events
                                                            .iter()
                                                            .find(|e| {
                                                                e.sec == Some(k)
                                                                    && e.message == g.query
                                                                    && matches!(
                                                                        e.kind.as_str(),
                                                                        "缺测"
                                                                            | "停止取消"
                                                                            | "休眠中断"
                                                                    )
                                                            })
                                                            .map_or("无可用数据", |e| {
                                                                e.kind.as_str()
                                                            })
                                                    };
                                                ui.label(s.sub(format!("{} · {state}", g.query)));
                                            }
                                            if ui.link("查看该秒").clicked() {
                                                jump = Some(k)
                                            }
                                        });
                                    }
                                }
                                3 => {
                                    if let Some(plan) = &m.plan {
                                        let (current, post) = plan.current(sec);
                                        ui.label(
                                            s.text(
                                                format!(
                                                    "{}    ·    第 {sec} 秒    ·    {}",
                                                    plan.source,
                                                    if post {
                                                        "post, Extra"
                                                    } else {
                                                        &current.label
                                                    }
                                                ),
                                                14.,
                                            )
                                            .strong(),
                                        );
                                        jump = meter_schedule(
                                            ui,
                                            s,
                                            m,
                                            plan,
                                            current,
                                            &d.replay.gas,
                                            sec,
                                        );
                                        ui.separator();
                                        ui.label(s.text("实际指令与收尾", 14.).strong());
                                        let gas = m
                                            .events
                                            .iter()
                                            .filter(|e| {
                                                e.kind.starts_with("配气")
                                                    || e.kind.contains("收尾")
                                                    || e.kind == "结束步骤"
                                            })
                                            .cloned()
                                            .collect::<Vec<_>>();
                                        jump = events(ui, s, &gas, true).or(jump)
                                    }
                                }
                                _ => jump = events(ui, s, &m.events, true),
                            }
                        });
                    });
                if let Some(k) = jump {
                    d.charts.view.locate(k);
                    if tab != 3 {
                        d.tab = 1
                    }
                }
            }
        }
        if export {
            self.open_export(true)
        }
        if back {
            self.go(Page::History)
        }
        if let Some(dir) = refresh {
            self.open_history(dir)
        }
    }
}

impl Detail {
    fn heat(&mut self, ui: &mut Ui, s: Skin, hover_readings: bool) {
        let m = &self.replay.entry.info;
        let t = &self.replay.series[1];
        let sec = self.charts.view.select.or(m.frontier.last).unwrap_or(0);
        let mut target = m.initial_heat.clone();
        for e in m
            .events
            .iter()
            .filter(|e| e.sec.is_some_and(|v| v <= sec) && e.kind == "加热整板已发送")
        {
            target = serde_json::from_value::<Heat>(e.detail["after_requested"].clone()).ok()
        }
        ui.horizontal(|ui| {
            for (j, input) in ["电压 mV", "电流 mA", "功率 mW"].iter().enumerate() {
                ui.selectable_value(&mut self.heat_quantity, j, *input);
            }
            ui.menu_button("查看通道", |ui| {
                Grid::new("detail-heat").num_columns(6).show(ui, |ui| {
                    for row in &m.schema.layout {
                        for &i in row {
                            if (1..=24).contains(&i) {
                                ui.checkbox(&mut self.heat_channels[i - 1], format!("{i:02}"));
                            }
                        }
                        ui.end_row();
                    }
                });
            });
            if ui.button("全选").clicked() {
                self.heat_channels = [true; 24]
            }
            if ui.button("全隐").clicked() {
                self.heat_channels = [false; 24]
            }
            if ui.button("复位").clicked() {
                self.charts.view.reset();
                self.charts.view.x = Some(plot::Span(0., t.end().saturating_sub(1).max(1) as f64));
            }
        });
        let source = plot::pens(&m.schema, 1, &self.charts.curves, s);
        let active = source
            .iter()
            .filter(|p| p.field / 24 == self.heat_quantity && self.heat_channels[p.field % 24])
            .cloned()
            .collect::<Vec<_>>();
        let graph = plot::Graph {
            data: t,
            pens: &active,
            plan: m.plan.as_deref(),
            marks: self.charts.marks,
            dual: false,
            chart: 2,
            empty: "选择加热通道",
        };
        let rect = ui
            .allocate_space(vec2(
                ui.available_width(),
                (ui.available_height() * 0.51).max(104.),
            ))
            .1;
        ui.painter().rect_filled(rect, 8, s.paper);
        let view = &mut self.charts.view;
        view.hover = None;
        graph.interact(ui, rect, view, hover_readings);
        graph.screen(ui.painter(), s, rect, view);
        graph.overlay(ui, s, rect, view, &m.started, &m.events);
        ScrollArea::vertical().show(ui, |ui| {
            Grid::new("adc")
                .striped(true)
                .spacing(vec2(if s.small { 10. } else { 22. }, 6.))
                .show(ui, |ui| {
                    let widths = [100., 100., 100., 82., 82.];
                    for (j, text) in [
                        "通道",
                        "电压 mV",
                        "电流 mA",
                        "功率 mW",
                        "ADC_V",
                        "ADC_I",
                        "最近已发送设定",
                    ]
                    .iter()
                    .enumerate()
                    {
                        if (1..=5).contains(&j) {
                            cell(ui, widths[j - 1], 24., Align::Max, Label::new(s.sub(*text)));
                        } else {
                            ui.label(s.sub(*text));
                        }
                    }
                    ui.end_row();
                    for i in 0..24 {
                        ui.label(s.text(format!("{:02}", i + 1), 13.).color(s.color(i, None)));
                        for (k, &width) in widths.iter().enumerate() {
                            let n = i + 24 * k;
                            let val = source[n].value(t.get(n, sec));
                            cell(
                                ui,
                                width,
                                24.,
                                Align::Max,
                                Label::new(s.text(&val, 13.).monospace()).truncate(),
                            )
                            .on_hover_text(val);
                        }
                        ui.label(
                            target
                                .as_ref()
                                .and_then(|x| {
                                    x.values
                                        .get(i)
                                        .map(|v| format!("{}   {} {}", x.mode(), v, x.unit()))
                                })
                                .unwrap_or_else(|| "未知".into()),
                        );
                        ui.end_row();
                    }
                });
            let heat = m
                .events
                .iter()
                .filter(|e| e.kind.starts_with("加热"))
                .cloned()
                .collect::<Vec<_>>();
            if let Some(sec) = events(ui, s, &heat, true) {
                view.locate(sec)
            }
        });
    }
}
