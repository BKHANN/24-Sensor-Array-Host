use super::{
    plot::{self, Graph, View},
    *,
};

pub(super) struct Charts {
    pub view: View,
    pub curves: Curves,
    pub pinned: bool,
    pub panel: bool,
    pub split: f32,
    pub climate: bool,
    pub large_climate: bool,
    pub marks: bool,
    pub group: usize,
    pub history: bool,
    keyboard_details: bool,
}
impl Charts {
    pub(super) fn switch_group(&mut self, group: usize) {
        if group != self.group {
            self.group = group;
            self.view.y = [None; 6];
            self.view.focus = None;
        }
    }
    pub fn new(schema: &Schema, settings: &Settings) -> Self {
        Self {
            view: View::default(),
            curves: settings.curves.get(&schema.id).cloned().unwrap_or_default(),
            pinned: settings.pinned,
            panel: settings.pinned,
            split: settings.split,
            climate: settings.climate,
            large_climate: false,
            marks: settings.marks,
            group: 0,
            history: false,
            keyboard_details: false,
        }
    }
}

pub(super) struct ChartSource<'a> {
    pub schema: &'a Schema,
    pub data: &'a [Traces],
    pub start: &'a str,
    pub plan: Option<&'a experiment::script::Plan>,
    pub events: &'a [Log],
}
fn cursor_values(
    ui: &mut Ui,
    s: Skin,
    t: &Traces,
    pens: &[Vec<plot::Pen>; 2],
    sec: u64,
    plan: Option<&experiment::script::Plan>,
) {
    let fields = pens.iter().flatten().collect::<Vec<_>>();
    let cols = fields.len().div_ceil(8).clamp(1, 4);
    ui.set_width((cols as f32 * 178.).max(238.));
    ui.spacing_mut().item_spacing = vec2(6., 2.);
    ui.spacing_mut().interact_size.y = 20.;
    let mut title = format!("{} · {sec} 秒", hms(sec));
    if let Some(p) = plan {
        let (step, post) = p.current(sec);
        if post {
            title.push_str(" · 额外采集");
        } else {
            title += &format!(" · 第 {} 步  {}", p.index(sec) + 1, step.label);
        }
    }
    ui.add(Label::new(s.text(&title, 13.).strong()).truncate())
        .on_hover_text(title);
    ui.separator();
    ScrollArea::vertical().max_height(244.).show(ui, |ui| {
        for row in fields.chunks(cols) {
            ui.horizontal(|ui| {
                for pen in row {
                    let text = format!(
                        "{}   {} {}",
                        pen.label,
                        pen.value(t.get(pen.field, sec)),
                        pen.unit
                    );
                    let (dot, _) = ui.allocate_exact_size(vec2(8., 14.), Sense::hover());
                    ui.painter().circle_filled(dot.center(), 3.25, pen.color);
                    cell(
                        ui,
                        151.,
                        20.,
                        Align::Min,
                        Label::new(s.text(&text, 13.).monospace()).truncate(),
                    )
                    .on_hover_text(text);
                }
            });
        }
    });
}

fn card(ui: &Ui, s: Skin, r: Rect) {
    ui.painter()
        .rect(r, 8, s.paper, stroke(1., s.grid), StrokeKind::Inside);
}
impl Charts {
    fn context_menu(
        &mut self,
        graph: &Response,
        s: Skin,
        traces: &Traces,
        has_plan: bool,
        hover_readings: &mut bool,
    ) -> bool {
        let mut export = false;
        let menu = Popup::context_menu(graph).width(172.).show(|ui| {
            ui.set_min_width(152.);
            ui.spacing_mut().interact_size.y = 28.;
            let command = |ui: &mut Ui, name: &str, key: &str| {
                ui.add(Button::new(s.text(name, 13.)).shortcut_text(s.sub(key)))
                    .clicked()
            };
            if !self.history
                && command(
                    ui,
                    if self.view.x.is_some() {
                        "回到实时"
                    } else {
                        "暂停跟随"
                    },
                    "Space",
                )
            {
                self.view.toggle_follow(traces);
                ui.close();
            }
            if command(ui, "复位", "Home") {
                self.view.reset();
                ui.close();
            }
            ui.separator();
            if ui
                .checkbox(hover_readings, s.text("鼠标悬停读数", 13.))
                .changed()
            {
                ui.close();
            }
            if has_plan {
                ui.checkbox(&mut self.marks, s.text("显示步骤标记", 13.));
            }
            ui.separator();
            if command(ui, "导出图片", "") {
                export = true;
                ui.close();
            }
        });
        if menu.is_some() {
            self.view.hover = None;
            self.keyboard_details = false;
        }
        export
    }

    fn cursor_controls(
        &mut self,
        ui: &mut Ui,
        s: Skin,
        t: &Traces,
        pens: &[Vec<plot::Pen>; 2],
        plan: Option<&experiment::script::Plan>,
    ) {
        let Some(sec) = self.view.select else {
            return;
        };
        let mut label = format!("游标 {}", hms(sec));
        if let Some(p) = plan {
            let (step, extra) = p.current(sec);
            let stage = if extra {
                "额外采集".into()
            } else if step.finish() {
                "收尾".into()
            } else {
                format!("第 {} 步", p.index(sec) + 1)
            };
            label += &format!(" · {stage}");
        }
        ui.menu_button(s.text(label, 13.).color(s.focus), |ui| {
            cursor_values(ui, s, t, pens, sec, plan);
        })
        .response
        .on_hover_text("查看该秒的全部读数 · 左右方向键逐秒移动");
        if s.button(ui, "最新值", true).clicked() {
            self.view.select = None;
        }
    }

    fn channel_controls(&mut self, ui: &mut Ui, s: Skin, pens: &[plot::Pen], allow_all: bool) {
        let on = pens
            .iter()
            .filter(|p| self.curves.on.contains(&p.key))
            .count();
        right(ui, |ui| {
            let label = format!("通道  {on}/{}", pens.len());
            if ui
                .selectable_label(self.panel, s.text(label, 13.))
                .on_hover_text(if self.panel {
                    "收起通道"
                } else if pens.len() == 24 {
                    "选择电阻、温度与湿度曲线"
                } else {
                    "选择曲线"
                })
                .clicked()
            {
                self.panel = !self.panel;
                if !self.panel {
                    self.pinned = false;
                }
            }
            if allow_all
                && ui.available_width() > 58.
                && s.button(ui, if on == pens.len() { "全隐" } else { "全显" }, true)
                    .clicked()
            {
                for p in pens {
                    self.curves.select(&p.key, on != pens.len())
                }
            }
        });
    }

    fn climate_header(&mut self, ui: &mut Ui, s: Skin, rect: Rect, enlarged: bool) {
        // Both labels stay at the outer edges, above their own tick columns.
        // They do not depend on which curves are visible in the channel panel.
        if self.climate {
            within(ui, "axis-units", rect, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.label(s.text("温度（°C）", 13.));
                    right(ui, |ui| {
                        ui.label(s.text("湿度（%RH）", 13.));
                    });
                });
            });
        }
        if enlarged {
            return;
        }
        let title_width = 4. * s.size(14.) + 20.;
        let enlarge_width = if self.climate {
            2. * s.size(12.) + 16.
        } else {
            0.
        };
        let center =
            Rect::from_center_size(rect.center(), vec2(title_width + enlarge_width, s.height()));
        within(ui, "climate-title", center, |ui| {
            ui.spacing_mut().button_padding.x = 4.;
            let title = if self.climate {
                "−  温湿度"
            } else {
                "+  温湿度"
            };
            let (fold, enlarge) = center.split_left_right_at_x(center.left() + title_width);
            if ui
                .place(fold, Button::new(s.text(title, 14.).strong()).frame(false))
                .clicked()
            {
                self.climate = !self.climate;
                self.large_climate = false;
            }
            if enlarge_width > 0.
                && ui
                    .place(enlarge, Button::new(s.sub("放大")).frame(false))
                    .on_hover_text("单独查看温湿度图")
                    .clicked()
            {
                self.large_climate = true;
            }
        });
    }

    pub fn show(
        &mut self,
        ui: &mut Ui,
        s: Skin,
        source: ChartSource<'_>,
        hover_readings: &mut bool,
    ) -> bool {
        let ChartSource {
            schema,
            data,
            start,
            plan,
            events,
        } = source;
        let mut export = false;
        self.view.hover = None;
        self.view.focus = None;
        let full = ui.available_rect_before_wrap();
        let array = schema.array();
        let group = self.group.min(data.len() - 1);
        let mut next_group = group;
        self.shortcuts(ui, &data[group]);
        let gap = if s.small { 6. } else { 12. };
        let t = &data[group];
        let all = plot::split(schema, group, &self.curves, s, true);
        let mut inner = full;
        if self.panel {
            let width = if array {
                (full.width() * 0.375).clamp(392., 480.)
            } else {
                290.
            };
            let panel = Rect::from_min_max(pos2(full.right() - width, full.top()), full.max);
            inner.set_right(panel.left() - gap);
            card(ui, s, panel);
            within(
                ui,
                "channels",
                panel.shrink(if s.small { 7. } else { 12. }),
                |ui| self.channels(ui, s, schema, t, &all),
            );
        }
        let enlarged = array && self.climate && self.large_climate;
        let climate_h = if array {
            if self.climate {
                (inner.height() * (1. - self.split))
                    .max(if s.small { 115. } else { 154. })
                    .min(inner.height() * 0.6)
            } else if s.small {
                34.
            } else {
                43.
            }
        } else {
            0.
        };
        let h1 = inner.height() - climate_h - if array { gap } else { 0. };
        let upper = Rect::from_min_size(inner.min, vec2(inner.width(), h1));
        let lower = if enlarged {
            inner
        } else {
            Rect::from_min_max(pos2(inner.left(), upper.bottom() + gap), inner.max)
        };
        if !enlarged {
            card(ui, s, upper);
        }
        if array {
            card(ui, s, lower);
        }
        let inset = if s.small { 9. } else { 14. };
        let head = if s.small { 32. } else { 42. };
        let header = |rect: Rect| {
            Rect::from_min_size(
                rect.min + vec2(inset, 1.),
                vec2(rect.width() - 2. * inset, head),
            )
        };
        let plot_box =
            |rect: Rect| Rect::from_min_max(rect.min + vec2(5., head), rect.max - vec2(5., 6.));
        let upper_body = plot_box(upper);
        let hdr = header(if enlarged { lower } else { upper });
        within(ui, "plot-heading", hdr, |ui| {
            ui.horizontal_centered(|ui| {
                if enlarged {
                    ui.label(s.text("温湿度", 14.).strong());
                    if s.compact_button(ui, "还原").clicked() {
                        self.large_climate = false;
                    }
                } else {
                    let first = &schema.groups[group].fields[0];
                    if !array && data.len() > 1 {
                        ComboBox::from_id_salt("measurement-group")
                            .selected_text(&first.group)
                            .show_ui(ui, |ui| {
                                for (i, g) in schema.groups.iter().enumerate() {
                                    ui.selectable_value(&mut next_group, i, &g.fields[0].group);
                                }
                            });
                    } else {
                        let title = if array {
                            "传感器电阻"
                        } else {
                            &first.group
                        };
                        ui.label(s.text(title, 14.).strong());
                    }
                    ui.label(s.sub(&first.unit));
                }
                self.cursor_controls(ui, s, t, &all, plan);
                self.channel_controls(ui, s, &all[0], !enlarged && hdr.width() > 485.);
            });
        });
        let mut lower_body = plot_box(lower);
        if array {
            if self.climate && !enlarged {
                let line = Rect::from_min_max(upper.left_bottom(), lower.right_top());
                let res = ui
                    .interact(line, ui.id().with("split"), Sense::drag())
                    .on_hover_cursor(CursorIcon::ResizeVertical);
                let c = if res.hovered() || res.dragged() {
                    s.primary
                } else {
                    s.edge
                };
                ui.painter().line_segment(
                    [line.center() - vec2(14., 0.), line.center() + vec2(14., 0.)],
                    stroke(1.8, c),
                );
                if res.dragged()
                    && let Some(pos) = res.interact_pointer_pos()
                {
                    self.split = ((pos.y - inner.top()) / inner.height()).clamp(0.4, 0.79)
                }
            }
            let mut axes = header(lower);
            if enlarged {
                axes = Rect::from_min_size(axes.min + vec2(0., head), vec2(axes.width(), 26.));
                lower_body.min.y += 26.;
            }
            self.climate_header(ui, s, axes, enlarged);
        }
        let [a, b] = plot::split(schema, group, &self.curves, s, false);
        let main = Graph {
            data: t,
            pens: &a,
            plan,
            marks: self.marks,
            dual: false,
            chart: 0,
            empty: "",
        };
        let env = Graph {
            data: t,
            pens: &b,
            plan,
            marks: self.marks,
            dual: true,
            chart: 1,
            empty: "",
        };
        let mut scenes = Vec::with_capacity(2);
        if !enlarged {
            scenes.push((&main, upper_body));
        }
        if array && self.climate && lower_body.height() > 38. {
            scenes.push((&env, lower_body))
        }
        for &(chart, r) in &scenes {
            let resp = chart.interact(ui, r, &mut self.view, *hover_readings);
            export |= self.context_menu(&resp, s, t, plan.is_some(), hover_readings);
        }
        if Popup::is_any_open(ui.ctx()) {
            self.view.hover = None;
        }
        if self.keyboard_details
            && !self.panel
            && let Some(sec) = self.view.select
        {
            self.view.hover = None;
            Area::new(ui.id().with("keyboard-readout"))
                .fixed_pos(hdr.left_bottom() + vec2(4., 5.))
                .order(Order::Tooltip)
                .movable(false)
                .interactable(false)
                .show(ui.ctx(), |ui| {
                    Frame::popup(ui.style()).show(ui, |ui| {
                        cursor_values(ui, s, t, &all, sec, plan);
                    });
                });
        }
        for (chart, r) in scenes {
            let mut v = self.view.clone();
            if v.focus
                .is_some_and(|f| chart.pens.iter().all(|p| p.field != f))
            {
                v.focus = None
            }
            chart.screen(&ui.painter().with_clip_rect(r.expand(1.)), s, r, &v);
            chart.overlay(ui, s, r, &v, start, events);
        }
        // Switch data, channel selection and units together on the next frame.
        if next_group != self.group {
            self.switch_group(next_group);
            ui.ctx().request_repaint();
        }
        export
    }

    fn shortcuts(&mut self, ui: &Ui, t: &Traces) {
        let active = !Popup::is_any_open(ui.ctx())
            && ui.memory(|m| {
                m.top_modal_layer().is_none()
                    && m.focused()
                        .is_none_or(|f| (0usize..=1).any(|k| f == ui.id().with(("graph", k))))
            });
        if !active
            || ui.input(|i| {
                i.pointer.delta() != Vec2::ZERO
                    || i.pointer.any_down()
                    || i.raw_scroll_delta != Vec2::ZERO
                    || i.key_pressed(Key::Escape)
                    || i.key_pressed(Key::Tab)
            })
        {
            self.keyboard_details = false;
        }
        if !active {
            return;
        }
        if ui.input(|i| i.key_pressed(Key::Space)) && !self.history {
            self.view.toggle_follow(t);
        }
        if ui.input(|i| i.key_pressed(Key::Home)) {
            self.view.reset();
        }
        if t.end() <= t.start() {
            return;
        }
        let delta = ui.input(|i| {
            i64::from(i.key_pressed(Key::ArrowRight)) - i64::from(i.key_pressed(Key::ArrowLeft))
        });
        if delta != 0 {
            let sec = self
                .view
                .select
                .unwrap_or_else(|| t.end() - 1)
                .saturating_add_signed(delta)
                .clamp(t.start(), t.end() - 1);
            self.view.select = Some(sec);
            let x = self.view.x.unwrap_or_else(|| plot::Span::auto(t));
            if sec as f64 > x.1 || (sec as f64) < x.0 {
                let left = (sec as f64 - x.len() / 2.).max(t.start() as f64);
                self.view.x = Some(plot::Span(left, left + x.len()));
            }
            self.keyboard_details = true;
        }
    }

    fn curve_tile(
        &mut self,
        ui: &mut Ui,
        s: Skin,
        r: Rect,
        p: &plot::Pen,
        group: &[plot::Pen],
        sample: Option<f64>,
    ) {
        let resp = ui
            .interact(r, ui.id().with(&p.key), Sense::click())
            .on_hover_cursor(CursorIcon::PointingHand);
        if plot::double_click_here(&resp) {
            for q in group {
                self.curves.select(&q.key, q.field == p.field);
            }
        } else if resp.clicked() {
            self.curves.toggle(&p.key)
        }
        if resp.hovered() || resp.has_focus() {
            self.view.focus = Some(p.field);
        }
        let on = self.curves.on.contains(&p.key);
        let text = p.value(sample);
        ui.painter().rect(
            r,
            5,
            if on || resp.hovered() {
                tint(s.paper, p.color, 0.095)
            } else {
                s.back
            },
            stroke(1., if on { p.color } else { s.grid }),
            StrokeKind::Inside,
        );
        let offset = (r.height() * 0.235).min(10.);
        let row_y = r.center().y - offset;
        ui.painter()
            .circle_filled(pos2(r.center().x - 11., row_y), 3.2, p.color);
        ui.painter().text(
            pos2(r.center().x + 4., row_y),
            Align2::CENTER_CENTER,
            &p.label,
            FontId::monospace(s.size(12.)),
            s.ink,
        );
        let size = (r.width() * 1.48 / text.chars().count() as f32).clamp(12., s.size(12.));
        ui.painter()
            .with_clip_rect(ui.clip_rect().intersect(r))
            .text(
                r.center() + vec2(0., offset),
                Align2::CENTER_CENTER,
                &text,
                FontId::monospace(size),
                s.ink,
            );
        resp.widget_info(|| {
            WidgetInfo::selected(
                WidgetType::Checkbox,
                true,
                on,
                format!("通道 {}，{text} {}", p.label, p.unit),
            )
        });
        focus(ui, &resp, s);
        resp.on_hover_text(format!(
            "{} · {text} {}   单击显隐，双击单独显示",
            p.label, p.unit
        ));
    }

    fn array_tiles(
        &mut self,
        ui: &mut Ui,
        s: Skin,
        fields: &[Vec<plot::Pen>; 2],
        data: &Traces,
        sec: u64,
    ) {
        let [pens, climate] = fields;
        // Keep all 32 cells visible even on the compact live page. History
        // can also contain file warnings, so retain a scroll fallback there.
        let gap = if s.small { 3. } else { 4. };
        let section = if s.small { 36. } else { 54. };
        let header = 25.;
        let gutter = 32.;
        let available = ui.available_height() - header - gap * 4. - section;
        let height = (available / 6.).clamp(39., 68.);
        let climate_h = height.min(56.);
        let total = height * 4. + climate_h * 2. + header + gap * 4. + section;
        ScrollArea::vertical()
            .id_salt("array-scroll")
            .auto_shrink([false, true])
            .show(ui, |ui| {
                ui.spacing_mut().interact_size.y = 24.;
                let (grid, _) =
                    ui.allocate_exact_size(vec2(ui.available_width(), total), Sense::hover());
                let width = (grid.width() - 5. * gap - gutter) / 6.;
                let tl = grid.min + vec2(gutter, header);
                let mut toggle = |ids: Vec<usize>| {
                    let choose = ids.iter().any(|&n| !self.curves.on.contains(&pens[n].key));
                    for j in ids {
                        self.curves.select(&pens[j].key, choose);
                    }
                };
                for col in 0..6 {
                    let r = Rect::from_min_size(
                        tl + vec2(col as f32 * (width + gap), -header),
                        vec2(width, 24.),
                    );
                    let response = ui.place(
                        r,
                        Button::new(s.sub(format!("列 {}", col + 1))).frame(false),
                    );
                    name_control(&response, || format!("显示或隐藏传感器第 {} 列", col + 1));
                    focus(ui, &response, s);
                    if response.clicked() {
                        toggle((0..4).map(|r| r * 6 + 5 - col).collect())
                    }
                }
                for row in 0..4 {
                    let r = Rect::from_min_size(
                        tl + vec2(-gutter, row as f32 * (height + gap)),
                        vec2(gutter - gap, height),
                    );
                    let response =
                        ui.place(r, Button::new(s.sub((row + 1).to_string())).frame(false));
                    name_control(&response, || format!("显示或隐藏传感器第 {} 行", row + 1));
                    focus(ui, &response, s);
                    if response.clicked() {
                        toggle((row * 6..row * 6 + 6).collect())
                    }
                }
                for row in 0..4 {
                    for col in 0..6 {
                        let p = &pens[row * 6 + 5 - col];
                        let r = Rect::from_min_size(
                            tl + vec2(col as f32 * (width + gap), row as f32 * (height + gap)),
                            vec2(width, height),
                        );
                        self.curve_tile(ui, s, r, p, pens, data.get(p.field, sec));
                    }
                }
                let section_top = tl.y + 4. * height + 3. * gap;
                let controls = Rect::from_min_size(
                    pos2(grid.left(), section_top),
                    vec2(grid.width(), section),
                );
                within(ui, "climate-switches", controls, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.label(s.text("温湿度", 14.).strong());
                        let n = climate
                            .iter()
                            .filter(|p| self.curves.on.contains(&p.key))
                            .count();
                        ui.label(s.sub(format!("{n}/8")));
                        right(ui, |ui| {
                            for (text, show) in [("全隐", false), ("全显", true)] {
                                let button = s.compact_button(ui, text);
                                name_control(&button, || format!("温湿度曲线{text}"));
                                if button.clicked() {
                                    for p in climate {
                                        self.curves.select(&p.key, show);
                                    }
                                }
                            }
                        });
                    });
                });
                let cw = (grid.width() - 3. * gap - gutter) / 4.;
                // The serial frame interleaves T/H after each six sensors. Do not
                // use the card index as the source-field index.
                for (row, right) in [false, true].into_iter().enumerate() {
                    let y = controls.bottom() + row as f32 * (climate_h + gap);
                    let mut cells = climate.iter().filter(|p| p.right == right).peekable();
                    if let Some(p) = cells.peek() {
                        ui.painter().text(
                            pos2(grid.left() + (gutter - gap) * 0.5, y + climate_h * 0.5),
                            Align2::CENTER_CENTER,
                            &p.unit,
                            FontId::proportional(12.),
                            s.muted,
                        );
                    }
                    for (col, p) in cells.enumerate() {
                        let r = Rect::from_min_size(
                            pos2(tl.x + col as f32 * (cw + gap), y),
                            vec2(cw, climate_h),
                        );
                        self.curve_tile(ui, s, r, p, climate, data.get(p.field, sec));
                    }
                }
            });
    }

    fn channels(
        &mut self,
        ui: &mut Ui,
        s: Skin,
        schema: &Schema,
        data: &Traces,
        fields: &[Vec<plot::Pen>; 2],
    ) {
        let pens = &fields[0];
        ui.horizontal(|ui| {
            ui.label(
                s.text(
                    if schema.array() {
                        "通道阵列"
                    } else {
                        "曲线选择"
                    },
                    14.,
                )
                .strong(),
            );
            let count = pens
                .iter()
                .filter(|p| self.curves.on.contains(&p.key))
                .count();
            ui.label(s.sub(format!("{count}/{}", pens.len())));
            right(ui, |ui| {
                if tool(ui, s, Icon::Close, "收起通道").clicked() {
                    self.panel = false;
                    self.pinned = false
                }
                ui.checkbox(&mut self.pinned, "固定");
            });
        });
        ui.horizontal(|ui| {
            for label in ["全选", "反选", "全隐"] {
                if s.button(ui, label, true).clicked() {
                    for p in pens {
                        let on = match label {
                            "全选" => true,
                            "反选" => !self.curves.on.contains(&p.key),
                            _ => false,
                        };
                        self.curves.select(&p.key, on);
                    }
                }
            }
            if schema.array() {
                let time = self
                    .view
                    .select
                    .map_or_else(|| "最新值".into(), |sec| format!("游标 {}", hms(sec)));
                ui.label(s.sub(format!("{time} · kΩ")));
            }
        });
        let sec = self
            .view
            .select
            .unwrap_or_else(|| data.end().saturating_sub(1));
        if schema.array() {
            self.array_tiles(ui, s, fields, data, sec);
        } else {
            ScrollArea::vertical().show(ui, |ui| {
                for p in pens {
                    ui.horizontal(|ui| {
                        let mut on = self.curves.on.contains(&p.key);
                        if ui
                            .checkbox(&mut on, RichText::new(&p.label).color(p.color))
                            .changed()
                        {
                            self.curves.select(&p.key, on)
                        }
                        right(ui, |ui| {
                            ui.monospace(format!("{} {}", p.value(data.get(p.field, sec)), p.unit))
                        });
                    });
                }
            });
        }
    }
}
