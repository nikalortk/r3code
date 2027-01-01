//! Which theme and fonts the app has at the moment.

use std::process::{Command, Stdio};

use gpui::{App, WindowAppearance};
use r3code_core::theme::{Appearance, Choice, Choices, css::Styles};

use crate::theme::{self, Fonts};

/// What T3 Code's theme makes of this computer.
pub struct Look {
    choice: Choice,
    /// Every choice that comes after this one.
    later: Option<Choices>,
    system: Appearance,
    families: Families,
    /// How much larger the desktop wants text to be.
    pub text_scale: f32,
}

impl Look {
    pub fn new(choice: Choice, later: Choices, families: Families, text_scale: f32) -> Self {
        // GPUI only finds out once the window is open.
        let system = if choice.follows_system() { system_appearance() } else { None };
        Self { choice, later: Some(later), system: system.unwrap_or_default(), families, text_scale }
    }

    /// Gives everything that is drawn from now on this look.
    pub fn apply(&self, cx: &mut App) {
        let theme = self.choice.theme(self.system);
        theme::set(&theme);
        cx.set_global(self.families.choose(&theme.styles, &cx.text_system().all_font_names()));
    }

    pub fn choose(&mut self, choice: Choice) {
        self.choice = choice;
    }

    /// Returns whether this changes what the app looks like.
    pub fn set_system(&mut self, appearance: WindowAppearance) -> bool {
        let system = match appearance {
            WindowAppearance::Dark | WindowAppearance::VibrantDark => Appearance::Dark,
            WindowAppearance::Light | WindowAppearance::VibrantLight => Appearance::Light,
        };
        let has_changed = self.system != system;
        self.system = system;
        has_changed && self.choice.follows_system()
    }

    pub fn later(&mut self) -> Option<Choices> {
        self.later.take()
    }
}

/// Asks the desktop whether it is dark, as GPUI does later. Nobody waits long for the answer.
fn system_appearance() -> Option<Appearance> {
    let output = Command::new("busctl")
        .args(["--user", "--timeout=1", "call", "org.freedesktop.portal.Desktop", "/org/freedesktop/portal/desktop"])
        .args(["org.freedesktop.portal.Settings", "ReadOne", "ss", "org.freedesktop.appearance", "color-scheme"])
        .stderr(Stdio::null())
        .output()
        .ok()?;
    let answer = String::from_utf8(output.stdout).ok()?;
    match answer.split_whitespace().last()? {
        "1" => Some(Appearance::Dark),
        "0" | "2" => Some(Appearance::Light),
        _ => None,
    }
}

/// Asks the desktop how much larger it wants text to be. T3 Code makes its whole page larger by that.
pub fn text_scale() -> f32 {
    let output = Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "text-scaling-factor"])
        .stderr(Stdio::null())
        .output();
    output.ok().and_then(|output| scale_in(&String::from_utf8(output.stdout).ok()?)).unwrap_or(1.)
}

/// Chromium only knows scales in steps of 1/64.
fn scale_in(answer: &str) -> Option<f32> {
    let scale: f32 = answer.trim().parse().ok()?;
    (0.5..=3.).contains(&scale).then(|| (scale * 64.).round() / 64.)
}

/// This computer's families for the names that stand for any font of a kind.
#[derive(Clone, Debug, Default)]
pub struct Families([Option<String>; 3]);

impl Families {
    const NAMES: [&str; 3] = ["system-ui", "monospace", "sans-serif"];

    /// Asks fontconfig. Other systems need no answer.
    pub fn of_this_computer() -> Self {
        let questions = Self::NAMES.map(|name| {
            Command::new("fc-match").args(["-f", "%{family[0]}", name]).stdout(Stdio::piped()).spawn().ok()
        });
        Self(questions.map(|question| {
            let output = question?.wait_with_output().ok()?;
            String::from_utf8(output.stdout).ok().filter(|family| !family.is_empty())
        }))
    }

    /// Picks the first installed family of the theme's lists, or else of T3 Code's.
    fn choose(&self, styles: &Styles, installed: &[String]) -> Fonts {
        let find = |name: &str| {
            let name = match Self::NAMES.iter().position(|generic| *generic == name) {
                Some(index) => self.0[index].as_deref()?,
                None => name,
            };
            installed.iter().find(|known| known.eq_ignore_ascii_case(name)).cloned()
        };
        let first =
            |own: &[String], usual: &[&str]| own.iter().map(String::as_str).chain(usual.iter().copied()).find_map(find);
        let text =
            ["Inter Variable", "Segoe UI", "system-ui", "sans-serif", "Liberation Sans", "Noto Sans", "DejaVu Sans"];
        let code = [
            "SF Mono",
            "SFMono-Regular",
            "Menlo",
            "Consolas",
            "Liberation Mono",
            "monospace",
            "Noto Sans Mono",
            "DejaVu Sans Mono",
        ];
        Fonts {
            system: first(&[], &text[2..]).unwrap_or_else(|| "sans-serif".into()).into(),
            text: first(&styles.text, &text).unwrap_or_else(|| ".SystemUIFont".into()).into(),
            code: first(&styles.code, &code).unwrap_or_else(|| "monospace".into()).into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_scales_are_those_of_chromium() {
        // Measured in T3 Code's Electron.
        for (answer, scale) in [("1.0\n", 1.), ("1.1818\n", 1.1875), ("0.90000000000000002\n", 0.90625)] {
            assert_eq!(scale_in(answer), Some(scale));
        }
        for answer in ["", "No such schema", "NaN", "0", "40"] {
            assert_eq!(scale_in(answer), None, "{answer}");
        }
    }

    #[test]
    fn a_theme_brings_its_own_fonts() {
        let families = Families([Some("Cantarell".into()), Some("Hack".into()), None]);
        let installed = ["Cantarell", "Hack", "JetBrains Mono", "Liberation Mono"].map(String::from);
        let fonts = |text: &[&str], code: &[&str]| {
            let list = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect();
            let mut styles = Styles::default();
            (styles.text, styles.code) = (list(text), list(code));
            let Fonts { text, code, .. } = families.choose(&styles, &installed);
            [text.to_string(), code.to_string()]
        };
        assert_eq!(fonts(&[], &[]), ["Cantarell", "Liberation Mono"]);
        assert_eq!(fonts(&["JetBrains mono"], &["Missing", "monospace"]), ["JetBrains Mono", "Hack"]);
        assert_eq!(fonts(&["Missing", "sans-serif"], &[]), ["Cantarell", "Liberation Mono"]);
    }
}
