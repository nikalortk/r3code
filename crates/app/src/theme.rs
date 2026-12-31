//! T3 Code's default dark theme.

use gpui::{App, Font, FontWeight, Global, Hsla, SharedString, font};

pub const BACKGROUND: Hsla = hex(0x000000);
pub const FOREGROUND: Hsla = hex(0xf5f5f5);
pub const MUTED: Hsla = hex(0xa3a3a3);
pub const CARD: Hsla = hex(0x111111);
pub const MESSAGE: Hsla = hex(0x1e1e1e);
pub const PLAN: Hsla = hex(0x0c0c0c);
pub const BORDER: Hsla = fade(WHITE, 0.08);
/// Between a card's rows and beneath folds.
pub const DIVIDER: Hsla = fade(WHITE, 0.05);
pub const WHITE: Hsla = hex(0xffffff);
pub const CODE: Hsla = fade(WHITE, 0.035);
/// Where an image will be.
pub const FRAME: Hsla = fade(WHITE, 0.018);
/// Opaque, because code moves behind it.
pub const CODE_HEADER: Hsla = hex(0x101010);
pub const CHECKED: Hsla = hex(0x99c8ff);
pub const UNCHECKED: Hsla = hex(0x3b3b3b);
pub const CHECKBOX_LINE: Hsla = hex(0x858585);

/// Of what is chosen, and of places to drop files.
pub const PRIMARY: Hsla = hex(0x346bf1);
pub const LINK: Hsla = hex(0x51a2ff);
pub const FILE_LINK: Hsla = hex(0x0d9ab4);
pub const SUCCESS: Hsla = hex(0x00d492);
/// Of the dots on icons.
pub const DOT_DONE: Hsla = hex(0x00bc7d);
pub const DOT_WORKING: Hsla = hex(0x2b7fff);
pub const DOT_FAILED: Hsla = hex(0xfb414a);
pub const WARNING: Hsla = hex(0xffb900);
pub const ERROR: Hsla = hex(0xff6467);
/// Of the button that stops the agent.
pub const STOP: Hsla = hex(0xe33c44);
/// Of the icon in front of a step that went wrong.
pub const FAILED: Hsla = fade(hex(0xfca5a5), 0.4);
pub const CLAUDE: Hsla = hex(0xd97757);

pub const SIDEBAR_FOREGROUND: Hsla = hex(0xf1f3f7);
pub const SIDEBAR_LABEL: Hsla = hex(0x8f8f8f);
pub const SIDEBAR_ICON: Hsla = hex(0x8b8b8b);

pub const EMERALD: Hsla = hex(0x5ee9b5);
pub const INDIGO: Hsla = hex(0xa3b3ff);
pub const RED: Hsla = hex(0xffa2a2);
pub const VIOLET: Hsla = hex(0xc4b4ff);

/// The same color, more transparent.
pub const fn fade(color: Hsla, opacity: f32) -> Hsla {
    Hsla { a: color.a * opacity, ..color }
}

pub const fn hex(rgb: u32) -> Hsla {
    let r = ((rgb >> 16) & 0xff) as f32 / 255.;
    let g = ((rgb >> 8) & 0xff) as f32 / 255.;
    let b = (rgb & 0xff) as f32 / 255.;
    let max = if r > g && r > b {
        r
    } else if g > b {
        g
    } else {
        b
    };
    let min = if r < g && r < b {
        r
    } else if g < b {
        g
    } else {
        b
    };
    let (l, chroma) = ((max + min) / 2., max - min);
    if chroma == 0. {
        return Hsla { h: 0., s: 0., l, a: 1. };
    }
    let s = if l > 0.5 { chroma / (2. - max - min) } else { chroma / (max + min) };
    let h = if max == r {
        (g - b) / chroma + if g < b { 6. } else { 0. }
    } else if max == g {
        (b - r) / chroma + 2.
    } else {
        (r - g) / chroma + 4.
    };
    Hsla { h: h / 6., s, l, a: 1. }
}

/// The families that text is set in.
#[derive(Clone, Debug)]
pub struct Fonts {
    pub text: SharedString,
    pub code: SharedString,
}

impl Global for Fonts {}

impl Fonts {
    pub fn get(cx: &App) -> &Self {
        cx.global()
    }

    pub fn text(&self, weight: FontWeight) -> Font {
        Font { weight, ..font(self.text.clone()) }
    }

    pub fn code(&self) -> Font {
        font(self.code.clone())
    }

    /// Picks the first installed family of T3 Code's lists. `system` names this computer's default
    /// families for text and code.
    pub fn choose(system: [Option<String>; 2], cx: &App) -> Self {
        let installed = cx.text_system().all_font_names();
        let first = |wanted: &[&str]| {
            wanted.iter().find(|name| installed.iter().any(|known| known == *name)).map(|name| (*name).to_owned())
        };
        let [text, code] = system;
        let has = |family: &String| installed.contains(family);
        let text = first(&["Inter Variable", "Segoe UI"]).or(text.filter(has));
        let code = first(&["SF Mono", "SFMono-Regular", "Menlo", "Consolas", "Liberation Mono"]).or(code.filter(has));
        Self {
            text: text
                .or_else(|| first(&["Liberation Sans", "Noto Sans", "DejaVu Sans"]))
                .unwrap_or_else(|| ".SystemUIFont".into())
                .into(),
            code: code
                .or_else(|| first(&["Noto Sans Mono", "DejaVu Sans Mono"]))
                .unwrap_or_else(|| "monospace".into())
                .into(),
        }
    }
}

/// Asks fontconfig for the default families. Other systems need no answer.
pub fn system_families() -> [Option<String>; 2] {
    ["system-ui", "monospace"].map(|name| {
        let output = std::process::Command::new("fc-match").args(["-f", "%{family[0]}", name]).output().ok()?;
        String::from_utf8(output.stdout).ok().filter(|family| !family.is_empty())
    })
}

#[cfg(test)]
mod tests {
    use gpui::Rgba;

    use super::*;

    #[test]
    fn colors_survive_the_conversion() {
        for rgb in [0x000000, 0xffffff, 0x51a2ff, 0x0d9ab4, 0xd97757, 0xffb900, 0x00d492, 0x346bf1, 0xc4b4ff, 0x8f8f8f]
        {
            let color = Rgba::from(hex(rgb));
            let byte = |channel: f32| (channel * 255.).round() as u32;
            assert_eq!((byte(color.r) << 16) | (byte(color.g) << 8) | byte(color.b), rgb, "{rgb:06x}");
        }
    }
}
