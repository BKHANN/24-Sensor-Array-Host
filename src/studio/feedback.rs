use super::*;
use experiment::Batch;

pub(super) struct Notifier {
    demo: bool,
    ctx: Context,
    name: String,
    running: bool,
    reported: std::collections::BTreeSet<&'static str>,
}
impl Notifier {
    pub fn new(demo: bool, ctx: Context) -> Self {
        Self {
            demo,
            ctx,
            name: String::new(),
            running: false,
            reported: Default::default(),
        }
    }
    fn alert(&mut self, kind: &'static str, text: &str) {
        if self.demo || (!kind.is_empty() && !self.reported.insert(kind)) {
            return;
        }
        let msg = if self.name.is_empty() {
            text.into()
        } else {
            format!("{} · {text}", self.name)
        };
        experiment::platform::notify(msg);
        self.ctx
            .send_viewport_cmd(ViewportCommand::RequestUserAttention(
                UserAttentionType::Informational,
            ));
    }
    pub fn receive(&mut self, n: &Notice) {
        match n {
            Notice::Started { info, .. } => {
                self.reported.clear();
                self.name = info.name.clone();
                self.running = true;
            }
            Notice::Log(e) if e.kind == "加热告警" => self.alert(
                "",
                &format!(
                    "{} · {}",
                    e.message,
                    if self.running {
                        "仍在采集"
                    } else {
                        "正在预览"
                    }
                ),
            ),
            Notice::Error(e) if e.contains("断开") && !self.running => self.alert("", e),
            Notice::Stopping(outcome, why) => {
                self.running = false;
                if outcome.fault() {
                    self.alert(
                        if *outcome == Outcome::Storage {
                            "disk"
                        } else {
                            "stop"
                        },
                        &format!("{why}，已停采，正在收尾与保存"),
                    )
                }
            }
            Notice::GasDone(batch, targets)
                if targets.iter().any(|d| d.status != Receipt::Confirmed) =>
            {
                let ids = targets
                    .iter()
                    .filter(|d| d.status != Receipt::Confirmed)
                    .map(|d| format!("MFC{}", d.id))
                    .collect::<Vec<_>>()
                    .join("、");
                match batch {
                    Batch::Manual => self.alert("", &format!("{ids} 手动配气未确认")),
                    Batch::Finish => {
                        self.alert("finish", &format!("{ids} 结束目标未确认，请检查设备"))
                    }
                    Batch::Step(_) => (),
                }
            }
            Notice::Ended(info) => {
                if info.files.iter().any(|p| !p.ok()) {
                    self.alert("disk", "实验保存失败，请检查文件确认范围")
                }
                if info.finish.iter().any(|r| r.status != Receipt::Confirmed) {
                    self.alert("finish", "流量计收尾未确认，请检查设备")
                }
                self.running = false;
                self.name.clear()
            }
            _ => (),
        }
    }
}
pub(super) fn folder(dir: &Path) -> bool {
    if !dir.is_dir() {
        return false;
    }
    #[cfg(target_os = "macos")]
    let command = "/usr/bin/open";
    #[cfg(windows)]
    let command = "explorer.exe";
    #[cfg(not(any(target_os = "macos", windows)))]
    let command = "xdg-open";
    let dir = dir.to_owned();
    std::thread::spawn(move || {
        let _ = std::process::Command::new(command).arg(dir).status();
    });
    true
}

impl Studio {
    pub(super) fn open_folder(&mut self, dir: &Path) {
        if !folder(dir) {
            self.fail("目录不存在或已移动")
        }
    }
    pub(super) fn try_close(&mut self) {
        if self.gas.servicing {
            self.fail("请等待流量计操作完成并核对结果后再退出");
        } else if self.live.stopping {
            self.exit_requested = true;
            self.dialog = Some(Dialog::ExitPending)
        } else if self.live.busy() {
            self.dialog = Some(Dialog::ExitRunning)
        } else if self.live.meta.as_ref().is_some_and(|m| !m.clean()) {
            self.exit_requested = true;
            self.dialog = Some(Dialog::ExitFailed)
        } else {
            self.exit_requested = true;
            self.draft_or_close();
        }
    }
    pub(super) fn draft_or_close(&mut self) {
        self.dialog = None;
        if self.editor.dirty {
            self.dialog = Some(Dialog::ExitDraft)
        } else {
            self.allow_close = true;
            self.ctx.request_repaint()
        }
    }
    pub(super) fn windows(&mut self, ctx: &Context) {
        let Some(dialog) = self.dialog else {
            if let Some((_, Some(origin))) = self.dialog_focus.take() {
                ctx.memory_mut(|m| m.request_focus(origin));
            }
            return;
        };
        let s = self.skin;
        let review = dialog == Dialog::Start
            && self.form.checked.is_some()
            && self.form.linked
            && !self.live.pending;
        if self.dialog_focus.is_none_or(|(d, _)| d != dialog) {
            let origin = self.dialog_focus.map(|(_, id)| id).unwrap_or_else(|| {
                // A menu item disappears when its dialog opens. Restore the
                // persistent launch button, not the transient menu entry.
                if dialog == Dialog::Start {
                    return Some(Id::new("new-experiment"));
                }
                ctx.interaction_snapshot(|i| i.clicked)
                    .or_else(|| ctx.memory(|m| m.focused()))
            });
            self.dialog_focus = Some((dialog, origin));
            ctx.memory_mut(|m| {
                if let Some(id) = m.focused() {
                    m.surrender_focus(id);
                }
            });
        }
        let (title, width) = match dialog {
            Dialog::Start if review => ("核对联动实验", 772.),
            Dialog::Start => ("新建实验", 656.),
            Dialog::Limit => ("功率上限", 425.),
            Dialog::Heat => ("整板下发预览", 798.),
            Dialog::Alerts => ("加热异常提示", 610.),
            Dialog::Events => ("事件记录", 740.),
            Dialog::Results => ("实验结果", 704.),
            Dialog::Export => ("导出图片", 575.),
            Dialog::ExitRunning => ("停止实验并退出？", 469.),
            Dialog::ExitPending => ("正在收尾与保存", 573.),
            Dialog::ExitFailed => ("收尾或保存未确认", 704.),
            Dialog::ExitDraft => ("保存配气脚本", 464.),
            Dialog::Recover => ("发现未保存的配气脚本", 472.),
            Dialog::Replace => ("替换当前脚本", 452.),
            Dialog::Participants => ("新建配气脚本", 531.),
            Dialog::Addresses => ("设备数量与地址", 427.),
            Dialog::Meter => ("设备状态与量程", 536.),
            Dialog::ConfirmRange => ("确认写入设备量程", 492.),
            Dialog::Profile => ("选择设备型号", 495.),
        };
        let area = ctx.content_rect();
        let margin = if s.small { 12. } else { 18. };
        let blocked = area;
        Area::new(Id::new("shield"))
            .order(Order::Middle)
            .fixed_pos(blocked.min)
            .interactable(true)
            .movable(false)
            .sense(Sense::hover())
            .show(ctx, |ui| {
                ui.memory_mut(|m| m.set_modal_layer(ui.layer_id()));
                ui.allocate_rect(blocked, Sense::hover());
                ui.painter().rect_filled(
                    blocked,
                    0,
                    Color32::from_black_alpha(if s.dark { 54 } else { 24 }),
                );
            });
        let max_h = (blocked.height() - if s.small { 90. } else { 113. }).max(190.);
        let footer = match dialog {
            Dialog::Start | Dialog::Export => 75.,
            Dialog::Results | Dialog::ExitFailed => 57.,
            _ => 0.,
        };
        Window::new(RichText::new(title).size(s.size(16.)).strong())
            .id(Id::new(("dialog", dialog as u8)))
            .order(Order::Foreground)
            .anchor(Align2::CENTER_CENTER, vec2(0., 9.))
            .default_size([width, max_h])
            .constrain_to(blocked)
            .collapsible(false)
            .resizable(false)
            .frame(
                Frame::window(&ctx.style())
                    .inner_margin(margin)
                    .corner_radius(12),
            )
            .show(ctx, |ui| {
                // A new window is initially measured with disabled controls.
                // Start Tab traversal only once its content can receive focus.
                if !ui.is_sizing_pass()
                    && !ui.input(|i| i.key_pressed(Key::Escape) || i.key_pressed(Key::Tab))
                    && ui.memory(|m| m.focused().is_none())
                {
                    ui.memory_mut(|m| m.move_focus(FocusDirection::Next));
                }
                ui.set_width(width);
                if review {
                    self.review_start(ui, max_h);
                    self.start_actions(ui);
                    return;
                }
                ScrollArea::vertical()
                    .id_salt(("body", dialog as u8, self.form.checked.is_some()))
                    .max_height(max_h - footer)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                        ui.set_min_width(width - 12.);
                        self.dialog_content(ui, dialog);
                    });
                if self.dialog == Some(dialog) {
                    match dialog {
                        Dialog::Start => self.start_actions(ui),
                        Dialog::Export => self.export_actions(ui),
                        Dialog::Results | Dialog::ExitFailed => self.result_actions(ui, dialog),
                        _ => (),
                    }
                }
            });
        if ctx.input(|i| i.key_pressed(Key::Escape))
            && !self.live.pending
            && !self.gas.servicing
            && !matches!(dialog, Dialog::ExitPending | Dialog::Recover)
        {
            self.dialog = None;
            self.exit_requested = false;
        }
    }
    fn result_actions(&mut self, ui: &mut Ui, dialog: Dialog) {
        let s = self.skin;
        ui.add_space(10.);
        ui.horizontal_wrapped(|ui| {
            if s.button(ui, "打开实验目录", true).clicked() {
                self.open_folder(&self.live.dir.clone())
            }
            if s.button(ui, "查看异常详情", true).clicked() {
                self.dialog = Some(Dialog::Events)
            }
            if dialog == Dialog::ExitFailed && s.button(ui, "确认退出", true).clicked() {
                self.draft_or_close()
            }
            if s.primary(ui, "留在工作台", true).clicked() {
                self.exit_requested = false;
                self.dialog = None
            }
        });
    }
    fn dialog_content(&mut self, ui: &mut Ui, dialog: Dialog) {
        let s = self.skin;
        match dialog {
            Dialog::Start => self.start_dialog(ui),
            Dialog::Heat | Dialog::Limit | Dialog::Alerts => self.heat_dialog(ui, dialog),
            Dialog::Addresses => self.addresses(ui),
            Dialog::Meter | Dialog::ConfirmRange => self.meter_dialog(ui, dialog),
            Dialog::Recover | Dialog::Replace | Dialog::Participants | Dialog::ExitDraft => {
                self.script_prompt(ui, dialog)
            }
            Dialog::Profile => self.profile_dialog(ui),
            Dialog::Export => self.export_dialog(ui),
            Dialog::ExitRunning => {
                ui.label(
                    "立即停止采集，按本次脚本执行适用的结束目标并保存数据。加热状态保持不变。",
                );
                ui.horizontal(|ui| {
                    if s.button(ui, "取消", true).clicked() {
                        self.dialog = None;
                        self.exit_requested = false
                    }
                    if s.primary(ui, "停止并退出", true).clicked() {
                        self.exit_requested = true;
                        self.engine.stop();
                        self.dialog = Some(Dialog::ExitPending)
                    }
                });
            }
            Dialog::ExitPending => {
                ui.label("采集已停止，等待设备和文件分别确认。加热设定保持不变。");
                for f in &self.live.saved {
                    ui.label(s.sub(format!("{}    已确认 {} 行", f.file, f.confirmed)));
                }
                if let Some(p) = self.live.plan() {
                    for target in &p.finish().targets {
                        let state = self.live.finish.get(&target.id);
                        ui.label(format!(
                            "MFC{}   结束目标 {}%   收尾 {}",
                            target.id,
                            target.percent,
                            state.map_or("等待", |r| r.status.label())
                        ));
                    }
                }
                if self.exit_requested && s.button(ui, "完成后保留窗口", true).clicked() {
                    self.exit_requested = false
                }
            }
            Dialog::Results | Dialog::ExitFailed => {
                if let Some(m) = &self.live.meta {
                    history_view::summary(ui, s, m, &self.live.dir);
                }
            }
            Dialog::Events => {
                if !self.live.dir.as_os_str().is_empty() {
                    ui.label(s.sub(self.live.dir.display().to_string()));
                }
                ui.horizontal(|ui| {
                    if s.button(ui, "关闭", true).clicked() {
                        self.dialog = if self.exit_requested {
                            Some(Dialog::ExitFailed)
                        } else {
                            None
                        }
                    }
                    if !self.live.dir.as_os_str().is_empty()
                        && s.button(ui, "打开实验目录", true).clicked()
                    {
                        self.open_folder(&self.live.dir.clone())
                    }
                });
                history_view::events(ui, s, &self.live.events, false);
            }
        }
    }
}
