//! Categorical colours for thin strokes on white, shared with their buttons.
use egui::Color32;
use std::collections::{HashSet, VecDeque};

// Alternate hue and lightness between neighbouring channels. The table is
// a starting sequence, never a limit on the number of selected channels.
const SERIES: [u32; 24] = [
    0x2867D6, 0xE16A34, 0x009789, 0x8255C7, 0xCB405F, 0x168BB9, 0xBD8115, 0x508C3F, 0xBA4792,
    0x4256A9, 0xBD5037, 0x147965, 0x9B62B1, 0x497EA4, 0xA7621F, 0x748E24, 0xAD3350, 0x0275AA,
    0xCE668D, 0x177D88, 0x965E4D, 0x6A6FC5, 0x437954, 0x815280,
];

fn rgb(code: u32) -> Color32 {
    let [_, r, g, b] = code.to_be_bytes();
    Color32::from_rgb(r, g, b)
}

pub(crate) fn lettering(background: Color32) -> Color32 {
    let c = egui::Rgba::from(background);
    let luminance = 0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b();
    if luminance > 0.179 {
        Color32::from_rgb(7, 17, 31)
    } else {
        Color32::WHITE
    }
}

pub(crate) struct Palette {
    free: VecDeque<Color32>,
    assigned: HashSet<Color32>,
    index: usize,
}
impl Palette {
    pub(crate) fn new() -> Self {
        // Return deselected colours to the tail, as in the Qt version.
        let free = SERIES.map(rgb).into();
        Self {
            free,
            assigned: SERIES.map(rgb).into(),
            index: 0,
        }
    }
    pub(crate) fn take(&mut self) -> Color32 {
        if let Some(c) = self.free.pop_front() {
            return c;
        }
        loop {
            let n = self.index as f64;
            self.index += 1;
            // Distribute further colours across the hue wheel. Variation in
            // saturation and brightness keeps dense palettes from repeating.
            let h = (0.541 + n * 0.618_033_988_749_894_8).fract();
            let s = 0.57 + 0.36 * (n * 0.414_213_562).fract();
            let v = 0.56 + 0.28 * (n * 0.732_050_808).fract();
            let component = |offset: f64| {
                let x = (h * 6. + offset) % 6.;
                (255. * v * (1. - s * x.min(4. - x).clamp(0., 1.))).round() as u8
            };
            let color = Color32::from_rgb(component(5.), component(3.), component(1.));
            let c = egui::Rgba::from(color);
            let light = 0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b();
            if (0.065..=0.293).contains(&light) && self.assigned.insert(color) {
                return color;
            }
        }
    }
    pub(crate) fn release(&mut self, color: Color32) {
        self.free.push_back(color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn wider_than_a_serial_frame_without_a_duplicate_or_pale_stroke() {
        let mut p = Palette::new();
        let mut used = HashSet::new();
        for _ in 0..8192 {
            let color = p.take();
            assert!(used.insert(color));
            let c = egui::Rgba::from(color);
            let light = 0.2126 * c.r() + 0.7152 * c.g() + 0.0722 * c.b();
            assert!(1.05 / (0.05 + light) > 3.0, "{color:?}");
        }
    }
}
