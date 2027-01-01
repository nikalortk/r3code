//! How R3 Code looks: the colours, corners and fonts of the theme that T3 Code has.
//!
//! T3 Code's own look is in its `index.css`, and so is what it does with the colours of a theme.

use std::cell::Cell;

use gpui::{App, BoxShadow, Font, FontWeight, Global, Hsla, Rgba, SharedString, Styled, font, point, px};
use r3code_core::{
    terminal::screen,
    theme::{
        self as core, Appearance, Color, Palette, T3_CHAT,
        color::Oklch,
        css::{Frame, Part, Shadow, Styles},
        palette::Role,
    },
};

/// On pictures, and on buttons that have a strong colour in every theme.
pub const WHITE: Hsla = Hsla { h: 0., s: 0., l: 1., a: 1. };
/// Behind pictures.
pub const BLACK: Hsla = Hsla { h: 0., s: 0., l: 0., a: 1. };
/// Of its logo.
pub const CLAUDE: u32 = 0xd97757;

/// Everything that depends on the theme.
#[derive(Clone, Debug)]
pub struct Theme {
    pub is_dark: bool,
    /// The colours of a theme that comes with T3 Code, or `None` for T3 Code's own.
    pub built_in: Option<&'static str>,
    /// Themes that someone made have no artwork.
    pub has_artwork: bool,

    pub background: Hsla,
    pub foreground: Hsla,
    /// Of text that matters less, and of most icons.
    pub muted: Hsla,
    pub card: Hsla,
    pub border: Hsla,
    /// Between a card's rows and beneath folds.
    pub divider: Hsla,
    /// Behind a button that the pointer is on.
    pub accent: Hsla,
    /// The same without anything shining through.
    pub accent_on_background: Hsla,
    /// Behind small labels.
    pub badge: Hsla,
    /// Behind the name and the contents of a file.
    pub well: Hsla,
    /// Where an image will be.
    pub frame: Hsla,
    pub plan: Hsla,
    /// The line between two parts of a text.
    pub rule: Hsla,
    pub link: Hsla,
    /// Of what is chosen, and of places to drop files.
    pub primary: Hsla,
    /// Of text on that.
    pub primary_text: Hsla,
    /// Around the field that is written in.
    pub focus: Hsla,
    pub selection: Hsla,
    pub scroll_thumb: Hsla,

    pub message: Hsla,
    pub message_text: Hsla,
    /// Of links to files in bubbles that are dark in a light theme, or the other way round.
    pub message_file: Option<Hsla>,
    /// Around the pictures of a message.
    pub picture_edge: Hsla,

    pub code: Hsla,
    pub code_edge: Hsla,
    pub code_text: Hsla,
    /// Of code without a language.
    pub plain_code: Hsla,
    /// Opaque, because code moves behind it.
    pub code_header: Hsla,
    /// Behind what a command did.
    pub output: Hsla,
    pub inline_code: Hsla,

    pub checked: Hsla,
    pub check: Hsla,
    pub unchecked: Hsla,
    pub checkbox_line: Hsla,

    pub success: Hsla,
    pub warning: Hsla,
    pub error: Hsla,
    /// Behind what can't be undone.
    pub danger: Hsla,
    /// Of the icon in front of a step that went wrong.
    pub failed: Hsla,
    /// Of the dots on icons.
    pub dot_done: Hsla,
    pub dot_working: Hsla,
    pub dot_failed: Hsla,
    /// Of what waits for the user.
    pub question: Hsla,
    pub guest: Hsla,
    pub pull_request_open: Hsla,
    pub pull_request_merged: Hsla,
    pub pull_request_closed: Hsla,

    /// Behind a row of choices, one of which is on.
    pub segments: Hsla,
    pub segment_hover: Hsla,
    pub segment_on: Hsla,
    /// Behind a bar that fills up.
    pub track: Hsla,
    /// Of a box with a warning in it.
    pub warning_surface: Hsla,
    pub warning_edge: Hsla,
    /// Of the icon in it.
    pub warning_icon: Hsla,

    /// Of small buttons with a word on them.
    pub button: Hsla,
    pub button_hover: Hsla,
    pub button_edge: Hsla,

    pub composer: Hsla,
    pub composer_edge: Hsla,
    /// The light on the upper edge.
    pub composer_shine: Hsla,
    pub composer_shadow: Hsla,
    pub send: Hsla,
    pub send_icon: Hsla,
    /// Behind the button that stops the agent.
    pub stop: Hsla,
    pub notice: Hsla,
    pub notice_edge: Hsla,
    /// Of notices about something that did not work.
    pub problem: Hsla,
    pub problem_edge: Hsla,

    /// Of cards that are above the thread.
    pub popover: Hsla,
    pub popover_edge: Hsla,
    pub popover_shadow: Hsla,
    pub dialog_shadow: Hsla,
    /// Behind the beginning of a prompt, next to its mark.
    pub preview: Hsla,

    pub header: Hsla,
    pub header_text: Hsla,
    pub header_button: Hsla,
    pub header_button_hover: Hsla,
    pub header_icon: Hsla,

    pub sidebar: Hsla,
    /// Next to the thread.
    pub sidebar_edge: Hsla,
    /// Of the edge and its handle under the pointer.
    pub sidebar_border: Hsla,
    pub sidebar_divider: Hsla,
    pub sidebar_text: Hsla,
    pub sidebar_label: Hsla,
    pub sidebar_muted: Hsla,
    pub sidebar_icon: Hsla,
    /// Of the name and the buttons on the artwork.
    pub sidebar_title: Hsla,
    pub sidebar_title_muted: Hsla,
    pub sidebar_button: Hsla,
    pub row_hover: Hsla,
    pub row_open: Hsla,
    pub row_edge: Hsla,
    /// Behind what the user wrote and did not send.
    pub unsent: Hsla,

    pub terminal: screen::Palette,
    pub terminal_selection: Hsla,
    /// Above the terminals below a thread.
    pub drawer_edge: Hsla,

    documents: [Hsla; Document::ALL.len()],
    syntax: Vec<Hsla>,
    styles: Styles,
}

/// Files that are named in a colour of their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Document {
    /// Any file but the ones below.
    Other,
    Pdf,
    Word,
    Spreadsheet,
    Slides,
    Epub,
}

impl Document {
    /// T3 Code's `contextChipAccents.ts` has these, by their strength and hue.
    const ALL: [(Self, f64, f64); 6] = [
        (Self::Other, 0.11, 215.),
        (Self::Pdf, 0.16, 24.),
        (Self::Word, 0.136, 248.),
        (Self::Spreadsheet, 0.134, 148.),
        (Self::Slides, 0.134, 56.),
        (Self::Epub, 0.16, 291.),
    ];
}

/// The sixteen colours that programs in terminals use by name.
const DARK_TERMINAL: [u32; 16] = [
    0x000000, 0xcd3131, 0x0dbc79, 0xe5e510, 0x2472c8, 0xbc3fbc, 0x11a8cd, 0xe5e5e5, 0x666666, 0xf14c4c, 0x23d18b,
    0xf5f543, 0x3b8eea, 0xd670d6, 0x29b8db, 0xe5e5e5,
];
const LIGHT_TERMINAL: [u32; 16] = [
    0x000000, 0xcd3131, 0x107c10, 0x949800, 0x0451a5, 0xbc05bc, 0x0598bc, 0x555555, 0x666666, 0xcd3131, 0x14ce14,
    0xb5ba00, 0x0451a5, 0xbc05bc, 0x0598bc, 0xa5a5a5,
];

thread_local! {
    static CURRENT: Cell<Option<&'static Theme>> = const { Cell::new(None) };
}

/// The current theme.
pub fn theme() -> &'static Theme {
    CURRENT.get().unwrap_or_else(|| {
        set(&core::Theme::stock(Appearance::Dark));
        theme()
    })
}

/// Changes the theme. What is already drawn has to be drawn again after that.
pub fn set(theme: &core::Theme) {
    // Drawing asks for it all the time, and it only changes when someone chooses another. So it is
    // worth the few kilobytes that each theme leaves behind.
    CURRENT.set(Some(Box::leak(Box::new(Theme::new(theme)))));
}

/// The colours that T3 Code's styles are made of.
struct Tokens {
    background: Color,
    foreground: Color,
    card: Color,
    popover: Color,
    raised: Color,
    secondary: Color,
    muted: Color,
    muted_text: Color,
    accent: Color,
    border: Color,
    input: Color,
    message: Color,
    message_text: Color,
    error: Color,
    error_text: Color,
    error_icon: Color,
    warning: Color,
    warning_text: Color,
    output: Color,
    code_text: Color,
    sidebar: Color,
    sidebar_text: Color,
    sidebar_muted: Color,
    sidebar_label: Color,
    sidebar_button: Color,
    sidebar_border: Color,
    row_hover: Color,
    row_open: Color,
}

impl Tokens {
    fn dark() -> Self {
        let black = Color::BLACK;
        let light = |alpha| Color { alpha, ..Color::WHITE };
        let tone = |amount| Color::hex(0x0a0a0a).mix(Color::WHITE, amount);
        let (text, muted_text) = (Color::hex(0xf5f5f5), Color::hex(0xa3a3a3));
        let (card, sidebar_text) = (tone(0.03), Color::hex(0xf1f3f7));
        Self {
            background: black,
            foreground: text,
            card,
            popover: card,
            raised: card,
            secondary: light(0.03),
            muted: light(0.03),
            muted_text,
            accent: light(0.04),
            border: light(0.08),
            input: light(0.11),
            message: tone(0.08),
            message_text: text,
            error: Color::hex(0xfb414a),
            error_text: Color::hex(0xff6467),
            error_icon: Color::hex(0xfca5a5),
            warning: Color::hex(0xfe9a00),
            warning_text: Color::hex(0xffb900),
            output: black.mix(card, 0.9),
            code_text: text,
            sidebar: black,
            sidebar_text,
            sidebar_muted: muted_text,
            sidebar_label: Color::hex(0x8f8f8f),
            sidebar_button: Color::hex(0x0a0a0a),
            sidebar_border: light(0.08),
            row_hover: shown(sidebar_text, 0.08),
            row_open: shown(sidebar_text, 0.11),
        }
    }

    fn light() -> Self {
        let (white, background) = (Color::WHITE, Color::hex(0xfcfcfc));
        let (text, muted_text) = (Color::hex(0x18181b), Color::hex(0x71717b));
        let (quiet, border) = (Color::hex(0xfafafa), Color::hex(0xe4e4e7));
        let (accent, error) = (Color::hex(0xf4f4f5), Color::hex(0xfb2c36));
        Self {
            background,
            foreground: text,
            card: white,
            popover: white,
            raised: shown(white, 0.2),
            secondary: quiet,
            muted: quiet,
            muted_text,
            accent,
            border,
            input: Color::hex(0xd4d4d8),
            message: Color::hex(0xebebed),
            message_text: text,
            error,
            error_text: Color::hex(0xc10007),
            error_icon: error,
            warning: Color::hex(0xfe9a00),
            warning_text: Color::hex(0xbb4d00),
            output: background.mix(white, 0.9),
            code_text: text,
            sidebar: quiet,
            sidebar_text: text,
            sidebar_muted: muted_text,
            sidebar_label: muted_text,
            sidebar_button: accent,
            sidebar_border: border,
            row_hover: background,
            row_open: white,
        }
    }

    fn of(palette: &Palette) -> Self {
        use Role::*;
        Self {
            background: palette[Canvas],
            foreground: palette[Text],
            card: palette[Surface],
            popover: palette[SurfaceOverlay],
            raised: palette[SurfaceRaised],
            secondary: palette[Secondary],
            muted: palette[Muted],
            muted_text: palette[MutedForeground],
            accent: palette[AccentSurface],
            border: palette[Border],
            input: palette[Input],
            message: palette[MessageSurface],
            message_text: palette[MessageForeground],
            error: palette[Error],
            error_text: palette[ErrorForeground],
            error_icon: palette[ErrorForeground],
            warning: palette[Warning],
            warning_text: palette[WarningForeground],
            output: palette[CodeBackground],
            code_text: palette[CodeForeground],
            sidebar: palette[Sidebar],
            sidebar_text: palette[SidebarForeground],
            sidebar_muted: palette[SidebarMutedForeground],
            sidebar_label: palette[SecondaryLabel],
            sidebar_button: palette[SidebarControlSurface],
            sidebar_border: palette[SidebarBorder],
            row_hover: palette[SidebarRowHover],
            row_open: palette[SidebarRowActive],
        }
    }
}

fn in_terminal(color: Color) -> screen::Rgb {
    let [red, green, blue] = [color.red, color.green, color.blue].map(|channel| (channel * 255.).round() as u8);
    screen::Rgb(red, green, blue)
}

/// The same colour, more transparent.
fn shown(color: Color, opacity: f64) -> Color {
    Color { alpha: color.alpha * opacity, ..color }
}

impl Theme {
    pub fn new(theme: &core::Theme) -> Self {
        let is_dark = theme.appearance == Appearance::Dark;
        let by = |dark: u32, light: u32| Color::hex(if is_dark { dark } else { light });
        let palette = theme.palette.as_ref();
        let tokens = match palette {
            Some(palette) => Tokens::of(palette),
            None if is_dark => Tokens::dark(),
            None => Tokens::light(),
        };
        let is_t3_chat = theme.built_in == Some(T3_CHAT);
        let has_artwork = palette.is_none() || theme.built_in.is_some();
        let none = Color { alpha: 0., ..Color::BLACK };
        let on_background = |color: Color, opacity| shown(color, opacity).over(tokens.background);
        // A role that the theme gives its own colour, or what T3 Code's own look has there.
        let role = |role: Role, stock: Color| palette.map_or(stock, |palette| palette[role]);

        let primary =
            if is_dark { Color::hex(0x346bf1) } else { Oklch { lightness: 0.488, chroma: 0.217, hue: 264. }.color() };

        // Code is on the same surface as everything else, unless a theme has one for it.
        let code = match palette {
            Some(_) => tokens.output,
            None if is_dark => shown(tokens.input, 0.32),
            None => tokens.secondary,
        };
        let code_edge = match palette {
            Some(_) => tokens.border,
            None if is_dark => none,
            None => shown(tokens.border, 0.7),
        };
        let composer = on_background(if palette.is_none() && !is_dark { tokens.card } else { tokens.raised }, 0.8);
        let composer_edge = match palette {
            Some(_) if is_t3_chat && is_dark => Color::hex(0x241e28),
            Some(_) if is_dark => tokens.background.mix(tokens.input, 0.3),
            Some(palette) => palette[Role::ToolbarBorder],
            None if is_dark => shown(Color::WHITE, 0.055),
            None => shown(Color::BLACK, 0.08),
        };
        let composer_shine = match palette {
            _ if !is_dark => none,
            Some(_) if is_t3_chat => shown(Color::hex(0x432d48), 0.12),
            Some(_) => shown(tokens.input, 0.12),
            None => shown(Color::WHITE, 0.03),
        };
        let popover = on_background(tokens.popover, 0.835);
        let (button, button_hover, button_edge) = if is_dark {
            (shown(tokens.input, 0.32), shown(tokens.input, 0.64), tokens.input)
        } else {
            (tokens.popover, shown(tokens.accent, 0.5).over(tokens.popover), tokens.input)
        };
        let sidebar_edge = match palette {
            Some(_) if is_t3_chat && is_dark => tokens.sidebar_border,
            Some(_) => shown(tokens.sidebar_text, if is_dark { 0.08 } else { 0.1 }),
            None => tokens.sidebar_border,
        };
        // White on a picture, as in every theme with one.
        let title =
            |own, muted| if has_artwork { (Color::hex(0xf1f3f7), shown(Color::WHITE, 0.7)) } else { (own, muted) };
        let (sidebar_title, sidebar_title_muted) = title(tokens.sidebar_text, tokens.muted_text);

        let links = palette.cloned().unwrap_or_else(|| Palette::standard(theme.appearance));
        let documents = Document::ALL.map(|(_, chroma, hue)| links.readable(Oklch { lightness: 0.62, chroma, hue }));
        let message_file = links.has_contrary_bubbles().then_some(tokens.message_text);
        let syntax = &theme.syntax;

        let styles = theme.styles.clone();
        let block = styles.frame(Part::CodeBlock);
        let code = block.background.unwrap_or(code);
        let code_edge = match block.border_width {
            Some(0.) => none,
            _ => block.border_color.unwrap_or(code_edge),
        };
        let selection = styles.frame(Part::Selection).background;
        let scroll_thumb = styles.frame(Part::ScrollThumb).background;

        Self {
            is_dark,
            built_in: theme.built_in,
            has_artwork,

            background: tokens.background.into_hsla(),
            foreground: tokens.foreground.into_hsla(),
            muted: tokens.muted_text.into_hsla(),
            card: tokens.card.into_hsla(),
            border: tokens.border.into_hsla(),
            divider: shown(tokens.border, 0.65).into_hsla(),
            accent: tokens.accent.into_hsla(),
            accent_on_background: on_background(tokens.accent, 1.).into_hsla(),
            badge: if palette.is_none() && is_dark { shown(Color::WHITE, 0.06) } else { tokens.secondary }.into_hsla(),
            well: shown(tokens.muted, 0.45).into_hsla(),
            frame: shown(tokens.muted, 0.6).into_hsla(),
            plan: on_background(tokens.card, 0.7).into_hsla(),
            rule: if is_dark { tokens.muted_text } else { tokens.border }.into_hsla(),
            link: by(0x51a2ff, 0x1447e6).into_hsla(),
            primary: role(Role::MessageAction, primary).into_hsla(),
            primary_text: role(Role::MessageActionForeground, Color::WHITE).into_hsla(),
            focus: role(Role::Focus, primary).into_hsla(),
            // Browsers have this one, and themes may replace it.
            selection: selection.unwrap_or(shown(Color::hex(0x0041c6), if is_dark { 0.8 } else { 0.25 })).into_hsla(),
            scroll_thumb: scroll_thumb.unwrap_or(shown(by(0xffffff, 0x18181b), 0.2)).into_hsla(),

            message: tokens.message.into_hsla(),
            message_text: tokens.message_text.into_hsla(),
            message_file: message_file.map(IntoHsla::into_hsla),
            picture_edge: if is_dark { shown(Color::WHITE, 0.12) } else { shown(Color::BLACK, 0.09) }.into_hsla(),

            code: code.into_hsla(),
            code_edge: code_edge.into_hsla(),
            code_text: tokens.code_text.into_hsla(),
            plain_code: shown(tokens.code_text, if palette.is_none() { 0.9 } else { 1. }).into_hsla(),
            code_header: block
                .background
                .unwrap_or(if is_dark { tokens.output } else { code })
                .over(tokens.background)
                .into_hsla(),
            output: tokens.output.into_hsla(),
            inline_code: if is_t3_chat && !is_dark { tokens.message } else { shown(tokens.foreground, 0.1) }
                .into_hsla(),

            // As browsers draw them.
            checked: by(0x99c8ff, 0x0075ff).into_hsla(),
            check: by(0x000000, 0xffffff).into_hsla(),
            unchecked: by(0x3b3b3b, 0xffffff).into_hsla(),
            checkbox_line: by(0x858585, 0x767676).into_hsla(),

            success: by(0x00d492, 0x007a55).into_hsla(),
            warning: tokens.warning_text.into_hsla(),
            error: tokens.error_text.into_hsla(),
            danger: tokens.error.into_hsla(),
            failed: shown(tokens.error_icon, 0.4).into_hsla(),
            dot_done: Color::hex(0x00bc7d).into_hsla(),
            dot_working: Color::hex(0x2b7fff).into_hsla(),
            dot_failed: tokens.error.into_hsla(),
            question: by(0xa3b3ff, 0x4f39f6).into_hsla(),
            guest: by(0xf4a8ff, 0xc800de).into_hsla(),
            pull_request_open: shown(by(0x5ee9b5, 0x009966), if is_dark { 0.9 } else { 1. }).into_hsla(),
            pull_request_merged: shown(by(0xc4b4ff, 0x7f22fe), if is_dark { 0.9 } else { 1. }).into_hsla(),
            pull_request_closed: shown(by(0xffa2a2, 0xe7000b), if is_dark { 0.9 } else { 1. }).into_hsla(),

            segments: shown(tokens.input, 0.4).into_hsla(),
            segment_hover: if is_dark { shown(tokens.input, 0.32) } else { shown(tokens.background, 0.55) }.into_hsla(),
            segment_on: if is_dark { shown(tokens.input, 0.72) } else { tokens.background }.into_hsla(),
            track: tokens.muted.into_hsla(),
            warning_surface: role(Role::WarningSurface, shown(tokens.warning, if is_dark { 0.16 } else { 0.08 }))
                .into_hsla(),
            warning_edge: shown(tokens.warning, 0.32).into_hsla(),
            warning_icon: tokens.warning.into_hsla(),

            button: button.into_hsla(),
            button_hover: button_hover.into_hsla(),
            button_edge: button_edge.into_hsla(),

            composer: composer.into_hsla(),
            composer_edge: composer_edge.into_hsla(),
            composer_shine: composer_shine.into_hsla(),
            composer_shadow: shown(Color::BLACK, if is_dark { 0.6 } else { 0.05 }).into_hsla(),
            send: role(Role::MessageAction, Color::hex(0x14143c)).into_hsla(),
            send_icon: if has_artwork { Color::WHITE } else { role(Role::MessageActionForeground, Color::WHITE) }
                .into_hsla(),
            stop: composer.mix(tokens.error, 0.9).into_hsla(),
            notice: composer.mix(tokens.warning, 0.08).into_hsla(),
            notice_edge: composer.mix(tokens.warning, 0.28).into_hsla(),
            problem: composer.mix(tokens.error, 0.08).into_hsla(),
            problem_edge: composer.mix(tokens.error, 0.32).into_hsla(),

            popover: popover.into_hsla(),
            popover_edge: shown(tokens.foreground, 0.1).into_hsla(),
            popover_shadow: shown(Color::BLACK, if is_dark { 0.25 } else { 0.1 }).into_hsla(),
            dialog_shadow: shown(Color::BLACK, if is_dark { 0.6 } else { 0.25 }).into_hsla(),
            preview: tokens.popover.over(tokens.background).into_hsla(),

            header: role(Role::Toolbar, tokens.background).into_hsla(),
            header_text: role(Role::ToolbarForeground, tokens.foreground).into_hsla(),
            header_button: role(Role::ToolbarControl, none).into_hsla(),
            header_button_hover: role(Role::ToolbarControlHover, tokens.accent).into_hsla(),
            header_icon: role(Role::ToolbarControlForeground, shown(tokens.foreground, 0.8)).into_hsla(),

            sidebar: tokens.sidebar.into_hsla(),
            sidebar_edge: sidebar_edge.into_hsla(),
            sidebar_border: tokens.sidebar_border.into_hsla(),
            sidebar_divider: shown(tokens.sidebar_border, 0.6).into_hsla(),
            sidebar_text: tokens.sidebar_text.into_hsla(),
            sidebar_label: tokens.sidebar_label.into_hsla(),
            sidebar_muted: tokens.sidebar_muted.into_hsla(),
            sidebar_icon: tokens.sidebar.mix(tokens.sidebar_muted, 0.85).into_hsla(),
            sidebar_title: sidebar_title.into_hsla(),
            sidebar_title_muted: sidebar_title_muted.into_hsla(),
            sidebar_button: tokens.sidebar_button.into_hsla(),
            row_hover: tokens.row_hover.into_hsla(),
            row_open: tokens.row_open.into_hsla(),
            row_edge: if is_dark { none } else { shown(tokens.sidebar_border, 0.7) }.into_hsla(),
            unsent: tokens.warning.into_hsla(),

            terminal: screen::Palette {
                foreground: in_terminal(role(Role::TerminalForeground, tokens.foreground)),
                background: in_terminal(role(Role::TerminalBackground, tokens.background).over(tokens.background)),
                cursor: in_terminal(role(Role::TerminalCursor, by(0xb4cbff, 0x26384e))),
                named: if is_dark { DARK_TERMINAL } else { LIGHT_TERMINAL }.map(screen::Rgb::hex),
            },
            terminal_selection: role(
                Role::TerminalSelection,
                if is_dark { shown(Color::hex(0xb4cbff), 0.25) } else { shown(Color::hex(0x253f63), 0.2) },
            )
            .into_hsla(),
            drawer_edge: shown(tokens.foreground, 0.17).into_hsla(),

            documents: documents.map(IntoHsla::into_hsla),
            syntax: syntax.kinds.iter().map(|color| color.into_hsla()).collect(),
            styles,
        }
    }

    /// The colour of a kind of token.
    pub fn syntax(&self, kind: u8) -> Hsla {
        self.syntax.get(usize::from(kind)).copied().unwrap_or(self.code_text)
    }

    /// The colour of a link to such a file.
    pub fn document(&self, document: Document) -> Hsla {
        self.documents[document as usize]
    }

    /// How round a part's corners are, which T3 Code itself makes `usual`.
    pub fn corner(&self, part: Part, usual: f32) -> f32 {
        // Sizes differ from the general one by the same amounts in every theme.
        let general = self.styles.radius.map_or(0., |radius| radius - 8.);
        self.styles.frame(part).radius.unwrap_or((usual + general).max(0.))
    }

    /// The corners of something that has no name in T3 Code's page.
    pub fn round(&self, usual: f32) -> f32 {
        self.corner(Part::Other, usual)
    }

    /// The corners of something that is round.
    pub fn circle(&self, size: f32) -> f32 {
        self.styles.frame(Part::Other).radius.unwrap_or(size / 2.).min(size / 2.)
    }

    /// Corners that are as round in every theme, unless its own CSS says otherwise.
    pub fn fixed(&self, usual: f32) -> f32 {
        self.styles.frame(Part::Other).radius.unwrap_or(usual).min(usual)
    }

    /// What the theme's own CSS changes about a part.
    pub fn style(&self, part: Part) -> Frame {
        self.styles.frame(part)
    }
}

/// Changes an element as the theme's own CSS changes that part. Its corners need [`Theme::corner`].
pub fn styled<T: Styled>(mut element: T, part: Part) -> T {
    let Frame { background, color, border_width, border_color, shadow, .. } = theme().style(part);
    if let Some(background) = background {
        element = element.bg(background.into_hsla());
    }
    if let Some(color) = color {
        element = element.text_color(color.into_hsla());
    }
    if let Some(width) = border_width {
        element = element.border(px(width));
    }
    if let Some(color) = border_color {
        element = element.border_color(color.into_hsla());
    }
    match shadow {
        None => element,
        Some(Shadow::None) => element.shadow(Vec::new()),
        Some(Shadow::Ring { is_inside, width, color }) => {
            // GPUI draws lines inside from the outer edge on, and the border on top of them.
            let border = if is_inside { border_width.unwrap_or(1.) } else { 0. };
            element.shadow(vec![BoxShadow {
                color: color.into_hsla(),
                offset: point(px(0.), px(0.)),
                blur_radius: px(0.),
                spread_radius: px(border + width),
                inset: is_inside,
            }])
        }
    }
}

/// The same colour, more transparent.
pub const fn fade(color: Hsla, opacity: f32) -> Hsla {
    Hsla { a: color.a * opacity, ..color }
}

/// What a colour looks like with another one on top.
pub fn cover(below: Hsla, above: Hsla) -> Hsla {
    let (below, above) = (Rgba::from(below), Rgba::from(above));
    let left = (1. - above.a) * below.a;
    let a = left + above.a;
    let part = |under: f32, over: f32| if a > 0. { (over * above.a + under * left) / a } else { 0. };
    Rgba { r: part(below.r, above.r), g: part(below.g, above.g), b: part(below.b, above.b), a }.into()
}

pub fn hex(rgb: u32) -> Hsla {
    Color::hex(rgb).into_hsla()
}

pub trait IntoHsla {
    fn into_hsla(self) -> Hsla;
}

impl IntoHsla for Color {
    fn into_hsla(self) -> Hsla {
        let channel = |channel: f64| channel.clamp(0., 1.) as f32;
        Rgba { r: channel(self.red), g: channel(self.green), b: channel(self.blue), a: channel(self.alpha) }.into()
    }
}

/// The opposite of [`IntoHsla`].
pub fn color(color: Hsla) -> Color {
    let Rgba { r, g, b, a } = color.into();
    Color { red: r.into(), green: g.into(), blue: b.into(), alpha: a.into() }
}

/// The families that text is set in.
#[derive(Clone, Debug)]
pub struct Fonts {
    /// The system's own, for what has nothing to do with the theme.
    pub system: SharedString,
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
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(color: Hsla) -> String {
        let Rgba { r, g, b, a } = color.into();
        let [r, g, b, a] = [r, g, b, a].map(|channel| (channel * 255.).round() as u8);
        if a == 255 { format!("{r:02x}{g:02x}{b:02x}") } else { format!("{r:02x}{g:02x}{b:02x}{a:02x}") }
    }

    #[test]
    fn colors_survive_the_conversion() {
        for rgb in [0x000000, 0xffffff, 0x51a2ff, 0x0d9ab4, 0xd97757, 0xffb900, 0x00d492, 0x346bf1, 0xc4b4ff, 0x8f8f8f]
        {
            assert_eq!(bytes(hex(rgb)), format!("{rgb:06x}"));
            assert_eq!(bytes(color(hex(rgb)).into_hsla()), format!("{rgb:06x}"));
        }
    }

    /// These were read off T3 Code's window.
    #[test]
    fn its_own_look_is_that_of_t3_code() {
        let dark = Theme::new(&core::Theme::stock(Appearance::Dark));
        let expected = [
            (dark.background, "000000"),
            (dark.foreground, "f5f5f5"),
            (dark.card, "111111"),
            (dark.message, "1e1e1e"),
            (dark.plan, "0c0c0c"),
            (dark.composer, "0e0e0e"),
            (dark.popover, "0e0e0e"),
            (dark.code_header, "101010"),
            (dark.stop, "e33c44"),
            (dark.notice, "21190d"),
            (dark.sidebar_icon, "8b8b8b"),
            (dark.document(Document::Other), "0d9ab4"),
            (dark.document(Document::Pdf), "e46561"),
            (dark.document(Document::Word), "3e92da"),
            (dark.document(Document::Spreadsheet), "479e58"),
            (dark.document(Document::Slides), "cd7833"),
            (dark.document(Document::Epub), "937cea"),
        ];
        for (color, expected) in expected {
            assert_eq!(bytes(color), expected);
        }
        let light = Theme::new(&core::Theme::stock(Appearance::Light));
        assert_eq!([light.background, light.foreground, light.message].map(bytes), ["fcfcfc", "18181b", "ebebed"]);
    }

    #[test]
    fn themes_change_everything_at_once() {
        let mut look = core::Theme::stock(Appearance::Dark);
        look.palette = Some(Palette::vivid(Appearance::Dark, Color::hex(0x1a1b26), Color::hex(0x7aa2f7)));
        look.styles = Styles::read(
            ":root { --radius: 2px } [data-user-message-bubble] { border-radius: 1px }",
            "mine",
            look.appearance,
            look.palette.as_ref().unwrap(),
        );
        let theme = Theme::new(&look);
        assert_eq!(bytes(theme.background), "1a1b26");
        assert!(!theme.has_artwork);
        assert_eq!(
            [theme.corner(Part::Bubble, 20.), theme.round(8.), theme.round(4.), theme.circle(10.)],
            [1., 2., 0., 5.]
        );
        look.styles = Styles::read("* { border-radius: 0 }", "mine", look.appearance, look.palette.as_ref().unwrap());
        let square = Theme::new(&look);
        assert_eq!([square.circle(10.), square.fixed(4.), square.round(8.)], [0.; 3]);
        set(&look);
        assert_eq!(bytes(super::theme().background), "1a1b26");
    }
}
