//! Opaque, unaliased two-point strokes, matching the original OpenGL view.
//!
//! Each trace is a continuous function of x. Its round stroke intersects a
//! vertical pixel line in a single interval, even when a bucket contains many
//! reversals. Accumulate these intervals in screen space and send at most one
//! solid quad per physical column and channel to egui. This avoids tessellating
//! tall, nearly vertical paths into hundreds of thousands of blended triangles.

use std::{ops::Range, sync::Arc};

use egui::{Color32, Mesh, Painter, Rect, Shape, pos2};
use history::History;

use crate::view::{Axis, View, lerp};

#[derive(Clone, Copy, PartialEq)]
struct Key {
    history: u64,
    end: u64,
    plot: Rect,
    view: View,
    ppp: f32,
}

#[derive(Default)]
pub(super) struct Curves {
    key: Option<Key>,
    visible: Vec<(usize, Color32)>,
    mesh: Arc<Mesh>,
    samples: Vec<[f64; 2]>,
    edge: Vec<[f64; 2]>,
    columns: Vec<Span>,
}

impl Curves {
    pub fn paint(
        &mut self,
        painter: &Painter,
        plot: Rect,
        view: View,
        history: &History,
        visible: &[(usize, Color32)],
    ) {
        if visible.is_empty() || history.is_empty() {
            return;
        }
        let ppp = painter.pixels_per_point();
        let key = Key {
            history: history.id(),
            end: history.end(),
            plot,
            view,
            ppp,
        };
        if self.key != Some(key) || self.visible != visible {
            self.key = Some(key);
            self.visible.clear();
            self.visible.extend_from_slice(visible);
            self.build(history, key);
        }
        if !self.mesh.is_empty() {
            painter
                .with_clip_rect(plot)
                .add(Shape::Mesh(self.mesh.clone()));
        }
    }

    fn build(&mut self, history: &History, key: Key) {
        // Egui normally released the previous frame by now. If a renderer still
        // holds it, allocate a new mesh without cloning the obsolete geometry.
        if Arc::get_mut(&mut self.mesh).is_none() {
            self.mesh = Arc::default();
        }
        let mesh = Arc::get_mut(&mut self.mesh).unwrap();
        // epaint 0.33's Mesh::clear also replaces its vertex vector.
        mesh.vertices.clear();
        mesh.indices.clear();
        let Key {
            plot, view, ppp, ..
        } = key;
        let x = view.x;
        let start = history.start().max(x.0.floor() as u64);
        let end = history.end().min((x.1.ceil() as u64).saturating_add(1));
        if end <= start || x.1 < start as f64 || x.0 > (end - 1) as f64 {
            return;
        }
        let width = (plot.width() * ppp).round() as usize;
        let height = (plot.height() * ppp).round();
        // Keep just the two samples bracketing the viewport edges. Don't
        // spend the blank part of a partially offscreen trace on extra buckets.
        let coverage = x.fraction((end - 1) as f64).min(1.0) - x.fraction(start as f64).max(0.0);
        let buckets = (coverage * width as f64).ceil().max(1.0) as usize;

        self.columns.resize(width, Span::EMPTY);
        let mut raster = Raster {
            columns: &mut self.columns,
            height,
            radius: ppp,
        };
        // The range index can reject entire channels after vertical zoom.
        // Include a stroke radius to retain partly visible edge pixels.
        let pad = f64::from(ppp / height);
        let y = view.y;
        let clip = Axis(y.at(-pad).max(f64::MIN), y.at(1.0 + pad).min(f64::MAX));
        for &(channel, color) in &self.visible {
            let Some((lo, hi)) = history.extrema(channel, start..end) else {
                continue;
            };
            if hi < clip.0 || lo > clip.1 {
                continue;
            }
            sample(
                history,
                channel,
                start..end,
                buckets,
                &mut self.samples,
                &mut self.edge,
            );
            if self.samples.is_empty() {
                continue;
            }
            raster.columns.fill(Span::EMPTY);
            raster.trace(view, &mut self.samples, clip, lo >= y.0 && hi <= y.1);
            raster.emit(mesh, plot, color);
        }
    }
}

// For dense traces, align full buckets to History's 16-sample summary blocks.
// Round down to keep every bucket at most one physical column wide. At 128+
// samples per column this needs at most 1/8 more temporary buckets and two
// partial edge buckets. A shifted ring origin only affects performance.
fn sample(
    history: &History,
    channel: usize,
    window: Range<u64>,
    columns: usize,
    out: &mut Vec<[f64; 2]>,
    edge: &mut Vec<[f64; 2]>,
) {
    let step = ((window.end - window.start) / columns as u64 / 16) * 16;
    if step < 128 || columns < 2 {
        history.points(channel, window, columns, out);
        return;
    }
    let first = window.start.next_multiple_of(16);
    let count = (window.end - first) / step;
    let last = first + count * step;
    history.points(channel, first..last, count as usize, out);
    if first != window.start {
        history.points(channel, window.start..first, 1, edge);
        out.extend_from_slice(edge);
        out.rotate_right(edge.len());
    }
    if last != window.end {
        history.points(channel, last..window.end, 1, edge);
        out.extend_from_slice(edge);
    }
}

#[derive(Clone, Copy)]
struct Span {
    top: f32,
    bottom: f32,
}

impl Span {
    const EMPTY: Self = Self {
        top: f32::INFINITY,
        bottom: f32::NEG_INFINITY,
    };
}

struct Raster<'a> {
    columns: &'a mut [Span],
    height: f32,
    radius: f32, // 1 logical point in physical pixels
}

impl Raster<'_> {
    fn trace(&mut self, view: View, points: &mut [[f64; 2]], clip: Axis, inside: bool) {
        let View { x, y } = view;
        let n = points.len();
        if n >= 2 {
            // Interpolate the intersections. Simply clamping a coordinate
            // would move steep edges when zoomed between two samples.
            if points[0][0] < x.0 {
                points[0] = at_x(points[0], points[1], x.0);
            }
            if points[n - 1][0] > x.1 {
                points[n - 1] = at_x(points[n - 2], points[n - 1], x.1);
            }
        }
        let width = self.columns.len() as f32;
        let height = self.height;
        // Most traces fit fully in the viewport. Transform each endpoint
        // just once and skip per-segment clipping and range divisions.
        let sx = f64::from(width) / (x.1 - x.0);
        let sy = f64::from(height) / (y.1 - y.0);
        if inside && n >= 2 && sx.is_normal() && sy.is_normal() {
            let project = |[u, v]: [f64; 2]| (((u - x.0) * sx) as f32, ((y.1 - v) * sy) as f32);
            let mut prev = project(points[0]);
            self.cap(prev.0, prev.1);
            for &point in &points[1..] {
                let p = project(point);
                self.edges(prev.0, prev.1, p.0, p.1);
                self.cap(p.0, p.1);
                prev = p;
            }
            return;
        }
        let project_y = |value| (1.0 - y.fraction(value)) as f32 * height;
        let mut px = x.fraction(points[0][0]) as f32 * width;
        let mut v = points[0][1];
        if n == 1 && (clip.0..=clip.1).contains(&v) {
            let py = project_y(v);
            self.line(px, py, px, py);
            return;
        }
        for &[next_x, next_v] in &points[1..] {
            let next_px = x.fraction(next_x) as f32 * width;
            if !(v < clip.0 && next_v < clip.0 || v > clip.1 && next_v > clip.1) {
                // Clip in data space before conversion to f32. An off-screen
                // reading may be many orders of magnitude larger than the plot.
                let clipped_x = |value: f64, original| {
                    if value >= clip.0 && value <= clip.1 {
                        original
                    } else {
                        let t = Axis(v, next_v).fraction(value.clamp(clip.0, clip.1));
                        px + (next_px - px) * t as f32
                    }
                };
                self.line(
                    clipped_x(v, px),
                    project_y(v.clamp(clip.0, clip.1)),
                    clipped_x(next_v, next_px),
                    project_y(next_v.clamp(clip.0, clip.1)),
                );
            }
            px = next_px;
            v = next_v;
        }
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        self.cap(x0, y0);
        self.edges(x0, y0, x1, y1);
        self.cap(x1, y1);
    }

    // Each vertex is shared by two consecutive strokes. Evaluate its round
    // cap only once, independent of how steep the incident segments are.
    fn cap(&mut self, x: f32, y: f32) {
        let r = self.radius;
        let start = ((x - r + 0.5) as usize).min(self.columns.len());
        let end = ((x + r + 0.5) as usize).min(self.columns.len());
        for (i, col) in self.columns[start..end].iter_mut().enumerate() {
            let d = (start + i) as f32 + 0.5 - x;
            let pad = (r * r - d * d).max(0.0).sqrt();
            col.top = col.top.min(y - pad);
            col.bottom = col.bottom.max(y + pad);
        }
    }

    // Intersect the two straight offset edges with vertical pixel lines.
    // Each offset edge spans dx physical columns, even for a steep spike.
    fn edges(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let dx = x1 - x0;
        let dy = y1 - y0;
        if dx <= 0.0 {
            // At a vertical the two cap extrema bound the entire stroke.
            return;
        }
        let slope = dy / dx;
        let scale = self.radius / (dx * dx + dy * dy).sqrt();
        let shift = dy * scale;
        let pad = dx * scale;
        let column = |x: f32| ((x + 0.5) as usize).min(self.columns.len());
        let top = column(x0 + shift)..column(x1 + shift);
        let bottom = column(x0 - shift)..column(x1 - shift);
        for i in top {
            let y = y0 + (i as f32 + 0.5 - shift - x0) * slope - pad;
            self.columns[i].top = self.columns[i].top.min(y);
        }
        for i in bottom {
            let y = y0 + (i as f32 + 0.5 + shift - x0) * slope + pad;
            self.columns[i].bottom = self.columns[i].bottom.max(y);
        }
    }

    // Merge adjacent columns whose rounded extents match. A constant channel
    // is one rectangle regardless of how much history it represents.
    fn emit(&self, mesh: &mut Mesh, plot: Rect, color: Color32) {
        let pixel = self.radius.recip();
        let mut start = 0;
        let mut last = (0, 0);
        for (i, span) in self.columns.iter().chain([&Span::EMPTY]).enumerate() {
            let rows = (
                (span.top + 0.5) as usize,
                (span.bottom.min(self.height) + 0.5) as usize,
            );
            if rows != last {
                if last.1 > last.0 {
                    let a = pos2(
                        plot.left() + start as f32 * pixel,
                        plot.top() + last.0 as f32 * pixel,
                    );
                    let b = pos2(
                        plot.left() + i as f32 * pixel,
                        plot.top() + last.1 as f32 * pixel,
                    );
                    mesh.add_colored_rect(Rect::from_min_max(a, b), color);
                }
                start = i;
                last = rows;
            }
        }
    }
}

fn at_x(a: [f64; 2], b: [f64; 2], x: f64) -> [f64; 2] {
    [x, lerp(a[1], b[1], Axis(a[0], b[0]).fraction(x))]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dense_sampling_keeps_order_and_spikes_at_both_partial_edges_and_ring_wrap() {
        let mut history = History::new(1, 30_013);
        history.skip(7);
        let window = 15_025..44_952;
        // The first and last pairs occupy the two partial buckets. The middle
        // pair straddles the ring boundary, 7 + 30_013.
        let peaks = [15_026, 15_038, 30_019, 30_020, 44_889, 44_950];
        for i in 7..45_007 {
            let value = peaks
                .iter()
                .position(|&t| t == i)
                .map_or(0.0, |k| if k % 2 == 0 { 9.0 } else { -7.0 });
            history.push(&[value]);
        }
        let mut points = Vec::new();
        let mut edge = Vec::new();
        sample(&history, 0, window.clone(), 127, &mut points, &mut edge);
        assert_eq!(points.first().unwrap()[0], window.start as f64);
        assert_eq!(points.last().unwrap()[0], (window.end - 1) as f64);
        assert!(points.windows(2).all(|pair| pair[0][0] < pair[1][0]));
        for &[time, value] in &points {
            assert_eq!(history.get(0, time as u64), Some(value));
        }
        for peak in peaks {
            assert!(points.iter().any(|p| p[0] == peak as f64));
        }
    }

    #[test]
    fn stroke_matches_distance_to_segment_at_each_pixel_center() {
        for radius in [1.0_f32, 1.25, 2.0] {
            for (a, b) in [
                (pos2(1.2, 4.8), pos2(30.1, 17.9)),
                (pos2(10.23, 20.54), pos2(10.26, 0.02)),
                (pos2(8.42, 22.04), pos2(8.42, 2.02)),
                (pos2(2.82, 8.15), pos2(25.9, 8.15)),
                (pos2(10.08, 13.2), pos2(10.08, 13.2)),
            ] {
                let mut columns = [Span::EMPTY; 32];
                let mut raster = Raster {
                    columns: &mut columns,
                    radius,
                    height: 24.0,
                };
                raster.line(a.x, a.y, b.x, b.y);
                for (x, span) in columns.iter().enumerate() {
                    for y in 0..24 {
                        let p = pos2(x as f32 + 0.5, y as f32 + 0.5);
                        let t = if a == b {
                            0.0
                        } else {
                            (p - a).dot(b - a) / a.distance_sq(b)
                        };
                        let distance = p.distance(a + (b - a) * t.clamp(0.0, 1.0));
                        if (distance - radius).abs() > 1e-4 {
                            let painted = p.y >= span.top && p.y < span.bottom;
                            assert_eq!(painted, distance < radius, "{a:?} to {b:?} at {p:?}");
                        }
                    }
                }
            }
        }
    }
}
