//! How far the lines of a file are moved in.

use std::ops::Range;

/// What a file moves its lines in by: a tab, or some spaces.
pub fn unit(text: &str) -> &'static str {
    const SPACES: &str = "        ";
    /// The beginning says enough about the rest.
    const LINES: usize = 1000;
    let mut least = usize::MAX;
    for line in text.lines().take(LINES).filter(|line| !line.trim().is_empty()) {
        if line.starts_with('\t') {
            return "\t";
        }
        let spaces = line.len() - line.trim_start_matches(' ').len();
        // A single space is in front of the lines of a comment.
        if spaces > 1 {
            least = least.min(spaces);
        }
    }
    if least == usize::MAX { &SPACES[..4] } else { &SPACES[..least.min(SPACES.len())] }
}

/// What a new line begins with, if it is made at the end of this text.
pub fn of_next_line(before: &str) -> &str {
    let line = &before[before.rfind('\n').map_or(0, |end| end + 1)..];
    &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
}

/// The lines that a selection is in. One that ends where a line begins leaves that line out.
pub fn lines(text: &str, selected: &Range<usize>) -> Range<usize> {
    let start = text[..selected.start].rfind('\n').map_or(0, |end| end + 1);
    let last = if selected.end > selected.start && text[..selected.end].ends_with('\n') {
        selected.end - 1
    } else {
        selected.end
    };
    start..text[last..].find('\n').map_or(text.len(), |end| last + end)
}

/// Moves lines in, except for empty ones.
pub fn more(lines: &str, unit: &str) -> String {
    let moved = lines.split('\n').map(|line| if line.is_empty() { String::new() } else { format!("{unit}{line}") });
    moved.collect::<Vec<_>>().join("\n")
}

/// Moves lines out, by as much as they have of the unit.
pub fn less(lines: &str, unit: &str) -> String {
    let out = |line: &str| {
        let width = if unit == "\t" { super::tabs::STOP } else { unit.len() };
        let spaces = line.bytes().take(width).take_while(|byte| *byte == b' ').count();
        line.strip_prefix('\t').unwrap_or(&line[spaces..]).to_owned()
    };
    lines.split('\n').map(out).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_say_how_they_move_lines_in() {
        assert_eq!(unit("a\n  b\n    c"), "  ");
        assert_eq!(unit("a {\n\tb\n}"), "\t");
        assert_eq!(unit("/**\n * a\n */\nfn a() {\n    b\n}"), "    ");
        assert_eq!(unit(""), "    ");
    }

    #[test]
    fn new_lines_begin_like_the_one_before() {
        assert_eq!(of_next_line("a\n  \tb"), "  \t");
        assert_eq!(of_next_line("a\n"), "");
    }

    #[test]
    fn selected_lines_move_together() {
        let text = "one\n  two\n\nthree";
        assert_eq!(lines(text, &(1..5)), 0..9);
        assert_eq!(lines(text, &(1..4)), 0..3, "nothing of the second line is selected");
        assert_eq!(lines(text, &(4..4)), 4..9);
        assert_eq!(more("one\n\ntwo", "  "), "  one\n\n  two");
        assert_eq!(less("    one\n two\n\tthree\nfour", "  "), "  one\ntwo\nthree\nfour");
        assert_eq!(less("     one", "\t"), " one");
    }
}
