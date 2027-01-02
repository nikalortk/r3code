//! Keeps a file the same as the text that the user writes here.

use std::sync::Arc;

use super::{File, Problem, Write};

/// What a file had when it was read again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum News {
    /// Nothing that matters here.
    None,
    /// This text, which takes the place of the one from before.
    Text(Arc<str>),
    /// Another text, while the user has changed the old one.
    Conflict,
}

/// Writes one text after the other, and never over one that nobody here has seen.
#[derive(Debug)]
pub struct Saver {
    root: Arc<str>,
    path: Arc<str>,
    /// What the file has, as far as is known.
    disk: Arc<str>,
    /// What is on its way.
    sent: Option<Arc<Write>>,
    /// Whether the user has changed the text since it was sent, or since it was read.
    is_changed: bool,
    /// What someone else wrote while the user wrote, too.
    other: Option<Arc<str>>,
    /// Whether the user wants their own text then.
    overwrites: bool,
}

impl Saver {
    pub fn new(root: Arc<str>, path: Arc<str>, disk: Arc<str>) -> Self {
        Self { root, path, disk, sent: None, is_changed: false, other: None, overwrites: false }
    }

    /// The user changed the text.
    pub fn change(&mut self) {
        self.is_changed = true;
    }

    /// Whether the file does not have the user's text yet.
    pub fn is_pending(&self) -> bool {
        self.is_changed || self.sent.is_some()
    }

    /// Whether the user has to say which text to keep.
    pub fn has_conflict(&self) -> bool {
        self.other.is_some() && !self.overwrites
    }

    /// What to send now, if there is anything. `text` is only asked for then.
    pub fn next(&mut self, text: impl FnOnce() -> Arc<str>) -> Option<Arc<Write>> {
        if !self.is_changed || self.sent.is_some() || self.has_conflict() {
            return None;
        }
        self.is_changed = false;
        let text = text();
        if text == self.disk && !self.overwrites {
            // The change was undone.
            return None;
        }
        let replaces = (!self.overwrites).then(|| self.disk.clone());
        let write = Arc::new(Write { root: self.root.clone(), path: self.path.clone(), text, replaces });
        self.sent = Some(write.clone());
        Some(write)
    }

    /// The server answered. Returns whether the file should be read again, to see what it has.
    pub fn finish(&mut self, write: &Arc<Write>, result: &Result<(), Problem>) -> bool {
        if self.sent.as_ref().is_none_or(|sent| !Arc::ptr_eq(sent, write)) {
            return false;
        }
        self.sent = None;
        // What the user decided was about this one text.
        self.overwrites = false;
        match result {
            Ok(()) => {
                self.disk = write.text.clone();
                self.other = None;
                false
            }
            Err(problem) => {
                self.is_changed = true;
                *problem == Problem::Changed
            }
        }
    }

    /// The file was read again.
    pub fn read(&mut self, file: &File) -> News {
        if self.sent.is_some() || file.is_cut {
            // It may have been read before or after that arrived.
            return News::None;
        }
        if file.text == self.disk {
            self.other = None;
            return News::None;
        }
        if self.is_changed {
            self.other = Some(file.text.clone());
            return News::Conflict;
        }
        self.disk = file.text.clone();
        News::Text(file.text.clone())
    }

    /// Writes the user's text over the other one.
    pub fn overwrite(&mut self) {
        self.overwrites = true;
        self.is_changed = true;
    }

    /// Gives up the user's text. Returns the other one.
    pub fn give_up(&mut self) -> Option<Arc<str>> {
        let other = self.other.take()?;
        self.is_changed = false;
        self.disk = other.clone();
        Some(other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saver() -> Saver {
        Saver::new("/p".into(), "a".into(), "one".into())
    }

    fn file(text: &str) -> File {
        File { text: text.into(), size: text.len() as u64, is_cut: false, is_read_only: false }
    }

    #[test]
    fn one_text_goes_after_the_other() {
        let mut saver = saver();
        assert_eq!(saver.next(|| unreachable!()), None);
        saver.change();
        let first = saver.next(|| "two".into()).unwrap();
        assert_eq!((&*first.text, first.replaces.as_deref()), ("two", Some("one")));
        saver.change();
        assert_eq!(saver.next(|| unreachable!()), None, "the first one is on its way");
        assert!(!saver.finish(&first, &Ok(())) && saver.is_pending());
        let second = saver.next(|| "three".into()).unwrap();
        assert_eq!(second.replaces.as_deref(), Some("two"));
        saver.finish(&first, &Err(Problem::Failed));
        assert!(saver.is_pending(), "that was answered before");
        saver.finish(&second, &Ok(()));
        assert!(!saver.is_pending());
        saver.change();
        assert_eq!(saver.next(|| "three".into()), None, "nothing is different");
    }

    #[test]
    fn what_failed_is_sent_again() {
        let mut saver = saver();
        saver.change();
        let write = saver.next(|| "two".into()).unwrap();
        assert!(!saver.finish(&write, &Err(Problem::Failed)));
        assert!(saver.next(|| "two".into()).is_some());
    }

    #[test]
    fn a_change_on_disk_shows_unless_the_user_writes() {
        let mut saver = saver();
        assert_eq!(saver.read(&file("one")), News::None);
        assert_eq!(saver.read(&file("two")), News::Text("two".into()));
        saver.change();
        assert_eq!(saver.read(&file("two")), News::None);
        assert_eq!(saver.read(&file("other")), News::Conflict);
        assert!(saver.has_conflict());
        assert_eq!(saver.next(|| "mine".into()), None);
        assert_eq!(saver.give_up().as_deref(), Some("other"));
        assert!(!saver.has_conflict() && !saver.is_pending());
    }

    #[test]
    fn the_user_can_write_over_a_change() {
        let mut saver = saver();
        saver.change();
        let write = saver.next(|| "mine".into()).unwrap();
        assert_eq!(saver.read(&file("other")), News::None, "it is not clear yet which one is newer");
        assert!(saver.finish(&write, &Err(Problem::Changed)), "it has to be read again");
        assert_eq!(saver.read(&file("other")), News::Conflict);
        saver.overwrite();
        let write = saver.next(|| "mine".into()).unwrap();
        assert_eq!(write.replaces, None);
        saver.finish(&write, &Ok(()));
        assert!(!saver.has_conflict() && !saver.is_pending());
        assert_eq!(saver.read(&file("mine")), News::None);
    }
}
