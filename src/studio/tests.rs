//! End-to-end desktop interaction and off-screen rendering tests.
mod interaction;

use super::*;
use crate::software::{Renderer, Scene};
use egui_software_backend::ColorFieldOrder;
use std::fs;
struct Screen {
    ctx: Context,
    app: Studio,
    _tmp: tempfile::TempDir,
    time: f64,
    size: Vec2,
    dpi: f32,
    labels: Vec<(String, Rect, Rect)>,
    textures: TexturesDelta,
}
impl Screen {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let ctx = Context::default();
        let app = Studio::new(&ctx, tmp.path(), true);
        let mut screen = Self {
            ctx,
            app,
            _tmp: tmp,
            time: 0.,
            size: vec2(1360., 860.),
            dpi: 1.,
            labels: vec![],
            textures: TexturesDelta::default(),
        };
        screen.settle();
        screen
    }
    fn frame(&mut self, events: Vec<egui::Event>) -> FullOutput {
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        self.time += 0.05;
        raw.viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(self.dpi);
        let mut out = self.ctx.run(raw, |ctx| self.app.draw(ctx));
        self.textures
            .append(std::mem::take(&mut out.textures_delta));
        self.labels.clear();
        for item in &out.shapes {
            if let Shape::Text(text) = &item.shape {
                let r = Rect::from_min_size(text.pos, text.galley.size());
                self.labels
                    .push((text.galley.text().into(), r, item.clip_rect));
            }
        }
        out
    }
    fn settle(&mut self) {
        for _ in 0..3 {
            self.frame(vec![]);
        }
    }
    fn find(&self, label: &str) -> Option<Pos2> {
        self.labels
            .iter()
            .find(|(t, r, c)| t.trim() == label && c.intersects(*r))
            .map(|(_, r, _)| r.center())
    }
    fn click(&mut self, pos: Pos2) {
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Primary,
                modifiers: Modifiers::default(),
            }]);
        }
        self.settle()
    }
    fn hit(&mut self, label: &str) {
        let p = self.find(label).unwrap_or_else(|| {
            panic!(
                "missing {label} in {:?}",
                self.labels
                    .iter()
                    .map(|v| &v.0)
                    .take(65)
                    .collect::<Vec<_>>()
            )
        });
        self.click(p);
    }
    fn action_button(&mut self, running: bool) {
        let name = if running {
            "stop-experiment"
        } else {
            "new-experiment"
        };
        let r = self.ctx.read_response(Id::new(name)).unwrap().rect;
        assert!(r.right() <= 208. && r.top() >= 0.);
        self.click(r.center());
    }

    fn choose_run(&mut self, mode: &str) {
        self.action_button(false);
        self.hit(mode);
        assert!(self.app.dialog == Some(Dialog::Start));
        assert_eq!(self.app.form.linked, mode == "联动实验");
    }

    fn right_click(&mut self, pos: Pos2) {
        self.frame(vec![egui::Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.frame(vec![egui::Event::PointerButton {
                pos,
                pressed,
                button: PointerButton::Secondary,
                modifiers: Modifiers::NONE,
            }]);
        }
        self.settle();
    }

    fn graph_command(&mut self, label: &str) {
        let plot = if self.app.page == Page::Detail {
            self.app.library.detail.as_ref().unwrap().charts.view.plot
        } else {
            self.app.charts.view.plot
        };
        self.right_click(plot.unwrap().center());
        self.hit(label);
    }

    fn wait(&mut self, ready: impl Fn(&Studio) -> bool) {
        let deadline = Instant::now() + Duration::from_secs(6);
        while !ready(&self.app) {
            self.frame(vec![]);
            assert!(
                Instant::now() < deadline,
                "state {:?} open {:?} message {} dialog {:?}",
                self.app.page,
                self.app.open,
                self.app.message,
                self.app.dialog.map(|d| d as u8)
            );
            std::thread::sleep(Duration::from_millis(5));
        }
        self.settle()
    }
    fn connect(&mut self) {
        for (role, name) in [
            (Role::Board, experiment::demo::BOARD),
            (Role::Gas, experiment::demo::GAS),
        ] {
            self.app.send(Action::Connect(
                role,
                Port {
                    name: name.into(),
                    baud: 115200,
                },
            ));
        }
        self.wait(|app| app.open.iter().all(Option::is_some));
    }
    fn script(&mut self) {
        self.app.import_script(
            &PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("crates/experiment/tests/fixtures/simulated.txt"),
        );
        self.settle()
    }
    fn snap(&mut self, name: &str) {
        self.frame(vec![egui::Event::PointerGone]);
        self.settle();
        let mut out = self.frame(vec![]);
        out.textures_delta = self.textures.clone();
        let w = (self.size.x * self.dpi) as usize;
        let h = (self.size.y * self.dpi) as usize;
        let mut px = vec![[0; 4]; w * h];
        let mut paint = Renderer::new(ColorFieldOrder::Rgba);
        paint.paint(&mut px, w, h, Scene::prepare(&self.ctx, out, None));
        let dir = Path::new("artifacts/ui-r6/screens");
        fs::create_dir_all(dir).unwrap();
        image::save_buffer(
            dir.join(format!("{name}.png")),
            px.as_flattened(),
            w as u32,
            h as u32,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

fn short_settings_window(t: &mut Screen) {
    t.size = vec2(1036., 476.);
    t.app.config.scale = 1;
    t.settle();
    t.frame(vec![
        egui::Event::PointerMoved(pos2(440., 260.)),
        egui::Event::MouseWheel {
            unit: MouseWheelUnit::Point,
            delta: vec2(0., -320.),
            modifiers: Modifiers::NONE,
        },
    ]);
    t.settle();
}

#[test]
fn settings_show_the_version_with_or_without_a_local_logo() {
    let mut t = Screen::new();
    assert!(t.app.settings_logo.is_none());
    t.hit("设置");
    t.settle();
    if crate::theme::MARK.is_none() {
        assert!(t.app.settings_logo.is_none());
        assert!(t.find(env!("CARGO_PKG_VERSION")).is_some());
        assert!(t.find("打开配置目录").is_some());
        return;
    }
    let id = t.app.settings_logo.as_ref().unwrap().texture.id();
    let mark = |out: &FullOutput| {
        out.shapes.iter().find_map(|item| {
            let Shape::Rect(rect) = &item.shape else {
                return None;
            };
            let brush = rect.brush.as_ref()?;
            if brush.fill_texture_id != id {
                return None;
            }
            assert_eq!(brush.uv, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)));
            assert!(item.clip_rect.contains_rect(rect.rect));
            Some(rect.rect)
        })
    };
    for (appearance, dpi, short) in [(0, 1., false), (1, 2., false), (0, 1.25, true)] {
        t.dpi = dpi;
        t.app.config.appearance = appearance;
        if short {
            short_settings_window(&mut t);
        }
        t.settle();
        let rect = mark(&t.frame(vec![])).unwrap();
        assert!((rect.aspect_ratio() - 2935. / 786.).abs() < 0.01);
        let versions = t
            .labels
            .iter()
            .filter(|(text, _, _)| text == env!("CARGO_PKG_VERSION"))
            .map(|(_, r, _)| r)
            .collect::<Vec<_>>();
        assert_eq!(versions.len(), if short { 1 } else { 2 });
        let version = versions.iter().find(|r| r.left() > rect.right()).unwrap();
        assert!(rect.y_range().contains(version.center().y));
        assert!(t.find("打开配置目录").unwrap().x > version.right());
    }
    for tab in ["数据保存", "曲线显示"] {
        t.hit(tab);
        assert!(mark(&t.frame(vec![])).is_none());
    }
    assert_eq!(
        t.textures.set.iter().filter(|(key, _)| *key == id).count(),
        1
    );
}

#[test]
fn platform_package_versions_match_cargo() {
    let version = env!("CARGO_PKG_VERSION");
    let plist = include_str!("../../assets/Info.plist");
    for key in ["CFBundleVersion", "CFBundleShortVersionString"] {
        assert!(plist.contains(&format!("<key>{key}</key><string>{version}</string>")));
    }
    let rc = include_str!("../../assets/serial24.rc");
    let numeric = version.replace('.', ",");
    for field in ["FileVersion", "ProductVersion"] {
        assert!(rc.contains(&format!("{} {numeric},0", field.to_uppercase())));
        assert!(rc.contains(&format!(r#"VALUE "{field}", "{version}""#)));
    }
    assert!(
        include_str!("../../assets/serial24.manifest")
            .contains(&format!(r#"version="{version}.0""#))
    );
    assert!(
        include_str!("../../tools/package-windows.cmd")
            .contains(&format!("Serial24-{version}-Windows-x64"))
    );
}

#[test]
fn sidebar_art_preserves_the_whole_image_and_yields_to_controls() {
    fn bounds(frame: &FullOutput, id: TextureId) -> Option<Rect> {
        frame.shapes.iter().find_map(|item| match &item.shape {
            Shape::Mesh(mesh) if mesh.texture_id == id => {
                let rect = mesh.calc_bounds();
                assert!(item.clip_rect.contains_rect(rect));
                let uv = Rect::from_points(&mesh.vertices.iter().map(|v| v.uv).collect::<Vec<_>>());
                assert_eq!(uv, Rect::from_min_max(Pos2::ZERO, pos2(1., 1.)));
                Some(rect)
            }
            _ => None,
        })
    }
    let mut t = Screen::new();
    let sidebar = &t.app.sidebar_art;
    assert_eq!(sidebar.logo.is_some(), crate::theme::ICON.is_some());
    assert_eq!(
        sidebar.background.is_some(),
        crate::theme::SIDEBAR.is_some()
    );
    let (Some(logo), Some(art)) = (&sidebar.logo, &sidebar.background) else {
        assert!(t.find("Serial24").is_some());
        assert!(t.find("全部记录").is_some());
        return;
    };
    let (logo, art) = (logo.id(), art.id());
    let mut last_height = f32::INFINITY;
    for (height, dpi, appearance) in [(860., 1., 0), (720., 2., 1), (690., 1.25, 0)] {
        t.size.y = height;
        t.dpi = dpi;
        t.app.config.appearance = appearance;
        t.settle();
        let frame = t.frame(vec![]);
        let mark = bounds(&frame, logo).unwrap();
        assert_eq!(mark.width(), mark.height());
        assert!(mark.right() < t.find("Serial24").unwrap().x);
        let bg = bounds(&frame, art).unwrap();
        assert!((bg.width() * 4. - bg.height() * 3.).abs() < 0.001);
        assert!((bg.center().x - 104.).abs() < 0.01 && bg.left() >= 0.);
        assert!(bg.top() > t.find("全部记录").unwrap().y + 18.);
        assert!(bg.bottom() < t.find("阵列板未连接").unwrap().y - 12.);
        assert!(bg.height() < last_height);
        last_height = bg.height();
    }
    for (collapsed, width) in [(true, 1360.), (false, 1036.)] {
        t.app.config.collapsed = collapsed;
        t.size.x = width;
        let frame = t.frame(vec![]);
        assert_eq!(bounds(&frame, logo), None);
        assert_eq!(bounds(&frame, art), None);
    }
    t.size.x = 1360.;
    let frame = t.frame(vec![]);
    for id in [logo, art] {
        assert!(bounds(&frame, id).is_some());
        assert_eq!(
            t.textures.set.iter().filter(|(key, _)| *key == id).count(),
            1
        );
    }
}

#[test]
#[ignore = "writes reference PNGs in artifacts/ui-r6/screens"]
fn workstation_screens() {
    {
        let mut t = Screen::new();
        t.app.go(Page::Settings);
        t.snap("settings-general");
        t.app.config.appearance = 1;
        t.snap("settings-dark");
        t.app.config.appearance = 0;
        short_settings_window(&mut t);
        t.snap("settings-compact");
    }
    let mut t = Screen::new();
    t.snap("overview");
    t.app.charts.panel = true;
    t.snap("channels");
    t.app.charts.panel = false;
    t.app.config.appearance = 1;
    t.snap("dark");
    t.app.config.appearance = 0;
    t.connect();
    t.app.go(Page::Devices);
    t.snap("connections");
    t.app.go(Page::Heating);
    t.wait(|app| app.heater.preview && app.heater.actual.is_some());
    t.snap("heat");
    t.hit("整板下发");
    t.snap("heat-preview");
    t.hit("取消");
    t.app.go(Page::Flow);
    t.snap("flow");
    t.hit("读取实测");
    t.wait(|a| !a.gas.probing && a.gas.rows.iter().all(flow::Row::has_reading));
    t.hit("实测详情");
    t.snap("red-mfc");
    t.hit("状态与量程…");
    t.hit("查询状态");
    t.wait(|a| !a.gas.servicing);
    t.hit("查询量程");
    t.wait(|a| !a.gas.servicing);
    t.snap("red-range");
    t.hit("正整数");
    t.frame(vec![egui::Event::Text("100".into())]);
    t.hit("写入量程…");
    t.snap("red-confirm");
    t.hit("取消");
    t.hit("关闭");
    t.hit("实测详情");
    t.hit("编辑设备配置");
    t.snap("flow-config");
    t.hit("完成配置");
    t.script();
    t.snap("script");
    t.app.launch(true);
    t.snap("start");
    t.app.dialog = None;
    t.app.go(Page::Settings);
    t.snap("settings");
    t.app.go(Page::Overview);
    t.app.open_export(false);
    t.snap("export");
    t.hit("全部通道");
    t.app.export.as_mut().unwrap().path = std::env::current_dir()
        .unwrap()
        .join("artifacts/ui-r6/screens/chart.png")
        .to_string_lossy()
        .into_owned();
    t.hit("导出");
    if t.find("确认覆盖图片").is_some() {
        t.hit("确认覆盖图片");
    }
    t.wait(|a| a.dialog.is_none());
    // Keep the export notification from the previous screen out of the
    // following compact reference captures, including the local output path.
    t.app.message.clear();
    t.size = vec2(1036., 476.);
    t.app.config.scale = 1;
    t.app.go(Page::Heating);
    t.wait(|a| a.heater.actual.is_some());
    t.snap("small-heat");
    t.hit("全选");
    t.hit("+  加热趋势");
    t.snap("small-heat-trend");
    t.app.heater.read(
        Some(Arc::from(
            [
                [-10000.0; 24],
                [-500.0; 24],
                [-5000.0; 24],
                [-32768.; 24],
                [-32768.; 24],
            ]
            .concat(),
        )),
        true,
        "",
    );
    t.snap("small-heat-max");
    t.app.go(Page::Overview);
    t.snap("small-overview");
    t.app.charts.panel = true;
    t.snap("small-channels");
    t.app.go(Page::Flow);
    t.snap("small-flow");
    t.app.go(Page::Script);
    t.snap("small-script");
    t.app.go(Page::Devices);
    t.snap("small-connections");
    t.app.launch(true);
    t.snap("small-start");
    t.hit("检查并确认");
    t.snap("small-ready");
    t.app.dialog = None;
    t.app.go(Page::Heating);
    t.settle();
    t.hit("整板下发");
    t.snap("small-heat-preview");
    t.hit("取消");
    t.dpi = 2.;
    t.size = vec2(1360., 860.);
    t.app.go(Page::Overview);
    t.snap("retina");
    t.dpi = 1.;
    t.app.config.scale = 0;
    t.app.charts.panel = false;
    t.app.form.name = "Array_03".into();
    t.app.launch(true);
    t.settle();
    t.snap("large-again");
    t.hit("检查并确认");
    t.hit("确认启动实验");
    t.wait(|a| a.live.linked() && a.live.rows() >= 2);
    t.snap("running");
    let marks = t.app.charts.marks;
    t.right_click(t.app.charts.view.plot.unwrap().center());
    t.snap("step-menu");
    t.hit("显示步骤标记");
    assert_ne!(t.app.charts.marks, marks);
    t.press(Key::Escape, Modifiers::NONE);
    t.graph_command("显示步骤标记");
    assert_eq!(t.app.charts.marks, marks);
    t.press(Key::Escape, Modifiers::NONE);
    t.size = vec2(1036., 476.);
    t.app.config.scale = 1;
    t.app.charts.panel = true;
    t.snap("small-run");
    t.size = vec2(1360., 860.);
    t.app.config.scale = 0;
    t.app.charts.panel = false;
    t.app.go(Page::Script);
    t.snap("running-script");
    t.app.go(Page::Flow);
    t.snap("running-flow");
    t.hit("停止实验");
    t.wait(|a| !a.live.busy());
    t.snap("result");
    t.hit("留在工作台");
    t.app.go(Page::Flow);
    t.snap("finish-flow");
    t.app.go(Page::History);
    t.wait(|a| !a.library.records.is_empty());
    t.snap("history");
    t.app.open_history(t.app.live.dir.clone());
    t.wait(|a| a.page == Page::Detail);
    t.snap("detail");
    for (tab, name) in [
        ("传感器", "sensor-history"),
        ("加热", "heat-history"),
        ("配气", "gas-history"),
        ("事件记录", "event-history"),
    ] {
        t.hit(tab);
        t.snap(name);
    }
    t.app.go(Page::Overview);
    t.app.charts.curves.on.clear();
    t.app.live = Live::new(&t.app.schema);
    t.snap("empty");
    let mut recent = t.app.library.records[0].clone();
    for index in 2..=5 {
        Arc::make_mut(&mut recent.info).name = format!("模拟实验 {index}");
        t.app.library.records.push(recent.clone());
    }
    t.snap("sidebar-recent");
    t.size.y = 690.;
    t.snap("sidebar-tight");
}

#[test]
fn real_widget_start_stop_and_review() {
    let mut t = Screen::new();
    t.hit("设备连接");
    assert_eq!(t.app.page, Page::Devices);
    t.hit("打开串口");
    t.wait(|a| a.open[0].is_some());
    t.hit("只读测试");
    t.wait(|a| a.test.len() == 2);
    assert!(t.app.test.iter().all(|s| s.contains("有效")));
    t.choose_run("独立采集");
    t.hit("检查并确认");
    t.hit("确认启动采集");
    t.wait(|a| a.live.origin.is_some() && a.live.rows() >= 1);
    t.hit("停止采集");
    t.wait(|a| !a.live.busy());
    assert_eq!(t.app.live.meta.as_ref().unwrap().outcome, Outcome::Stopped);
    let history = replay::open(&t.app.live.dir).unwrap();
    assert!(
        history.entry.issues.is_empty(),
        "{:?}",
        history.entry.issues
    );
    assert_eq!(history.series[0].len(), 1);
    assert!(history.series[1].get(0, 0).unwrap() > 2000.);
}

#[test]
fn locked_linked_run_resumes_no_outputs_on_replay() {
    let mut t = Screen::new();
    t.connect();
    t.script();
    t.choose_run("联动实验");
    t.hit("检查并确认");
    t.hit("确认启动实验");
    t.wait(|a| a.live.linked() && !a.live.pending && a.live.rows() > 0);
    t.hit("配气脚本");
    assert_eq!(t.app.page, Page::Script);
    assert!(t.find("运行中 · 只读").is_some());
    t.hit("停止实验");
    t.wait(|a| !a.live.busy());
    let m = t.app.live.meta.as_ref().unwrap();
    assert!(m.clean());
    assert_eq!(m.finish.len(), 4);
    let dir = t.app.live.dir.clone();
    let replay = replay::open(&dir).unwrap();
    assert!(replay.entry.issues.is_empty(), "{:?}", replay.entry.issues);
    assert_eq!(replay.entry.info.plan.as_ref().unwrap().total(), 4139);
}

#[test]
fn compact_linked_preflight_rechecks_snapshot_and_keeps_stop_visible() {
    let mut t = Screen::new();
    t.size = vec2(1036., 476.);
    t.app.config.scale = 1;
    t.connect();
    t.script();
    t.app.form.name = "很长的实验名称温湿度传感器阵列测试".repeat(3);
    t.choose_run("联动实验");
    t.hit("检查并确认");
    t.app.config.meters[0].full_scale = 250.;
    t.hit("确认启动实验");
    assert!(!t.app.live.busy());
    assert!(t.app.form.problem.contains("配置已变化"));
    t.hit("检查并确认");
    t.hit("确认启动实验");
    t.wait(|a| a.live.linked() && a.live.rows() > 0);
    t.action_button(true);
    t.wait(|a| !a.live.busy());
    let info = t.app.live.meta.as_ref().unwrap();
    assert_eq!(info.plan.as_ref().unwrap().meters[0].full_scale, 250.);
    assert_eq!(info.finish.len(), 4);
    assert!(info.clean());
}
#[test]
fn preview_and_zero_write_are_separate_and_create_no_experiment() {
    let mut t = Screen::new();
    t.connect();
    t.hit("加热控制");
    t.wait(|a| a.heater.actual.is_some());
    assert!(t.app.heater.sent.is_none());
    t.hit("恒功率");
    t.hit("恒电压");
    assert!(t.app.heater.sent.is_none());
    t.hit("整板下发");
    assert!(t.app.heater.sent.is_none());
    t.hit("确认整板下发");
    t.wait(|a| a.heater.sent.is_some());
    let h = t.app.heater.sent.as_ref().unwrap();
    assert!(!h.power && h.values.iter().all(|v| v == "0"));
    t.wait(|a| {
        a.heater
            .actual
            .as_ref()
            .is_some_and(|v| (985.0..1015.0).contains(&v[0]))
    });
    t.hit("实验总览");
    assert!(!t.app.heater.preview && !t.app.live.busy());
    assert!(!t.app.config.root.exists());
}

#[test]
fn export_png_svg_and_retry_while_acquiring() {
    let mut t = Screen::new();
    t.connect();
    t.app.form.name = "导出 & 回放".into();
    t.choose_run("独立采集");
    t.hit("检查并确认");
    t.hit("确认启动采集");
    t.wait(|a| a.live.rows() > 0 && !a.live.example);
    t.graph_command("导出图片");
    t.hit("完整实验");
    t.hit("SVG 矢量图");
    let output = t.app.live.dir.join("图表.svg");
    t.app.export.as_mut().unwrap().path = t
        .app
        .live
        .dir
        .join("未挂载/图表.svg")
        .to_string_lossy()
        .into_owned();
    t.hit("导出");
    t.wait(|a| a.message.contains("图片导出失败"));
    assert!(t.app.live.busy() && t.app.dialog == Some(Dialog::Export));
    assert_eq!(t.app.live.committed(), 0);
    t.app.export.as_mut().unwrap().path = output.to_string_lossy().into_owned();
    t.wait(|a| a.live.rows() >= 2);
    t.hit("导出");
    t.wait(|a| a.dialog.is_none());
    let svg = fs::read_to_string(&output).unwrap();
    assert!(svg.contains("导出 &amp; 回放") && svg.contains("<path"));
    assert!(!svg.contains("NaN"));
    t.hit("停止采集");
    t.wait(|a| !a.live.busy());
    let dir = t.app.live.dir.clone();
    let bytes = fs::read(dir.join("experiment.json")).unwrap();
    t.hit("留在工作台");
    t.app.open_history(dir.clone());
    t.wait(|a| a.page == Page::Detail);
    t.hit("传感器");
    t.graph_command("导出图片");
    t.hit("全部通道");
    t.hit("导出");
    t.wait(|a| a.dialog.is_none());
    let png = dir.join("导出 & 回放-曲线.png");
    assert_eq!(image::image_dimensions(&png).unwrap(), (2400, 1440));
    assert_eq!(fs::read(dir.join("experiment.json")).unwrap(), bytes);
    assert_eq!(t.app.charts.curves.on.len(), 12);
    assert!(!t.app.live.busy());
}
#[test]
fn hidden_lines_can_export_all_without_modifying_display() {
    let mut t = Screen::new();
    t.app.charts.curves.on.clear();
    t.settle();
    t.graph_command("导出图片");
    assert!(t.find("请选择要导出的通道").is_some());
    t.hit("导出全部通道");
    assert!(t.find("已选 32 条曲线").is_some());
    t.hit("SVG 矢量图");
    let dest = t._tmp.path().join("曲线.svg");
    t.app.export.as_mut().unwrap().path = dest.to_string_lossy().into_owned();
    t.hit("导出");
    t.app.finish();
    assert!(t.app.charts.curves.on.is_empty());
    assert!(fs::read_to_string(dest).unwrap().contains("H4"));
}

#[test]
#[ignore = "release benchmark of 32 visible traces on the native workstation"]
fn workstation_performance() {
    let mut t = Screen::new();
    t.app.charts.curves.on = t.app.schema.groups[0]
        .fields
        .iter()
        .map(|f| f.key.clone())
        .collect();
    let mut data = Traces::new(32, 500_000);
    let mut row = [0.; 32];
    for sec in 0..500_000 {
        for (i, v) in row.iter_mut().enumerate() {
            let n = i as f64;
            *v = 32.
                + n
                + (sec as f64 * 0.000067 + n * 0.627).sin() * 1.9
                + ((sec + i * 97) % 101) as f64 * 0.0012;
        }
        if sec == 268_119 {
            row[16] = 130.;
        }
        data.append((sec != 313_333).then_some(row.as_slice()))
    }
    let peak = data.lines(16, 0..500_000, 1100);
    assert_eq!(peak.len(), 2);
    assert!(peak[0].contains(&[268119., 130.]));
    t.app.live.data[0] = data;
    t.settle();
    let mut pixels = vec![[0; 4]; 1360 * 860];
    let mut renderer = Renderer::new(ColorFieldOrder::Rgba);
    let mut frames = vec![];
    let mut geometry = vec![];
    let mut drawing = vec![];
    for i in 0..135 {
        let phase = i as f64 * 0.079;
        let width = (1.1 + phase.sin() * 0.86) * 248_000.;
        let left = (499_999. - width) * (0.5 + 0.42 * phase.cos()) + i as f64;
        t.app.charts.view.x = Some(plot::Span(left, left + width));
        let start = Instant::now();
        t.app.live.data[0].append(Some(&row));
        let mut raw = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, t.size)),
            time: Some(t.time),
            ..Default::default()
        };
        raw.viewports
            .entry(ViewportId::ROOT)
            .or_default()
            .native_pixels_per_point = Some(1.);
        t.time += 0.016;
        let mut out = t.ctx.run(raw, |ctx| t.app.draw(ctx));
        if i == 0 {
            t.textures.append(out.textures_delta);
            out.textures_delta = std::mem::take(&mut t.textures);
        }
        let scene = Scene::prepare(&t.ctx, out, None);
        let ready = Instant::now();
        renderer.paint(&mut pixels, 1360, 860, scene);
        let finish = Instant::now();
        std::hint::black_box(&pixels);
        if i >= 15 {
            frames.push(finish.duration_since(start).as_secs_f64() * 1000.);
            geometry.push(ready.duration_since(start).as_secs_f64() * 1000.);
            drawing.push(finish.duration_since(ready).as_secs_f64() * 1000.);
        }
    }
    let data = &t.app.live.data[0];
    assert_eq!(data.end(), 500_135);
    assert_eq!(data.len(), 500_000);
    println!(
        "studio 1360x860 @1x, 24 + 8 channels x 500000 samples, 120 measured frames, trace allocations {:.2} MiB, peak and gap preserved",
        data.bytes() as f64 / 1_048_576.
    );
    for (tag, mut times) in [
        ("prepare", geometry),
        ("raster", drawing),
        ("frame", frames),
    ] {
        times.sort_by(f64::total_cmp);
        println!(
            "{tag} ms, p50={:.3}, p95={:.3}, max={:.3}",
            times[59], times[113], times[119]
        );
    }
    // Same path, plot and data. Isolate CPU work ahead of the graphics backend.
    t.app.charts.view.x = Some(plot::Span(135., 500134.));
    let area = t.app.charts.view.plot.unwrap();
    for enabled in [true, false] {
        t.app.config.hover_readings = enabled;
        let mut times = Vec::new();
        let mut complete = Vec::new();
        for i in 0..135 {
            let at = pos2(
                area.left() + area.width() * (0.05 + (i % 120) as f32 * 0.0075),
                area.center().y,
            );
            let mut input = RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, t.size)),
                time: Some(t.time),
                events: vec![egui::Event::PointerMoved(at)],
                ..Default::default()
            };
            input
                .viewports
                .entry(ViewportId::ROOT)
                .or_default()
                .native_pixels_per_point = Some(1.);
            t.time += 0.016;
            let start = Instant::now();
            let out = t.ctx.run(input, |ctx| t.app.draw(ctx));
            let ms = start.elapsed().as_secs_f64() * 1000.;
            let scene = Scene::prepare(&t.ctx, out, None);
            renderer.paint(&mut pixels, 1360, 860, scene);
            let frame_ms = start.elapsed().as_secs_f64() * 1000.;
            std::hint::black_box(&pixels);
            if i >= 15 {
                assert_eq!(t.app.charts.view.hover.is_some(), enabled);
                times.push(ms);
                complete.push(frame_ms);
            }
        }
        times.sort_by(f64::total_cmp);
        println!(
            "pointer-only hover={enabled} egui UI ms, p50={:.3}, p95={:.3}, max={:.3}",
            times[59], times[113], times[119]
        );
        complete.sort_by(f64::total_cmp);
        println!(
            "pointer-only hover={enabled} including software raster ms, p50={:.3}, p95={:.3}, max={:.3}",
            complete[59], complete[113], complete[119]
        );
    }
}

impl Screen {
    fn restart(&mut self) {
        self.app.finish();
        self.ctx = Context::default();
        self.app = Studio::new(&self.ctx, self._tmp.path(), true);
        self.textures = TexturesDelta::default();
        self.settle();
    }
    fn edit_example(&mut self) -> PathBuf {
        let path = self._tmp.path().join("配气 原稿.txt");
        fs::write(&path, experiment::demo::EXAMPLE).unwrap();
        self.app.import_script(&path);
        self.settle();
        self.hit("复制");
        assert!(self.app.editor.dirty);
        assert_eq!(self.app.editor.draft.steps.len(), 4);
        self.app.flush_draft();
        path
    }
}

#[test]
fn recover_draft_without_reconnecting_or_overwriting_external_changes() {
    let mut t = Screen::new();
    t.connect();
    let p = t.edit_example();
    let edited = t.app.editor.draft.txt();
    let external = experiment::demo::EXAMPLE.replace("阶段一", "外部修改");
    fs::write(&p, &external).unwrap();
    t.restart();
    assert!(t.app.dialog == Some(Dialog::Recover));
    t.hit("恢复草稿");
    assert!(t.app.open.iter().all(Option::is_none));
    assert!(t.app.editor.dirty && !t.app.live.busy());
    assert_eq!(edited, t.app.editor.draft.txt());
    t.app.save_script(p.clone(), false);
    assert!(t.app.error && t.app.editor.dirty);
    assert_eq!(fs::read_to_string(&p).unwrap(), external);
    let copy = t._tmp.path().join("实验 另存.txt");
    t.app.save_script(copy.clone(), true);
    assert_eq!(fs::read_to_string(copy).unwrap(), edited);
    assert_eq!(fs::read_to_string(p).unwrap(), external);
    assert!(!t.app.editor.dirty);
    t.restart();
    assert!(t.app.dialog.is_none());
    assert_eq!(t.app.editor.draft.txt(), edited);
}

#[test]
fn deferred_draft_survives_editing_and_discarding_another_script() {
    let mut t = Screen::new();
    t.edit_example();
    let first = t.app.editor.draft.txt();
    t.restart();
    t.hit("稍后处理");
    let path = t._tmp.path().join("第二份.txt");
    fs::write(&path, experiment::demo::EXAMPLE.replace("阶段一", "第二份")).unwrap();
    t.app.import_script(&path);
    t.settle();
    t.hit("复制");
    t.app.flush_draft();
    assert_ne!(first, t.app.editor.draft.txt());
    t.restart();
    t.hit("放弃草稿");
    t.restart();
    t.hit("恢复草稿");
    assert_eq!(t.app.editor.draft.txt(), first);
    assert!(t.app.editor.dirty);
}

#[test]
fn exit_waits_for_finish_before_prompting_about_unsaved_script() {
    let mut t = Screen::new();
    t.connect();
    let p = t.edit_example();
    t.choose_run("联动实验");
    t.hit("检查并确认");
    t.hit("确认启动实验");
    t.wait(|a| a.live.linked() && !a.live.pending && a.live.rows() > 0);
    t.app.try_close();
    t.settle();
    assert!(t.app.dialog == Some(Dialog::ExitRunning));
    t.hit("停止并退出");
    t.wait(|a| a.dialog == Some(Dialog::ExitDraft));
    let m = t.app.live.meta.as_ref().unwrap();
    assert!(m.clean() && m.plan.as_ref().unwrap().modified);
    assert_eq!(m.finish.len(), 2);
    assert_eq!(m.outcome, Outcome::Stopped);
    assert!(!t.app.allow_close);
    t.hit("取消退出");
    assert!(!t.app.live.busy() && !t.app.exit_requested);
    assert!(t.app.editor.dirty);
    assert_eq!(fs::read_to_string(p).unwrap(), experiment::demo::EXAMPLE);
}
#[test]
fn failed_final_save_keeps_window_and_describes_recovery() {
    let mut t = Screen::new();
    t.connect();
    t.choose_run("独立采集");
    t.hit("检查并确认");
    t.hit("确认启动采集");
    t.wait(|a| a.live.origin.is_some() && a.live.rows() >= 1);
    fs::OpenOptions::new()
        .write(true)
        .open(t.app.live.dir.join("sensor.csv"))
        .unwrap()
        .set_len(5)
        .unwrap();
    t.app.try_close();
    t.settle();
    t.hit("停止并退出");
    t.wait(|a| !a.live.busy());
    assert!(t.app.dialog == Some(Dialog::ExitFailed) && !t.app.allow_close);
    assert!(t.app.live.dir.join("sensor.recovery.csv").exists());
    t.hit("留在工作台");
    assert!(!t.app.exit_requested && !t.app.allow_close);
}

#[test]
fn config_and_binary_devices_use_shared_controls_and_their_own_history() {
    for (title, count) in [
        ("温度计 · 8 路 CSV 示例", 1),
        ("二进制示例 · 探头与诊断", 2),
    ] {
        let mut t = Screen::new();
        t.hit("设备连接");
        t.hit("设备型号");
        t.hit(title);
        t.hit("切换设备");
        assert_eq!(t.app.schema.groups.len(), count);
        assert!(!t.app.schema.array());
        assert!(t.find("加热控制").is_none() && t.find("配气脚本").is_none());
        t.hit("打开串口");
        t.wait(|a| a.open[0].is_some());
        t.hit("只读测试");
        t.wait(|a| a.test.len() == count);
        assert!(t.app.test.iter().all(|line| line.contains("有效")));
        t.choose_run("独立采集");
        t.hit("检查并确认");
        t.hit("确认启动采集");
        t.wait(|a| a.live.origin.is_some() && a.live.rows() >= 1);
        t.hit("停止采集");
        t.wait(|a| !a.live.busy());
        assert!(!t.app.live.dir.join("heating.csv").exists());
        assert!(!t.app.live.dir.join("mfc.csv").exists());
        let replay = replay::open(&t.app.live.dir).unwrap();
        assert!(replay.entry.issues.is_empty(), "{:?}", replay.entry.issues);
        assert_eq!(replay.series.len(), count);
        assert!(replay.series.iter().all(|t| t.get(0, 0).is_some()));
    }
}

#[test]
fn chart_mouse_select_box_zoom_wheel_and_reset_retain_curves() {
    let mut t = Screen::new();
    let body = t.app.charts.view.plot.unwrap();
    let curves = t.app.charts.curves.on.clone();
    t.click(body.center());
    assert!(t.app.charts.view.select.is_some());
    let start = body.lerp_inside(vec2(0.2, 0.25));
    let end = body.lerp_inside(vec2(0.8, 0.75));
    let event = |pos, pressed| egui::Event::PointerButton {
        pos,
        pressed,
        button: PointerButton::Primary,
        modifiers: Modifiers::default(),
    };
    t.frame(vec![egui::Event::PointerMoved(start), event(start, true)]);
    t.frame(vec![egui::Event::PointerMoved(body.center())]);
    t.frame(vec![egui::Event::PointerMoved(end)]);
    t.frame(vec![event(end, false)]);
    t.settle();
    let before = t.app.charts.view.x.unwrap().len();
    assert!((170.0..=190.0).contains(&before));
    t.frame(vec![
        egui::Event::PointerMoved(body.center()),
        egui::Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., 65.),
            modifiers: Modifiers::default(),
        },
    ]);
    t.settle();
    assert!(t.app.charts.view.x.unwrap().len() < before);
    t.graph_command("复位");
    assert!(t.app.charts.view.x.is_none());
    assert_eq!(t.app.charts.curves.on, curves);
}

#[test]
fn failed_link_or_storage_warning_does_not_unlock_other_operations() {
    let mut t = Screen::new();
    t.app.connecting = [true, true];
    t.app.gas.busy = true;
    t.app.heater.waiting = true;
    t.app.dispatch(Notice::Blocked(
        experiment::Operation::Link(Role::Gas),
        "总线未打开".into(),
    ));
    t.app.dispatch(Notice::Error("写盘异常".into()));
    assert_eq!(t.app.connecting, [true, false]);
    assert!(t.app.gas.busy && t.app.heater.waiting);
    t.app.dispatch(Notice::Blocked(
        experiment::Operation::Heat,
        "连接中断".into(),
    ));
    assert!(t.app.gas.busy && !t.app.heater.waiting);
}
