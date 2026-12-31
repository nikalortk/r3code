//! The colours of T3 Code's themes.

use std::{
    ops::{Index, IndexMut},
    sync::LazyLock,
};

use rustc_hash::FxHashMap;
use serde_json::{Map, Value};

use super::{
    Appearance,
    color::{Color, Direction, Oklch},
};

macro_rules! roles {
    ($($role:ident $name:literal,)*) => {
        /// What a colour is for.
        #[derive(Clone, Copy, Debug, PartialEq, Eq)]
        pub enum Role {
            $($role,)*
        }

        impl Role {
            pub const ALL: [Self; [$($name),*].len()] = [$(Self::$role),*];

            /// Its name in the files of themes.
            pub fn name(self) -> &'static str {
                match self {
                    $(Self::$role => $name,)*
                }
            }

            fn named(name: &str) -> Option<Self> {
                match name {
                    $($name => Some(Self::$role),)*
                    _ => None,
                }
            }
        }
    };
}

roles! {
    Canvas "canvas",
    Chrome "chrome",
    Toolbar "toolbar",
    ToolbarForeground "toolbarForeground",
    ToolbarBorder "toolbarBorder",
    ToolbarControl "toolbarControl",
    ToolbarControlForeground "toolbarControlForeground",
    ToolbarControlHover "toolbarControlHover",
    Surface "surface",
    SurfaceRaised "surfaceRaised",
    SurfaceOverlay "surfaceOverlay",
    Text "text",
    TextMuted "textMuted",
    Border "border",
    Input "input",
    Focus "focus",
    Accent "accent",
    AccentForeground "accentForeground",
    Secondary "secondary",
    SecondaryForeground "secondaryForeground",
    Muted "muted",
    MutedForeground "mutedForeground",
    Placeholder "placeholder",
    SecondaryLabel "secondaryLabel",
    IconMuted "iconMuted",
    Error "error",
    ErrorForeground "errorForeground",
    ErrorSurface "errorSurface",
    Warning "warning",
    WarningForeground "warningForeground",
    WarningSurface "warningSurface",
    Update "update",
    UpdateForeground "updateForeground",
    UpdateSurface "updateSurface",
    AccentSurface "accentSurface",
    AccentSurfaceForeground "accentSurfaceForeground",
    MessageSurface "messageSurface",
    MessageForeground "messageForeground",
    MessageAction "messageAction",
    MessageActionForeground "messageActionForeground",
    MessageActionHover "messageActionHover",
    CodeBackground "codeBackground",
    CodeForeground "codeForeground",
    SearchMatchBackground "searchMatchBackground",
    SearchMatchForeground "searchMatchForeground",
    SearchMatchActiveBackground "searchMatchActiveBackground",
    SearchMatchActiveForeground "searchMatchActiveForeground",
    Sidebar "sidebar",
    SidebarForeground "sidebarForeground",
    SidebarMutedForeground "sidebarMutedForeground",
    SidebarControlSurface "sidebarControlSurface",
    SidebarRowHover "sidebarRowHover",
    SidebarRowActive "sidebarRowActive",
    SidebarRowSelected "sidebarRowSelected",
    SidebarBorder "sidebarBorder",
    TerminalBackground "terminalBackground",
    TerminalForeground "terminalForeground",
    TerminalCursor "terminalCursor",
    TerminalSelection "terminalSelection",
    TerminalScrollbar "terminalScrollbar",
    TerminalScrollbarHover "terminalScrollbarHover",
}

/// A colour for every role.
#[derive(Clone, Debug, PartialEq)]
pub struct Palette([Color; Role::ALL.len()]);

impl Index<Role> for Palette {
    type Output = Color;

    fn index(&self, role: Role) -> &Color {
        &self.0[role as usize]
    }
}

impl IndexMut<Role> for Palette {
    fn index_mut(&mut self, role: Role) -> &mut Color {
        &mut self.0[role as usize]
    }
}

impl Palette {
    /// The colours of a theme that comes with T3 Code.
    pub fn built_in(id: &str, appearance: Appearance) -> Option<&'static Self> {
        // From T3 Code's `packages/shared/src/themePalettes.ts`.
        static PALETTES: LazyLock<FxHashMap<String, Palette>> = LazyLock::new(|| {
            let palettes: Map<String, Value> =
                serde_json::from_str(include_str!("../../assets/themes/palettes.json")).unwrap_or_default();
            let read = |colors: &Value| Palette([Color::BLACK; Role::ALL.len()]).with(colors.as_object()?);
            palettes.iter().filter_map(|(name, colors)| Some((name.clone(), read(colors)?))).collect()
        });
        PALETTES.get(&format!("{id} {}", appearance.name()))
    }

    /// What themes that name only a few colours are based on.
    pub fn standard(appearance: Appearance) -> Self {
        use Role::*;
        let mut palette = Self::built_in(super::STOCK, appearance).expect("it comes with this program").clone();
        match appearance {
            Appearance::Light => palette[MessageSurface] = Color::hex(0xebebed),
            Appearance::Dark => {
                for role in [Canvas, Chrome, Toolbar, TerminalBackground] {
                    palette[role] = Color::BLACK;
                }
                palette[MessageSurface] = Color::hex(0x1e1e1e);
            }
        }
        palette
    }

    /// Takes over the colours that can be read, or returns `None` if there aren't any.
    pub fn with(mut self, colors: &Map<String, Value>) -> Option<Self> {
        let mut has_any = false;
        for (name, value) in colors {
            if let Some((role, color)) = Role::named(name).zip(value.as_str().and_then(Color::parse)) {
                self[role] = color;
                has_any = true;
            }
        }
        has_any.then_some(self)
    }

    /// Derives everything from two colours.
    pub fn vivid(appearance: Appearance, canvas: Color, accent: Color) -> Self {
        use Role::*;
        let (canvas_color, accent_color) = (canvas.shown(), accent.shown());
        let (canvas, accent) = (canvas_color.oklch(), accent_color.oklch());
        let is_dark = canvas_color.is_dark();
        let by = |dark: f64, light: f64| if is_dark { dark } else { light };
        let direction = if is_dark { Direction::Lighter } else { Direction::Darker };
        let hue = if accent.chroma < 0.02 { canvas.hue } else { accent.hue };
        let tint = (accent.chroma * 0.22).clamp(0.008, 0.045);
        // Surfaces differ from the canvas by their lightness, and take a little of the accent.
        let surface = |step: f64, chroma: f64| Oklch {
            lightness: (canvas.lightness + by(step, -step)).clamp(0.05, 0.98),
            chroma,
            hue,
        };
        let of_accent = |most: f64, share: f64| most.min(accent.chroma * share);
        let paint = |color: Oklch| color.shown().color();

        let text = Oklch { lightness: by(0.95, 0.2), chroma: of_accent(0.035, 0.25), hue };
        let text_color = text.readable_on(&[canvas_color], 7., direction).screen();
        let muted_text = muted_text(canvas_color, text_color);
        let text_on = |surface: Oklch| paint(text.readable_on(&[surface.screen()], 4.6, direction));

        let action = Oklch {
            lightness: (accent.lightness + by(0.06, -0.02)).clamp(0.35, 0.85),
            chroma: (accent.chroma * 0.9).max(0.06),
            hue: (hue + 50.) % 360.,
        };
        let sidebar = surface(0.045, tint * 1.4);
        let raised = surface(0.05, tint);
        let secondary = surface(by(0.1, 0.06), of_accent(0.09, 0.5));
        let muted = surface(by(0.06, 0.04), of_accent(0.06, 0.35));
        let accent_surface = surface(by(0.13, 0.08), of_accent(0.11, 0.55));
        let message = surface(by(0.16, 0.1), of_accent(0.13, 0.6));
        let update = surface(by(0.14, 0.09), of_accent(0.12, 0.55));
        let found = surface(0.22, of_accent(0.12, 1.)).screen();
        let found_active = surface(0.4, of_accent(0.18, 1.)).screen();

        let mut palette = Self::built_in("t3-chat", appearance).expect("it comes with this program").clone();
        let mut set = |colors: &[(Role, Color)]| colors.iter().for_each(|(role, color)| palette[*role] = *color);
        set(&status_colors(canvas_color));
        set(&[
            (Canvas, canvas_color),
            (Chrome, canvas_color),
            (Toolbar, canvas_color),
            (ToolbarForeground, text_color),
            (ToolbarBorder, paint(surface(by(0.14, 0.1), of_accent(0.08, 0.4)))),
            (ToolbarControl, paint(surface(by(0.09, 0.05), tint * 1.3))),
            (ToolbarControlForeground, text_color),
            (ToolbarControlHover, paint(surface(by(0.14, 0.09), tint * 1.6))),
            (Surface, paint(surface(0.015, tint))),
            (SurfaceRaised, paint(raised)),
            (SurfaceOverlay, paint(surface(0.075, tint))),
            (Text, text_color),
            (TextMuted, muted_text),
            (Border, paint(surface(by(0.16, 0.12), of_accent(0.07, 0.35)))),
            (Input, paint(surface(by(0.21, 0.16), of_accent(0.08, 0.4)))),
            (Focus, accent_color),
            (Accent, accent_color),
            (AccentForeground, foreground_on(accent_color)),
            (Secondary, paint(secondary)),
            (SecondaryForeground, text_on(secondary)),
            (Muted, paint(muted)),
            (MutedForeground, softened(muted.screen(), text_color, 4.6)),
            (Placeholder, softened(raised.screen(), text_color, 4.6)),
            (SecondaryLabel, muted_text),
            (IconMuted, muted_text),
            (Update, accent_color),
            (UpdateForeground, text_on(update)),
            (UpdateSurface, paint(update)),
            (AccentSurface, paint(accent_surface)),
            (AccentSurfaceForeground, text_on(accent_surface)),
            (MessageSurface, paint(message)),
            (MessageForeground, text_on(message)),
            (MessageAction, action.screen()),
            (MessageActionForeground, foreground_on(action.screen())),
            (MessageActionHover, paint(Oklch { lightness: action.lightness + by(0.06, -0.06), ..action })),
            (CodeBackground, paint(surface(0.035, tint * 0.8))),
            (CodeForeground, text_color),
            (SearchMatchBackground, found),
            (SearchMatchForeground, foreground_on(found)),
            (SearchMatchActiveBackground, found_active),
            (SearchMatchActiveForeground, foreground_on(found_active)),
            (Sidebar, paint(sidebar)),
            (SidebarForeground, text_on(sidebar)),
            (SidebarMutedForeground, self::muted_text(sidebar.screen(), text_color)),
            (SidebarControlSurface, paint(surface(by(0.1, 0.07), tint * 1.5))),
            (SidebarRowHover, paint(surface(by(0.08, 0.06), of_accent(0.08, 0.45)))),
            (SidebarRowActive, paint(surface(by(0.12, 0.09), of_accent(0.1, 0.55)))),
            (SidebarRowSelected, paint(surface(by(0.14, 0.1), of_accent(0.11, 0.6)))),
            (SidebarBorder, paint(surface(by(0.17, 0.12), of_accent(0.08, 0.4)))),
            (TerminalBackground, canvas_color),
            (TerminalForeground, text_color),
            (TerminalCursor, accent_color),
            (TerminalSelection, paint(surface(by(0.18, 0.12), of_accent(0.12, 0.55)))),
            (TerminalScrollbar, paint(surface(by(0.22, 0.16), tint))),
            (TerminalScrollbarHover, paint(surface(by(0.3, 0.22), tint))),
        ]);
        palette
    }

    /// Whether bubbles are dark in a light theme, or the other way round.
    pub fn has_contrary_bubbles(&self) -> bool {
        let canvas = self[Role::Canvas];
        self[Role::MessageSurface].over(canvas).is_dark() != canvas.is_dark()
    }

    /// Makes a colour of a link readable on everything that links are on.
    pub fn readable(&self, color: Oklch) -> Color {
        const CONTRAST: f64 = 5.;
        let canvas = Color { alpha: 1., ..self[Role::Canvas].oklch().shown().color() };
        let on_canvas = |role: Role| {
            let surface = self[role];
            Color { alpha: surface.alpha, ..surface.oklch().shown().color() }.over(canvas)
        };
        let mut surfaces = vec![canvas, on_canvas(Role::Surface), on_canvas(Role::SurfaceRaised)];
        if !self.has_contrary_bubbles() {
            surfaces.push(on_canvas(Role::MessageSurface));
        }
        let least = |color: Color| surfaces.iter().map(|surface| color.contrast(*surface)).fold(f64::MAX, f64::min);
        let (black, white) = (least(Color::BLACK), least(Color::WHITE));
        let direction = if black >= white { Direction::Darker } else { Direction::Lighter };
        color.readable_on(&surfaces, black.max(white).min(CONTRAST), direction).screen()
    }
}

impl Color {
    /// As a screen with 256 steps for each channel shows it, without transparency.
    fn shown(self) -> Self {
        self.oklch().screen()
    }
}

impl Oklch {
    fn screen(self) -> Color {
        self.shown().color().rounded()
    }
}

/// Errors and warnings keep their own colours in every theme.
fn status_colors(canvas: Color) -> [(Role, Color); 6] {
    let is_dark = canvas.is_dark();
    let error = Color::hex(if is_dark { 0xfb414a } else { 0xfb2c36 });
    let warning = Color::hex(0xfe9a00);
    let (error_text, warning_text) = if is_dark { (0xff6467, 0xffb900) } else { (0xc10007, 0xbb4d00) };
    let direction = if is_dark { Direction::Lighter } else { Direction::Darker };
    let surface = |color| canvas.mix(color, if is_dark { 0.16 } else { 0.08 });
    let text = |rgb, surface| Color::hex(rgb).oklch().readable_on(&[surface], 4.6, direction).shown().color();
    let (error_surface, warning_surface) = (surface(error), surface(warning));
    [
        (Role::Error, error),
        (Role::ErrorForeground, text(error_text, error_surface)),
        (Role::ErrorSurface, error_surface),
        (Role::Warning, warning),
        (Role::WarningForeground, text(warning_text, warning_surface)),
        (Role::WarningSurface, warning_surface),
    ]
}

/// For text on a strong colour.
fn foreground_on(background: Color) -> Color {
    let better = |light: Color, dark: Color| {
        let (light_contrast, dark_contrast) = (background.contrast(light), background.contrast(dark));
        if light_contrast >= dark_contrast { (light, light_contrast) } else { (dark, dark_contrast) }
    };
    match better(Color::hex(0xfffaff), Color::hex(0x241523)) {
        (color, contrast) if contrast >= 4.5 => color,
        _ => better(Color::WHITE, Color::BLACK).0,
    }
}

fn muted_text(background: Color, foreground: Color) -> Color {
    softened(background, foreground, if background.is_dark() { 5.082 } else { 4.705 })
}

/// Text that is as close to its background as the contrast allows.
fn softened(background: Color, foreground: Color, contrast: f64) -> Color {
    let (mut readable, mut low, mut high) = (foreground, 0., 1.);
    for _ in 0..12 {
        let middle = (low + high) / 2.;
        let softer = foreground.mix(background, middle);
        if softer.contrast(background) >= contrast {
            (readable, low) = (softer, middle);
        } else {
            high = middle;
        }
    }
    readable
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(color: Color) -> String {
        let [red, green, blue] = [color.red, color.green, color.blue].map(|c| (c.clamp(0., 1.) * 255.).round() as u8);
        format!("{red:02x}{green:02x}{blue:02x}")
    }

    /// The expected colours are what T3 Code's own code makes of these.
    #[test]
    #[rustfmt::skip]
    fn two_colors_make_a_theme() {
        let cases = [
            (
                Appearance::Dark, "#1a1b26", "#7aa2f7",
                "1a1b26 1a1b26 1a1b26 e7efff 313e5b 283245 e7efff 323f58 191f2e 212837 272e3d e7efff 878c9a \
             37445d 43516f 7aa2f7 7aa2f7 241523 233356 e7efff 1f2a41 8992a6 8890a0 878c9a 878c9a fb414a \
             ff6467 3e212c fe9a00 ffb900 3e2f20 7aa2f7 e7efff 2b3d65 293b62 e7efff 2e426e e7efff d3a0ec \
             241523 e6b4ff 1f2430 e7efff 315096 fffaff 5f85d8 241523 1d263b e7efff 8e96a8 29344b 202e4d \
             26385f 293d68 384663 1a1b26 e7efff 7aa2f7 354871 4c5465 626b7c",
                ["#59c3ff", "#52c8e2", "#ffa099"],
            ),
            (
                Appearance::Light, "#eff1f5", "#8839ef",
                "eff1f5 eff1f5 eff1f5 181224 d5c6ff e4daff 181224 d8cafe eee8ff e3dbfc dbd3f3 181224 6c6976 \
             cec1f3 c2b3eb 8839ef 8839ef fffaff e1d6ff 181224 e6deff 676078 655e76 6c6976 6c6976 fb2c36 \
             c10007 f0e1e6 fe9a00 b14800 f0eae1 8839ef 181224 d8caff dbceff 181224 d5c6ff 181224 bf0186 \
             fffaff a30071 e8e1fb 181224 b299ec 241523 8155ce fffaff e5dcff 181224 655e76 ded2ff e1d6ff \
             d8caff d5c6ff cfbff8 eff1f5 181224 8839ef d0beff c0b7d7 ada5c4",
                ["#00577e", "#005a69", "#9d2027"],
            ),
        ];
        for (appearance, canvas, accent, expected, links) in cases {
            let read = |color| Color::parse(color).unwrap();
            let palette = Palette::vivid(appearance, read(canvas), read(accent));
            for (role, expected) in Role::ALL.into_iter().zip(expected.split_whitespace()) {
                assert_eq!(hex(palette[role]), expected, "{role:?} of {canvas}");
            }
            let link = |chroma, hue| format!("#{}", hex(palette.readable(Oklch { lightness: 0.62, chroma, hue })));
            assert_eq!([link(0.136, 237.), link(0.11, 215.), link(0.16, 24.)], links);
        }
    }

    #[test]
    fn built_in_themes_are_complete() {
        for id in [super::super::STOCK].into_iter().chain(super::super::BUILT_IN) {
            for appearance in Appearance::ALL {
                let palette = Palette::built_in(id, appearance).unwrap();
                assert_eq!(palette[Role::Canvas].is_dark(), appearance == Appearance::Dark, "{id}");
                assert!(palette[Role::Text].contrast(palette[Role::Canvas]) > 7., "{id}");
            }
        }
        assert_eq!(Palette::built_in("other", Appearance::Dark), None);
    }

    #[test]
    fn unknown_colors_are_left_out() {
        let with = |json: &str| Palette::standard(Appearance::Dark).with(&serde_json::from_str(json).unwrap());
        let palette =
            with(r##"{"canvas": "#123456", "text": "var(--x)", "somethingElse": "#fff", "border": 3}"##).unwrap();
        assert_eq!((hex(palette[Role::Canvas]), hex(palette[Role::Text])), ("123456".into(), "f5f5f5".into()));
        assert_eq!(with(r#"{"text": "nothing"}"#), None);
    }
}
