//! Turns a thread into the rows its timeline shows, by the rules T3 Code's own clients follow.

pub mod agent;
mod command;
pub mod detail;
pub mod entry;
pub mod event;
mod question;
mod replies;
pub mod rows;
mod summary;
mod t3;
mod t3_table;
mod turns;
pub mod work;

pub use self::{
    agent::Agent,
    entry::{Author, IdleCompaction, Page, Prompt, Reply},
    question::Answered,
    rows::{Compaction, Group, Kind, Live, Open, Place, Row, RowId, Same, Timeline, Toggle},
    work::{ViewedImage, Work},
};

/// What a work-log line shows in front.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Icon {
    Bot,
    Brain,
    Browser,
    Check,
    ListTodo,
    CircleAlert,
    Computer,
    Code,
    Device,
    Eye,
    Globe,
    Hammer,
    MessageCircle,
    Search,
    SquarePen,
    Terminal,
    PullRequest,
    T3,
    Wrench,
    X,
    Zap,
}
