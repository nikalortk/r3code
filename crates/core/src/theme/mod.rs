//! Follows the theme that T3 Code has on this computer.
//!
//! Its desktop app keeps the choice for itself. A theme can also come from the T3 Code server, which
//! any program can give new ones; the desktop app takes over the one that the server names, until
//! someone chooses another. The rules are those of T3 Code's `themePalette.ts`, `useTheme.ts` and
//! `useDefaultTheme.ts`.

pub mod color;
pub mod css;
pub mod palette;
mod storage;
mod syntax;
mod watch;

use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use serde_json::{Map, Value};

#[cfg(test)]
pub use self::syntax::kind;
pub use self::{
    color::Color,
    palette::Palette,
    syntax::Syntax,
    watch::{Choices, follow},
};
use crate::client::t3_home;

/// T3 Code's own look, which is not a theme there.
const STOCK: &str = "t3-code";
pub const T3_CHAT: &str = "t3-chat";
const BUILT_IN: [&str; 5] = [T3_CHAT, "grove", "ocean", "ember", "iris"];
/// Older names, which themes can't have either.
const FORMER: [&str; 5] = ["t3-chat-dark", "t3-grove", "t3-ocean", "t3-ember", "t3-iris"];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum Appearance {
    #[default]
    Light,
    Dark,
}

impl Appearance {
    const ALL: [Self; 2] = [Self::Light, Self::Dark];

    fn name(self) -> &'static str {
        match self {
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }

    fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|appearance| appearance.name() == name)
    }

    fn other(self) -> Self {
        match self {
            Self::Light => Self::Dark,
            Self::Dark => Self::Light,
        }
    }
}

/// A theme for one appearance, with everything that R3 Code draws of it.
#[derive(Clone, Debug, PartialEq)]
pub struct Theme {
    pub appearance: Appearance,
    /// `None` for T3 Code's own look.
    pub palette: Option<Palette>,
    pub syntax: Syntax,
    pub styles: css::Styles,
    /// One of the themes that come with T3 Code.
    pub built_in: Option<&'static str>,
}

impl Theme {
    pub fn stock(appearance: Appearance) -> Self {
        let syntax = Syntax::standard(appearance);
        Self { appearance, palette: None, syntax, styles: css::Styles::default(), built_in: None }
    }
}

/// A theme for one or both appearances.
#[derive(Clone, Debug, PartialEq)]
struct Definition {
    id: String,
    appearance: Appearance,
    palettes: [Option<Palette>; 2],
    syntax: [Option<Syntax>; 2],
    css: String,
}

impl Definition {
    fn built_in(id: &str) -> Option<Self> {
        BUILT_IN.contains(&id).then(|| Self {
            id: id.into(),
            appearance: Appearance::Light,
            palettes: Appearance::ALL.map(|appearance| Palette::built_in(id, appearance).cloned()),
            syntax: [None, None],
            css: String::new(),
        })
    }

    /// Reads one of the themes that the desktop app keeps.
    fn stored(value: &Value) -> Option<Self> {
        let palette = |colors: &Value, appearance| {
            let base = Palette::built_in(T3_CHAT, appearance)?.clone();
            Some(base.clone().with(colors.as_object()?).unwrap_or(base))
        };
        let id = value.get("id")?.as_str().filter(|id| is_free_id(id))?;
        value.get("label")?.as_str().filter(|label| (1..=48).contains(&length(label.trim())))?;
        let appearance = Appearance::named(value.get("appearance")?.as_str()?)?;
        let mut palettes = [None, None];
        palettes[appearance as usize] = Some(palette(value.get("colors")?, appearance)?);
        if let Some(variants) = value.get("variants") {
            for (name, colors) in variants.as_object()? {
                let variant = Appearance::named(name)?;
                if variant != appearance {
                    palettes[variant as usize] = Some(palette(colors, variant)?);
                }
            }
        }
        let syntax = |appearance: Appearance| {
            Syntax::read(value.get("syntax")?.get(appearance.name())?.as_object()?, appearance)
        };
        let css = value.get("css").and_then(Value::as_str).filter(|css| length(css) <= MOST_CSS).unwrap_or_default();
        Some(Self { id: id.into(), appearance, palettes, syntax: Appearance::ALL.map(syntax), css: css.into() })
    }

    /// Reads a theme that was given to the server.
    fn published(id: &str, file: &str) -> Option<Self> {
        #[derive(Deserialize)]
        struct File {
            version: Option<u32>,
            name: String,
            appearance: String,
            canvas: Option<String>,
            accent: Option<String>,
            colors: Option<Map<String, Value>>,
            #[serde(default)]
            variants: Variants,
            #[serde(default)]
            css: String,
        }
        #[derive(Default, Deserialize)]
        struct Variants {
            light: Option<Map<String, Value>>,
            dark: Option<Map<String, Value>>,
        }
        let file: File = serde_json::from_str(file.trim_start_matches('\u{feff}')).ok()?;
        let appearance = Appearance::named(&file.appearance)?;
        let is_valid = file.version.is_none_or(|version| version == 1)
            && (1..=48).contains(&length(&file.name))
            && length(&file.css) <= MOST_CSS;
        let seed = |color: &Option<String>| match color {
            Some(color) if color.starts_with('#') && matches!(color.len(), 4 | 7) => Color::parse(color).map(Some),
            Some(_) => None,
            None => Some(None),
        };
        let seeds = seed(&file.canvas)?.zip(seed(&file.accent)?);
        if !is_valid || seeds.is_none() && file.colors.as_ref().is_none_or(Map::is_empty) {
            return None;
        }
        let mut has_colors = seeds.is_some();
        let mut palette = |base: Palette, colors: Option<&Map<String, Value>>| {
            let changed = colors.and_then(|colors| base.clone().with(colors));
            has_colors |= changed.is_some();
            changed.unwrap_or(base)
        };
        let base = match seeds {
            Some((canvas, accent)) => Palette::vivid(appearance, canvas, accent),
            None => Palette::standard(appearance),
        };
        let mut palettes = [None, None];
        palettes[appearance as usize] = Some(palette(base, file.colors.as_ref()));
        // The other one starts from the usual colours, as the two may not suit it.
        let variant = match appearance {
            Appearance::Light => file.variants.dark,
            Appearance::Dark => file.variants.light,
        };
        if let Some(colors) = variant {
            let other = appearance.other();
            palettes[other as usize] = Some(palette(Palette::standard(other), Some(&colors)));
        }
        has_colors.then(|| Self { id: id.into(), appearance, palettes, syntax: [None, None], css: file.css })
    }

    fn has(&self, appearance: Appearance) -> bool {
        self.palettes[appearance as usize].is_some()
    }

    fn theme(&self, wanted: Appearance) -> Theme {
        let palette =
            self.palettes[wanted as usize].clone().or_else(|| self.palettes[self.appearance as usize].clone());
        let palette = palette.unwrap_or_else(|| Palette::standard(wanted));
        Theme {
            appearance: wanted,
            syntax: self.syntax[wanted as usize].clone().unwrap_or_else(|| Syntax::standard(wanted)),
            styles: css::Styles::read(&self.css, &self.id, wanted, &palette),
            palette: Some(palette),
            built_in: BUILT_IN.into_iter().find(|id| *id == self.id),
        }
    }
}

const MOST_CSS: usize = 100_000;

/// As JavaScript counts.
fn length(text: &str) -> usize {
    text.encode_utf16().count()
}

fn is_id(id: &str) -> bool {
    let is_plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    id.len() <= 48 && id.starts_with(is_plain) && id.chars().all(|c| is_plain(c) || c == '-')
}

/// Whether a theme may have this name.
fn is_free_id(id: &str) -> bool {
    is_id(id) && !["system", "light", "dark"].contains(&id) && !BUILT_IN.contains(&id) && !FORMER.contains(&id)
}

/// Whether the theme is light, dark, or whatever the system is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mode {
    Fixed(Appearance),
    System,
}

impl Mode {
    fn named(name: &str) -> Option<Self> {
        if name == "system" { Some(Self::System) } else { Appearance::named(name).map(Self::Fixed) }
    }
}

/// What the desktop app has saved for itself.
#[derive(Clone, Debug, Default, PartialEq)]
struct Stored {
    theme: Option<String>,
    mode: Option<String>,
    follow_system: Option<String>,
    halves: Option<String>,
    custom: Option<String>,
    applied_theme: Option<String>,
    applied_appearance: Option<String>,
}

impl Stored {
    fn read(folder: &Path, environment: &str) -> std::io::Result<Self> {
        let applied_theme = format!("t3code:default-theme-applied:v2:{environment}");
        let applied_appearance = format!("t3code:default-appearance-applied:v1:{environment}");
        let keys = [
            "t3code:theme",
            "t3code:theme-appearance-mode",
            "t3code:theme-follow-system",
            "t3code:theme-halves:v1",
            "t3code:themes:v1",
            &applied_theme,
            &applied_appearance,
        ];
        let [theme, mode, follow_system, halves, custom, applied_theme, applied_appearance] =
            storage::read(folder, keys)?;
        Ok(Self { theme, mode, follow_system, halves, custom, applied_theme, applied_appearance })
    }
}

/// What the server's settings say about themes.
#[derive(Clone, Debug, Default, Deserialize, PartialEq)]
#[serde(default, rename_all = "camelCase")]
struct Defaults {
    default_theme: String,
    default_theme_set_at: String,
    default_appearance: String,
    default_appearance_set_at: String,
}

/// The theme that is chosen in T3 Code.
#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    mode: Mode,
    /// What is chosen for both appearances, or only for one of them. `None` is T3 Code's own look.
    theme: Option<Definition>,
    halves: [Option<Definition>; 2],
}

impl Default for Choice {
    fn default() -> Self {
        Self { mode: Mode::System, theme: None, halves: [None, None] }
    }
}

impl Choice {
    fn new(stored: &Stored, defaults: &Defaults, published: Vec<Definition>) -> Self {
        let custom: Vec<Value> =
            stored.custom.as_deref().and_then(|json| serde_json::from_str(json).ok()).unwrap_or_default();
        let themes: Vec<_> = custom.iter().filter_map(Definition::stored).chain(published).collect();
        let find = |name: &str| {
            let id = FORMER.iter().position(|former| *former == name).map_or(name, |index| BUILT_IN[index]);
            Definition::built_in(id).or_else(|| themes.iter().find(|theme| theme.id == id).cloned())
        };

        let name = stored.theme.as_deref().filter(|name| Mode::named(name).is_some() || find(name).is_some());
        let name = name.unwrap_or("system");
        let theme = find(name);
        let preferred = match &theme {
            // That name was only for the dark one.
            _ if name == FORMER[0] => Mode::Fixed(Appearance::Dark),
            Some(theme) => Mode::Fixed(theme.appearance),
            None => Mode::named(name).unwrap_or(Mode::System),
        };
        let mode = stored.mode.as_deref().and_then(Mode::named).unwrap_or(match stored.follow_system.as_deref() {
            Some("true") => Mode::System,
            Some("false") if preferred == Mode::System => Mode::Fixed(Appearance::Light),
            _ => preferred,
        });
        let halves: Option<Value> = stored.halves.as_deref().and_then(|json| serde_json::from_str(json).ok());
        let halves = Appearance::ALL.map(|appearance| {
            let half = find(halves.as_ref()?.get(appearance.name())?.as_str()?);
            half.filter(|half| half.has(appearance))
        });
        let mut choice = Self { mode, theme, halves };

        // The desktop app takes these over when it starts, but it may not be running.
        let is_new = |name: &str, set_at: &str, applied: &Option<String>| {
            let generation = if set_at.is_empty() { name.into() } else { format!("{name}@{set_at}") };
            !generation.is_empty() && applied.as_deref() != Some(&generation)
        };
        let Defaults { default_theme, default_theme_set_at, default_appearance, default_appearance_set_at } = defaults;
        if is_new(default_appearance, default_appearance_set_at, &stored.applied_appearance)
            && let Some(mode) = Mode::named(default_appearance)
        {
            choice.mode = mode;
        }
        if is_new(default_theme, default_theme_set_at, &stored.applied_theme) {
            let theme = find(default_theme);
            if let Some(theme) = &theme
                && !theme.has(theme.appearance.other())
                && (default_appearance.is_empty() || default_appearance_set_at < default_theme_set_at)
            {
                choice.mode = Mode::Fixed(theme.appearance);
            }
            if theme.is_some() || default_theme.is_empty() {
                choice = Self { mode: choice.mode, theme, halves: [None, None] };
            }
        }
        choice
    }

    /// Whether the theme depends on the system's appearance.
    pub fn follows_system(&self) -> bool {
        self.mode == Mode::System
    }

    pub fn theme(&self, system: Appearance) -> Theme {
        let wanted = match self.mode {
            Mode::Fixed(appearance) => appearance,
            Mode::System => system,
        };
        if let Some(half) = &self.halves[wanted as usize] {
            return half.theme(wanted);
        }
        let Some(theme) = &self.theme else { return Theme::stock(wanted) };
        let shown = if theme.has(wanted) { wanted } else { theme.appearance };
        // A theme for only one appearance can bring the other half along.
        self.halves[shown as usize].as_ref().unwrap_or(theme).theme(shown)
    }
}

/// Where T3 Code keeps what is read here.
#[derive(Clone, Debug)]
struct Places {
    /// The local storage of the desktop app.
    storage: PathBuf,
    /// The folder of the server.
    server: PathBuf,
}

impl Places {
    fn of_this_computer() -> Self {
        let config = env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).filter(|path| path.is_absolute());
        let config = config.or_else(|| Some(PathBuf::from(env::var_os("HOME")?).join(".config"))).unwrap_or_default();
        Self { storage: config.join("t3code-v2/Local Storage/leveldb"), server: t3_home().join("userdata") }
    }

    fn themes(&self) -> PathBuf {
        self.server.join("themes")
    }

    fn read(&self) -> std::io::Result<Choice> {
        let environment = fs::read_to_string(self.server.join("environment-id")).unwrap_or_default();
        let stored = match Stored::read(&self.storage, environment.trim()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
            stored => stored.unwrap_or_default(),
        };
        let settings = fs::read(self.server.join("settings.json")).unwrap_or_default();
        let defaults = serde_json::from_slice(&settings).unwrap_or_default();
        Ok(Choice::new(&stored, &defaults, published(&self.themes())))
    }
}

/// The themes that were given to the server.
fn published(folder: &Path) -> Vec<Definition> {
    const MOST_FILES: usize = 32;
    const MOST_BYTES: u64 = 6 * MOST_CSS as u64 + 16 * 1024;
    let names =
        fs::read_dir(folder).into_iter().flatten().flatten().filter_map(|entry| entry.file_name().into_string().ok());
    let mut ids: Vec<_> = names.filter_map(|name| Some(name.strip_suffix(".json")?.to_owned())).collect();
    ids.retain(|id| is_free_id(id) && id != STOCK);
    ids.sort_unstable();
    let read = |id: &String| {
        let path = folder.join(format!("{id}.json"));
        fs::symlink_metadata(&path).ok().filter(|file| file.is_file() && file.len() <= MOST_BYTES)?;
        Definition::published(id, &fs::read_to_string(path).ok()?)
    };
    ids.iter().take(MOST_FILES).filter_map(read).collect()
}

#[cfg(test)]
mod tests {
    use super::{palette::Role, *};

    fn published(id: &str, file: &str) -> Vec<Definition> {
        vec![Definition::published(id, file).unwrap()]
    }

    /// A theme that is only dark.
    fn night() -> Vec<Definition> {
        published("night", r##"{"name": "Night", "appearance": "dark", "canvas": "#1a1b26", "accent": "#7aa2f7"}"##)
    }

    fn some(text: &str) -> Option<String> {
        Some(text.into())
    }

    fn canvas(theme: &Theme) -> Option<Color> {
        Some(theme.palette.as_ref()?[Role::Canvas].rounded())
    }

    /// The appearance for a light and for a dark system, and which built-in theme it is.
    fn shown(choice: &Choice) -> [(Appearance, Option<&'static str>); 2] {
        Appearance::ALL.map(|system| {
            let theme = choice.theme(system);
            (theme.appearance, theme.built_in)
        })
    }

    use Appearance::{Dark, Light};

    #[test]
    fn choices_of_the_desktop_app() {
        let shown = |stored: Stored| shown(&Choice::new(&stored, &Defaults::default(), night()));
        let theme = |theme: &str| Stored { theme: some(theme), ..Stored::default() };
        assert_eq!(shown(Stored::default()), [(Light, None), (Dark, None)]);
        assert_eq!(shown(theme("dark")), [(Dark, None); 2]);
        assert_eq!(shown(theme("removed-theme")), [(Light, None), (Dark, None)]);
        assert_eq!(shown(theme("grove")), [(Light, Some("grove")); 2]);
        assert_eq!(shown(theme("t3-ocean")), [(Light, Some("ocean")); 2]);
        assert_eq!(shown(theme("t3-chat-dark")), [(Dark, Some("t3-chat")); 2]);
        assert_eq!(shown(Stored { mode: some("dark"), ..theme("light") }), [(Dark, None); 2]);
        assert_eq!(
            shown(Stored { mode: some("system"), ..theme("iris") }),
            [(Light, Some("iris")), (Dark, Some("iris"))]
        );
        assert_eq!(shown(Stored { follow_system: some("true"), ..theme("dark") }), [(Light, None), (Dark, None)]);
        assert_eq!(shown(Stored { follow_system: some("false"), ..theme("system") }), [(Light, None); 2]);
        // This theme has no other appearance.
        assert_eq!(shown(Stored { mode: some("light"), ..theme("night") }), [(Dark, None); 2]);
        let halves = some(r#"{"light": "ember", "dark": "grove"}"#);
        assert_eq!(
            shown(Stored { mode: some("system"), halves, ..theme("night") }),
            [(Light, Some("ember")), (Dark, Some("grove"))]
        );
        let halves = some(r#"{"light": "night", "dark": "none"}"#);
        assert_eq!(shown(Stored { halves, ..theme("light") }), [(Light, None); 2]);
    }

    #[test]
    fn the_theme_of_the_server_is_taken_over_once() {
        let defaults = |theme: &str| Defaults {
            default_theme: theme.into(),
            default_theme_set_at: "2026-02".into(),
            ..Defaults::default()
        };
        let stored = Stored { theme: some("light"), ..Stored::default() };
        let choice = Choice::new(&stored, &defaults("night"), night());
        assert_eq!(choice.mode, Mode::Fixed(Dark));
        assert_eq!(canvas(&choice.theme(Light)), Some(Color::hex(0x1a1b26)));
        // Someone chose another one after that.
        let applied = Stored { applied_theme: some("night@2026-02"), ..stored.clone() };
        assert_eq!(shown(&Choice::new(&applied, &defaults("night"), night())), [(Light, None); 2]);
        let applied = Stored { applied_theme: some("night@2026-01"), ..stored.clone() };
        assert_eq!(shown(&Choice::new(&applied, &defaults("night"), night())), [(Dark, None); 2]);
        // It isn't there yet.
        assert_eq!(shown(&Choice::new(&stored, &defaults("other"), night())), [(Light, None); 2]);
        // A theme for both appearances keeps the one that is shown.
        assert_eq!(shown(&Choice::new(&stored, &defaults("grove"), night())), [(Light, Some("grove")); 2]);
        // Without a name it is the look of T3 Code itself.
        let grove = Stored { theme: some("grove"), mode: some("dark"), ..Stored::default() };
        assert_eq!(shown(&Choice::new(&grove, &defaults(""), night())), [(Dark, None); 2]);
        assert_eq!(shown(&Choice::new(&grove, &Defaults::default(), night())), [(Dark, Some("grove")); 2]);
        // The appearance counts more if it is set later.
        let both = Defaults {
            default_appearance: "system".into(),
            default_appearance_set_at: "2026-03".into(),
            ..defaults("night")
        };
        assert!(Choice::new(&stored, &both, night()).follows_system());
        let earlier = Defaults { default_appearance_set_at: "2026-01".into(), ..both };
        assert!(!Choice::new(&stored, &earlier, night()).follows_system());
    }

    #[test]
    fn themes_that_someone_made() {
        let custom = r##"[
            {"id": "mine", "label": "Mine", "appearance": "light", "colors": {"canvas": "#fafafa", "text": "nothing"},
             "variants": {"dark": {"canvas": "#111"}}, "syntax": {"dark": {"keyword": {"color": "#ff0000"}}},
             "css": ":root { --radius: 2px }"},
            {"id": "mine", "label": "Same name", "appearance": "light", "colors": {"canvas": "#000000"}},
            {"id": "grove", "label": "Taken", "appearance": "light", "colors": {}},
            {"id": "broken", "label": "", "appearance": "light", "colors": {}},
            7
        ]"##;
        let stored = Stored { theme: some("mine"), mode: some("system"), custom: some(custom), ..Stored::default() };
        let choice = Choice::new(&stored, &Defaults::default(), night());
        let (light, dark) = (choice.theme(Light), choice.theme(Dark));
        assert_eq!((canvas(&light), canvas(&dark)), (Some(Color::hex(0xfafafa)), Some(Color::hex(0x111111))));
        assert_eq!(light.palette.unwrap()[Role::Text], Palette::built_in(T3_CHAT, Light).unwrap()[Role::Text]);
        assert_eq!(light.styles.radius, Some(2.));
        assert_eq!(light.syntax, Syntax::standard(Light));
        assert_eq!(dark.syntax.color(kind("keyword.control")), Color::hex(0xff0000));
        let broken = Stored { theme: some("broken"), ..stored };
        assert_eq!(canvas(&Choice::new(&broken, &Defaults::default(), night()).theme(Dark)), None);
    }

    #[test]
    fn themes_that_can_not_be_published() {
        let is_valid = |file: &str| Definition::published("a", file).is_some();
        assert!(is_valid(r#"{"name": "A", "appearance": "light", "colors": {"text": "black"}}"#));
        assert!(!is_valid(r#"{"name": "A", "appearance": "light", "colors": {"text": "blackish"}}"#));
        assert!(!is_valid(r#"{"name": "A", "appearance": "light"}"#));
        assert!(!is_valid(r##"{"name": "A", "appearance": "light", "canvas": "#fff"}"##));
        assert!(!is_valid(r##"{"name": "A", "appearance": "grey", "canvas": "#fff", "accent": "#000"}"##));
        assert!(!is_valid(r##"{"name": "A", "appearance": "light", "canvas": "white", "accent": "#000"}"##));
        assert!(!is_valid(
            r##"{"name": "A", "version": 2, "appearance": "light", "canvas": "#fff", "accent": "#000"}"##
        ));
        assert!(is_free_id("my-theme-2") && !is_free_id("My") && !is_free_id("-a") && !is_free_id("dark"));
    }
}
