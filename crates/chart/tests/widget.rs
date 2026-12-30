//! Replay real egui input through the public widget, without a display server.
use std::sync::Arc;

use chart::Chart;
use egui::{
    CentralPanel, Color32, Context, Event, FontDefinitions, FontFamily, Frame, FullOutput, Key,
    Mesh, Modifiers, MouseWheelUnit, PointerButton, Pos2, RawInput, Rect, Shape, Vec2, vec2,
};
use history::History;

struct Scene {
    ctx: Context,
    chart: Chart,
    history: History,
    visible: Vec<(usize, Color32)>,
    size: Vec2,
    ppp: f32,
}

impl Scene {
    fn new() -> Self {
        let ctx = Context::default();
        let mut fonts = FontDefinitions::default();
        let regular = fonts.families[&FontFamily::Proportional].clone();
        fonts
            .families
            .insert(FontFamily::Name("axis".into()), regular);
        ctx.set_fonts(fonts);
        Self {
            ctx,
            chart: Chart::default(),
            history: History::new(1, 500_000),
            visible: vec![(0, Color32::BLUE)],
            size: vec2(720.0, 420.0),
            ppp: 1.0,
        }
    }

    fn frame(&mut self, events: Vec<Event>) -> FullOutput {
        let mut input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            events,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&input.viewport_id)
            .unwrap()
            .native_pixels_per_point = Some(self.ppp);
        self.ctx.run(input, |ctx| {
            CentralPanel::default().frame(Frame::NONE).show(ctx, |ui| {
                self.chart.show(ui, &self.history, &self.visible);
            });
        })
    }

    fn plot(&self) -> Rect {
        self.chart.plot_rect().unwrap()
    }

    fn data_at(&self, pos: Pos2) -> [f64; 2] {
        let (x, y) = self.chart.view();
        let r = self.plot();
        [
            x[0] + (x[1] - x[0]) * f64::from(pos.x - r.left()) / f64::from(r.width()),
            y[0] + (y[1] - y[0]) * f64::from(r.bottom() - pos.y) / f64::from(r.height()),
        ]
    }

    fn drag(&mut self, button: PointerButton, a: Pos2, b: Pos2) {
        self.frame(vec![Event::PointerMoved(a), pointer(a, button, true)]);
        self.frame(vec![Event::PointerMoved(b)]);
        self.frame(vec![pointer(b, button, false)]);
    }
}

fn pointer(pos: Pos2, button: PointerButton, pressed: bool) -> Event {
    Event::PointerButton {
        pos,
        button,
        pressed,
        modifiers: Modifiers::NONE,
    }
}

fn mesh(out: &FullOutput) -> Option<&Arc<Mesh>> {
    out.shapes.iter().find_map(|s| match &s.shape {
        Shape::Mesh(mesh) => Some(mesh),
        _ => None,
    })
}

fn wheel(delta: f32) -> Event {
    Event::MouseWheel {
        unit: MouseWheelUnit::Point,
        delta: vec2(0.0, delta),
        modifiers: Modifiers::NONE,
    }
}

#[test]
fn empty_single_constant_and_replaced_histories() {
    let mut s = Scene::new();
    assert!(mesh(&s.frame(vec![])).is_none());
    assert_eq!(s.chart.view(), ([0.0, 1.0], [0.0, 1.0]));
    s.history.push(&[0.0]);
    let one = s.frame(vec![]);
    assert!(mesh(&one).unwrap().calc_bounds().is_positive());
    let (_, [lo, hi]) = s.chart.view();
    assert!(lo < 0.0 && hi > 0.0);
    s.history.push(&[0.0]);
    s.chart.set_view([0.0, 1.0], [-1.0, 1.0]);
    let original = s.frame(vec![]);
    let line = mesh(&original).unwrap();
    assert_eq!(line.vertices.len(), 4);
    assert_eq!(line.calc_bounds().height(), 2.0);
    assert!(Arc::ptr_eq(line, mesh(&s.frame(vec![])).unwrap()));

    // Same duration, size and viewport but a different capture session.
    s.history = History::new(1, 500_000);
    s.history.push(&[0.9]);
    s.history.push(&[0.9]);
    let other = s.frame(vec![]);
    assert!(mesh(&other).unwrap().calc_bounds().bottom() < line.calc_bounds().top());
    s.visible.clear();
    assert!(mesh(&s.frame(vec![])).is_none());
    s.visible.push((0, Color32::RED));
    let red = s.frame(vec![]);
    assert!(
        mesh(&red)
            .unwrap()
            .vertices
            .iter()
            .all(|v| v.color == Color32::RED)
    );
}

#[test]
fn wheel_and_pinch_lock_pointer_and_respect_axis_gutters() {
    let mut s = Scene::new();
    s.frame(vec![]);
    let focus = s.plot().lerp_inside(vec2(0.29, 0.74));
    let data = s.data_at(focus);
    for event in [wheel(5.0), Event::Zoom(2.0), Event::Zoom(10.0)] {
        let ([a, b], [c, d]) = s.chart.view();
        s.frame(vec![Event::PointerMoved(focus), event]);
        let ([e, f], [g, h]) = s.chart.view();
        assert!(f - e < b - a && h - g < d - c);
        let after = s.data_at(focus);
        assert!((data[0] - after[0]).abs() < 1e-7 && (data[1] - after[1]).abs() < 1e-7);
    }
    let pos = s.plot().center_bottom() + vec2(0.0, 6.0);
    let (x0, y0) = s.chart.view();
    s.frame(vec![Event::PointerMoved(pos), wheel(5.0)]);
    let (x1, y1) = s.chart.view();
    assert_ne!(x0, x1);
    assert_eq!(y0, y1);
    let pos = s.plot().left_center() - vec2(10.0, 0.0);
    s.frame(vec![Event::PointerMoved(pos), wheel(-6.0)]);
    let (x2, y2) = s.chart.view();
    assert_eq!(x1, x2);
    assert_ne!(y1, y2);
}

#[test]
fn rectangle_pan_manual_hold_and_double_click_restore() {
    let mut s = Scene::new();
    s.frame(vec![]);
    let r = s.plot();
    let a = r.lerp_inside(vec2(0.25, 0.25));
    let b = r.lerp_inside(vec2(0.75, 0.75));
    s.drag(PointerButton::Primary, b, a);
    assert_eq!(s.chart.view(), ([0.25, 0.75], [0.25, 0.75]));
    assert!(!s.chart.is_auto());
    s.drag(PointerButton::Middle, a, b);
    let manual = s.chart.view();
    assert!(manual.0[0] < 0.25 && manual.1[0] > 0.25);
    s.history.push(&[3000.0]);
    s.frame(vec![]);
    assert_eq!(manual, s.chart.view());
    for _ in 0..2 {
        s.frame(vec![
            Event::PointerMoved(a),
            pointer(a, PointerButton::Primary, true),
        ]);
        s.frame(vec![pointer(a, PointerButton::Primary, false)]);
    }
    assert!(s.chart.is_auto());
    let ([x0, x1], [y0, y1]) = s.chart.view();
    assert!(x0 < 0.0 && x1 > 1.0 && y0 < 0.0 && y1 > 3000.0);
}

#[test]
fn right_drag_scales_independently_and_escape_cancels_pan() {
    let mut s = Scene::new();
    s.frame(vec![]);
    let a = s.plot().center();
    let b = a + vec2(50.0, 35.0);
    s.drag(PointerButton::Secondary, a, b);
    let manual @ ([x0, x1], [y0, y1]) = s.chart.view();
    assert!(x1 - x0 < 1.0 && y1 - y0 > 1.0);
    s.frame(vec![
        Event::PointerMoved(a),
        pointer(a, PointerButton::Middle, true),
    ]);
    s.frame(vec![Event::PointerMoved(b)]);
    assert_ne!(manual, s.chart.view());
    s.frame(vec![Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    s.frame(vec![pointer(b, PointerButton::Middle, false)]);
    assert_eq!(manual, s.chart.view());
}

#[test]
fn viewport_between_samples_with_extreme_offscreen_endpoints() {
    let mut s = Scene::new();
    s.history.push(&[f64::MIN]);
    s.history.push(&[f64::MAX]);
    s.chart.set_view([0.25, 0.75], [-1.0, 1.0]);
    let out = s.frame(vec![]);
    let r = mesh(&out).unwrap().calc_bounds();
    assert_eq!(r.y_range(), s.plot().y_range());
    assert!((r.center().x - s.plot().center().x).abs() <= 1.0);
    assert!(r.width() <= 3.0);
    for x in [[-1.0, -0.1], [1.1, 1.3], [1e200, 2e200]] {
        assert!(s.chart.set_view(x, [-1.0, 1.0]));
        assert!(mesh(&s.frame(vec![])).is_none());
    }
    let before = s.chart.view();
    for bad in [
        [f64::NAN, 0.0],
        [0.0, f64::INFINITY],
        [2.0, 1.0],
        [1.0, 1.0],
    ] {
        assert!(!s.chart.set_view([0.0, 1.0], bad));
        assert_eq!(before, s.chart.view());
    }
}

#[test]
fn axis_labels_are_numeric_separate_and_inside_the_widget_at_fractional_dpi() {
    for ppp in [1.0, 1.25, 1.5, 2.0] {
        let mut s = Scene::new();
        s.ppp = ppp;
        for y in [
            [0.0, 1.0],
            [-1.3e-17, 2.4e-17],
            [1e12, 1e12 + 32.0],
            [f64::MIN, f64::MAX],
        ] {
            s.chart.set_view([4.999e5, 5e5], y);
            let out = s.frame(vec![]);
            let mut labels = Vec::new();
            for clipped in &out.shapes {
                if let Shape::Text(label) = &clipped.shape {
                    let font = &label.galley.job.sections[0].format.font_id;
                    assert_eq!(font.family, FontFamily::Name("axis".into()));
                    assert_eq!(font.size, 16.0);
                    assert!(label.galley.text().parse::<f64>().unwrap().is_finite());
                    let bounds = label.galley.rect.translate(label.pos.to_vec2());
                    assert!(Rect::from_min_size(Pos2::ZERO, s.size).contains_rect(bounds));
                    assert!(bounds.right() < s.plot().left() || bounds.top() > s.plot().bottom());
                    assert!(!labels.iter().any(|&r| bounds.intersects(r)));
                    labels.push(bounds);
                }
            }
            assert!(labels.len() >= 5);
            for primitive in s.ctx.tessellate(out.shapes, out.pixels_per_point) {
                if let egui::epaint::Primitive::Mesh(m) = primitive.primitive {
                    assert!(m.is_valid());
                    assert!(m.vertices.iter().all(|v| v.pos.is_finite()));
                }
            }
        }
    }
}

#[test]
fn bounded_geometry_retains_spikes_and_ignores_hidden_channels() {
    let mut s = Scene::new();
    s.history = History::new(2, 20_000);
    for i in 0..35_000 {
        let v = match i {
            0 => 1000.0, // expired
            32_000 => 10.0,
            32_001 => -10.0,
            _ => 0.0,
        };
        s.history.push(&[v, -1e30]);
    }
    let out = s.frame(vec![]);
    let ([x0, x1], [y0, y1]) = s.chart.view();
    assert!(x0 > 12_000.0 && x0 < 15_000.0 && x1 > 35_000.0);
    assert!(y0 > -12.0 && y0 < -10.0 && y1 > 10.0 && y1 < 12.0);
    let curve = mesh(&out).unwrap();
    assert!(curve.vertices.len() <= 4 * s.plot().width() as usize);
    assert!(curve.calc_bounds().height() >= s.plot().height() * 0.9);
    let expected_x = s.plot().left() + ((32_000.0 - x0) / (x1 - x0)) as f32 * s.plot().width();
    let peak = curve
        .vertices
        .iter()
        .min_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
        .unwrap();
    assert!((peak.pos.x - expected_x).abs() <= 2.0);
}

#[test]
fn context_menu_restores_auto_fit() {
    let mut s = Scene::new();
    s.chart.set_view([-90.0, 20.0], [-7.0, 4.0]);
    s.frame(vec![]);
    let center = s.plot().center();
    s.drag(PointerButton::Secondary, center, center);
    let out = s.frame(vec![]);
    let reset = out
        .shapes
        .iter()
        .find_map(|shape| match &shape.shape {
            Shape::Text(t) if t.galley.text() == "恢复自动范围" => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
        .expect("context menu should contain the reset command");
    s.drag(PointerButton::Primary, reset, reset);
    assert!(s.chart.is_auto());
    assert_eq!(s.chart.view(), ([0.0, 1.0], [0.0, 1.0]));
}

#[test]
fn ten_full_channels_stay_within_physical_column_budget() {
    stress::<10>();
}

#[test]
fn twenty_four_full_channels_keep_all_colors_during_continuous_pan_and_zoom() {
    stress::<24>();
}

fn stress<const N: usize>() {
    let mut s = Scene::new();
    s.size = vec2(1920.0, 1080.0);
    s.visible = (0..N)
        .map(|i| (i, Color32::from_rgb((i * 7) as u8, 80, 200)))
        .collect();
    s.history = History::new(N, 500_000);
    for i in 0..500_000 {
        let frame: [f64; N] = std::array::from_fn(|channel| {
            let t = f64::from(i) * 0.003 * (channel + 1) as f64;
            t.sin() + (9.12 * t).cos() * 0.08 + channel as f64 * 1.5
        });
        s.history.push(&frame);
    }
    let mut times = Vec::new();
    let mut geometry = Vec::new();
    let warmup = if cfg!(debug_assertions) { 0 } else { 12 };
    let frames = if cfg!(debug_assertions) { 3 } else { 120 };
    let colors: Vec<_> = s.visible.iter().map(|&(_, c)| c).collect();
    for i in 0..frames + warmup {
        let width = if N == 10 {
            [499_999.0, 88_000.0, 320.0][i % 3] - i as f64
        } else {
            ((i as f64 * 0.05).cos() * 0.49 + 0.51) * 499_900.0
        };
        let left = (499_999.0 - width) * (0.5 + (i as f64 * 0.14).sin() * 0.49);
        s.chart
            .set_view([left, left + width], [-1.5, N as f64 * 1.5]);
        let start = std::time::Instant::now();
        let out = s.frame(vec![]);
        let build = start.elapsed();
        let curve = mesh(&out).unwrap();
        assert!(curve.vertices.len() <= 4 * N * s.plot().width() as usize);
        if i == warmup {
            let mut drawn = curve.vertices.iter().map(|v| v.color).collect::<Vec<_>>();
            drawn.dedup();
            assert_eq!(drawn, colors, "visible channels lost or reordered");
        }
        std::hint::black_box(s.ctx.tessellate(out.shapes, out.pixels_per_point));
        if i >= warmup {
            times.push(start.elapsed());
            geometry.push(build);
        }
    }
    if !cfg!(debug_assertions) {
        for (label, values) in [("widget", geometry), ("widget + tessellation", times)] {
            let mut values = values;
            values.sort_unstable();
            eprintln!(
                "{N} × 500k, 1920 × 1080, {frames} changing views, {label}: p50 {:?}, p95 {:?}, max {:?}",
                values[frames / 2],
                values[(frames * 95).div_ceil(100) - 1],
                values[frames - 1]
            );
        }
    }
}

#[test]
fn residual_wheel_motion_keeps_original_focus_and_stops_on_reset() {
    let mut s = Scene::new();
    s.frame(vec![]);
    let start = s.plot().lerp_inside(vec2(0.7, 0.2));
    let fixed = s.data_at(start);
    let wheel = Event::MouseWheel {
        unit: MouseWheelUnit::Line,
        delta: vec2(0.0, 4.0),
        modifiers: Modifiers::NONE,
    };
    s.frame(vec![Event::PointerMoved(start), wheel]);
    let after_first = s.chart.view();
    s.frame(vec![Event::PointerMoved(s.plot().center())]);
    assert_ne!(s.chart.view(), after_first);
    let after = s.data_at(start);
    assert!((fixed[0] - after[0]).abs() < 1e-7 && (fixed[1] - after[1]).abs() < 1e-7);
    s.chart.reset();
    s.frame(vec![]);
    assert!(s.chart.is_auto());
    assert_eq!(s.chart.view(), ([0.0, 1.0], [0.0, 1.0]));
}

#[test]
fn fitting_extreme_negative_values_does_not_overflow_the_upper_padding() {
    let mut s = Scene::new();
    s.history.push(&[f64::MIN]);
    s.history.push(&[0.0]);
    s.frame(vec![]);
    let (_, [lo, hi]) = s.chart.view();
    assert_eq!(lo, f64::MIN);
    assert!(hi > 0.0 && hi < 0.11 * f64::MAX);
}

#[test]
fn y_clipping_retains_only_the_part_of_a_stroke_inside_the_plot() {
    let mut s = Scene::new();
    s.chart.set_view([0.0, 1.0], [0.0, 1.0]);
    s.frame(vec![]);
    let margin = 0.25 / f64::from(s.plot().height());
    s.history.push(&[1.0 + margin]);
    s.history.push(&[1.0 + margin]);
    let out = s.frame(vec![]);
    let r = mesh(&out).unwrap().calc_bounds();
    assert_eq!(r.top(), s.plot().top());
    assert_eq!(r.height(), 1.0);
    s.chart.set_view([0.0, 1.0], [0.0, 0.9]);
    assert!(mesh(&s.frame(vec![])).is_none());
}

#[test]
fn cancelled_auto_drag_immediately_fits_samples_received_during_drag() {
    let mut s = Scene::new();
    s.frame(vec![]);
    let a = s.plot().center();
    s.frame(vec![
        Event::PointerMoved(a),
        pointer(a, PointerButton::Primary, true),
    ]);
    let b = a + vec2(15.0, 40.0);
    s.frame(vec![Event::PointerMoved(b)]);
    s.history.push(&[8.0]);
    s.frame(vec![Event::PointerMoved(b + vec2(5.0, 4.0))]);
    assert_eq!(s.chart.view().1, [0.0, 1.0]);
    s.frame(vec![Event::Key {
        key: Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }]);
    assert!(s.chart.is_auto());
    assert!(s.chart.view().1[1] > 8.0);
}

#[test]
fn sixty_four_channels_keep_every_spike_and_the_requested_draw_order() {
    let mut s = Scene::new();
    s.history = History::new(64, 12_000);
    s.visible = (0..64)
        .rev()
        .map(|i| (i, Color32::from_rgb(i as u8, 100, 123)))
        .collect();
    for i in 0..12_000 {
        let frame: [f64; 64] = std::array::from_fn(|channel| {
            if i == 200 + channel * 175 {
                5.0 + 0.01 * channel as f64
            } else {
                0.0
            }
        });
        s.history.push(&frame);
    }
    s.chart.set_view([0.0, 12_000.0], [-1.0, 6.0]);
    let out = s.frame(vec![]);
    let mut vertices = mesh(&out).unwrap().vertices.as_slice();
    let plot = s.plot();
    for &(channel, color) in &s.visible {
        let count = vertices.iter().take_while(|v| v.color == color).count();
        let peak = vertices[..count]
            .iter()
            .min_by(|a, b| a.pos.y.total_cmp(&b.pos.y))
            .expect("missing channel");
        let x = plot.left() + plot.width() * (200 + channel * 175) as f32 / 12_000.0;
        let y = plot.top() + plot.height() * (1.0 - 0.01 * channel as f32) / 7.0;
        assert!((peak.pos.x - x).abs() <= 2.0 && (peak.pos.y - y).abs() <= 2.0);
        vertices = &vertices[count..];
    }
    assert!(vertices.is_empty());
}
