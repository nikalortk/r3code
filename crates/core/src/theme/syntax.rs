//! The colours of code.

use serde_json::{Map, Value};

use super::{Appearance, color::Color};

/// What the lexers tell apart, by their numbers.
#[rustfmt::skip]
const KINDS: [&str; 71] = [
    "none", "attribute", "attribute.jsx", "boolean", "comment", "comment.doc", "constant", "constant.builtin",
    "constructor", "diff.minus", "diff.plus", "embedded", "emphasis", "emphasis.strong", "function",
    "function.definition", "function.method", "keyword", "keyword.control", "keyword.declaration", "keyword.import",
    "keyword.operator", "label", "namespace", "number", "operator", "predictive", "preproc", "primary", "property",
    "property.json_key", "punctuation", "punctuation.bracket", "punctuation.bracket.html", "punctuation.bracket.jsx",
    "punctuation.delimiter", "punctuation.delimiter.html", "punctuation.delimiter.jsx", "punctuation.list_marker",
    "punctuation.markup", "punctuation.special", "selector", "selector.class", "selector.id", "string",
    "string.escape", "string.regex", "string.special", "string.special.symbol", "tag", "tag.doctype", "tag.jsx",
    "text.jsx", "text.literal", "title", "type", "type.builtin", "type.class", "variable", "variable.parameter",
    "variable.special", "enum", "hint", "keyword.jsdoc", "link_text", "link_uri", "selector.pseudo",
    "tag.component.jsx", "type.jsdoc", "variable.jsdoc", "variant",
];

/// The colours of Pierre's dark theme, and of its light theme as T3 Code darkens them to be readable.
const PIERRE: [(&str, u32, u32); 25] = [
    ("foreground", 0xfafafa, 0x0a0a0a),
    ("attribute selector.class", 0x60d199, 0x0e6944),
    ("boolean number", 0x68cdf2, 0x0b5267),
    ("comment hint", 0x737373, 0x5c5c5c),
    ("constant string.special.symbol variant", 0xffd452, 0x735b02),
    ("constructor type enum tag.component.jsx", 0xd568ea, 0x912ba7),
    ("diff.minus", 0xff2e3f, 0xb3242c),
    ("diff.plus", 0x07c480, 0x0e6944),
    ("function selector.id", 0x9d6afb, 0x693acf),
    ("keyword preproc punctuation.special link_uri", 0xff678d, 0xb12251),
    ("keyword.operator operator selector.pseudo", 0x08c0ef, 0x006781),
    ("label namespace variable.special", 0xffab16, 0x7e540e),
    ("predictive", 0x636363, 0x5c5c5c),
    ("primary link_text", 0x009fff, 0x00609f),
    ("property variable", 0xffa359, 0x8f4e17),
    ("punctuation", 0x636363, 0x4b4b4b),
    ("selector tag", 0xff855e, 0xa43d23),
    ("string text.literal", 0x5ecc71, 0x106a2b),
    ("string.escape string.special", 0x61d5c0, 0x0b685b),
    ("string.regex", 0x64d1db, 0x0d6971),
    ("title", 0xff855e, 0xa43d23),
    ("variable.parameter", 0xa3a3a3, 0x4b4b4b),
    ("embedded", 0xfafafa, 0x0a0a0a),
    ("text.jsx", 0xfafafa, 0x0a0a0a),
    ("emphasis", 0xfafafa, 0x0a0a0a),
];

/// A colour for every kind of token.
#[derive(Clone, Debug, PartialEq)]
pub struct Syntax {
    /// Of code without a colour of its own.
    pub plain: Color,
    pub kinds: [Color; KINDS.len()],
}

impl Syntax {
    pub fn standard(appearance: Appearance) -> Self {
        let color_of = |name: &str| {
            let (_, dark, light) = PIERRE.iter().find(|(names, ..)| names.split(' ').any(|known| known == name))?;
            Some(Color::hex(if appearance == Appearance::Dark { *dark } else { *light }))
        };
        Self::new(color_of("foreground").expect("it is the first"), color_of)
    }

    /// Reads the colours that a theme brings for one appearance.
    pub fn read(colors: &Map<String, Value>, appearance: Appearance) -> Option<Self> {
        let color_of = |name: &str| {
            let color = colors.get(name)?.get("color")?.as_str()?;
            Some(color).filter(|color| matches!(color.len(), 7 | 9) && color.starts_with('#')).and_then(Color::parse)
        };
        colors
            .keys()
            .any(|name| color_of(name).is_some())
            .then(|| Self::new(color_of("foreground").unwrap_or_else(|| Self::standard(appearance).plain), color_of))
    }

    fn new(plain: Color, color_of: impl Fn(&str) -> Option<Color>) -> Self {
        let kinds = KINDS.map(|kind| {
            // A kind without a colour takes that of the wider one it belongs to.
            let mut name = kind;
            loop {
                match (color_of(name), name.rsplit_once('.')) {
                    (Some(color), _) => return color,
                    (None, Some((wider, _))) => name = wider,
                    (None, None) => return plain,
                }
            }
        });
        Self { plain, kinds }
    }

    pub fn color(&self, kind: u8) -> Color {
        self.kinds.get(usize::from(kind)).copied().unwrap_or(self.plain)
    }
}

/// The number of a kind of token.
#[cfg(test)]
pub fn kind(name: &str) -> u8 {
    KINDS.iter().position(|kind| *kind == name).unwrap_or_else(|| panic!("{name} is a kind")) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds_without_a_color_take_a_wider_one() {
        let dark = Syntax::standard(Appearance::Dark);
        let color = |name| dark.color(kind(name));
        assert_eq!(color("function.method"), Color::hex(0x9d6afb));
        assert_eq!(color("keyword.operator"), Color::hex(0x08c0ef));
        assert_eq!(color("punctuation.bracket.jsx"), Color::hex(0x636363));
        assert_eq!(color("none"), dark.plain);
        assert_eq!(Syntax::standard(Appearance::Light).color(kind("string")), Color::hex(0x106a2b));
    }

    #[test]
    fn themes_bring_their_own_colors() {
        let read = |json: &str| Syntax::read(&serde_json::from_str(json).unwrap(), Appearance::Dark);
        let syntax = read(
            r##"{"foreground": {"color": "#c0caf5"}, "keyword": {"color": "#bb9af7", "font_style": "italic"},
            "keyword.operator": {"font_weight": 700}, "string": {"color": "red"}}"##,
        )
        .unwrap();
        assert_eq!(syntax.color(kind("keyword.operator")), Color::hex(0xbb9af7));
        assert_eq!(syntax.color(kind("string")), Color::hex(0xc0caf5));
        assert_eq!(syntax.color(200), syntax.plain);
        assert_eq!(read(r#"{"keyword": {"font_weight": 700}}"#), None);
    }
}
