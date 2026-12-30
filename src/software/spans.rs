//! Software drawing of the opaque, pixel-aligned rects emitted by Chart.
//! High-frequency inputs can cover the same pixel once per visible channel.
use egui::{Mesh, epaint::Vertex};

#[derive(Clone, Copy)]
struct Strip {
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    color: [u8; 4],
}

impl Strip {
    fn from_quad(q: &[Vertex; 4], scale: f32, w: usize, h: usize, bgra: bool) -> Self {
        let a = q[0].pos * scale;
        let b = q[3].pos * scale;
        let mut color = q[0].color.to_array();
        if bgra {
            color.swap(0, 2);
        }
        Self {
            left: ((a.x + 0.5) as usize).min(w),
            right: ((b.x + 0.5) as usize).min(w),
            top: ((a.y + 0.5) as usize).min(h),
            bottom: ((b.y + 0.5) as usize).min(h),
            color,
        }
    }
    fn draw(self, pixels: &mut [[u8; 4]], width: usize) {
        if self.left >= self.right || self.top >= self.bottom {
            return;
        }
        let mut at = self.top * width + self.left;
        let end = self.bottom * width + self.left;
        let length = self.right - self.left;
        if length == 1 {
            while at < end {
                pixels[at] = self.color;
                at += width;
            }
        } else {
            while at < end {
                pixels[at..at + length].fill(self.color);
                at += width;
            }
        }
    }
}

#[derive(Default)]
pub(super) struct Spans {
    covered: Vec<(usize, usize)>,
    surviving: Vec<Strip>,
}

impl Spans {
    pub(super) fn paint(
        &mut self,
        pixels: &mut [[u8; 4]],
        size: [usize; 2],
        scale: f32,
        mesh: &Mesh,
        bgra: bool,
    ) {
        let [w, h] = size;
        let quads = mesh.vertices.as_chunks::<4>().0;
        // Estimate overlap cheaply. This choice only affects work, not pixels.
        let step = (quads.len() / 256).max(1);
        let area: f32 = quads
            .iter()
            .step_by(step)
            .map(|q| {
                let extent = q[3].pos - q[0].pos;
                extent.x * extent.y
            })
            .sum();
        if area * step as f32 * scale * scale < (w * h * 2) as f32 {
            for q in quads {
                Strip::from_quad(q, scale, w, h, bgra).draw(pixels, w);
            }
        } else {
            self.cull(pixels, size, scale, mesh, bgra);
        }
    }

    fn cull(
        &mut self,
        pixels: &mut [[u8; 4]],
        size: [usize; 2],
        scale: f32,
        mesh: &Mesh,
        bgra: bool,
    ) {
        let [w, h] = size;
        self.covered.resize(w, (0, 0));
        self.covered.fill((0, 0));
        self.surviving.clear();
        // A single covered interval per column is sufficient for the common
        // case of many overlapping envelopes. Disjoint intervals are allowed
        // to overdraw, never to conceal a gap that should stay visible.
        for q in mesh.vertices.as_chunks::<4>().0.iter().rev() {
            let strip = Strip::from_quad(q, scale, w, h, bgra);
            let Strip {
                left,
                right,
                top,
                bottom,
                color,
            } = strip;
            if top >= bottom || left >= right {
                continue;
            }
            for (offset, covered) in self.covered[left..right].iter_mut().enumerate().rev() {
                let x = left + offset;
                let (a, b) = *covered;
                if bottom < a || top > b {
                    if bottom - top > b - a {
                        *covered = (top, bottom);
                    }
                    save(&mut self.surviving, x, top, bottom, color);
                } else {
                    if top < a {
                        save(&mut self.surviving, x, top, a, color);
                    }
                    if bottom > b {
                        save(&mut self.surviving, x, b, bottom, color);
                    }
                    *covered = (top.min(a), bottom.max(b));
                }
            }
        }
        // Replay the surviving portions in their original painter order.
        draw_runs(&self.surviving, pixels, w);
    }
}

// Consecutive dense columns typically share a tall centre region. Fill it
// horizontally in a single pass, leaving only the jagged edges to draw by
// column. Each group is adjacent, opaque, same-colour and non-overlapping.
fn draw_runs(mut list: &[Strip], pixels: &mut [[u8; 4]], w: usize) {
    while let Some((&last, rest)) = list.split_last() {
        if last.bottom.saturating_sub(last.top) < 32 {
            last.draw(pixels, w);
            list = rest;
            continue;
        }
        let mut shared = last;
        let mut remaining = rest;
        while let Some((&next, rest)) = remaining.split_last() {
            if next.left != shared.right || next.color != last.color {
                break;
            }
            let top = shared.top.max(next.top);
            let bottom = shared.bottom.min(next.bottom);
            if top + 32 > bottom {
                break;
            }
            shared.top = top;
            shared.bottom = bottom;
            shared.right = next.right;
            remaining = rest;
        }
        shared.draw(pixels, w);
        if shared.right != last.right {
            for &strip in &list[remaining.len()..] {
                Strip {
                    bottom: shared.top,
                    ..strip
                }
                .draw(pixels, w);
                Strip {
                    top: shared.bottom,
                    ..strip
                }
                .draw(pixels, w);
            }
        }
        list = remaining;
    }
}

fn save(list: &mut Vec<Strip>, x: usize, top: usize, bottom: usize, color: [u8; 4]) {
    if let Some(s) = list.last_mut()
        && s.color == color
        && s.top == top
        && s.bottom == bottom
        && s.left == x + 1
    {
        s.left = x;
    } else {
        list.push(Strip {
            left: x,
            right: x + 1,
            top,
            bottom,
            color,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Color32, Rect, pos2};
    #[test]
    fn wide_shared_bands_match_column_by_column_output() {
        let mut strips = Vec::new();
        let mut expected = vec![[0; 4]; 180 * 120];
        for col in (0..180).rev() {
            let color = if col < 95 {
                [39, 72, 90, 255]
            } else {
                [160, 68, 11, 255]
            };
            save(
                &mut strips,
                col,
                col % 9,
                if col == 130 { 3 } else { 119 - col % 7 },
                color,
            );
        }
        for s in strips.iter().rev() {
            s.draw(&mut expected, 180);
        }
        let mut actual = vec![[0; 4]; 180 * 120];
        draw_runs(&strips, &mut actual, 180);
        assert!(actual == expected);
    }
    #[test]
    fn clipping_overlap_and_disjoint_intervals_match_painter_order() {
        let mut spans = Spans::default();
        let mut random = 345u32;
        let mut next = |n: u32| {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            random % n
        };
        for [w, h] in [[7, 16], [79, 53], [521, 208]] {
            for bgra in [false, true] {
                for scale in [1., 1.25, 1.5, 2.] {
                    let mut mesh = Mesh::default();
                    for i in 0..8000 {
                        let x = next(w as u32 + 6) as f32 - 3.;
                        let y = next(h as u32 + 16) as f32 - 8.;
                        let bottom = y + 1. + next(h as u32) as f32;
                        let right = x + 1. + next(13) as f32;
                        mesh.add_colored_rect(
                            Rect::from_min_max(pos2(x, y) / scale, pos2(right, bottom) / scale),
                            Color32::from_rgb(i as u8, next(255) as u8, 129),
                        );
                    }
                    let mut want = vec![[0; 4]; w * h];
                    let mut got = want.clone();
                    for q in mesh.vertices.as_chunks::<4>().0 {
                        Strip::from_quad(q, scale, w, h, bgra).draw(&mut want, w);
                    }
                    spans.cull(&mut got, [w, h], scale, &mesh, bgra);
                    assert!(got == want, "{w}x{h} @ {scale}");
                }
            }
        }
    }
}
