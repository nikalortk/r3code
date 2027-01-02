//! A text that is being written, with its selection and what can be undone.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

/// Changes that follow each other faster than this are undone together.
const PAUSE: Duration = Duration::from_millis(500);

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Selection {
    /// Where it began.
    pub anchor: usize,
    /// Where the caret is.
    pub head: usize,
}

impl Selection {
    pub fn at(place: usize) -> Self {
        Self { anchor: place, head: place }
    }

    pub fn is_empty(self) -> bool {
        self.anchor == self.head
    }

    pub fn range(self) -> Range<usize> {
        self.anchor.min(self.head)..self.anchor.max(self.head)
    }
}

/// How far to go from one place in the text to another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Character,
    Word,
    /// Up to the end of the text.
    All,
}

/// What undoing a change did to the text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Edited {
    pub removed: Range<usize>,
    /// How many bytes took its place.
    pub added: usize,
}

struct Change {
    at: usize,
    removed: String,
    inserted: String,
    /// What was selected before.
    before: Selection,
    changed_at: Instant,
}

impl Change {
    /// Takes in a change that goes on where this one ended.
    fn extend(&mut self, next: &Self) -> bool {
        if next.changed_at.duration_since(self.changed_at) > PAUSE {
            return false;
        }
        let end = self.at + self.inserted.len();
        if !self.inserted.is_empty() && next.at >= self.at && next.at + next.removed.len() == end {
            self.inserted.truncate(next.at - self.at);
            self.inserted += &next.inserted;
        } else if self.inserted.is_empty() && next.inserted.is_empty() && next.at + next.removed.len() == self.at {
            self.removed.insert_str(0, &next.removed);
            self.at = next.at;
        } else if self.inserted.is_empty() && next.inserted.is_empty() && next.at == self.at {
            self.removed += &next.removed;
        } else {
            return false;
        }
        self.changed_at = next.changed_at;
        true
    }
}

/// The word around a place in a text, or the space or sign there.
pub fn word_at(text: &str, place: usize) -> Range<usize> {
    let line = line_at(text, place);
    let mut words = text[line.clone()].split_word_bound_indices().map(|(start, word)| {
        let start = line.start + start;
        start..start + word.len()
    });
    words.find(|word| place < word.end).unwrap_or(line.end..line.end)
}

/// The line around a place in a text, without its end.
pub fn line_at(text: &str, place: usize) -> Range<usize> {
    let start = text[..place].rfind('\n').map_or(0, |end| end + 1);
    let end = text[place..].find('\n').map_or(text.len(), |end| place + end);
    start..end
}

#[derive(Default)]
pub struct Draft {
    text: String,
    selection: Selection,
    /// What an input method is still putting together.
    marked: Option<Range<usize>>,
    undone: Vec<Change>,
    done: Vec<Change>,
}

impl Draft {
    /// Goes on with a text that is already there.
    pub fn new(text: String) -> Self {
        Self { text, ..Self::default() }
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Whether there is nothing to send.
    pub fn is_blank(&self) -> bool {
        self.text.trim().is_empty()
    }

    pub fn selection(&self) -> Selection {
        self.selection
    }

    pub fn selected(&self) -> &str {
        &self.text[self.selection.range()]
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn select(&mut self, selection: Selection) {
        let inside = |place: usize| self.text.floor_char_boundary(place);
        self.selection = Selection { anchor: inside(selection.anchor), head: inside(selection.head) };
    }

    /// Puts something else in the place of a part of the text, and the caret behind it.
    pub fn replace(&mut self, range: Range<usize>, with: &str, now: Instant) {
        self.marked = None;
        if range.is_empty() && with.is_empty() {
            return;
        }
        let removed = self.text[range.clone()].to_owned();
        let change =
            Change { at: range.start, removed, inserted: with.to_owned(), before: self.selection, changed_at: now };
        self.text.replace_range(range.clone(), with);
        self.selection = Selection::at(range.start + with.len());
        self.undone.clear();
        if !self.done.last_mut().is_some_and(|last| last.extend(&change)) {
            self.done.push(change);
        }
    }

    /// Like [`Draft::replace`], but for text that will change again.
    pub fn replace_and_mark(&mut self, range: Range<usize>, with: &str, now: Instant) {
        let start = range.start;
        self.replace(range, with, now);
        self.marked = (!with.is_empty()).then(|| start..start + with.len());
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Takes the last change back, if there is one.
    pub fn undo(&mut self) -> Option<Edited> {
        let change = self.done.pop()?;
        self.marked = None;
        let edited = Edited { removed: change.at..change.at + change.inserted.len(), added: change.removed.len() };
        self.text.replace_range(edited.removed.clone(), &change.removed);
        self.selection = change.before;
        self.undone.push(change);
        Some(edited)
    }

    pub fn redo(&mut self) -> Option<Edited> {
        let change = self.undone.pop()?;
        self.marked = None;
        let edited = Edited { removed: change.at..change.at + change.removed.len(), added: change.inserted.len() };
        self.text.replace_range(edited.removed.clone(), &change.inserted);
        self.selection = Selection::at(change.at + change.inserted.len());
        self.done.push(change);
        Some(edited)
    }

    /// Where a step towards the start ends.
    pub fn before(&self, place: usize, step: Step) -> usize {
        match step {
            Step::Character => GraphemeCursor::new(place, self.text.len(), true)
                .prev_boundary(&self.text, 0)
                .ok()
                .flatten()
                .unwrap_or(0),
            Step::Word => {
                let mut words = self.text[..place].split_word_bound_indices().rev();
                words.find(|(_, word)| is_word(word)).map_or(0, |(start, _)| start)
            }
            Step::All => 0,
        }
    }

    /// Where a step towards the end ends.
    pub fn after(&self, place: usize, step: Step) -> usize {
        let end = self.text.len();
        match step {
            Step::Character => {
                GraphemeCursor::new(place, end, true).next_boundary(&self.text, 0).ok().flatten().unwrap_or(end)
            }
            Step::Word => {
                let mut words = self.text[place..].split_word_bound_indices();
                words.find(|(_, word)| is_word(word)).map_or(end, |(start, word)| place + start + word.len())
            }
            Step::All => end,
        }
    }

    /// The word around a place, or the space or sign there.
    pub fn word_at(&self, place: usize) -> Range<usize> {
        word_at(&self.text, place)
    }

    /// The line around a place, without its end.
    pub fn line_at(&self, place: usize) -> Range<usize> {
        line_at(&self.text, place)
    }

    /// Operating systems count in UTF-16.
    pub fn to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let count = |place: usize| self.text[..place].encode_utf16().count();
        count(range.start)..count(range.end)
    }

    pub fn from_utf16(&self, range: &Range<usize>) -> Range<usize> {
        let find = |units: usize| {
            let mut counted = 0;
            let mut chars = self.text.char_indices();
            chars
                .find(|(_, char)| {
                    counted += char.len_utf16();
                    counted > units
                })
                .map_or(self.text.len(), |(start, _)| start)
        };
        find(range.start)..find(range.end)
    }
}

fn is_word(text: &str) -> bool {
    text.starts_with(|first: char| first.is_alphanumeric() || first == '_')
}

#[cfg(test)]
mod tests {
    use super::*;

    fn written(text: &str) -> Draft {
        let mut draft = Draft::default();
        draft.replace(0..0, text, Instant::now());
        draft
    }

    /// Writes at the caret, or over what is selected.
    fn write(draft: &mut Draft, text: &str, at: Instant) {
        draft.replace(draft.selection().range(), text, at);
    }

    #[test]
    fn text_goes_where_the_caret_is() {
        let now = Instant::now();
        let mut draft = written("one three");
        draft.select(Selection::at(4));
        write(&mut draft, "two ", now);
        assert_eq!((draft.text(), draft.selection()), ("one two three", Selection::at(8)));
        draft.select(Selection { anchor: 7, head: 3 });
        assert_eq!(draft.selected(), " two");
        write(&mut draft, ",", now);
        assert_eq!((draft.text(), draft.selection()), ("one, three", Selection::at(4)));
        // Not in the middle of a character, and not behind the end.
        draft.select(Selection { anchor: 2, head: 99 });
        assert_eq!(draft.selection().range(), 2..10);
        assert!(!draft.is_blank());
        assert!(written(" \n ").is_blank());
    }

    #[test]
    fn what_is_typed_without_a_pause_is_undone_together() {
        let start = Instant::now();
        let mut draft = Draft::default();
        for (index, letter) in ["f", "i", "r", "s", "t"].into_iter().enumerate() {
            write(&mut draft, letter, start + Duration::from_millis(100 * index as u64));
        }
        let later = start + Duration::from_secs(5);
        write(&mut draft, " s", later);
        // A typo that is corrected at once belongs to it.
        draft.replace(6..7, "", later);
        write(&mut draft, "second", later);
        assert_eq!(draft.text(), "first second");
        assert_eq!(draft.undo(), Some(Edited { removed: 5..12, added: 0 }));
        assert_eq!((draft.text(), draft.selection()), ("first", Selection::at(5)));
        assert!(draft.undo().is_some() && draft.undo().is_none());
        assert_eq!(draft.text(), "");
        assert_eq!(draft.redo(), Some(Edited { removed: 0..0, added: 5 }));
        assert!(draft.redo().is_some() && draft.redo().is_none());
        assert_eq!((draft.text(), draft.selection()), ("first second", Selection::at(12)));
        // Something new takes the place of what was undone.
        draft.undo();
        write(&mut draft, "!", later);
        assert_eq!(draft.redo(), None);
        assert_eq!(draft.text(), "first!");
    }

    #[test]
    fn what_is_deleted_comes_back() {
        let start = Instant::now();
        let mut draft = written("abcdef");
        let later = start + Duration::from_secs(5);
        draft.select(Selection::at(4));
        draft.replace(3..4, "", later);
        draft.replace(2..3, "", later);
        // Forward from there.
        draft.replace(2..3, "", later);
        assert_eq!(draft.text(), "abf");
        assert_eq!(draft.undo(), Some(Edited { removed: 2..2, added: 3 }));
        assert_eq!((draft.text(), draft.selection()), ("abcdef", Selection::at(4)));
        draft.redo();
        assert_eq!((draft.text(), draft.selection()), ("abf", Selection::at(2)));
    }

    #[test]
    fn composed_text_is_replaced_until_it_is_done() {
        let now = Instant::now();
        let mut draft = written("a ");
        let later = now + Duration::from_secs(5);
        draft.replace_and_mark(2..2, "n", later);
        assert_eq!(draft.marked(), Some(2..3));
        draft.replace_and_mark(2..3, "に", later);
        assert_eq!((draft.text(), draft.marked()), ("a に", Some(2..5)));
        draft.replace(2..5, "日本", later);
        assert_eq!((draft.text(), draft.marked()), ("a 日本", None));
        draft.undo();
        assert_eq!(draft.text(), "a ");
    }

    #[test]
    fn steps_end_at_characters_words_and_lines() {
        let draft = written("Fix e\u{301}tude_2, ok?\n\n👩‍🚀 go");
        // An accent belongs to its letter, and an astronaut is one character.
        assert_eq!((draft.after(4, Step::Character), draft.before(7, Step::Character)), (7, 4));
        let astronaut = draft.text().find('👩').unwrap();
        let behind = astronaut + "👩‍🚀".len();
        assert_eq!(
            (draft.after(astronaut, Step::Character), draft.before(behind, Step::Character)),
            (behind, astronaut)
        );
        assert_eq!(
            (draft.before(0, Step::Character), draft.after(draft.text().len(), Step::Character)),
            (0, draft.text().len())
        );

        let word = |range: Range<usize>| &draft.text()[range];
        assert_eq!(word(3..draft.after(3, Step::Word)), " e\u{301}tude_2");
        assert_eq!(word(draft.before(17, Step::Word)..17), "ok");
        assert_eq!(draft.before(2, Step::Word), 0);
        assert_eq!(draft.after(draft.text().len(), Step::Word), draft.text().len());
        assert_eq!((draft.before(9, Step::All), draft.after(9, Step::All)), (0, draft.text().len()));

        assert_eq!(word(draft.word_at(5)), "e\u{301}tude_2");
        assert_eq!(word(draft.word_at(3)), " ");
        assert_eq!(word(draft.line_at(5)), "Fix e\u{301}tude_2, ok?");
        // There is nothing on the second line, and nothing behind the last word.
        assert_eq!(word(draft.line_at(astronaut - 1)), "");
        assert_eq!(draft.word_at(draft.text().len()), draft.text().len()..draft.text().len());
    }

    #[test]
    fn places_are_also_counted_in_utf_16() {
        let draft = written("aé😀z");
        for (bytes, units) in [(0..1, 0..1), (1..3, 1..2), (3..7, 2..4), (7..8, 4..5), (8..8, 5..5)] {
            assert_eq!(draft.to_utf16(&bytes), units);
            assert_eq!(draft.from_utf16(&units), bytes);
        }
        assert_eq!(draft.from_utf16(&(3..99)), 3..8);
    }
}
