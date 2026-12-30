use std::sync::Arc;

use egui::{
    Color32, FontFamily, FontId, Galley, Painter, Rect, Stroke, StrokeKind, emath::GuiRounding,
    pos2, vec2,
};

use crate::view::Axis;

const INK: Color32 = Color32::from_gray(90);
const FRAME: Color32 = Color32::from_gray(117);
// Qt points are 1/72" at 96 logical pixels per inch on Windows.
const FONT_SIZE: f32 = 12.0 * 96.0 / 72.0;

pub(super) struct Layout {
    pub plot: Rect,
    bounds: Rect,
    font: FontId,
    y_ticks: Vec<(f32, Option<Arc<Galley>>)>,
}

impl Layout {
    pub fn new(painter: &Painter, bounds: Rect, y: Axis, min_gutter: f32) -> Self {
        let (font, line_height) = painter.fonts_mut(|fonts| {
            let mut family = FontFamily::Name("axis".into());
            if !fonts.definitions().families.contains_key(&family) {
                family = FontFamily::Proportional;
            }
            let font = FontId::new(FONT_SIZE, family);
            let height = fonts.row_height(&font);
            (font, height)
        });
        let ppp = painter.pixels_per_point();
        let mut plot = Rect::from_min_max(
            bounds.min + vec2(0.0, 6.0),
            bounds.max - vec2(6.0, line_height + 7.0),
        )
        .round_to_pixels(ppp);
        let ticks = Ticks::new(y, plot.height(), (line_height * 2.2).max(36.0));
        let mut gutter = min_gutter.max(35.0);
        let mut y_ticks = Vec::new();
        for (fraction, value, major) in ticks.positions(y) {
            let label = major.then(|| {
                let galley = painter.layout_no_wrap(ticks.text(value), font.clone(), INK);
                gutter = gutter.max(galley.size().x + 10.0);
                galley
            });
            y_ticks.push((plot.bottom() - plot.height() * fraction, label));
        }
        plot.min.x = (bounds.left() + gutter.min(bounds.width() * 0.6)).round_to_pixels(ppp);
        Self {
            plot,
            bounds,
            font,
            y_ticks,
        }
    }

    pub fn paint(self, painter: &Painter, x: Axis) {
        let plot = self.plot;
        let stroke = Stroke::new(1.0 / painter.pixels_per_point(), FRAME);
        painter.rect_stroke(plot, 0, stroke, StrokeKind::Inside);
        let mut previous = self.bounds.bottom();
        for (y, label) in self.y_ticks {
            let length = if label.is_some() { 5.0 } else { 2.5 };
            painter.line_segment(
                [pos2(plot.left(), y), pos2(plot.left() + length, y)],
                stroke,
            );
            if let Some(label) = label {
                let size = label.size();
                let top = (y - size.y * 0.5).max(self.bounds.top());
                let left = plot.left() - 6.0 - size.x;
                if left >= self.bounds.left() && top + size.y <= previous {
                    painter.galley(pos2(left, top), label, INK);
                    previous = top - 2.0;
                }
            }
        }

        let ticks = Ticks::new(x, plot.width(), 65.0);
        let mut next_left = plot.left() - 2.0;
        for (fraction, value, major) in ticks.positions(x) {
            let x = plot.left() + plot.width() * fraction;
            let length = if major { 5.0 } else { 2.5 };
            painter.line_segment(
                [pos2(x, plot.bottom()), pos2(x, plot.bottom() - length)],
                stroke,
            );
            if major {
                let label = painter.layout_no_wrap(ticks.text(value), self.font.clone(), INK);
                let w = label.size().x;
                let left = (x - w * 0.5)
                    .min(self.bounds.right() - w - 1.0)
                    .max(plot.left() - 2.0);
                if left >= next_left && left + w <= self.bounds.right() {
                    painter.galley(pos2(left, plot.bottom() + 4.0), label, INK);
                    next_left = left + w + 6.0;
                }
            }
        }
    }
}

struct Ticks {
    step: f64,
    power: i32,
    divisions: usize,
    count: usize,
}

impl Ticks {
    fn new(range: Axis, pixels: f32, spacing: f32) -> Self {
        let count = (pixels / spacing).round().clamp(2.0, 100.0) as usize;
        let raw = if (range.1 - range.0).is_finite() {
            (range.1 - range.0) / count as f64
        } else {
            range.1 / count as f64 - range.0 / count as f64
        };
        let power = raw.log10().floor().max(-323.0) as i32;
        let unit = 10.0f64.powf(power as f64);
        let (factor, divisions) = match raw / unit {
            n if n <= 1.0 => (1.0, 5),
            n if n <= 2.0 => (2.0, 4),
            n if n <= 5.0 => (5.0, 5),
            _ => (10.0, 5),
        };
        Self {
            step: (factor * unit).min(f64::MAX),
            power: power + i32::from(factor == 10.0),
            divisions,
            count,
        }
    }

    /// Use a fixed iteration budget even at the limits of floating-point
    /// precision, where repeatedly adding a tick step might never advance.
    fn positions(&self, range: Axis) -> impl Iterator<Item = (f32, f64, bool)> + '_ {
        let first = (range.0 / self.step).floor();
        (0..=(self.count + 2) * self.divisions).filter_map(move |i| {
            let offset = i % self.divisions;
            let index = first + (i / self.divisions) as f64 + offset as f64 / self.divisions as f64;
            let value = index * self.step;
            (range.0..=range.1)
                .contains(&value)
                .then(|| (range.fraction(value) as f32, value, offset == 0))
        })
    }

    fn text(&self, value: f64) -> String {
        if value == 0.0 {
            return "0".to_owned();
        }
        if value.abs() >= 1e6 || value.abs() < 1e-3 || self.power < -6 {
            // Choose precision from the step, not a fixed number of digits.
            // Nearby ticks at a large DC offset must remain distinguishable.
            let magnitude = (value.abs().log10() + 1e-12).floor() as i32;
            let decimals = (magnitude - self.power).clamp(0, 16) as usize;
            format!("{value:.decimals$e}")
        } else {
            let decimals = (-self.power).max(0) as usize;
            format!("{value:.decimals$}")
        }
    }
}
