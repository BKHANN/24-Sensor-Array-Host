use egui::{Color32, Pos2, Rect, Vec2};
use history::History;

/// Finite, strictly increasing data coordinates. All screen transforms stay in
/// f64 until after subtracting the origin (important after long acquisitions).
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Axis(pub f64, pub f64);

impl Default for Axis {
    fn default() -> Self {
        Self(0.0, 1.0)
    }
}

impl Axis {
    pub fn valid(self) -> bool {
        self.0.is_finite() && self.1.is_finite() && self.0 < self.1
    }

    pub fn fraction(self, v: f64) -> f64 {
        let d = self.1 - self.0;
        let offset = v - self.0;
        if d.is_finite() && offset.is_finite() {
            offset / d
        } else {
            // A finite measurement at each end can still have an infinite span.
            (0.5 * v - 0.5 * self.0) / (0.5 * self.1 - 0.5 * self.0)
        }
    }

    pub fn at(self, t: f64) -> f64 {
        lerp(self.0, self.1, t)
    }

    fn padded(self, length: f32) -> Self {
        if self.0 == self.1 {
            return Self(self.0 - 0.5, self.1 + 0.5);
        }
        let pad = (length as f64).sqrt().recip().clamp(0.02, 0.1);
        Self(
            self.at(-pad).max(f64::MIN),
            self.at(1.0 + pad).min(f64::MAX),
        )
    }

    // Stop zooming before adjacent tick values round to the same f64.
    fn checked(self, candidate: Self) -> Self {
        let resolution = candidate.0.abs().max(candidate.1.abs()) * (64.0 * f64::EPSILON);
        if candidate.valid() && candidate.1 - candidate.0 >= resolution {
            candidate
        } else {
            self
        }
    }

    fn zoom(self, fraction: f64, scale: f64) -> Self {
        if scale == 1.0 {
            return self;
        }
        let c = self.at(fraction);
        self.checked(Self(lerp(c, self.0, scale), lerp(c, self.1, scale)))
    }

    fn pan(self, fraction: f64) -> Self {
        self.checked(Self(self.at(fraction), self.at(1.0 + fraction)))
    }
}

pub(super) fn lerp(a: f64, b: f64, t: f64) -> f64 {
    if t == 0.0 {
        a
    } else if t == 1.0 {
        b
    } else if !(b - a).is_finite() {
        a * (1.0 - t) + b * t
    } else if t < 0.5 {
        a + (b - a) * t
    } else {
        // Work from the closer endpoint. This also avoids overflowing a
        // large negative range when fitting the padding beyond its right end.
        b + (a - b) * (1.0 - t)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct View {
    pub x: Axis,
    pub y: Axis,
}

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Axes {
    Both,
    X,
    Y,
}

impl Axes {
    pub fn at(rect: Rect, pos: Pos2) -> Self {
        if pos.x <= rect.left() || pos.x >= rect.right() {
            Self::Y
        } else if pos.y >= rect.bottom() || pos.y <= rect.top() {
            Self::X
        } else {
            Self::Both
        }
    }
}

impl View {
    pub fn fit(history: &History, visible: &[(usize, Color32)], size: Vec2) -> Self {
        if history.is_empty() {
            return Self::default();
        }
        // unipygraph refreshes with an extra (next_index, 0) item. Include its
        // bounds, but never draw a spurious segment to or from that position.
        let range = history.start()..history.end();
        let mut y = Axis(0.0, 0.0);
        for &(channel, _) in visible {
            if let Some((lo, hi)) = history.extrema(channel, range.clone()) {
                y = Axis(y.0.min(lo), y.1.max(hi));
            }
        }
        Self {
            x: Axis(range.start as f64, range.end as f64).padded(size.x),
            y: y.padded(size.y),
        }
    }

    pub fn zoom(self, plot: Rect, axes: Axes, focus: Pos2, sx: f64, sy: f64) -> Self {
        let mut view = self;
        if axes != Axes::Y {
            view.x = self.x.zoom(x_fraction(plot, focus.x), sx);
        }
        if axes != Axes::X {
            view.y = self.y.zoom(y_fraction(plot, focus.y), sy);
        }
        view
    }

    pub fn pan(self, plot: Rect, axes: Axes, delta: Vec2) -> Self {
        let mut view = self;
        if axes != Axes::Y {
            view.x = self.x.pan(-f64::from(delta.x) / f64::from(plot.width()));
        }
        if axes != Axes::X {
            view.y = self.y.pan(f64::from(delta.y) / f64::from(plot.height()));
        }
        view
    }

    pub fn selection(self, plot: Rect, area: Rect) -> Option<Self> {
        let area = area.intersect(plot);
        if area.width() < 4.0 || area.height() < 4.0 {
            return None;
        }
        let x = Axis(
            self.x.at(x_fraction(plot, area.left())),
            self.x.at(x_fraction(plot, area.right())),
        );
        let y = Axis(
            self.y.at(y_fraction(plot, area.bottom())),
            self.y.at(y_fraction(plot, area.top())),
        );
        (x.valid() && y.valid()).then_some(Self { x, y })
    }
}

fn x_fraction(plot: Rect, x: f32) -> f64 {
    f64::from(x - plot.left()) / f64::from(plot.width())
}

fn y_fraction(plot: Rect, y: f32) -> f64 {
    f64::from(plot.bottom() - y) / f64::from(plot.height())
}
