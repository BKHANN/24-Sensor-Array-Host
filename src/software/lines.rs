//! Rasterize dense time series as one antialiased stroke per continuous run.
//! Blending at every short segment would darken joins in densely sampled areas.
use egui::{
    ClippedPrimitive, Color32, Context, Pos2, Rect, Shape, StrokeKind,
    epaint::{ClippedShape, ColorMode, PathShape},
};

pub(super) enum Layer {
    Series(PathShape, Rect),
    Widgets(Vec<ClippedPrimitive>),
}

fn series(p: &PathShape) -> bool {
    p.points.len() >= 96
        && !p.closed
        && p.fill == Color32::TRANSPARENT
        && matches!(p.stroke.color, ColorMode::Solid(c) if c.a() == 255)
        && p.stroke.kind == StrokeKind::Middle
        && (1.0..=3.0).contains(&p.stroke.width)
        && p.points.iter().all(|p| p.is_finite())
        && p.points.windows(2).all(|w| w[0].x <= w[1].x)
}

/// Split before tessellation, preserving the relative order of paths, labels,
/// hover cards and modal windows. The leading controls stay in the base cache.
pub(super) fn split(ctx: &Context, shapes: &mut Vec<ClippedShape>, scale: f32) -> Vec<Layer> {
    let Some(start) = shapes
        .iter()
        .position(|s| matches!(&s.shape, Shape::Path(p) if series(p)))
    else {
        return vec![];
    };
    let mut layers = Vec::new();
    let mut batch = Vec::new();
    let flush = |batch: &mut Vec<_>, layers: &mut Vec<_>| {
        if !batch.is_empty() {
            layers.push(Layer::Widgets(ctx.tessellate(std::mem::take(batch), scale)));
        }
    };
    for item in shapes.drain(start..) {
        match item.shape {
            Shape::Path(p) if series(&p) => {
                flush(&mut batch, &mut layers);
                layers.push(Layer::Series(p, item.clip_rect));
            }
            _ => batch.push(item),
        }
    }
    flush(&mut batch, &mut layers);
    layers
}

#[derive(Default)]
pub(super) struct Coverage {
    mask: Vec<u8>,
    used: Vec<usize>,
}

impl Coverage {
    pub(super) fn paint(
        &mut self,
        pixels: &mut [[u8; 4]],
        size: (usize, usize, f32),
        path: &PathShape,
        clip: Rect,
        bgra: bool,
    ) {
        let (w, h, scale) = size;
        let min = clip.min * scale;
        let max = clip.max * scale;
        let (x0, y0) = (min.x.round() as usize, min.y.round() as usize);
        let (x1, y1) = (
            (max.x.round() as usize).min(w),
            (max.y.round() as usize).min(h),
        );
        if x1 <= x0 || y1 <= y0 {
            return;
        }
        let ColorMode::Solid(c) = path.stroke.color else {
            return;
        };
        let mut color = c.to_array();
        if bgra {
            color.swap(0, 2);
        }
        self.mask.resize(w * h, 0);
        let radius = path.stroke.width * scale * 0.5 + 0.5;
        // Pixel centers are at i+0.5; translate the path to the integer grid.
        let physical = |p: Pos2| p * scale - egui::Vec2::splat(0.5);
        let mut a = physical(path.points[0]);
        for &point in &path.points[1..] {
            let b = physical(point);
            let d = b - a;
            let left = ((a.x - radius).ceil() as usize).max(x0);
            let right = ((b.x + radius).ceil() as usize).min(x1);
            let top = ((a.y.min(b.y) - radius).ceil() as usize).max(y0);
            let bottom = ((a.y.max(b.y) + radius).ceil() as usize).min(y1);
            if left < right && top < bottom {
                let scale_t = d.length_sq().max(f32::MIN_POSITIVE).recip();
                for y in top..bottom {
                    let dy = y as f32 - a.y;
                    let (first, past) = if right - left > 16 && bottom - top > 16 && d.y.abs() > 1.
                    {
                        // A long diagonal segment can span the whole viewport.
                        // Intersect each scanline with its expanded x interval.
                        let delta = d.x / d.y;
                        let x = a.x + dy * delta;
                        let half = radius * (1.0 + delta.abs());
                        (
                            left.max((x - half) as usize),
                            right.min((x + half).ceil() as usize),
                        )
                    } else {
                        (left, right)
                    };
                    for x in first..past {
                        let dx = x as f32 - a.x;
                        let t = ((dx * d.x + dy * d.y) * scale_t).clamp(0., 1.);
                        let ex = dx - d.x * t;
                        let ey = dy - d.y * t;
                        let dist2 = ex * ex + ey * ey;
                        if dist2 >= radius * radius {
                            continue;
                        }
                        let index = y * w + x;
                        let cover = ((radius - dist2.sqrt()) * 255. + 0.5) as u8;
                        let previous = &mut self.mask[index];
                        if cover > *previous {
                            if *previous == 0 {
                                self.used.push(index);
                            }
                            *previous = cover;
                        }
                    }
                }
            }
            a = b;
        }
        for index in self.used.drain(..) {
            let alpha = std::mem::take(&mut self.mask[index]) as u16;
            let pixel = &mut pixels[index];
            for i in 0..4 {
                pixel[i] =
                    ((color[i] as u16 * alpha + pixel[i] as u16 * (255 - alpha) + 127) / 255) as u8;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Stroke, pos2};
    #[test]
    fn separate_runs_preserve_gaps_peaks_clip_and_channel_order() {
        let mut raster = Coverage::default();
        let mut pixels = vec![[255; 4]; 80 * 50];
        let brush = Stroke::new(1.5_f32, Color32::RED);
        let clip = Rect::from_min_max(pos2(4., 2.), pos2(36., 24.));
        for pts in [
            vec![
                pos2(-800., 16.),
                pos2(10., 16.),
                pos2(10., -80.),
                pos2(10., 16.),
                pos2(14., 16.),
            ],
            vec![pos2(20., 16.), pos2(20., 16.), pos2(1000., 16.)],
        ] {
            raster.paint(
                &mut pixels,
                (80, 50, 2.),
                &PathShape::line(pts, brush),
                clip,
                true,
            )
        }
        let sample = |x, y| pixels[y * 80usize + x];
        assert_eq!(sample(20, 4), [0, 0, 255, 255]);
        for (x, y) in [(20, 3), (7, 32), (34, 32), (72, 32)] {
            assert_eq!(sample(x, y), [255; 4]);
        }
        assert_eq!(sample(71, 32), [0, 0, 255, 255]);
        assert!(raster.used.is_empty());
        assert!(raster.mask.iter().all(|v| *v == 0));
    }
    #[test]
    fn overlay_covers_series_and_lower_widgets() {
        use super::super::{Renderer, Scene};
        use egui::{LayerId, RawInput, vec2};
        let ctx = Context::default();
        let out = ctx.run(
            RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(120., 80.))),
                ..Default::default()
            },
            |ctx| {
                let p = ctx.layer_painter(LayerId::background());
                p.rect_filled(ctx.content_rect(), 0, Color32::WHITE);
                for color in [Color32::BLUE, Color32::RED] {
                    p.add(Shape::line(
                        (0..110).map(|i| pos2(i as f32, 40.5)).collect(),
                        Stroke::new(2_f32, color),
                    ));
                }
                p.rect_filled(
                    Rect::from_min_max(pos2(50., 10.), pos2(80., 55.)),
                    0,
                    Color32::GREEN,
                );
            },
        );
        let scene = Scene::prepare(&ctx, out, None);
        assert!(scene.layers.len() >= 3);
        let mut pixels = vec![[0; 4]; 120 * 80];
        Renderer::new(egui_software_backend::ColorFieldOrder::Rgba).paint(
            &mut pixels,
            120,
            80,
            scene,
        );
        assert_eq!(pixels[40 * 120 + 20], Color32::RED.to_array());
        assert_eq!(pixels[40 * 120 + 55], Color32::GREEN.to_array());
    }
}
