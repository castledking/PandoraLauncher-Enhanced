//! Colours as the skin editor's palette and picker need them.

use gpui::Hsla;

/// Straight-alpha red, green, blue and alpha, as stored in a PNG.
pub type Rgba = [u8; 4];

pub const TRANSPARENT: Rgba = [0, 0, 0, 0];

/// The colours offered to start from: greys, bright and dark hues, then skin and hair tones.
pub const PALETTE: [Rgba; 40] = [
    [0x00, 0x00, 0x00, 0xff],
    [0x40, 0x40, 0x40, 0xff],
    [0x80, 0x80, 0x80, 0xff],
    [0xc0, 0xc0, 0xc0, 0xff],
    [0xff, 0xff, 0xff, 0xff],
    [0xff, 0x00, 0x00, 0xff],
    [0xff, 0x80, 0x00, 0xff],
    [0xff, 0xff, 0x00, 0xff],
    [0x80, 0xff, 0x00, 0xff],
    [0x00, 0xff, 0x00, 0xff],
    [0x00, 0xff, 0x80, 0xff],
    [0x00, 0xff, 0xff, 0xff],
    [0x00, 0x80, 0xff, 0xff],
    [0x00, 0x00, 0xff, 0xff],
    [0x80, 0x00, 0xff, 0xff],
    [0xff, 0x00, 0xff, 0xff],
    [0x80, 0x00, 0x00, 0xff],
    [0x80, 0x40, 0x00, 0xff],
    [0x80, 0x80, 0x00, 0xff],
    [0x40, 0x80, 0x00, 0xff],
    [0x00, 0x80, 0x00, 0xff],
    [0x00, 0x80, 0x80, 0xff],
    [0x00, 0x40, 0x80, 0xff],
    [0x00, 0x00, 0x80, 0xff],
    [0xfb, 0xe3, 0xd1, 0xff],
    [0xf5, 0xcb, 0xa7, 0xff],
    [0xe8, 0xae, 0x86, 0xff],
    [0xd2, 0x90, 0x67, 0xff],
    [0xb5, 0x74, 0x4c, 0xff],
    [0x8d, 0x55, 0x36, 0xff],
    [0x6b, 0x3f, 0x28, 0xff],
    [0x46, 0x29, 0x1b, 0xff],
    [0xf4, 0xdf, 0x9c, 0xff],
    [0xd9, 0xb2, 0x5a, 0xff],
    [0xa8, 0x5a, 0x2a, 0xff],
    [0x5c, 0x33, 0x1c, 0xff],
    [0x2c, 0x1c, 0x16, 0xff],
    [0xf2, 0xa6, 0xc4, 0xff],
    [0x9a, 0xc9, 0xee, 0xff],
    [0xb6, 0x9c, 0xe6, 0xff],
];

pub fn to_hsla(color: Rgba) -> Hsla {
    gpui::Rgba {
        r: color[0] as f32 / 255.0,
        g: color[1] as f32 / 255.0,
        b: color[2] as f32 / 255.0,
        a: color[3] as f32 / 255.0,
    }
    .into()
}

/// What's seen of a colour with another one over it, that's only this opaque.
pub fn drawn_over(under: Rgba, over: Rgba, opacity: f32) -> Rgba {
    let over_alpha = over[3] as f32 / 255.0 * opacity;
    if over_alpha <= 0.0 {
        return under;
    }
    if over_alpha >= 1.0 || under[3] == 0 {
        return [over[0], over[1], over[2], (over_alpha * 255.0).round() as u8];
    }
    let under_alpha = under[3] as f32 / 255.0 * (1.0 - over_alpha);
    let alpha = over_alpha + under_alpha;
    let mixed = |channel: usize| {
        let mixed = (over[channel] as f32 * over_alpha + under[channel] as f32 * under_alpha) / alpha;
        mixed.round() as u8
    };
    [mixed(0), mixed(1), mixed(2), (alpha * 255.0).round() as u8]
}

/// `#rrggbb`, followed by the alpha when it isn't fully opaque.
pub fn to_hex(color: Rgba) -> String {
    let [r, g, b, a] = color;
    if a == 255 {
        format!("#{r:02x}{g:02x}{b:02x}")
    } else {
        format!("#{r:02x}{g:02x}{b:02x}{a:02x}")
    }
}

/// Reads `rgb`, `rrggbb` or `rrggbbaa`, with or without a `#`.
pub fn parse_hex(text: &str) -> Option<Rgba> {
    let digits = text.trim().trim_start_matches('#');
    if !digits.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return None;
    }
    let pair = |at: usize| u8::from_str_radix(&digits[at..at + 2], 16).ok();
    match digits.len() {
        3 => {
            let digit = |at: usize| u8::from_str_radix(&digits[at..at + 1], 16).ok().map(|digit| digit * 17);
            Some([digit(0)?, digit(1)?, digit(2)?, 255])
        },
        6 => Some([pair(0)?, pair(2)?, pair(4)?, 255]),
        8 => Some([pair(0)?, pair(2)?, pair(4)?, pair(6)?]),
        _ => None,
    }
}

/// Hue, saturation and value, each from 0 to 1, as the colour picker lays colours out.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Hsv {
    pub hue: f32,
    pub saturation: f32,
    pub value: f32,
}

impl Hsv {
    /// Greys have no hue and black no saturation, so those are kept from `previous` rather than
    /// having the picker jump back to red.
    pub fn from_rgba(color: Rgba, previous: Hsv) -> Self {
        let [r, g, b] = [color[0], color[1], color[2]].map(|channel| channel as f32 / 255.0);
        let max = r.max(g).max(b);
        let range = max - r.min(g).min(b);
        if max <= 0.0 {
            return Hsv { value: 0.0, ..previous };
        }
        if range <= 0.0 {
            return Hsv {
                hue: previous.hue,
                saturation: 0.0,
                value: max,
            };
        }
        let sector = if max == r {
            ((g - b) / range).rem_euclid(6.0)
        } else if max == g {
            (b - r) / range + 2.0
        } else {
            (r - g) / range + 4.0
        };
        Hsv {
            hue: sector / 6.0,
            saturation: range / max,
            value: max,
        }
    }

    pub fn to_rgba(self, alpha: u8) -> Rgba {
        let sector = self.hue.rem_euclid(1.0) * 6.0;
        let chroma = self.value * self.saturation;
        let second = chroma * (1.0 - (sector % 2.0 - 1.0).abs());
        let (r, g, b) = match sector as u32 {
            0 => (chroma, second, 0.0),
            1 => (second, chroma, 0.0),
            2 => (0.0, chroma, second),
            3 => (0.0, second, chroma),
            4 => (second, 0.0, chroma),
            _ => (chroma, 0.0, second),
        };
        let base = self.value - chroma;
        let channel = |channel: f32| ((channel + base) * 255.0).round().clamp(0.0, 255.0) as u8;
        [channel(r), channel(g), channel(b), alpha]
    }
}

/// Lightens (positive) or darkens (negative) by a share of the full range, leaving the hue alone.
pub fn shade(color: Rgba, amount: f32) -> Rgba {
    let [r, g, b, a] = color;
    let channel = |channel: u8| {
        let channel = channel as f32;
        let shaded = if amount >= 0.0 {
            channel + (255.0 - channel) * amount
        } else {
            channel * (1.0 + amount)
        };
        shaded.round().clamp(0.0, 255.0) as u8
    };
    [channel(r), channel(g), channel(b), a]
}

/// How far to shift colours, for what's already painted to become lighter, duller and so on.
#[derive(Clone, Copy, Debug, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Adjustment {
    /// Turns around the colour wheel, from -0.5 to 0.5.
    pub hue: f32,
    /// From -1, which leaves greys, to 1.
    pub saturation: f32,
    /// From -1, which leaves black, to 1, which leaves white.
    pub lightness: f32,
}

impl Adjustment {
    pub fn apply(self, color: Rgba) -> Rgba {
        if color[3] == 0 {
            return color;
        }
        let mut hsv = Hsv::from_rgba(color, Hsv::default());
        hsv.hue = (hsv.hue + self.hue).rem_euclid(1.0);
        hsv.saturation = if self.saturation >= 0.0 {
            // Greys stay grey: there's no hue to bring out
            (hsv.saturation * (1.0 + self.saturation)).min(1.0)
        } else {
            hsv.saturation * (1.0 + self.saturation)
        };
        shade(hsv.to_rgba(color[3]), self.lightness)
    }
}

#[cfg(test)]
mod tests {
    use super::{Adjustment, Hsv, PALETTE, parse_hex, shade, to_hex};

    #[test]
    fn hex_round_trips() {
        for color in PALETTE {
            assert_eq!(parse_hex(&to_hex(color)), Some(color));
        }
        assert_eq!(parse_hex("4a9"), Some([0x44, 0xaa, 0x99, 255]));
        assert_eq!(parse_hex(" #11223380 "), Some([0x11, 0x22, 0x33, 0x80]));
        assert_eq!(to_hex([0x11, 0x22, 0x33, 0x80]), "#11223380");
        for wrong in ["", "#12", "12345", "gggggg", "#1234567", "ééé"] {
            assert_eq!(parse_hex(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn hsv_round_trips_and_keeps_the_hue_of_greys() {
        for color in PALETTE {
            assert_eq!(Hsv::from_rgba(color, Hsv::default()).to_rgba(255), color);
        }
        let previous = Hsv {
            hue: 0.4,
            saturation: 0.7,
            value: 0.9,
        };
        assert_eq!(Hsv::from_rgba([90, 90, 90, 255], previous).hue, 0.4);
        let black = Hsv::from_rgba([0, 0, 0, 255], previous);
        assert_eq!((black.hue, black.saturation, black.value), (0.4, 0.7, 0.0));
    }

    #[test]
    fn shading_moves_towards_white_and_black() {
        assert_eq!(shade([100, 100, 100, 200], 1.0), [255, 255, 255, 200]);
        assert_eq!(shade([100, 100, 100, 200], -1.0), [0, 0, 0, 200]);
        assert_eq!(shade([100, 50, 0, 255], 0.0), [100, 50, 0, 255]);
        assert_eq!(shade([100, 50, 0, 255], -0.5), [50, 25, 0, 255]);
    }

    #[test]
    fn adjusting_turns_hues_and_leaves_empty_pixels() {
        let third = Adjustment {
            hue: 1.0 / 3.0,
            ..Default::default()
        };
        assert_eq!(third.apply([255, 0, 0, 255]), [0, 255, 0, 255]);
        let grey = Adjustment {
            saturation: -1.0,
            ..Default::default()
        };
        assert_eq!(grey.apply([200, 10, 10, 255]), [200, 200, 200, 255]);
        assert_eq!(third.apply([255, 0, 0, 0]), [255, 0, 0, 0]);
        assert_eq!(Adjustment::default().apply([12, 200, 99, 77]), [12, 200, 99, 77]);
    }
}
