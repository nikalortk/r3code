//! Everything in R3 Code that does not draw: the T3 Code protocol, client and update rules, the
//! rules that turn a thread into timeline rows, and Markdown.

pub mod add_project;
pub mod attachment;
pub mod client;
mod color_scheme;
pub mod draft;
pub mod drawing;
pub mod edit;
pub mod excerpt;
pub mod file_link;
pub mod files;
pub mod forge;
pub mod groups;
pub mod highlight;
pub mod history;
mod html;
pub mod markdown;
pub mod model;
pub mod models;
pub mod preferences;
pub mod prompt;
pub mod prompt_link;
pub mod pull_request;
pub mod raster;
pub mod search;
pub mod shell;
pub mod side_chat;
pub mod sidebar;
pub mod terminal;
pub mod theme;
pub mod thread;
pub mod time;
pub mod timeline;
pub mod usage;
pub mod wire;

/// The version of T3 Code's orchestration protocol this app speaks.
pub const PROTOCOL_VERSION: u32 = 2;
