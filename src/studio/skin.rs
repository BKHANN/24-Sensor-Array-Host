use egui::*;
include!("tokens.rs");
pub const NAMES: [&str; 6] = ["石墨灰", "钴蓝", "陶土橙", "松针绿", "鸢尾紫", "琥珀金"];
pub fn rgb(value: u32) -> Color32 {
    let [_, r, g, b] = value.to_be_bytes();
    Color32::from_rgb(r, g, b)
}
pub fn tint(a: Color32, b: Color32, t: f32) -> Color32 {
    let mix = |x: u8, y: u8| (x as f32 * (1. - t) + y as f32 * t).round() as u8;
    Color32::from_rgb(mix(a.r(), b.r()), mix(a.g(), b.g()), mix(a.b(), b.b()))
}

fn luminance(color: Color32) -> f32 {
    let channel = |v: u8| {
        let x = f32::from(v) / 255.;
        if x <= 0.04045 {
            x / 12.92
        } else {
            ((x + 0.055) / 1.055).powf(2.4)
        }
    };
    channel(color.r()) * 0.2126 + channel(color.g()) * 0.7152 + channel(color.b()) * 0.0722
}

#[derive(Clone, Copy, PartialEq)]
pub struct Skin {
    pub index: usize,
    pub dark: bool,
    pub small: bool,
    pub d: f32,
    pub side: Color32,
    pub back: Color32,
    pub paper: Color32,
    pub ink: Color32,
    pub muted: Color32,
    pub primary: Color32,
    pub on: Color32,
    pub grid: Color32,
    pub edge: Color32,
    pub hover: Color32,
    pub ok: Color32,
    pub warn: Color32,
    pub bad: Color32,
    pub focus: Color32,
}
impl Skin {
    pub fn new(index: usize, dark: bool, scale: i8, small: bool) -> Self {
        let index = index.min(5);
        let [side, back, paper, ink, muted, primary, on] =
            PALETTE[index + 6 * usize::from(dark)].map(rgb);
        let [ok, warn, bad, focus] = if dark {
            [0x84dbab, 0xffc063, 0xff9497, 0x94c0ff]
        } else {
            [0x176341, 0x8e4d05, 0xb12b3c, 0x2155ad]
        }
        .map(rgb);
        Self {
            index,
            dark,
            small,
            d: scale.clamp(-1, 1) as f32,
            side,
            back,
            paper,
            ink,
            muted,
            primary,
            on,
            ok,
            warn,
            bad,
            focus,
            grid: tint(paper, ink, if dark { 0.12 } else { 0.115 }),
            edge: tint(paper, ink, 0.36),
            hover: tint(side, ink, 0.068),
        }
    }
    pub fn title_height(self) -> f32 {
        if self.small { 40. } else { 46. }
    }
    pub fn button_edge(self) -> Stroke {
        stroke(1., tint(self.paper, self.ink, 0.24))
    }
    pub fn field_edge(self) -> Color32 {
        rgb(if self.dark { 0x999999 } else { 0x777777 })
    }
    pub fn color(self, n: usize, manual: Option<[u8; 3]>) -> Color32 {
        if let Some(rgb) = manual {
            return self.curve_color(rgb);
        }
        if n < 4 {
            return rgb(KEYS[self.index][n + 4 * usize::from(self.dark)]);
        }
        let n = if n < 32 { n } else { n % 24 };
        rgb(SERIES[n / 4][n % 4 + 4 * usize::from(!self.dark)])
    }
    // Keep the picked RGB in preferences. Only correct the displayed stroke,
    // independently on the current plot and on the light export background.
    pub fn curve_color(self, [r, g, b]: [u8; 3]) -> Color32 {
        let c = Color32::from_rgb(r, g, b);
        let paper = luminance(self.paper);
        let ratio = |v| {
            let line = luminance(v);
            (line.max(paper) + 0.05) / (line.min(paper) + 0.05)
        };
        if ratio(c) >= 3.0 {
            return c;
        }
        let end = if self.dark {
            Color32::WHITE
        } else {
            Color32::BLACK
        };
        for n in 1..=32 {
            let adjusted = tint(c, end, n as f32 / 32.);
            if ratio(adjusted) >= 3.0 {
                return adjusted;
            }
        }
        end
    }
    pub fn size(self, n: f32) -> f32 {
        if n >= 12. {
            (n + self.d).max(12.)
        } else {
            (n + self.d).max(11.)
        }
    }
    pub fn text(self, label: impl Into<String>, size: f32) -> RichText {
        RichText::new(label).size(self.size(size)).color(self.ink)
    }
    pub fn sub(self, label: impl Into<String>) -> RichText {
        RichText::new(label).size(self.size(12.)).color(self.muted)
    }
    pub fn height(self) -> f32 {
        if self.small { 28. } else { 34. }
    }
    pub fn field(self, value: &mut String) -> TextEdit<'_> {
        TextEdit::singleline(value)
            .min_size(vec2(0., self.height()))
            .vertical_align(Align::Center)
    }
    pub fn panel(self, pad: i8) -> Frame {
        Frame::new()
            .corner_radius(8)
            .fill(self.paper)
            .stroke(stroke(1., self.grid))
            .inner_margin(pad)
    }
    pub fn apply(self, ctx: &Context) {
        ctx.set_theme(if self.dark { Theme::Dark } else { Theme::Light });
        ctx.style_mut(|s| {
            let mut v = if self.dark {
                Visuals::dark()
            } else {
                Visuals::light()
            };
            v.override_text_color = Some(self.ink);
            v.panel_fill = self.back;
            v.window_fill = self.paper;
            v.extreme_bg_color = self.paper;
            v.faint_bg_color = self.side;
            v.hyperlink_color = self.focus;
            v.warn_fg_color = self.warn;
            v.error_fg_color = self.bad;
            v.selection.bg_fill = tint(self.paper, self.primary, 0.16);
            v.selection.stroke = stroke(1.4, self.ink);
            v.window_stroke = stroke(1., self.grid);
            v.widgets.noninteractive.bg_stroke = stroke(1., self.grid);
            v.widgets.noninteractive.fg_stroke = stroke(1.3, self.ink);
            v.widgets.inactive.weak_bg_fill = self.paper;
            v.widgets.inactive.bg_fill = self.side;
            // Decorative dividers keep their low contrast. Text inputs and
            // buttons whose outline carries meaning use the control stroke.
            v.widgets.inactive.bg_stroke = stroke(1., self.field_edge());
            v.widgets.inactive.fg_stroke = stroke(1.3, self.ink);
            for w in [
                &mut v.widgets.hovered,
                &mut v.widgets.active,
                &mut v.widgets.open,
            ] {
                w.weak_bg_fill = self.hover;
                w.bg_fill = self.hover;
                w.bg_stroke = stroke(1., self.field_edge());
                w.fg_stroke = stroke(1.5, self.ink);
                w.corner_radius = CornerRadius::same(6);
                w.expansion = 0.;
            }
            v.widgets.inactive.corner_radius = CornerRadius::same(6);
            v.widgets.active.bg_stroke = stroke(2., self.focus);
            s.visuals = v;
            s.interaction.selectable_labels = false;
            s.spacing.item_spacing = if self.small {
                vec2(5., 4.)
            } else {
                vec2(8., 7.)
            };
            s.spacing.button_padding = vec2(if self.small { 8. } else { 11. }, 4.);
            s.spacing.interact_size.y = self.height();
            s.spacing.text_edit_width = 138.;
            s.spacing.combo_width = 104.;
            s.animation_time = 0.105;
            for (k, n) in [
                (TextStyle::Heading, 16.),
                (TextStyle::Body, 14.),
                (TextStyle::Small, 12.),
                (TextStyle::Button, 13.),
            ] {
                s.text_styles.insert(k, FontId::proportional(self.size(n)));
            }
            s.text_styles
                .insert(TextStyle::Monospace, FontId::monospace(self.size(13.)));
        });
    }
    pub fn button(self, ui: &mut Ui, label: &str, enabled: bool) -> Response {
        let response = ui.add_enabled(
            enabled,
            Button::new(RichText::new(label).size(self.size(13.)))
                .corner_radius(6)
                .stroke(self.button_edge()),
        );
        focus(ui, &response, self);
        response
    }
    pub fn compact_button(self, ui: &mut Ui, label: &str) -> Response {
        let response = ui.add(
            Button::new(self.text(label, 12.))
                .small()
                .min_size(vec2(0., 24.))
                .corner_radius(6)
                .stroke(self.button_edge()),
        );
        focus(ui, &response, self);
        response
    }
    pub fn primary(self, ui: &mut Ui, label: &str, enabled: bool) -> Response {
        let fill = if enabled {
            self.primary
        } else {
            tint(self.paper, self.primary, 0.46)
        };
        let resp = ui.add_enabled(
            enabled,
            Button::new(RichText::new(label).size(self.size(13.)).color(self.on))
                .fill(fill)
                .corner_radius(6)
                .stroke(Stroke::NONE)
                .min_size(vec2(0., self.height())),
        );
        if resp.hovered() {
            ui.painter()
                .rect_filled(resp.rect, 6, Color32::from_white_alpha(24));
        }
        focus(ui, &resp, self);
        resp
    }
    pub fn pill(self, ui: &mut Ui, txt: &str, color: Color32) {
        let font = FontId::proportional(self.size(12.));
        let galley = ui.painter().layout_no_wrap(txt.into(), font, color);
        let (r, response) = ui.allocate_exact_size(galley.size() + vec2(14., 7.), Sense::hover());
        response.widget_info(|| WidgetInfo::labeled(WidgetType::Label, true, txt));
        ui.painter()
            .rect_filled(r, 5, tint(self.paper, color, 0.085));
        ui.painter()
            .galley(r.center() - galley.size() * 0.5, galley, color);
    }
    pub fn dot(self, ui: &mut Ui, color: Color32, label: &str) {
        let (r, _) = ui.allocate_exact_size(vec2(9., 14.), Sense::hover());
        ui.painter().circle_filled(r.center(), 3.35, color);
        ui.label(RichText::new(label).color(color).size(self.size(12.)));
    }
}
/// Reserve a whole column even if the value is missing or just one digit.
pub fn cell(ui: &mut Ui, width: f32, height: f32, align: Align, widget: impl Widget) -> Response {
    let size = vec2(width, height);
    let layout = match align {
        Align::Min => Layout::left_to_right(Align::Center),
        Align::Max => Layout::right_to_left(Align::Center),
        Align::Center => Layout::centered_and_justified(Direction::LeftToRight),
    };
    ui.allocate_ui_with_layout(size, layout, |ui| {
        ui.set_min_size(size);
        ui.add(widget)
    })
    .inner
}

// Preserve text-edit values, selection, and built-in accessibility actions.
// Supply the channel or row name only when a native reader requests a tree.
pub fn name_control(r: &Response, label: impl FnOnce() -> String) {
    r.ctx
        .accesskit_node_builder(r.id, |node| node.set_label(label()));
}

pub fn focus(ui: &Ui, r: &Response, s: Skin) {
    if r.has_focus() {
        ui.painter().rect_stroke(
            r.rect.expand(1.),
            6,
            stroke(2., s.focus),
            StrokeKind::Outside,
        );
    }
}
#[derive(Clone, Copy)]
pub enum Icon {
    Side,
    Plus,
    Wave,
    Heat,
    Gas,
    Script,
    Plug,
    Clock,
    Settings,
    Open,
    Warn,
    Check,
    Stop,
    Menu,
    Close,
    Chevron,
    Play,
}
pub fn icon(p: &Painter, c: Pos2, k: Icon, size: f32, col: Color32) {
    let scale = size / 20.;
    let stroke = self::stroke((1.55 * scale).max(1.2), col);
    let pt = |x: f32, y: f32| c + vec2(x - 10., y - 10.) * scale;
    let line = |a: &[(f32, f32)]| {
        p.add(Shape::line(
            a.iter().map(|&(x, y)| pt(x, y)).collect(),
            stroke,
        ));
    };
    let circle = |x, y, r: f32| {
        p.circle_stroke(pt(x, y), r * scale, stroke);
    };
    let rect = |x, y, w, h| {
        p.rect_stroke(
            Rect::from_min_max(pt(x, y), pt(w, h)),
            2,
            stroke,
            StrokeKind::Middle,
        );
    };
    match k {
        Icon::Side => {
            rect(1.5, 2.5, 18.5, 17.5);
            line(&[(7., 3.), (7., 17.)])
        }
        Icon::Plus => {
            line(&[(3., 10.), (17., 10.)]);
            line(&[(10., 3.), (10., 17.)])
        }
        Icon::Wave => line(&[
            (1., 11.),
            (5., 11.),
            (8., 3.),
            (12., 17.),
            (15., 9.),
            (19., 9.),
        ]),
        Icon::Heat => {
            for x in [4., 10., 16.] {
                line(&[(x - 1., 14.), (x - 1.5, 11.), (x + 1., 7.), (x, 3.)])
            }
            line(&[(2., 17.), (18., 17.)])
        }
        Icon::Gas => {
            line(&[(2., 6.), (11., 6.), (13., 4.), (12., 2.), (10., 2.)]);
            line(&[(2., 10.), (16., 10.), (18., 8.), (18., 6.)]);
            line(&[(4., 14.), (12., 14.), (14., 16.), (13., 18.), (11., 18.)])
        }
        Icon::Script => {
            rect(4., 1., 17., 19.);
            for y in [6., 10., 14.] {
                line(&[(7., y), (14., y)])
            }
        }
        Icon::Plug => {
            line(&[(6., 2.), (6., 7.)]);
            line(&[(14., 2.), (14., 7.)]);
            rect(3., 7., 17., 14.);
            line(&[(10., 14.), (10., 19.)])
        }
        Icon::Clock => {
            circle(10., 10., 7.7);
            line(&[(10., 5.), (10., 10.), (14., 12.)])
        }
        Icon::Settings => {
            circle(10., 10., 6.2);
            circle(10., 10., 2.4);
            for j in 0..8 {
                let v = Vec2::angled(j as f32 * std::f32::consts::FRAC_PI_4) * scale;
                p.line_segment([c + v * 6., c + v * 8.5], self::stroke(2.2 * scale, col));
            }
        }
        Icon::Open => line(&[
            (2., 17.),
            (2., 4.),
            (8., 4.),
            (10., 6.),
            (17., 6.),
            (17., 9.),
            (5., 9.),
            (2., 17.),
            (17., 17.),
            (19., 9.),
            (16., 9.),
        ]),
        Icon::Warn => {
            line(&[(10., 2.), (19., 17.), (1., 17.), (10., 2.)]);
            line(&[(10., 8.), (10., 11.)]);
            p.circle_filled(pt(10., 14.), 1., col);
        }
        Icon::Check => line(&[(3., 10.), (8., 15.), (17., 5.)]),
        Icon::Stop => {
            p.rect_filled(Rect::from_center_size(c, Vec2::splat(size * 0.57)), 2, col);
        }
        Icon::Menu => {
            for x in [4., 10., 16.] {
                p.circle_filled(pt(x, 10.), 1.4 * scale, col);
            }
        }
        Icon::Chevron => line(&[(4., 7.), (10., 13.), (16., 7.)]),
        Icon::Play => {
            p.add(Shape::convex_polygon(
                vec![pt(4., 2.), pt(17., 10.), pt(4., 18.)],
                col,
                Stroke::NONE,
            ));
        }
        Icon::Close => {
            line(&[(5., 5.), (15., 15.)]);
            line(&[(5., 15.), (15., 5.)])
        }
    }
}
pub fn tool(ui: &mut Ui, s: Skin, k: Icon, name: &str) -> Response {
    let (r, resp) = ui.allocate_exact_size(vec2(28., 28.), Sense::click());
    if resp.hovered() {
        ui.painter().rect_filled(r, 6, s.hover);
    }
    icon(ui.painter(), r.center(), k, 17., s.muted);
    resp.widget_info(|| WidgetInfo::labeled(WidgetType::Button, true, name));
    focus(ui, &resp, s);
    resp.on_hover_text(name)
        .on_hover_cursor(CursorIcon::PointingHand)
}

pub fn within<R>(
    ui: &mut Ui,
    id: impl std::hash::Hash,
    rect: Rect,
    add: impl FnOnce(&mut Ui) -> R,
) -> R {
    let mut inner = ui.new_child(
        UiBuilder::new()
            .id_salt(id)
            .max_rect(rect)
            .layout(Layout::top_down(Align::Min)),
    );
    inner.set_clip_rect(ui.clip_rect().intersect(rect.expand(0.5)));
    add(&mut inner)
}

pub fn hms(sec: u64) -> String {
    format!("{:02}:{:02}:{:02}", sec / 3600, (sec % 3600) / 60, sec % 60)
}
pub fn count_opt(v: Option<u64>) -> String {
    v.map_or_else(|| "—".into(), |n| n.to_string())
}
pub fn right<R>(ui: &mut Ui, f: impl FnOnce(&mut Ui) -> R) -> R {
    ui.with_layout(Layout::right_to_left(Align::Center), f)
        .inner
}
pub fn stroke(w: f32, color: Color32) -> Stroke {
    Stroke::new(w, color)
}

#[test]
fn themes_preserve_readable_text_controls_and_plot_contrast() {
    let contrast = |a, b| {
        let x = luminance(a);
        let y = luminance(b);
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    };
    for index in 0..NAMES.len() {
        for dark in [false, true] {
            let skin = Skin::new(index, dark, 0, false);
            for bg in [skin.paper, skin.back, skin.side] {
                for fg in [skin.ink, skin.muted, skin.primary] {
                    assert!(contrast(fg, bg) >= 4.5, "{index} {dark} {fg:?} {bg:?}");
                }
                assert!(contrast(skin.focus, bg) >= 3.);
                assert!(contrast(skin.field_edge(), bg) >= 3.);
            }
            assert!(contrast(skin.primary, skin.on) >= 4.5);
            for i in 0..32 {
                assert!(contrast(skin.color(i, None), skin.paper) >= 3.);
            }
            for rgb in [
                [0, 0, 0],
                [255, 255, 255],
                [0, 255, 0],
                [4, 20, 51],
                [128, 128, 128],
            ] {
                let display = skin.color(0, Some(rgb));
                let original = Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                assert!(contrast(display, skin.paper) >= 3.);
                if contrast(original, skin.paper) >= 3. {
                    assert_eq!(display, original);
                }
            }
        }
    }
}
