//! A single vector scene is used for live views, history, raster and SVG.
use super::{config::Curves, skin::*};
use egui::*;
use experiment::{Schema, script::Plan};
use history::Traces;
use std::{ops::Range, sync::Arc};

// egui counts rapid clicks globally, even if the first one opened the
// channel panel. Only pair nearby primary clicks on the very same widget.
pub(super) fn double_click_here(resp: &Response) -> bool {
    if !resp.clicked_by(PointerButton::Primary) {
        return false;
    }
    let Some(pos) = resp.interact_pointer_pos() else {
        return false;
    };
    let now = resp.ctx.input(|i| i.time);
    let opts = resp.ctx.options(|o| o.input_options);
    resp.ctx.data_mut(|d| {
        let key = Id::new("serial24-chart-last-click");
        let pair = d
            .get_temp::<(Id, Pos2, f64)>(key)
            .is_some_and(|(id, at, time)| {
                resp.id == id
                    && now - time < opts.max_double_click_delay
                    && pos.distance(at) <= opts.max_click_dist
            });
        if pair {
            d.remove::<(Id, Pos2, f64)>(key);
        } else {
            d.insert_temp(key, (resp.id, pos, now));
        }
        pair
    })
}

#[derive(Clone, Debug, PartialEq)]
pub struct Pen {
    pub field: usize,
    pub key: String,
    pub label: String,
    pub unit: String,
    pub right: bool,
    pub decimals: usize,
    pub color: Color32,
}
impl Pen {
    pub fn value(&self, value: Option<f64>) -> String {
        value.map_or_else(|| "—".into(), |v| format!("{:.*}", self.decimals, v))
    }
}
pub fn pens(schema: &Schema, group: usize, curves: &Curves, s: Skin) -> Vec<Pen> {
    let Some(g) = schema.groups.get(group) else {
        return vec![];
    };
    g.fields
        .iter()
        .enumerate()
        .map(|(i, f)| {
            let (n, label, right) = if schema.array() && group == 0 {
                match i % 8 {
                    6 => (24 + i / 8, format!("T{}", i / 8 + 1), false),
                    7 => (28 + i / 8, format!("H{}", i / 8 + 1), true),
                    _ => {
                        let n = i / 8 * 6 + i % 8;
                        (n, format!("{:02}", n + 1), false)
                    }
                }
            } else if schema.array() {
                (i % 24, format!("{:02}", i % 24 + 1), false)
            } else {
                (i, f.name.clone(), false)
            };
            Pen {
                field: i,
                key: f.key.clone(),
                label,
                unit: f.unit.clone(),
                decimals: f.decimals as usize,
                right,
                color: curves.color(s, &f.key, n),
            }
        })
        .collect()
}
pub fn split(schema: &Schema, group: usize, curves: &Curves, s: Skin, all: bool) -> [Vec<Pen>; 2] {
    let mut rows = [vec![], vec![]];
    for pen in pens(schema, group, curves, s) {
        let idx = usize::from(schema.array() && group == 0 && pen.field % 8 >= 6);
        if all || curves.on.contains(&pen.key) {
            rows[idx].push(pen)
        }
    }
    rows
}

pub enum Mark {
    Text(Pos2, Align2, String, f32, Color32, bool),
    Path(Vec<Pos2>, Stroke),
    Dot(Pos2, f32, Color32),
    Fill(Rect, f32, Color32),
    Clip(Option<Rect>),
}
#[derive(Default)]
pub struct Drawing(pub Vec<Mark>);
impl Drawing {
    pub fn text(
        &mut self,
        p: Pos2,
        align: Align2,
        msg: impl Into<String>,
        size: f32,
        col: Color32,
    ) {
        self.0
            .push(Mark::Text(p, align, msg.into(), size, col, false));
    }
    pub fn num(&mut self, p: Pos2, align: Align2, msg: impl Into<String>, size: f32, col: Color32) {
        self.0
            .push(Mark::Text(p, align, msg.into(), size, col, true));
    }
    pub fn line(&mut self, a: Pos2, b: Pos2, w: f32, c: Color32) {
        self.0.push(Mark::Path(vec![a, b], stroke(w, c)));
    }
    fn point(&mut self, at: Pos2, r: f32, color: Color32, humidity: bool) {
        if humidity {
            let d = r * 1.18;
            self.0.push(Mark::Path(
                vec![
                    at - vec2(d, 0.),
                    at - vec2(0., d),
                    at + vec2(d, 0.),
                    at + vec2(0., d),
                    at - vec2(d, 0.),
                ],
                stroke(r * 0.68, color),
            ));
        } else {
            self.0.push(Mark::Dot(at, r, color));
        }
    }
    pub fn draw(&self, p: &Painter) {
        let mut layer = p.clone();
        for m in &self.0 {
            match m {
                Mark::Text(at, align, label, size, col, mono) => {
                    let font = if *mono {
                        FontId::monospace(*size)
                    } else {
                        FontId::proportional(*size)
                    };
                    layer.text(*at, *align, label, font, *col);
                }
                Mark::Path(v, stroke) => {
                    layer.add(Shape::line(v.clone(), *stroke));
                }
                Mark::Dot(at, r, c) => {
                    layer.circle_filled(*at, *r, *c);
                }
                Mark::Fill(r, d, c) => {
                    layer.rect_filled(*r, *d, *c);
                }
                Mark::Clip(r) => layer = r.map_or_else(|| p.clone(), |r| p.with_clip_rect(r)),
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span(pub f64, pub f64);
impl Span {
    pub fn len(self) -> f64 {
        (self.1 - self.0).max(1e-10)
    }
    pub fn at(self, t: f32) -> f64 {
        self.0 + self.len() * t as f64
    }
    pub fn position(self, v: f64) -> f32 {
        ((v - self.0) / self.len()).clamp(-100., 101.) as f32
    }
    pub fn range(self) -> Range<u64> {
        self.0.floor().max(0.) as u64..(self.1.ceil().max(0.) as u64).saturating_add(1)
    }
    pub fn auto(t: &Traces) -> Self {
        let right = t.end().saturating_sub(1).max(60);
        Self(
            t.start().max(right.saturating_sub(300)) as f64,
            right as f64,
        )
    }
    fn offset(self, d: f64) -> Self {
        Self(self.0 + d, self.1 + d)
    }
    fn zoom(self, u: f32, z: f64) -> Self {
        let ref_value = self.at(u);
        Self(
            ref_value + (self.0 - ref_value) * z,
            ref_value + (self.1 - ref_value) * z,
        )
    }
    // An axis may scroll into the blank time after the latest sample (even
    // before acquisition). Never draw negative times or lose the entire trace.
    fn time_axis(self, t: &Traces) -> Self {
        let end = t.end().saturating_sub(1).max(60) as f64;
        let width = self.len().clamp(1., 2. * end);
        let from = self.0.clamp(0., end);
        Self(from, from + width)
    }
    fn time(self, t: &Traces) -> Self {
        let max = t.end().max(60) as f64;
        let width = self.len().clamp(1., max);
        let x = self.0.clamp(0., max - width);
        Self(x, x + width)
    }
}
fn tick(span: f64, count: f64) -> f64 {
    let raw = (span / count.max(1.)).max(1e-10);
    let power = 10f64.powf(raw.log10().floor());
    let units = raw / power;
    power
        * if units <= 1. {
            1.
        } else if units <= 2. {
            2.
        } else if units <= 2.5 {
            2.5
        } else if units <= 5. {
            5.
        } else {
            10.
        }
}
fn axis(source: &Traces, pens: &[Pen], right: bool, x: Span, divs: f64) -> Span {
    let mut low = f64::INFINITY;
    let mut high = f64::NEG_INFINITY;
    for pen in pens.iter().filter(|p| p.right == right) {
        if let Some((a, b)) = source.bounds(pen.field, x.range()) {
            low = low.min(a);
            high = high.max(b)
        }
    }
    if low > high {
        return Span(0., if right { 100. } else { 10. });
    }
    let span = (high - low).max(low.abs() * 0.012).max(0.01);
    let step = tick(span, divs);
    Span(
        ((low - span * 0.09) / step).floor() * step,
        ((high + span * 0.09) / step).ceil() * step,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Hit {
    Time,
    Value(usize),
    Body,
}
impl Hit {
    fn at(p: Pos2, body: Rect, dual: bool) -> Option<Self> {
        // Include the actual axis stroke, not just the label gutter.
        if p.y >= body.bottom() - 3. && (body.left()..=body.right()).contains(&p.x) {
            Some(Self::Time)
        } else if !(body.top()..=body.bottom()).contains(&p.y) {
            None
        } else if p.x <= body.left() + 3. {
            Some(Self::Value(0))
        } else if dual && p.x >= body.right() - 3. {
            Some(Self::Value(1))
        } else {
            body.contains(p).then_some(Self::Body)
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DragKind {
    Pan,
    Zoom,
    Select,
}

#[derive(Clone, Copy)]
struct Drag {
    chart: usize,
    button: PointerButton,
    kind: DragKind,
    hit: Hit,
    start: Pos2,
    last: Option<Pos2>,
}

struct Motion {
    drag: Drag,
    pos: Pos2,
    released: bool,
}

#[derive(Default, Clone)]
pub struct View {
    drag: Option<Drag>,
    pub x: Option<Span>,
    pub y: [Option<Span>; 6],
    pub select: Option<u64>,
    pub hover: Option<u64>,
    pub focus: Option<usize>,
    pub box_start: Option<(usize, Pos2)>,
    pub plot: Option<Rect>,
    #[cfg(test)]
    pub lower_plot: Option<Rect>,
}
impl View {
    pub fn reset(&mut self) {
        self.x = None;
        self.y = [None; 6];
        self.box_start = None;
        self.drag = None;
        self.select = None
    }
    // egui may see press, movement and release together, with no intervening
    // dragged() frame. Keep the press target and apply each displacement once.
    fn motion(&mut self, resp: &Response, chart: usize, body: Rect, dual: bool) -> Option<Motion> {
        let ctx = &resp.ctx;
        let press = ctx.input(|i| {
            i.events.iter().find_map(|e| match *e {
                Event::PointerButton {
                    pos,
                    button,
                    pressed: true,
                    modifiers,
                } => Some((pos, button, modifiers.shift)),
                _ => None,
            })
        });
        if press.is_none() && !self.drag.is_some_and(|d| d.chart == chart) {
            return None;
        }
        if !resp.enabled() || !ctx.memory(|m| m.allows_interaction(resp.layer_id)) {
            self.drag = None;
            self.box_start = None;
            return None;
        }
        if let Some((pos, button, shift)) = press
            && resp.interact_rect.contains(pos)
            && ctx.layer_id_at(pos) == Some(resp.layer_id)
            && let Some(hit) = Hit::at(pos, body, dual)
        {
            let kind = match button {
                PointerButton::Primary if hit == Hit::Body && !shift => DragKind::Select,
                PointerButton::Primary | PointerButton::Middle => DragKind::Pan,
                PointerButton::Secondary => DragKind::Zoom,
                _ => return None,
            };
            self.drag = Some(Drag {
                chart,
                button,
                kind,
                hit,
                start: pos,
                last: None,
            });
            self.box_start = None;
        }
        let drag = self.drag.filter(|d| d.chart == chart)?;
        let (down, release, position) = ctx.input(|i| {
            let release = i.events.iter().rev().find_map(|e| match *e {
                Event::PointerButton {
                    pos,
                    button,
                    pressed: false,
                    ..
                } if button == drag.button => Some(pos),
                _ => None,
            });
            (
                i.pointer.button_down(drag.button),
                release,
                i.pointer.hover_pos(),
            )
        });
        if !down || release.is_some() {
            self.drag = None;
            self.box_start = None;
        }
        let pos = if down { release.or(position) } else { release }?;
        if drag.last.is_none()
            && pos.distance(drag.start) <= ctx.options(|o| o.input_options.max_click_dist)
        {
            return None;
        }
        if let Some(active) = &mut self.drag {
            active.last = Some(pos);
            if drag.kind == DragKind::Select {
                self.box_start = Some((chart, drag.start));
            }
        }
        Some(Motion {
            drag,
            pos,
            released: release.is_some(),
        })
    }

    pub fn locate(&mut self, sec: u64) {
        self.select = Some(sec);
        self.x = Some(Span(
            sec.saturating_sub(30) as f64,
            (sec + 30).max(60) as f64,
        ));
    }
    pub fn toggle_follow(&mut self, t: &Traces) {
        if self.x.is_some() {
            self.reset()
        } else {
            self.x = Some(Span::auto(t))
        }
    }
}

pub struct Graph<'a> {
    pub data: &'a Traces,
    pub pens: &'a [Pen],
    pub plan: Option<&'a Plan>,
    pub marks: bool,
    pub dual: bool,
    pub chart: usize,
    pub empty: &'a str,
}

// One scene per chart in this window. Keep neither the sample buffers nor
// the script in the cache. Pointer-only frames can reuse the projected paths.
#[derive(PartialEq)]
struct SceneKey {
    revision: (u64, u64),
    rect: Rect,
    skin: Skin,
    dual: bool,
    x: Option<Span>,
    y: [Option<Span>; 2],
    focus: Option<usize>,
    select: Option<u64>,
}
struct CachedPlot {
    key: SceneKey,
    pens: Vec<Pen>,
    empty: String,
    markers: Vec<(u64, u64, bool)>,
    drawing: Drawing,
}
pub fn area(rect: Rect) -> Rect {
    let side = if rect.width() < 480. { 44. } else { 64. };
    Rect::from_min_max(rect.min + vec2(side, 10.), rect.max - vec2(side, 25.))
}
impl Graph<'_> {
    pub fn screen(&self, painter: &Painter, s: Skin, rect: Rect, view: &View) {
        let render = || {
            let mut d = Drawing::default();
            self.paint(&mut d, s, rect, view, false);
            d
        };
        // Cursor overlays move every frame. Do not evict a stable plot on
        // mouse motion or during an in-progress gesture.
        if view.hover.is_some() || view.drag.is_some() {
            render().draw(painter);
            return;
        }
        let key = SceneKey {
            revision: self.data.revision(),
            rect,
            skin: s,
            dual: self.dual,
            x: view.x,
            y: [view.y[self.chart * 2], view.y[self.chart * 2 + 1]],
            focus: view.focus,
            select: view.select,
        };
        let markers = self
            .plan
            .filter(|_| self.marks)
            .into_iter()
            .flat_map(|p| p.steps.iter())
            .map(|step| (step.start, step.end(), step.finish()));
        let id = Id::new(("studio-plot", self.chart));
        let cached = painter
            .ctx()
            .data_mut(|d| d.get_temp::<Arc<CachedPlot>>(id));
        if let Some(c) = cached
            && c.key == key
            && c.pens == self.pens
            && c.empty == self.empty
            && markers.clone().eq(c.markers.iter().copied())
        {
            c.drawing.draw(painter);
            return;
        }
        let drawing = render();
        drawing.draw(painter);
        let cached = Arc::new(CachedPlot {
            key,
            pens: self.pens.to_vec(),
            empty: self.empty.into(),
            markers: markers.collect(),
            drawing,
        });
        painter.ctx().data_mut(|d| d.insert_temp(id, cached));
    }

    fn axes(&self, view: &View, body: Rect) -> (Span, [Span; 2]) {
        let x = view.x.unwrap_or_else(|| Span::auto(self.data));
        let divs = (body.height() as f64 / 37.).clamp(2., 9.);
        let ys = [0, 1].map(|k| {
            view.y[self.chart * 2 + k]
                .unwrap_or_else(|| axis(self.data, self.pens, k == 1, x, divs))
        });
        (x, ys)
    }

    pub fn interact(
        &self,
        ui: &mut Ui,
        rect: Rect,
        view: &mut View,
        hover_readings: bool,
    ) -> Response {
        let body = area(rect);
        let id = ui.id().with(("graph", self.chart));
        if body.width() < 8. || body.height() < 8. {
            return ui.interact(rect, id, Sense::hover());
        }
        if self.chart == 0 {
            view.plot = Some(body)
        }
        #[cfg(test)]
        if self.chart == 1 {
            view.lower_plot = Some(body);
        }
        let resp = ui.interact(rect, id, Sense::click_and_drag());
        let title = match self.chart {
            0 => "传感器曲线，左右方向键逐秒查看",
            1 => "温湿度曲线，左右方向键逐秒查看",
            _ => "加热趋势",
        };
        resp.widget_info(|| WidgetInfo::labeled(WidgetType::Other, true, title));
        if self.chart < 2 && resp.has_focus() {
            ui.painter().rect_stroke(
                rect.shrink(1.),
                6,
                ui.visuals().widgets.active.bg_stroke,
                StrokeKind::Inside,
            );
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    resp.id,
                    EventFilter {
                        horizontal_arrows: true,
                        ..Default::default()
                    },
                )
            });
        }
        self.handle_input(ui, &resp, body, view, hover_readings);
        resp
    }

    fn handle_input(
        &self,
        ui: &Ui,
        resp: &Response,
        body: Rect,
        view: &mut View,
        hover_readings: bool,
    ) {
        let motion = view.motion(resp, self.chart, body, self.dual);
        if motion.is_none() && double_click_here(resp) {
            view.reset();
            return;
        }
        let (pointer, wheel, shift) = ui.input(|i| {
            (
                i.pointer.hover_pos(),
                i.raw_scroll_delta.y,
                i.modifiers.shift,
            )
        });
        let Some(pos) = motion.as_ref().map(|m| m.pos).or(pointer) else {
            return;
        };
        let hit = motion
            .as_ref()
            .map(|m| m.drag.hit)
            .or_else(|| Hit::at(pos, body, self.dual));
        let drag = motion
            .as_ref()
            .map_or(Vec2::ZERO, |m| m.pos - m.drag.last.unwrap_or(m.drag.start));
        let u = ((pos.x - body.left()) / body.width()).clamp(0., 1.);
        let v = ((body.bottom() - pos.y) / body.height()).clamp(0., 1.);
        let on_body = hit == Some(Hit::Body);
        let on_x = on_body || hit == Some(Hit::Time);
        let pan = motion
            .as_ref()
            .is_some_and(|m| m.drag.kind == DragKind::Pan);
        let scale = motion
            .as_ref()
            .is_some_and(|m| m.drag.kind == DragKind::Zoom);
        let zoom = resp.hovered() && wheel.abs() > 0.01 && motion.is_none() && view.drag.is_none();
        if (resp.hovered() || resp.dragged())
            && let Some(zone) = hit
        {
            let cursor = match zone {
                _ if pan => CursorIcon::Grabbing,
                Hit::Time => CursorIcon::ResizeHorizontal,
                Hit::Value(_) => CursorIcon::ResizeVertical,
                Hit::Body if shift => CursorIcon::Grab,
                Hit::Body if hover_readings => CursorIcon::Crosshair,
                Hit::Body => CursorIcon::Default,
            };
            ui.ctx().set_cursor_icon(cursor);
        }
        if (hover_readings || resp.clicked())
            && resp.hovered()
            && on_body
            && motion.is_none()
            && view.drag.is_none()
        {
            let second = view
                .x
                .unwrap_or_else(|| Span::auto(self.data))
                .at(u)
                .round()
                .max(0.) as u64;
            if hover_readings {
                view.hover = Some(second);
            }
            if resp.clicked() && second < self.data.end() {
                view.select = Some(second);
            }
        }
        // Plain pointer motion never needs a second extrema scan for input.
        if motion.is_none() && !zoom {
            return;
        }
        let (x, ys) = self.axes(view, body);
        if let Some(m) = motion
            && m.released
            && m.drag.kind == DragKind::Select
        {
            let start = m.drag.start;
            let end = body.clamp(pos);
            if (end.x - start.x).abs() > 7. {
                let a = x.at((end.x - body.left()) / body.width());
                let b = x.at((start.x - body.left()) / body.width());
                view.x = Some(Span(a.min(b), a.max(b)).time(self.data))
            }
            if (end.y - start.y).abs() > 7. {
                for (j, y) in ys.iter().enumerate() {
                    let a = y.at((body.bottom() - end.y) / body.height());
                    let b = y.at((body.bottom() - start.y) / body.height());
                    view.y[self.chart * 2 + j] = Some(Span(a.min(b), a.max(b)));
                }
            }
        }
        if hit.is_none() || !(pan || scale || zoom) {
            return;
        }
        let zx = if zoom {
            // A single page-sized wheel event must not skip from minutes to a second.
            (-wheel.clamp(-100., 100.) as f64 * 0.006).exp()
        } else {
            (drag.x as f64 * 0.009).exp()
        };
        let zy = if zoom {
            zx
        } else {
            (-drag.y as f64 * 0.009).exp()
        };
        if on_x {
            let result = if pan {
                x.offset(-drag.x as f64 / body.width() as f64 * x.len())
            } else {
                x.zoom(u, zx)
            };
            view.x = Some(if hit == Some(Hit::Time) {
                result.time_axis(self.data)
            } else {
                result.time(self.data)
            });
        }
        if hit != Some(Hit::Time) {
            for (j, y) in ys
                .iter()
                .copied()
                .enumerate()
                .take(1 + usize::from(self.dual))
            {
                if !on_body && hit != Some(Hit::Value(j)) {
                    continue;
                }
                let new = if pan {
                    y.offset(drag.y as f64 / body.height() as f64 * y.len())
                } else {
                    y.zoom(v, zy)
                };
                if new.len() > 1e-8 && new.len() < 1e16 {
                    view.y[self.chart * 2 + j] = Some(new)
                }
            }
        }
    }

    pub fn paint(&self, d: &mut Drawing, s: Skin, rect: Rect, view: &View, export: bool) {
        let body = area(rect);
        if body.width() < 8. || body.height() < 8. {
            return;
        }
        let (x, ys) = self.axes(view, body);
        let fs = if s.d > 0. { 12. } else { 11. };
        let px = |n: f64| body.left() + x.position(n) * body.width();
        let py = |n: f64, k: usize| body.bottom() - ys[k].position(n) * body.height();
        let time_step = tick(x.len(), (body.width() as f64 / 89.).max(1.))
            .ceil()
            .max(1.);
        let mut sec = (x.0 / time_step).ceil() * time_step;
        for _ in 0..120 {
            if sec > x.1 + 0.00001 {
                break;
            }
            let a = px(sec);
            d.line(pos2(a, body.top()), pos2(a, body.bottom()), 0.7, s.grid);
            d.num(
                pos2(a, body.bottom() + 6.),
                Align2::CENTER_TOP,
                hms(sec as u64),
                fs,
                s.muted,
            );
            sec += time_step;
        }
        for (side, y) in ys.iter().enumerate() {
            if side == 1 && !self.dual {
                break;
            }
            let step = tick(y.len(), (body.height() as f64 / 32.).clamp(2., 10.));
            let mut value = (y.0 / step).ceil() * step;
            let digits = (-step.log10().floor()).clamp(0., 6.) as usize
                + usize::from(
                    step * 10f64.powi((-step.log10().floor()).max(0.) as i32) % 1. > 0.01,
                );
            for _ in 0..40 {
                if value > y.1 + step * 0.00001 {
                    break;
                }
                let at = py(value, side);
                let val = if value.abs() < step * 0.0001 {
                    0.
                } else {
                    value
                };
                let mut text = format!("{val:.digits$}");
                if text.len() > 8 {
                    text = format!("{val:.1e}")
                }
                if side == 0 {
                    d.line(pos2(body.left(), at), pos2(body.right(), at), 0.8, s.grid);
                    d.num(
                        pos2(body.left() - 10., at),
                        Align2::RIGHT_CENTER,
                        text,
                        fs,
                        s.muted,
                    );
                } else {
                    d.num(
                        pos2(body.right() + 10., at),
                        Align2::LEFT_CENTER,
                        text,
                        fs,
                        s.muted,
                    );
                }
                value += step;
            }
        }
        d.line(body.left_bottom(), body.right_bottom(), 1., s.edge);
        let mut are_values = false;
        d.0.push(Mark::Clip(Some(body.expand(1.))));
        if self.marks
            && let Some(plan) = self.plan
        {
            let mut last = f32::NEG_INFINITY;
            for (n, step) in plan.steps.iter().enumerate() {
                let a = px(step.start as f64);
                if !(body.left()..=body.right()).contains(&a) {
                    continue;
                }
                let planned = step.start >= self.data.end();
                let current = !planned && step.end() >= self.data.end() && !step.finish();
                let mut y = body.top();
                let mark = if current {
                    s.focus
                } else if planned {
                    s.grid
                } else {
                    s.edge
                };
                while y < body.bottom() {
                    d.line(
                        pos2(a, y),
                        pos2(a, y + if planned { 2. } else { 4. }),
                        if current { 1.5 } else { 1. },
                        mark,
                    );
                    y += if planned { 6. } else { 8. };
                }
                if self.chart == 0 && a - last > 85. {
                    let label = if step.finish() {
                        "结束".into()
                    } else {
                        format!("步骤 {}", n + 1)
                    };
                    d.text(
                        pos2(a + 5., body.top() + 3.),
                        Align2::LEFT_TOP,
                        if planned {
                            format!("计划{label}")
                        } else {
                            label
                        },
                        fs,
                        if current { s.focus } else { s.muted },
                    );
                    last = a
                }
            }
        }
        let mut ends = vec![];
        let mut order = self.pens.iter().collect::<Vec<_>>();
        if let Some(f) = view.focus {
            order.sort_by_key(|p| p.field == f)
        }
        for pen in order {
            let active = view.focus.is_none_or(|f| f == pen.field);
            let color = if active {
                pen.color
            } else {
                tint(s.paper, pen.color, 0.25)
            };
            let w = if active && view.focus.is_some() {
                2.4
            } else if self.pens.len() > 10 {
                1.25
            } else {
                1.65
            };
            let k = pen.right as usize;
            let width = (body.width() * (if export { 2. } else { 0.92 })) as usize;
            for pts in self.data.lines(pen.field, x.range(), width) {
                let line = pts
                    .iter()
                    .map(|[i, v]| pos2(px(*i), py(*v, k)))
                    .collect::<Vec<_>>();
                if line.is_empty() {
                    continue;
                }
                are_values = true;
                if line.len() == 1 {
                    d.0.push(Mark::Dot(line[0], 2.2, color))
                } else {
                    d.0.push(Mark::Path(line, stroke(w, color)))
                }
            }
            let right = (x.1.floor() as u64).min(self.data.end().saturating_sub(1));
            if let Some(v) = self.data.get(pen.field, right) {
                let end = pos2(px(right as f64), py(v, k));
                if body.expand(0.5).contains(end) {
                    if !export && view.x.is_none() {
                        d.point(end, 2.4, color, pen.right)
                    }
                    if !self.dual && !export && active && pen.label.chars().count() <= 4 {
                        ends.push((end, pen.label.clone(), color));
                    }
                }
            }
        }
        d.0.push(Mark::Clip(None));
        ends.sort_by(|a, b| a.0.y.total_cmp(&b.0.y));
        if ends.len() as f32 * 15. <= body.height() {
            let n = ends.len();
            let mut prev = body.top() - 12.;
            for (i, (v, label, col)) in ends.into_iter().enumerate() {
                let target = pos2(
                    body.right() + 14.,
                    v.y.max(prev + 15.)
                        .min(body.bottom() - (n - i - 1) as f32 * 15.),
                );
                if v.x > body.right() - 8. {
                    d.line(v + vec2(3., 0.), target - vec2(3., 0.), 1., col);
                    d.num(target, Align2::LEFT_CENTER, label, fs + 1., col);
                }
                prev = target.y;
            }
        }
        // The live heater has no idle prompt. Once a channel is selected,
        // keep reporting missing samples or an empty visible range.
        let heater_selected = self.chart == 2 && !self.pens.is_empty();
        if !are_values && (heater_selected || !self.empty.is_empty()) {
            let msg = if self.pens.is_empty() {
                self.empty
            } else if self.data.is_empty() {
                "等待首个采样周期"
            } else {
                "当前范围内没有有效读数"
            };
            let r = Rect::from_center_size(
                body.center(),
                vec2(
                    (msg.chars().count() as f32 * 14. + 36.).min(body.width()),
                    31.,
                ),
            );
            d.0.push(Mark::Fill(r, 6., s.paper));
            d.text(
                body.center(),
                Align2::CENTER_CENTER,
                msg,
                s.size(13.),
                s.muted,
            );
        }
        if !export && let Some(sec) = view.hover.or(view.select) {
            let a = px(sec as f64);
            if (body.left()..=body.right()).contains(&a) {
                d.line(pos2(a, body.top()), pos2(a, body.bottom()), 1., s.edge);
                for pen in self.pens {
                    if let Some(val) = self.data.get(pen.field, sec) {
                        let at = pos2(a, py(val, pen.right as usize));
                        if body.expand(0.1).contains(at) {
                            d.point(at, 4., s.paper, pen.right);
                            d.point(at, 2.75, pen.color, pen.right);
                        }
                    }
                }
            }
        }
    }
    pub fn overlay(
        &self,
        ui: &Ui,
        s: Skin,
        rect: Rect,
        view: &View,
        start: &str,
        events: &[experiment::Event],
    ) {
        if view.hover.is_none() && view.box_start.is_none() {
            return;
        }
        let body = area(rect);
        let Some(p) = ui.input(|i| i.pointer.hover_pos()) else {
            return;
        };
        if let Some((key, from)) = view.box_start
            && key == self.chart
        {
            let r = Rect::from_two_pos(from, body.clamp(p));
            ui.painter().rect(
                r,
                1,
                s.focus.gamma_multiply(0.10),
                stroke(1., s.focus),
                StrokeKind::Inside,
            );
            return;
        }
        let Some(sec) = view
            .hover
            .filter(|&n| n < self.data.end() && body.contains(p))
        else {
            return;
        };
        if self.pens.is_empty() {
            return;
        }
        ui.painter().line_segment(
            [pos2(body.left(), p.y), pos2(body.right(), p.y)],
            stroke(1., s.edge),
        );
        let mut labels = Vec::new();
        if let Ok(date) = chrono::NaiveDateTime::parse_from_str(start, experiment::archive::DATE)
            && let Some(when) = date.checked_add_signed(chrono::TimeDelta::seconds(sec as i64))
        {
            labels.push(when.format("%Y/%m/%d %H:%M:%S").to_string());
        }
        labels.push(format!("{} s   ·   {}", sec, hms(sec)));
        if let Some(plan) = self.plan {
            let (step, post) = plan.current(sec);
            labels.push(if post {
                "额外采集".into()
            } else {
                format!(
                    "{}   {}",
                    step.number,
                    step.label.chars().take(22).collect::<String>()
                )
            });
        }
        for e in events.iter().filter(|e| {
            e.sec == Some(sec) && matches!(e.kind.as_str(), "停止取消" | "休眠中断" | "缺测")
        }) {
            labels.push(format!("{} · {}", e.message, e.kind));
        }
        let cols = self.pens.len().div_ceil(10).clamp(1, 3);
        let size = vec2(
            (cols as f32 * 174. + 18.).max(234.),
            (labels.len() + self.pens.len().min(30).div_ceil(cols)) as f32 * 19. + 19.,
        );
        let canvas = ui.ctx().content_rect();
        let xx = if p.x + size.x + 20. > canvas.right() {
            p.x - size.x - 15.
        } else {
            p.x + 15.
        };
        let corner = pos2(
            xx.max(canvas.left()),
            p.y.min(canvas.bottom() - size.y - 8.)
                .max(canvas.top() + 8.),
        );
        let box_rect = Rect::from_min_size(corner, size);
        let layer = ui
            .ctx()
            .layer_painter(LayerId::new(Order::Tooltip, Id::new("reading-hover")))
            .with_clip_rect(box_rect.expand(2.));
        layer.rect(box_rect, 7, s.paper, stroke(1., s.edge), StrokeKind::Inside);
        for (i, l) in labels.iter().enumerate() {
            layer.text(
                corner + vec2(11., 9. + 19. * i as f32),
                Align2::LEFT_TOP,
                l,
                FontId::proportional(s.size(12.)),
                s.muted,
            );
        }
        for (i, pen) in self.pens.iter().take(30).enumerate() {
            let at = corner
                + vec2(
                    12. + (i % cols) as f32 * 174.,
                    9. + 19. * (labels.len() + i / cols) as f32,
                );
            layer.circle_filled(at + vec2(2., 8.), 3., pen.color);
            let text = format!(
                "{}   {} {}",
                pen.label,
                pen.value(self.data.get(pen.field, sec)),
                pen.unit
            );
            layer.text(
                at + vec2(12., 0.),
                Align2::LEFT_TOP,
                text,
                FontId::monospace(s.size(12.)),
                s.ink,
            );
        }
    }
}
