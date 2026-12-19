// Adapted from RustTV (damienmiheev/rusttv, commit 1247e22), licensed MIT.
// See THIRD_PARTY and LICENSE-MIT.
use crate::model::Tile;

/// The hero backdrop for a tile: a soft glow of its main colour on a dark base.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Glow {
    pub base: [u8; 3],
    pub colour: [u8; 3],
    pub x: f32,
    pub y: f32,
    pub strength: f32,
}

impl Glow {
    /// Renders the backdrop as a small RGB picture of a 16:9 screen `width`
    /// wide, keeping only its top `height` rows. The GPU scales it up, so one
    /// texture draw replaces several full-screen gradient fills.
    pub fn paint(&self, width: u32, height: u32, page: [u8; 3], right_to_left: bool) -> Vec<u8> {
        let mix = |colour: [f32; 3], over: [f32; 3], alpha: f32| {
            [0, 1, 2].map(|i| colour[i] + (over[i] - colour[i]) * alpha)
        };
        let float = |colour: [u8; 3]| colour.map(f32::from);
        let (w, h) = (width as f32, width as f32 * 9.0 / 16.0);
        let (base, glow, page) = (float(self.base), float(self.colour), float(page));
        let glow_x = if right_to_left { 1.0 - self.x } else { self.x } * w;
        let glow_y = self.y * h;
        let radius = w * 1.3 / 2.0;
        let scrim_end = h * 780.0 / 1080.0;
        let fade_start = h * 400.0 / 1080.0;
        let mut rgb = Vec::with_capacity((width * height * 3) as usize);
        for row in 0..height {
            let py = row as f32 + 0.5;
            for column in 0..width {
                let px = column as f32 + 0.5;
                let distance = ((px - glow_x).powi(2) + (py - glow_y).powi(2)).sqrt() / radius;
                let glow_alpha = if distance < 0.3 {
                    1.0 - 0.55 * distance / 0.3
                } else if distance < 0.7 {
                    0.45 * (1.0 - (distance - 0.3) / 0.4)
                } else {
                    0.0
                };
                let mut colour = mix(base, glow, glow_alpha * self.strength);
                if py < scrim_end {
                    let from_start = if right_to_left { 1.0 - px / w } else { px / w };
                    let scrim = if from_start < 0.4 {
                        0.85 - 0.45 * from_start / 0.4
                    } else if from_start < 0.7 {
                        0.4 * (1.0 - (from_start - 0.4) / 0.3)
                    } else {
                        0.0
                    };
                    colour = mix(colour, page, scrim);
                    if py >= fade_start {
                        colour = mix(colour, page, (py - fade_start) / (scrim_end - fade_start));
                    }
                } else {
                    colour = page;
                }
                rgb.extend(colour.map(|value| value.round().clamp(0.0, 255.0) as u8));
            }
        }
        rgb
    }
}

fn hex_color(color: &str) -> [u8; 3] {
    let digits = color.trim_start_matches('#');
    let rgb = u32::from_str_radix(digits.get(..6).unwrap_or("1c1f26"), 16).unwrap_or(0x1c1f26);
    [(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8]
}

/// Derives the glow from the tile's icon pixels when they are readable,
/// falling back to the tile colour for SVG icons and missing artwork.
pub fn glow_for_tile(tile: &Tile, image: Option<&slint::Image>) -> Glow {
    let colour = hex_color(&tile.color);
    let (glow_colour, x, y, strength) = match image.and_then(|image| image.to_rgba8()) {
        Some(buffer) => {
            let pixels = buffer.as_slice();
            let stride = buffer.width().max(1) as f32;
            let rows = buffer.height().max(1) as f32;
            let mut sum = [0u32; 3];
            let mut weight = 0.0f32;
            let mut center = [0.0f32; 2];
            let mut seen = 0u32;
            for (index, pixel) in pixels.iter().enumerate() {
                if pixel.a < 128 {
                    continue;
                }
                let r = u32::from(pixel.r);
                let g = u32::from(pixel.g);
                let b = u32::from(pixel.b);
                let max = r.max(g).max(b);
                let min = r.min(g).min(b);
                let saturation = max.saturating_sub(min);
                let importance = 1.0 + f32::from(saturation as u8) / 255.0;
                sum[0] += r;
                sum[1] += g;
                sum[2] += b;
                weight += importance;
                center[0] += (index % buffer.width() as usize) as f32 * importance;
                center[1] += (index / buffer.width() as usize) as f32 * importance;
                seen += 1;
            }
            if seen == 0 || weight == 0.0 {
                (colour, 0.5, 0.5, 0.0)
            } else {
                let average = sum.map(|total| (total / seen) as u8);
                let bright = average.iter().copied().max().unwrap_or(0) > 24;
                (
                    if bright { average } else { colour },
                    (center[0] / weight / stride).clamp(0.0, 1.0),
                    (center[1] / weight / rows).clamp(0.0, 1.0),
                    if bright { 0.75 } else { 0.0 },
                )
            }
        }
        None => (colour, 0.5, 0.5, 0.65),
    };
    let base = colour.map(|value| ((u16::from(value) * 15 + 14) / 29) as u8);
    Glow {
        base,
        colour: glow_colour,
        x,
        y,
        strength,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paint_produces_a_non_flat_backdrop() {
        let glow = Glow {
            base: [12, 18, 28],
            colour: [49, 92, 155],
            x: 0.5,
            y: 0.5,
            strength: 0.8,
        };
        let rgb = glow.paint(320, 130, [14, 16, 20], false);
        assert_eq!(rgb.len(), 320 * 130 * 3);
        let first = &rgb[0..3];
        assert!(rgb.chunks_exact(3).any(|pixel| pixel != first));
        assert!(rgb.chunks_exact(3).any(|pixel| pixel == [14, 16, 20]));
    }

    #[test]
    fn paint_is_mirrored_for_right_to_left() {
        let glow = Glow {
            base: [12, 18, 28],
            colour: [200, 90, 30],
            x: 0.2,
            y: 0.5,
            strength: 1.0,
        };
        let ltr = glow.paint(320, 130, [14, 16, 20], false);
        let rtl = glow.paint(320, 130, [14, 16, 20], true);
        for row in [10usize, 60, 110] {
            for column in [20usize, 160, 300] {
                let left = (row * 320 + column) * 3;
                let right = (row * 320 + (319 - column)) * 3;
                assert_eq!(ltr[left..left + 3], rtl[right..right + 3]);
            }
        }
    }

    #[test]
    fn missing_icon_uses_the_tile_colour() {
        let tile = Tile {
            id: "demo".into(),
            label: "Demo".into(),
            icon: "D".into(),
            color: "#315c9b".into(),
            kind: crate::model::TileKind::App,
            action: crate::model::TileAction::Builtin,
            icon_path: None,
        };
        let glow = glow_for_tile(&tile, None);
        assert_eq!(glow.colour, [49, 92, 155]);
        assert!(glow.strength > 0.0);
    }
}
