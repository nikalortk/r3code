//! Paths as the user writes them: from the root, from the home folder, or from the folder of the
//! project they are in.

use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

use super::Folder;

/// Project folders get no longer names.
const LONGEST_NAME: usize = 64;

/// Whether the text is the beginning of a path, so that folders can show for it.
pub fn is_path(text: &str) -> bool {
    ["/", "~/", "./", "../"].iter().any(|start| text.starts_with(start))
}

/// Whether the path begins at the folder of the project that the user is in.
pub fn is_relative(path: &str) -> bool {
    matches!(path, "." | "..") || path.starts_with("./") || path.starts_with("../")
}

/// The part that names a folder whose content can be listed, and what the user is looking for there.
pub fn split(path: &str) -> (&str, &str) {
    path.split_at(path.rfind('/').map_or(0, |slash| slash + 1))
}

/// Without slashes at the end.
pub fn trimmed(path: &str) -> &str {
    let path = path.trim();
    match path.trim_end_matches('/') {
        "" if !path.is_empty() => "/",
        trimmed => trimmed,
    }
}

/// With a slash at the end, so that it stands for what is in the folder.
pub fn opened(path: &str) -> String {
    let path = path.trim();
    if path.is_empty() || path.ends_with('/') { path.to_owned() } else { format!("{path}/") }
}

/// The folder that this one is in. The home folder's is not known here.
pub fn parent(folder: &str) -> Option<&str> {
    let folder = trimmed(folder);
    let slash = folder.rfind('/').filter(|_| folder != "/")?;
    Some(&folder[..=slash])
}

/// A folder below another one.
pub fn below(folder: &str, name: &str) -> String {
    if name.is_empty() { folder.to_owned() } else { opened(folder) + name }
}

pub fn last_name(path: &str) -> &str {
    let path = trimmed(path);
    path.rsplit('/').find(|name| !name.is_empty()).unwrap_or(path)
}

pub fn is_same(one: &str, other: &str) -> bool {
    !trimmed(one).is_empty() && trimmed(one) == trimmed(other)
}

/// Where the user begins to look for a folder.
pub fn beginning(setting: &str) -> String {
    let setting = setting.trim();
    if setting.is_empty() {
        return "~/".to_owned();
    }
    // Without a beginning it is a folder in the home folder.
    let is_whole = setting == "~" || is_path(setting) || is_relative(setting);
    opened(&if is_whole { setting.to_owned() } else { format!("~/{setting}") })
}

/// The path for the server, which knows the home folder but not where the user is. `here` is the
/// folder of the project they are in.
pub fn resolve(path: &str, here: Option<&str>) -> Result<String, &'static str> {
    let path = path.trim();
    if path.is_empty() {
        return Err("Enter a project path.");
    }
    let joined = match here {
        _ if !is_relative(path) => path.to_owned(),
        Some(here) => below(here, path),
        None => return Err("Relative paths require an active project."),
    };
    let (root, rest) = if let Some(rest) = joined.strip_prefix("~/") {
        ("~/", rest)
    } else if let Some(rest) = joined.strip_prefix('/') {
        ("/", rest)
    } else {
        return Ok(trimmed(&joined).to_owned());
    };
    let mut names: Vec<&str> = Vec::new();
    for name in rest.split('/').filter(|name| !name.is_empty() && *name != ".") {
        // Only the server knows what is above the home folder.
        let is_above_home = root == "~/" && names.last().is_none_or(|last| *last == "..");
        if name != ".." || is_above_home {
            names.push(name);
        } else {
            names.pop();
        }
    }
    Ok(trimmed(&format!("{root}{}", names.join("/"))).to_owned())
}

/// What the field holds after a change. A whole path that was pasted takes the place of what was
/// there, and loses the quotes or backslashes that other programs copy it with.
pub fn pasted(before: &str, now: &str) -> String {
    let is_typing = match now.strip_prefix(before) {
        Some(new) => new.chars().count() <= 1,
        None => before.starts_with(now),
    };
    if is_typing {
        return now.to_owned();
    }
    let is_whole = |path: &str| path.starts_with('/') || path.starts_with("~/");
    if let Some((start, path)) = quoted(now)
        && before.starts_with(now[..start].trim_end())
        && is_whole(&path)
    {
        return path;
    }
    let new = if before.ends_with('/') { now.strip_prefix(before).unwrap_or(now) } else { now };
    if is_whole(new) { without_escapes(new, r#" '"\()[]{}<>|&;$`!*?#~^=,"#) } else { now.to_owned() }
}

/// The quoted path at the end of a text, and where it begins.
fn quoted(text: &str) -> Option<(usize, String)> {
    let text = text.trim_end();
    let quote = text.chars().next_back().filter(|last| matches!(last, '\'' | '"'))?;
    let inner = &text[..text.len() - 1];
    let start = inner.find(quote)?;
    let path = &inner[start + 1..];
    let path = match quote {
        '\'' => path.replace(r"'\''", "'"),
        _ => without_escapes(path, r#""\$`"#),
    };
    (!path.is_empty()).then_some((start, path))
}

fn without_escapes(path: &str, escaped: &str) -> String {
    let mut plain = String::with_capacity(path.len());
    let mut chars = path.chars().peekable();
    while let Some(char) = chars.next() {
        match chars.next_if(|next| char == '\\' && escaped.contains(*next)) {
            Some(next) => plain.push(next),
            None => plain.push(char),
        }
    }
    plain
}

/// The folder that the server makes for a project with this name.
pub fn folder_name(project: &str) -> String {
    let mut name = String::new();
    for char in plain(project).to_lowercase().chars() {
        if char.is_ascii_alphanumeric() {
            name.push(char);
        } else if !name.is_empty() && !name.ends_with('-') {
            name.push('-');
        }
    }
    name.truncate(LONGEST_NAME);
    let name = name.trim_end_matches('-');
    let is_device = matches!(name, "con" | "prn" | "aux" | "nul")
        || name.len() == 4
            && (name.starts_with("com") || name.starts_with("lpt"))
            && matches!(name.as_bytes()[3], b'1'..=b'9');
    match name {
        "" => "project".to_owned(),
        // Windows has no files with these names.
        name if is_device => format!("{name}-project"),
        name => name.to_owned(),
    }
}

/// The text without accents.
fn plain(text: &str) -> String {
    if text.is_ascii() {
        return text.to_owned();
    }
    let mut plain = String::with_capacity(text.len());
    for char in text.chars() {
        // These letters don't come apart into one of ours and an accent.
        match char {
            'Đ' | 'Ð' => plain.push('D'),
            'đ' | 'ð' => plain.push('d'),
            'ß' => plain.push_str("ss"),
            'ẞ' => plain.push_str("SS"),
            'Ł' | 'Ŀ' => plain.push('L'),
            'ł' | 'ŀ' => plain.push('l'),
            'Ø' => plain.push('O'),
            'ø' => plain.push('o'),
            'Æ' => plain.push_str("AE"),
            'æ' => plain.push_str("ae"),
            'Œ' => plain.push_str("OE"),
            'œ' => plain.push_str("oe"),
            'Þ' => plain.push_str("TH"),
            'þ' => plain.push_str("th"),
            'Ħ' => plain.push('H'),
            'ħ' => plain.push('h'),
            'ı' => plain.push('i'),
            'ĸ' => plain.push('q'),
            'Ŋ' => plain.push('N'),
            'ŋ' | 'ŉ' => plain.push('n'),
            'Ŧ' => plain.push('T'),
            'ŧ' => plain.push('t'),
            _ => plain.push(char),
        }
    }
    plain.nfkd().filter(|char| !('\u{300}'..='\u{36f}').contains(char)).collect()
}

/// For comparing names, whatever their case and accents.
fn folded(name: &str) -> String {
    if name.is_ascii() { name.to_lowercase() } else { plain(&name.to_lowercase()).replace('ς', "σ") }
}

/// How well a name fits what the user typed. Less is better.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Fit {
    Whole,
    Start(usize),
    /// At the start of a word in it.
    Word(usize),
    Inside(usize),
    /// The letters are all there, in this order.
    Scattered(usize),
}

fn fit(name: &str, typed: &str) -> Option<Fit> {
    let longer = name.len().saturating_sub(typed.len()).min(64);
    if name == typed {
        return Some(Fit::Whole);
    }
    if name.starts_with(typed) {
        return Some(Fit::Start(longer));
    }
    let mut places = name.match_indices(typed).map(|(place, _)| place);
    let is_word = |place: &usize| name[..*place].ends_with([' ', '-', '_', '.']);
    if let Some(place) = places.clone().find(is_word) {
        return Some(Fit::Word(place * 2 + longer));
    }
    if let Some(place) = places.next() {
        return Some(Fit::Inside(place * 2 + longer));
    }
    let (mut from, mut first, mut gaps) = (0, None, 0);
    for char in typed.chars() {
        let place = from + name[from..].find(char)?;
        match first {
            None => first = Some(place),
            Some(_) => gaps += place - from,
        }
        from = place + char.len_utf8();
    }
    let first = first.unwrap_or(0);
    Some(Fit::Scattered(first * 2 + gaps * 3 + (from - first).saturating_sub(typed.len()) + longer))
}

/// The folders to show for what was typed after the last slash: their places in the list, the best
/// one first. Hidden ones only show when they are asked for.
pub fn matching(folders: &[Folder], typed: &str) -> Vec<usize> {
    let shown = folders.iter().enumerate();
    let shown = shown.filter(|(_, folder)| typed.starts_with('.') || !folder.name.starts_with('.'));
    if typed.is_empty() {
        return shown.map(|(index, _)| index).collect();
    }
    let typed = folded(typed);
    let mut found: Vec<(Fit, usize)> =
        shown.filter_map(|(index, folder)| Some((fit(&folded(&folder.name), &typed)?, index))).collect();
    found.sort_unstable();
    found.into_iter().map(|(_, index)| index).collect()
}

/// The folder that is called exactly this, however its accents are stored.
pub fn exact<'a>(folders: &'a [Folder], name: &str) -> Option<&'a Folder> {
    if name.is_empty() {
        return None;
    }
    folders.iter().find(|folder| *folder.name == *name).or_else(|| {
        let mut same = folders.iter().filter(|folder| folder.name.nfc().eq(name.nfc()));
        same.next().filter(|_| same.next().is_none())
    })
}

/// What Tab does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Completion {
    /// Goes into the only folder that fits.
    Enter(String),
    /// Writes what all folders that fit begin with.
    Extend(String),
}

/// Completes what was typed after the last slash, as shells do.
pub fn complete<'a>(names: impl Iterator<Item = &'a str>, typed: &str) -> Option<Completion> {
    let start = folded(typed);
    let fitting: Vec<&str> = names.filter(|name| folded(name).starts_with(&start)).collect();
    let (first, others) = fitting.split_first()?;
    if others.is_empty() {
        return Some(Completion::Enter((*first).to_owned()));
    }
    let same = |other: &&str| {
        let pairs = first.char_indices().zip(other.chars());
        let end = pairs.take_while(|((_, one), other)| one.to_lowercase().eq(other.to_lowercase())).last();
        end.map_or(0, |((place, char), _)| place + char.len_utf8())
    };
    let mut end = others.iter().map(same).min().unwrap_or(0);
    // An accent belongs to the letter before it.
    while first[end..].starts_with(is_combining_mark) {
        end -= first[..end].chars().next_back().map_or(0, char::len_utf8);
    }
    let name = &first[..end];
    (folded(name).chars().count() > start.chars().count()).then(|| Completion::Extend(name.to_owned()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folders(names: &[&str]) -> Vec<Folder> {
        names.iter().map(|name| Folder { name: (*name).into(), path: format!("/work/{name}").into() }).collect()
    }

    fn shown<'a>(names: &[&'a str], typed: &str) -> Vec<&'a str> {
        matching(&folders(names), typed).into_iter().map(|index| names[index]).collect()
    }

    #[test]
    fn paths_come_apart() {
        assert_eq!(split("~/code/lan"), ("~/code/", "lan"));
        assert_eq!(split("~/code/"), ("~/code/", ""));
        assert_eq!(split("lan"), ("", "lan"));
        assert_eq!([parent("/a/b/"), parent("/a"), parent("/"), parent("~/")], [Some("/a/"), Some("/"), None, None]);
        assert_eq!([parent("~/a/"), parent("../a")], [Some("~/"), Some("../")]);
        assert_eq!([last_name("/a/b/"), last_name("/"), last_name("~/c")], ["b", "/", "c"]);
        assert!(is_same("/a/b/", "/a/b") && !is_same("/a", "/a/b") && !is_same("", ""));
        assert!(is_path("~/") && is_path("../x") && !is_path("~") && !is_path("code/x"));
    }

    #[test]
    fn the_setting_says_where_to_begin() {
        let all = ["", "  ", "~", "~/code", "Desktop/dev", "/srv/", "./x"].map(beginning);
        assert_eq!(all, ["~/", "~/", "~/", "~/code/", "~/Desktop/dev/", "/srv/", "./x/"]);
    }

    #[test]
    fn dots_are_worked_out() {
        let resolved = |path: &str| resolve(path, Some("/work/aurora"));
        assert_eq!(resolved("/a/./b/../c/").as_deref(), Ok("/a/c"));
        assert_eq!(resolved("//a//b").as_deref(), Ok("/a/b"));
        assert_eq!(resolved("../lantern").as_deref(), Ok("/work/lantern"));
        assert_eq!(resolved("/../..").as_deref(), Ok("/"));
        assert_eq!(resolved("~/a/../../b").as_deref(), Ok("~/../b"));
        assert!(resolve("./x", None).is_err() && resolve(" ", None).is_err());
    }

    #[test]
    fn a_pasted_path_takes_the_place_of_the_one_before() {
        assert_eq!(pasted("~/", "~/a"), "~/a", "this is typing");
        assert_eq!(pasted("~/", "~//srv/x"), "/srv/x");
        assert_eq!(pasted("~/", "~/'/srv/a b'"), "/srv/a b");
        assert_eq!(pasted("~/", r#"~/"/srv/a\"b" "#), r#"/srv/a"b"#);
        assert_eq!(pasted("~/", r"~//srv/a\ b"), "/srv/a b");
        assert_eq!(pasted("~/x", "~/"), "~/");
        assert_eq!(pasted("~/", "~/code/lantern"), "~/code/lantern", "this is a path in the folder");
        assert_eq!(pasted("~/", "'it is'"), "'it is'");
    }

    #[test]
    fn new_projects_get_plain_folder_names() {
        let all = ["Lantern Map", "  Żółw & co. ", "地図", "CON", "com7", "a--b"].map(folder_name);
        assert_eq!(all, ["lantern-map", "zolw-co", "project", "con-project", "com7-project", "a-b"]);
        let long = folder_name(&format!("{} b", "a".repeat(63)));
        assert_eq!(long, "a".repeat(63));
    }

    #[test]
    fn the_best_fit_comes_first() {
        let names = ["old-map", "lamp", "map", "maple", ".maps", "remapped", "Mäp"];
        assert_eq!(shown(&names, ""), ["old-map", "lamp", "map", "maple", "remapped", "Mäp"]);
        assert_eq!(shown(&names, "map"), ["map", "Mäp", "maple", "old-map", "remapped"]);
        assert_eq!(shown(&names, ".m"), [".maps"]);
        assert_eq!(shown(&names, "lp"), ["lamp", "old-map"]);
        assert!(shown(&names, "xyz").is_empty());
        let folders = folders(&["cafe\u{301}", "b"]);
        assert_eq!(exact(&folders, "café").map(|folder| &*folder.path), Some("/work/cafe\u{301}"));
        assert_eq!(exact(&folders, ""), None);
    }

    #[test]
    fn tab_completes_like_a_shell() {
        let complete = |names: &[&str], typed: &str| complete(names.iter().copied(), typed);
        assert_eq!(complete(&["lantern", "map"], "la"), Some(Completion::Enter("lantern".into())));
        assert_eq!(complete(&["lantern-app", "lantern-web"], "l"), Some(Completion::Extend("lantern-".into())));
        assert_eq!(complete(&["lantern", "lamp"], "la"), None, "there is nothing to add");
        assert_eq!(complete(&["map"], "x"), None);
    }
}
