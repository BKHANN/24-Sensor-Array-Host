use super::*;
use plot::{Drawing, Graph, Mark, Span, View};
use std::fmt::Write as _;
pub(super) struct Form {
    history: bool,
    name: String,
    range: usize,
    custom: [u64; 2],
    all: bool,
    graphs: usize,
    svg: bool,
    pub path: String,
    width: u32,
    height: u32,
    marks: bool,
    linked: bool,
    dual: bool,
    busy: bool,
    problem: String,
    overwrite: Option<String>,
    view: View,
}
impl Form {
    pub fn filename(&self) -> String {
        format!(
            "{}-曲线.{}",
            self.name,
            if self.svg { "svg" } else { "png" }
        )
    }
}
struct Job {
    dir: PathBuf,
    path: PathBuf,
    schema: Schema,
    start: String,
    name: String,
    view: View,
    curves: Curves,
    skin: Skin,
    data: Traces,
    group: usize,
    plan: Option<Arc<experiment::script::Plan>>,
    all: bool,
    graphs: usize,
    marks: bool,
    svg: bool,
    width: u32,
    height: u32,
}

impl Studio {
    pub(super) fn open_export(&mut self, history: bool) {
        if self.export.as_ref().is_some_and(|f| f.busy) {
            self.flash("上一张图片正在导出，请稍候");
            return;
        }
        let (c, schema, series, name, linked, root) = if history {
            let Some(detail) = self.library.detail.as_ref() else {
                return;
            };
            let m = &detail.replay.entry.info;
            (
                &detail.charts,
                &m.schema,
                &detail.replay.series,
                m.name.clone(),
                m.plan.is_some(),
                detail.replay.entry.dir.clone(),
            )
        } else {
            (
                &self.charts,
                &self.schema,
                &self.live.data,
                self.live.name().to_string(),
                self.live.plan().is_some(),
                if self.live.dir.as_os_str().is_empty() {
                    self.home.clone()
                } else {
                    self.live.dir.clone()
                },
            )
        };
        let data = &series[c.group];
        let mut view = c.view.clone();
        view.x = Some(view.x.unwrap_or_else(|| Span::auto(data)));
        view.hover = None;
        view.select = None;
        view.focus = None;
        let mut form = Form {
            history,
            name,
            range: 0,
            custom: [0, data.end().saturating_sub(1)],
            all: false,
            graphs: if schema.array() && c.climate { 2 } else { 0 },
            svg: false,
            path: String::new(),
            width: 2400,
            height: if schema.array() && c.climate {
                1440
            } else {
                1050
            },
            marks: c.marks,
            linked,
            dual: schema.array(),
            busy: false,
            problem: String::new(),
            overwrite: None,
            view,
        };
        form.path = root.join(form.filename()).to_string_lossy().into_owned();
        self.export = Some(form);
        self.dialog = Some(Dialog::Export)
    }
    fn export_job(&self, f: &Form) -> Result<Job, String> {
        let (charts, schema, series, dir, plan, start) = if f.history {
            let d = self.library.detail.as_ref().ok_or("历史实验不可用")?;
            let m = &d.replay.entry.info;
            (
                &d.charts,
                &m.schema,
                &d.replay.series,
                &d.replay.entry.dir,
                m.plan.clone(),
                m.started.clone(),
            )
        } else {
            (
                &self.charts,
                &self.schema,
                &self.live.data,
                &self.live.dir,
                self.live.meta.as_ref().and_then(|m| m.plan.clone()),
                self.live.start().to_string(),
            )
        };
        let group = charts.group;
        let data = series[group].clone();
        let mut view = f.view.clone();
        if f.range != 0 {
            view.y = [None; 6];
            view.x = Some(if f.range == 1 {
                Span(0., data.end().saturating_sub(1).max(1) as f64)
            } else {
                if f.custom[0] > f.custom[1] || f.custom[1] >= data.end() {
                    return Err("自定义范围须位于已完成的采样秒内".into());
                }
                Span(f.custom[0] as f64, f.custom[1].max(f.custom[0] + 1) as f64)
            });
        }
        let skin = Skin::new(self.config.palette, false, 0, false);
        let [a, b] = plot::split(schema, group, &charts.curves, skin, f.all);
        if (f.graphs == 1 || a.is_empty()) && (f.graphs == 0 || b.is_empty()) {
            return Err("请选择要导出的通道，或选择「全部通道」".into());
        }
        if data.is_empty() {
            return Err("还没有已完成的采样周期".into());
        }
        let path = PathBuf::from(f.path.trim());
        let ext = if f.svg { "svg" } else { "png" };
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(ext))
        {
            return Err(format!("请选择 .{ext} 文件路径"));
        }
        if !path.is_absolute() {
            return Err("请选择绝对保存位置".into());
        }
        if !(640..=8192).contains(&f.width)
            || !(400..=8192).contains(&f.height)
            || f.width as u64 * f.height as u64 > 33_554_432
        {
            return Err("宽度 640–8192，高度 400–8192，画布最多 3355 万像素".into());
        }
        Ok(Job {
            dir: dir.clone(),
            path,
            schema: schema.clone(),
            start,
            name: f.name.clone(),
            view,
            curves: charts.curves.clone(),
            skin,
            data,
            group,
            plan,
            all: f.all,
            graphs: f.graphs,
            marks: f.marks,
            svg: f.svg,
            width: f.width,
            height: f.height,
        })
    }
    pub(super) fn export_dialog(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let Some(mut f) = self.export.take() else {
            self.dialog = None;
            return;
        };
        ui.horizontal(|ui| {
            ui.label(s.text(&f.name, 14.).strong());
            ui.label(s.sub(if f.history {
                "历史回放"
            } else {
                "当前实验"
            }));
        });
        let mut pick = false;
        let source = if f.history {
            self.library
                .detail
                .as_ref()
                .map(|d| (&d.replay.entry.info.schema, &d.charts, &d.replay.series))
        } else {
            Some((&self.schema, &self.charts, &self.live.data))
        };
        let Some((schema, charts, traces)) = source else {
            self.dialog = None;
            self.fail("历史实验已关闭");
            return;
        };
        let end = traces[charts.group].end().checked_sub(1);
        ui.add_enabled_ui(!f.busy, |ui| {
            ui.vertical(|ui| {
                ui.horizontal(|ui| {
                    ui.label(s.sub("文件格式"));
                    let old = f.svg;
                    ui.selectable_value(&mut f.svg, false, "PNG 位图");
                    ui.selectable_value(&mut f.svg, true, "SVG 矢量图");
                    if old != f.svg {
                        f.path = PathBuf::from(&f.path)
                            .with_extension(if f.svg { "svg" } else { "png" })
                            .to_string_lossy()
                            .into_owned()
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(s.sub("时间范围"));
                    for (i, t) in ["当前视窗", "完整实验", "自定义"].iter().enumerate() {
                        ui.selectable_value(&mut f.range, i, *t);
                    }
                    if f.range == 0
                        && let Some(x) = f.view.x
                    {
                        ui.label(s.sub(format!("{}–{} s", x.0.floor(), x.1.ceil())));
                    }
                });
                if f.range == 2 {
                    ui.horizontal(|ui| {
                        ui.add(DragValue::new(&mut f.custom[0]).suffix(" s"));
                        ui.label("至");
                        ui.add(DragValue::new(&mut f.custom[1]).suffix(" s"));
                    });
                } else if f.range == 1 && !f.history {
                    ui.label(s.sub("包含点击导出时所有已完成周期，含尚未写盘的数据。"));
                }
                ui.horizontal(|ui| {
                    ui.label(s.sub("曲线选择"));
                    ui.selectable_value(&mut f.all, false, "可见曲线");
                    ui.selectable_value(&mut f.all, true, "全部通道");
                });
                if f.dual {
                    ui.horizontal(|ui| {
                        ui.label(s.sub("图表组合"));
                        for (i, t) in ["仅电阻", "仅温湿度", "上下合并"].iter().enumerate()
                        {
                            ui.selectable_value(&mut f.graphs, i, *t);
                        }
                        if f.linked {
                            ui.checkbox(&mut f.marks, "步骤标记");
                        }
                    });
                }
                let [a, b] = plot::split(schema, charts.group, &charts.curves, s, f.all);
                let count = match f.graphs {
                    0 => a.len(),
                    1 => b.len(),
                    _ => a.len() + b.len(),
                };
                ui.horizontal(|ui| {
                    if count == 0 {
                        ui.label(s.sub("请选择要导出的通道").color(s.warn));
                        if ui.link("导出全部通道").clicked() {
                            f.all = true;
                        }
                    } else {
                        ui.label(s.sub(format!("已选 {count} 条曲线")));
                    }
                    let range = match end {
                        Some(last) => format!("已完成 0–{last} s"),
                        None => "暂无已完成的采样周期".to_owned(),
                    };
                    ui.label(s.sub(range));
                });
                ui.horizontal(|ui| {
                    ui.label(s.sub("白底画布"));
                    ui.add(DragValue::new(&mut f.width).suffix(" px").speed(10.));
                    ui.label("×");
                    ui.add(DragValue::new(&mut f.height).suffix(" px").speed(10.));
                });
                ui.horizontal(|ui| {
                    ui.add(
                        s.field(&mut f.path)
                            .desired_width(ui.available_width() - 105.),
                    );
                    if s.button(ui, "选择位置", !self.picker).clicked() {
                        pick = true
                    }
                });
            })
        });
        self.export = Some(f);
        if pick {
            self.pick(Picker::Image)
        }
    }
    pub(super) fn export_actions(&mut self, ui: &mut Ui) {
        let s = self.skin;
        let Some(mut f) = self.export.take() else {
            return;
        };
        if !f.problem.is_empty() {
            ui.add(Label::new(s.sub(&f.problem).color(s.bad)).truncate())
                .on_hover_text(&f.problem);
        }
        ui.horizontal(|ui| {
            if s.button(ui, "取消", !f.busy).clicked() {
                self.dialog = None;
            }
            right(ui, |ui| {
                let confirm = f.overwrite.as_ref() == Some(&f.path);
                if s.primary(
                    ui,
                    if f.busy {
                        "正在导出"
                    } else if confirm {
                        "确认覆盖图片"
                    } else {
                        "导出"
                    },
                    !f.busy && !self.picker,
                )
                .clicked()
                {
                    match self.export_job(&f) {
                        Err(e) => f.problem = e,
                        Ok(job) if job.path.exists() && !confirm => {
                            f.overwrite = Some(f.path.clone());
                            f.problem = "图片已存在，可改名或确认覆盖。".into()
                        }
                        Ok(job) => {
                            f.busy = true;
                            f.problem.clear();
                            self.write_task(move || Task::Exported(job.write()))
                        }
                    }
                }
            });
        });
        self.export = Some(f);
    }
    pub(super) fn export_result(&mut self, result: Result<PathBuf, String>) {
        if let Some(f) = &mut self.export {
            f.busy = false
        }
        match result {
            Ok(p) => {
                if self.dialog == Some(Dialog::Export) {
                    self.dialog = None
                }
                self.flash(format!("图片已导出    {}", p.display()))
            }
            Err(e) => {
                if let Some(f) = &mut self.export {
                    f.problem = format!("导出失败 · {e}，请重选位置后重试。");
                }
                self.fail(format!("图片导出失败 · {e}"))
            }
        }
    }
}

impl Job {
    fn scene(&self) -> Result<(Drawing, Vec2, f32), String> {
        let scale = (self.width as f32 / 1200.)
            .clamp(1., 4.)
            .min(self.height as f32 / 435.)
            .max(1.);
        let size = vec2(self.width as f32, self.height as f32) / scale;
        let mut s = self.skin;
        s.paper = Color32::WHITE;
        let mut d = Drawing::default();
        d.0.push(Mark::Fill(
            Rect::from_min_size(Pos2::ZERO, size),
            0.,
            Color32::WHITE,
        ));
        d.text(pos2(25., 22.), Align2::LEFT_TOP, &self.name, 17., s.ink);
        d.text(
            pos2(size.x - 25., 23.),
            Align2::RIGHT_TOP,
            &self.start,
            12.,
            s.muted,
        );
        let [a, b] = plot::split(&self.schema, self.group, &self.curves, s, self.all);
        let both = self.graphs == 2;
        let panels = if both {
            vec![(&a, false), (&b, true)]
        } else if self.graphs == 0 {
            vec![(&a, false)]
        } else {
            vec![(&b, true)]
        };
        let mut y = 59.;
        let cols = ((size.x - 50.) / 77.).floor().max(1.) as usize;
        let legends = panels
            .iter()
            .map(|(pens, _)| pens.len().div_ceil(cols).max(1) as f32 * 18. + 32.)
            .sum::<f32>();
        let room = size.y - y - legends - 12.;
        if room < panels.len() as f32 * 95. {
            return Err("画布高度不足以容纳图例，请增大高度或减少曲线".into());
        }
        for (pens, env) in panels {
            let label = if env {
                "温湿度  ·  左 °C    右 %RH".into()
            } else {
                let f = &self.schema.groups[self.group].fields[0];
                format!("{}  ·  {}", f.group, f.unit)
            };
            d.text(pos2(25., y), Align2::LEFT_TOP, label, 14., s.ink);
            y += 23.;
            for (i, p) in pens.iter().enumerate() {
                let pos = pos2(
                    25. + 77. * (i % cols) as f32,
                    y + 18. * (i / cols) as f32 + 8.,
                );
                d.line(pos, pos + vec2(17., 0.), 2.2, p.color);
                d.text(
                    pos + vec2(21., 0.),
                    Align2::LEFT_CENTER,
                    &p.label,
                    12.,
                    s.ink,
                );
            }
            y += pens.len().div_ceil(cols).max(1) as f32 * 18. + 4.;
            let height = if both {
                if env { room * 0.4 } else { room * 0.6 }
            } else {
                room
            };
            let rect = Rect::from_min_size(pos2(14., y), vec2(size.x - 28., height));
            let g = Graph {
                data: &self.data,
                pens,
                plan: self.plan.as_deref(),
                marks: self.marks,
                dual: env,
                chart: env as usize,
                empty: "无可见曲线",
            };
            g.paint(&mut d, s, rect, &self.view, true);
            y += height + 5.;
        }
        Ok((d, size, scale))
    }
    fn write(mut self) -> Result<PathBuf, String> {
        if self.view.x.is_some_and(|s| s.0 < self.data.start() as f64) {
            self.data = replay::full_trace(&self.dir, &self.schema, self.group, self.data)?;
        }
        let (d, size, scale) = self.scene()?;
        let bytes = if self.svg {
            svg(&d, self.width, self.height, size).into_bytes()
        } else {
            png(&d, self.width, self.height, size, scale)?
        };
        archive::atomic(&self.path, &bytes).map_err(|e| e.to_string())?;
        Ok(self.path)
    }
}

fn svg(d: &Drawing, w: u32, h: u32, size: Vec2) -> String {
    let esc = |s: &str| {
        s.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let color = |c: Color32| format!("#{:02X}{:02X}{:02X}", c.r(), c.g(), c.b());
    let mut out = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {} {}">"#,
        size.x, size.y
    );
    let mut clip = 0;
    for m in &d.0 {
        match m {
            Mark::Fill(r, round, c) => write!(
                out,
                r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{round}" fill="{}"/>"#,
                r.left(),
                r.top(),
                r.width(),
                r.height(),
                color(*c)
            )
            .unwrap(),
            Mark::Text(at, anchor, label, size, col, mono) => {
                let align = match anchor.x() {
                    Align::Min => "start",
                    Align::Center => "middle",
                    Align::Max => "end",
                };
                let base = match anchor.y() {
                    Align::Min => "hanging",
                    Align::Center => "central",
                    Align::Max => "auto",
                };
                let fonts = if *mono {
                    "Consolas, Menlo, monospace"
                } else {
                    "PingFang SC, Microsoft YaHei, sans-serif"
                };
                write!(out,r#"<text x="{}" y="{}" font-size="{size}" font-family="{fonts}" text-anchor="{align}" dominant-baseline="{base}" fill="{}">{}</text>"#,
                    at.x,at.y,color(*col),esc(label)).unwrap();
            }
            Mark::Path(points, stroke) => {
                write!(out,r#"<path stroke="{}" stroke-width="{}" stroke-linejoin="round" fill="none" d=""#,color(stroke.color),stroke.width).unwrap();
                for (n, p) in points.iter().enumerate() {
                    write!(
                        out,
                        "{}{:.3} {:.3}",
                        if n == 0 { 'M' } else { 'L' },
                        p.x,
                        p.y
                    )
                    .unwrap()
                }
                out.push_str("\"/>");
            }
            Mark::Dot(at, r, c) => write!(
                out,
                r#"<circle cx="{}" cy="{}" r="{r}" fill="{}"/>"#,
                at.x,
                at.y,
                color(*c)
            )
            .unwrap(),
            Mark::Clip(Some(r)) => {
                clip += 1;
                write!(out,r#"<defs><clipPath id="plot{clip}"><rect x="{}" y="{}" width="{}" height="{}"/></clipPath></defs><g clip-path="url(#plot{clip})">"#,
                    r.left(),r.top(),r.width(),r.height()).unwrap()
            }
            Mark::Clip(None) => out.push_str("</g>"),
        }
    }
    out.push_str("</svg>");
    out
}
fn png(d: &Drawing, w: u32, h: u32, size: Vec2, scale: f32) -> Result<Vec<u8>, String> {
    use image::ImageEncoder;
    let ctx = Context::default();
    crate::theme::install(&ctx);
    let mut raw = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
        ..Default::default()
    };
    raw.viewports
        .entry(ViewportId::ROOT)
        .or_default()
        .native_pixels_per_point = Some(scale);
    let out = ctx.run(raw, |ctx| d.draw(&ctx.layer_painter(LayerId::background())));
    let scene = crate::software::Scene::prepare(&ctx, out, None);
    let mut pixels = vec![[255; 4]; w as usize * h as usize];
    let mut render = crate::software::Renderer::new(egui_software_backend::ColorFieldOrder::Rgba);
    render.paint(&mut pixels, w as usize, h as usize, scene);
    let mut bytes = vec![];
    image::codecs::png::PngEncoder::new(&mut bytes)
        .write_image(pixels.as_flattened(), w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}
