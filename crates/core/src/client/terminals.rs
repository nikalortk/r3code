//! Terminals on the server: what they write, and what is written to them.

use std::{collections::VecDeque, sync::Arc};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::{
    model::{Id, nullable},
    terminal::{Grid, Key, Launch, Summary},
};

/// The history that T3 Code asks for.
const MOST_HISTORY: u32 = 512 * 1024;
/// The server takes this many UTF-16 units at once.
const LONGEST_WRITE: usize = 65_536;

/// What the interface wants of a terminal.
#[derive(Clone, Debug)]
pub enum TerminalCommand {
    /// Shows a terminal, and starts it if it isn't running.
    Open {
        launch: Launch,
        grid: Grid,
    },
    /// Does not need its output for now, but goes on where it was later.
    Leave,
    /// Does not need it any more. It keeps running.
    Forget,
    /// `is_reply` is for what the terminal itself answers.
    Write {
        text: String,
        is_reply: bool,
    },
    Resize(Grid),
    /// Stops it for good.
    Close,
}

/// What happened in a terminal.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalEvent {
    /// This is everything it shows. What it showed before is gone.
    Replaced(String),
    Output(String),
    /// Programs in it write for this size. Others can have it open, too.
    Resized(Grid),
    /// Its program has ended.
    Ended,
    /// Something did not work.
    Problem(String),
}

struct Writing {
    text: String,
    is_reply: bool,
}

struct Terminal {
    launch: Launch,
    /// What the interface has room for.
    grid: Grid,
    /// What the server was told.
    sent_grid: Option<Grid>,
    is_open: bool,
    /// Whether the server has answered since the last connection.
    is_attached: bool,
    /// Whether the server has ever answered.
    is_known: bool,
    sequence: Option<u64>,
    generation: Option<Arc<str>>,
    /// What is still to be sent. Only one piece is on its way at a time, so they stay in order.
    writes: VecDeque<Writing>,
    is_writing: bool,
    is_resizing: bool,
}

/// What to ask the server for next.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(super) enum Next {
    Attach,
    Write,
    Resize,
}

#[derive(Default)]
pub(super) struct Terminals {
    open: FxHashMap<Key, Terminal>,
    /// What the server says it has.
    listed: Vec<Summary>,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum ListEvent {
    Snapshot {
        terminals: Vec<Summary>,
    },
    Upsert {
        terminal: Summary,
    },
    #[serde(rename_all = "camelCase")]
    Remove {
        thread_id: Id,
        terminal_id: Id,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "lowercase")]
enum Event {
    Snapshot {
        snapshot: Snapshot,
    },
    Restarted {
        snapshot: Snapshot,
    },
    Output {
        data: String,
        #[serde(default)]
        sequence: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Cleared {
        #[serde(default)]
        pending_control_sequence: String,
    },
    Exited,
    Closed,
    Error {
        message: String,
    },
    Activity {
        #[serde(default)]
        cols: Option<u16>,
        #[serde(default)]
        rows: Option<u16>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Snapshot {
    #[serde(default, deserialize_with = "nullable")]
    status: crate::terminal::Status,
    history: String,
    #[serde(default)]
    sequence: Option<u64>,
    #[serde(default)]
    session_generation: Option<Arc<str>>,
    #[serde(default, deserialize_with = "nullable")]
    incremental: bool,
    #[serde(default)]
    cols: Option<u16>,
    #[serde(default)]
    rows: Option<u16>,
    #[serde(default)]
    error: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Attach<'a> {
    thread_id: &'a str,
    terminal_id: &'a str,
    cwd: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree_path: Option<&'a str>,
    cols: u16,
    rows: u16,
    env: Environment<'a>,
    max_history_bytes: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    after_sequence: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_generation: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    restart_if_not_running: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    resume: Option<bool>,
}

/// What programs in the terminal can read about the thread.
#[derive(Serialize)]
struct Environment<'a> {
    #[serde(rename = "T3CODE_PROJECT_ROOT")]
    project: &'a str,
    #[serde(rename = "T3CODE_WORKTREE_PATH", skip_serializing_if = "Option::is_none")]
    worktree: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Write<'a> {
    thread_id: &'a str,
    terminal_id: &'a str,
    data: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    reply: Option<bool>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Resize<'a> {
    thread_id: &'a str,
    terminal_id: &'a str,
    cols: u16,
    rows: u16,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Close<'a> {
    thread_id: &'a str,
    terminal_id: &'a str,
    delete_history: bool,
}

impl Terminals {
    pub fn is_open(&self, key: &Key) -> bool {
        self.open.get(key).is_some_and(|terminal| terminal.is_open)
    }

    /// Those to ask for again once there is a connection.
    pub fn opened(&self) -> Vec<Key> {
        self.open.iter().filter(|(_, terminal)| terminal.is_open).map(|(key, _)| key.clone()).collect()
    }

    pub fn open(&mut self, key: &Key, launch: Launch, grid: Grid) {
        let terminal = self.open.entry(key.clone()).or_insert_with(|| Terminal {
            launch: launch.clone(),
            grid,
            sent_grid: None,
            is_open: true,
            is_attached: false,
            is_known: false,
            sequence: None,
            generation: None,
            writes: VecDeque::new(),
            is_writing: false,
            is_resizing: false,
        });
        (terminal.launch, terminal.grid, terminal.is_open) = (launch, grid, true);
    }

    pub fn leave(&mut self, key: &Key) {
        if let Some(terminal) = self.open.get_mut(key) {
            (terminal.is_open, terminal.is_attached) = (false, false);
        }
    }

    pub fn forget(&mut self, key: &Key) {
        self.open.remove(key);
    }

    /// Nothing that was typed without a connection runs later, when nobody expects it any more.
    pub fn disconnected(&mut self) {
        for terminal in self.open.values_mut() {
            terminal.is_attached = false;
            (terminal.is_writing, terminal.is_resizing) = (false, false);
            terminal.writes.clear();
        }
    }

    /// Returns what there is to send.
    pub fn write(&mut self, key: &Key, text: String, is_reply: bool) -> Option<Next> {
        let terminal = self.open.get_mut(key).filter(|terminal| terminal.is_attached && !text.is_empty())?;
        match terminal.writes.back_mut().filter(|last| last.is_reply == is_reply) {
            Some(last) => last.text.push_str(&text),
            None => terminal.writes.push_back(Writing { text, is_reply }),
        }
        (!terminal.is_writing).then_some(Next::Write)
    }

    pub fn resize(&mut self, key: &Key, grid: Grid) -> Option<Next> {
        let terminal = self.open.get_mut(key)?;
        terminal.grid = grid;
        terminal.wants_resize().then_some(Next::Resize)
    }

    /// The server has taken something, or has refused to. What comes next?
    pub fn done(&mut self, key: &Key, what: Next) -> Option<Next> {
        let terminal = self.open.get_mut(key)?;
        match what {
            Next::Write => {
                terminal.is_writing = false;
                (!terminal.writes.is_empty()).then_some(what)
            }
            Next::Resize => {
                terminal.is_resizing = false;
                terminal.wants_resize().then_some(what)
            }
            Next::Attach => None,
        }
    }

    pub fn attach_request<'a>(&'a mut self, key: &'a Key) -> Option<Attach<'a>> {
        let terminal = self.open.get_mut(key).filter(|terminal| terminal.is_open)?;
        terminal.sent_grid = Some(terminal.grid);
        let (after_sequence, session_generation) = terminal.resume_point().unzip();
        let worktree = terminal.launch.worktree.as_deref();
        Some(Attach {
            thread_id: &key.thread,
            terminal_id: &key.terminal,
            cwd: terminal.launch.folder(),
            worktree_path: worktree,
            cols: terminal.grid.cols,
            rows: terminal.grid.rows,
            env: Environment { project: &terminal.launch.project, worktree },
            max_history_bytes: MOST_HISTORY,
            after_sequence,
            session_generation,
            restart_if_not_running: (!terminal.is_known).then_some(true),
            resume: terminal.is_known.then_some(true),
        })
    }

    pub fn write_request<'a>(&mut self, key: &'a Key) -> Option<Write<'a>> {
        let terminal = self.open.get_mut(key)?;
        let Writing { mut text, is_reply } = terminal.writes.pop_front()?;
        let rest = text.split_off(fitting(&text));
        if !rest.is_empty() {
            terminal.writes.push_front(Writing { text: rest, is_reply });
        }
        terminal.is_writing = true;
        let reply = is_reply.then_some(true);
        Some(Write { thread_id: &key.thread, terminal_id: &key.terminal, data: text, reply })
    }

    pub fn resize_request<'a>(&mut self, key: &'a Key) -> Option<Resize<'a>> {
        let terminal = self.open.get_mut(key)?;
        (terminal.sent_grid, terminal.is_resizing) = (Some(terminal.grid), true);
        let Grid { cols, rows } = terminal.grid;
        Some(Resize { thread_id: &key.thread, terminal_id: &key.terminal, cols, rows })
    }

    /// Reads what the server says about a terminal. Returns what that means for the interface, and
    /// what there is to send.
    pub fn apply(&mut self, key: &Key, raw: &str) -> (Vec<TerminalEvent>, Option<Next>) {
        let Some(terminal) = self.open.get_mut(key) else { return (Vec::new(), None) };
        let Ok(event) = serde_json::from_str::<Event>(raw) else { return (Vec::new(), None) };
        let resized = |cols: Option<u16>, rows: Option<u16>| {
            let grid = Grid { cols: cols?, rows: rows? };
            (grid.cols > 0 && grid.rows > 0).then_some(TerminalEvent::Resized(grid))
        };
        let events = match event {
            Event::Snapshot { snapshot } | Event::Restarted { snapshot } => {
                let resized = resized(snapshot.cols, snapshot.rows);
                let problem = snapshot.error.clone().map(TerminalEvent::Problem);
                let has_ended = snapshot.status == crate::terminal::Status::Exited;
                let ended = has_ended.then_some(TerminalEvent::Ended);
                let output = terminal.continue_with(snapshot);
                resized.into_iter().chain(output).chain(problem).chain(ended).collect()
            }
            Event::Output { data, sequence } => {
                if sequence.is_some() && sequence <= terminal.sequence {
                    return (Vec::new(), None);
                }
                terminal.sequence = sequence.or(terminal.sequence);
                vec![TerminalEvent::Output(data)]
            }
            Event::Cleared { pending_control_sequence } => {
                // The next snapshot has another name for the output that follows.
                (terminal.sequence, terminal.generation) = (None, None);
                vec![TerminalEvent::Replaced(pending_control_sequence)]
            }
            Event::Exited | Event::Closed => vec![TerminalEvent::Ended],
            Event::Error { message } => vec![TerminalEvent::Problem(message)],
            Event::Activity { cols, rows } => resized(cols, rows).into_iter().collect(),
            Event::Unknown => Vec::new(),
        };
        (events, terminal.wants_resize().then_some(Next::Resize))
    }

    /// Reads a change to the server's list, and returns the whole list if there was one.
    pub fn list(&mut self, raw: &str) -> Option<Arc<[Summary]>> {
        match serde_json::from_str(raw).ok()? {
            ListEvent::Snapshot { terminals } => self.listed = terminals,
            ListEvent::Upsert { terminal } => {
                let is_same =
                    |known: &&mut Summary| (&known.thread, &known.terminal) == (&terminal.thread, &terminal.terminal);
                match self.listed.iter_mut().find(is_same) {
                    // Most changes are only about when something was written last.
                    Some(known) if *known == terminal => return None,
                    Some(known) => *known = terminal,
                    None => self.listed.push(terminal),
                }
            }
            ListEvent::Remove { thread_id, terminal_id } => {
                self.listed.retain(|known| (&known.thread, &known.terminal) != (&thread_id, &terminal_id));
            }
            ListEvent::Unknown => return None,
        }
        Some(self.listed.as_slice().into())
    }
}

impl Terminal {
    /// Where the output goes on after a break.
    fn resume_point(&self) -> Option<(u64, &str)> {
        Some((self.sequence?, self.generation.as_deref()?))
    }

    fn wants_resize(&self) -> bool {
        self.is_attached && !self.is_resizing && self.sent_grid != Some(self.grid)
    }

    /// Takes over the server's state. It either goes on after what is known, or it is everything.
    fn continue_with(&mut self, snapshot: Snapshot) -> Option<TerminalEvent> {
        (self.is_attached, self.is_known) = (true, true);
        let is_next = snapshot.incremental
            && snapshot.session_generation.is_some()
            && snapshot.session_generation == self.generation;
        if !is_next {
            (self.sequence, self.generation) = (snapshot.sequence, snapshot.session_generation);
            return Some(TerminalEvent::Replaced(snapshot.history));
        }
        let is_known = snapshot.sequence.is_some() && snapshot.sequence <= self.sequence;
        self.sequence = self.sequence.max(snapshot.sequence);
        (!is_known && !snapshot.history.is_empty()).then_some(TerminalEvent::Output(snapshot.history))
    }
}

pub(super) fn close_request(key: &Key) -> Close<'_> {
    Close { thread_id: &key.thread, terminal_id: &key.terminal, delete_history: true }
}

/// How many bytes of a text the server takes at once.
fn fitting(text: &str) -> usize {
    if text.len() <= LONGEST_WRITE {
        return text.len();
    }
    let mut units = 0;
    let is_too_far = |(_, character): &(usize, char)| {
        units += character.len_utf16();
        units > LONGEST_WRITE
    };
    text.char_indices().find(is_too_far).map_or(text.len(), |(place, _)| place)
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const GRID: Grid = Grid { cols: 80, rows: 24 };

    fn key() -> Key {
        Key { thread: "t".into(), terminal: "term-1".into() }
    }

    fn launch() -> Launch {
        Launch { project: "/p".into(), worktree: Some("/w".into()) }
    }

    fn snapshot(history: &str, sequence: u64, extra: &Value) -> String {
        let mut snapshot =
            json!({ "status": "running", "history": history, "sequence": sequence, "sessionGeneration": "g" });
        snapshot.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        json!({ "type": "snapshot", "snapshot": snapshot }).to_string()
    }

    fn attached() -> Terminals {
        let mut terminals = Terminals::default();
        terminals.open(&key(), launch(), GRID);
        terminals.attach_request(&key()).unwrap();
        terminals.apply(&key(), &snapshot("$ ", 3, &json!({})));
        terminals
    }

    fn attach(terminals: &mut Terminals) -> Value {
        serde_json::to_value(terminals.attach_request(&key()).unwrap()).unwrap()
    }

    #[test]
    fn a_terminal_starts_in_the_thread_s_folder() {
        let mut terminals = Terminals::default();
        terminals.open(&key(), launch(), GRID);
        assert_eq!(
            attach(&mut terminals),
            json!({
                "threadId": "t", "terminalId": "term-1", "cwd": "/w", "worktreePath": "/w", "cols": 80, "rows": 24,
                "env": { "T3CODE_PROJECT_ROOT": "/p", "T3CODE_WORKTREE_PATH": "/w" },
                "maxHistoryBytes": 524_288, "restartIfNotRunning": true,
            })
        );
    }

    #[test]
    fn output_goes_on_where_it_was() {
        let mut terminals = attached();
        let output = |sequence| json!({ "type": "output", "data": "x", "sequence": sequence }).to_string();
        assert_eq!(terminals.apply(&key(), &output(4)).0, [TerminalEvent::Output("x".into())]);
        assert!(terminals.apply(&key(), &output(4)).0.is_empty(), "it is known already");
        terminals.leave(&key());
        assert!(terminals.opened().is_empty());
        terminals.open(&key(), launch(), GRID);
        let request = attach(&mut terminals);
        assert_eq!((&request["afterSequence"], &request["sessionGeneration"]), (&4.into(), &"g".into()));
        assert_eq!((&request["resume"], request.get("restartIfNotRunning")), (&true.into(), None));
        let rest = snapshot("yz", 6, &json!({ "incremental": true }));
        assert_eq!(terminals.apply(&key(), &rest).0, [TerminalEvent::Output("yz".into())]);
        // The server no longer has the part in between.
        assert_eq!(terminals.apply(&key(), &snapshot("all", 9, &json!({}))).0, [TerminalEvent::Replaced("all".into())]);
    }

    #[test]
    fn what_is_typed_stays_in_order() {
        let mut terminals = attached();
        let write = |terminals: &mut Terminals, text: &str, is_reply| terminals.write(&key(), text.into(), is_reply);
        assert_eq!(write(&mut terminals, "l", false), Some(Next::Write));
        let sent = |terminals: &mut Terminals| {
            let key = key();
            let request = terminals.write_request(&key).unwrap();
            (request.data, request.reply)
        };
        assert_eq!(sent(&mut terminals), ("l".into(), None));
        // The rest waits until this has arrived.
        for (text, is_reply) in [("s", false), ("\r", false), ("\x1b[1;1R", true)] {
            assert_eq!(write(&mut terminals, text, is_reply), None);
        }
        assert_eq!(terminals.done(&key(), Next::Write), Some(Next::Write));
        assert_eq!(sent(&mut terminals), ("s\r".into(), None));
        assert_eq!(terminals.done(&key(), Next::Write), Some(Next::Write));
        assert_eq!(sent(&mut terminals), ("\x1b[1;1R".into(), Some(true)));
        assert_eq!(terminals.done(&key(), Next::Write), None);
        terminals.disconnected();
        assert_eq!(write(&mut terminals, "x", false), None);
        assert!(terminals.write_request(&key()).is_none());
    }

    #[test]
    fn long_texts_are_cut_between_characters() {
        assert_eq!(fitting("abc"), 3);
        assert_eq!(fitting(&"é".repeat(LONGEST_WRITE)), 2 * LONGEST_WRITE);
        let emojis = "😀".repeat(LONGEST_WRITE);
        assert_eq!(fitting(&emojis), 2 * LONGEST_WRITE);
        assert_eq!(fitting(&format!("a{emojis}")), 2 * LONGEST_WRITE - 3);
    }

    #[test]
    fn only_the_last_size_counts() {
        let mut terminals = attached();
        assert_eq!(terminals.resize(&key(), GRID), None, "the server knows");
        let size = |cols| Grid { cols, ..GRID };
        assert_eq!(terminals.resize(&key(), size(81)), Some(Next::Resize));
        assert_eq!(terminals.resize_request(&key()).unwrap().cols, 81);
        assert_eq!(terminals.resize(&key(), size(82)), None);
        assert_eq!(terminals.resize(&key(), size(83)), None);
        assert_eq!(terminals.done(&key(), Next::Resize), Some(Next::Resize));
        assert_eq!(terminals.resize_request(&key()).unwrap().cols, 83);
        assert_eq!(terminals.done(&key(), Next::Resize), None);
        let activity =
            json!({ "type": "activity", "hasRunningSubprocess": false, "label": "", "cols": 60, "rows": 20 });
        let resized = TerminalEvent::Resized(Grid { cols: 60, rows: 20 });
        assert_eq!(terminals.apply(&key(), &activity.to_string()).0, [resized]);
    }

    #[test]
    fn a_terminal_that_has_ended_says_so() {
        let mut terminals = attached();
        let exited = json!({ "type": "exited", "exitCode": 0, "exitSignal": null }).to_string();
        assert_eq!(terminals.apply(&key(), &exited).0, [TerminalEvent::Ended]);
        let failed = snapshot("", 1, &json!({ "status": "error", "error": "No shell" }));
        assert_eq!(terminals.apply(&key(), &failed).0[1], TerminalEvent::Problem("No shell".into()));
        assert!(terminals.apply(&key(), r#"{"type":"later"}"#).0.is_empty());
    }

    #[test]
    fn the_list_follows_the_server() {
        let mut terminals = Terminals::default();
        let summary = |terminal: &str, label: &str| json!({ "threadId": "t", "terminalId": terminal, "status": "running", "label": label, "updatedAt": "" });
        let list = json!({ "type": "snapshot", "terminals": [summary("term-1", "Terminal 1")] }).to_string();
        assert_eq!(terminals.list(&list).unwrap().len(), 1);
        let upsert = |terminal, label| json!({ "type": "upsert", "terminal": summary(terminal, label) }).to_string();
        assert!(terminals.list(&upsert("term-1", "Terminal 1")).is_none(), "nothing has changed");
        assert_eq!(&*terminals.list(&upsert("term-1", "vim")).unwrap()[0].label, "vim");
        assert_eq!(terminals.list(&upsert("term-2", "Terminal 2")).unwrap().len(), 2);
        let remove = json!({ "type": "remove", "threadId": "t", "terminalId": "term-1" }).to_string();
        assert_eq!(&*terminals.list(&remove).unwrap()[0].terminal, "term-2");
    }
}
