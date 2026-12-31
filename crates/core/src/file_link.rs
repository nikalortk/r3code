//! Recognises names of local files in Markdown links and inline code, as T3 Code does.

use std::fmt::Write;

use rustc_hash::FxHashMap;

/// A file, and the lines a reply points at.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FileRef {
    pub path: String,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
}

/// Absolute paths elsewhere are more likely web paths.
const ROOTS: [&str; 24] = [
    "Users",
    "home",
    "tmp",
    "var",
    "etc",
    "opt",
    "mnt",
    "Volumes",
    "private",
    "root",
    "usr",
    "bin",
    "sbin",
    "lib",
    "lib64",
    "srv",
    "dev",
    "proc",
    "sys",
    "run",
    "boot",
    "media",
    "workspace",
    "workspaces",
];

const EXTENSIONLESS: [&str; 37] = [
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Dockerfile",
    "Containerfile",
    "Justfile",
    "justfile",
    "Rakefile",
    "Gemfile",
    "Procfile",
    "Brewfile",
    "Caddyfile",
    "Vagrantfile",
    "Jenkinsfile",
    "Podfile",
    "Fastfile",
    "Appfile",
    "Pipfile",
    "Tiltfile",
    "Earthfile",
    "Snakefile",
    "Dangerfile",
    "Guardfile",
    "Capfile",
    "Cartfile",
    "Berksfile",
    "BUILD",
    "WORKSPACE",
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    "CONTRIBUTORS",
    "CHANGELOG",
    "README",
    "CODEOWNERS",
];

/// Names such as `example.com:8080` are a host and a port.
const HOST_ENDINGS: [&str; 24] = [
    "com", "net", "org", "io", "dev", "app", "ai", "co", "edu", "gov", "mil", "info", "biz", "xyz", "me", "tv", "gg",
    "chat", "cloud", "site", "online", "tech", "store", "link",
];

fn number(text: &str) -> Option<(u32, &str)> {
    let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
    Some((text[..end].parse().ok()?, &text[end..]))
}

impl FileRef {
    /// Splits `:12`, `:12:3` or `:12-20` off the end of a path.
    fn with_suffix(text: &str) -> Option<Self> {
        let digits = text.trim_end_matches(|c: char| c.is_ascii_digit());
        if digits.len() == text.len() {
            return None;
        }
        let last = text[digits.len()..].parse().ok()?;
        let position = |path: &str, line, column, end_line: Option<u32>| Self {
            path: path.to_owned(),
            line: Some(line).filter(|line| *line > 0),
            column,
            end_line: end_line.filter(|end| line > 0 && *end > line),
        };
        let separator = digits.chars().next_back().filter(|c| matches!(c, ':' | '-'))?;
        let head = &digits[..digits.len() - 1];
        let path = head.trim_end_matches(|c: char| c.is_ascii_digit());
        if path.len() < head.len() && path.ends_with(':') {
            let line = head[path.len()..].parse().ok()?;
            let path = &path[..path.len() - 1];
            return Some(match separator {
                ':' => position(path, line, Some(last), None),
                _ => position(path, line, None, Some(last)),
            });
        }
        (separator == ':').then(|| position(head, last, None, None))
    }

    /// Reads the position from an anchor such as `#L12`, `#L12C3` or `#L12-L20`.
    fn with_anchor(path: &str, anchor: &str) -> Option<Self> {
        let rest = anchor.strip_prefix("#L").or_else(|| anchor.strip_prefix("#l"))?;
        let (line, rest) = number(rest)?;
        let column_of = |rest: &'_ str| -> Option<(u32, usize)> {
            let (column, after) = number(rest.strip_prefix(['C', 'c'])?)?;
            Some((column, rest.len() - after.len()))
        };
        let (column, rest) = column_of(rest).map_or((None, rest), |(column, used)| (Some(column), &rest[used..]));
        let mut end_line = None;
        if !rest.is_empty() {
            let rest = rest.strip_prefix('-')?;
            let (end, rest) = number(rest.strip_prefix(['L', 'l']).unwrap_or(rest))?;
            let rest = column_of(rest).map_or(rest, |(_, used)| &rest[used..]);
            if !rest.is_empty() {
                return None;
            }
            end_line = Some(end).filter(|end| *end > line);
        }
        Some(Self { path: path.to_owned(), line: Some(line).filter(|line| *line > 0), column, end_line })
    }

    fn split(text: &str, anchor: &str) -> Self {
        Self::with_suffix(text)
            .or_else(|| Self::with_anchor(text, anchor))
            .unwrap_or_else(|| Self { path: text.to_owned(), ..Self::default() })
    }

    /// The file a link's destination names, or `None` for web addresses.
    pub fn in_link(destination: &str) -> Option<Self> {
        let text = destination.trim();
        if text.is_empty() || text.starts_with('#') || text.starts_with("//") {
            return None;
        }
        let file_url = text.get(..5).filter(|scheme| scheme.eq_ignore_ascii_case("file:")).map(|_| {
            let rest = &text[5..];
            rest.strip_prefix("//").map_or(rest, |rest| rest.strip_prefix("localhost").unwrap_or(rest))
        });
        let sandbox = text.get(..8).filter(|scheme| scheme.eq_ignore_ascii_case("sandbox:")).map(|_| &text[8..]);
        let is_local = file_url.is_some() || sandbox.is_some();
        let text = file_url.or(sandbox).unwrap_or(text);
        let (text, anchor) = text.split_at(text.find('#').unwrap_or(text.len()));
        let path = decode(text.split('?').next().unwrap_or(text));
        if path.is_empty() || (!is_local && has_scheme(&path)) {
            return None;
        }
        let file = Self::split(&path, anchor);
        let is_file = !is_elided(&file.path) && (is_local || looks_like_file(&file.path, file.line.is_some()));
        is_file.then_some(file)
    }

    /// The file a piece of inline code names, such as `src/main.rs` or `main.rs:12`.
    pub fn in_code(code: &str) -> Option<Self> {
        if code.contains(|c: char| c.is_whitespace() || matches!(c, '`' | '<' | '>' | '?' | '*'))
            || code.contains("://")
        {
            return None;
        }
        let (text, anchor) = code.split_at(code.find('#').unwrap_or(code.len()));
        let file = Self::split(text, anchor);
        if !anchor.is_empty() && file.line.is_none() {
            return None;
        }
        let path = file.path.as_str();
        if is_elided(path) {
            return None;
        }
        let below_root = path.strip_prefix('/').and_then(|path| path.split_once('/'));
        if let Some(rest) = ["./", "../", "~/"].iter().find_map(|prefix| path.strip_prefix(prefix)) {
            return (!rest.is_empty()).then_some(file);
        }
        if path.starts_with('/') {
            let is_file = below_root.is_some_and(|(root, rest)| ROOTS.contains(&root) && !rest.is_empty());
            return is_file.then_some(file);
        }
        if starts_with_variable(path) {
            return None;
        }
        let (folders, name) = path.rsplit_once('/').map_or((None, path), |(folders, name)| (Some(folders), name));
        let is_name =
            |c: char| c.is_alphanumeric() || matches!(c, '.' | '_' | '$' | '+' | '@' | '(' | ')' | '[' | ']' | '-');
        let has_valid_folders =
            folders.is_none_or(|folders| folders.split('/').all(|part| !part.is_empty() && part.chars().all(is_name)));
        if !has_valid_folders || !name.chars().all(is_name) || ends_in_version(name) || !is_file_name(name) {
            return None;
        }
        // A bare name is only a file with a line, and not when it reads as a host and port.
        let is_file = folders.is_some() || (file.line.is_some() && !name.contains('@') && !is_host(name));
        is_file.then_some(file)
    }

    /// Whether a link's text only repeats its destination, so that a chip can stand for both.
    pub fn is_named_by(&self, label: &str) -> bool {
        let normal = |path: &str| path.strip_prefix("./").unwrap_or(path).trim_end_matches('/').to_owned();
        let label = label.trim();
        let (text, anchor) = label.split_at(label.find('#').unwrap_or(label.len()));
        let named = Self::split(text, anchor);
        let differs = |named: Option<u32>, own: Option<u32>| named.is_some() && named != own;
        if differs(named.line, self.line)
            || differs(named.column, self.column)
            || differs(named.end_line, self.end_line)
        {
            return false;
        }
        let (own, name) = (normal(&self.path), normal(&named.path));
        name.is_empty() || own == name || own.strip_suffix(&name).is_some_and(|rest| rest.ends_with('/'))
    }

    pub fn name(&self) -> &str {
        let path = self.path.trim_end_matches('/');
        path.rsplit('/').next().filter(|name| !name.is_empty()).unwrap_or(&self.path)
    }

    /// "main.rs · src · L12". The folder only tells files of the same name apart.
    pub fn label(&self, folder: Option<&str>) -> String {
        let mut label = self.name().to_owned();
        if let Some(folder) = folder {
            _ = write!(label, " · {folder}");
        }
        if let Some(line) = self.line {
            _ = write!(label, " · L{line}");
            match (self.end_line, self.column) {
                (Some(end), _) => _ = write!(label, "–{end}"),
                (None, Some(column)) => _ = write!(label, ":C{column}"),
                (None, None) => {}
            }
        }
        label
    }
}

/// Folders that tell files of the same name apart, by path.
pub fn folders<'a>(paths: impl Iterator<Item = &'a str>) -> FxHashMap<Box<str>, Box<str>> {
    let mut by_name: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for path in paths {
        let path = path.trim_end_matches('/');
        let same_name = by_name.entry(path.rsplit('/').next().unwrap_or(path)).or_default();
        if !same_name.contains(&path) {
            same_name.push(path);
        }
    }
    let parents = |path: &'a str| -> Vec<&'a str> {
        let mut parts: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
        parts.pop();
        parts
    };
    let mut folders = FxHashMap::default();
    for paths in by_name.into_values().filter(|paths| paths.len() > 1) {
        for path in &paths {
            let own = parents(path);
            if own.is_empty() {
                continue;
            }
            let is_unique = |depth: usize| {
                let end = &own[own.len() - depth..];
                !paths.iter().any(|other| other != path && parents(other).ends_with(end))
            };
            let depth = (1..=own.len()).find(|depth| is_unique(*depth)).unwrap_or(own.len()).max(2).min(own.len());
            folders.insert((*path).into(), own[own.len() - depth..].join("/").into());
        }
    }
    folders
}

fn has_scheme(path: &str) -> bool {
    let Some((scheme, rest)) = path.split_once(':') else {
        return false;
    };
    let is_scheme = scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'));
    // `main.rs:12` is a file and a line.
    is_scheme && !(!rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || matches!(c, ':' | '-')))
}

fn is_elided(path: &str) -> bool {
    path.split('/').any(|part| part == "…" || (part.len() >= 3 && part.chars().all(|c| c == '.')))
}

fn starts_with_variable(path: &str) -> bool {
    path.strip_prefix('$').and_then(|rest| rest.split_once('/')).is_some_and(|(name, _)| {
        name.starts_with(|c: char| c.is_ascii_uppercase() || c == '_')
            && name.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
    })
}

fn is_file_name(name: &str) -> bool {
    let has_extension = name.rsplit_once('.').is_some_and(|(_, extension)| {
        !extension.is_empty() && extension.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
    });
    has_extension || EXTENSIONLESS.contains(&name)
}

/// `claude-3.5-sonnet` and `python3.12` end in a version, not in an extension.
fn ends_in_version(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(before, after)| {
        before.ends_with(|c: char| c.is_ascii_digit()) && after.starts_with(|c: char| c.is_ascii_digit())
    })
}

fn is_host(name: &str) -> bool {
    let ending = name.rsplit('.').next().unwrap_or_default();
    name.split('.').all(|part| !part.is_empty() && part.bytes().all(|byte| byte.is_ascii_digit()))
        || HOST_ENDINGS.iter().any(|known| known.eq_ignore_ascii_case(ending))
}

fn looks_like_file(path: &str, has_line: bool) -> bool {
    if ["./", "../", "~/"].iter().any(|prefix| path.starts_with(prefix)) {
        return true;
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if let Some(absolute) = path.strip_prefix('/') {
        let is_below_root = absolute.split_once('/').is_some_and(|(root, _)| ROOTS.contains(&root));
        return is_below_root || (has_line && !name.is_empty()) || is_file_name(name.trim_end());
    }
    let is_plain =
        !path.contains(|c: char| c.is_whitespace() && c != ' ') && !path.contains(['@', '<', '>', '"', '|', '*']);
    is_plain && (path.contains('/') || is_file_name(name))
}

/// Decodes `%20` and the like. Anything else stays as written.
pub(crate) fn decode(text: &str) -> String {
    if !text.contains('%') {
        return text.to_owned();
    }
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        let code = (bytes[index] == b'%').then(|| text.get(index + 1..index + 3)).flatten();
        match code.and_then(|code| u8::from_str_radix(code, 16).ok()) {
            Some(byte) => {
                decoded.push(byte);
                index += 3;
            }
            None => {
                decoded.push(bytes[index]);
                index += 1;
            }
        }
    }
    String::from_utf8(decoded).unwrap_or_else(|_| text.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn code(text: &str) -> Option<String> {
        FileRef::in_code(text).map(|file| file.label(None))
    }

    #[test]
    fn finds_files_in_inline_code() {
        for (text, label) in [
            ("src/main.rs", "main.rs"),
            ("main.rs:12", "main.rs · L12"),
            ("a/b.ts:12:3", "b.ts · L12:C3"),
            ("a/b.ts:12-20", "b.ts · L12–20"),
            ("a/b.ts#L4-L9", "b.ts · L4–9"),
            ("~/.config/x", "x"),
            ("/etc/hosts", "hosts"),
            ("./run", "run"),
            ("repo/Makefile", "Makefile"),
            ("app/(group)/[id]/+page.svelte", "+page.svelte"),
        ] {
            assert_eq!(code(text).as_deref(), Some(label), "{text}");
        }
        for text in [
            "main.rs",
            "cargo test",
            "docs/",
            "a/b",
            "/api/users",
            "https://a.b/c.html",
            "example.com:80",
            "1.2.3.4:80",
            "$HOME/.zshrc",
            "src/**/*.ts",
            "a/.../b.ts",
            "anthropic/claude-3.5-sonnet",
            "~/",
            "and/or",
            "x:1",
            "a/b.ts#frag",
        ] {
            assert_eq!(code(text), None, "{text}");
        }
    }

    #[test]
    fn finds_files_in_links() {
        for (link, path, line) in [
            ("/home/me/a%20b.md", "/home/me/a b.md", None),
            ("/home/me/a.rs:42", "/home/me/a.rs", Some(42)),
            ("src/a.rs#L7", "src/a.rs", Some(7)),
            ("file:///home/me/a.rs", "/home/me/a.rs", None),
            ("patches/", "patches/", None),
            ("README.md", "README.md", None),
        ] {
            let file = FileRef::in_link(link).unwrap_or_else(|| panic!("{link}"));
            assert_eq!((&*file.path, file.line), (path, line), "{link}");
        }
        for link in ["https://a.b/c.rs", "#top", "//host/x", "mailto:a@b.c", "t3-context://v1/image/x", "/pulls", ""] {
            assert_eq!(FileRef::in_link(link), None, "{link}");
        }
    }

    #[test]
    fn labels_that_repeat_the_file() {
        let file = FileRef::in_link("/home/me/src/a.rs:4").unwrap();
        for label in ["a.rs", "src/a.rs", "a.rs:4", "/home/me/src/a.rs", ""] {
            assert!(file.is_named_by(label), "{label}");
        }
        for label in ["the reducer", "b.rs", "a.rs:5", "rs"] {
            assert!(!file.is_named_by(label), "{label}");
        }
    }

    #[test]
    fn folders_tell_same_names_apart() {
        let folders = folders(["a/x/mod.rs", "a/y/mod.rs", "main.rs", "a/x/mod.rs"].into_iter());
        assert_eq!(folders.len(), 2);
        assert_eq!(folders.get("a/x/mod.rs").map(|folder| &**folder), Some("a/x"));
        let file = FileRef { path: "a/y/mod.rs".into(), line: Some(3), ..FileRef::default() };
        assert_eq!(file.label(folders.get("a/y/mod.rs").map(|folder| &**folder)), "mod.rs · a/y · L3");
    }
}
