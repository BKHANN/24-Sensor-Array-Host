use super::*;
use experiment::Start;
pub(super) struct Form {
    pub linked: bool,
    pub name: String,
    extra: String,
    pub root: String,
    pub checked: Option<Start>,
    ports: [Option<Port>; 2],
    pub problem: String,
}
impl Default for Form {
    fn default() -> Self {
        Self {
            linked: false,
            name: String::new(),
            extra: "0".into(),
            root: String::new(),
            checked: None,
            ports: [None, None],
            problem: String::new(),
        }
    }
}

impl Studio {
    pub(super) fn launch(&mut self, linked: bool) {
        if self.live.busy() {
            return;
        }
        self.form.linked = linked;
        if self.form.name.is_empty() {
            let prefix = if self.schema.array() {
                "Array"
            } else {
                &self.schema.id
            };
            self.form.name = format!("{prefix}_{}", chrono::Local::now().format("%H%M%S"))
        }
        self.form.root = self.config.root.to_string_lossy().into_owned();
        self.form.problem.clear();
        self.form.checked = None;
        self.dialog = Some(Dialog::Start)
    }
    fn preflight(&self) -> Result<Start, String> {
        if self.open[0].is_none() {
            return Err("请先在「设备连接」打开主串口".into());
        }
        if self.form.linked && self.open[1].is_none() {
            return Err("请先连接流量计总线".into());
        }
        if self.form.linked && self.gas.configuring {
            return Err("请先在「流量计控制」完成设备配置".into());
        }
        if self.testing || self.gas.busy || self.heater.waiting {
            return Err("请等待当前设备操作结束".into());
        }
        let recipe = if self.form.linked {
            let extra = self
                .form
                .extra
                .parse::<u64>()
                .map_err(|_| "额外采集须为非负整数秒")?;
            Some(self.recipe(extra)?)
        } else {
            None
        };
        let request = Start {
            root: self.form.root.trim().into(),
            name: self.form.name.clone(),
            interval: self.config.interval,
            recipe,
        };
        request.validate()?;
        if !request.root.is_absolute() {
            return Err("请填写绝对保存路径".into());
        }
        if let Some(parent) = request.root.ancestors().find(|p| p.exists()) {
            let meta = parent
                .metadata()
                .map_err(|e| format!("无法访问目录 · {e}"))?;
            if !meta.is_dir() || meta.permissions().readonly() {
                return Err("保存路径不可写或被同名文件占用".into());
            }
        } else {
            return Err("找不到保存位置".into());
        }
        Ok(request)
    }
    /// The checked snapshot is the one explicitly reviewed. Only the meter
    /// rows scroll, and the command is still validated again at submission.
    pub(super) fn review_start(&self, ui: &mut Ui, max_height: f32) {
        let s = self.skin;
        let Some(spec) = self.form.checked.as_ref() else {
            return;
        };
        let Some(Ok(plan)) = spec.recipe.as_ref().map(|r| r.plan()) else {
            return;
        };
        let filename = self.editor.name();
        let n = plan.meters.len();
        let ports = self
            .form
            .ports
            .iter()
            .flatten()
            .map(|p| format!("{}  ·  {}", p.name, p.baud))
            .collect::<Vec<_>>()
            .join("     /     ");
        let duration = format!(
            "{} 步    ·    {}    ·    额外 {} 秒",
            plan.steps.len(),
            hms(plan.total()),
            plan.extra
        );
        let heading = format!("{}    ·    {}", spec.name, filename);
        let path = format!(
            "{}   ·   每 {} 分钟保存",
            spec.root.display(),
            spec.interval / 60
        );
        let tall = max_height > 430.;
        ui.scope(|ui| {
            ui.spacing_mut().item_spacing.y = if tall { 5. } else { 2. };
            ui.spacing_mut().interact_size.y = 20.;
            ui.horizontal(|ui| {
                cell(
                    ui,
                    ui.available_width() - 255.,
                    22.,
                    Align::Min,
                    Label::new(s.text(&heading, 14.).strong()).truncate(),
                )
                .on_hover_text(&heading);
                right(ui, |ui| ui.label(s.text(duration, 13.).strong()));
            });
            ui.horizontal(|ui| {
                let full = format!("已连接   {ports}");
                ui.add_sized(
                    [ui.available_width() * 0.49, 20.],
                    Label::new(s.sub(&full).color(s.ok)).truncate(),
                )
                .on_hover_text(full);
                ui.add(Label::new(s.sub(&path)).truncate())
                    .on_hover_text(&path);
            });
            let above = plan
                .steps
                .iter()
                .flat_map(|p| &p.targets)
                .filter(|t| t.percent.parse::<f64>().is_ok_and(|p| p > 100.))
                .count();
            let active = plan.finish().targets.iter().filter(|t| t.sccm > 0.).count();
            let row_h = if tall { 29. } else { 23. };
            let rows = (((max_height - if tall { 217. } else { 176. }) / row_h).floor() as usize)
                .max(4)
                .min(n);
            ui.horizontal(|ui| {
                ui.label(s.text(format!("参与设备  {n} 台"), 13.).strong());
                if rows < n {
                    ui.label(s.sub(format!("每屏 {rows} 台 · 向下滚动核对全部")));
                }
                if active > 0 {
                    ui.label(s.sub(format!("!  结束目标非零  {active} 台")).color(s.warn));
                }
                if above > 0 {
                    ui.label(s.sub(format!("!  超过 100%  {above} 项")).color(s.warn));
                }
            });
            let cols = [79., 128., 62., 103., 95., 114., 119.];
            let line = |ui: &mut Ui, data: [String; 7], header: bool| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.;
                    for (i, v) in data.iter().enumerate() {
                        let pct = v.trim_end_matches('%').parse::<f64>().unwrap_or_default();
                        let alert = !header && ((i >= 4 && pct > 100.) || (i == 6 && pct > 0.));
                        let txt = if header {
                            s.sub(v)
                        } else if i == 1 {
                            s.text(v, 13.)
                        } else {
                            s.text(v, 13.).monospace()
                        };
                        let txt = if alert {
                            txt.color(s.warn).strong()
                        } else {
                            txt
                        };
                        let align = if i < 2 { Align::Min } else { Align::Max };
                        cell(ui, cols[i], row_h, align, Label::new(txt).truncate())
                            .on_hover_text(v);
                    }
                });
            };
            line(
                ui,
                [
                    "设备",
                    "名称",
                    "地址",
                    "量程 sccm",
                    "本次上限",
                    "首步目标",
                    "结束目标",
                ]
                .map(str::to_owned),
                true,
            );
            ui.separator();
            ScrollArea::vertical()
                .id_salt("confirmed-meters")
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                .max_height(row_h * rows as f32)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.;
                    for (i, m) in plan.meters.iter().enumerate() {
                        if i % 2 == 0 {
                            ui.painter().rect_filled(
                                Rect::from_min_size(
                                    ui.next_widget_position(),
                                    vec2(ui.available_width(), row_h),
                                ),
                                3,
                                s.back,
                            );
                        }
                        line(
                            ui,
                            [
                                format!("MFC{}", m.id),
                                m.name.clone(),
                                m.address.to_string(),
                                m.full_scale.to_string(),
                                format!("{}%", m.limit),
                                format!("{}%", plan.steps[0].targets[i].percent),
                                format!("{}%", plan.finish().targets[i].percent),
                            ],
                            false,
                        );
                    }
                });
            ui.label(
                s.sub("停止或故障时向可通信设备发送结束目标。加热保持不变。按确认时的脚本执行。"),
            );
            if tall {
                ui.label(s.sub("启动前检查文件，第 0 秒立即采样，每秒记录一次。"));
            }
        });
    }

    pub(super) fn start_dialog(&mut self, ui: &mut Ui) {
        let s = self.skin;
        if self.live.pending {
            ui.label("正在核对实验文件和设备状态…");
            if s.button(ui, "取消启动", true).clicked() {
                self.engine.stop()
            }
            return;
        }
        let checked = self.form.checked.is_some();
        if !checked {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.form.linked, false, "独立采集");
                if self.schema.array() {
                    ui.selectable_value(&mut self.form.linked, true, "联动实验");
                }
            });
            ui.add_space(5.);
            let title = ui.label(s.sub("实验名称"));
            ui.add(s.field(&mut self.form.name).desired_width(f32::INFINITY))
                .labelled_by(title.id);
            let path = ui.label(s.sub("本次保存目录"));
            ui.horizontal(|ui| {
                ui.add(
                    s.field(&mut self.form.root)
                        .desired_width(ui.available_width() - 100.),
                )
                .labelled_by(path.id);
                if s.button(ui, "选择目录", !self.picker).clicked() {
                    self.pick(Picker::RunRoot)
                }
            });
            let preview = format!(
                "{}_{}",
                chrono::Local::now().format("%Y-%m-%d_%H-%M-%S"),
                self.form.name
            );
            ui.label(s.sub(format!("目录预览    {preview}")));
        } else {
            ui.label(s.text(&self.form.name, 16.).strong());
            ui.label(s.sub(format!(
                "{}    ·    每 {} 分钟保存",
                self.form.root,
                self.config.interval / 60
            )));
        }
        ui.separator();
        for i in 0..if self.form.linked { 2 } else { 1 } {
            ui.horizontal(|ui| {
                let name = if i == 0 {
                    "主串口"
                } else {
                    "流量计总线"
                };
                ui.add_sized([93., 20.], Label::new(s.text(name, 13.)));
                if let Some(p) = &self.open[i] {
                    s.dot(
                        ui,
                        s.ok,
                        &format!("{}   ·   {}   ·   已打开", p.name, p.baud),
                    )
                } else {
                    s.dot(ui, s.warn, "未连接");
                    if ui.link("前往设备连接").clicked() {
                        self.dialog = None;
                        self.go(Page::Devices)
                    }
                }
            });
        }
        if self.form.linked {
            ui.separator();
            ui.horizontal(|ui| {
                ui.label(s.text("配气脚本", 13.).strong());
                ui.label(self.editor.name());
                if self.editor.dirty {
                    s.pill(ui, "有未保存修改", s.warn)
                }
                if !checked && ui.link("编辑脚本").clicked() {
                    self.dialog = None;
                    self.go(Page::Script)
                }
            });
            if !checked {
                ui.horizontal(|ui| {
                    let label = ui.label("额外采集");
                    ui.add(s.field(&mut self.form.extra).desired_width(90.))
                        .labelled_by(label.id);
                    ui.label("秒");
                });
            }
            let extra = self.form.extra.parse().unwrap_or_default();
            if let Ok(plan) = self.recipe(extra).and_then(|r| r.plan()) {
                ui.label(s.sub(format!(
                    "{} 台设备    ·    {} 步（含结束步骤）    ·    额外 {} 秒    ·    总时长 {}",
                    plan.meters.len(),
                    plan.steps.len(),
                    plan.extra,
                    hms(plan.total())
                )));
                ui.scope(|ui| {
                    Grid::new("start-meters")
                        .striped(true)
                        .spacing(vec2(20., 6.))
                        .show(ui, |ui| {
                            for header in [
                                "设备",
                                "地址",
                                "量程 sccm",
                                "本次上限",
                                "首步目标",
                                "结束目标",
                            ] {
                                ui.label(s.sub(header));
                            }
                            ui.end_row();
                            for (i, m) in plan.meters.iter().enumerate() {
                                for col in [
                                    format!("MFC{}", m.id),
                                    m.address.to_string(),
                                    m.full_scale.to_string(),
                                    format!("{}%", m.limit),
                                    format!("{}%", plan.steps[0].targets[i].percent),
                                    format!("{}%", plan.finish().targets[i].percent),
                                ] {
                                    ui.label(s.text(col, 13.).monospace());
                                }
                                ui.end_row();
                            }
                        });
                });
                ui.label(s.sub(
                    "执行确认时的编辑器版本。手动停止或故障时，向可通信的参与设备发送结束目标。",
                ));
            }
        }

        if checked {
            ui.label(s.sub(
                "启动前实际创建并检查各文件。第 0 秒立即采样，每秒记录一次，加热输出保持不变。",
            ));
        }
    }
    pub(super) fn start_actions(&mut self, ui: &mut Ui) {
        if self.live.pending {
            return;
        }
        let checked = self.form.checked.is_some();
        let s = self.skin;
        if !self.form.problem.is_empty() {
            let title = self.form.problem.lines().next().unwrap_or_default();
            ui.add(Label::new(s.text(title, 13.).color(s.bad)).truncate())
                .on_hover_text(&self.form.problem);
        }
        ui.add_space(6.);
        ui.horizontal(|ui| {
            if s.button(ui, if checked { "返回修改" } else { "取消" }, true)
                .clicked()
            {
                if checked {
                    self.form.checked = None
                } else {
                    self.dialog = None
                }
            }
            right(ui, |ui| {
                let button = if !checked {
                    "检查并确认"
                } else if self.form.linked {
                    "确认启动实验"
                } else {
                    "确认启动采集"
                };
                if s.primary(ui, button, !self.picker).clicked() {
                    match self.preflight() {
                        Err(e) => {
                            self.form.problem = e;
                            self.form.checked = None
                        }
                        Ok(spec) => {
                            self.form.problem.clear();
                            if checked {
                                if self.form.checked.as_ref() != Some(&spec)
                                    || self.form.ports != self.open
                                {
                                    self.form.problem =
                                        "配置已变化，请重新核对设备与执行版本".into();
                                    self.form.checked = None;
                                } else if self.send(Action::Start(spec)) {
                                    self.live.pending = true;
                                    self.form.checked = None;
                                }
                            } else {
                                self.form.ports = self.open.clone();
                                self.form.checked = Some(spec)
                            }
                        }
                    }
                }
            });
        });
    }
}
