//! What a sent prompt leaves on the clipboard: its words, or a link that opens T3 Code with them.

use std::{
    fmt::Write,
    ops::Range,
    sync::{Arc, LazyLock},
};

use pulldown_cmark::{CodeBlockKind, Event, Parser, Tag};
use regex_lite::Regex;

/// T3 Code's hosted app. It hands the prompt on to the app on the computer that opens the link.
const NEW_THREAD: &str = "https://app.t3.codes/new?prompt=";
/// T3 Code opens no longer prompts from links, counted like JavaScript does.
const LONGEST: usize = 8_000;

/// The text with the names of the things it refers to, such as attached files, in place of the
/// references. Nothing outside of the thread could follow those.
pub fn plain_text(text: &Arc<str>) -> Arc<str> {
    static REFERENCE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"!?\[([^\[\]\n]*)\]\(t3-context://v1/([a-z][a-z0-9-]*)/[A-Za-z0-9_-]+\)").expect("it is valid")
    });
    if !text.contains("](t3-context:") {
        return text.clone();
    }
    let fences = fences(text);
    let mut plain = String::with_capacity(text.len());
    let mut end = 0;
    for reference in REFERENCE.captures_iter(text) {
        let (Some(whole), Some(label), Some(kind)) = (reference.get(0), reference.get(1), reference.get(2)) else {
            continue;
        };
        if fences.iter().any(|fence| whole.start() < fence.end && fence.start < whole.end()) {
            continue;
        }
        plain.push_str(&text[end..whole.start()]);
        let label = label.as_str().replace('\\', " ");
        let length = plain.len();
        for word in label.split_whitespace() {
            if plain.len() > length {
                plain.push(' ');
            }
            plain.push_str(word);
        }
        if plain.len() == length {
            plain.push_str(kind.as_str());
        }
        end = whole.end();
    }
    plain.push_str(&text[end..]);
    plain.into()
}

/// Blocks of code between fences. One that was never closed doesn't count, as in T3 Code.
fn fences(text: &str) -> Vec<Range<usize>> {
    if !text.contains("```") && !text.contains("~~~") {
        return Vec::new();
    }
    let is_closed = |range: &Range<usize>| {
        let Some((_, last)) = text[range.clone()].trim_end().rsplit_once('\n') else { return false };
        let last = last.trim_start_matches([' ', '\t', '>']);
        last.len() >= 3 && (last.bytes().all(|byte| byte == b'`') || last.bytes().all(|byte| byte == b'~'))
    };
    Parser::new(text)
        .into_offset_iter()
        .filter(|(event, _)| matches!(event, Event::Start(Tag::CodeBlock(CodeBlockKind::Fenced(_)))))
        .map(|(_, range)| range)
        .filter(is_closed)
        .collect()
}

/// Whether T3 Code would open a link to this prompt.
pub fn is_linkable(text: &str) -> bool {
    let text = trimmed(text);
    text.encode_utf16().take(LONGEST + 1).count() <= LONGEST
        && text.chars().any(|character| !character.is_whitespace() && !is_hidden(character))
}

/// A link that opens T3 Code with this prompt, ready to send.
pub fn prompt_link(text: &str) -> String {
    let text = trimmed(text);
    let mut link = String::with_capacity(NEW_THREAD.len() + text.len() * 3 / 2);
    link.push_str(NEW_THREAD);
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => link.push(byte.into()),
            b' ' => link.push('+'),
            _ => _ = write!(link, "%{byte:02X}"),
        }
    }
    link
}

/// Without space around it. Before further lines, the first one keeps its indentation, which
/// belongs to the code or the list that they are.
fn trimmed(text: &str) -> &str {
    let text = text.trim_end();
    let body = text.trim_start();
    let space = &text[..text.len() - body.len()];
    let indented = &text[space.rfind('\n').map_or(0, |end| end + 1)..];
    if indented.contains('\n') && !is_command(body) { indented } else { body }
}

/// Such as "/compact", which agents only follow at the very start.
fn is_command(text: &str) -> bool {
    let word = text.split(char::is_whitespace).next().unwrap_or_default();
    word.strip_prefix('/').is_some_and(|name| !name.is_empty() && !name.contains('/'))
}

/// Characters that nobody sees, but a model reads. T3 Code takes them out of links.
fn is_hidden(character: char) -> bool {
    matches!(character,
        '\0'..='\u{8}' | '\u{B}' | '\u{C}' | '\u{E}'..='\u{1F}' | '\u{7F}'..='\u{9F}' | '\u{AD}' | '\u{34F}'
        | '\u{61C}' | '\u{115F}' | '\u{1160}' | '\u{17B4}' | '\u{17B5}' | '\u{180B}'..='\u{180F}'
        | '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{206F}' | '\u{3164}'
        | '\u{FE00}'..='\u{FE0D}' | '\u{FEFF}' | '\u{FFA0}' | '\u{FFF0}'..='\u{FFFB}' | '\u{1BCA0}'..='\u{1BCA3}'
        | '\u{1D173}'..='\u{1D17A}' | '\u{E0000}'..='\u{E0FFF}')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(text: &str) -> String {
        plain_text(&text.into()).to_string()
    }

    #[test]
    fn references_become_names() {
        assert_eq!(plain("No references, [a link](https://a.b)"), "No references, [a link](https://a.b)");
        assert_eq!(plain("![image.png](t3-context://v1/image/image_1) Make it work."), "image.png Make it work.");
        assert_eq!(
            plain("[a  b.pdf](t3-context://v1/file/x), [](t3-context://v1/review-comment/y)"),
            "a b.pdf, review-comment"
        );
    }

    #[test]
    fn references_in_code_stay() {
        let reference = "[a](t3-context://v1/file/x)";
        let fenced = format!("{reference}\n```md\n{reference}\n```\n{reference}");
        assert_eq!(plain(&fenced), format!("a\n```md\n{reference}\n```\na"));
        assert_eq!(plain(&format!("```\n{reference}")), "```\na");
    }

    #[test]
    fn links_are_written_as_in_a_browser() {
        // What `URLSearchParams` makes of the same text.
        assert_eq!(
            prompt_link(" Fix a+b & c/d: ~50% *now*, \"é\" 🎉\n- x_y.z\n"),
            "https://app.t3.codes/new?prompt=+Fix+a%2Bb+%26+c%2Fd%3A+%7E50%25+*now*%2C+%22%C3%A9%22+%F0%9F%8E%89%0A-+x_y.z"
        );
    }

    #[test]
    fn only_space_that_means_something_stays() {
        assert_eq!(trimmed("  one line \n"), "one line");
        assert_eq!(trimmed("\n  \n    if ready:\n        go()\n"), "    if ready:\n        go()");
        assert_eq!(trimmed("  /review this\nand that"), "/review this\nand that");
        assert_eq!(trimmed("  /srv/app is\nbroken"), "  /srv/app is\nbroken");
        assert_eq!(trimmed(" \n "), "");
    }

    #[test]
    fn not_every_prompt_has_a_link() {
        assert!(is_linkable("Hello"));
        assert!(!is_linkable(" \n"));
        assert!(!is_linkable("\u{200B}\u{E0041}"));
        assert!(is_linkable(&format!("{}\n", "a".repeat(LONGEST))));
        assert!(!is_linkable(&"a".repeat(LONGEST + 1)));
        assert!(!is_linkable(&"🎉".repeat(LONGEST / 2 + 1)));
    }
}
