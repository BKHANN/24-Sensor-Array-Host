use crate::theme::{BLUE, INK, SECONDARY};
use egui::{
    Align, Align2, Color32, FontId, Layout, Popup, Rect, Response, ScrollArea, Sense, Stroke,
    StrokeKind, TextureHandle, Ui, UiBuilder, pos2, vec2,
};

pub(super) fn child(ui: &mut Ui, id: &'static str, rect: Rect) -> Ui {
    let mut u = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    u.set_clip_rect(rect.intersect(ui.clip_rect()));
    u
}

pub(super) fn sub(parent: Rect, x: f32, y: f32, w: f32, h: f32) -> Rect {
    Rect::from_min_size(parent.min + vec2(x, y), vec2(w, h))
}
pub(super) fn picture(ui: &Ui, rect: Rect, icon: &TextureHandle, tint: Color32) {
    ui.painter().image(
        icon.id(),
        rect,
        Rect::from_min_max(pos2(0., 0.), pos2(1., 1.)),
        tint,
    );
}

pub(super) fn label(ui: &Ui, r: Rect, text: &str, size: f32, bold: bool) {
    let p = ui.painter();
    let pos = r.left_center();
    p.text(
        pos,
        Align2::LEFT_CENTER,
        text,
        FontId::proportional(size),
        INK,
    );
    if bold {
        // Reuse the installed CJK font and the glyph atlas for semibold headings.
        p.text(
            pos + vec2(0.65, 0.),
            Align2::LEFT_CENTER,
            text,
            FontId::proportional(size),
            INK,
        );
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Icon {
    Refresh,
    Start,
    Stop,
}

fn paint_icon(ui: &Ui, icon: Icon, center: egui::Pos2, fg: Color32) {
    let p = ui.painter();
    let triangle = |a, b, c| p.add(egui::Shape::convex_polygon(vec![a, b, c], fg, Stroke::NONE));
    match icon {
        Icon::Start => {
            triangle(
                center + vec2(-4., -5.4),
                center + vec2(5.3, 0.),
                center + vec2(-4., 5.4),
            );
        }
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(center, vec2(9., 9.)), 1.5, fg);
        }
        Icon::Refresh => {
            let line = (0..=25)
                .map(|i| center + egui::Vec2::angled(-0.85 - i as f32 * 0.21) * 5.3)
                .collect();
            p.add(egui::Shape::line(line, Stroke::new(1.55_f32, fg)));
            triangle(
                center + vec2(5.4, -6.3),
                center + vec2(5.4, -1.0),
                center + vec2(0.2, -1.3),
            );
        }
    }
}

pub(super) fn action(
    ui: &Ui,
    rect: Rect,
    id: impl std::hash::Hash,
    text: &str,
    enabled: bool,
    selected: Option<Color32>,
    icon: Option<Icon>,
) -> Response {
    let res = ui.interact(
        rect,
        ui.make_persistent_id(id),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let p = ui.painter();
    let hover = (res.hovered() || res.has_focus()) && enabled;
    let pressed = res.is_pointer_button_down_on();
    let (fill, outline, fg) = if !enabled {
        (
            Color32::from_rgb(228, 235, 244),
            Color32::from_rgb(218, 226, 237),
            Color32::from_rgb(102, 120, 143),
        )
    } else if let Some(c) = selected {
        let wash = c.lerp_to_gamma(Color32::WHITE, if hover || pressed { 0.74 } else { 0.89 });
        (
            wash,
            if hover || pressed {
                c
            } else {
                c.lerp_to_gamma(Color32::WHITE, 0.47)
            },
            crate::palette::lettering(wash),
        )
    } else if icon == Some(Icon::Stop) {
        (
            if hover {
                Color32::from_rgb(183, 49, 72)
            } else {
                crate::theme::ERROR
            },
            crate::theme::ERROR,
            Color32::WHITE,
        )
    } else if pressed || (icon == Some(Icon::Start) && hover) {
        (Color32::from_rgb(28, 76, 165), BLUE, Color32::WHITE)
    } else if icon == Some(Icon::Start) {
        (BLUE, BLUE, Color32::WHITE)
    } else if hover {
        (Color32::from_rgb(225, 237, 255), BLUE, BLUE)
    } else {
        (Color32::WHITE, Color32::from_rgb(175, 198, 232), BLUE)
    };
    p.rect(
        rect,
        5.,
        fill,
        Stroke::new(1_f32, outline),
        StrokeKind::Inside,
    );
    let center = rect.center();
    let mut mid = center;
    if let Some(icon) = icon {
        paint_icon(ui, icon, center - vec2(16., 0.), fg);
        mid.x += 9.;
    }
    if let Some(c) = selected {
        p.circle_filled(rect.left_center() + vec2(12., 0.), 4.5, c);
        mid.x += 7.;
    }
    let font = FontId::proportional(if text.len() >= 8 { 12. } else { 14.5 });
    p.text(mid, Align2::CENTER_CENTER, text, font, fg);
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, text));
    if enabled {
        res.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        res
    }
}

pub(super) fn link_button(ui: &Ui, r: Rect, is_open: bool, enabled: bool) -> Response {
    let res = ui.interact(
        Rect::from_min_max(r.min - vec2(63., 0.), r.max),
        ui.make_persistent_id("link"),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = enabled && (res.hovered() || res.has_focus());
    let color = if !enabled {
        Color32::from_rgb(152, 165, 184)
    } else if is_open {
        crate::theme::GREEN
    } else {
        BLUE
    };
    let p = ui.painter();
    let center = r.center();
    let name = if is_open {
        "关闭串口"
    } else {
        "打开串口"
    };
    p.text(
        r.left_center() - vec2(7., 0.),
        Align2::RIGHT_CENTER,
        name,
        FontId::proportional(13.),
        color,
    );
    p.circle(
        center,
        11.25,
        if is_open || hover {
            color
        } else {
            Color32::WHITE
        },
        Stroke::new(1.5_f32, color),
    );
    let pen = Stroke::new(
        1.7_f32,
        if is_open || hover {
            Color32::WHITE
        } else {
            color
        },
    );
    p.line_segment([center - vec2(0., 6.7), center - vec2(0., 0.7)], pen);
    let arc = (0..=28)
        .map(|i| center + vec2(0., 0.5) + egui::Vec2::angled(-0.93 + i as f32 * 0.179) * 5.5)
        .collect();
    p.add(egui::Shape::line(arc, pen));
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, name));
    let res = res.on_hover_text(if !enabled && !is_open {
        "请先选择可用串口"
    } else {
        name
    });
    if enabled {
        res.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        res
    }
}

pub(super) fn combo(
    ui: &Ui,
    rect: Rect,
    id: &'static str,
    selected: &str,
    options: &[impl AsRef<str>],
    enabled: bool,
) -> Option<usize> {
    let enabled = enabled && !options.is_empty();
    let res = ui.interact(
        rect,
        ui.make_persistent_id(id),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hover = enabled && (res.hovered() || res.has_focus());
    ui.painter().rect(
        rect,
        3.,
        if enabled {
            Color32::WHITE
        } else {
            Color32::from_rgb(240, 244, 250)
        },
        Stroke::new(
            1_f32,
            if hover {
                BLUE
            } else {
                Color32::from_rgb(185, 201, 222)
            },
        ),
        StrokeKind::Inside,
    );
    let text = selected.strip_prefix("/dev/").unwrap_or(selected);
    let label_rect = rect.shrink2(vec2(5., 0.));
    let icon_rect =
        Rect::from_center_size(label_rect.right_center() - vec2(6., 0.), vec2(15., 15.));
    let clip = Rect::from_min_max(
        label_rect.min,
        pos2(icon_rect.left() - 1., label_rect.bottom()),
    );
    let p = ui.painter_at(clip);
    let font = FontId::proportional(15.);
    let wide = p
        .layout_no_wrap(text.to_owned(), font.clone(), INK)
        .size()
        .x
        > clip.width();
    let text = if wide && clip.width() >= 160. {
        // The prefix identifies the driver. The suffix often contains the
        // serial number. A hover or an open list shows the complete path.
        let prefix = text.chars().take(10).collect::<String>();
        let suffix = text.chars().rev().take(10).collect::<Vec<_>>();
        format!("{prefix}…{}", suffix.iter().rev().collect::<String>())
    } else if wide {
        let suffix = text.chars().rev().take(5).collect::<Vec<_>>();
        format!("…{}", suffix.iter().rev().collect::<String>())
    } else {
        text.to_owned()
    };
    p.text(
        clip.left_center(),
        Align2::LEFT_CENTER,
        text,
        font,
        if enabled { INK } else { SECONDARY },
    );
    let at = icon_rect.center();
    ui.painter().add(egui::Shape::line(
        vec![at + vec2(-4., -2.), at + vec2(0., 2.), at + vec2(4., -2.)],
        Stroke::new(
            1.45_f32,
            if enabled {
                SECONDARY
            } else {
                Color32::from_gray(170)
            },
        ),
    ));
    res.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::ComboBox, enabled, selected));
    if wide {
        res.clone().on_hover_text(selected);
    }
    if !enabled {
        return None;
    }
    let mut chosen = None;
    let width = if options.iter().any(|s| s.as_ref().len() > 10) {
        272.
    } else {
        rect.width().max(92.)
    };
    Popup::from_toggle_button_response(&res)
        .width(width)
        .show(|ui| {
            ui.set_min_width(width - 14.);
            ScrollArea::vertical().max_height(220.).show(ui, |ui| {
                for (i, item) in options.iter().enumerate() {
                    if ui
                        .selectable_label(selected == item.as_ref(), item.as_ref())
                        .clicked()
                    {
                        chosen = Some(i);
                        ui.close();
                    }
                }
            });
        });
    chosen
}
