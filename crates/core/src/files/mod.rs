//! The files of a folder that threads work in: what there is, what is in them, and how a change to
//! one gets there.

pub mod indent;
pub mod lines;
pub mod save;
pub mod tabs;
pub mod tree;

use std::{
    hash::{Hash, Hasher},
    sync::Arc,
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// A search lists no more than this.
const MOST_FOUND: u32 = 200;
/// The server takes no longer search.
const LONGEST_QUERY: usize = 256;

/// What can be asked of the server. `root` is always the folder that the other paths start from.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    /// Lists what is in a folder, but not in the folders in it. The root itself has no name.
    List {
        root: Arc<str>,
        folder: Arc<str>,
    },
    /// Finds files and folders by their paths. Only the last search is answered.
    Find {
        root: Arc<str>,
        query: Arc<str>,
    },
    Read {
        root: Arc<str>,
        path: Arc<str>,
    },
    Write(Arc<Write>),
}

/// The new text of a file.
#[derive(Debug, PartialEq, Eq)]
pub struct Write {
    pub root: Arc<str>,
    pub path: Arc<str>,
    pub text: Arc<str>,
    /// The text that it takes the place of. If the file has another one by now, it stays as it is.
    /// `None` replaces whatever is there.
    pub replaces: Option<Arc<str>>,
}

impl Hash for Write {
    fn hash<H: Hasher>(&self, state: &mut H) {
        (&self.root, &self.path, self.text.len()).hash(state);
    }
}

/// What the server says to a [`Request`].
#[derive(Clone, Debug)]
pub enum Answer {
    Listed { root: Arc<str>, folder: Arc<str>, listing: Result<Listing, String> },
    Found { root: Arc<str>, query: Arc<str>, listing: Result<Listing, String> },
    Read { root: Arc<str>, path: Arc<str>, file: Result<File, Problem> },
    Written { write: Arc<Write>, result: Result<(), Problem> },
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
pub struct Listing {
    pub entries: Vec<Entry>,
    /// Whether there is more than the server lists.
    #[serde(default, rename = "truncated")]
    pub is_cut: bool,
}

/// A file or a folder.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Entry {
    pub path: Arc<str>,
    pub kind: Kind,
    /// Whether Git leaves it out.
    #[serde(default, rename = "ignored")]
    pub is_ignored: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    File,
    #[serde(rename = "directory")]
    Folder,
}

/// What is in a file.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct File {
    #[serde(rename = "contents")]
    pub text: Arc<str>,
    /// In bytes.
    #[serde(rename = "byteLength")]
    pub size: u64,
    /// Whether this is only its beginning.
    #[serde(default, rename = "truncated")]
    pub is_cut: bool,
    /// Whether the server would not write it, as it is outside of the root.
    #[serde(default, rename = "readOnly")]
    pub is_read_only: bool,
}

impl File {
    /// Whether the text can be written back. Files that are not in UTF-8, or that begin with a byte
    /// order mark, do not have exactly this text, and saving them would change more than the user did.
    pub fn can_change(&self) -> bool {
        !self.is_cut && !self.is_read_only && self.size == self.text.len() as u64
    }
}

/// Why a file could not be read or written.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Problem {
    NotAFile,
    Binary,
    Outside,
    LeadsOutside,
    /// Someone else wrote to it in the meantime.
    Changed,
    Failed,
    /// What the server says, for everything else.
    Other(String),
}

impl Problem {
    /// `kind` is the server's name for it.
    pub fn new(kind: Option<&str>, message: String) -> Self {
        match kind {
            Some("path_not_file") => Self::NotAFile,
            Some("binary_file") => Self::Binary,
            Some("workspace_path_outside_root") => Self::Outside,
            Some("resolved_path_outside_root") => Self::LeadsOutside,
            Some("changed_on_disk") => Self::Changed,
            Some("operation_failed") => Self::Failed,
            _ => Self::Other(message),
        }
    }

    pub fn reason(&self) -> &str {
        match self {
            Self::NotAFile => "The path is a directory or special file, not a regular file.",
            Self::Binary => "The file is binary and cannot be displayed as text.",
            Self::Outside => "The requested path is outside the workspace.",
            Self::LeadsOutside => "The path resolves to a location outside the workspace.",
            Self::Changed => "The file changed on disk in the meantime.",
            Self::Failed => "The file could not be accessed or read. It may be missing or inaccessible.",
            Self::Other(reason) => reason,
        }
    }
}

impl Request {
    /// The name of the request, and what goes with it.
    pub fn encode(&self) -> (&'static str, impl Serialize) {
        #[derive(Serialize)]
        #[serde(untagged, rename_all_fields = "camelCase")]
        enum Payload<'a> {
            List {
                cwd: &'a str,
                directory_path: &'a str,
            },
            Find {
                cwd: &'a str,
                query: &'a str,
                limit: u32,
            },
            Read {
                cwd: &'a str,
                relative_path: &'a str,
            },
            Write {
                cwd: &'a str,
                relative_path: &'a str,
                contents: &'a str,
                #[serde(skip_serializing_if = "Option::is_none")]
                if_revisions: Option<[String; 2]>,
            },
        }
        match self {
            Self::List { root, folder } => {
                ("projects.listEntries", Payload::List { cwd: root, directory_path: folder })
            }
            Self::Find { root, query } => {
                let query = &query[..query.floor_char_boundary(LONGEST_QUERY)];
                ("projects.searchEntries", Payload::Find { cwd: root, query, limit: MOST_FOUND })
            }
            Self::Read { root, path } => ("projects.readFile", Payload::Read { cwd: root, relative_path: path }),
            Self::Write(write) => {
                let Write { root, path, text, replaces } = &**write;
                // After the connection was lost, it is sent again. By then the file may already have
                // the new text, and that is no change of someone else's.
                let if_revisions = replaces.as_ref().map(|replaces| [revision(replaces), revision(text)]);
                let payload = Payload::Write { cwd: root, relative_path: path, contents: text, if_revisions };
                ("projects.writeFile", payload)
            }
        }
    }
}

/// The server's name for a text.
fn revision(text: &str) -> String {
    use std::fmt::Write;
    let mut name = format!("{}:", text.encode_utf16().count());
    for byte in Sha256::digest(text) {
        _ = write!(name, "{byte:02x}");
    }
    name
}

/// The last part of a path.
pub fn name_of(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The folder that a path is in. The root has no name.
pub fn folder_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(folder, _)| folder)
}

/// Whether a path does not start from the root of a thread.
pub fn is_elsewhere(path: &str) -> bool {
    path.starts_with('/') || path == "~" || path.starts_with("~/")
}

/// A path as the server lists it: from the root if it is in there, and without detours.
pub fn from_root(root: &str, path: &str) -> String {
    let root = root.trim_end_matches('/');
    let inside = path.strip_prefix(root).filter(|_| !root.is_empty()).filter(|rest| rest.starts_with('/'));
    let path = if path == root { "" } else { inside.map_or(path, |rest| rest.trim_start_matches('/')) };
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/').filter(|part| !matches!(*part, "" | ".")) {
        if part == ".." && parts.last().is_some_and(|last| !matches!(*last, ".." | "~")) {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    format!("{}{}", if path.starts_with('/') { "/" } else { "" }, parts.join("/"))
}

/// The whole path of something in a folder.
pub fn whole_path(root: &str, path: &str) -> String {
    if is_elsewhere(path) { path.to_owned() } else { format!("{}/{path}", root.trim_end_matches('/')) }
}

/// A part of a path that leads to something, with its name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Crumb {
    pub name: Arc<str>,
    pub path: Arc<str>,
}

/// The way from the root to a file. `project` stands for the root.
pub fn crumbs(project: &str, path: &str) -> Vec<Crumb> {
    let root = Crumb { name: project.into(), path: Arc::default() };
    let root = (!is_elsewhere(path)).then_some(root);
    let ends = path.match_indices('/').map(|(end, _)| end).chain([path.len()]).filter(|end| *end > 0);
    let parts = ends.map(|end| Crumb { name: name_of(&path[..end]).into(), path: path[..end].into() });
    root.into_iter().chain(parts.filter(|part| !part.name.is_empty())).collect()
}

/// What a file can be shown as, besides its text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    Text,
    Markdown,
    Picture,
}

impl Look {
    pub fn of(path: &str) -> Self {
        let extension = name_of(path).rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase());
        match extension.as_deref() {
            Some("md" | "mdx" | "markdown" | "mdown" | "mkd") => Self::Markdown,
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "ico" | "svg") => Self::Picture,
            _ => Self::Text,
        }
    }
}

/// The name that the highlighter has for the language of a file.
pub fn language_of(path: &str) -> String {
    let name = name_of(path).to_ascii_lowercase();
    let known = match &*name {
        "dockerfile" | "containerfile" => "docker",
        "makefile" | "gnumakefile" => "make",
        "justfile" => "just",
        "cmakelists.txt" => "cmake",
        "gemfile" | "rakefile" | "podfile" | "fastfile" | "brewfile" | "vagrantfile" => "ruby",
        "jenkinsfile" => "groovy",
        "codeowners" => "codeowners",
        ".bashrc" | ".bash_profile" | ".profile" | ".zshrc" | ".zprofile" | ".envrc" | "pkgbuild" => "bash",
        ".gitignore" | ".dockerignore" | ".npmignore" | ".prettierignore" | ".gitattributes" => "gitignore",
        ".gitconfig" | ".gitmodules" | ".editorconfig" | ".npmrc" => "ini",
        "cargo.lock" | "uv.lock" | "poetry.lock" => "toml",
        "bun.lock" | ".babelrc" | ".prettierrc" | ".eslintrc" | "composer.lock" | "flake.lock" => "json",
        _ if name.starts_with("dockerfile.") => "docker",
        _ if name == ".env" || name.starts_with(".env.") => "dotenv",
        _ => name.rsplit_once('.').map_or("", |(_, extension)| extension),
    };
    known.to_owned()
}

/// Names a file in a prompt, as T3 Code does.
pub fn mention(path: &str) -> String {
    use std::fmt::Write;
    let mut text = String::from("[");
    for char in name_of(path).chars() {
        match char {
            '[' => text += "&#91;",
            ']' => text += "&#93;",
            '\\' | '*' | '_' | '~' | '&' | '`' | '<' => text.extend(['\\', char]),
            _ => text.push(char),
        }
    }
    text += "](";
    let mut target = String::new();
    for byte in path.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*';/:@+$,=".contains(&byte) {
            target.push(char::from(byte));
        } else {
            _ = write!(target, "%{byte:02X}");
        }
    }
    let is_plain = is_elsewhere(path) || crate::file_link::FileRef::in_link(&target).is_some();
    if !is_plain {
        text += "./";
    }
    text + &target + ")"
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn encoded(request: &Request) -> (&'static str, serde_json::Value) {
        let (tag, payload) = request.encode();
        (tag, serde_json::to_value(payload).unwrap())
    }

    #[test]
    fn requests_are_what_the_server_reads() {
        let (root, path): (Arc<str>, Arc<str>) = ("/p".into(), "src/a.rs".into());
        let list = Request::List { root: root.clone(), folder: "src".into() };
        assert_eq!(encoded(&list), ("projects.listEntries", json!({ "cwd": "/p", "directoryPath": "src" })));
        let find = Request::Find { root: root.clone(), query: "é".repeat(200).into() };
        let found = json!({ "cwd": "/p", "query": "é".repeat(128), "limit": 200 });
        assert_eq!(encoded(&find), ("projects.searchEntries", found));
        let read = Request::Read { root: root.clone(), path: path.clone() };
        assert_eq!(encoded(&read), ("projects.readFile", json!({ "cwd": "/p", "relativePath": "src/a.rs" })));
        let write = |replaces: Option<&str>| {
            let write = Write {
                root: root.clone(),
                path: path.clone(),
                text: "new".into(),
                replaces: replaces.map(Into::into),
            };
            encoded(&Request::Write(write.into()))
        };
        let (tag, payload) = write(Some("old"));
        assert_eq!(tag, "projects.writeFile");
        assert_eq!(payload["ifRevisions"], json!([revision("old"), revision("new")]));
        assert_eq!(write(None).1, json!({ "cwd": "/p", "relativePath": "src/a.rs", "contents": "new" }));
    }

    #[test]
    fn texts_have_the_name_that_the_server_gives_them() {
        let empty = "0:e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(revision(""), empty);
        // It counts as JavaScript does.
        assert!(revision("a😀").starts_with("3:"));
    }

    #[test]
    fn answers_are_read() {
        let listing = r#"{"entries":[{"path":"a","kind":"directory","ignored":true},{"path":"b","kind":"file"}],"truncated":true}"#;
        let listing: Listing = serde_json::from_str(listing).unwrap();
        assert!(listing.is_cut && listing.entries[0].is_ignored && !listing.entries[1].is_ignored);
        assert_eq!((listing.entries[0].kind, listing.entries[1].kind), (Kind::Folder, Kind::File));
        let file = r#"{"relativePath":"b","contents":"x","byteLength":1,"truncated":false,"readOnly":true}"#;
        let file: File = serde_json::from_str(file).unwrap();
        assert_eq!(file, File { text: "x".into(), size: 1, is_cut: false, is_read_only: true });
        assert!(!file.can_change());
        assert!(File { is_read_only: false, ..file.clone() }.can_change());
        assert!(!File { is_read_only: false, size: 4, ..file }.can_change(), "it has something else in it, too");
        assert_eq!(Problem::new(Some("binary_file"), String::new()), Problem::Binary);
        assert_eq!(Problem::new(None, "No".into()).reason(), "No");
    }

    #[test]
    fn paths_start_from_the_root() {
        for (path, from) in [
            ("/p/a/b.rs", "a/b.rs"),
            ("/p/", ""),
            ("/p", ""),
            ("./a//b/../c", "a/c"),
            ("/pp/a", "/pp/a"),
            ("/etc/../hosts", "/hosts"),
            ("../x", "../x"),
            ("~/x", "~/x"),
        ] {
            assert_eq!(from_root("/p/", path), from, "{path}");
        }
        assert_eq!((whole_path("/p", "a/b"), whole_path("/p", "/c")), ("/p/a/b".into(), "/c".into()));
        assert_eq!((name_of("a/b.rs"), folder_of("a/b.rs"), folder_of("b.rs")), ("b.rs", "a", ""));
    }

    #[test]
    fn crumbs_lead_to_a_file() {
        let names = |path| -> Vec<(String, String)> {
            crumbs("app", path).iter().map(|crumb| (crumb.name.to_string(), crumb.path.to_string())).collect()
        };
        let pair = |name: &str, path: &str| (name.to_owned(), path.to_owned());
        assert_eq!(names(""), [pair("app", "")]);
        assert_eq!(names("src/a.rs"), [pair("app", ""), pair("src", "src"), pair("a.rs", "src/a.rs")]);
        assert_eq!(names("/etc/hosts"), [pair("etc", "/etc"), pair("hosts", "/etc/hosts")]);
    }

    #[test]
    fn files_say_what_they_are() {
        assert_eq!(
            [Look::of("a/README.MD"), Look::of("a.svg"), Look::of("md")],
            [Look::Markdown, Look::Picture, Look::Text]
        );
        for (path, language) in
            [("src/a.RS", "rs"), ("Dockerfile", "docker"), (".env.local", "dotenv"), ("LICENSE", ""), ("a/b.c/d", "")]
        {
            assert_eq!(language_of(path), language, "{path}");
        }
    }

    #[test]
    fn mentions_are_links() {
        assert_eq!(mention("src/main.rs"), "[main.rs](src/main.rs)");
        assert_eq!(mention("src/my_file (1).md"), "[my\\_file (1).md](src/my_file%20%281%29.md)");
        assert_eq!(mention("LICENSE-x"), "[LICENSE-x](./LICENSE-x)");
        assert_eq!(mention("/etc/hosts"), "[hosts](/etc/hosts)");
    }
}
