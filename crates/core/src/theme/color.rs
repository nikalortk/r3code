//! Colours as CSS writes them, and what T3 Code does to keep text readable on them.

use std::f64::consts::TAU;

/// Below this luminance a surface counts as dark: black and white text contrast equally with it.
const DARK: f64 = 0.179;

/// Red, green and blue from 0 to 1. Colours that a screen can't show are a little outside of that.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color {
    pub red: f64,
    pub green: f64,
    pub blue: f64,
    pub alpha: f64,
}

/// A colour by how light it looks, how strong it is, and its hue in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Oklch {
    pub lightness: f64,
    pub chroma: f64,
    pub hue: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Lighter,
    Darker,
}

impl Color {
    pub const BLACK: Self = Self::hex(0x000000);
    pub const WHITE: Self = Self::hex(0xffffff);

    pub const fn hex(rgb: u32) -> Self {
        Self {
            red: ((rgb >> 16) & 0xff) as f64 / 255.,
            green: ((rgb >> 8) & 0xff) as f64 / 255.,
            blue: (rgb & 0xff) as f64 / 255.,
            alpha: 1.,
        }
    }

    /// Reads a literal CSS colour.
    pub fn parse(text: &str) -> Option<Self> {
        let text = text.trim();
        if let Some(digits) = text.strip_prefix('#') {
            return Self::parse_hex(digits);
        }
        let Some((name, arguments)) = text.strip_suffix(')').and_then(|text| text.split_once('(')) else {
            if text.eq_ignore_ascii_case("rebeccapurple") {
                return Some(Self::hex(0x663399));
            }
            return text.to_ascii_lowercase().parse::<svgtypes::Color>().ok().map(|named| Self {
                red: f64::from(named.red) / 255.,
                green: f64::from(named.green) / 255.,
                blue: f64::from(named.blue) / 255.,
                alpha: f64::from(named.alpha) / 255.,
            });
        };
        let (parts, alpha) = arguments_of(arguments)?;
        let alpha = match alpha {
            Some(alpha) => number(alpha, 1.)?.clamp(0., 1.),
            None => 1.,
        };
        let [first, second, third] = parts;
        let color = match name.trim().to_ascii_lowercase().as_str() {
            "rgb" | "rgba" => {
                let channel = |part| Some((number(part, 255.)? / 255.).clamp(0., 1.));
                Self { red: channel(first)?, green: channel(second)?, blue: channel(third)?, alpha }
            }
            "hsl" | "hsla" => {
                let percent = |part: &str| Some((number(part.trim_end_matches('%'), 100.)? / 100.).clamp(0., 1.));
                Self::hsl(degrees(first)?, percent(second)?, percent(third)?)
            }
            "oklch" => Oklch {
                lightness: number(first, 1.)?.clamp(0., 1.),
                chroma: number(second, 0.4)?.max(0.),
                hue: degrees(third)?,
            }
            .color(),
            "oklab" => {
                let (a, b) = (number(second, 0.4)?, number(third, 0.4)?);
                Oklch { lightness: number(first, 1.)?.clamp(0., 1.), chroma: a.hypot(b), hue: b.atan2(a).to_degrees() }
                    .color()
            }
            _ => return None,
        };
        Some(Self { alpha, ..color })
    }

    fn parse_hex(digits: &str) -> Option<Self> {
        let digits: Vec<u32> = digits.chars().map(|digit| digit.to_digit(16)).collect::<Option<_>>()?;
        let channel = |index: usize| {
            let byte = match digits.len() {
                3 | 4 => digits.get(index)? * 17,
                6 | 8 => digits.get(index * 2)? * 16 + digits.get(index * 2 + 1)?,
                _ => return None,
            };
            Some(f64::from(byte) / 255.)
        };
        let alpha = if digits.len() % 4 == 0 { channel(3)? } else { 1. };
        Some(Self { red: channel(0)?, green: channel(1)?, blue: channel(2)?, alpha })
    }

    fn hsl(hue: f64, saturation: f64, lightness: f64) -> Self {
        let strength = saturation * lightness.min(1. - lightness);
        let channel = |offset: f64| {
            let place = (offset + hue / 30.).rem_euclid(12.);
            lightness - strength * (place - 3.).min(9. - place).clamp(-1., 1.)
        };
        Self { red: channel(0.), green: channel(8.), blue: channel(4.), alpha: 1. }
    }

    pub fn oklch(self) -> Oklch {
        let [r, g, b] = [self.red, self.green, self.blue].map(linear);
        let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
        let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
        let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
        let a = 1.9779984951 * l - 2.428592205 * m + 0.4505937099 * s;
        let b = 0.0259040371 * l + 0.7827717662 * m - 0.808675766 * s;
        Oklch {
            lightness: 0.2104542553 * l + 0.793617785 * m - 0.0040720468 * s,
            chroma: a.hypot(b),
            hue: b.atan2(a).to_degrees(),
        }
    }

    /// The nearest colour that a screen has, without its transparency.
    pub fn rounded(self) -> Self {
        let round = |channel: f64| (channel.clamp(0., 1.) * 255.).round() / 255.;
        Self { red: round(self.red), green: round(self.green), blue: round(self.blue), alpha: 1. }
    }

    /// Goes from this colour towards the other one.
    pub fn mix(self, other: Self, amount: f64) -> Self {
        let mix = |from: f64, to: f64| from + (to - from) * amount;
        Self {
            red: mix(self.red, other.red),
            green: mix(self.green, other.green),
            blue: mix(self.blue, other.blue),
            alpha: mix(self.alpha, other.alpha),
        }
    }

    /// What this colour looks like on a surface that covers what is beneath it.
    pub fn over(self, surface: Self) -> Self {
        surface.mix(Self { alpha: 1., ..self }, self.alpha)
    }

    pub fn luminance(self) -> f64 {
        // Not quite the curve that screens use, but the one that contrast is defined with.
        let light = |channel: f64| {
            if channel <= 0.03928 { channel / 12.92 } else { ((channel + 0.055) / 1.055).powf(2.4) }
        };
        0.2126 * light(self.red) + 0.7152 * light(self.green) + 0.0722 * light(self.blue)
    }

    pub fn is_dark(self) -> bool {
        self.luminance() < DARK
    }

    /// From 1 for equal colours to 21 for black and white.
    pub fn contrast(self, other: Self) -> f64 {
        let (one, two) = (self.luminance(), other.luminance());
        (one.max(two) + 0.05) / (one.min(two) + 0.05)
    }
}

impl Oklch {
    /// As CSS converts it, so possibly outside of what a screen can show.
    pub fn color(self) -> Color {
        let [red, green, blue] = self.linear().map(|channel| {
            let encoded = if channel.abs() <= 0.0031308 {
                channel.abs() * 12.92
            } else {
                1.055 * channel.abs().powf(1. / 2.4) - 0.055
            };
            encoded.copysign(channel)
        });
        Color { red, green, blue, alpha: 1. }
    }

    fn linear(self) -> [f64; 3] {
        let (sin, cos) = self.hue.to_radians().sin_cos();
        let (a, b) = (self.chroma * cos, self.chroma * sin);
        let l = (self.lightness + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (self.lightness - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (self.lightness - 0.0894841775 * a - 1.291485548 * b).powi(3);
        [
            4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s,
            -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s,
            -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s,
        ]
    }

    /// Loses as much strength as it takes for a screen to show it.
    pub fn shown(self) -> Self {
        const PRECISION: f64 = 0.000001;
        let fits = |chroma| Self { chroma, ..self }.linear().iter().all(|channel| (-0.0001..=1.0001).contains(channel));
        if fits(self.chroma) {
            return self;
        }
        let steps = (self.chroma.max(PRECISION).log2() - PRECISION.log2()).ceil().max(1.) as u32;
        let (mut low, mut high) = (0., self.chroma);
        for _ in 0..steps {
            let middle = (low + high) / 2.;
            if fits(middle) { low = middle } else { high = middle }
        }
        Self { chroma: low, ..self }
    }

    /// Changes only the lightness until the colour contrasts enough with all surfaces.
    pub fn readable_on(self, surfaces: &[Color], contrast: f64, direction: Direction) -> Self {
        let is_enough = |lightness| {
            let color = Self { lightness, ..self }.shown().color().rounded();
            surfaces.iter().all(|surface| color.contrast(*surface) >= contrast)
        };
        if is_enough(self.lightness) {
            return self;
        }
        // The one end is too close to the surfaces, and the other end is as far away as possible.
        let (mut close, mut far) = (self.lightness, if direction == Direction::Lighter { 1. } else { 0. });
        for _ in 0..18 {
            let middle = (close + far) / 2.;
            if is_enough(middle) { far = middle } else { close = middle }
        }
        Self { lightness: far, ..self }
    }
}

fn linear(channel: f64) -> f64 {
    let size = channel.abs();
    let linear = if size <= 0.04045 { size / 12.92 } else { ((size + 0.055) / 1.055).powf(2.4) };
    linear.copysign(channel)
}

/// Splits "1, 2, 3, 4" and "1 2 3 / 4".
fn arguments_of(text: &str) -> Option<([&str; 3], Option<&str>)> {
    let (colors, alpha) = text.split_once('/').map_or((text, None), |(colors, alpha)| (colors, Some(alpha.trim())));
    let mut parts = colors.split(|c: char| c == ',' || c.is_ascii_whitespace()).filter(|part| !part.is_empty());
    let color = [parts.next()?, parts.next()?, parts.next()?];
    let alpha = alpha.or(parts.next());
    parts.next().is_none().then_some((color, alpha))
}

/// `whole` is what 100% stands for.
fn number(text: &str, whole: f64) -> Option<f64> {
    if text.eq_ignore_ascii_case("none") {
        return Some(0.);
    }
    let number = match text.strip_suffix('%') {
        Some(percent) => percent.parse::<f64>().ok()? / 100. * whole,
        None => text.parse().ok()?,
    };
    number.is_finite().then_some(number)
}

fn degrees(text: &str) -> Option<f64> {
    for (unit, circle) in [("deg", 360.), ("grad", 400.), ("rad", TAU), ("turn", 1.)] {
        if let Some(angle) = text.strip_suffix(unit) {
            return Some(number(angle, 1.)? / circle * 360.);
        }
    }
    number(text, 360.)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(text: &str) -> [u8; 4] {
        let color = Color::parse(text).unwrap_or_else(|| panic!("{text} is a colour"));
        [color.red, color.green, color.blue, color.alpha].map(|channel| (channel.clamp(0., 1.) * 255.).round() as u8)
    }

    #[test]
    fn css_colors_are_read() {
        assert_eq!(bytes("#7aa2f7"), [0x7a, 0xa2, 0xf7, 255]);
        assert_eq!(bytes(" #FC08 "), [255, 204, 0, 136]);
        assert_eq!(bytes("#11223344"), [17, 34, 51, 68]);
        assert_eq!(bytes("rgb(12, 34, 56)"), [12, 34, 56, 255]);
        assert_eq!(bytes("rgba(100%, 0%, 50%, 0.5)"), [255, 0, 128, 128]);
        assert_eq!(bytes("rgb(12 34 56 / 25%)"), [12, 34, 56, 64]);
        assert_eq!(bytes("hsl(210 50% 40%)"), [51, 102, 153, 255]);
        assert_eq!(bytes("hsla(0.5turn, 100%, 50%, none)"), [0, 255, 255, 0]);
        assert_eq!(bytes("RebeccaPurple"), [0x66, 0x33, 0x99, 255]);
        assert_eq!(bytes("transparent")[3], 0);
        assert_eq!(bytes("oklch(0.488 0.217 264)"), [27, 78, 216, 255]);
        assert_eq!(bytes("oklab(0.6 0.1 -0.1)"), [159, 99, 186, 255]);
        assert_eq!(bytes("oklch(62.8% 0.2577 29.23deg)"), [255, 0, 0, 255]);
        for wrong in ["", "#12", "#ggg", "var(--x)", "rgb(1 2)", "rgb(1 2 3 4 5)", "oklch(a b c)", "nocolor"] {
            assert_eq!(Color::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn colors_survive_oklch() {
        for rgb in [0x000000, 0xffffff, 0x1a1b26, 0x7aa2f7, 0xff0000, 0x00ff00, 0x0000ff, 0xe33c44] {
            assert_eq!(Color::hex(rgb).oklch().shown().color().rounded(), Color::hex(rgb), "{rgb:06x}");
        }
        // Too strong for a screen.
        let shown = Oklch { lightness: 0.7, chroma: 0.4, hue: 150. }.shown();
        assert!(shown.chroma < 0.25 && shown.lightness == 0.7);
    }

    #[test]
    fn lightness_alone_makes_text_readable() {
        let dim = Color::hex(0x333366).oklch();
        let on_black = dim.readable_on(&[Color::BLACK], 5., Direction::Lighter);
        assert_eq!((on_black.hue, on_black.chroma), (dim.hue, dim.chroma));
        let contrast = on_black.shown().color().rounded().contrast(Color::BLACK);
        assert!((5. ..5.1).contains(&contrast), "{contrast}");
        assert_eq!(dim.readable_on(&[Color::WHITE], 5., Direction::Darker), dim);
    }
}
