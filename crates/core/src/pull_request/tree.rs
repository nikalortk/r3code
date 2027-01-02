//! The changed files of a pull request as a tree of folders.

use std::sync::Arc;

use rustc_hash::FxHashSet;

use super::diff::Status;

/// A line of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// Of a folder, without a slash at its end.
    pub path: Arc<str>,
    /// Folders that only have one folder in them share a row with it, as "src/main".
    pub name: Arc<str>,
    pub depth: usize,
    /// What happened to a file. `None` for a folder.
    pub status: Option<Status>,
    pub is_open: bool,
}

#[derive(Default)]
struct Folder<'a> {
    name: &'a str,
    /// In the order that they come in.
    inside: Vec<Node<'a>>,
}

enum Node<'a> {
    Folder(Folder<'a>),
    File { path: &'a Arc<str>, status: Status },
}

impl<'a> Folder<'a> {
    fn add(&mut self, rest: &'a str, path: &'a Arc<str>, status: Status) {
        let Some((name, rest)) = rest.split_once('/') else {
            self.inside.push(Node::File { path, status });
            return;
        };
        let known = self.inside.iter().position(|node| matches!(node, Node::Folder(folder) if folder.name == name));
        let index = known.unwrap_or_else(|| {
            self.inside.push(Node::Folder(Folder { name, inside: Vec::new() }));
            self.inside.len() - 1
        });
        if let Node::Folder(folder) = &mut self.inside[index] {
            folder.add(rest, path, status);
        }
    }

    /// Writes down what is in it. `around` is its path with a slash, or nothing.
    fn list(&self, around: &str, depth: usize, closed: &FxHashSet<Arc<str>>, rows: &mut Vec<Row>) {
        for node in &self.inside {
            match node {
                Node::File { path, status } => rows.push(Row {
                    path: (*path).clone(),
                    name: path.rsplit('/').next().unwrap_or(path).into(),
                    depth,
                    status: Some(*status),
                    is_open: false,
                }),
                Node::Folder(folder) => {
                    let (mut last, mut name) = (folder, folder.name.to_owned());
                    while let [Node::Folder(only)] = &last.inside[..] {
                        name = format!("{name}/{}", only.name);
                        last = only;
                    }
                    let path: Arc<str> = format!("{around}{name}").into();
                    let is_open = !closed.contains(&path);
                    let inside = format!("{path}/");
                    rows.push(Row { path, name: name.into(), depth, status: None, is_open });
                    if is_open {
                        last.list(&inside, depth + 1, closed, rows);
                    }
                }
            }
        }
    }
}

/// The rows for these files. Folders are open unless they are in `closed`.
pub fn rows<'a>(files: impl Iterator<Item = (&'a Arc<str>, Status)>, closed: &FxHashSet<Arc<str>>) -> Vec<Row> {
    let mut root = Folder::default();
    for (path, status) in files {
        root.add(path, path, status);
    }
    let mut rows = Vec::new();
    root.list("", 0, closed, &mut rows);
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shown(paths: &[&str], closed: &[&str]) -> Vec<String> {
        let paths: Vec<Arc<str>> = paths.iter().map(|&path| path.into()).collect();
        let closed = closed.iter().map(|&path| path.into()).collect();
        let rows = rows(paths.iter().map(|path| (path, Status::Changed)), &closed);
        rows.iter().map(|row| format!("{}{}", "  ".repeat(row.depth), row.name)).collect()
    }

    #[test]
    fn folders_keep_the_order_of_the_changes() {
        let paths = ["web/src/Map.tsx", "crates/atlas/src/cache.rs", "web/a.css", "README.md"];
        let expected = ["web", "  src", "    Map.tsx", "  a.css", "crates/atlas/src", "  cache.rs", "README.md"];
        assert_eq!(shown(&paths, &[]), expected);
    }

    #[test]
    fn closed_folders_hide_what_is_in_them() {
        assert_eq!(shown(&["a/b/c.rs", "a/d.rs"], &["a/b"]), ["a", "  b", "  d.rs"]);
        assert_eq!(shown(&["a/b/c.rs"], &["a/b"]), ["a/b"]);
    }
}
