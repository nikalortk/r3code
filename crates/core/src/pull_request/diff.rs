//! The changes of a pull request, read from the patch that the host sends.

use std::{ops::Range, sync::Arc};

use serde::{Deserialize, Serialize};

use super::{Reference, model::Side};
use crate::highlight::{Colored, Highlight, Token};

/// Where a line is in each version of the file. What was added is not in the old one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Line {
    pub old: Option<u32>,
    pub new: Option<u32>,
}

/// The line that a conversation is about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Place {
    pub side: Side,
    pub line: u32,
}

impl Line {
    fn is_at(self, place: Place) -> bool {
        let line = if place.side == Side::Left { self.old } else { self.new };
        line == Some(place.line)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RowKind {
    /// Lines that the host left out because they did not change. The number says how many, if that
    /// is known.
    Gap(u32),
    Context,
    Added,
    Deleted,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub kind: RowKind,
    pub line: Line,
    /// Its part of the file's text.
    pub text: Range<usize>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Changed,
    Added,
    Deleted,
    Renamed,
}

/// The changes of one file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct File {
    pub path: Arc<str>,
    /// What it was called before, if that changed.
    pub old_path: Option<Arc<str>>,
    pub status: Status,
    pub is_binary: bool,
    /// Whether the host did not send the changes, because there are too many.
    pub is_withheld: bool,
    pub additions: u64,
    pub deletions: u64,
    /// The text of all rows.
    text: String,
    pub rows: Vec<Row>,
}

/// What stands next to each other when the two versions of a file do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shown {
    /// A row over the whole width.
    Whole(usize),
    /// A row of the old version and one of the new.
    Halves(Option<usize>, Option<usize>),
}

impl Shown {
    /// The rows in it. What did not change is in both versions, but only once in here.
    pub fn rows(self) -> impl Iterator<Item = usize> {
        let (first, second) = match self {
            Self::Whole(row) => (Some(row), None),
            Self::Halves(old, new) => (old, new.filter(|_| new != old)),
        };
        first.into_iter().chain(second)
    }
}

/// The longest run of changes in which lines are compared with each other. It takes time and room
/// that grow with the square of it.
const MOST_COMPARED: usize = 1000;

/// The colours of a file: for each row, the kinds of its parts.
pub type Colors = Vec<Box<[Token]>>;

impl File {
    pub fn text(&self, row: &Row) -> &str {
        &self.text[row.text.clone()]
    }

    /// The row that a conversation is about, if the changes show it.
    pub fn row_at(&self, place: Place) -> Option<usize> {
        self.rows.iter().position(|row| row.line.is_at(place))
    }

    /// How the rows stand on the page. A file that is new or gone has nothing to stand next to.
    pub fn shown(&self, is_split: bool) -> Vec<Shown> {
        if !is_split || matches!(self.status, Status::Added | Status::Deleted) {
            return (0..self.rows.len()).map(Shown::Whole).collect();
        }
        let mut shown = Vec::with_capacity(self.rows.len());
        let mut at = 0;
        while at < self.rows.len() {
            let (old, new) = self.run(at);
            if old.is_empty() && new.is_empty() {
                let is_gap = matches!(self.rows[at].kind, RowKind::Gap(_));
                shown.push(if is_gap { Shown::Whole(at) } else { Shown::Halves(Some(at), Some(at)) });
                at += 1;
                continue;
            }
            at = new.end;
            let (mut old, mut new) = (old, new);
            loop {
                match (old.next(), new.next()) {
                    (None, None) => break,
                    (old, new) => shown.push(Shown::Halves(old, new)),
                }
            }
        }
        shown
    }

    /// The lines that are gone from here on, and those that took their place.
    fn run(&self, from: usize) -> (Range<usize>, Range<usize>) {
        let count = |from: usize, kind| self.rows[from..].iter().take_while(|row| row.kind == kind).count();
        let middle = from + count(from, RowKind::Deleted);
        (from..middle, middle..middle + count(middle, RowKind::Added))
    }

    /// The same changes without those that only moved spaces around, and for each row the one it
    /// was before.
    pub fn without_spaces(&self) -> (Self, Vec<usize>) {
        let bare = |row: usize| self.text(&self.rows[row]).split_whitespace().collect::<String>();
        let mut file = Self { rows: Vec::with_capacity(self.rows.len()), ..self.clone() };
        let mut from = Vec::with_capacity(self.rows.len());
        let mut at = 0;
        while at < self.rows.len() {
            let (old, new) = self.run(at);
            if old.is_empty() && new.is_empty() {
                from.push(at);
                file.rows.push(self.rows[at].clone());
                at += 1;
                continue;
            }
            at = new.end;
            let (left, right): (Vec<_>, Vec<_>) = (old.clone().map(bare).collect(), new.clone().map(bare).collect());
            let (mut old, mut new) = (old, new);
            for (left, right) in same(&left, &right) {
                let (left, right) = (old.end - left, new.end - right);
                for row in old.by_ref().take_while(|&row| row < left).chain(new.by_ref().take_while(|&row| row < right))
                {
                    from.push(row);
                    file.rows.push(self.rows[row].clone());
                }
                let line = Line { old: self.rows[left].line.old, new: self.rows[right].line.new };
                from.push(right);
                file.rows.push(Row { kind: RowKind::Context, line, text: self.rows[right].text.clone() });
            }
            for row in old.chain(new) {
                from.push(row);
                file.rows.push(self.rows[row].clone());
            }
        }
        let count = |kind| file.rows.iter().filter(|row| row.kind == kind).count() as u64;
        // What the host left out has no lines to count.
        if !self.rows.is_empty() {
            (file.additions, file.deletions) = (count(RowKind::Added), count(RowKind::Deleted));
        }
        (file, from)
    }

    /// How many digits the longest line number has.
    pub fn digits(&self) -> usize {
        let highest = self.rows.iter().filter_map(|row| row.line.old.max(row.line.new)).max();
        highest.unwrap_or(1).ilog10() as usize + 1
    }

    /// Takes longer than a frame for most files.
    pub(crate) fn colors(&self) -> Colors {
        let mut colors: Colors = vec![Box::default(); self.rows.len()];
        let language = language(&self.path);
        // Each version of the file is code that makes sense by itself.
        self.color(language, |kind| matches!(kind, RowKind::Context | RowKind::Added), &mut colors);
        if self.rows.iter().any(|row| row.kind == RowKind::Deleted) {
            self.color(language, |kind| kind == RowKind::Deleted, &mut colors);
        }
        colors
    }

    /// Colours the rows that `shows` picks, as part of the version they are in.
    fn color(&self, language: &str, shows: impl Fn(RowKind) -> bool, colors: &mut Colors) {
        let is_old = shows(RowKind::Deleted);
        let (mut code, mut places) = (String::new(), Vec::new());
        for (index, row) in self.rows.iter().enumerate() {
            let is_there = match row.kind {
                RowKind::Context => true,
                RowKind::Added => !is_old,
                RowKind::Deleted => is_old,
                RowKind::Gap(_) => false,
            };
            if is_there {
                let start = code.len();
                code.push_str(self.text(row));
                places.push((index, start..code.len()));
                code.push('\n');
            }
        }
        let highlight = Highlight::default();
        let colored = highlight.compute(language, &code);
        for (index, tokens) in split(colored, &places) {
            if shows(self.rows[index].kind) {
                colors[index] = tokens;
            }
        }
    }
}

/// The lines that are in both versions, in their order. Each is given by how many lines are left
/// from there on.
fn same(old: &[String], new: &[String]) -> Vec<(usize, usize)> {
    if old.is_empty() || new.is_empty() || old.len().max(new.len()) > MOST_COMPARED {
        return Vec::new();
    }
    // How many lines are in both from each place on.
    let width = new.len() + 1;
    let mut common = vec![0u16; (old.len() + 1) * width];
    for (left, line) in old.iter().enumerate().rev() {
        for (right, other) in new.iter().enumerate().rev() {
            let at = left * width + right;
            common[at] =
                if line == other { common[at + width + 1] + 1 } else { common[at + width].max(common[at + 1]) };
        }
    }
    let (mut left, mut right) = (0, 0);
    let mut same = Vec::new();
    while left < old.len() && right < new.len() {
        let at = left * width + right;
        if old[left] == new[right] {
            same.push((old.len() - left, new.len() - right));
            (left, right) = (left + 1, right + 1);
        } else if common[at + width] >= common[at + 1] {
            left += 1;
        } else {
            right += 1;
        }
    }
    same
}

/// Cuts the colours of a text into those of its lines.
fn split<'a>(
    colored: &'a Colored,
    lines: &'a [(usize, Range<usize>)],
) -> impl Iterator<Item = (usize, Box<[Token]>)> + 'a {
    let mut next = 0;
    lines.iter().map(move |(index, line)| {
        while colored.tokens.get(next).is_some_and(|token| token.end <= line.start) {
            next += 1;
        }
        let mut tokens = Vec::new();
        for token in &colored.tokens[next.min(colored.tokens.len())..] {
            tokens.push(Token { end: token.end.min(line.end) - line.start, kind: token.kind });
            if token.end >= line.end {
                break;
            }
        }
        (*index, tokens.into())
    })
}

/// What the lexers call the language of a file.
pub fn language(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    match name {
        "Dockerfile" | "Containerfile" => "dockerfile",
        "Makefile" | "makefile" | "GNUmakefile" => "make",
        "Justfile" | "justfile" => "just",
        "CMakeLists.txt" => "cmake",
        "CODEOWNERS" => "codeowners",
        "Cargo.lock" => "toml",
        _ => match name.rsplit_once('.') {
            Some((_, "gitignore" | "gitattributes" | "editorconfig" | "npmrc")) => "ini",
            Some((_, extension)) => extension,
            None => "",
        },
    }
}

/// A part of the changes. Large pull requests come in several.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Page {
    pub files: Vec<Arc<File>>,
    /// Whether the host left something out.
    pub is_truncated: bool,
    pub(crate) next: Option<String>,
}

/// What to ask the server for.
#[derive(Debug, Serialize)]
pub(crate) struct Request<'a> {
    #[serde(flatten)]
    pub reference: &'a Reference,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cursor: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub commit: Option<&'a str>,
    /// Asks for a file that was withheld.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<&'a str>,
}

impl Page {
    /// Reads the server's answer.
    pub(crate) fn parse(raw: &[u8]) -> serde_json::Result<Self> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Answer {
            patch: String,
            #[serde(default)]
            truncated: bool,
            #[serde(default)]
            next_cursor: Option<String>,
            #[serde(default)]
            omitted_file_stats: Vec<Omitted>,
        }
        #[derive(Deserialize)]
        struct Omitted {
            path: Arc<str>,
            additions: f64,
            deletions: f64,
        }
        let answer: Answer = serde_json::from_slice(raw)?;
        let mut files = files(&answer.patch);
        for omitted in answer.omitted_file_stats {
            let index = files.iter().position(|file| file.path == omitted.path).unwrap_or_else(|| {
                files.push(File { path: omitted.path.clone(), ..File::default() });
                files.len() - 1
            });
            let file = &mut files[index];
            file.is_withheld = file.rows.is_empty() && !file.is_binary;
            (file.additions, file.deletions) = (omitted.additions as u64, omitted.deletions as u64);
        }
        let files = files.into_iter().map(Arc::new).collect();
        Ok(Self { files, is_truncated: answer.truncated, next: answer.next_cursor })
    }
}

/// Reads a patch as `git diff` writes it.
pub fn files(patch: &str) -> Vec<File> {
    let mut files = Vec::new();
    let mut file: Option<File> = None;
    // How many lines of the current hunk are still to come, and where they are.
    let (mut old_left, mut new_left) = (0u32, 0u32);
    let (mut old, mut new) = (1u32, 1u32);
    for line in patch.split_inclusive('\n') {
        let line = line.strip_suffix('\n').unwrap_or(line);
        let line = line.strip_suffix('\r').unwrap_or(line);
        if old_left + new_left > 0
            && let Some(file) = &mut file
        {
            let (kind, text) = match line.as_bytes().first() {
                Some(b'+') => (RowKind::Added, &line[1..]),
                Some(b'-') => (RowKind::Deleted, &line[1..]),
                Some(b'\\') => continue,
                Some(b' ') => (RowKind::Context, &line[1..]),
                _ => (RowKind::Context, line),
            };
            let position =
                Line { old: (kind != RowKind::Added).then_some(old), new: (kind != RowKind::Deleted).then_some(new) };
            if position.old.is_some() {
                old += 1;
                old_left = old_left.saturating_sub(1);
            }
            if position.new.is_some() {
                new += 1;
                new_left = new_left.saturating_sub(1);
            }
            file.additions += u64::from(kind == RowKind::Added);
            file.deletions += u64::from(kind == RowKind::Deleted);
            file.push(kind, position, text);
            continue;
        }
        if let Some(names) = line.strip_prefix("diff --git ") {
            files.extend(file.take());
            (old, new) = (1, 1);
            file = Some(File { path: path_of(names), ..File::default() });
            continue;
        }
        let Some(file) = &mut file else { continue };
        if let Some((old_range, new_range)) = hunk(line) {
            let hidden = new_range.0.saturating_sub(new);
            if hidden > 0 {
                file.push(RowKind::Gap(hidden), Line::default(), "");
            }
            (old, old_left) = old_range;
            (new, new_left) = new_range;
        } else {
            file.header(line);
        }
    }
    files.extend(file);
    files
}

impl File {
    fn push(&mut self, kind: RowKind, line: Line, text: &str) {
        let start = self.text.len();
        self.text.push_str(text);
        self.rows.push(Row { kind, line, text: start..self.text.len() });
    }

    /// Reads one of the lines between two files that say what happened to the next one.
    fn header(&mut self, line: &str) {
        if line.starts_with("new file") {
            self.status = Status::Added;
        } else if line.starts_with("deleted file") {
            self.status = Status::Deleted;
        } else if let Some(path) = line.strip_prefix("rename from ") {
            self.status = Status::Renamed;
            self.old_path = Some(unquoted(path).into());
        } else if let Some(path) = line.strip_prefix("rename to ") {
            self.path = unquoted(path).into();
        } else if line.starts_with("Binary files ") || line == "GIT binary patch" {
            self.is_binary = true;
        } else if let Some(path) = line.strip_prefix("+++ ").or_else(|| line.strip_prefix("--- ")) {
            let path = unquoted(path.trim_end_matches('\t'));
            // The name of a file that is not there.
            if let Some((_, path)) = path.split_once('/').filter(|(side, _)| matches!(*side, "a" | "b")) {
                self.path = path.into();
            }
        }
    }
}

/// The name in `a/name b/name`, which both sides share unless other lines say so.
fn path_of(names: &str) -> Arc<str> {
    if let Some(rest) = names.strip_prefix('"') {
        let end = rest.find("\" ").map_or(names.len(), |end| end + 2);
        let first = unquoted(&names[..end]);
        return first.strip_prefix("a/").unwrap_or(&first).into();
    }
    // Half of it, without the space between the two.
    let first = names.get(..names.len() / 2).unwrap_or(names);
    first.strip_prefix("a/").unwrap_or(first).into()
}

/// Git quotes names with unusual letters, and writes those as numbers.
fn unquoted(name: &str) -> String {
    let Some(quoted) = name.strip_prefix('"').and_then(|name| name.strip_suffix('"')) else { return name.to_owned() };
    let (mut bytes, mut rest) = (Vec::new(), quoted.as_bytes());
    while let [byte, after @ ..] = rest {
        rest = after;
        if *byte != b'\\' {
            bytes.push(*byte);
            continue;
        }
        match rest {
            [a @ b'0'..=b'3', b @ b'0'..=b'7', c @ b'0'..=b'7', after @ ..] => {
                bytes.push((a - b'0') * 64 + (b - b'0') * 8 + (c - b'0'));
                rest = after;
            }
            [escaped, after @ ..] => {
                bytes.push(match escaped {
                    b't' => b'\t',
                    b'n' => b'\n',
                    b'r' => b'\r',
                    other => *other,
                });
                rest = after;
            }
            [] => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Where the lines of `@@ -1,4 +1,5 @@` start, and how many there are.
fn hunk(line: &str) -> Option<((u32, u32), (u32, u32))> {
    let (ranges, _) = line.strip_prefix("@@ -")?.split_once(" @@")?;
    let (old, new) = ranges.split_once(" +")?;
    let range = |text: &str| -> Option<(u32, u32)> {
        let (start, count) = text.split_once(',').unwrap_or((text, "1"));
        let (start, count) = (start.parse().ok()?, count.parse().ok()?);
        // A side without lines names the line before it.
        Some((if count == 0 { start + 1 } else { start }, count))
    };
    Some((range(old)?, range(new)?))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const PATCH: &str = "diff --git a/src/door.rs b/src/door.rs
index 111..222 100644
--- a/src/door.rs
+++ b/src/door.rs
@@ -3,4 +3,5 @@ impl Door {
     fn open(&self) {
-        todo!()
+        // It squeaks.
+        self.hinge.turn();
     }
 
@@ -20 +21 @@
-old
\\ No newline at end of file
+new
\\ No newline at end of file
diff --git a/a b.txt b/a b.txt
new file mode 100644
--- /dev/null
+++ b/a b.txt
@@ -0,0 +1 @@
+--- not a header
diff --git a/from.rs b/to.rs
similarity index 100%
rename from from.rs
rename to to.rs
diff --git a/logo.png b/logo.png
deleted file mode 100644
Binary files a/logo.png and /dev/null differ
";

    #[test]
    fn a_patch_says_what_happened_to_each_file() {
        let files = files(PATCH);
        let all: Vec<_> = files.iter().map(|file| (&*file.path, file.status, file.additions, file.deletions)).collect();
        assert_eq!(
            all,
            [
                ("src/door.rs", Status::Changed, 3, 2),
                ("a b.txt", Status::Added, 1, 0),
                ("to.rs", Status::Renamed, 0, 0),
                ("logo.png", Status::Deleted, 0, 0),
            ]
        );
        assert_eq!(files[2].old_path.as_deref(), Some("from.rs"));
        assert!(files[3].is_binary);
        assert_eq!(files[1].text(&files[1].rows[0]), "--- not a header");
    }

    #[test]
    fn rows_know_their_lines() {
        let door = &files(PATCH)[0];
        let rows: Vec<_> = door.rows.iter().map(|row| (row.kind, row.line.old, row.line.new)).collect();
        assert_eq!(
            rows,
            [
                (RowKind::Gap(2), None, None),
                (RowKind::Context, Some(3), Some(3)),
                (RowKind::Deleted, Some(4), None),
                (RowKind::Added, None, Some(4)),
                (RowKind::Added, None, Some(5)),
                (RowKind::Context, Some(5), Some(6)),
                (RowKind::Context, Some(6), Some(7)),
                (RowKind::Gap(13), None, None),
                (RowKind::Deleted, Some(20), None),
                (RowKind::Added, None, Some(21)),
            ]
        );
        assert_eq!(door.row_at(Place { side: Side::Left, line: 4 }), Some(2));
        assert_eq!(door.row_at(Place { side: Side::Right, line: 4 }), Some(3));
        assert_eq!(door.row_at(Place { side: Side::Right, line: 99 }), None);
        assert_eq!(door.digits(), 2);
    }

    #[test]
    fn every_row_has_the_colours_of_its_own_version() {
        let door = &files(PATCH)[0];
        let colors = door.colors();
        assert_eq!(colors.len(), door.rows.len());
        for (row, tokens) in door.rows.iter().zip(&colors) {
            let end = tokens.last().map_or(0, |token| token.end);
            assert_eq!(end, row.text.len(), "the colours cover {:?}", door.text(row));
        }
        let kinds = |row: usize| colors[row].iter().map(|token| token.kind).collect::<Vec<_>>();
        assert_ne!(kinds(3), kinds(4), "a comment does not look like code");
    }

    #[test]
    fn names_with_unusual_letters_are_readable() {
        let patch = "diff --git \"a/\\303\\251 \\\"x\\\".rs\" \"b/\\303\\251 \\\"x\\\".rs\"\nnew file mode 100644\n";
        assert_eq!(&*files(patch)[0].path, "é \"x\".rs");
    }

    #[test]
    fn large_files_are_named_without_their_changes() {
        let answer = json!({ "patch": PATCH, "truncated": true, "nextCursor": "2",
            "omittedFileStats": [{ "path": "big.lock", "additions": 900, "deletions": 3 }] });
        let page = Page::parse(answer.to_string().as_bytes()).unwrap();
        assert_eq!((page.files.len(), page.is_truncated, page.next.as_deref()), (5, true, Some("2")));
        let big = &page.files[4];
        assert_eq!((&*big.path, big.is_withheld, big.additions, big.deletions), ("big.lock", true, 900, 3));
        assert!(Page::parse(b"{}").is_err());
    }

    #[test]
    fn files_are_coloured_by_their_names() {
        assert_eq!(language("src/a.test.ts"), "ts");
        assert_eq!(language("docker/Dockerfile"), "dockerfile");
        assert_eq!(language(".gitignore"), "ini");
        assert_eq!(language("LICENSE"), "");
    }

    fn changed(lines: &str) -> File {
        let old = lines.lines().filter(|line| !line.starts_with('+')).count();
        let new = lines.lines().filter(|line| !line.starts_with('-')).count();
        files(&format!("diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,{old} +1,{new} @@\n{lines}")).remove(0)
    }

    #[test]
    fn both_versions_stand_next_to_each_other() {
        let file = changed(" a\n-b\n-c\n+d\n e\n+f\n");
        let halves = |old, new| Shown::Halves(old, new);
        let expected = [
            halves(Some(0), Some(0)),
            halves(Some(1), Some(3)),
            halves(Some(2), None),
            halves(Some(4), Some(4)),
            halves(None, Some(5)),
        ];
        assert_eq!(file.shown(true), expected);
        assert_eq!(file.shown(false), (0..6).map(Shown::Whole).collect::<Vec<_>>());
        assert_eq!(halves(Some(1), Some(1)).rows().collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn new_files_have_no_other_half() {
        let file = File { status: Status::Added, ..changed("+a\n+b\n") };
        assert_eq!(file.shown(true), [Shown::Whole(0), Shown::Whole(1)]);
    }

    #[test]
    fn moved_spaces_are_no_change() {
        let file = changed(" a\n-b(c)\n-  d\n-e\n+f\n+if b( c )\n+b( c )\n+d\n");
        let (bare, from) = file.without_spaces();
        let rows: Vec<_> = bare.rows.iter().map(|row| (row.kind, bare.text(row), row.line.old, row.line.new)).collect();
        let expected = [
            (RowKind::Context, "a", Some(1), Some(1)),
            (RowKind::Added, "f", None, Some(2)),
            (RowKind::Added, "if b( c )", None, Some(3)),
            (RowKind::Context, "b( c )", Some(2), Some(4)),
            (RowKind::Context, "d", Some(3), Some(5)),
            (RowKind::Deleted, "e", Some(4), None),
        ];
        assert_eq!(rows, expected);
        assert_eq!(from, [0, 4, 5, 6, 7, 3]);
        assert_eq!((bare.additions, bare.deletions), (2, 1));
    }
}
