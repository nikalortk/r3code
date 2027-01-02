//! The folders of a project that the user has opened, and the rows that show them. Folders are only
//! listed once they are open, as a project can have more files than anyone looks at.

use std::{cmp::Ordering, collections::VecDeque, sync::Arc};

use rustc_hash::{FxHashMap, FxHashSet};

use super::{Entry, Kind, Listing, folder_of, name_of};

/// The server lists no more folders than this at a time.
const MOST_RUNNING: usize = 4;
/// A folder with nothing but another folder in it opens that one, too, but no more than these.
const MOST_OPENED_ALONG: usize = 16;

/// A line of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    pub path: Arc<str>,
    /// Folders that only have one folder in them share a row with it, as "src/main".
    pub name: Arc<str>,
    /// How many folders are around it.
    pub depth: usize,
    pub kind: Kind,
    /// Whether a folder shows what is in it.
    pub is_open: bool,
    pub is_ignored: bool,
}

/// What a search found.
struct Found {
    query: Arc<str>,
    folders: Folders,
    /// Folders that the user has closed in there.
    closed: FxHashSet<Arc<str>>,
    is_cut: bool,
    is_empty: bool,
}

/// What is in each folder, in the order that it shows in.
type Folders = FxHashMap<Arc<str>, Vec<Entry>>;

#[derive(Default)]
pub struct Tree {
    folders: Folders,
    open: FxHashSet<Arc<str>>,
    /// Why folders could not be listed.
    problems: FxHashMap<Arc<str>, String>,
    waiting: VecDeque<Arc<str>>,
    running: FxHashSet<Arc<str>>,
    /// Folders that may have changed since the server was asked.
    outdated: FxHashSet<Arc<str>>,
    /// Folders that the user has just opened, and how many more may open along with them.
    along: FxHashMap<Arc<str>, usize>,
    /// Whether folders open as soon as they are known.
    opens_all: bool,
    found: Option<Found>,
}

impl Tree {
    /// Begins with the root, and with the folders that were open before.
    pub fn new(open: impl IntoIterator<Item = Arc<str>>) -> Self {
        let mut tree = Self { open: open.into_iter().collect(), ..Self::default() };
        tree.load(&Arc::default());
        tree
    }

    /// The folders that are open.
    pub fn open_folders(&self) -> impl Iterator<Item = &Arc<str>> {
        self.open.iter()
    }

    fn load(&mut self, folder: &Arc<str>) {
        if self.running.contains(folder) {
            self.outdated.insert(folder.clone());
        } else if !self.waiting.contains(folder) {
            self.waiting.push_back(folder.clone());
        }
    }

    /// The next folder that the server should list, if it has time for one.
    pub fn next_folder(&mut self) -> Option<Arc<str>> {
        if self.running.len() >= MOST_RUNNING {
            return None;
        }
        let folder = self.waiting.pop_front()?;
        self.running.insert(folder.clone());
        Some(folder)
    }

    /// Whether anything is still to come.
    pub fn is_loading(&self) -> bool {
        !self.waiting.is_empty() || !self.running.is_empty()
    }

    /// Whether the root was listed.
    pub fn is_ready(&self) -> bool {
        self.folders.contains_key("")
    }

    /// Why something could not be listed.
    pub fn problem(&self) -> Option<&str> {
        self.problems.values().next().map(String::as_str)
    }

    /// The server listed a folder. Returns whether anything looks different now.
    pub fn listed(&mut self, folder: &Arc<str>, listing: Result<Listing, String>) -> bool {
        if !self.running.remove(folder) {
            return false;
        }
        if self.outdated.remove(folder) {
            self.load(folder);
        }
        if !self.is_wanted(folder) {
            return false;
        }
        let listing = match listing {
            Ok(listing) => listing,
            Err(problem) => {
                self.problems.insert(folder.clone(), problem);
                return true;
            }
        };
        let had_problem = self.problems.remove(folder).is_some();
        // The server may say more than it was asked.
        let mut entries = listing.entries;
        entries.retain(|entry| folder_of(&entry.path) == &**folder);
        entries.sort_by(in_order);
        let is_same = self.folders.get(folder).is_some_and(|known| *known == entries);
        let along = self.along.remove(folder);
        if is_same {
            return had_problem;
        }
        self.forget_gone(folder, &entries);
        let is_ignored = self.entry(folder).is_some_and(|entry| entry.is_ignored);
        let inside = entries.iter().filter(|entry| entry.kind == Kind::Folder);
        let inside = inside.filter(|entry| is_ignored || !entry.is_ignored);
        let opens: Vec<Arc<str>> = inside
            .filter(|_| (self.opens_all && !is_ignored) || (along.is_some() && entries.len() == 1))
            .map(|entry| entry.path.clone())
            .collect();
        let known: Vec<Arc<str>> =
            entries.iter().filter(|entry| self.open.contains(&entry.path)).map(|entry| entry.path.clone()).collect();
        self.folders.insert(folder.clone(), entries);
        for path in known {
            if !self.folders.contains_key(&path) {
                self.load(&path);
            }
        }
        for path in opens {
            if let Some(left) = along.and_then(|along| along.checked_sub(1)) {
                self.along.insert(path.clone(), left);
            }
            self.open_one(&path);
        }
        true
    }

    /// Whether the user can see a folder, or could if the ones around it were open.
    fn is_wanted(&self, folder: &str) -> bool {
        folder.is_empty() || self.open.contains(folder)
    }

    fn entry(&self, path: &str) -> Option<&Entry> {
        self.folders.get(folder_of(path))?.iter().find(|entry| &*entry.path == path)
    }

    /// Whether a folder that is listed has this one in it.
    pub fn is_folder(&self, path: &str) -> bool {
        self.entry(path).is_some_and(|entry| entry.kind == Kind::Folder)
    }

    /// Drops folders that are no longer there, with everything in them.
    fn forget_gone(&mut self, folder: &Arc<str>, entries: &[Entry]) {
        let Some(before) = self.folders.get(folder) else { return };
        let is_folder = |entry: &&Entry| entry.kind == Kind::Folder;
        let still: FxHashSet<&str> = entries.iter().filter(is_folder).map(|entry| &*entry.path).collect();
        let gone: Vec<String> = before
            .iter()
            .filter(is_folder)
            .filter(|entry| !still.contains(&*entry.path))
            .map(|entry| format!("{}/", entry.path))
            .collect();
        let is_gone = |path: &str| gone.iter().any(|gone| path == &gone[..gone.len() - 1] || path.starts_with(gone));
        if !gone.is_empty() {
            self.folders.retain(|path, _| !is_gone(path));
            self.open.retain(|path| !is_gone(path));
            self.problems.retain(|path, _| !is_gone(path));
            self.waiting.retain(|path| !is_gone(path));
        }
    }

    fn open_one(&mut self, folder: &Arc<str>) {
        if self.open.insert(folder.clone()) || !self.folders.contains_key(folder) {
            self.load(folder);
        }
    }

    /// Opens a folder, or closes it.
    pub fn toggle(&mut self, folder: &Arc<str>) {
        if let Some(found) = &mut self.found {
            if !found.closed.remove(folder) {
                found.closed.insert(folder.clone());
            }
        } else if self.open.contains(folder) {
            self.close(folder);
        } else {
            self.along.insert(folder.clone(), MOST_OPENED_ALONG);
            self.open_one(folder);
        }
    }

    pub fn close(&mut self, folder: &Arc<str>) {
        self.opens_all = false;
        self.open.remove(folder);
        self.problems.remove(folder);
        // It may be different when it is opened again.
        self.folders.remove(folder);
    }

    /// Opens the folders around something, so that it has a row.
    pub fn reveal(&mut self, path: &str) {
        for (end, _) in path.match_indices('/').filter(|(end, _)| *end > 0) {
            self.open_one(&path[..end].into());
        }
    }

    /// Whether all folders are open, except for those that Git leaves out.
    pub fn is_all_open(&self) -> bool {
        self.opens_all
    }

    /// Opens every folder, except for those that Git leaves out, or closes them all.
    pub fn open_all(&mut self, is_open: bool) {
        self.opens_all = is_open;
        if is_open {
            let all = self.folders.values().flatten();
            let all = all.filter(|entry| entry.kind == Kind::Folder && !entry.is_ignored);
            let all: Vec<Arc<str>> = all.map(|entry| entry.path.clone()).collect();
            for folder in all {
                self.open_one(&folder);
            }
        } else {
            self.open.clear();
            self.problems.retain(|folder, _| folder.is_empty());
            self.waiting.retain(|folder| folder.is_empty());
            self.folders.retain(|folder, _| folder.is_empty());
        }
    }

    /// Lists everything again that the user can see.
    pub fn refresh(&mut self) {
        let mut folders: Vec<Arc<str>> = self.open.iter().cloned().collect();
        folders.sort_unstable();
        self.load(&Arc::default());
        for folder in folders {
            self.load(&folder);
        }
    }

    /// Shows what a search found, or the folders again. The server also finds what is only similar,
    /// but here everything has what was searched for in its path, as in T3 Code.
    pub fn show_found(&mut self, found: Option<(Arc<str>, Listing)>) {
        let before = self.found.take();
        let Some((query, listing)) = found else { return };
        let closed = before.filter(|before| before.query == query).map(|before| before.closed).unwrap_or_default();
        let searched = query.to_lowercase();
        // What Git leaves out is only known if its folder was opened.
        let listed = self.folders.values().flatten().cloned();
        let has_it = |entry: &Entry| entry.path.to_lowercase().contains(&searched);
        let entries: Vec<Entry> = listing.entries.into_iter().chain(listed).filter(has_it).collect();
        let is_empty = entries.is_empty();
        let folders = around(entries);
        self.found = Some(Found { query, folders, closed, is_cut: listing.is_cut, is_empty });
    }

    /// Whether the last search found nothing.
    pub fn found_nothing(&self) -> bool {
        self.found.as_ref().is_some_and(|found| found.is_empty)
    }

    /// Whether the last search found more than it lists.
    pub fn found_more(&self) -> bool {
        self.found.as_ref().is_some_and(|found| found.is_cut)
    }

    /// Everything that shows, from top to bottom.
    pub fn rows(&self) -> Vec<Row> {
        let mut rows = Vec::new();
        match &self.found {
            Some(found) => add_rows(&found.folders, &|folder| !found.closed.contains(folder), "", 0, &mut rows),
            None => add_rows(&self.folders, &|folder| self.open.contains(folder), "", 0, &mut rows),
        }
        rows
    }
}

fn add_rows(folders: &Folders, is_open: &dyn Fn(&str) -> bool, folder: &str, depth: usize, rows: &mut Vec<Row>) {
    for first in folders.get(folder).into_iter().flatten() {
        let mut entry = first;
        // Goes on through folders with nothing but a folder in them.
        while entry.kind == Kind::Folder
            && is_open(&entry.path)
            && let Some([only]) = folders.get(&entry.path).map(Vec::as_slice)
            && only.kind == Kind::Folder
        {
            entry = only;
        }
        let name = if Arc::ptr_eq(&first.path, &entry.path) {
            name_of(&first.path)
        } else {
            let above = folder_of(&first.path);
            entry.path[above.len()..].trim_start_matches('/')
        };
        let is_open_folder = entry.kind == Kind::Folder && is_open(&entry.path);
        rows.push(Row {
            path: entry.path.clone(),
            name: name.into(),
            depth,
            kind: entry.kind,
            is_open: is_open_folder,
            is_ignored: entry.is_ignored,
        });
        if is_open_folder {
            add_rows(folders, is_open, &entry.path, depth + 1, rows);
        }
    }
}

/// Puts what was found into its folders.
fn around(entries: Vec<Entry>) -> Folders {
    let mut known: FxHashMap<Arc<str>, Entry> = FxHashMap::default();
    for entry in entries {
        for (end, _) in entry.path.match_indices('/').filter(|(end, _)| *end > 0) {
            let path: Arc<str> = entry.path[..end].into();
            known.entry(path.clone()).or_insert(Entry { path, kind: Kind::Folder, is_ignored: false });
        }
        known.insert(entry.path.clone(), entry);
    }
    let mut folders = Folders::default();
    for entry in known.into_values() {
        folders.entry(folder_of(&entry.path).into()).or_default().push(entry);
    }
    for entries in folders.values_mut() {
        entries.sort_by(in_order);
    }
    folders
}

/// Folders come first. Numbers in names count as numbers, and capitals make no difference.
fn in_order(one: &Entry, other: &Entry) -> Ordering {
    let is_file = |entry: &Entry| entry.kind == Kind::File;
    is_file(one).cmp(&is_file(other)).then_with(|| by_name(name_of(&one.path), name_of(&other.path)))
}

fn by_name(one: &str, other: &str) -> Ordering {
    let (mut left, mut right) = (one, other);
    while !left.is_empty() && !right.is_empty() {
        let digits = |text: &str| text.bytes().take_while(u8::is_ascii_digit).count();
        let (ours, theirs) = (digits(left), digits(right));
        let order = if ours > 0 && theirs > 0 {
            let ((ours, after), (theirs, behind)) = (left.split_at(ours), right.split_at(theirs));
            (left, right) = (after, behind);
            let (ours, theirs) = (ours.trim_start_matches('0'), theirs.trim_start_matches('0'));
            ours.len().cmp(&theirs.len()).then_with(|| ours.cmp(theirs))
        } else {
            let split = |text: &mut &str| {
                let mut chars = text.chars();
                let first = chars.next();
                *text = chars.as_str();
                first
            };
            let (ours, theirs) = (split(&mut left), split(&mut right));
            ours.into_iter().flat_map(char::to_lowercase).cmp(theirs.into_iter().flat_map(char::to_lowercase))
        };
        if order.is_ne() {
            return order;
        }
    }
    left.len().cmp(&right.len()).then_with(|| one.cmp(other))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listing(entries: &[&str]) -> Listing {
        let entry = |text: &&str| {
            let (is_ignored, text) = text.strip_prefix('!').map_or((false, *text), |rest| (true, rest));
            let (kind, path) = text.strip_suffix('/').map_or((Kind::File, text), |path| (Kind::Folder, path));
            Entry { path: path.into(), kind, is_ignored }
        };
        Listing { entries: entries.iter().map(entry).collect(), is_cut: false }
    }

    /// Answers every request with what is in `disk`, given as folders and their entries.
    fn load(tree: &mut Tree, disk: &[(&str, &[&str])]) -> usize {
        let mut count = 0;
        while let Some(folder) = tree.next_folder() {
            let found = disk.iter().find(|(path, _)| *path == &*folder);
            let answer = found.map(|(_, entries)| listing(entries)).ok_or_else(|| "gone".to_owned());
            tree.listed(&folder, answer);
            count += 1;
        }
        count
    }

    fn shown(tree: &Tree) -> Vec<String> {
        let row = |row: &Row| {
            let sign = match row.kind {
                Kind::File => ' ',
                Kind::Folder if row.is_open => '-',
                Kind::Folder => '+',
            };
            format!("{}{sign}{}", "  ".repeat(row.depth), row.name)
        };
        tree.rows().iter().map(row).collect()
    }

    const DISK: &[(&str, &[&str])] = &[
        ("", &["README.md", "src/", "!target/", "a10", "a9", "Docs/"]),
        ("src", &["src/main/"]),
        ("src/main", &["src/main/java/"]),
        ("src/main/java", &["src/main/java/B.java", "src/main/java/a.java"]),
        ("Docs", &["Docs/x.md", "Docs/more/"]),
        ("Docs/more", &[]),
        ("target", &["target/debug/"]),
        ("target/debug", &["target/debug/app"]),
    ];

    #[test]
    fn folders_come_first_and_numbers_count() {
        let mut tree = Tree::new([]);
        assert!(!tree.is_ready());
        load(&mut tree, DISK);
        assert!(tree.is_ready() && !tree.is_loading());
        assert_eq!(shown(&tree), ["+Docs", "+src", "+target", " a9", " a10", " README.md"]);
    }

    #[test]
    fn folders_with_only_a_folder_share_a_row() {
        let mut tree = Tree::new([]);
        load(&mut tree, DISK);
        tree.toggle(&"src".into());
        assert_eq!(load(&mut tree, DISK), 3);
        let rows = shown(&tree);
        assert_eq!(rows[1..4], ["-src/main/java", "   a.java", "   B.java"]);
        let path = tree.rows()[1].path.clone();
        tree.toggle(&path);
        assert_eq!(shown(&tree)[1], "+src/main/java");
        tree.toggle(&path);
        assert_eq!(load(&mut tree, DISK), 1, "it is listed again");
        assert_eq!(shown(&tree)[1], "-src/main/java");
    }

    #[test]
    fn a_file_is_found_in_its_folders() {
        let mut tree = Tree::new(["Docs".into()]);
        tree.reveal("src/main/java/a.java");
        load(&mut tree, DISK);
        let rows = tree.rows();
        assert!(rows.iter().any(|row| &*row.path == "src/main/java/a.java"));
        assert!(rows.iter().any(|row| &*row.path == "Docs/more"), "what was open before is so again");
        let folders = ["Docs", "src/main", "src/main/java/a.java", "gone"].map(|path| tree.is_folder(path));
        assert_eq!(folders, [true, true, false, false]);
    }

    #[test]
    fn all_folders_open_except_for_ignored_ones() {
        let mut tree = Tree::new([]);
        load(&mut tree, DISK);
        tree.open_all(true);
        load(&mut tree, DISK);
        assert!(tree.is_all_open());
        let open: Vec<_> = tree.rows().iter().filter(|row| row.is_open).map(|row| row.path.to_string()).collect();
        assert_eq!(open, ["Docs", "Docs/more", "src/main/java"]);
        tree.toggle(&"Docs".into());
        assert!(!tree.is_all_open());
        tree.open_all(false);
        assert_eq!(tree.rows().len(), 6);
    }

    #[test]
    fn only_a_few_folders_are_listed_at_a_time() {
        let mut tree = Tree::new((0..9).map(|index| format!("f{index}").into()));
        tree.refresh();
        let asked: Vec<_> = std::iter::from_fn(|| tree.next_folder()).collect();
        assert_eq!(asked.len(), MOST_RUNNING);
        tree.listed(&asked[0], Ok(listing(&["f1/"])));
        assert!(tree.next_folder().is_some() && tree.next_folder().is_none());
    }

    #[test]
    fn a_refresh_shows_what_changed() {
        let mut tree = Tree::new([]);
        load(&mut tree, DISK);
        tree.toggle(&"Docs".into());
        load(&mut tree, DISK);
        tree.refresh();
        let root = tree.next_folder().unwrap();
        // It changes once more while the server is at it.
        tree.refresh();
        assert!(!tree.listed(&root, Ok(listing(DISK[0].1))), "it looks the same");
        let docs = tree.next_folder().unwrap();
        assert!(tree.listed(&docs, Ok(listing(&["Docs/new"]))));
        assert!(shown(&tree).contains(&"   new".to_owned()));
        assert!(load(&mut tree, &[("", &["README.md"])]) > 0);
        assert_eq!(shown(&tree), [" README.md"]);
        assert_eq!(tree.open_folders().count(), 0);
        assert_eq!(tree.problem(), None, "nobody misses what is gone");
    }

    #[test]
    fn a_folder_that_can_not_be_listed_says_why() {
        let mut tree = Tree::new([]);
        let root = tree.next_folder().unwrap();
        assert!(tree.listed(&root, Err("No".into())));
        assert_eq!(tree.problem(), Some("No"));
        tree.refresh();
        load(&mut tree, DISK);
        assert_eq!(tree.problem(), None);
    }

    #[test]
    fn what_is_found_shows_in_its_folders() {
        let mut tree = Tree::new([]);
        load(&mut tree, DISK);
        let found = || Some(("Java".into(), listing(&["src/main/java/a.java", "src/b.java", "similar.rs", "javas/"])));
        tree.show_found(found());
        assert_eq!(shown(&tree), ["-javas", "-src", "  -main/java", "     a.java", "   b.java"]);
        tree.toggle(&"src".into());
        assert_eq!(shown(&tree), ["-javas", "+src"]);
        tree.show_found(found());
        assert_eq!(shown(&tree).len(), 2, "the same search leaves it closed");
        tree.show_found(Some(("nothing".into(), Listing { is_cut: true, ..Listing::default() })));
        assert!(tree.found_nothing() && tree.found_more());
        tree.show_found(None);
        assert_eq!(shown(&tree).len(), 6);
    }
}
