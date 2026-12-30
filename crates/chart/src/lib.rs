//! 串口助手的多曲线视图。横坐标为从零开始的绝对样本序号。
//!
//! 左键框选，中键或 Shift + 左键平移，右键拖动分别缩放两轴。
//! 滚轮和触控板在指针处缩放。在刻度区拖动或滚动只操作对应轴。
//! 双击左键恢复自动范围，右键菜单可切换左键操作。

mod axes;
mod curves;
mod view;

use egui::{
    Color32, CursorIcon, Event, Key, PointerButton, Pos2, Rect, Response, Sense, Stroke,
    StrokeKind, Ui, Vec2, vec2,
};
use history::History;

use axes::Layout;
use curves::Curves;
use view::{Axes, Axis, View};

#[derive(Clone, Copy, PartialEq)]
enum Action {
    Box,
    Pan,
    Scale,
}

#[derive(Clone, Copy)]
struct Drag {
    action: Action,
    axes: Axes,
    origin: Pos2,
    plot: Rect,
    before: View,
    was_auto: bool,
}

/// 每个绘图区域独立持有一个实例。采集数据由调用者保管。
pub struct Chart {
    view: View,
    auto: bool,
    primary: Action,
    drag: Option<Drag>,
    wheel_anchor: Option<(Pos2, Axes)>,
    gutter: f32,
    curves: Curves,
    plot: Option<Rect>,
}

impl Default for Chart {
    fn default() -> Self {
        Self {
            view: View::default(),
            auto: true,
            primary: Action::Box,
            drag: None,
            wheel_anchor: None,
            gutter: 0.0,
            curves: Curves::default(),
            plot: None,
        }
    }
}

impl Chart {
    /// 恢复自动范围。下次调用 show 时按可见通道和留存样本重新拟合。
    pub fn reset(&mut self) {
        self.view = View::default();
        self.auto = true;
        self.gutter = 0.0;
        self.drag = None;
        self.wheel_anchor = None;
    }

    /// 固定手动范围。任一范围非有限、反向或为空时保留原状态，返回 false。
    pub fn set_view(&mut self, x: [f64; 2], y: [f64; 2]) -> bool {
        let x = Axis(x[0], x[1]);
        let y = Axis(y[0], y[1]);
        if !x.valid() || !y.valid() {
            return false;
        }
        self.view = View { x, y };
        self.auto = false;
        self.drag = None;
        self.wheel_anchor = None;
        true
    }

    /// 当前显示的 (横轴, 纵轴) 范围。两轴均按 [下限, 上限] 排列。
    pub fn view(&self) -> ([f64; 2], [f64; 2]) {
        let View { x, y } = self.view;
        ([x.0, x.1], [y.0, y.1])
    }

    pub fn is_auto(&self) -> bool {
        self.auto
    }

    /// 上次绘图时的绘图区坐标，单位为 egui 逻辑点，不包含刻度文字。
    pub fn plot_rect(&self) -> Option<Rect> {
        self.plot
    }

    /// 用尽父容器剩余空间，按传入顺序绘制 (零基通道号, 颜色)。
    pub fn show(
        &mut self,
        ui: &mut Ui,
        history: &History,
        visible: &[(usize, Color32)],
    ) -> Response {
        let (bounds, mut response) =
            ui.allocate_exact_size(ui.available_size_before_wrap(), Sense::click_and_drag());
        self.plot = None;
        if !ui.is_rect_visible(bounds) || !bounds.is_finite() {
            self.drag = None;
            self.wheel_anchor = None;
            return response;
        }
        let painter = ui.painter_at(bounds);
        painter.rect_filled(bounds, 0, Color32::WHITE);
        if bounds.width() < 64.0 || bounds.height() < 52.0 {
            self.drag = None;
            self.wheel_anchor = None;
            return response;
        }

        let previous = (self.auto, self.view);
        let double_click = response.double_clicked();
        if double_click {
            self.reset();
        }
        let menu = response.context_menu(|ui| {
            if ui.button("恢复自动范围").clicked() {
                self.reset();
                ui.close();
            }
            ui.separator();
            for (action, label) in [(Action::Box, "框选缩放"), (Action::Pan, "平移")] {
                if ui.selectable_label(self.primary == action, label).clicked() {
                    self.primary = action;
                    ui.close();
                }
            }
        });
        if self.auto && self.drag.is_none() {
            self.view = View::fit(history, visible, bounds.size());
            self.gutter = 0.0;
        }

        let old_y = self.view.y;
        let mut layout = Layout::new(&painter, bounds, old_y, self.gutter);
        let mut selection = None;
        let mut focus = None;
        let was_dragging = self.drag.is_some();
        if menu.is_none() && !double_click {
            focus = self.interact(&response, layout.plot, &mut selection);
        } else {
            self.wheel_anchor = None;
        }
        if was_dragging && self.drag.is_none() && self.auto {
            // Samples arriving during a cancelled drag should appear on this
            // frame even if the acquisition stopped while the mouse was down.
            self.view = View::fit(history, visible, bounds.size());
        }
        if old_y != self.view.y {
            let old = layout.plot;
            layout = Layout::new(
                &painter,
                bounds,
                self.view.y,
                self.gutter.max(old.left() - bounds.left()),
            );
            if let Some(x) = focus
                && old != layout.plot
            {
                // Accommodate longer Y labels without moving the zoom focus.
                let t = (x - old.left()) / old.width();
                let shift = x - (layout.plot.left() + t * layout.plot.width());
                self.view = self.view.pan(layout.plot, Axes::X, vec2(shift, 0.0));
            }
        }
        let plot = layout.plot;
        self.plot = Some(plot);
        self.gutter = plot.left() - bounds.left();
        self.curves
            .paint(&painter, plot, self.view, history, visible);
        if let Some(rect) = selection {
            let rect = rect.intersect(plot);
            if rect.is_positive() {
                painter.rect_filled(rect, 0, Color32::from_rgba_unmultiplied(255, 215, 0, 56));
                painter.rect_stroke(
                    rect,
                    0,
                    Stroke::new(1.0_f32, Color32::from_rgb(214, 166, 0)),
                    StrokeKind::Inside,
                );
            }
        }
        layout.paint(&painter, self.view.x);
        if previous != (self.auto, self.view) {
            response.mark_changed();
        }
        response
    }

    /// Returns a horizontal zoom anchor to preserve if Y labels grow wider.
    fn interact(
        &mut self,
        response: &Response,
        plot: Rect,
        selection: &mut Option<Rect>,
    ) -> Option<f32> {
        let ctx = &response.ctx;
        let hover = response.hover_pos();
        let shift = ctx.input(|i| i.modifiers.shift);
        if response.drag_started()
            && let Some(origin) = ctx.input(|i| i.pointer.press_origin())
        {
            let axes = Axes::at(plot, origin);
            let action = if response.dragged_by(PointerButton::Secondary) {
                Action::Scale
            } else if response.dragged_by(PointerButton::Middle) || shift || axes != Axes::Both {
                Action::Pan
            } else {
                self.primary
            };
            self.drag = Some(Drag {
                origin,
                plot,
                axes,
                action,
                before: self.view,
                was_auto: self.auto,
            });
        }
        if let Some(drag) = self.drag {
            self.wheel_anchor = None;
            let stopped = response.drag_stopped();
            let cancel = ctx.input(|i| i.key_pressed(Key::Escape) || !i.focused)
                || (!response.dragged() && !stopped);
            let pos = ctx
                .input(|i| i.pointer.interact_pos())
                .unwrap_or(drag.origin);
            if stopped || cancel {
                self.drag = None;
            }
            if cancel {
                self.view = drag.before;
                self.auto = drag.was_auto;
                return None;
            }
            let delta = pos - drag.origin;
            self.auto = false;
            match drag.action {
                Action::Box => {
                    ctx.set_cursor_icon(CursorIcon::Crosshair);
                    let area = Rect::from_two_pos(drag.origin, pos);
                    if stopped {
                        if let Some(view) = drag.before.selection(drag.plot, area) {
                            self.view = view;
                        } else {
                            self.auto = drag.was_auto;
                        }
                    } else {
                        *selection = Some(area);
                    }
                }
                Action::Pan => {
                    ctx.set_cursor_icon(CursorIcon::Grabbing);
                    self.view = drag.before.pan(drag.plot, drag.axes, delta);
                    return (drag.axes != Axes::Y).then_some(pos.x);
                }
                Action::Scale => {
                    ctx.set_cursor_icon(CursorIcon::ResizeNwSe);
                    let sx = (-f64::from(delta.x) * 0.012).exp();
                    let sy = (f64::from(delta.y) * 0.012).exp();
                    self.view = drag.before.zoom(drag.plot, drag.axes, drag.origin, sx, sy);
                    return (drag.axes != Axes::Y).then_some(drag.origin.x);
                }
            }
            return None;
        }

        let Some(pos) = hover else {
            self.wheel_anchor = None;
            return None;
        };
        let axes = Axes::at(plot, pos);
        ctx.set_cursor_icon(match axes {
            Axes::X => CursorIcon::ResizeHorizontal,
            Axes::Y => CursorIcon::ResizeVertical,
            Axes::Both if shift || self.primary == Action::Pan => CursorIcon::Grab,
            Axes::Both => CursorIcon::Crosshair,
        });
        // egui smooths each wheel notch over several frames. Keep the original
        // anchor while it decays, and ignore residual motion from other widgets
        // or from a gesture interrupted by a double-click/reset.
        let (scroll, zoom, fresh) = ctx.input_mut(|i| {
            let fresh = i.raw_scroll_delta != Vec2::ZERO
                || i.multi_touch().is_some()
                || i.events.iter().any(|event| matches!(event, Event::Zoom(_)));
            (
                std::mem::take(&mut i.smooth_scroll_delta),
                i.zoom_delta(),
                fresh,
            )
        });
        if scroll == Vec2::ZERO && zoom == 1.0 {
            self.wheel_anchor = None;
            return None;
        }
        if fresh {
            self.wheel_anchor = Some((pos, axes));
        }
        let (pos, axes) = self.wheel_anchor?;
        if scroll.x.abs() > scroll.y.abs() && zoom == 1.0 && axes != Axes::Y {
            self.view = self.view.pan(plot, Axes::X, vec2(scroll.x, 0.0));
            self.auto = false;
            return None;
        }
        let scale = ((-0.006 * f64::from(scroll.y)).exp() / f64::from(zoom)).clamp(0.05, 20.0);
        if scale.is_finite() && scale != 1.0 {
            self.view = self.view.zoom(plot, axes, pos, scale, scale);
            self.auto = false;
            return (axes != Axes::Y).then_some(pos.x);
        }
        None
    }
}
