//! Driver for the actual egui screen. All input is synthetic and uses
//! Simulator. No window or physical device is needed for these tests.
use crate::software::{Renderer, Scene};
use crate::{
    app::{App, Mode},
    demo,
    model::Link,
    settings::Interval,
};
use egui::{
    Context, Event, FullOutput, Modifiers, PointerButton, Pos2, RawInput, Rect, Shape, pos2, vec2,
};
use egui_software_backend::ColorFieldOrder;
use std::{
    fs, thread,
    time::{Duration, Instant},
};
use tempfile::TempDir;

struct Screen {
    ctx: Context,
    app: App,
    width: usize,
    height: usize,
    scale: f32,
    time: f64,
    text: Vec<(String, Pos2)>,
    _tmp: TempDir,
}
impl Screen {
    fn new(mode: Mode, width: usize, height: usize, scale: f32) -> Self {
        let ctx = Context::default();
        let tmp = tempfile::tempdir().unwrap();
        let app = App::new(&ctx, mode, tmp.path());
        Self {
            ctx,
            app,
            width,
            height,
            scale,
            time: 0.,
            text: vec![],
            _tmp: tmp,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        self.time += 1. / 60.;
        let size = vec2(self.width as f32, self.height as f32) / self.scale;
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, size)),
            events,
            time: Some(self.time),
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .native_pixels_per_point = Some(self.scale);
        self.ctx.run(input, |ctx| self.app.draw(ctx))
    }

    fn step(&mut self, events: Vec<Event>) -> FullOutput {
        fn collect(shape: &Shape, text: &mut Vec<(String, Pos2)>) {
            match shape {
                Shape::Text(t) => {
                    text.push((t.galley.text().to_owned(), t.pos + t.galley.size() / 2.))
                }
                Shape::Vec(list) => list.iter().for_each(|s| collect(s, text)),
                _ => {}
            }
        }
        let output = self.frame(events);
        self.text.clear();
        for shape in &output.shapes {
            collect(&shape.shape, &mut self.text);
        }
        output
    }
    fn position(&self, label: &str) -> Pos2 {
        self.text
            .iter()
            .find(|(s, _)| s == label)
            .unwrap_or_else(|| panic!("missing {label}: {:?}", self.text))
            .1
    }
    fn click(&mut self, pos: Pos2) {
        self.step(vec![Event::PointerMoved(pos)]);
        for pressed in [true, false] {
            self.step(vec![Event::PointerButton {
                pos,
                button: PointerButton::Primary,
                pressed,
                modifiers: Modifiers::NONE,
            }]);
        }
        for _ in 0..3 {
            self.step(vec![]);
        }
    }
    fn click_text(&mut self, label: &str) {
        self.click(self.position(label));
    }
    fn wait_for(&mut self, condition: impl Fn(&App) -> bool) {
        let clock = Instant::now();
        loop {
            self.step(vec![]);
            if condition(&self.app) {
                return;
            }
            assert!(
                clock.elapsed() < Duration::from_secs(5),
                "timeout: {:?}, {}, {}",
                self.app.model.link,
                self.app.model.status,
                self.app.model.errors
            );
            thread::sleep(Duration::from_millis(10));
        }
    }
}

#[test]
fn closing_a_recording_flushes_before_the_window_exits() {
    let mut screen = Screen::new(Mode::Demo, 1036, 502, 1.);
    screen.wait_for(|a| a.model.pending.is_none());
    screen.click_text("打开串口");
    screen.wait_for(|a| a.model.link == Link::Ready);
    screen.click_text("启动");
    screen.wait_for(|a| a.model.buffered() > 0);
    let path = screen.app.model.file.clone().unwrap();
    assert_eq!(fs::metadata(&path).unwrap().len(), 0);
    let mut close = RawInput {
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1036., 502.))),
        time: Some(screen.time),
        ..Default::default()
    };
    close
        .viewports
        .get_mut(&egui::ViewportId::ROOT)
        .unwrap()
        .events
        .push(egui::ViewportEvent::Close);
    let out = screen.ctx.run(close, |ctx| screen.app.draw(ctx));
    assert!(
        out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, egui::ViewportCommand::CancelClose))
    );
    let start = Instant::now();
    loop {
        let out = screen.frame(vec![]);
        if out.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .iter()
            .any(|cmd| matches!(cmd, egui::ViewportCommand::Close))
        {
            break;
        }
        assert!(
            start.elapsed() < Duration::from_secs(4),
            "exit never acknowledged"
        );
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(screen.app.model.link, Link::Disconnected);
    assert_eq!(screen.app.model.buffered(), 0);
    assert!(screen.app.model.saved >= 1);
    assert_eq!(
        fs::read_to_string(path).unwrap().lines().count() as u64,
        screen.app.model.saved + 1
    );
}

#[test]
fn settings_menu_open_start_stop_close_and_channel_controls() {
    let mut screen = Screen::new(Mode::Demo, 1036, 502, 1.);
    screen.wait_for(|a| a.model.pending.is_none());
    assert_eq!(screen.app.model.port, "DEMO");
    assert_eq!(screen.app.model.baud, 115200);
    assert_eq!(screen.app.model.interval, Interval::One);
    screen.click_text("启动");
    assert_eq!(screen.app.model.link, Link::Disconnected);
    screen.click_text("设置");
    screen.click_text("自动保存间隔");
    screen.click_text("5 分钟");
    assert_eq!(screen.app.model.interval, Interval::Five);
    screen.step(vec![Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    screen.click_text("115200");
    screen.click_text("9600");
    assert_eq!(screen.app.model.baud, 9600);
    screen.click(pos2(315., 69.));
    screen.wait_for(|a| a.model.link == Link::Ready);
    screen.click_text("启动");
    screen.wait_for(|a| a.model.link == Link::Recording);
    screen.wait_for(|a| !a.model.channels.history.is_empty());
    assert_eq!(screen.app.model.channels.history.channels(), 12);
    let file = screen.app.model.file.clone().unwrap();
    assert_eq!(fs::metadata(&file).unwrap().len(), 0);
    assert_eq!(screen.app.model.buffered(), 1);
    assert!(screen.app.model.channels.selected.is_empty());
    screen.click_text("data1");
    screen.click_text("data3");
    assert_eq!(screen.app.model.channels.selected.len(), 2);
    screen.click_text("data3");
    assert_eq!(screen.app.model.channels.selected.len(), 1);
    screen.click_text("停止");
    screen.wait_for(|a| a.model.link == Link::Ready);
    assert!(screen.app.model.errors.is_empty());
    assert_eq!(
        screen.app.model.saved,
        screen.app.model.channels.history.end()
    );
    assert_eq!(screen.app.model.buffered(), 0);
    let csv = fs::read_to_string(file).unwrap();
    assert_eq!(csv.lines().count(), screen.app.model.saved as usize + 1);
    assert!(csv.starts_with("Time,data1,data2,"));
    screen.click(pos2(315., 69.));
    screen.wait_for(|a| a.model.link == Link::Disconnected);
    assert_eq!(screen.app.model.channels.selected.len(), 1);
    screen.app.finish();
}

#[test]
fn long_port_names_get_a_full_row_and_keep_the_original_path() {
    let mut screen = Screen::new(Mode::Demo, 1036, 476, 1.);
    screen.wait_for(|a| a.model.pending.is_none());
    let port = "/dev/cu.usbserial-A1234567";
    screen.app.model.receive(capture::Event::Ports(vec![
        port.to_owned(),
        "/dev/cu.usbserial-12345678901234567890".to_owned(),
        "COM3".to_owned(),
    ]));
    screen.step(vec![]);
    let port_pos = screen.position("cu.usbserial-A1234567");
    let baud_pos = screen.position("115200");
    assert!(baud_pos.y > port_pos.y + 25.);
    assert_eq!(screen.app.model.port, port);
    screen.click(port_pos);
    screen.click_text("COM3");
    assert_eq!(screen.app.model.port, "COM3");
    assert_eq!(screen.position("115200"), baud_pos);
    screen.click_text("115200");
    screen.click_text("9600");
    assert_eq!(screen.app.model.baud, 9600);
}

#[test]
fn main_plot_receives_pointer_gestures_and_loads_chinese_fonts() {
    let mut screen = Screen::new(Mode::Demo, 2072, 1004, 2.);
    screen.step(vec![]);
    screen.ctx.fonts_mut(|f| {
        #[cfg(any(target_os = "macos", windows))]
        assert!(f.has_glyphs(
            &egui::FontId::proportional(15.),
            "自动保存间隔串口参数配置刷新启动状态信息"
        ));
        assert!(f.has_glyphs(
            &egui::FontId::new(16., egui::FontFamily::Name("axis".into())),
            "-0123456789"
        ));
    });
    screen.app.model.channels = crate::model::Channels::new(26);
    for n in 0..2_000 {
        screen.app.model.channels.history.push(&[n as f64; 26]);
    }
    screen.step(vec![]);
    screen.click_text("data1");
    let plot = screen.app.chart.plot_rect().unwrap();
    assert!(plot.width() > 460. && plot.height() > 365.);
    let before = screen.app.chart.view();
    screen.step(vec![Event::PointerMoved(plot.center()), Event::Zoom(1.4)]);
    assert!(!screen.app.chart.is_auto());
    let zoom = screen.app.chart.view();
    assert!(zoom.0[1] - zoom.0[0] < before.0[1] - before.0[0]);
    screen.app.model.channels.history.push(&[10000.; 26]);
    screen.step(vec![]);
    assert_eq!(screen.app.chart.view(), zoom);
    screen.click(plot.center());
    screen.click(plot.center());
    assert!(screen.app.chart.is_auto());
    let pos = screen.position("data4");
    screen.step(vec![
        Event::PointerMoved(pos),
        Event::MouseWheel {
            unit: egui::MouseWheelUnit::Point,
            delta: vec2(0., -1500.),
            modifiers: Modifiers::NONE,
        },
    ]);
    for _ in 0..40 {
        screen.step(vec![]);
    }
    screen.click_text("data26");
    assert!(screen.app.model.channels.color(25).is_some());
    screen.click_text("曲线");
    screen.click_text("全部显示");
    assert_eq!(screen.app.model.channels.selected.len(), 26);
    screen.click_text("曲线");
    screen.click_text("全部隐藏");
    assert!(screen.app.model.channels.selected.is_empty());
    assert!(screen.app.chart.is_auto());
}

struct Raster {
    painter: Renderer,
    pixels: Vec<[u8; 4]>,
}

impl Raster {
    fn new(screen: &Screen) -> Self {
        Self {
            painter: Renderer::new(ColorFieldOrder::Rgba),
            pixels: vec![[0; 4]; screen.width * screen.height],
        }
    }
    fn render(&mut self, screen: &Screen, out: FullOutput) {
        let scene = Scene::prepare(&screen.ctx, out, screen.app.chart.plot_rect());
        self.painter
            .paint(&mut self.pixels, screen.width, screen.height, scene);
    }
    fn save(&self, screen: &Screen, name: &str) {
        fs::create_dir_all("artifacts/screens").unwrap();
        image::save_buffer(
            format!("artifacts/screens/{name}.png"),
            self.pixels.as_flattened(),
            screen.width as u32,
            screen.height as u32,
            image::ColorType::Rgba8,
        )
        .unwrap();
    }
}

#[test]
fn overlapping_traces_can_be_read_by_hovering_without_changing_selection() {
    let mut screen = Screen::new(Mode::Demo, 1036, 502, 1.);
    screen.wait_for(|a| a.model.pending.is_none());
    let c = &mut screen.app.model.channels;
    *c = crate::model::Channels::new(27);
    for _ in 0..500 {
        c.history.push(&[12.5; 27]);
    }
    c.show_all();
    let selection = c.selected.clone();
    let mut renderer = Raster::new(&screen);
    let out = screen.step(vec![]);
    renderer.render(&screen, out);
    let count = |r: &Raster, i: usize| {
        let rgb = selection[i].1.to_array();
        r.pixels.iter().filter(|&&p| p == rgb).count()
    };
    assert!(count(&renderer, 26) > 500, "last selected curve is on top");
    let button = screen.position("data3");
    let out = screen.step(vec![Event::PointerMoved(button)]);
    renderer.render(&screen, out);
    assert!(
        count(&renderer, 2) > 500,
        "hover brings the hidden curve forward"
    );
    assert!(count(&renderer, 26) < 100);
    let out = screen.step(vec![Event::PointerMoved(pos2(645., 222.))]);
    renderer.render(&screen, out);
    assert!(count(&renderer, 26) > 500);
    let out = screen.step(vec![Event::PointerMoved(button)]);
    renderer.render(&screen, out);
    assert!(count(&renderer, 2) > 500);
    let out = screen.step(vec![Event::PointerGone]);
    renderer.render(&screen, out);
    assert!(count(&renderer, 26) > 500);
    assert_eq!(screen.app.model.channels.selected, selection);
}

#[test]
fn fast_renderer_matches_normal_painter_and_respects_selection() {
    for scale in [1., 1.25, 2.] {
        let width = (1040. * scale) as usize;
        let height = (510. * scale) as usize;
        let mut screen = Screen::new(Mode::Demo, width, height, scale);
        let mut reference = Raster::new(&screen);
        let mut actual = Raster::new(&screen);
        screen.app.model.channels = crate::model::Channels::new(24);
        let mut frame = vec![0.; 24];
        for i in 0..2048 {
            demo::stress_frame(i * 241, &mut frame);
            screen.app.model.channels.history.push(&frame);
        }
        screen.app.model.channels.show_all();
        let start = pos2(510., 186.);
        let mut frames = vec![
            vec![],
            vec![],
            vec![Event::PointerMoved(start)],
            vec![Event::PointerButton {
                pos: start,
                button: PointerButton::Primary,
                pressed: true,
                modifiers: Modifiers::NONE,
            }],
        ];
        frames.push(vec![Event::PointerMoved(pos2(785., 280.))]);
        for (i, events) in frames.into_iter().enumerate() {
            let out = screen.frame(events);
            let plot = screen.app.chart.plot_rect().unwrap();
            let base = Scene::prepare(&screen.ctx, out.clone(), None);
            let scene = Scene::prepare(&screen.ctx, out, Some(plot));
            let fast = scene.stats().1;
            assert!(fast, "scale={scale} step={i}");
            reference
                .painter
                .paint(&mut reference.pixels, width, height, base);
            actual
                .painter
                .paint(&mut actual.pixels, width, height, scene);
            let errors = actual
                .pixels
                .iter()
                .zip(&reference.pixels)
                .filter(|(a, b)| a != b)
                .count();
            let first = actual
                .pixels
                .iter()
                .zip(&reference.pixels)
                .enumerate()
                .find(|(_, (a, b))| a != b)
                .map(|(j, (a, b))| (j % width, j / width, *a, *b));
            assert_eq!(errors, 0, "scale={scale} frame={i} first={first:?}");
        }
    }
}

#[test]
#[ignore = "writes inspection PNG files; use a release build"]
fn screenshots() {
    for (mode, width, height, scale, name) in [
        (Mode::Device, 1036, 502, 1., "startup"),
        (Mode::Stress(10), 1280, 690, 1., "stress"),
        (Mode::Stress(24), 1520, 894, 1., "stress24"),
        (Mode::Stress(10), 2072, 1004, 2., "retina"),
    ] {
        let mut screen = Screen::new(mode, width, height, scale);
        let mut renderer = Raster::new(&screen);
        for _ in 0..5 {
            let out = screen.step(vec![]);
            renderer.render(&screen, out);
            if screen.app.model.pending.is_some() {
                thread::sleep(Duration::from_millis(40));
            }
        }
        assert!(screen.app.chart.plot_rect().is_some());
        renderer.save(&screen, name);
        if name == "stress24" {
            let button = screen.position("data4");
            for _ in 0..38 {
                let out = screen.step(vec![Event::PointerMoved(button)]);
                renderer.render(&screen, out);
            }
            renderer.save(&screen, "focus");
        }
        if name == "startup" {
            for label in ["设置", "自动保存间隔"] {
                let pos = screen.position(label);
                for events in [
                    vec![Event::PointerMoved(pos)],
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    }],
                    vec![Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed: false,
                        modifiers: Modifiers::NONE,
                    }],
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                    vec![],
                ] {
                    let out = screen.step(events);
                    renderer.render(&screen, out);
                }
            }
            screen.position("5 分钟");
            renderer.save(&screen, "settings");
        }
    }
}

fn stats(label: &str, mut v: Vec<f64>) {
    v.sort_by(f64::total_cmp);
    println!(
        "  {label:12} P50={:.3} P95={:.3} P99={:.3} max={:.3} ms",
        v[v.len() / 2],
        v[(v.len() * 95).div_ceil(100) - 1],
        v[(v.len() * 99).div_ceil(100) - 1],
        v[v.len() - 1]
    );
}

#[test]
#[ignore = "long software rendering benchmark; use a release build"]
fn full_frame_performance() {
    for (width, height, scale, count, dense) in [
        (1036, 502, 1., 10, false),
        (1920, 1080, 1., 10, false),
        (2072, 1004, 2., 10, false),
        (1036, 502, 1., 24, false),
        (1920, 1080, 1., 24, false),
        (1920, 1080, 1., 24, true),
    ] {
        let mut frame = vec![0.; count];
        let mut screen = Screen::new(
            if dense {
                Mode::Demo
            } else {
                Mode::Stress(count)
            },
            width,
            height,
            scale,
        );
        let mut rng = 0x07c8_15b2_u32;
        let mut noise = |samples: &mut [f64]| {
            for sample in samples {
                rng = rng.wrapping_mul(1664525).wrapping_add(1013904223);
                *sample = 1. + (count as f64 * 2. + 2.) * f64::from(rng) / f64::from(u32::MAX);
            }
        };
        if dense {
            let mut c = crate::model::Channels::new(count);
            for _ in 0..500_000 {
                noise(&mut frame);
                c.history.push(&frame);
            }
            c.show_all();
            screen.app.model.channels = c;
        }
        let mut renderer = Raster::new(&screen);
        let n = screen.app.model.channels.history.allocated_bytes();
        let mut gui = vec![];
        let mut mesh = vec![];
        let mut draw = vec![];
        let mut total = vec![];
        let mut vertices = 0;
        for i in 0..144 {
            let start = Instant::now();
            let history = &mut screen.app.model.channels.history;
            if dense {
                noise(&mut frame);
            } else {
                demo::stress_frame(history.end(), &mut frame);
            }
            history.push(&frame);
            // Alternate smooth zoom and pan, never just redisplay a cached view.
            let size = (0.048 * i as f64).cos().mul_add(0.49, 0.51) * 499_800.;
            let left = (500_000. - size) * (0.5 + (i as f64 * 0.13).sin() * 0.49);
            assert!(
                screen
                    .app
                    .chart
                    .set_view([left, left + size], [0., count as f64 * 2. + 4.])
            );
            let out = screen.frame(vec![Event::PointerMoved(pos2(
                680. + (i % 80) as f32,
                330.,
            ))]);
            let t_gui = start.elapsed().as_secs_f64() * 1e3;
            let scene = Scene::prepare(&screen.ctx, out, screen.app.chart.plot_rect());
            let (nv, fast) = scene.stats();
            let t_mesh = start.elapsed().as_secs_f64() * 1e3;
            renderer
                .painter
                .paint(&mut renderer.pixels, width, height, scene);
            let elapsed = start.elapsed().as_secs_f64() * 1e3;
            if i >= 24 {
                gui.push(t_gui);
                mesh.push(t_mesh - t_gui);
                draw.push(elapsed - t_mesh);
                total.push(elapsed);
                vertices = vertices.max(nv);
                assert!(fast, "fast path not used");
            }
        }
        println!(
            "{width}x{height} scale={scale} full UI, {count}x500000, dense={dense}, history={n} bytes, peak_vertices={vertices}, n={}",
            total.len()
        );
        stats("UI+geometry", gui);
        stats("tessellate", mesh);
        stats("CPU render", draw);
        stats("complete", total);
    }
}
