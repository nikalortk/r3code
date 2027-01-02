//! Tabs in code, which reach up to the next stop. Fonts know nothing of that, so spaces stand in
//! for them on the screen.

use std::{borrow::Cow, ops::Range};

/// Tabs end at columns that are multiples of this, as in code blocks.
pub const STOP: usize = 4;

/// A line as it shows, and where each of its places is there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Spread<'a> {
    pub text: Cow<'a, str>,
    /// Where tabs begin in the line, where they begin on the screen, and how many spaces they are.
    tabs: Vec<(usize, usize, usize)>,
}

impl<'a> Spread<'a> {
    pub fn new(line: &'a str) -> Self {
        if !line.contains('\t') {
            return Self { text: line.into(), tabs: Vec::new() };
        }
        let mut text = String::with_capacity(line.len() + STOP * 4);
        let (mut tabs, mut column) = (Vec::new(), 0);
        for (place, character) in line.char_indices() {
            if character == '\t' {
                let count = STOP - column % STOP;
                tabs.push((place, text.len(), count));
                text.extend(std::iter::repeat_n(' ', count));
                column += count;
            } else {
                text.push(character);
                column += 1;
            }
        }
        Self { text: text.into(), tabs }
    }

    /// Where a place in the line is on the screen.
    pub fn shown(&self, place: usize) -> usize {
        let before = self.tabs.partition_point(|(tab, ..)| *tab < place);
        match before.checked_sub(1).map(|last| self.tabs[last]) {
            Some((tab, shown, count)) => place - tab - 1 + shown + count,
            None => place,
        }
    }

    /// The place in the line that is closest to one on the screen.
    pub fn place(&self, shown: usize) -> usize {
        let before = self.tabs.partition_point(|(_, start, _)| *start < shown);
        match before.checked_sub(1).map(|last| self.tabs[last]) {
            Some((tab, start, count)) if shown < start + count => tab + usize::from(2 * (shown - start) >= count),
            Some((tab, start, count)) => tab + 1 + shown - start - count,
            None => shown,
        }
    }

    pub fn range(&self, range: &Range<usize>) -> Range<usize> {
        self.shown(range.start)..self.shown(range.end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tabs_reach_up_to_the_next_stop() {
        let spread = Spread::new("\ta\té\tb");
        assert_eq!(spread.text, "    a   é   b");
        let places = [0, 1, 2, 3, 5, 6, 7];
        let shown = [0, 4, 5, 8, 10, 13, 14];
        assert_eq!(places.map(|place| spread.shown(place)), shown);
        assert_eq!(shown.map(|shown| spread.place(shown)), places);
        assert_eq!([1, 2, 3].map(|shown| spread.place(shown)), [0, 1, 1], "the closer end of the tab");
        assert_eq!(spread.range(&(1..3)), 4..8);
    }

    #[test]
    fn lines_without_tabs_stay_as_they_are() {
        let spread = Spread::new("a b");
        assert!(matches!(spread.text, Cow::Borrowed("a b")));
        assert_eq!((spread.shown(2), spread.place(3)), (2, 3));
    }
}
