use super::*;

pub(super) struct SidebarArt {
    pub(super) logo: Option<TextureHandle>,
    pub(super) background: Option<TextureHandle>,
}

impl SidebarArt {
    pub(super) fn load(ctx: &Context) -> Self {
        // Reuse the window icon. Keep only the display-resolution textures,
        // and let each renderer upload them once per context.
        static BACKGROUND: std::sync::LazyLock<Option<Arc<ColorImage>>> =
            std::sync::LazyLock::new(|| {
                crate::theme::SIDEBAR.map(|bytes| {
                    let pixels =
                        image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
                            .expect("bundled sidebar artwork")
                            .thumbnail(480, 640)
                            .into_rgba8();
                    Arc::new(ColorImage::from_rgba_unmultiplied(
                        [pixels.width() as usize, pixels.height() as usize],
                        pixels.as_raw(),
                    ))
                })
            });
        let logo = crate::theme::icon().map(|icon| {
            let pixels = image::RgbaImage::from_raw(icon.width, icon.height, icon.rgba)
                .expect("window icon pixels");
            let logo = image::imageops::thumbnail(&pixels, 64, 64);
            ctx.load_texture(
                "serial24-logo",
                ColorImage::from_rgba_unmultiplied([64, 64], logo.as_raw()),
                TextureOptions::LINEAR,
            )
        });
        let background = BACKGROUND.as_ref().map(|image| {
            ctx.load_texture("serial24-sidebar", image.clone(), TextureOptions::LINEAR)
        });
        Self { logo, background }
    }

    fn paint_background(&self, painter: &Painter, space: Rect, dark: bool) {
        if space.height() < 40. {
            return;
        }
        let Some(background) = &self.background else {
            return;
        };
        let source = background.size_vec2();
        let scale = (space.width() / source.x).min(space.height() / source.y);
        let dest = Align2::CENTER_BOTTOM.anchor_size(space.center_bottom(), source * scale);
        painter.image(
            background.id(),
            dest,
            Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
            Color32::from_white_alpha(if dark { 150 } else { 194 }),
        );
    }
}

impl Studio {
    pub(super) fn chrome(&mut self, ctx: &Context) {
        let s = self.skin;
        CentralPanel::default()
            .frame(Frame::new().fill(s.back))
            .show(ctx, |ui| {
                let screen = ui.max_rect();
                let compact = s.small || self.config.collapsed;
                let width = if compact { 52. } else { 208. };
                let pad = if s.small { 8. } else { 18. };
                let bh = if s.small { 28. } else { 36. };
                let sidebar = Rect::from_min_size(screen.min, vec2(width, screen.height()));
                let bottom = Rect::from_min_size(
                    sidebar.right_bottom() - vec2(0., bh),
                    vec2(screen.width() - width, bh),
                );
                let mut main = Rect::from_min_max(sidebar.right_top(), bottom.right_top())
                    .shrink2(vec2(pad, if s.small { 7. } else { 14. }));
                ui.painter().rect_filled(sidebar, 0, s.side);
                for (a, b) in [
                    (sidebar.right_top(), sidebar.right_bottom()),
                    (bottom.left_top(), bottom.right_top()),
                ] {
                    ui.painter().line_segment([a, b], stroke(1., s.grid));
                }
                within(ui, "sidebar", sidebar, |ui| self.sidebar(ui, compact));
                within(ui, "bottom", bottom.shrink2(vec2(pad, 0.)), |ui| {
                    self.statusbar(ui)
                });
                if self.live.linked() && !self.live.stopping && self.page != Page::Heating {
                    let h = if s.small || !self.progress_open {
                        35.
                    } else {
                        77.
                    };
                    let r = Rect::from_min_size(
                        main.left_bottom() - vec2(0., h),
                        vec2(main.width(), h),
                    );
                    main.set_bottom(r.top() - if s.small { 6. } else { 10. });
                    within(ui, "progress", r, |ui| self.progress(ui));
                }
                within(ui, ("page", self.page as usize), main, |ui| {
                    match self.page {
                        Page::Overview => {
                            let source = charts::ChartSource {
                                schema: &self.schema,
                                data: &self.live.data,
                                start: self.live.start(),
                                plan: self.live.plan(),
                                events: &self.live.events,
                            };
                            if self
                                .charts
                                .show(ui, s, source, &mut self.config.hover_readings)
                            {
                                self.open_export(false)
                            }
                        }
                        Page::Devices => self.connections(ui),
                        Page::Heating => self.heating(ui),
                        Page::Flow => self.flow(ui),
                        Page::Script => self.script(ui),
                        Page::History => self.all_records(ui),
                        Page::Detail => self.detail(ui),
                        Page::Settings => self.settings(ui),
                    }
                });
            });
    }

    fn sidebar(&mut self, ui: &mut Ui, compact: bool) {
        let s = self.skin;
        let r = ui.max_rect();
        let inset = if compact { 7. } else { 10. };
        let x = r.left() + inset;
        let w = r.width() - 2. * inset;
        let hh = s.title_height();
        let center = r.left_top() + vec2(if compact { 26. } else { 28. }, hh * 0.5);
        if !compact {
            let title = if let Some(logo) = &self.sidebar_art.logo {
                ui.painter().image(
                    logo.id(),
                    Rect::from_center_size(center, Vec2::splat(32.)),
                    Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)),
                    Color32::WHITE,
                );
                center + vec2(22., 0.)
            } else {
                pos2(x + 8., center.y)
            };
            ui.painter().text(
                title,
                Align2::LEFT_CENTER,
                "Serial24",
                FontId::proportional(s.size(17.)),
                s.ink,
            );
            if self.sim {
                let tag =
                    Rect::from_center_size(r.right_top() + vec2(-61., hh * 0.5), vec2(44., 28.));
                within(ui, "simulation", tag, |ui| {
                    ui.horizontal_centered(|ui| s.pill(ui, "模拟", s.warn));
                });
            }
        }
        let pos = pos2(
            if compact {
                r.center().x
            } else {
                r.right() - 24.
            },
            center.y,
        );
        let resp = ui.interact(
            Rect::from_center_size(pos, Vec2::splat(30.)),
            ui.id().with("collapse"),
            if s.small {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        if resp.hovered() {
            ui.painter().rect_filled(resp.rect, 6, s.hover);
        }
        icon(ui.painter(), pos, Icon::Side, 18., s.muted);
        focus(ui, &resp, s);
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, !s.small, "切换侧栏"));
        if resp
            .on_hover_text(if s.small {
                "紧凑窗口自动折叠导航"
            } else if compact {
                "展开侧栏"
            } else {
                "收起侧栏"
            })
            .clicked()
            && !s.small
        {
            self.config.collapsed = !self.config.collapsed;
        }
        let h = if s.small { 32. } else { 36. };
        let action = Rect::from_min_size(
            pos2(x, r.top() + hh + if s.small { 4. } else { 8. }),
            vec2(w, h),
        );
        // Only the live stop control sits above the modal shield.
        if self.dialog.is_some() && self.live.busy() {
            Area::new(Id::new("live-stop"))
                .order(Order::Foreground)
                .fixed_pos(action.min)
                .movable(false)
                .default_size(action.size())
                .show(ui.ctx(), |ui| {
                    ui.set_min_size(action.size());
                    self.run_action(ui, action, compact);
                });
        } else {
            self.run_action(ui, action, compact);
        }
        let mut y = action.bottom() + if s.small { 9. } else { 18. };
        if self.live.busy() {
            let info = Rect::from_min_size(
                pos2(x, action.bottom() + 4.),
                vec2(w, if compact { 35. } else { 44. }),
            );
            self.run_status(ui, info, compact);
            y = info.bottom() + 6.;
        }

        let row = |y: f32, kind: Icon, label: &str, selected: bool| {
            let rect = Rect::from_min_size(pos2(x, y), vec2(w, h));
            let resp = ui.interact(rect, ui.id().with((label, y as u32)), Sense::click());
            let fill = if selected {
                tint(s.side, s.primary, 0.11)
            } else if resp.hovered() {
                s.hover
            } else {
                s.side
            };
            ui.painter().rect_filled(rect, 7, fill);
            let col = if selected { s.primary } else { s.ink };
            icon(
                ui.painter(),
                pos2(
                    if compact { rect.center().x } else { x + 18. },
                    rect.center().y,
                ),
                kind,
                17.,
                col,
            );
            if !compact {
                ui.painter().with_clip_rect(rect.shrink(4.)).text(
                    rect.left_center() + vec2(36., 0.),
                    Align2::LEFT_CENTER,
                    label,
                    FontId::proportional(s.size(13.)),
                    col,
                );
            }
            focus(ui, &resp, s);
            resp.widget_info(|| WidgetInfo::selected(WidgetType::Button, true, selected, label));
            if compact || label.chars().count() > 10 {
                resp.clone().on_hover_text(label);
            }
            resp.on_hover_cursor(CursorIcon::PointingHand).clicked()
        };
        for page in [
            Page::Overview,
            Page::Devices,
            Page::Heating,
            Page::Flow,
            Page::Script,
        ] {
            if !self.schema.array() && !matches!(page, Page::Overview | Page::Devices) {
                continue;
            }
            if row(y, page.icon(), page.title(), self.page == page) {
                self.go(page)
            }
            y += h + 3.;
        }
        let foot = r.bottom() - h - 11.;
        let status_top = self.port_status(ui, foot, compact);
        y += if s.small { 5. } else { 18. };
        if !compact {
            ui.painter().text(
                pos2(x + 11., y + 11.),
                Align2::LEFT_CENTER,
                "最近实验",
                FontId::proportional(s.size(12.)),
                s.muted,
            );
            y += 28.;
            let mut open = None;
            for entry in self.library.records.iter().take(5) {
                if y + 2. * h + 8. > status_top {
                    break;
                }
                if row(y, Icon::Clock, &entry.info.name, false) {
                    open = Some(entry.dir.clone())
                }
                y += h + 1.;
            }
            if let Some(dir) = open {
                self.open_history(dir)
            }
        }
        if row(
            y,
            if compact { Icon::Clock } else { Icon::Menu },
            "全部记录",
            matches!(self.page, Page::History | Page::Detail),
        ) {
            self.go(Page::History)
        }
        if row(foot, Icon::Settings, "设置", self.page == Page::Settings) {
            self.go(Page::Settings)
        }
        if !compact {
            // The illustration never occupies a history row or the device status area.
            self.sidebar_art.paint_background(
                ui.painter(),
                Rect::from_min_max(
                    pos2(r.left(), y + h + 8.),
                    pos2(r.right(), status_top - 12.),
                ),
                s.dark,
            );
            ui.painter().text(
                pos2(r.right() - 20., foot + h * 0.5),
                Align2::RIGHT_CENTER,
                env!("CARGO_PKG_VERSION"),
                FontId::monospace(s.size(12.)),
                s.muted,
            );
        }
    }
    fn run_action(&mut self, ui: &mut Ui, rect: Rect, compact: bool) {
        let s = self.skin;
        let busy = self.live.busy();
        let enabled = if busy {
            !self.live.stopping
        } else {
            self.dialog.is_none()
        };
        let label = if self.live.stopping {
            "正在收尾"
        } else if self.live.pending {
            "取消启动"
        } else if self.live.linked() {
            "停止实验"
        } else if busy {
            "停止采集"
        } else {
            "新建实验…"
        };
        let id = Id::new(if busy {
            "stop-experiment"
        } else {
            "new-experiment"
        });
        let res = ui.interact(
            rect,
            id,
            if enabled {
                Sense::click()
            } else {
                Sense::hover()
            },
        );
        let hover = enabled && res.hovered();
        let (fill, edge, color) = if busy {
            (
                tint(s.paper, s.bad, if hover { 0.15 } else { 0.075 }),
                tint(s.paper, s.bad, 0.5),
                s.bad,
            )
        } else {
            (
                if hover { s.hover } else { s.paper },
                tint(s.side, s.ink, 0.16),
                s.ink,
            )
        };
        let color = if enabled { color } else { s.muted };
        ui.painter()
            .rect(rect, 7, fill, stroke(1., edge), StrokeKind::Inside);
        let mut at = rect.center();
        if !compact {
            let title = ui.painter().text(
                rect.center() + vec2(12., 0.),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(s.size(13.)),
                color,
            );
            at.x = title.left() - 17.;
            if !busy {
                icon(
                    ui.painter(),
                    rect.right_center() - vec2(15., 0.),
                    Icon::Chevron,
                    13.,
                    s.muted,
                );
            }
        }
        icon(
            ui.painter(),
            at,
            if busy { Icon::Stop } else { Icon::Plus },
            17.,
            color,
        );
        res.widget_info(|| WidgetInfo::labeled(WidgetType::Button, enabled, label));
        focus(ui, &res, s);
        if !enabled {
            return;
        }
        let res = res.on_hover_cursor(CursorIcon::PointingHand);
        if compact {
            res.clone().on_hover_text(label);
        }
        if busy {
            if res.clicked() {
                self.engine.stop();
            }
            return;
        }
        Popup::menu(&res).width(176.).show(|ui| {
            ui.set_min_width(157.);
            ui.spacing_mut().interact_size.y = s.height();
            for (linked, name, hint) in [
                (false, "独立采集", "仅记录主串口数据"),
                (true, "联动实验", "同步执行配气脚本与阵列采集"),
            ] {
                if linked && !self.schema.array() {
                    continue;
                }
                if ui.button(s.text(name, 13.)).on_hover_text(hint).clicked() {
                    self.launch(linked);
                    ui.close();
                }
            }
        });
    }

    fn run_status(&mut self, ui: &mut Ui, rect: Rect, compact: bool) {
        let s = self.skin;
        let (state, color) = if self.live.pending {
            ("正在检查", s.warn)
        } else if self.live.stopping {
            ("收尾与保存", s.warn)
        } else if self.live.linked() {
            ("联动运行", s.ok)
        } else {
            ("采集中", s.ok)
        };
        let name = if self.live.pending {
            self.form.name.as_str()
        } else {
            self.live.name()
        };
        let time = self
            .live
            .origin
            .map(|_| hms(self.live.elapsed()))
            .unwrap_or_default();
        let summary = format!("{state}  {time}\n{name}");
        let resp = ui.interact(rect, ui.id().with("run-status"), Sense::click());
        resp.widget_info(|| {
            WidgetInfo::labeled(WidgetType::Button, true, format!("返回实时实验，{summary}"))
        });
        let p = ui.painter().with_clip_rect(rect);
        if compact {
            if let Some((hours, rest)) = time.split_once(':') {
                p.text(
                    rect.center() - vec2(0., 8.),
                    Align2::CENTER_CENTER,
                    format!("{hours} 时"),
                    FontId::proportional(12.),
                    color,
                );
                p.text(
                    rect.center() + vec2(0., 8.),
                    Align2::CENTER_CENTER,
                    rest,
                    FontId::monospace(12.),
                    s.ink,
                );
            } else {
                p.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    if self.live.stopping {
                        "收尾"
                    } else {
                        "检查"
                    },
                    FontId::proportional(12.),
                    color,
                );
            }
        } else {
            let l = rect.left() + 10.;
            p.circle_filled(pos2(l + 3., rect.top() + 12.), 3.3, color);
            p.text(
                pos2(l + 15., rect.top() + 12.),
                Align2::LEFT_CENTER,
                state,
                FontId::proportional(s.size(12.)),
                color,
            );
            p.text(
                rect.right_top() + vec2(-9., 12.),
                Align2::RIGHT_CENTER,
                &time,
                FontId::monospace(s.size(13.)),
                s.ink,
            );
            let text = WidgetText::from(s.sub(name)).into_galley(
                ui,
                Some(TextWrapMode::Truncate),
                rect.width() - 20.,
                TextStyle::Small,
            );
            p.galley(
                pos2(l, rect.bottom() - 10. - text.size().y * 0.5),
                text,
                s.muted,
            );
        }
        focus(ui, &resp, s);
        if resp
            .on_hover_text(format!("{summary}\n返回实时实验"))
            .on_hover_cursor(CursorIcon::PointingHand)
            .clicked()
        {
            self.go(Page::Overview)
        }
    }

    // Reserve room above Settings before deciding how many recent runs fit.
    fn port_status(&self, ui: &Ui, bottom: f32, compact: bool) -> f32 {
        let s = self.skin;
        let r = ui.max_rect();
        let rows = if self.schema.array() { 2 } else { 1 };
        let h = if compact { 22. } else { 25. };
        let top = bottom - rows as f32 * h - 6.;
        let start = top - if compact && self.sim { 22. } else { 0. };
        let pad = if compact { 8. } else { 15. };
        ui.painter().line_segment(
            [
                pos2(r.left() + pad, start - 6.),
                pos2(r.right() - pad, start - 6.),
            ],
            stroke(1., s.grid),
        );
        if compact && self.sim {
            ui.painter().text(
                pos2(r.center().x, start + 11.),
                Align2::CENTER_CENTER,
                "模拟",
                FontId::proportional(12.),
                s.warn,
            );
        }
        for i in 0..rows {
            let (title, short) = if i == 1 {
                ("流量计", "流")
            } else if self.schema.array() {
                ("阵列板", "板")
            } else {
                ("设备", "仪")
            };
            let row = Rect::from_min_size(
                pos2(r.left() + pad, top + i as f32 * h),
                vec2(r.width() - 2. * pad, h),
            );
            let (label, color) = if let Some(port) = &self.open[i] {
                (
                    format!("{title}  {}", port.name.trim_start_matches("/dev/cu.")),
                    s.ok,
                )
            } else if self.connecting[i] {
                (format!("{title}连接中"), s.warn)
            } else {
                (format!("{title}未连接"), s.muted)
            };
            let resp = ui.interact(row, ui.id().with(("port-status", i)), Sense::hover());
            resp.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, &label));
            let text = if compact { short } else { label.as_str() };
            let galley = WidgetText::from(s.sub(text).color(color)).into_galley(
                ui,
                Some(TextWrapMode::Truncate),
                row.width() - 19.,
                TextStyle::Small,
            );
            ui.painter()
                .circle_filled(row.left_center() + vec2(7., 0.), 3.3, color);
            ui.painter().galley(
                row.left_center() + vec2(18., -galley.size().y * 0.5),
                galley,
                color,
            );
            resp.on_hover_text(label);
        }
        start - 6.
    }

    fn statusbar(&mut self, ui: &mut Ui) {
        let s = self.skin;
        ui.horizontal_centered(|ui| {
            if self.live.example {
                s.dot(ui, s.warn, "离线示例 · 未开始实验");
                ui.label(s.sub("示例曲线仅供预览，开始采集后替换"));
            } else {
                let saved = self.live.committed();
                for (name, n) in [
                    ("已写盘", saved),
                    ("待写入", self.live.rows().saturating_sub(saved)),
                    ("缺测", self.live.gaps),
                ] {
                    ui.label(s.sub(format!("{name}  {n} 行")));
                    ui.add_space(9.);
                }
                if self.live.missing.iter().any(|v| *v > 0) {
                    for (i, count) in self
                        .live
                        .missing
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| **v > 0)
                    {
                        ui.label(
                            s.sub(format!(
                                "{}连续缺测 {count}/5 秒",
                                if i == 0 { "传感器" } else { "加热" }
                            ))
                            .color(s.warn),
                        );
                    }
                } else if self.live.busy() || self.heater.preview {
                    ui.label(s.sub(if self.heater.preview {
                        "预览中 · 1 Hz"
                    } else {
                        "1 Hz"
                    }));
                } else if self.live.meta.is_some() {
                    let name = self.live.name();
                    let max_w = (ui.available_width() - 310.).clamp(0., 220.);
                    if max_w > 60. {
                        ui.add_sized([max_w, s.height()], Label::new(s.sub(name)).truncate())
                            .on_hover_text(name);
                    }
                }
            }
            // Temporary notices share only the free space between telemetry and the event log.
            let reserve = if self.live.meta.is_some() && !self.live.busy() {
                249.
            } else {
                151.
            };
            let room = ui.available_width() - reserve;
            if Instant::now() < self.expires && !self.message.is_empty() && room > 40. {
                let line = self.message.lines().next().unwrap_or_default();
                let text = s.sub(line).color(if self.error { s.bad } else { s.ok });
                ui.add_sized([room, s.height()], Label::new(text).truncate())
                    .on_hover_text(&self.message);
            }
            right(ui, |ui| {
                if ui
                    .add(
                        Button::new(s.sub(format!("事件记录  {}", self.live.events.len())))
                            .frame(false),
                    )
                    .clicked()
                {
                    self.dialog = Some(Dialog::Events)
                }
                if !self.live.dir.as_os_str().is_empty()
                    && tool(ui, s, Icon::Open, "打开本次实验目录").clicked()
                {
                    self.open_folder(&self.live.dir.clone())
                }
                if self.live.meta.is_some()
                    && !self.live.busy()
                    && s.compact_button(ui, "实验结果").clicked()
                {
                    self.dialog = Some(Dialog::Results)
                }
            });
        });
    }

    fn progress(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let Some(plan) = self.live.plan() else { return };
        let sec = self.live.elapsed();
        let (step, post) = plan.current(sec);
        let index = plan.index(sec);
        let total = plan.total();
        let current = if post {
            "额外采集".to_string()
        } else {
            format!(
                "第 {} / {} 步    {}",
                index + 1,
                plan.steps.len(),
                step.label
            )
        };
        let progress = if post {
            sec.saturating_sub(plan.finish().end())
        } else {
            sec.saturating_sub(step.start)
        };
        let duration = if post { plan.extra } else { step.duration };
        let next = plan.steps.get(index + 1).map_or(
            if plan.extra > 0 && !post {
                "额外采集"
            } else {
                "完成"
            },
            |s| s.label.as_str(),
        );
        let end = chrono::NaiveDateTime::parse_from_str(self.live.start(), archive::DATE)
            .ok()
            .and_then(|dt| dt.checked_add_signed(chrono::TimeDelta::seconds(total as i64)))
            .map(|d| d.format("%m/%d %H:%M:%S").to_string())
            .unwrap_or_else(|| "—".into());
        let rect = ui.max_rect();
        ui.painter()
            .rect(rect, 8, s.paper, stroke(1., s.grid), StrokeKind::Inside);
        let full = self.progress_open && !s.small;
        let text = |x: f32, y: f32, name: &str, c| {
            ui.painter().text(
                rect.min + vec2(x, y),
                Align2::LEFT_CENTER,
                name,
                FontId::proportional(s.size(12.)),
                c,
            );
        };
        let bar = |x: f32, y: f32, w: f32, v: f32| {
            let tr = Rect::from_min_size(rect.min + vec2(x, y), vec2(w, 5.));
            ui.painter().rect_filled(tr, 3, s.grid);
            ui.painter().rect_filled(
                Rect::from_min_size(tr.min, vec2(w * v.clamp(0., 1.), 5.)),
                3,
                s.primary,
            );
        };
        let panel_w = rect.width();
        let unit = panel_w * 0.48;
        let time = if full { 20. } else { 17. };
        let label = |y: f32, max_w: f32, title: &str, color| {
            let galley = WidgetText::from(s.sub(title).color(color)).into_galley(
                ui,
                Some(TextWrapMode::Truncate),
                max_w,
                TextStyle::Small,
            );
            ui.painter().galley(
                rect.min + vec2(32., y - galley.size().y * 0.5),
                galley,
                color,
            );
        };
        icon(
            ui.painter(),
            rect.min + vec2(16., time),
            Icon::Menu,
            15.,
            s.muted,
        );
        label(time, unit - 176., &current, s.ink);
        text(
            unit - 132.,
            time,
            &format!("{} / {}", hms(progress), hms(duration)),
            s.muted,
        );
        if full {
            bar(
                32.,
                34.,
                unit - 54.,
                progress as f32 / duration.max(1) as f32,
            );
            label(56., unit - 54., &format!("下一步    {next}"), s.muted);
            text(
                unit + 17.,
                time,
                &format!(
                    "整体进度    {:.1}%",
                    100. * sec as f64 / total.max(1) as f64
                ),
                s.ink,
            );
            text(
                panel_w - 158.,
                time,
                &format!("{} / {}", hms(sec), hms(total)),
                s.muted,
            );
            bar(
                unit + 17.,
                34.,
                panel_w - unit - 37.,
                sec as f32 / total.max(1) as f32,
            );
            text(
                unit + 17.,
                56.,
                &format!(
                    "剩余  {}       预计结束  {end}",
                    hms(total.saturating_sub(sec))
                ),
                s.muted,
            );
        } else {
            bar(
                unit + 16.,
                14.,
                panel_w - unit - 175.,
                sec as f32 / total.max(1) as f32,
            );
            text(
                panel_w - 132.,
                time,
                &format!("剩余  {}", hms(total.saturating_sub(sec))),
                s.muted,
            );
        }
        let response = ui.interact(
            rect,
            ui.id().with("progress"),
            if s.small {
                Sense::hover()
            } else {
                Sense::click()
            },
        );
        let mut tip = format!(
            "{current}\n下一步    {next}\n剩余  {}    预计结束  {end}",
            hms(total.saturating_sub(sec))
        );
        if !s.small {
            tip.push_str("\n点击展开或折叠进度");
        }
        response.widget_info(|| {
            WidgetInfo::labeled(
                if s.small {
                    WidgetType::Label
                } else {
                    WidgetType::Button
                },
                true,
                &tip,
            )
        });
        focus(ui, &response, s);
        if response.on_hover_text(tip).clicked() {
            self.progress_open = !self.progress_open
        }
    }
}
