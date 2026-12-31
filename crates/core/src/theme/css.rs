//! The part of CSS that themes use to restyle what R3 Code draws.
//!
//! T3 Code is a web page, so a theme's CSS can change anything there. Here it reaches the elements
//! that T3 Code names for it (`THEME_CSS_HOOKS` in its `themeCss.ts`), with their colours, borders,
//! corners, shadows and fonts. Everything else is ignored.

use super::{
    Appearance,
    color::Color,
    palette::{Palette, Role},
};

/// What a theme can restyle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Part {
    /// Whatever has no name of its own.
    Other,
    Page,
    Sidebar,
    ThreadRow,
    Monogram,
    Header,
    Conversation,
    Bubble,
    CodeBlock,
    Composer,
    FocusedComposer,
    Details,
    Button,
    Selection,
    ScrollThumb,
    HoveredScrollThumb,
}

impl Part {
    const ALL: [Self; 16] = [
        Self::Other,
        Self::Page,
        Self::Sidebar,
        Self::ThreadRow,
        Self::Monogram,
        Self::Header,
        Self::Conversation,
        Self::Bubble,
        Self::CodeBlock,
        Self::Composer,
        Self::FocusedComposer,
        Self::Details,
        Self::Button,
        Self::Selection,
        Self::ScrollThumb,
        Self::HoveredScrollThumb,
    ];

    /// The element in T3 Code's page, after those around it that have a name.
    fn path(self) -> Vec<Element> {
        let slot = |name| Element::new("div").with("data-slot", name);
        let sidebar = [slot("sidebar"), slot("sidebar-inner")];
        let conversation = Element::new("div").with("data-workspace-area", "conversation");
        let row = |role| {
            let row = Element::new("div").with("data-timeline-row-kind", "message").with("data-message-role", role);
            [conversation.clone(), Element::new("div").class("messages-timeline-scroll"), row]
        };
        let composer = [conversation.clone(), Element::new("form").with("data-chat-composer-form", "")];
        let within = |around: &[Element], element| [around, &[element]].concat();
        match self {
            Self::Other => vec![Element::new("div")],
            Self::Page => vec![],
            Self::Sidebar => sidebar.to_vec(),
            Self::ThreadRow => within(&sidebar, Element::new("div").with("data-thread-item", "")),
            Self::Monogram => within(&sidebar, Element { tag: "span", ..slot("project-monogram") }),
            Self::Header => vec![Element::new("header").with("data-chat-header", "")],
            Self::Conversation => vec![conversation],
            Self::Bubble => within(&row("user"), Element::new("div").with("data-user-message-bubble", "")),
            Self::CodeBlock => {
                let reply = within(&row("assistant"), Element::new("div").class("chat-markdown"));
                within(&reply, Element::new("div").class("chat-markdown-codeblock"))
            }
            Self::Composer => within(&composer, slot("composer-host")),
            Self::FocusedComposer => within(&composer, slot("composer-host").state("focus-within")),
            Self::Details => vec![Element::new("div").with("data-thread-details-card", "")],
            Self::Button => vec![Element { tag: "button", ..slot("button") }],
            Self::Selection => vec![Element::new("div").pseudo("selection")],
            Self::ScrollThumb => vec![Element::new("div").pseudo("-webkit-scrollbar-thumb")],
            Self::HoveredScrollThumb => vec![Element::new("div").pseudo("-webkit-scrollbar-thumb").state("hover")],
        }
    }
}

/// What a theme changes about a part. `None` leaves it as it is.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Frame {
    pub background: Option<Color>,
    pub color: Option<Color>,
    pub border_width: Option<f32>,
    pub border_color: Option<Color>,
    pub radius: Option<f32>,
    pub shadow: Option<Shadow>,
}

/// In place of the shadow that a part would have.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Shadow {
    None,
    /// A line around the part, or inside of its border.
    Ring {
        is_inside: bool,
        width: f32,
        color: Color,
    },
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Styles {
    frames: [Frame; Part::ALL.len()],
    /// The families for text, best first, if the theme names them.
    pub text: Vec<String>,
    pub code: Vec<String>,
    /// How round corners are in general. T3 Code's own number for this is 8.
    pub radius: Option<f32>,
}

impl Styles {
    pub fn read(css: &str, theme: &str, appearance: Appearance, palette: &Palette) -> Self {
        let rules = rules(css);
        if rules.is_empty() {
            return Self::default();
        }
        let mut html = Element::new("html").with("data-theme-id", theme);
        if appearance == Appearance::Dark {
            html = html.class("dark");
        }
        let around = [html, Element::new("body")];
        let variables = Variables { page: Cascade::of(&rules, &around[..1]), palette };
        let frame = |part: Part| {
            let path = [&around, part.path().as_slice()].concat();
            Cascade::of(&rules, &path).frame(&variables)
        };
        let families = |value: Option<String>| value.map(|value| families(&value)).unwrap_or_default();
        let page = Cascade::of(&rules, &around);
        let text = page.get("font-family").or_else(|| variables.page.get("font-family"));
        Self {
            frames: Part::ALL.map(frame),
            text: families(text.map_or_else(|| variables.get("--font-sans"), |family| variables.fill(&family))),
            code: families(variables.get("--font-mono")),
            radius: variables.get("--radius").and_then(|radius| length(&radius)),
        }
    }

    pub fn frame(&self, part: Part) -> Frame {
        self.frames[part as usize]
    }
}

#[derive(Clone, Default)]
struct Element {
    tag: &'static str,
    classes: Vec<&'static str>,
    attributes: Vec<(&'static str, String)>,
    /// Such as "hover".
    states: Vec<&'static str>,
    /// The name of a pseudo-element, or "".
    pseudo: &'static str,
}

impl Element {
    fn new(tag: &'static str) -> Self {
        Self { tag, ..Self::default() }
    }

    fn with(mut self, name: &'static str, value: &str) -> Self {
        self.attributes.push((name, value.into()));
        self
    }

    fn class(mut self, class: &'static str) -> Self {
        self.classes.push(class);
        self
    }

    fn state(mut self, state: &'static str) -> Self {
        self.states.push(state);
        self
    }

    fn pseudo(self, pseudo: &'static str) -> Self {
        Self { pseudo, ..self }
    }
}

struct Rule {
    selectors: Vec<Selector>,
    declarations: Vec<Declaration>,
}

struct Declaration {
    name: String,
    value: String,
    is_important: bool,
}

/// Compounds from the outermost element to the one that is meant.
struct Selector(Vec<Compound>);

#[derive(Default)]
struct Compound {
    tests: Vec<Test>,
    pseudo: String,
}

enum Test {
    Tag(String),
    Class(String),
    /// The attribute, how to compare it, and with what.
    Attribute(String, char, String),
    State(String),
    Root,
    Is(Vec<Selector>),
    Where(Vec<Selector>),
    Not(Vec<Selector>),
    /// Something that no element here has.
    Never,
}

impl Selector {
    fn matches(&self, path: &[Element]) -> bool {
        let Some((element, around)) = path.split_last() else { return false };
        let Some((compound, outer)) = self.0.split_last() else { return false };
        if !compound.matches(element, around) {
            return false;
        }
        // Each compound further out may skip elements, and the closest match leaves the most room.
        let mut around = around;
        for compound in outer.iter().rev() {
            let found = (0..around.len()).rev().find(|at| compound.matches(&around[*at], &around[..*at]));
            let Some(at) = found else { return false };
            around = &around[..at];
        }
        true
    }

    fn weight(&self) -> [u32; 3] {
        self.0.iter().map(Compound::weight).fold([0; 3], add)
    }
}

impl Compound {
    fn matches(&self, element: &Element, around: &[Element]) -> bool {
        self.pseudo == element.pseudo && self.tests.iter().all(|test| test.matches(element, around))
    }

    fn weight(&self) -> [u32; 3] {
        let pseudo = [0, 0, u32::from(!self.pseudo.is_empty())];
        self.tests.iter().map(Test::weight).fold(pseudo, add)
    }
}

impl Test {
    fn matches(&self, element: &Element, around: &[Element]) -> bool {
        // These are about the element, whatever its pseudo-elements are.
        let any = |selectors: &[Selector]| {
            let path = [around, &[Element { pseudo: "", ..element.clone() }]].concat();
            selectors.iter().any(|selector| selector.matches(&path))
        };
        match self {
            Self::Tag(tag) => tag == element.tag,
            Self::Class(class) => element.classes.contains(&class.as_str()),
            Self::Attribute(name, comparison, wanted) => element.attributes.iter().any(|(known, value)| {
                known == name
                    && match comparison {
                        '=' => value == wanted,
                        '^' => value.starts_with(wanted),
                        '$' => value.ends_with(wanted),
                        '*' => value.contains(wanted),
                        '~' => value.split(' ').any(|word| word == wanted),
                        _ => true,
                    }
            }),
            Self::State(state) => element.states.contains(&state.as_str()),
            Self::Root => element.tag == "html",
            Self::Is(selectors) | Self::Where(selectors) => any(selectors),
            Self::Not(selectors) => !any(selectors),
            Self::Never => false,
        }
    }

    fn weight(&self) -> [u32; 3] {
        match self {
            Self::Tag(_) => [0, 0, 1],
            Self::Is(selectors) | Self::Not(selectors) => {
                selectors.iter().map(Selector::weight).max().unwrap_or_default()
            }
            Self::Where(_) => [0; 3],
            _ => [0, 1, 0],
        }
    }
}

fn add(one: [u32; 3], two: [u32; 3]) -> [u32; 3] {
    std::array::from_fn(|index| one[index] + two[index])
}

/// The declarations that apply to one element, weakest first.
struct Cascade<'a>(Vec<&'a Declaration>);

impl<'a> Cascade<'a> {
    fn of(rules: &'a [Rule], path: &[Element]) -> Self {
        let mut found = Vec::new();
        for rule in rules {
            let weights = rule.selectors.iter().filter(|selector| selector.matches(path)).map(Selector::weight);
            if let Some(weight) = weights.max() {
                found.extend(rule.declarations.iter().map(|declaration| (weight, declaration)));
            }
        }
        // Equals stay in the order they are written in.
        found.sort_by_key(|(weight, declaration)| (declaration.is_important, *weight));
        Self(found.into_iter().map(|(_, declaration)| declaration).collect())
    }

    fn get(&self, name: &str) -> Option<String> {
        self.0.iter().rfind(|declaration| declaration.name == name).map(|declaration| declaration.value.clone())
    }

    fn frame(&self, variables: &Variables) -> Frame {
        let mut frame = Frame::default();
        for Declaration { name, value, .. } in &self.0 {
            let Some(value) = variables.fill(value) else { continue };
            let color = || variables.color(&value);
            match name.as_str() {
                "background" | "background-color" => frame.background = color().or(frame.background),
                "color" => frame.color = color().or(frame.color),
                "border-color" => frame.border_color = color().or(frame.border_color),
                "border-width" => frame.border_width = length(&value).or(frame.border_width),
                "border-radius" => {
                    // One corner stands for all of them.
                    frame.radius = value.split_whitespace().next().and_then(length).or(frame.radius);
                }
                "border" => {
                    let parts = parts(&value, ' ');
                    let is_none = parts.contains(&"none") || parts.contains(&"hidden");
                    let width = parts.iter().find_map(|part| length(part));
                    frame.border_width = if is_none { Some(0.) } else { width.or(Some(3.)) };
                    frame.border_color = parts.iter().find_map(|part| variables.color(part)).or(frame.border_color);
                }
                "box-shadow" => frame.shadow = shadow(&value, variables).or(frame.shadow),
                _ => {}
            }
        }
        frame
    }
}

/// Understands `none`, and shadows that are a line of one colour.
fn shadow(value: &str, variables: &Variables) -> Option<Shadow> {
    if value == "none" {
        return Some(Shadow::None);
    }
    parts(value, ',').into_iter().find_map(|shadow| {
        let parts = parts(shadow, ' ');
        let lengths: Vec<f32> = parts.iter().filter_map(|part| length(part)).collect();
        let color = parts.iter().find_map(|part| variables.color(part))?;
        let [0., 0., 0., width] = lengths[..] else { return None };
        Some(Shadow::Ring { is_inside: parts.contains(&"inset"), width, color })
    })
}

struct Variables<'a> {
    page: Cascade<'a>,
    palette: &'a Palette,
}

impl Variables<'_> {
    fn get(&self, name: &str) -> Option<String> {
        self.fill(&self.page.get(name)?)
    }

    /// Puts the values of variables in their places.
    fn fill(&self, value: &str) -> Option<String> {
        self.fill_to(value, 8)
    }

    fn fill_to(&self, value: &str, depth: u32) -> Option<String> {
        let Some(start) = value.find("var(") else { return Some(value.into()) };
        let depth = depth.checked_sub(1)?;
        let inside = &value[start + 4..];
        let end = closing(inside)?;
        let (name, fallback) = inside[..end].split_once(',').map_or((&inside[..end], None), |(n, f)| (n, Some(f)));
        let name = name.trim();
        let filled = match (self.page.get(name), fallback) {
            (Some(own), _) => self.fill_to(&own, depth)?,
            (None, _) if self.of_app(name).is_some() => {
                let color = self.of_app(name)?;
                let [red, green, blue] = [color.red, color.green, color.blue].map(|channel| channel * 255.);
                format!("rgb({red} {green} {blue} / {})", color.alpha)
            }
            (None, Some(fallback)) => self.fill_to(fallback.trim(), depth)?,
            (None, None) => return None,
        };
        self.fill_to(&format!("{}{filled}{}", &value[..start], &inside[end + 1..]), depth)
    }

    /// The variables that T3 Code's own styles are made of.
    fn of_app(&self, name: &str) -> Option<Color> {
        use Role::*;
        let name = name.strip_prefix("--")?;
        let role = match name.strip_prefix("color-").unwrap_or(name) {
            "background" => Canvas,
            "foreground" | "card-foreground" | "popover-foreground" => Text,
            "card" => Surface,
            "popover" => SurfaceOverlay,
            "surface-raised" => SurfaceRaised,
            "primary" => MessageAction,
            "primary-foreground" => MessageActionForeground,
            "accent" => AccentSurface,
            "accent-foreground" => AccentSurfaceForeground,
            "destructive" => Error,
            "destructive-foreground" => ErrorForeground,
            "ring" => Focus,
            "sidebar-accent" => SidebarRowActive,
            other => Role::ALL.into_iter().find(|role| {
                let name = role.name();
                let app = other.strip_prefix("app-theme-").unwrap_or(other);
                name.len() <= app.len() && kebab(name) == app
            })?,
        };
        Some(self.palette[role])
    }

    fn color(&self, value: &str) -> Option<Color> {
        let Some(mixed) = value.strip_prefix("color-mix(").and_then(|value| value.strip_suffix(')')) else {
            return Color::parse(value);
        };
        let [_, one, two] = parts(mixed, ',')[..] else { return None };
        let read = |part: &str| {
            let words = parts(part, ' ');
            let share = words.iter().find_map(|word| word.strip_suffix('%')?.parse::<f64>().ok());
            Some((words.iter().find_map(|word| self.color(word))?, share.map(|share| share / 100.)))
        };
        let ((one, one_share), (two, two_share)) = (read(one)?, read(two)?);
        let share = one_share.or(two_share.map(|share| 1. - share)).unwrap_or(0.5);
        // Colours count as much as they are visible.
        let alpha = one.alpha * share + two.alpha * (1. - share);
        if alpha <= 0. {
            return Some(Color { alpha: 0., ..one });
        }
        Some(Color { alpha, ..one.mix(two, two.alpha * (1. - share) / alpha) })
    }
}

fn kebab(name: &str) -> String {
    let mut kebab = String::new();
    for c in name.chars() {
        if c.is_ascii_uppercase() {
            kebab.push('-');
        }
        kebab.push(c.to_ascii_lowercase());
    }
    kebab
}

/// In pixels.
fn length(value: &str) -> Option<f32> {
    let value = value.trim();
    if let Some(sum) = value.strip_prefix("calc(").and_then(|value| value.strip_suffix(')')) {
        let words = parts(sum, ' ');
        let [one, operator, two] = words[..] else { return None };
        return match operator {
            "+" => Some(length(one)? + length(two)?),
            "-" => Some(length(one)? - length(two)?),
            "*" => Some(length(one)? * two.parse::<f32>().ok()?),
            _ => None,
        };
    }
    let units = [("px", 1.), ("rem", 16.), ("em", 16.)];
    let (number, pixels) =
        units.iter().find_map(|(unit, pixels)| Some((value.strip_suffix(unit)?, *pixels))).unwrap_or((value, 0.));
    let number: f32 = number.trim().parse().ok()?;
    // Only zero needs no unit.
    (number.is_finite() && (pixels > 0. || number == 0.)).then_some(number * pixels)
}

fn families(value: &str) -> Vec<String> {
    let name = |family: &str| family.trim_matches(['"', '\'']).trim().to_owned();
    parts(value, ',').into_iter().map(name).filter(|name| !name.is_empty() && name != "inherit").collect()
}

/// Splits at a character, but neither in brackets nor in strings.
fn parts(text: &str, at: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut scan = Scan::default();
    for (index, c) in text.char_indices() {
        let is_free = scan.is_free();
        scan.step(c);
        if is_free && (c == at || at == ' ' && c.is_ascii_whitespace()) {
            parts.push(text[start..index].trim());
            start = index + c.len_utf8();
        }
    }
    parts.push(text[start..].trim());
    parts.retain(|part| !part.is_empty());
    parts
}

/// Where the bracket ends that the text is in.
fn closing(text: &str) -> Option<usize> {
    find_free(text, &[')', ']', '}'])
}

/// The first of these characters that is neither in brackets nor in a string.
fn find_free(text: &str, wanted: &[char]) -> Option<usize> {
    let mut scan = Scan::default();
    let found = text.char_indices().find(|(_, c)| {
        let is_free = scan.is_free();
        scan.step(*c);
        is_free && wanted.contains(c)
    });
    found.map(|(index, _)| index)
}

/// Keeps track of brackets and strings.
#[derive(Clone, Copy, Default)]
struct Scan {
    depth: u32,
    quote: Option<char>,
    is_escaped: bool,
}

impl Scan {
    fn is_free(self) -> bool {
        self.depth == 0 && self.quote.is_none() && !self.is_escaped
    }

    fn step(&mut self, c: char) {
        if self.is_escaped {
            self.is_escaped = false;
            return;
        }
        match (self.quote, c) {
            (_, '\\') => self.is_escaped = true,
            (Some(quote), _) if quote == c => self.quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => self.quote = Some(c),
            (None, '(' | '[' | '{') => self.depth += 1,
            (None, ')' | ']' | '}') => self.depth = self.depth.saturating_sub(1),
            _ => {}
        }
    }
}

/// Rules in `@media` and the like are left out, as nothing here knows their conditions.
fn rules(css: &str) -> Vec<Rule> {
    let css = without_comments(css);
    let mut rest = css.as_str();
    let mut rules = Vec::new();
    while let Some(end) = find_free(rest, &['{', ';']) {
        let (head, is_statement) = (rest[..end].trim(), rest[end..].starts_with(';'));
        rest = &rest[end + 1..];
        if is_statement {
            continue;
        }
        let Some(end) = closing(rest) else { break };
        if !head.starts_with('@') {
            let declarations: Vec<_> = parts(&rest[..end], ';').into_iter().filter_map(declaration).collect();
            let selectors = parts(head, ',').into_iter().filter_map(selector).collect();
            rules.push(Rule { selectors, declarations });
        }
        rest = &rest[end + 1..];
    }
    rules
}

fn without_comments(css: &str) -> String {
    let mut out = String::with_capacity(css.len());
    let mut rest = css;
    while let Some((before, after)) = rest.split_once("/*") {
        out.push_str(before);
        out.push(' ');
        rest = after.split_once("*/").map_or("", |(_, rest)| rest);
    }
    out + rest
}

fn declaration(text: &str) -> Option<Declaration> {
    let (name, value) = text.split_once(':')?;
    let (name, value) = (name.trim(), value.trim());
    let important = value.rsplit_once('!').filter(|(_, word)| word.trim().eq_ignore_ascii_case("important"));
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_');
    name.chars().all(is_name).then(|| Declaration {
        name: if name.starts_with("--") { name.into() } else { name.to_ascii_lowercase() },
        value: important.map_or(value, |(value, _)| value.trim()).into(),
        is_important: important.is_some(),
    })
}

fn selector(text: &str) -> Option<Selector> {
    // A child is found like any other element inside.
    let compounds: Option<Vec<_>> = parts(text, ' ')
        .into_iter()
        .flat_map(|part| if part.contains(['(', '[']) { vec![part] } else { part.split('>').collect() })
        .filter(|part| !matches!(*part, ">" | ""))
        .map(compound)
        .collect();
    compounds.filter(|compounds| !compounds.is_empty()).map(Selector)
}

fn compound(text: &str) -> Option<Compound> {
    let is_name = |c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_') || !c.is_ascii();
    let mut compound = Compound::default();
    let mut rest = text;
    let name = |rest: &mut &str| {
        let end = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
        let (name, after) = rest.split_at(end);
        *rest = after;
        name.to_owned()
    };
    if let Some(after) = rest.strip_prefix('*') {
        rest = after;
    } else if rest.starts_with(is_name) {
        compound.tests.push(Test::Tag(name(&mut rest).to_ascii_lowercase()));
    }
    while let Some(first) = rest.chars().next() {
        rest = &rest[first.len_utf8()..];
        let test = match first {
            '.' => Test::Class(name(&mut rest)),
            '#' => {
                name(&mut rest);
                Test::Never
            }
            '[' => {
                let end = closing(rest)?;
                let test = attribute(&rest[..end]);
                rest = &rest[end + 1..];
                test
            }
            ':' if rest.starts_with(':') => {
                rest = &rest[1..];
                compound.pseudo = name(&mut rest);
                continue;
            }
            ':' => {
                let state = name(&mut rest).to_ascii_lowercase();
                match rest.strip_prefix('(') {
                    None if state == "root" => Test::Root,
                    None if matches!(state.as_str(), "before" | "after") => Test::Never,
                    None => Test::State(state),
                    Some(inside) => {
                        let end = closing(inside)?;
                        let selectors = parts(&inside[..end], ',').into_iter().filter_map(selector).collect();
                        rest = &inside[end + 1..];
                        match state.as_str() {
                            "is" => Test::Is(selectors),
                            "where" => Test::Where(selectors),
                            "not" => Test::Not(selectors),
                            _ => Test::Never,
                        }
                    }
                }
            }
            // Siblings, for one.
            _ => return None,
        };
        compound.tests.push(test);
    }
    Some(compound)
}

fn attribute(text: &str) -> Test {
    let Some((name, value)) = text.split_once('=') else {
        return Test::Attribute(text.trim().into(), ' ', String::new());
    };
    let (name, comparison) = match name.strip_suffix(['^', '$', '*', '~', '|']) {
        Some(short) => (short, name.chars().next_back().unwrap_or('=')),
        None => (name, '='),
    };
    Test::Attribute(name.trim().into(), comparison, value.trim().trim_matches(['"', '\'']).into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(css: &str, appearance: Appearance) -> Styles {
        Styles::read(css, "mine", appearance, &Palette::standard(appearance))
    }

    fn frame(css: &str, part: Part) -> Frame {
        read(css, Appearance::Dark).frame(part)
    }

    #[test]
    fn a_whole_theme_is_read() {
        let css = r#"
            :root { --round: 0px; }
            *, *::before, *::after { border-radius: 0 !important; } /* "all; {of} them */
            :root, .dark { --font-sans: monospace, "My Mono"; --font-mono: 'My Mono', monospace; --radius: var(--round); }
            html, body { font-family: var(--font-sans) !important; }
            [data-slot="menu-popup"], [data-slot="composer-host"] { background: #1a1b26 !important; }
            [data-slot="composer-host"] { border: 1px solid #53576c !important; box-shadow: none !important; }
            [data-slot="composer-host"]:focus-within {
              border-color: #7aa2f7 !important; box-shadow: inset 0 0 0 1px #7aa2f7 !important;
            }
            [data-user-message-bubble] { border: 1px solid #3e4152 !important }
            ::-webkit-scrollbar-thumb { background: #414868; }
            ::-webkit-scrollbar-thumb:hover { background: #565f89; }
            ::selection { background: #292e42; color: #c0caf5; }
        "#;
        let styles = read(css, Appearance::Dark);
        assert_eq!(styles.text, ["monospace", "My Mono"]);
        assert_eq!(styles.code, ["My Mono", "monospace"]);
        assert_eq!(styles.radius, Some(0.));
        assert!(Part::ALL.iter().filter(|part| (**part as usize) < 13).all(|p| styles.frame(*p).radius == Some(0.)));
        let blue = Color::hex(0x7aa2f7);
        let composer = Frame {
            background: Some(Color::hex(0x1a1b26)),
            border_width: Some(1.),
            border_color: Some(Color::hex(0x53576c)),
            radius: Some(0.),
            shadow: Some(Shadow::None),
            color: None,
        };
        assert_eq!(styles.frame(Part::Composer), composer);
        let focused = Frame {
            border_color: Some(blue),
            shadow: Some(Shadow::Ring { is_inside: true, width: 1., color: blue }),
            ..composer
        };
        assert_eq!(styles.frame(Part::FocusedComposer), focused);
        assert_eq!(styles.frame(Part::Bubble).border_color, Some(Color::hex(0x3e4152)));
        assert_eq!(styles.frame(Part::Other).background, None);
        assert_eq!(styles.frame(Part::Selection).background, Some(Color::hex(0x292e42)));
        assert_eq!(styles.frame(Part::ScrollThumb).background, Some(Color::hex(0x414868)));
        assert_eq!(styles.frame(Part::HoveredScrollThumb).background, Some(Color::hex(0x565f89)));
    }

    #[test]
    fn the_strongest_rule_wins() {
        let radius = |css| frame(css, Part::Bubble).radius;
        assert_eq!(radius("[data-user-message-bubble] { border-radius: 4px } div { border-radius: 9px }"), Some(4.));
        assert_eq!(radius("div { border-radius: 4px } div { border-radius: 9px }"), Some(9.));
        assert_eq!(radius("div { border-radius: 4px !important } .dark div { border-radius: 9px }"), Some(4.));
        assert_eq!(radius(":where(.dark) div { border-radius: 4px } html div { border-radius: 9px }"), Some(9.));
        assert_eq!(radius(".dark { border-radius: 4px }"), None);
        assert_eq!(
            radius("@media print { div { border-radius: 4px } } @import 'a'; span, div { border-radius: 1rem }"),
            Some(16.)
        );
        assert_eq!(radius("div { border-radius: 4px"), None);
    }

    #[test]
    fn selectors_find_their_elements() {
        let matches =
            |selector: &str, part| frame(&format!("{selector} {{ border-radius: 1px }}"), part).radius.is_some();
        assert!(matches(
            ".messages-timeline-scroll [data-message-role=\"user\"] > [data-user-message-bubble]",
            Part::Bubble
        ));
        assert!(matches("html[data-theme-id='mine'] .chat-markdown .chat-markdown-codeblock", Part::CodeBlock));
        assert!(matches("html.dark [data-slot^=composer]", Part::Composer));
        assert!(matches(":is([data-thread-item], .x):not(:hover)", Part::ThreadRow));
        assert!(!matches("[data-timeline-row-kind]", Part::Bubble));
        assert!(!matches(":root:not(.dark) div", Part::Bubble));
        assert!(!matches("[data-slot=\"composer-host\"]:focus-within", Part::Composer));
        assert!(!matches("[data-slot=\"composer-host\"]::before", Part::Composer));
        assert!(!matches("#root div", Part::Bubble));
        assert!(!matches("p + div", Part::Bubble));
        let light = read(":root:not(.dark) div { border-radius: 1px }", Appearance::Light);
        assert_eq!(light.frame(Part::Bubble).radius, Some(1.));
    }

    #[test]
    fn values_may_refer_to_others() {
        let background = |value: &str| {
            frame(
                &format!(":root {{ --a: var(--b); --b: #102030; --c: var(--c) }} div {{ background: {value} }}"),
                Part::Bubble,
            )
            .background
        };
        assert_eq!(background("var(--a)"), Some(Color::hex(0x102030)));
        assert_eq!(background("var(--none, var(--b))"), Some(Color::hex(0x102030)));
        assert_eq!(background("var(--c)"), None);
        assert_eq!(background("var(--none)"), None);
        assert_eq!(background("var(--app-theme-message-surface)"), Some(Color::hex(0x1e1e1e)));
        assert_eq!(background("var(--color-background)"), Some(Color::BLACK));
        let half = background("color-mix(in oklab, var(--b) 40%, transparent)").unwrap();
        assert_eq!((half.rounded(), (half.alpha * 100.).round()), (Color::hex(0x102030), 40.));
        assert_eq!(background("linear-gradient(red, blue)"), None);
        assert_eq!(length("calc(1rem - 6px)"), Some(10.));
    }
}
