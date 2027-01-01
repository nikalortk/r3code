//! Terminals: what they show, what keys mean to them, and how a thread arranges them. The programs
//! in them run on the server.

pub mod input;
pub mod panels;
pub mod screen;

use std::sync::Arc;

use serde::{Deserialize, Serialize};

use crate::model::Id;

/// The most that the server takes.
const MOST: Grid = Grid { cols: 1000, rows: 500 };

/// Names one terminal of a thread.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub thread: Id,
    pub terminal: Id,
}

/// Where a terminal starts if it isn't running yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Launch {
    /// The folder of the thread's project.
    pub project: Arc<str>,
    /// The thread's own worktree, if it has one.
    pub worktree: Option<Arc<str>>,
}

impl Launch {
    pub fn folder(&self) -> &Arc<str> {
        self.worktree.as_ref().unwrap_or(&self.project)
    }
}

/// How many characters fit in a terminal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub struct Grid {
    pub cols: u16,
    pub rows: u16,
}

impl Grid {
    /// What fits into a space, in which each character takes `cell`.
    pub fn of((width, height): (f32, f32), cell: (f32, f32)) -> Self {
        // A conversion to a smaller type stops at its limits.
        let fitting = |space: f32, one: f32, most: u16| ((space / one) as u16).clamp(1, most);
        Self { cols: fitting(width, cell.0, MOST.cols), rows: fitting(height, cell.1, MOST.rows) }
    }

    /// What fits into both.
    pub fn within(self, other: Self) -> Self {
        Self { cols: self.cols.min(other.cols), rows: self.rows.min(other.rows) }
    }
}

/// A terminal that the server knows.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    #[serde(rename = "threadId")]
    pub thread: Id,
    #[serde(rename = "terminalId")]
    pub terminal: Id,
    pub status: Status,
    /// What runs in it, or its name while nothing does.
    pub label: Arc<str>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Starting,
    Running,
    Exited,
    #[default]
    #[serde(other)]
    Error,
}

/// The number in a terminal's name, such as 2 in "term-2".
fn number(terminal: &str) -> Option<&str> {
    let rest = terminal.strip_prefix("term-").or_else(|| terminal.strip_prefix("terminal-"))?;
    let number = rest.split('-').next()?;
    (!number.is_empty() && number.bytes().all(|byte| byte.is_ascii_digit())).then_some(number)
}

/// What a terminal is called as long as nothing runs in it.
pub fn name(terminal: &str) -> String {
    number(terminal).map_or_else(|| terminal.to_owned(), |number| format!("Terminal {number}"))
}

/// The first name that none of these terminals has.
pub fn free_id<'a>(known: impl Iterator<Item = &'a str>) -> Id {
    let known: Vec<_> = known.filter_map(number).collect();
    let is_free = |number: &String| !known.contains(&number.as_str());
    let number = (1..).map(|number: usize| number.to_string()).find(is_free).unwrap_or_default();
    format!("term-{number}").into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminals_are_numbered() {
        assert_eq!(name("term-3"), "Terminal 3");
        assert_eq!(name("terminal-12-0aa"), "Terminal 12");
        assert_eq!(name("dev server"), "dev server");
        assert_eq!(&*free_id([].into_iter()), "term-1");
        assert_eq!(&*free_id(["term-1", "term-3", "x"].into_iter()), "term-2");
    }

    #[test]
    fn a_grid_fits_into_its_space() {
        assert_eq!(Grid::of((100., 50.), (7., 16.)), Grid { cols: 14, rows: 3 });
        assert_eq!(Grid::of((-5., 3.), (7., 16.)), Grid { cols: 1, rows: 1 });
        assert_eq!(Grid::of((1e9, 1e9), (7., 16.)), MOST);
        assert_eq!(Grid { cols: 9, rows: 2 }.within(Grid { cols: 4, rows: 5 }), Grid { cols: 4, rows: 2 });
    }
}
