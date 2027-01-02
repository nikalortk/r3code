//! Names a key as web pages know it.

/// A key as a web page sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Key {
    /// What it means, such as "a", "A" or "Enter".
    pub key: String,
    /// Where it is on an American keyboard, such as "KeyA".
    pub code: String,
    /// The number that older pages go by.
    pub number: u32,
}

/// `name` is what the system calls the key, and `text` what it would write. `None` for keys that
/// pages can't know.
pub fn key(name: &str, text: Option<&str>, has_shift: bool) -> Option<Key> {
    let named = |key: &str, code: &str, number| Some(Key { key: key.into(), code: code.into(), number });
    match name {
        "enter" => return named("Enter", "Enter", 13),
        "escape" => return named("Escape", "Escape", 27),
        "backspace" => return named("Backspace", "Backspace", 8),
        "tab" => return named("Tab", "Tab", 9),
        "space" => return named(" ", "Space", 32),
        "up" => return named("ArrowUp", "ArrowUp", 38),
        "down" => return named("ArrowDown", "ArrowDown", 40),
        "left" => return named("ArrowLeft", "ArrowLeft", 37),
        "right" => return named("ArrowRight", "ArrowRight", 39),
        "home" => return named("Home", "Home", 36),
        "end" => return named("End", "End", 35),
        "insert" => return named("Insert", "Insert", 45),
        "delete" => return named("Delete", "Delete", 46),
        "pageup" => return named("PageUp", "PageUp", 33),
        "pagedown" => return named("PageDown", "PageDown", 34),
        _ => {}
    }
    if let Some(number) = name.strip_prefix('f').and_then(|number| number.parse::<u32>().ok()) {
        let name = name.to_uppercase();
        return (1..=24).contains(&number).then(|| Key { key: name.clone(), code: name, number: 111 + number });
    }
    let mut characters = name.chars();
    let (Some(character), None) = (characters.next(), characters.next()) else { return None };
    let (code, number) = place(character);
    let written = text.filter(|text| text.chars().count() == 1 && !text.contains(char::is_control));
    let upper = || if has_shift { name.to_uppercase() } else { name.to_owned() };
    Some(Key { key: written.map_or_else(upper, str::to_owned), code, number })
}

/// The place of a character on an American keyboard. Others have none.
fn place(character: char) -> (String, u32) {
    let upper = character.to_ascii_uppercase();
    match upper {
        'A'..='Z' => return (format!("Key{upper}"), upper.into()),
        '0'..='9' => return (format!("Digit{upper}"), upper.into()),
        _ => {}
    }
    let (code, number) = match character {
        '!' => ("Digit1", 49),
        '@' => ("Digit2", 50),
        '#' => ("Digit3", 51),
        '$' => ("Digit4", 52),
        '%' => ("Digit5", 53),
        '^' => ("Digit6", 54),
        '&' => ("Digit7", 55),
        '*' => ("Digit8", 56),
        '(' => ("Digit9", 57),
        ')' => ("Digit0", 48),
        ';' | ':' => ("Semicolon", 186),
        '=' | '+' => ("Equal", 187),
        ',' | '<' => ("Comma", 188),
        '-' | '_' => ("Minus", 189),
        '.' | '>' => ("Period", 190),
        '/' | '?' => ("Slash", 191),
        '`' | '~' => ("Backquote", 192),
        '[' | '{' => ("BracketLeft", 219),
        '\\' | '|' => ("Backslash", 220),
        ']' | '}' => ("BracketRight", 221),
        '\'' | '"' => ("Quote", 222),
        _ => ("", 0),
    };
    (code.into(), number)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_are_named_as_in_a_browser() {
        let named = |name, text, has_shift| {
            key(name, text, has_shift).map(|Key { key, code, number }| (key, code, number)).unwrap()
        };
        let is = |key: &str, code: &str, number| (key.to_owned(), code.to_owned(), number);
        assert_eq!(named("a", Some("a"), false), is("a", "KeyA", 65));
        assert_eq!(named("a", Some("A"), true), is("A", "KeyA", 65));
        assert_eq!(named("a", None, false), is("a", "KeyA", 65), "with Ctrl it writes nothing");
        assert_eq!(named("1", Some("!"), true), is("!", "Digit1", 49));
        assert_eq!(named("space", Some(" "), false), is(" ", "Space", 32));
        assert_eq!(named("enter", Some("\n"), false), is("Enter", "Enter", 13));
        assert_eq!(named("f5", None, false), is("F5", "F5", 116));
        assert_eq!(named("f", Some("f"), false), is("f", "KeyF", 70));
        assert_eq!(named("ü", Some("ü"), false), is("ü", "", 0));
        assert_eq!(key("printscreen", None, false), None);
    }
}
