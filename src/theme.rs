use egui::{
    Color32, ColorImage, Context, FontData, FontDefinitions, FontFamily, FontId, IconData,
    TextStyle, TextureHandle, TextureOptions, Visuals,
};
use image::ImageFormat;
use std::{fs, sync::Arc};

pub(crate) const BLUE: Color32 = Color32::from_rgb(38, 96, 200);
pub(crate) const INK: Color32 = Color32::from_rgb(21, 32, 49);
pub(crate) const SECONDARY: Color32 = Color32::from_rgb(57, 78, 102);
pub(crate) const ERROR: Color32 = Color32::from_rgb(198, 51, 76);
pub(crate) const WARNING: Color32 = Color32::from_rgb(129, 65, 7);
pub(crate) const GREEN: Color32 = Color32::from_rgb(22, 140, 92);

// The public checkout uses the platform's icon and theme background.
macro_rules! optional_asset {
    ($name:ident, $flag:ident, $file:literal) => {
        #[cfg($flag)]
        pub(crate) const $name: Option<&[u8]> = Some(include_bytes!(concat!("../assets/", $file)));
        #[cfg(not($flag))]
        pub(crate) const $name: Option<&[u8]> = None;
    };
}

optional_asset!(ICON, app_icon, "tubiao.ico");
optional_asset!(SIDEBAR, sidebar_background, "sidebar.png");
optional_asset!(MARK, settings_mark, "organization.png");
optional_asset!(BACKGROUND, legacy_background, "image_bg.png");

pub(crate) fn viewport() -> egui::ViewportBuilder {
    let builder = egui::ViewportBuilder::default();
    match icon() {
        Some(icon) => builder.with_icon(icon),
        None => builder,
    }
}

pub(crate) fn icon() -> Option<IconData> {
    let image = image::load_from_memory_with_format(ICON?, ImageFormat::Ico)
        .expect("application icon")
        .into_rgba8();
    Some(IconData {
        width: image.width(),
        height: image.height(),
        rgba: image.into_raw(),
    })
}

pub(crate) struct Artwork {
    pub(crate) background: Option<TextureHandle>,
}

impl Artwork {
    pub(crate) fn load(ctx: &Context) -> Self {
        let background = BACKGROUND.map(|bytes| {
            let image =
                image::load_from_memory_with_format(bytes, ImageFormat::Png).expect("bundled PNG");
            let data = ColorImage::from_rgba_unmultiplied(
                [image.width() as usize, image.height() as usize],
                image.to_rgba8().as_raw(),
            );
            ctx.load_texture("background", data, TextureOptions::LINEAR)
        });
        Self { background }
    }
}

fn font_candidates() -> (Vec<String>, Vec<String>) {
    #[cfg(windows)]
    {
        let windows = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".to_string());
        let names = |files: &[&str]| {
            files
                .iter()
                .map(|file| format!(r"{windows}\Fonts\{file}"))
                .collect()
        };
        (
            names(&["msyh.ttc", "msyh.ttf", "simhei.ttf", "simsun.ttc"]),
            names(&["times.ttf"]),
        )
    }
    #[cfg(target_os = "macos")]
    {
        (
            vec![
                "/System/Library/Fonts/Hiragino Sans GB.ttc".into(),
                "/System/Library/Fonts/STHeiti Light.ttc".into(),
                "/System/Library/Fonts/PingFang.ttc".into(),
            ],
            vec![
                "/System/Library/Fonts/Supplemental/Times New Roman.ttf".into(),
                "/System/Library/Fonts/Times.ttc".into(),
            ],
        )
    }
    #[cfg(not(any(windows, target_os = "macos")))]
    {
        (
            vec![
                "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc".into(),
                "/usr/share/fonts/truetype/wqy/wqy-microhei.ttc".into(),
            ],
            vec!["/usr/share/fonts/truetype/liberation2/LiberationSerif-Regular.ttf".into()],
        )
    }
}

fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let (cjk, axis) = font_candidates();
    let find = |paths: Vec<String>| paths.iter().find_map(|p| fs::read(p).ok());
    if let Some(data) = find(cjk) {
        fonts.font_data.insert(
            "cjk".into(),
            Arc::new(FontData::from_owned(data).tweak(egui::FontTweak {
                // Align the CJK glyphs with the Latin digits and icon centres.
                // Hiragino Sans GB sits high, Microsoft YaHei slightly low.
                y_offset_factor: if cfg!(target_os = "macos") {
                    0.265
                } else if cfg!(windows) {
                    -0.065
                } else {
                    0.
                },
                ..Default::default()
            })),
        );
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts
                .families
                .get_mut(&family)
                .unwrap()
                .push("cjk".to_owned());
        }
    }
    let mut numbers = fonts.families[&FontFamily::Proportional].clone();
    if let Some(data) = find(axis) {
        fonts
            .font_data
            .insert("times".into(), Arc::new(FontData::from_owned(data)));
        numbers.insert(0, "times".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("axis".into()), numbers);
    fonts
}

pub(crate) fn install(ctx: &Context) {
    ctx.set_fonts(fonts());
    ctx.set_theme(egui::Theme::Light);
    ctx.options_mut(|o| o.zoom_with_keyboard = false);
    ctx.style_mut(|style| {
        style.visuals = Visuals::light();
        style.visuals.override_text_color = Some(INK);
        style.visuals.panel_fill = Color32::WHITE;
        style.visuals.window_fill = Color32::WHITE;
        style.visuals.selection.bg_fill = Color32::from_rgb(199, 222, 254);
        style.visuals.selection.stroke.color = BLUE;
        style.visuals.widgets.hovered.weak_bg_fill = Color32::from_rgb(224, 236, 253);
        style.visuals.widgets.active.weak_bg_fill = Color32::from_rgb(209, 227, 255);
        style.spacing.interact_size.y = 23.;
        style.spacing.item_spacing = egui::vec2(6., 5.);
        style.spacing.button_padding = egui::vec2(7., 3.);
        style
            .text_styles
            .insert(TextStyle::Body, FontId::proportional(15.));
        style
            .text_styles
            .insert(TextStyle::Button, FontId::proportional(15.));
        style
            .text_styles
            .insert(TextStyle::Small, FontId::proportional(13.));
        style.animation_time = 0.08;
    });
}
