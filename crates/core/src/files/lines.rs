//! Where the lines of a long text begin, and how they break. After a change, only the lines that it
//! was in are measured again.

use std::ops::Range;

/// How one line is laid out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Measure {
    /// Where in the line the next rows begin, if it does not fit in one.
    pub breaks: Box<[usize]>,
    /// How wide its widest row is.
    pub width: f32,
}

#[derive(Clone, Debug)]
struct Line {
    start: usize,
    /// Without the line end.
    len: usize,
    /// How many rows are above it.
    row: usize,
    measure: Measure,
}

impl Line {
    fn rows(&self) -> usize {
        self.measure.breaks.len() + 1
    }
}

/// What shows next to each other on the screen: a line, or a part of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Row {
    /// The line's number, from 0.
    pub line: usize,
    /// In the whole text, without the line end.
    pub range: Range<usize>,
    /// Whether the line begins here.
    pub is_first: bool,
    /// Whether it ends here.
    pub is_last: bool,
}

#[derive(Clone, Debug)]
pub struct Lines(Vec<Line>);

impl Lines {
    pub fn new(text: &str, measure: &mut dyn FnMut(&str) -> Measure) -> Self {
        let mut lines = Self(measured(text, 0, measure));
        lines.settle(0);
        lines
    }

    /// Follows a change: `added` bytes took the place of `removed`, which led to `text`.
    pub fn change(
        &mut self,
        text: &str,
        removed: &Range<usize>,
        added: usize,
        measure: &mut dyn FnMut(&str) -> Measure,
    ) {
        let (first, last) = (self.line_of(removed.start), self.line_of(removed.end));
        let start = self.0[first].start;
        let after = removed.start + added;
        let end = text[after..].find('\n').map_or(text.len(), |end| after + end);
        let new = measured(&text[start..end], start, measure);
        let settled = first + new.len();
        self.0.splice(first..=last, new);
        for line in &mut self.0[settled..] {
            line.start = line.start + added - removed.len();
        }
        self.settle(first);
    }

    /// Counts the rows again, from a line on.
    fn settle(&mut self, from: usize) {
        let mut row = from.checked_sub(1).map_or(0, |before| self.0[before].row + self.0[before].rows());
        for line in &mut self.0[from..] {
            line.row = row;
            row += line.rows();
        }
    }

    /// How many lines there are. An empty text has one.
    pub fn count(&self) -> usize {
        self.0.len()
    }

    pub fn rows(&self) -> usize {
        self.0.last().map_or(0, |line| line.row + line.rows())
    }

    /// How wide the widest row is.
    pub fn width(&self) -> f32 {
        self.0.iter().map(|line| line.measure.width).fold(0., f32::max)
    }

    /// The line that a place in the text is in.
    pub fn line_of(&self, place: usize) -> usize {
        self.0.partition_point(|line| line.start <= place).saturating_sub(1)
    }

    /// The first row of a line. Behind the last line, it is that one's.
    pub fn first_row(&self, line: usize) -> usize {
        self.0.get(line).or(self.0.last()).map_or(0, |line| line.row)
    }

    /// Where a line begins in the text.
    pub fn start(&self, line: usize) -> usize {
        self.0.get(line).or(self.0.last()).map_or(0, |line| line.start)
    }

    /// Behind the last row, it is that one.
    pub fn row(&self, row: usize) -> Row {
        let index = self.0.partition_point(|line| line.row <= row).saturating_sub(1);
        let line = &self.0[index];
        let (breaks, part) = (&line.measure.breaks, (row - line.row).min(line.rows() - 1));
        let start = part.checked_sub(1).map_or(0, |before| breaks[before]);
        let end = breaks.get(part).copied().unwrap_or(line.len);
        Row {
            line: index,
            range: line.start + start..line.start + end,
            is_first: part == 0,
            is_last: part == breaks.len(),
        }
    }

    /// The row with a place in the text. Between two rows of a line, it is the lower one.
    pub fn row_of(&self, place: usize) -> usize {
        let line = &self.0[self.line_of(place)];
        line.row + line.measure.breaks.partition_point(|start| line.start + start <= place)
    }
}

fn measured(text: &str, start: usize, measure: &mut dyn FnMut(&str) -> Measure) -> Vec<Line> {
    let mut start = start;
    let lines = text.split('\n').map(|line| {
        let at = start;
        start += line.len() + 1;
        Line { start: at, len: line.len(), row: 0, measure: measure(line) }
    });
    lines.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Breaks after every four letters.
    fn four(line: &str) -> Measure {
        let breaks = (1..line.len().div_ceil(4)).map(|row| row * 4).collect();
        Measure { breaks, width: line.len().min(4) as f32 }
    }

    fn shown(lines: &Lines, text: &str) -> Vec<String> {
        (0..lines.rows()).map(|row| text[lines.row(row).range].to_owned()).collect()
    }

    #[test]
    fn long_lines_take_several_rows() {
        let text = "abcdefghij\n\nxy";
        let lines = Lines::new(text, &mut four);
        assert_eq!(shown(&lines, text), ["abcd", "efgh", "ij", "", "xy"]);
        assert_eq!((lines.count(), lines.width()), (3, 4.));
        assert_eq!(lines.row(1), Row { line: 0, range: 4..8, is_first: false, is_last: false });
        assert_eq!(lines.row(99), Row { line: 2, range: 12..14, is_first: true, is_last: true });
        assert_eq!([0, 3, 4, 10, 11, 12, 14].map(|place| lines.row_of(place)), [0, 0, 1, 2, 3, 4, 4]);
        assert_eq!((lines.first_row(2), lines.first_row(9), lines.start(1)), (4, 4, 11));
        assert_eq!(Lines::new("", &mut four).rows(), 1);
    }

    #[test]
    fn a_change_leads_to_the_same_as_starting_over() {
        let text = "first line\nsecond\n\nthe fourth one\nlast";
        let places: Vec<usize> = (0..=text.len()).step_by(3).collect();
        for &from in &places {
            for &to in places.iter().filter(|to| **to >= from) {
                for added in ["", "x", "\n", "one\ntwo and more\n"] {
                    let mut lines = Lines::new(text, &mut four);
                    let mut changed = text.to_owned();
                    changed.replace_range(from..to, added);
                    lines.change(&changed, &(from..to), added.len(), &mut four);
                    let anew = Lines::new(&changed, &mut four);
                    assert_eq!(lines.rows(), anew.rows(), "{from}..{to} {added:?}");
                    for row in 0..anew.rows() {
                        assert_eq!(lines.row(row), anew.row(row), "{from}..{to} {added:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn only_changed_lines_are_measured() {
        let text = "a\nb\nc\nd";
        let mut lines = Lines::new(text, &mut four);
        let mut seen = Vec::new();
        lines.change("a\nbxyzuv\nc\nd", &(3..3), 5, &mut |line| {
            seen.push(line.to_owned());
            four(line)
        });
        assert_eq!(seen, ["bxyzuv"]);
        assert_eq!(lines.rows(), 5);
    }
}
