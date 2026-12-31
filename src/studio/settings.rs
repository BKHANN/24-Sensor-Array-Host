use super::*;
pub(super) fn load_profile(path: &Path, demo: bool) -> Result<devices::Device, String> {
    if path == Path::new("builtin:binary-demo") {
        if !demo {
            return Err("二进制演示设备只能在模拟模式使用".into());
        }
        return Ok(devices::binary_demo());
    }
    if path == Path::new("builtin:temperature8") {
        return devices::load_csv_device(include_str!("../../profiles/temperature8.json"));
    }
    let json = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
    devices::load_csv_device(json.trim_start_matches('\u{feff}'))
}

pub(super) struct OrganizationLogo {
    pub(super) texture: TextureHandle,
    aspect: f32,
}

impl OrganizationLogo {
    fn load(ctx: &Context, bytes: &[u8]) -> Self {
        // Filter premultiplied pixels so the transparent white margins
        // do not lighten the fine blue lettering when downsampled.
        let mut source = image::load_from_memory_with_format(bytes, image::ImageFormat::Png)
            .expect("local organization logo")
            .into_rgba8();
        let aspect = source.width() as f32 / source.height() as f32;
        for pixel in source.pixels_mut() {
            let [r, g, b, a] = pixel.0;
            pixel.0 = Color32::from_rgba_unmultiplied(r, g, b, a).to_array();
        }
        let pixels = image::DynamicImage::ImageRgba8(source)
            .thumbnail(448, 112)
            .into_rgba8();
        let size = [pixels.width() as usize, pixels.height() as usize];
        let texture = ctx.load_texture(
            "organization",
            ColorImage::from_rgba_premultiplied(size, pixels.as_raw()),
            TextureOptions::LINEAR,
        );
        Self { texture, aspect }
    }
}

impl Studio {
    fn version_card(&mut self, ui: &mut Ui) {
        let s = self.skin;
        ui.horizontal(|ui| {
            if let Some(bytes) = crate::theme::MARK {
                let logo = self
                    .settings_logo
                    .get_or_insert_with(|| OrganizationLogo::load(ui.ctx(), bytes));
                let height = if s.small { 48. } else { 56. };
                let size = vec2(height * logo.aspect, height);
                Frame::new()
                    .inner_margin(Margin::symmetric(10, 6))
                    .fill(if s.dark {
                        Color32::from_gray(247)
                    } else {
                        Color32::TRANSPARENT
                    })
                    .corner_radius(6)
                    .show(ui, |ui| {
                        ui.add(Image::new((logo.texture.id(), size)).alt_text("机构标志"));
                    });
                ui.separator();
                ui.add_space(6.);
            }
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(s.text("Serial24", 14.).strong());
                    ui.label(s.sub(env!("CARGO_PKG_VERSION")));
                    right(ui, |ui| {
                        if s.button(ui, "打开配置目录", true).clicked() {
                            self.open_folder(&self.home.clone())
                        }
                    });
                });
                ui.label(s.sub(
                    "启动只枚举端口。加热目标、功率上限、手动流量目标和流量上限均不跨重启恢复。",
                ));
            });
        });
    }

    pub(super) fn settings(&mut self, ui: &mut Ui) {
        let s = self.skin;
        ui.horizontal(|ui| {
            for (i, label) in ["通用", "数据保存", "曲线显示"].iter().enumerate() {
                ui.selectable_value(&mut self.settings_tab, i, s.text(*label, 13.));
            }
        });
        ui.add_space(5.);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            ui.set_max_width(965.);
            let pad = if s.small { 12 } else { 20 };
            match self.settings_tab {
                0 => {
                    s.panel(pad).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(s.text("外观", 15.).strong());
                        ui.add_space(8.);
                        ui.horizontal(|ui| {
                            ui.add_sized([82., 32.], Label::new(s.text("明暗模式", 13.)));
                            for (idx, t) in ["浅色", "深色", "跟随系统"].iter().enumerate() {
                                ui.selectable_value(&mut self.config.appearance, idx, *t);
                            }
                        });
                        ui.horizontal(|ui| {
                            ui.add_sized([82., 32.], Label::new(s.text("界面字号", 13.)));
                            for (idx, t) in ["紧凑", "标准", "较大"].iter().enumerate() {
                                ui.selectable_value(&mut self.config.scale, idx as i8 - 1, *t);
                            }
                            ui.label(s.sub(format!("控件 {}  ·  正文 {}", 13 + self.config.scale, 14 + self.config.scale)));
                        });
                        ui.add_space(6.);
                        ui.separator();
                        ui.add_space(6.);
                        ui.label(s.text("配色方案", 14.).strong());
                        ui.label(s.sub("实时图表随界面切换，自定义曲线颜色单独保留。"));
                        ui.add_space(5.);
                        let w = (ui.available_width() - 2. * ui.spacing().item_spacing.x) / 3. - 1.;
                        for row in 0..2 {
                            ui.horizontal(|ui| {
                                for (i, &palette_name) in NAMES.iter().enumerate().skip(row * 3).take(3) {
                                    let cs = Skin::new(i, s.dark, 0, false);
                                    let (r, resp) = ui.allocate_exact_size(vec2(w, if s.small { 69. } else { 85. }), Sense::click());
                                    if resp.clicked() {
                                        self.config.palette = i
                                    }
                                    let selected = i == self.config.palette;
                                    let edge = if selected {
                                        s.primary
                                    } else if resp.hovered() {
                                        s.edge
                                    } else {
                                        s.grid
                                    };
                                    ui.painter().rect(r, 8, cs.back, stroke(if selected { 1.7 } else { 1. }, edge), StrokeKind::Inside);
                                    let top = r.min + vec2(14., 18.);
                                    ui.painter().text(top, Align2::LEFT_CENTER, palette_name, FontId::proportional(s.size(13.)), cs.ink);
                                    if selected {
                                        icon(ui.painter(), r.right_top() + vec2(-19., 18.), Icon::Check, 16., cs.primary)
                                    }
                                    for (n, c) in [cs.primary, cs.color(0, None), cs.color(1, None), cs.color(2, None), cs.color(3, None)]
                                        .into_iter()
                                        .enumerate()
                                    {
                                        ui.painter().circle_filled(r.left_bottom() + vec2(22. + 26. * n as f32, -21.), 8.5, c);
                                    }
                                    resp.widget_info(|| WidgetInfo::selected(WidgetType::RadioButton, true, selected, palette_name));
                                    focus(ui, &resp, s);
                                }
                            });
                        }
                    });
                    ui.add_space(5.);
                    s.panel(pad).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        self.version_card(ui);
                    });
                }
                1 => {
                    s.panel(pad).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(s.text("实验保存目录", 15.).strong());
                        ui.label(s.sub("更改目录只影响下次实验。恢复文件保留在原实验目录中。"));
                        ui.horizontal(|ui| {
                            if s.button(ui, "选择目录", !self.picker).clicked() {
                                self.pick(Picker::Root)
                            }
                            if s.button(ui, "打开", self.config.root.is_dir()).clicked() {
                                self.open_folder(&self.config.root.clone())
                            }
                            ui.add(Label::new(s.text(self.config.root.display().to_string(), 13.)).wrap());
                        });
                        ui.add_space(9.);
                        ui.separator();
                        ui.add_space(8.);
                        ui.label(s.text("自动保存间隔", 14.).strong());
                        ui.horizontal(|ui| {
                            let prev = self.config.interval;
                            ui.selectable_value(&mut self.config.interval, 60, "1 分钟");
                            ui.selectable_value(&mut self.config.interval, 300, "5 分钟");
                            if self.config.interval != prev && !self.send(Action::SaveEvery(self.config.interval)) {
                                self.config.interval = prev;
                            }
                            ui.label(s.sub("立即生效，停止时补写。采集频率保持 1 Hz。"));
                        });
                        ui.add_space(12.);
                        ui.label(s.text("文件预览", 14.).strong());
                        ui.monospace(format!("{}_Array_01", chrono::Local::now().format("%Y-%m-%d_%H-%M-%S")));
                        let mut files: Vec<_> = self
                            .schema
                            .groups
                            .iter()
                            .map(|group| {
                                let label = match (self.schema.array(), group.query.as_str()) {
                                    (true, "data") => "采集数据与温湿度".into(),
                                    (true, "status") => "电压、电流、功率与 ADC 原码".into(),
                                    _ => format!("{} · {} 项", group.fields[0].group, group.fields.len()),
                                };
                                (group.file.as_str(), label)
                            })
                            .collect();
                        if self.schema.array() {
                            files.push(("mfc.csv", "配气步骤、目标、实测流量、入口压力、阀门开度与气路温度".to_owned()));
                        }
                        files.push((archive::META, "设备定义、脚本、事件与保存结果".to_owned()));
                        for (file, detail) in files {
                            ui.horizontal(|ui| {
                                ui.add_sized([161., 22.], Label::new(s.text(file, 13.).monospace()));
                                ui.label(s.sub(detail));
                            });
                        }
                    });
                }
                _ => {
                    s.panel(pad).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(s.text("曲线与通道", 15.).strong());
                            ui.label(s.sub(&self.schema.id));
                            right(ui, |ui| {
                                if s.button(ui, "恢复默认颜色", true).clicked() {
                                    self.charts.curves.colors.clear();
                                }
                                if s.button(ui, "全隐", true).clicked() {
                                    self.charts.curves.on.clear()
                                }
                                if s.button(ui, "全显", true).clicked() {
                                    for f in &self.schema.groups[self.charts.group].fields {
                                        self.charts.curves.select(&f.key, true)
                                    }
                                }
                            });
                        });
                        ui.checkbox(&mut self.config.hover_readings, "鼠标悬停读数")
                            .on_hover_text("在实时曲线、加热趋势和历史回放中随指针显示读数。关闭后仍可单击选时。");
                        ui.label(s.sub("点击色块可自定义颜色。隐藏曲线不会减少采集或保存的字段。"));
                        ui.add_space(5.);
                        if !self.schema.array() && self.schema.groups.len() > 1 {
                            ui.horizontal(|ui| {
                                for (idx, g) in self.schema.groups.iter().enumerate() {
                                    if ui.selectable_label(self.charts.group == idx, &g.fields[0].group).clicked() {
                                        self.charts.switch_group(idx);
                                    }
                                }
                            });
                        }
                        let all = plot::pens(&self.schema, self.charts.group, &self.charts.curves, s);
                        let cols = if ui.available_width() < 820. { 3 } else { 4 };
                        for chunk in all.chunks(cols) {
                            ui.horizontal(|ui| {
                                for pen in chunk {
                                    ui.push_id(&pen.key, |ui| {
                                        let mut rgb = self.charts.curves.colors.get(&pen.key).copied().unwrap_or_else(|| [pen.color.r(),pen.color.g(),pen.color.b()]);
                                        if ui.color_edit_button_srgb(&mut rgb).changed() {
                                            self.charts.curves.colors.insert(pen.key.clone(), rgb);
                                        }
                                        let adjusted = s.curve_color(rgb);
                                        let (r, resp) = ui.allocate_exact_size(vec2(10.,16.), Sense::hover());
                                        if adjusted != Color32::from_rgb(rgb[0],rgb[1],rgb[2]) {
                                            ui.painter().circle_filled(r.center(),4.,adjusted);
                                            resp.on_hover_text("原色与绘图区对比度偏低，显示时已调整。原色仍保留。");
                                        }
                                        let mut on = self.charts.curves.on.contains(&pen.key);
                                        if cell(ui, 138., 32., Align::Min,
                                            Checkbox::new(&mut on, s.text(format!("{}  {}", pen.key, pen.unit), 13.)))
                                            .changed()
                                        {
                                            self.charts.curves.select(&pen.key, on)
                                        }
                                    });
                                }
                            });
                        }
                    });
                }
            }
        });
    }

    pub(super) fn connections(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let idle = !self.live.busy()
            && !self.testing
            && !self.gas.busy
            && !self.gas.probing
            && !self.heater.waiting;
        ui.horizontal(|ui| {
            ui.label(s.text("串口与设备", 15.).strong());
            ui.label(s.sub(&self.schema.id));
            right(ui, |ui| {
                if s.button(ui, "刷新端口", idle).clicked() {
                    self.send(Action::Refresh);
                }
                if s.button(
                    ui,
                    "设备型号",
                    idle && self.open.iter().all(Option::is_none),
                )
                .clicked()
                {
                    self.profile_choice = self.config.device.clone();
                    self.dialog = Some(Dialog::Profile);
                }
            });
        });
        ui.add_space(6.);
        ScrollArea::vertical().auto_shrink([false, false]).show(ui, |ui| {
            for role in [Role::Board, Role::Gas] {
                if role == Role::Gas && !self.schema.array() {
                    continue;
                }
                let i = role.index();
                let open = self.open[i].is_some();
                let allowed = idle && !self.connecting[i];
                let title = if !self.schema.array() { "采集设备" } else { role.label() };
                ui.push_id(i, |ui| {
                    s.panel(if s.small { 10 } else { 18 }).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (slot, _) = ui.allocate_exact_size(vec2(20.,18.),Sense::hover());
                            icon(ui.painter(), slot.center(), if i == 0 { Icon::Wave } else { Icon::Gas }, 18., s.ink);
                            ui.label(s.text(title, 15.).strong());
                            ui.label(s.sub(if i == 0 {
                                if self.schema.array() { "传感器与加热" } else { "只读采集" }
                            } else {
                                "多地址 MFC"
                            }));
                            right(ui, |ui| {
                                s.dot(
                                    ui,
                                    if open { s.ok } else { s.muted },
                                    if open {
                                        "端口已打开"
                                    } else if self.connecting[i] {
                                        "正在连接"
                                    } else {
                                        "未连接"
                                    },
                                )
                            });
                        });
                        ui.add_space(5.);
                        let port = self.config.ports[i].clone();
                        let available = self.ports.contains(&port.name);
                        let occupied = self.open[1 - i].as_ref().map(|p| p.name.clone());
                        let other = occupied.as_deref();
                        let conflict = other.is_some_and(|p| p.eq_ignore_ascii_case(&port.name));
                        ui.horizontal(|ui| {
                            ui.label(s.text("串口", 13.));
                            ui.add_enabled_ui(allowed && !open, |ui| {
                                ComboBox::from_id_salt("port")
                                    .width(if s.small { 232. } else { 300. })
                                    .selected_text(if port.name.is_empty() { "选择端口" } else { &port.name })
                                    .show_ui(ui, |ui| {
                                        for p in &self.ports {
                                            let used = other.is_some_and(|v| v.eq_ignore_ascii_case(p));
                                            ui.add_enabled_ui(!used, |ui| {
                                                let text = if used { format!("{p} · 已占用") } else { p.clone() };
                                                ui.selectable_value(&mut self.config.ports[i].name, p.clone(), text);
                                            });
                                        }
                                        if self.ports.is_empty() {
                                            ui.label("未发现可用端口");
                                        }
                                    });
                                ui.add_space(6.);
                                ui.label(s.text("波特率", 13.));
                                ComboBox::from_id_salt("baud").width(112.).selected_text(port.baud.to_string()).show_ui(ui, |ui| {
                                    for b in [1200, 2400, 4800, 9600, 19200, 38400, 57600, 115200, 230400, 460800, 921600, 1_000_000] {
                                        ui.selectable_value(&mut self.config.ports[i].baud, b, b.to_string());
                                    }
                                });
                            });
                            ui.label(s.sub("8N1"));
                            right(ui, |ui| {
                                if open {
                                    if s.button(ui, "关闭串口", allowed).clicked() {
                                        self.send(Action::Disconnect(role));
                                    }
                                } else if s.primary(ui, "打开串口", allowed && available && !conflict).clicked() {
                                    self.connecting[i] = self.send(Action::Connect(role, port.clone()))
                                }
                            });
                        });
                        if !port.name.is_empty() && (!available || conflict) && !open {
                            ui.label(
                                s.sub(if conflict {
                                    "该端口正由另一设备使用"
                                } else {
                                    "上次选择的端口不可用，已保留原选择"
                                })
                                .color(s.warn),
                            );
                        }
                        ui.add_space(4.);
                        ui.separator();
                        if i == 0 {
                            ui.horizontal(|ui| {
                                if self.live.busy() {
                                    for (i, group) in self.schema.groups.iter().enumerate() {
                                        let text = if self.live.rows() == 0 {
                                            "等待采样"
                                        } else if self.live.data[i].get(0, self.live.rows() - 1).is_some() {
                                            "有效"
                                        } else {
                                            "缺测"
                                        };
                                        ui.label(s.text(format!("{} · {text}", group.query), 13.));
                                    }
                                } else if self.test.is_empty() {
                                    ui.label(s.sub("只读测试不会写入设备或创建实验记录"));
                                } else {
                                    for line in &self.test {
                                        ui.add(Label::new(s.text(line, 13.).color(if line.contains("有效") { s.ok } else { s.warn })).truncate())
                                            .on_hover_text(line);
                                    }
                                    ui.label(s.sub(&self.test_time));
                                }
                                right(ui, |ui| {
                                    if s.button(ui, if self.testing { "正在测试" } else { "只读测试" }, allowed && open).clicked() {
                                        self.testing = self.send(Action::ReadOnly);
                                    }
                                });
                            });
                        } else {
                            ui.horizontal(|ui| {
                                let count = self.gas.rows.iter().filter(|r| r.delivery.as_ref().is_some_and(|d| d.status == Receipt::Confirmed)).count();
                                let measured = self.gas.rows.iter().filter(|r| r.has_reading()).count();
                                ui.label(s.sub(format!("已配置 {} 台    ·    {count} 台已应答    ·    {measured} 台有实测", self.config.meters.len())));
                                right(ui, |ui| {
                                    if s.button(ui, "管理流量计", true).clicked() {
                                        self.go(Page::Flow)
                                    }
                                });
                            });
                            ui.horizontal_wrapped(|ui| {
                                for m in &self.config.meters {
                                    s.pill(ui, &format!("MFC{}   地址 {}", m.id, m.address), s.muted);
                                }
                            });
                        }
                    });
                });
                ui.add_space(6.);
            }
        });
    }

    pub(super) fn profile_dialog(&mut self, ui: &mut Ui) {
        let s = self.skin;
        ui.label("切换设备会更换当前工作区，已归档的实验仍可回放。");
        ui.radio_value(&mut self.profile_choice, None, "Array24 · 24 路阵列");
        ui.radio_value(
            &mut self.profile_choice,
            Some("builtin:temperature8".into()),
            "温度计 · 8 路 CSV 示例",
        );
        if self.sim {
            ui.radio_value(
                &mut self.profile_choice,
                Some("builtin:binary-demo".into()),
                "二进制示例 · 探头与诊断",
            );
        }
        if s.button(ui, "加载 JSON 设备定义", !self.picker).clicked() {
            self.pick(Picker::Profile)
        }
        if let Some(p) = &self.profile_choice {
            ui.label(s.sub(p.display().to_string()));
        }
        let result = self
            .profile_choice
            .as_deref()
            .map(|path| load_profile(path, self.sim))
            .unwrap_or_else(|| Ok(devices::array24()));
        if let Err(e) = &result {
            ui.colored_label(s.bad, e);
        }
        ui.horizontal(|ui| {
            if s.button(ui, "取消", true).clicked() {
                self.dialog = None
            }
            if s.primary(
                ui,
                "切换设备",
                result.is_ok() && !self.live.busy() && self.open.iter().all(Option::is_none),
            )
            .clicked()
            {
                let device = Arc::new(result.unwrap());
                self.engine.shutdown();
                self.schema = Schema::from_device(&device);
                self.live = Live::new(&self.schema);
                self.charts = Charts::new(&self.schema, &self.config);
                self.config.device = self.profile_choice.clone();
                self.heater = Default::default();
                self.form = Default::default();
                self.gas = flow::Panel::new(&self.config);
                self.engine = Self::engine(&self.ctx, device.clone(), self.sim);
                self.send(Action::Refresh);
                self.test.clear();
                if self.sim {
                    self.show_example(&device)
                }
                self.dialog = None
            }
        });
    }
}
