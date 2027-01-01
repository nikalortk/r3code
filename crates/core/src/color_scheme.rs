//! SVG files can have other colors on a dark background, which our renderer knows nothing about.

use std::sync::LazyLock;

use regex_lite::{Captures, Regex};

/// Returns what a file looks like on a light and on a dark background, if it makes a difference.
pub fn variants(svg: &[u8]) -> Option<[String; 2]> {
    memchr::memmem::find(svg, b"prefers-color-scheme")?;
    let svg = std::str::from_utf8(svg).ok()?;
    let [light, dark] = [false, true].map(|is_dark| variant(svg, is_dark));
    (light != dark).then_some([light, dark])
}

fn variant(svg: &str, is_dark: bool) -> String {
    static STYLE: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"(?is)(<style\b[^>]*>)(.*?)(</style\s*>)").expect("a valid pattern"));
    static MEDIA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r#"(?is)\smedia\s*=\s*(?:"([^"]*)"|'([^']*)')"#).expect("a valid pattern"));
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?s)/\*.*?\*/").expect("a valid pattern"));
    let style = |parts: &Captures| {
        let media = MEDIA.captures(&parts[1]).and_then(|media| media.get(1).or(media.get(2)));
        if media.is_some_and(|media| applies(media.as_str(), is_dark) == Some(false)) {
            return String::new();
        }
        // Braces in comments would not count.
        let css = COMMENT.replace_all(&parts[2], "");
        format!("{}{}{}", &parts[1], resolve(&css, is_dark), &parts[3])
    };
    STYLE.replace_all(svg, style).into_owned()
}

/// Takes the rules that apply out of their `@media` blocks, and leaves out the others.
fn resolve(css: &str, is_dark: bool) -> String {
    static MEDIA: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)@media\b([^{};]*)\{").expect("a valid pattern"));
    let mut resolved = String::with_capacity(css.len());
    let mut rest = css;
    while let Some(parts) = MEDIA.captures(rest) {
        let start = parts.get(0).expect("the whole match");
        let Some(length) = block_length(&rest[start.end()..]) else { break };
        let (body, end) = (&rest[start.end()..][..length], start.end() + length + 1);
        resolved.push_str(&rest[..start.start()]);
        match applies(&parts[1], is_dark) {
            Some(true) => resolved.push_str(&resolve(body, is_dark)),
            Some(false) => {}
            None => resolved.push_str(&rest[start.start()..end]),
        }
        rest = &rest[end..];
    }
    resolved + rest
}

/// How far it is to the brace that ends a block.
fn block_length(css: &str) -> Option<usize> {
    let mut depth = 1;
    css.bytes().position(|byte| {
        match byte {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => {}
        }
        depth == 0
    })
}

/// Whether a media query fits. Nothing, if it asks for more than the color scheme.
fn applies(query: &str, is_dark: bool) -> Option<bool> {
    let query = query.to_ascii_lowercase();
    let alternatives = query.split(',').map(|alternative| {
        let conditions = alternative.split(" and ").map(|condition| {
            let condition: String = condition.split_whitespace().collect();
            match &*condition {
                "screen" | "all" => Some(true),
                "(prefers-color-scheme:dark)" => Some(is_dark),
                "(prefers-color-scheme:light)" => Some(!is_dark),
                _ => None,
            }
        });
        decide(conditions, false)
    });
    decide(alternatives, true)
}

/// One answer like `decisive` is enough. Otherwise all have to be known.
fn decide(answers: impl Iterator<Item = Option<bool>>, decisive: bool) -> Option<bool> {
    let mut is_known = true;
    for answer in answers {
        if answer == Some(decisive) {
            return answer;
        }
        is_known &= answer.is_some();
    }
    is_known.then_some(!decisive)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn css(css: &str) -> [String; 2] {
        [false, true].map(|is_dark| resolve(css, is_dark))
    }

    #[test]
    fn only_rules_for_the_right_background_stay() {
        let one = "path{fill:#000}@media (prefers-color-scheme: dark) { path{fill:#fff} } g{x:y}";
        assert_eq!(css(one), ["path{fill:#000} g{x:y}", "path{fill:#000} path{fill:#fff}  g{x:y}"]);
        let both = "@MEDIA (prefers-color-scheme:light){a{b:c}}@media screen and (prefers-color-scheme:dark){d{e:f}}";
        assert_eq!(css(both), ["a{b:c}", "d{e:f}"]);
    }

    #[test]
    fn other_queries_stay_as_they_are() {
        for other in [
            "@media print{a{b:c}}",
            "@media (prefers-color-scheme:dark) and (min-width:9px){a{b:c}}",
            "@media (prefers-color-scheme:dark){a{b:c}",
        ] {
            assert_eq!(resolve(other, true), other);
        }
    }

    #[test]
    fn files_without_a_difference_have_no_variants() {
        assert_eq!(variants(b"<svg><style>path{fill:#000}</style></svg>"), None);
        assert_eq!(variants(b"<svg><!-- prefers-color-scheme --></svg>"), None);
    }

    #[test]
    fn whole_style_elements_can_be_for_one_background() {
        let svg =
            br#"<svg><style media="(prefers-color-scheme: dark)">a{b:c}</style><style>/* } */d{e:f}</style></svg>"#;
        let [light, dark] = variants(svg).unwrap();
        assert_eq!(light, "<svg><style>d{e:f}</style></svg>");
        assert!(dark.contains("a{b:c}</style><style>d{e:f}"));
    }
}
