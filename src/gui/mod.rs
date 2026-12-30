//! The three columns retain the dimensions and controls of the Qt client.
//! Use the original background and dimensions with the extended colour palette.
mod widgets;

use crate::{
    app::{App, Mode},
    model::{Action, Link},
    settings::Interval,
    theme::{BLUE, ERROR, GREEN, INK, SECONDARY, WARNING},
};
use egui::{
    Align, Align2, Color32, Context, FontId, Frame, Label, MenuBar, Rect, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, TextEdit, Ui, pos2, vec2,
};
use widgets::{Icon, action, child, combo, label, link_button, picture, sub};

pub(crate) const MENU_HEIGHT: f32 = 26.;
const STATUS_HEIGHT: f32 = 24.;

fn panel(ui: &Ui, r: Rect) {
    ui.painter().rect(
        r,
        8.,
        Color32::from_white_alpha(218),
        Stroke::new(1_f32, Color32::from_rgb(213, 224, 238)),
        StrokeKind::Inside,
    );
}

impl App {
    pub(crate) fn interface(&mut self, ctx: &Context) {
        egui::CentralPanel::default()
            .frame(Frame::NONE.fill(Color32::from_rgb(232, 240, 251)))
            .show(ctx, |ui| {
                let window = ui.max_rect();
                if let Some(background) = &self.art.background {
                    picture(ui, window, background, Color32::from_white_alpha(100));
                }

                // Interior coordinates are in logical pixels, egui handles HiDPI.
                let top = window.top() + MENU_HEIGHT;
                let bottom = window.bottom() - STATUS_HEIGHT;
                let x = window.left();
                let h = (bottom - top - 18.).max(0.);
                let plot = Rect::from_min_size(
                    pos2(x + 355., top + 9.),
                    vec2((window.width() - 470.).max(0.), h),
                );
                let side =
                    Rect::from_min_size(pos2(window.right() - 109., top + 9.), vec2(100., h));
                let left =
                    Rect::from_min_size(pos2(x + 18., top + 18.), vec2(322., (h - 18.).max(0.)));
                self.menu(ui, sub(window, 0., 0., window.width(), MENU_HEIGHT));
                self.serial_card(ui, sub(left, 0., 0., 322., 121.));
                self.file_card(ui, sub(left, 0., 127., 322., 111.));
                let highlight = self.channels(ui, side);
                let active = &self.model.channels.selected;
                let emphasized;
                let lines = if let Some(focus) = highlight
                    && active.len() > 1
                {
                    // Draw the focused series last, even if other traces fully cover it.
                    emphasized = active
                        .iter()
                        .filter(|(i, _)| *i != focus)
                        .map(|&(i, c)| (i, c.lerp_to_gamma(Color32::WHITE, 0.74)))
                        .chain(active.iter().copied().filter(|(i, _)| *i == focus))
                        .collect::<Vec<_>>();
                    &emphasized
                } else {
                    active
                };

                self.chart.show(
                    &mut child(ui, "chart", plot),
                    &self.model.channels.history,
                    lines,
                );
                self.status_card(
                    ui,
                    sub(left, 0., 244., 322., (left.height() - 244.).max(35.)),
                );
                self.footer(
                    ui,
                    sub(
                        window,
                        0.,
                        window.height() - STATUS_HEIGHT,
                        window.width(),
                        STATUS_HEIGHT,
                    ),
                );
            });
    }

    fn menu(&mut self, ui: &mut Ui, r: Rect) {
        ui.painter()
            .rect_filled(r, 0., Color32::from_white_alpha(155));
        let mut bar = child(ui, "menu", r.shrink2(vec2(9., 1.)));
        MenuBar::new().ui(&mut bar, |ui| {
            ui.menu_button("设置", |ui| {
                ui.menu_button("自动保存间隔", |ui| {
                    for interval in [Interval::One, Interval::Five] {
                        let name = format!("{} 分钟", interval.minutes());
                        if ui.radio(self.model.interval == interval, name).clicked() {
                            self.set_interval(interval);
                            ui.close_kind(egui::UiKind::Menu);
                        }
                    }
                });
            });
            ui.menu_button("曲线", |ui| {
                let channels = &mut self.model.channels;
                if ui
                    .add_enabled(
                        channels.selected.len() < channels.history.channels(),
                        egui::Button::new("全部显示"),
                    )
                    .clicked()
                {
                    channels.show_all();
                    ui.close();
                }
                if ui
                    .add_enabled(!channels.selected.is_empty(), egui::Button::new("全部隐藏"))
                    .clicked()
                {
                    channels.hide_all();
                    ui.close();
                }
                ui.separator();
                if ui.button("恢复自动范围").clicked() {
                    self.chart.reset();
                    ui.close();
                }
            });
        });
        if self.mode != Mode::Device {
            let name = match self.mode {
                Mode::Stress(_) => "压力测试 · 模拟数据",
                _ => "模拟设备",
            };
            ui.painter().text(
                r.right_center() - vec2(14., 0.),
                Align2::RIGHT_CENTER,
                name,
                FontId::proportional(14.),
                SECONDARY,
            );
        }
    }

    fn serial_card(&mut self, ui: &Ui, r: Rect) {
        let connected = self.model.link != Link::Disconnected;
        let open = if connected {
            Action::Close
        } else {
            Action::Open
        };
        let enabled = self.model.can(Action::Refresh);
        panel(ui, r);
        label(ui, sub(r, 10., 10., 152., 30.), "串口参数配置", 21., true);
        if link_button(
            ui,
            sub(r, 285., 13., 24., 24.),
            connected,
            self.model.can(open),
        )
        .clicked()
        {
            self.request(open);
        }
        label(ui, sub(r, 11., 50., 51., 25.), "串口号", 16., false);
        // Keep COM1/DEMO in the compact Qt layout, but give macOS device
        // names a full row. Use the entire list so changing the selected
        // device never makes the controls jump under the pointer.
        let long_names = self.model.ports.iter().any(|s| s.len() > 6);
        let (port_width, baud_label_x, baud_x, baud_y) = if long_names {
            (240., 11., 70., 85.)
        } else {
            (81., 161., 220., 50.)
        };
        label(
            ui,
            sub(r, baud_label_x, baud_y, 51., 25.),
            "波特率",
            16.,
            false,
        );
        if let Some(i) = combo(
            ui,
            sub(r, 70., 50., port_width, 25.),
            "port",
            &self.model.port,
            &self.model.ports,
            enabled,
        ) {
            self.model.port.clone_from(&self.model.ports[i]);
        }
        if let Some(i) = combo(
            ui,
            sub(r, baud_x, baud_y, 90., 25.),
            "baud",
            &self.model.baud.to_string(),
            &["9600", "115200"],
            enabled,
        ) {
            self.model.baud = [9600, 115200][i];
        }
        if action(
            ui,
            sub(r, 220., 85., 90., 25.),
            "refresh",
            "刷新",
            enabled,
            None,
            Some(Icon::Refresh),
        )
        .clicked()
        {
            self.request(Action::Refresh);
        }
    }

    fn file_card(&mut self, ui: &mut Ui, r: Rect) {
        panel(ui, r);
        label(ui, sub(r, 10., 10., 130., 30.), "文件设置", 21., true);
        label(
            ui,
            sub(r, 10., 43., 191., 25.),
            "保存到文件：日期+时间+",
            16.,
            false,
        );
        let recording = self.model.link == Link::Recording;
        let can_edit = !recording && self.model.pending != Some(Action::Start);
        let field = sub(r, 200., 45., 111., 25.);
        ui.painter().rect_filled(
            field,
            5.,
            if can_edit {
                Color32::WHITE
            } else {
                Color32::from_rgb(240, 244, 250)
            },
        );
        ui.painter().rect_stroke(
            field,
            5.,
            Stroke::new(1_f32, Color32::from_rgb(185, 201, 222)),
            StrokeKind::Inside,
        );
        let input = TextEdit::singleline(&mut self.model.name)
            .id_salt("filename")
            .font(FontId::proportional(15.))
            .margin(egui::Margin::symmetric(5, 2))
            .vertical_align(Align::Center)
            .hint_text("data")
            .frame(false)
            .interactive(can_edit);
        let response = ui.place(field, input);
        if response.has_focus() {
            ui.painter()
                .rect_stroke(field, 5., Stroke::new(1_f32, BLUE), StrokeKind::Inside);
        }
        response.on_hover_text(format!("保存目录\n{}", self.model.directory.display()));
        let (command, name, icon) = if recording {
            (Action::Stop, "停止", Icon::Stop)
        } else {
            (Action::Start, "启动", Icon::Start)
        };
        let enabled = self.model.can(command);
        let res = action(
            ui,
            sub(r, 220., 80., 90., 25.),
            "record",
            name,
            enabled,
            None,
            Some(icon),
        );
        if res.clicked() {
            self.request(command);
        } else if !enabled && self.model.link == Link::Disconnected {
            res.on_hover_text("先点击串口参数配置右侧的圆形开关打开串口");
        }
    }

    fn status_card(&mut self, ui: &mut Ui, r: Rect) {
        panel(ui, r);
        label(ui, sub(r, 10., 7., 130., 28.), "状态信息", 21., true);
        let failed = !self.model.errors.is_empty();
        if failed {
            let dismiss = sub(r, r.width() - 61., 9., 50., 23.);
            if action(ui, dismiss, "clear-error", "知晓", true, None, None).clicked() {
                self.model.errors.clear();
            }
        }
        let mut area = child(
            ui,
            "status",
            sub(r, 13., 39., r.width() - 24., (r.height() - 48.).max(0.)),
        );
        ScrollArea::vertical()
            .id_salt("messages")
            .auto_shrink([false; 2])
            .show(&mut area, |ui| {
                if !self.model.errors.is_empty() {
                    ui.add(
                        Label::new(RichText::new(&self.model.errors).size(14.).color(ERROR))
                            .wrap()
                            .selectable(true),
                    );
                }
                let color = if self.model.warning { WARNING } else { INK };
                ui.add(
                    Label::new(RichText::new(&self.model.status).size(15.).color(color))
                        .wrap()
                        .selectable(true),
                );
            });
    }

    fn channels(&mut self, ui: &mut Ui, r: Rect) -> Option<usize> {
        let mut highlight = None;
        panel(ui, r);
        let channels = &mut self.model.channels;
        let n = channels.history.channels();
        if n == 0 {
            return None;
        }
        let mut list = child(ui, "sidebar", r.shrink2(vec2(8., 9.)));
        list.spacing_mut().item_spacing.y = 7.;
        list.spacing_mut().scroll.bar_width = 5.;
        let step = 26. + list.spacing().item_spacing.y;
        ScrollArea::vertical()
            .id_salt(("channel_list", channels.history.id()))
            .auto_shrink([false; 2])
            .show_rows(&mut list, 26., n, |ui, rows| {
                let width = ui.available_width().min(84.);
                let top = ui.cursor().min;
                for (offset, i) in rows.enumerate() {
                    let button =
                        Rect::from_min_size(top + vec2(0., step * offset as f32), vec2(width, 26.));
                    let selected = channels.color(i);
                    let res = action(
                        ui,
                        button,
                        ("channel", i),
                        &format!("data{}", i + 1),
                        true,
                        selected,
                        None,
                    );
                    if res.clicked() {
                        channels.toggle(i);
                        ui.ctx().request_repaint();
                    }
                    // egui can retain an interaction position on the frame
                    // the pointer leaves the window. Do not leave a lone
                    // highlighted trace on screen while the app is idle.
                    if res.hovered() && ui.input(|i| i.pointer.hover_pos().is_some()) {
                        if channels.color(i).is_some() {
                            highlight = Some(i);
                        }
                        let value = channels
                            .history
                            .get(i, channels.history.end().saturating_sub(1));
                        if let Some(value) = value {
                            res.on_hover_text(format!("data{}    {value}", i + 1));
                        }
                    }
                }
            });
        highlight
    }

    fn footer(&self, ui: &Ui, r: Rect) {
        ui.painter()
            .rect_filled(r, 0., Color32::from_white_alpha(173));
        let mid = r.center().y;
        let m = &self.model;
        let color = match m.link {
            Link::Disconnected => Color32::from_gray(132),
            Link::Ready => BLUE,
            Link::Recording => GREEN,
        };
        ui.painter()
            .circle_filled(pos2(r.left() + 22., mid), 3.5, color);
        let style = FontId::proportional(13.5);
        let mut status = m.summary().to_owned();
        if m.link != Link::Disconnected {
            status.push_str(&format!("   {}   {}  8N1", m.port, m.baud));
        }
        let interval = format!("自动保存   {} 分钟", m.interval.minutes());
        let interval_rect = ui.painter().text(
            r.right_center() - vec2(16., 0.),
            Align2::RIGHT_CENTER,
            interval,
            style.clone(),
            SECONDARY,
        );
        ui.interact(
            interval_rect,
            ui.make_persistent_id("interval-info"),
            Sense::hover(),
        )
        .on_hover_text("设置 → 自动保存间隔\n停止、断开或正常退出时补写未保存的数据");
        let clip = Rect::from_min_max(r.min, pos2(r.left() + 349., r.bottom()));
        ui.painter_at(clip).text(
            pos2(r.left() + 33., mid),
            Align2::LEFT_CENTER,
            status,
            style.clone(),
            SECONDARY,
        );
        let info = if m.file.is_some() {
            format!(
                "采集 {} 行     已保存 {} 行     {} {} 行",
                m.channels.history.end(),
                m.saved,
                if m.link == Link::Recording {
                    "待保存"
                } else {
                    "未确认"
                },
                m.buffered()
            )
        } else if m.channels.history.channels() > 0 {
            format!(
                "{} 条曲线     每条 {} 点",
                m.channels.history.channels(),
                m.channels.history.len()
            )
        } else {
            String::new()
        };
        if !info.is_empty() {
            let clip = Rect::from_min_max(
                pos2(r.left() + 355., r.top()),
                pos2(interval_rect.left() - 15., r.bottom()),
            );
            ui.painter_at(clip).text(
                clip.left_center(),
                Align2::LEFT_CENTER,
                info,
                style,
                SECONDARY,
            );
            if let Some(file) = &m.file {
                let res = ui
                    .interact(clip, ui.make_persistent_id("current-file"), Sense::click())
                    .on_hover_text(format!("{}\n点击复制完整路径", file.display()));
                if res.clicked() {
                    ui.ctx().copy_text(file.to_string_lossy().into_owned());
                }
            }
        }
    }
}
