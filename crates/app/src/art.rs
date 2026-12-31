//! The app's artwork in the colours of a theme: the forge behind its name, its logo, the grain of the
//! sidebar and the sky on the send button.
//!
//! T3 Code has artwork for its own look and for the themes that come with it, but not for others.

use gpui::{Hsla, Rgba};
use r3code_core::theme::{Color, color::Oklch};

use crate::theme::Theme;

const FORGE: &str = include_str!("../assets/brand/forge.svg");
/// The R of steel and the glowing 3, as the logo has them in small sizes.
const LOGO: &str = include_str!("../assets/brand/r3-logo.svg");
/// The fine grain of the sidebar, as a tile.
const GRAIN: &str = include_str!("../assets/brand/grain.svg");
const NIGHT_BUTTON: &str = include_str!("../assets/brand/night-button.svg");

/// Drawings as SVG.
pub struct Artwork {
    pub forge: Option<String>,
    pub logo: String,
    pub grain: String,
    pub button: Option<String>,
}

impl Artwork {
    pub fn new(theme: &Theme) -> Self {
        let sidebar = code(theme.sidebar);
        // The forge fades into the sidebar below.
        let forge = theme.has_artwork.then(|| {
            let fade = |part: &str| part.replace("<stop ", &format!("<stop stop-color=\"{sidebar}\" "));
            let forge = match hue(theme.built_in) {
                Some(hue) => recolored(FORGE, |color| turned(color, hue)),
                None => FORGE.to_owned(),
            };
            within(&forge, "id=\"fade\"", "</linearGradient>", fade)
        });
        let logo = if theme.has_artwork {
            LOGO.to_owned()
        } else {
            let text = code(theme.sidebar_title);
            within(LOGO, "id=\"fs8\"", "</linearGradient>", |part| recolored(part, |_| text.clone()))
        };
        let grain = GRAIN.replacen("height=\"256\"/>", &format!("height=\"256\" fill=\"{sidebar}\"/>"), 1);
        let button = theme.has_artwork.then(|| match sky(theme.built_in, theme.is_dark) {
            Some(sky) => recolored(NIGHT_BUTTON, |color| {
                let place = NIGHT.iter().find(|(colors, _)| colors.contains(&color));
                place.map_or_else(|| color.to_owned(), |(_, place)| format!("#{:06x}", sky[*place]))
            }),
            None => NIGHT_BUTTON.to_owned(),
        });
        Self { forge, logo, grain, button }
    }
}

/// The hue that a theme gives to the forge's fire.
fn hue(built_in: Option<&str>) -> Option<f64> {
    Some(match built_in? {
        "t3-chat" => 350.,
        "grove" => 159.,
        "ocean" => 243.,
        "ember" => 37.,
        "iris" => 293.,
        _ => return None,
    })
}

/// Turns the fire's hue to another one. Shades of the fire stay different from each other.
fn turned(color: &str, hue: f64) -> String {
    const FIRE: f64 = 45.;
    let Some(color) = Color::parse(color) else { return color.to_owned() };
    let Oklch { lightness, chroma, hue: own } = color.oklch();
    let color = Oklch { lightness, chroma, hue: (own - FIRE + hue).rem_euclid(360.) }.shown().color();
    let [red, green, blue] = [color.red, color.green, color.blue].map(|channel| (channel * 255.).round() as u8);
    format!("#{red:02x}{green:02x}{blue:02x}")
}

/// The colours of the sky in the drawing, and where a theme's own are in [`sky`].
const NIGHT: [(&[&str], usize); 7] = [
    (&["#32155b"], 0),
    (&["#151443"], 1),
    (&["#07152f"], 2),
    (&["#5165d8", "#4ea4ff"], 3),
    (&["#283075", "#696fea"], 4),
    (&["#a85bea"], 5),
    (&["#e4eaff", "#c8d7ff"], 6),
];

/// The colours of `index.css` for the artwork: the sky's top, middle and bottom, its light, the two
/// colours of the clouds, and the stars.
fn sky(built_in: Option<&str>, is_dark: bool) -> Option<[u32; 7]> {
    let [light, dark] = match built_in? {
        "t3-chat" => [
            [0x753f88, 0x4f2671, 0x2a1b4b, 0xffe6f6, 0xac56a2, 0xa562c5, 0xffecf7],
            [0x5c276f, 0x371a53, 0x1b1336, 0xffd8ee, 0x8d4186, 0x834ba7, 0xffe9f5],
        ],
        "grove" => [
            [0x286548, 0x174a35, 0x0a2c21, 0xc4eed5, 0x54a878, 0xb79b4d, 0xd7f6e2],
            [0x24523a, 0x113323, 0x071d16, 0xb5dfc4, 0x478d66, 0xa9853b, 0xd0ead9],
        ],
        "ocean" => [
            [0x435999, 0x243b71, 0x0f294b, 0xe5faff, 0x4387b1, 0x349dba, 0xf2faff],
            [0x364281, 0x1c2f5d, 0x0b1e39, 0xd9f5ff, 0x3c76a0, 0x268baa, 0xecf6ff],
        ],
        "ember" => [
            [0x8a442c, 0x5c271c, 0x32100d, 0xffd6ba, 0xcb7148, 0xad4b45, 0xffe0c9],
            [0x6a3425, 0x3e1b15, 0x1d0d0b, 0xefc4a9, 0xa85e3f, 0x8f413e, 0xf2d2bc],
        ],
        "iris" => [
            [0x60468e, 0x362e73, 0x18204e, 0xf2eaff, 0x7968b7, 0xb064b8, 0xfaf0fd],
            [0x4e3281, 0x292260, 0x11193d, 0xe8ddff, 0x6556a3, 0x9f53a9, 0xf4eafd],
        ],
        _ => return None,
    };
    Some(if is_dark { dark } else { light })
}

fn code(color: Hsla) -> String {
    let Rgba { r, g, b, .. } = color.into();
    let [r, g, b] = [r, g, b].map(|channel| (channel * 255.).round() as u8);
    format!("#{r:02x}{g:02x}{b:02x}")
}

/// Changes every colour that is written as a number.
fn recolored(svg: &str, change: impl Fn(&str) -> String) -> String {
    let mut changed = String::with_capacity(svg.len());
    let mut rest = svg;
    while let Some(start) = rest.find("=\"#") {
        let start = start + 2;
        let end = start + rest[start..].find('"').unwrap_or(rest.len() - start);
        changed += &rest[..start];
        changed += &change(&rest[start..end]);
        rest = &rest[end..];
    }
    changed + rest
}

/// Changes only the part of a drawing between two texts.
fn within(svg: &str, from: &str, to: &str, change: impl Fn(&str) -> String) -> String {
    let part = svg.find(from).and_then(|start| Some((start, start + svg[start..].find(to)?)));
    match part {
        Some((start, end)) => [&svg[..start], &change(&svg[start..end]), &svg[end..]].concat(),
        None => svg.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use r3code_core::{
        raster,
        theme::{self as core, Appearance, Palette},
    };

    use super::*;

    fn draw(svg: &str) -> raster::Pixels {
        raster::draw(svg.as_bytes(), |_| 1.).unwrap_or_else(|_| panic!("a drawing that is not one"))
    }

    /// The colour of a pixel in the middle of a row, counted from the end.
    fn pixel(pixels: &raster::Pixels, row_from_end: u32) -> [u8; 3] {
        let at = ((pixels.height - row_from_end) * pixels.width + pixels.width / 2) as usize * 4;
        [pixels.bgra[at + 2], pixels.bgra[at + 1], pixels.bgra[at]]
    }

    #[test]
    fn drawings_end_in_the_color_of_the_sidebar() {
        for appearance in [Appearance::Light, Appearance::Dark] {
            let theme = Theme::new(&core::Theme::stock(appearance));
            let Rgba { r, g, b, .. } = theme.sidebar.into();
            let artwork = Artwork::new(&theme);
            let shown = pixel(&draw(&artwork.forge.unwrap()), 1);
            for (shown, wanted) in shown.into_iter().zip([r, g, b]) {
                assert!((f32::from(shown) - wanted * 255.).abs() <= 2., "{appearance:?}");
            }
        }
    }

    #[test]
    fn its_own_look_keeps_the_drawings() {
        let artwork = Artwork::new(&Theme::new(&core::Theme::stock(Appearance::Dark)));
        assert_eq!((&*artwork.logo, artwork.button.as_deref()), (LOGO, Some(NIGHT_BUTTON)));
        assert_eq!(draw(&artwork.forge.unwrap()).bgra, draw(FORGE).bgra);
        assert_eq!(draw(&artwork.grain).bgra, draw(GRAIN).bgra);
    }

    #[test]
    fn themes_that_come_with_t3_code_have_drawings_of_their_own() {
        let mut look = core::Theme::stock(Appearance::Dark);
        look.palette = Palette::built_in("ocean", Appearance::Dark).cloned();
        look.built_in = Some("ocean");
        let artwork = Artwork::new(&Theme::new(&look));
        let button = artwork.button.unwrap();
        assert!(button.contains("#0b1e39") && !button.contains("#07152f"));
        let [red, _, blue] = pixel(&draw(&artwork.forge.unwrap()), 40);
        assert!(blue > red, "the fire is blue");
        // Another theme has the logo and the grain only.
        look.built_in = None;
        let artwork = Artwork::new(&Theme::new(&look));
        assert!(artwork.forge.is_none() && artwork.button.is_none());
        assert!(!artwork.logo.contains("#f1eeec") && artwork.logo.contains("#f96426"));
    }

    #[test]
    fn every_color_of_the_sky_has_a_place() {
        let known: Vec<&str> = NIGHT.iter().flat_map(|(colors, _)| colors.iter().copied()).collect();
        recolored(NIGHT_BUTTON, |color| {
            assert!(known.contains(&color), "{color}");
            String::new()
        });
    }
}
