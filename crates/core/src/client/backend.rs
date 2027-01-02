//! Keeps the list of threads and the open threads current.

use std::{future::pending, sync::Arc, time::Duration};

use hyper::body::Bytes;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use tokio::{
    runtime,
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::AbortHandle,
    task::spawn_blocking,
    time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until},
};

use super::{
    Asset, DiffEvent, DiffRequest, ImageRequest, Options, http, pull_requests, session, socket,
    socket::Socket,
    terminals::{Next, TerminalCommand, TerminalEvent, Terminals, close_request},
    web,
};
use crate::{
    PROTOCOL_VERSION,
    add_project::{Answer, Ask, Cloning, Setup},
    attachment::{File, Kind},
    edit::Edit,
    files::{self, Listing},
    model::{Environment, Id, TurnItem, new_id},
    models::Models,
    prompt::{Prompt, Uploaded},
    pull_request::{Content, Part, Reference, change::Change},
    raster::{self, Pixels},
    search::{MessageMatch, MessageQuery},
    shell::{Applied, Shell, ShellState},
    terminal::{self, Summary},
    thread::ThreadState,
    timeline::{entry::Cache, rows::Timeline},
    usage::{self, limits::Limits},
    wire::{self, ClientMessage, Exit},
};

/// Streaming replies change more often than a screen draws.
const PUBLISH_INTERVAL: Duration = Duration::from_millis(16);
/// A connection that stays silent this long after a ping is dead.
const HEARTBEAT: Duration = Duration::from_secs(15);
const FIRST_RETRY: Duration = Duration::from_millis(250);
const LAST_RETRY: Duration = Duration::from_secs(5);
/// Threads opened before stay in memory, so that going back only loads what is new.
const KEPT_THREADS: usize = 8;
/// After this many updates that did not fit, replies arrive in whole pieces instead of deltas.
const TOLERATED_MISMATCHES: u32 = 2;
/// Compares with the branch that the work started from.
const BRANCH_RANGE: &str = "branch-range";
/// What the server names a project's image when there is none.
const NO_FAVICON: &str = "project-favicon-missing";
/// What a project says about itself.
const PROJECT_FILE: &str = "t3.json";
/// The branch new work starts from is among the first ones.
const LISTED_BRANCHES: u32 = 100;
/// The server's reasons can go on for pages.
const LONGEST_REASON: usize = 200;
/// How old a reading of the agents' records may be, as T3 Code allows.
const USAGE_MAX_STALE_MS: u64 = 60_000;
const NOT_CONNECTED: &str = "T3 Code is not connected.";

#[derive(Clone, Debug)]
pub enum Command {
    /// Shows this thread and keeps it current, instead of the one before.
    Open(Option<Id>),
    /// The same for a side chat, which shows next to the open thread.
    OpenSideChat(Option<Id>),
    /// Loads what came before the oldest loaded turns.
    LoadHistory(Id),
    LoadImage(ImageRequest),
    /// Loads the file behind an image, just as it is.
    LoadFile(Asset),
    /// Loads everything about a step, which threads only outline.
    LoadItem {
        thread: Id,
        item: Id,
    },
    /// Counts what changed in a folder's repository.
    LoadChanges(Arc<str>),
    /// Hands a file over, for a prompt that is still being written. A second time tries again.
    Upload {
        id: Id,
        file: Arc<File>,
    },
    /// Forgets a file that no prompt needs.
    Discard(Id),
    /// Sends a prompt as soon as all its files are there.
    Send(Arc<Prompt>),
    /// Changes a thread itself.
    Edit(Arc<Edit>),
    /// Finds out what a new thread in this folder can start from.
    LoadCheckout(Arc<str>),
    /// Asks for the project of threads that belong to no project.
    LoadScratch,
    /// Keeps a project at the top of lists, or no longer does.
    Pin {
        project: Id,
        is_pinned: bool,
    },
    /// Something about adding a project. It is answered once, also without a connection.
    Ask(Ask),
    /// Finds threads by their messages. Only the last search is answered.
    Search(Option<Arc<MessageQuery>>),
    Terminal(terminal::Key, TerminalCommand),
    /// Asks for files. Of searches, only the last one is answered.
    Files(files::Request),
    /// No longer wants the answer to the last search for files.
    EndFileSearch,
    /// Reads what the agents cost and how many tokens they used. `fresh` reads all their records
    /// again, instead of what the server read a little earlier.
    LoadUsage {
        window: Arc<usage::Window>,
        fresh: bool,
    },
    /// Asks the providers how much of their limits is left. `fresh` asks even when they answered
    /// a moment ago.
    LoadLimits {
        fresh: bool,
    },
    /// Reads something about a pull request.
    LoadPullRequest {
        reference: Arc<Reference>,
        part: Part,
    },
    /// Lets the server forget what it knows about a pull request, and then reads it and its
    /// conversation again.
    RefreshPullRequest(Arc<Reference>),
    /// Reads the changes of a pull request. Only the last ones asked for arrive, except for single
    /// files.
    LoadDiff(Arc<DiffRequest>),
    ChangePullRequest(Arc<Change>),
    /// Tries to connect now instead of a little later.
    Reconnect,
}

#[derive(Debug)]
pub enum Update {
    Connection(Connection),
    Shell(Arc<Shell>),
    Thread(ThreadUpdate),
    /// `None` when there is no such image.
    Image(ImageRequest, Option<Pixels>),
    File {
        asset: Asset,
        file: Result<Bytes, String>,
    },
    /// `None` when the server no longer has it.
    Item {
        thread: Id,
        item: Id,
        content: Option<Arc<TurnItem>>,
    },
    /// `None` when the folder is no repository, or gone.
    Changes {
        folder: Arc<str>,
        changes: Option<Changes>,
    },
    Models(Arc<Models>),
    /// What projects can be added.
    Setup(Arc<Setup>),
    Answered(Ask, Result<Answer, String>),
    /// Every repository that is being cloned, and those whose clone did not end well.
    Clones(Arc<[Cloning]>),
    /// What the agents cost in a window. Several come for one request while the server reads
    /// their records: `is_final` says the last one. `None` leaves what came before.
    Usage {
        window: Arc<usage::Window>,
        summary: Option<Result<Arc<usage::Summary>, String>>,
        is_final: bool,
    },
    Limits(Result<Arc<Limits>, String>),
    Uploaded {
        id: Id,
        result: Result<(), String>,
    },
    /// Whether the server took a prompt. For a new thread, it exists then.
    Sent {
        prompt: Arc<Prompt>,
        result: Result<(), String>,
    },
    /// Whether the server took a change to a thread.
    Edited {
        edit: Arc<Edit>,
        result: Result<(), String>,
    },
    Checkout {
        folder: Arc<str>,
        checkout: Checkout,
    },
    Scratch(Result<Id, String>),
    Found {
        query: Arc<MessageQuery>,
        matches: Result<Vec<MessageMatch>, String>,
    },
    /// Every terminal that the server has.
    Terminals(Arc<[Summary]>),
    /// Something happened in a terminal that is open.
    Terminal(terminal::Key, TerminalEvent),
    Files(files::Answer),
    /// Why a terminal could not be closed.
    NotClosed(String),
    PullRequest {
        reference: Arc<Reference>,
        part: Part,
        content: Result<Content, String>,
    },
    /// Whether the host took a change to a pull request.
    PullRequestChanged {
        change: Arc<Change>,
        result: Result<(), String>,
    },
    Diff(Arc<DiffRequest>, DiffEvent),
    /// Why a project could not be pinned, or its pin not be removed.
    NotPinned {
        is_pinned: bool,
        reason: String,
    },
}

/// What a new thread in a folder can start from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Checkout {
    /// Only repositories have worktrees.
    pub is_repository: bool,
    /// The branch the folder is on.
    pub branch: Option<Arc<str>>,
    /// The branch that new worktrees start from.
    pub base: Option<Arc<str>>,
    /// Whether the base also exists elsewhere, where others can change it.
    pub has_remote: bool,
    /// Whether the project itself wants worktrees, if it says so.
    pub prefers_worktree: Option<bool>,
}

/// How many lines changed since the work left another branch.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Changes {
    /// The branch the work is on, if it is on one.
    pub branch: Option<Arc<str>>,
    /// The other branch. `None` when only work that is not committed counts.
    pub base: Option<Arc<str>>,
    pub additions: u64,
    pub deletions: u64,
}

#[derive(Clone, Debug)]
pub enum Connection {
    Online(Arc<Environment>),
    /// The app keeps trying to connect. The text says what is wrong.
    Offline(String),
}

#[derive(Clone, Debug)]
pub struct ThreadUpdate {
    pub id: Id,
    pub timeline: Arc<Timeline>,
    /// Whether older turns can be loaded.
    pub has_history: bool,
    /// Another one means that files may have changed.
    pub last_work: Option<(Id, usize)>,
}

pub fn run(options: &Options, commands: UnboundedReceiver<Command>, updates: UnboundedSender<Update>) {
    let decoders = std::thread::available_parallelism().map_or(2, |cores| (cores.get() / 2).max(2));
    let Ok(runtime) = runtime::Builder::new_current_thread().enable_all().max_blocking_threads(decoders).build() else {
        return;
    };
    runtime.block_on(serve(options, commands, updates));
}

/// Why there is no connection.
#[derive(Debug, thiserror::Error)]
enum Error {
    #[error(transparent)]
    Session(#[from] session::Error),
    #[error(transparent)]
    Http(#[from] http::Error),
    #[error(transparent)]
    Socket(#[from] socket::Error),
}

async fn serve(options: &Options, mut commands: UnboundedReceiver<Command>, updates: UnboundedSender<Update>) {
    let (finished, mut results) = unbounded_channel();
    let mut state = State::new(updates, finished);
    let mut retry = FIRST_RETRY;
    loop {
        let (connection, mut heard) = tokio::select! {
            connection = connect(options) => (connection, false),
            true = wait(&mut state, &mut commands, &mut results) => return,
        };
        let error = match connection {
            Ok((server, environment, mut socket)) => {
                state.connected(server, environment);
                match talk(&mut state, &mut socket, &mut commands, &mut results, &mut heard).await {
                    Ok(()) => return,
                    Err(error) => error.into(),
                }
            }
            Err(error) => error,
        };
        if heard {
            retry = FIRST_RETRY;
        }
        state.disconnected(&error);
        tokio::select! {
            () = sleep(retry) => {}
            is_gone = wait(&mut state, &mut commands, &mut results) => if is_gone {
                return;
            },
        }
        retry = (retry * 2).min(LAST_RETRY);
    }
}

/// Remembers what the interface asks for while there is no connection. Returns true when it is
/// gone, and false when it wants to connect now.
async fn wait(
    state: &mut State,
    commands: &mut UnboundedReceiver<Command>,
    results: &mut UnboundedReceiver<Finished>,
) -> bool {
    loop {
        tokio::select! {
            command = commands.recv() => match command {
                Some(Command::Reconnect) => return false,
                Some(command) => state.command(command),
                None => return true,
            },
            Some(result) = results.recv() => state.finish(result),
        }
        state.publish();
    }
}

async fn connect(options: &Options) -> Result<(Arc<Server>, Environment, Socket), Error> {
    options.start_server().await?;
    let host = session::find_server(options)?;
    let environment = http::get(&host, "/.well-known/t3/environment", None).await?;
    let environment: Environment = serde_json::from_slice(&environment).map_err(|_| http::Error::Unreachable)?;
    if environment.orchestration_protocol_version.is_some_and(|version| version != PROTOCOL_VERSION) {
        return Err(socket::Error::Incompatible.into());
    }
    let mut token = session::sign_in(options, &environment.environment_id, false).await?;
    let mut socket = Socket::connect(&host, &token).await;
    if matches!(socket, Err(socket::Error::Unauthorized)) {
        token = session::sign_in(options, &environment.environment_id, true).await?;
        socket = Socket::connect(&host, &token).await;
    }
    Ok((Arc::new(Server { host, token }), environment, socket?))
}

/// Runs until the connection is lost, or without an error until the interface is gone.
async fn talk(
    state: &mut State,
    socket: &mut Socket,
    commands: &mut UnboundedReceiver<Command>,
    results: &mut UnboundedReceiver<Finished>,
    heard: &mut bool,
) -> Result<(), socket::Error> {
    let mut heartbeat = interval_at(Instant::now() + HEARTBEAT, HEARTBEAT);
    heartbeat.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let mut is_silent = false;
    loop {
        if !state.outbox.is_empty() {
            for message in state.outbox.drain(..) {
                socket.queue(message).await?;
            }
            socket.flush().await?;
        }
        let due = state.due();
        tokio::select! {
            biased;
            command = commands.recv() => match command {
                Some(command) => state.command(command),
                None => return Ok(()),
            },
            () = async { match due { Some(due) => sleep_until(due).await, None => pending().await } } => state.on_time(),
            frame = socket.receive() => {
                is_silent = false;
                *heard = true;
                state.receive(&frame?)?;
            }
            Some(result) = results.recv() => state.finish(result),
            _ = heartbeat.tick() => {
                if is_silent {
                    return Err(socket::Error::Lost);
                }
                is_silent = true;
                state.outbox.push(wire::control(&ClientMessage::Ping));
            }
        }
    }
}

struct Server {
    host: String,
    token: String,
}

/// What a request to the server is for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum Call {
    Shell,
    Thread(Id),
    /// What the server is set up with, such as models.
    Configuration,
    Image(ImageRequest),
    File(Asset),
    Item {
        thread: Id,
        item: Id,
    },
    Changes(Arc<str>),
    /// Asks where a file can go.
    Upload(Id),
    /// Removes a file that no prompt needs, by the server's name for it.
    Remove(Arc<str>),
    Prompt(Id),
    Edit(Arc<Edit>),
    Branches(Arc<str>),
    /// Comes after the branches, to complete what is known about a folder.
    ProjectFile(Arc<str>),
    Scratch,
    Pin {
        project: Id,
        is_pinned: bool,
    },
    Ask(Ask),
    Clones,
    Search(Arc<MessageQuery>),
    Terminals,
    Terminal(terminal::Key, Next),
    CloseTerminal(terminal::Key),
    Files(files::Request),
    Usage {
        window: Arc<usage::Window>,
        stage: Stage,
        /// Whether the user asked to read everything again.
        fresh: bool,
    },
    /// Asks the providers for their limits, and then for the configuration that has them.
    RefreshLimits {
        fresh: bool,
    },
    PullRequest {
        reference: Arc<Reference>,
        part: Part,
    },
    /// Comes before reading a pull request anew.
    ForgetPullRequest(Arc<Reference>),
    ChangePullRequest(Arc<Change>),
}

/// T3 Code asks for a usage summary in up to three steps, so that something shows at once.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Stage {
    /// What the server has at hand.
    Provisional,
    /// Records read no longer ago than a minute, or all of them again.
    Read,
    /// Waits for the records that take long to read.
    Settled,
}

/// A file for a prompt.
struct Upload {
    file: Arc<File>,
    state: Progress,
}

enum Progress {
    OnItsWay,
    Failed(String),
    Done(Uploaded),
}

enum Finished {
    Upload { id: Id, uploaded: Result<Uploaded, http::Error> },
    History { thread: Id, cursor: Arc<str>, page: Result<Bytes, http::Error> },
    Image(ImageRequest, Option<Pixels>),
    File { asset: Asset, file: Result<Bytes, http::Error> },
}

/// A thread that was opened.
struct Loaded {
    thread: ThreadState,
    cache: Cache,
    is_changed: bool,
    /// The history page on its way.
    loading: Option<Arc<str>>,
    mismatches: u32,
    /// When to ask for updates again after the server ended them.
    subscribe_at: Option<Instant>,
    failures: u32,
}

struct State {
    updates: UnboundedSender<Update>,
    finished: UnboundedSender<Finished>,
    /// Set while there is a connection.
    server: Option<Arc<Server>>,
    /// Messages to send.
    outbox: Vec<String>,
    calls: FxHashMap<u64, Call>,
    last_call: u64,
    /// Everything asked for and not answered. A new connection asks again.
    wanted: FxHashSet<Call>,
    shell: ShellState,
    shell_changed: bool,
    /// The open thread, and the side chat next to it.
    open: [Option<Id>; 2],
    /// The thread opened last comes first.
    threads: Vec<Loaded>,
    published_at: Instant,
    /// The answer is large, so it waits for everything that shows first. So do the terminals.
    needs_configuration: bool,
    uploads: FxHashMap<Id, Upload>,
    /// Those the server has not taken yet.
    prompts: Vec<Arc<Prompt>>,
    /// Folders of which only the branches are known so far.
    checkouts: FxHashMap<Arc<str>, Checkout>,
    terminals: Terminals,
    /// The changes of a pull request on their way.
    diff: Option<AbortHandle>,
    offline_reason: Option<String>,
}

impl State {
    fn new(updates: UnboundedSender<Update>, finished: UnboundedSender<Finished>) -> Self {
        Self {
            updates,
            finished,
            server: None,
            outbox: Vec::new(),
            calls: FxHashMap::default(),
            last_call: 0,
            wanted: FxHashSet::default(),
            shell: ShellState::default(),
            shell_changed: false,
            open: [None, None],
            threads: Vec::new(),
            published_at: Instant::now() - PUBLISH_INTERVAL,
            needs_configuration: false,
            uploads: FxHashMap::default(),
            prompts: Vec::new(),
            checkouts: FxHashMap::default(),
            terminals: Terminals::default(),
            diff: None,
            offline_reason: None,
        }
    }

    fn connected(&mut self, server: Arc<Server>, environment: Environment) {
        self.server = Some(server);
        self.offline_reason = None;
        self.shell.set_environment(&environment.environment_id);
        _ = self.updates.send(Update::Connection(Connection::Online(environment.into())));
        self.call(Call::Shell);
        for open in self.open.clone().iter().flatten() {
            self.subscribe(open);
        }
        self.needs_configuration = true;
        for terminal in self.terminals.opened() {
            self.call(Call::Terminal(terminal, Next::Attach));
        }
        for call in self.wanted.clone() {
            self.call(call);
        }
    }

    fn disconnected(&mut self, error: &Error) {
        self.server = None;
        self.outbox.clear();
        // Nobody knows whether the server still did these, so they are not repeated.
        for (_, call) in std::mem::take(&mut self.calls) {
            match call {
                Call::Ask(ask) => self.answer(ask, Err("The connection was lost.".to_owned())),
                Call::ChangePullRequest(change) => {
                    let result = Err("The connection was lost before the server answered.".to_owned());
                    _ = self.updates.send(Update::PullRequestChanged { change, result });
                }
                _ => {}
            }
        }
        self.terminals.disconnected();
        let reason = error.to_string();
        if self.offline_reason.as_ref() != Some(&reason) {
            _ = self.updates.send(Update::Connection(Connection::Offline(reason.clone())));
            self.offline_reason = Some(reason);
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Open(thread) => self.open(0, thread),
            Command::OpenSideChat(thread) => self.open(1, thread),
            Command::LoadHistory(thread) => self.load_history(&thread),
            Command::LoadImage(request) => match &request.asset {
                Asset::Upload(id) => self.draw_upload(id.clone(), request),
                Asset::Web(url) => self.fetch_from_web(url.clone(), request),
                _ => self.want(Call::Image(request)),
            },
            Command::LoadFile(Asset::Web(url)) => self.fetch_file_from_web(Asset::Web(url.clone()), url),
            Command::LoadFile(asset) => self.want(Call::File(asset)),
            Command::LoadItem { thread, item } => self.want(Call::Item { thread, item }),
            Command::LoadChanges(folder) => self.want(Call::Changes(folder)),
            Command::Upload { id, file } => {
                self.uploads.insert(id.clone(), Upload { file, state: Progress::OnItsWay });
                self.want(Call::Upload(id));
            }
            Command::Discard(id) => {
                self.wanted.remove(&Call::Upload(id.clone()));
                if let Some(Upload { state: Progress::Done(uploaded), .. }) = self.uploads.remove(&id) {
                    self.call(Call::Remove(uploaded.id));
                }
            }
            Command::Send(prompt) => {
                self.prompts.push(prompt);
                self.send_prompts();
            }
            Command::Edit(edit) => self.want(Call::Edit(edit)),
            Command::LoadCheckout(folder) => self.want(Call::Branches(folder)),
            Command::LoadScratch => self.want(Call::Scratch),
            // By the time there is a connection again, the user may want something else.
            Command::Pin { is_pinned, .. } if self.server.is_none() => {
                let reason = NOT_CONNECTED.to_owned();
                _ = self.updates.send(Update::NotPinned { is_pinned, reason });
            }
            Command::Pin { project, is_pinned } => self.call(Call::Pin { project, is_pinned }),
            Command::Ask(ask) if self.server.is_none() => self.answer(ask, Err(NOT_CONNECTED.to_owned())),
            Command::Ask(ask) => self.call(Call::Ask(ask)),
            Command::Search(query) => {
                let before = self.wanted.extract_if(|call| matches!(call, Call::Search(_))).collect::<Vec<_>>();
                for call in before {
                    self.cancel(&call);
                }
                if let Some(query) = query {
                    self.want(Call::Search(query));
                }
            }
            Command::Terminal(key, command) => self.terminal(key, command),
            Command::Files(request) => self.files(request),
            Command::EndFileSearch => self.end_file_search(),
            Command::LoadUsage { window, fresh } => {
                self.wanted.retain(|call| !matches!(call, Call::Usage { .. }));
                let stage = if fresh { Stage::Read } else { Stage::Provisional };
                self.want(Call::Usage { window, stage, fresh });
            }
            Command::LoadLimits { fresh } => self.want(Call::RefreshLimits { fresh }),
            Command::LoadPullRequest { reference, part } => self.want(Call::PullRequest { reference, part }),
            Command::RefreshPullRequest(reference) => self.want(Call::ForgetPullRequest(reference)),
            Command::LoadDiff(request) => self.load_diff(request),
            Command::ChangePullRequest(change) if self.server.is_none() => {
                let result = Err(NOT_CONNECTED.to_owned());
                _ = self.updates.send(Update::PullRequestChanged { change, result });
            }
            Command::ChangePullRequest(change) => self.call(Call::ChangePullRequest(change)),
            Command::Reconnect => {}
        }
    }

    fn files(&mut self, request: files::Request) {
        if let files::Request::Find { .. } = request {
            self.end_file_search();
        }
        let call = Call::Files(request);
        if !matches!(call, Call::Files(files::Request::Write(_))) && self.wanted.remove(&call) {
            // Something may have changed since the server began with it.
            self.cancel(&call);
        }
        self.want(call);
    }

    fn end_file_search(&mut self) {
        let is_search = |call: &Call| matches!(call, Call::Files(files::Request::Find { .. }));
        let before = self.wanted.extract_if(is_search).collect::<Vec<_>>();
        for call in before {
            self.cancel(&call);
        }
    }

    fn terminal(&mut self, key: terminal::Key, command: TerminalCommand) {
        let next = match command {
            TerminalCommand::Open { launch, grid } => {
                let is_open = self.terminals.is_open(&key);
                self.terminals.open(&key, launch, grid);
                (!is_open).then_some(Next::Attach)
            }
            TerminalCommand::Leave => {
                self.terminals.leave(&key);
                return self.cancel(&Call::Terminal(key, Next::Attach));
            }
            TerminalCommand::Forget => {
                self.terminals.forget(&key);
                return self.cancel(&Call::Terminal(key, Next::Attach));
            }
            TerminalCommand::Write { text, is_reply } => self.terminals.write(&key, text, is_reply),
            TerminalCommand::Resize(grid) => self.terminals.resize(&key, grid),
            TerminalCommand::Close => {
                self.terminals.forget(&key);
                self.cancel(&Call::Terminal(key.clone(), Next::Attach));
                return self.want(Call::CloseTerminal(key));
            }
        };
        if let Some(next) = next {
            self.call(Call::Terminal(key, next));
        }
    }

    fn want(&mut self, call: Call) {
        if self.wanted.insert(call.clone()) {
            self.call(call);
        }
    }

    /// Sends those that no longer wait for a file.
    fn send_prompts(&mut self) {
        for prompt in self.prompts.clone() {
            let states = prompt.attachments.iter().map(|id| self.uploads.get(id).map(|upload| &upload.state));
            let mut is_waiting = false;
            let mut failure = None;
            for state in states {
                match state {
                    Some(Progress::Done(_)) => {}
                    Some(Progress::OnItsWay) => is_waiting = true,
                    Some(Progress::Failed(reason)) => failure = Some(reason.clone()),
                    None => failure = Some("An attachment is gone".to_owned()),
                }
            }
            if failure.is_some() {
                self.prompt_ended(&prompt.id, failure);
            } else if !is_waiting {
                self.want(Call::Prompt(prompt.id.clone()));
            }
        }
    }

    fn prompt_ended(&mut self, id: &Id, failure: Option<String>) {
        self.wanted.remove(&Call::Prompt(id.clone()));
        let Some(index) = self.prompts.iter().position(|prompt| prompt.id == *id) else { return };
        let prompt = self.prompts.remove(index);
        if failure.is_none() {
            // They belong to the thread now.
            for id in &prompt.attachments {
                self.uploads.remove(id);
            }
        }
        _ = self.updates.send(Update::Sent { prompt, result: failure.map_or(Ok(()), Err) });
    }

    fn is_open(&self, id: &Id) -> bool {
        self.open.iter().flatten().any(|open| open == id)
    }

    /// `place` says whether it is the open thread or the side chat.
    fn open(&mut self, place: usize, id: Option<Id>) {
        if self.open[place] == id {
            return;
        }
        if let Some(before) = std::mem::replace(&mut self.open[place], id)
            && !self.is_open(&before)
        {
            self.unsubscribe(&before);
        }
        let Some(id) = self.open[place].clone() else { return };
        match self.threads.iter().position(|loaded| loaded.thread.id == id) {
            Some(index) => {
                self.threads[..=index].rotate_right(1);
                self.threads[0].is_changed = true;
            }
            None => {
                let loaded = Loaded {
                    thread: ThreadState::new(id.clone()),
                    cache: Cache::default(),
                    is_changed: false,
                    loading: None,
                    mismatches: 0,
                    subscribe_at: None,
                    failures: 0,
                };
                self.threads.insert(0, loaded);
                let oldest = self.threads.iter().rposition(|loaded| !self.is_open(&loaded.thread.id));
                if let Some(oldest) = oldest.filter(|_| self.threads.len() > KEPT_THREADS) {
                    self.threads.remove(oldest);
                }
            }
        }
        self.subscribe(&id);
    }

    fn loaded(&mut self, id: &str) -> Option<&mut Loaded> {
        self.threads.iter_mut().find(|loaded| &*loaded.thread.id == id)
    }

    fn subscribe(&mut self, id: &Id) {
        self.unsubscribe(id);
        if let Some(loaded) = self.loaded(id) {
            loaded.subscribe_at = None;
            self.call(Call::Thread(id.clone()));
        }
    }

    fn unsubscribe(&mut self, id: &Id) {
        self.cancel(&Call::Thread(id.clone()));
    }

    /// Lets the server stop working on a request.
    fn cancel(&mut self, call: &Call) {
        if let Some(number) = self.calls.iter().find_map(|(&number, known)| (known == call).then_some(number)) {
            self.calls.remove(&number);
            self.outbox.push(wire::control(&ClientMessage::Interrupt { request_id: &number.to_string() }));
        }
    }

    /// Sends a request. Without a connection the next one does.
    fn call(&mut self, call: Call) {
        #[derive(Serialize)]
        struct Empty {}
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Subscribe<'a> {
            thread_id: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            after_sequence: Option<u64>,
            #[serde(skip_serializing_if = "Option::is_none")]
            event_log_id: Option<&'a str>,
            request_completion_marker: bool,
            accept_bounded_snapshot: bool,
            accept_history_gap: bool,
            #[serde(skip_serializing_if = "Option::is_none")]
            accept_text_deltas: Option<bool>,
        }
        #[derive(Serialize)]
        struct CreateUrl<'a> {
            resource: &'a Asset,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct GetItem<'a> {
            thread_id: &'a str,
            item_id: &'a str,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Compare<'a> {
            cwd: &'a str,
            source_kind: &'a str,
            ignore_whitespace: bool,
            metadata_only: bool,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct CreateUpload<'a> {
            #[serde(rename = "type")]
            kind: Kind,
            name: &'a str,
            mime_type: &'a str,
            size_bytes: usize,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Delete<'a> {
            attachment_id: &'a str,
        }
        #[derive(Serialize)]
        struct ListBranches<'a> {
            cwd: &'a str,
            limit: u32,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct ReadFile<'a> {
            cwd: &'a str,
            relative_path: &'a str,
            allow_missing: bool,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Refresh {
            limits_only: bool,
            fresh: bool,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Pin<'a> {
            #[serde(rename = "type")]
            kind: &'a str,
            command_id: Id,
            project_id: &'a str,
            pinned: bool,
        }
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct SearchThreads<'a> {
            query: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            project_ids: Option<&'a [Id]>,
        }

        #[derive(Serialize)]
        struct Forget<'a> {
            reference: &'a Reference,
        }

        if self.server.is_none() {
            return;
        }
        let number = self.last_call + 1;
        let id = number.to_string();
        let message = match &call {
            Call::Shell => request(&id, "orchestration.subscribeShell", Empty {}),
            Call::Thread(thread) => {
                let Some(loaded) = self.threads.iter().find(|loaded| loaded.thread.id == *thread) else { return };
                let (after_sequence, event_log_id) = loaded.thread.resume_point().unzip();
                let payload = Subscribe {
                    thread_id: thread,
                    after_sequence,
                    event_log_id: event_log_id.flatten(),
                    request_completion_marker: true,
                    accept_bounded_snapshot: true,
                    accept_history_gap: true,
                    accept_text_deltas: (loaded.mismatches < TOLERATED_MISMATCHES).then_some(true),
                };
                request(&id, "orchestration.subscribeThread", payload)
            }
            Call::Configuration => request(&id, "server.getConfig", Empty {}),
            Call::Image(image) => request(&id, "assets.createUrl", CreateUrl { resource: &image.asset }),
            Call::File(asset) => request(&id, "assets.createUrl", CreateUrl { resource: asset }),
            Call::Item { thread, item } => {
                request(&id, "orchestration.getTurnItem", GetItem { thread_id: thread, item_id: item })
            }
            Call::Changes(folder) => {
                let payload =
                    Compare { cwd: folder, source_kind: BRANCH_RANGE, ignore_whitespace: true, metadata_only: true };
                request(&id, "review.getDiffPreview", payload)
            }
            Call::Upload(upload) => {
                let Some(Upload { file, .. }) = self.uploads.get(upload) else { return };
                let payload = CreateUpload {
                    kind: file.kind,
                    name: &file.name,
                    mime_type: file.mime_type,
                    size_bytes: file.bytes.len(),
                };
                request(&id, "attachments.createUploadUrl", payload)
            }
            Call::Remove(attachment) => request(&id, "attachments.delete", Delete { attachment_id: attachment }),
            Call::Prompt(prompt) => {
                let Some(prompt) = self.prompts.iter().find(|known| known.id == *prompt) else { return };
                let files = prompt.attachments.iter().filter_map(|id| match self.uploads.get(id)?.state {
                    Progress::Done(ref uploaded) => Some(uploaded),
                    _ => None,
                });
                let (tag, payload) = prompt.request(files.collect());
                request(&id, tag, payload)
            }
            Call::Edit(edit) => {
                let (tag, payload) = edit.request();
                request(&id, tag, payload)
            }
            Call::Branches(folder) => {
                request(&id, "vcs.listRefs", ListBranches { cwd: folder, limit: LISTED_BRANCHES })
            }
            Call::ProjectFile(folder) => {
                let payload = ReadFile { cwd: folder, relative_path: PROJECT_FILE, allow_missing: true };
                request(&id, "projects.readFile", payload)
            }
            Call::Scratch => request(&id, "projects.ensureScratch", Empty {}),
            Call::Pin { project, is_pinned } => {
                let payload =
                    Pin { kind: "project.update", command_id: new_id(), project_id: project, pinned: *is_pinned };
                request(&id, "projects.mutate", payload)
            }
            Call::Ask(ask) => {
                let (tag, payload) = ask.request();
                request(&id, tag, payload)
            }
            Call::Clones => request(&id, "subscribeProjectClones", Empty {}),
            Call::Terminals => request(&id, "subscribeTerminalMetadata", Empty {}),
            Call::Terminal(terminal, next) => {
                let message = match next {
                    Next::Attach => {
                        self.terminals.attach_request(terminal).map(|payload| request(&id, "terminal.attach", payload))
                    }
                    Next::Write => {
                        self.terminals.write_request(terminal).map(|payload| request(&id, "terminal.write", payload))
                    }
                    Next::Resize => {
                        self.terminals.resize_request(terminal).map(|payload| request(&id, "terminal.resize", payload))
                    }
                };
                let Some(message) = message else { return };
                message
            }
            Call::Files(files) => {
                let (tag, payload) = files.encode();
                request(&id, tag, payload)
            }
            Call::CloseTerminal(terminal) => request(&id, "terminal.close", close_request(terminal)),
            Call::Search(query) => {
                let payload = SearchThreads { query: &query.text, project_ids: query.projects.as_deref() };
                request(&id, "orchestration.searchThreads", payload)
            }
            Call::Usage { window, stage, fresh } => {
                let max_stale_ms = (!fresh && *stage != Stage::Provisional).then_some(USAGE_MAX_STALE_MS);
                let payload = usage::Request {
                    window,
                    provisional: (*stage == Stage::Provisional).then_some(true),
                    await_refresh: (*stage == Stage::Settled).then_some(true),
                    max_stale_ms,
                };
                request(&id, "server.getUsageSummary", payload)
            }
            Call::RefreshLimits { fresh } => {
                request(&id, "server.refreshProviders", Refresh { limits_only: true, fresh: *fresh })
            }
            Call::PullRequest { reference, part } => {
                let (tag, payload) = part.request(reference);
                request(&id, tag, payload)
            }
            Call::ForgetPullRequest(reference) => request(&id, "pullRequests.invalidate", Forget { reference }),
            Call::ChangePullRequest(change) => {
                let (tag, payload) = change.request();
                request(&id, tag, payload)
            }
        };
        self.last_call = number;
        self.outbox.push(message);
        self.calls.insert(number, call);
    }

    fn load_history(&mut self, id: &str) {
        let Some(server) = self.server.clone() else { return };
        let finished = self.finished.clone();
        let Some(loaded) = self.loaded(id) else { return };
        let Some(cursor) = loaded.thread.history_cursor().cloned() else { return };
        if loaded.loading.is_some() {
            return;
        }
        loaded.loading = Some(cursor.clone());
        let thread = loaded.thread.id.clone();
        tokio::spawn(async move {
            let path = format!(
                "/api/orchestration/threads/{}/history?cursor={}",
                percent_encode(&thread),
                percent_encode(&cursor)
            );
            let page = http::get(&server.host, &path, Some(&server.token)).await;
            if page.is_err() {
                // The interface asks again as long as it needs the page.
                sleep(LAST_RETRY).await;
            }
            _ = finished.send(Finished::History { thread, cursor, page });
        });
    }

    /// Reads a frame of the server. Fails when the server and this app no longer agree.
    fn receive(&mut self, frame: &str) -> Result<(), socket::Error> {
        for message in wire::decode(frame).map_err(|_| socket::Error::Lost)? {
            let number = message.request_id.as_deref().and_then(|id| id.parse::<u64>().ok());
            match &*message.tag {
                "Chunk" => {
                    let Some(number) = number else { continue };
                    let Some(call) = self.calls.get(&number).cloned() else { continue };
                    self.outbox.push(wire::control(&ClientMessage::Ack { request_id: &number.to_string() }));
                    for value in &message.values {
                        if self.apply(&call, value.get()) == Applied::OutOfSync {
                            break;
                        }
                    }
                }
                "Exit" => {
                    let Some(call) = number.and_then(|number| self.calls.remove(&number)) else { continue };
                    let exit = message.exit.map_or(Exit::Interrupted, wire::decode_exit);
                    self.ended(call, &exit)?;
                }
                "Defect" | "ClientProtocolError" => return Err(socket::Error::Lost),
                _ => {}
            }
        }
        Ok(())
    }

    /// Applies one item of a subscription.
    fn apply(&mut self, call: &Call, raw: &str) -> Applied {
        match call {
            Call::Shell => {
                let applied = self.shell.apply(raw);
                self.shell_changed |= applied == Applied::Changed;
                if applied == Applied::OutOfSync {
                    self.calls.retain(|_, known| known != call);
                    self.call(Call::Shell);
                }
                applied
            }
            Call::Thread(id) => {
                let Some(loaded) = self.loaded(id) else { return Applied::Unchanged };
                let applied = loaded.thread.apply(raw);
                match applied {
                    Applied::Unchanged => {}
                    Applied::Changed => {
                        loaded.is_changed = true;
                        loaded.failures = 0;
                    }
                    Applied::OutOfSync => {
                        loaded.mismatches += 1;
                        loaded.thread.require_snapshot();
                        loaded.subscribe_at = Some(Instant::now() + retry_after(loaded.mismatches));
                        self.unsubscribe(id);
                    }
                }
                applied
            }
            Call::Clones => {
                if let Some(clones) = Cloning::parse(raw) {
                    _ = self.updates.send(Update::Clones(clones));
                }
                Applied::Unchanged
            }
            Call::Terminals => {
                if let Some(terminals) = self.terminals.list(raw) {
                    _ = self.updates.send(Update::Terminals(terminals));
                }
                Applied::Unchanged
            }
            Call::Terminal(key, Next::Attach) => {
                let (events, next) = self.terminals.apply(key, raw);
                for event in events {
                    _ = self.updates.send(Update::Terminal(key.clone(), event));
                }
                if let Some(next) = next {
                    self.call(Call::Terminal(key.clone(), next));
                }
                Applied::Unchanged
            }
            _ => Applied::Unchanged,
        }
    }

    /// Handles the end of a request, which for a subscription is never expected.
    fn ended(&mut self, call: Call, exit: &Exit) -> Result<(), socket::Error> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Url {
            relative_url: String,
        }
        #[derive(Deserialize)]
        struct Item {
            item: Option<Box<serde_json::value::RawValue>>,
        }
        #[derive(Deserialize)]
        struct Comparison {
            sources: Vec<Source>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Source {
            kind: Box<str>,
            base_ref: Option<Arc<str>>,
            #[serde(default)]
            head_ref: Option<Arc<str>>,
            #[serde(default)]
            files: Vec<Changed>,
        }
        #[derive(Deserialize)]
        struct Changed {
            additions: u64,
            deletions: u64,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Place {
            attachment_id: Arc<str>,
            relative_url: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Branches {
            is_repo: bool,
            #[serde(default)]
            has_primary_remote: bool,
            refs: Vec<Branch>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Branch {
            name: Arc<str>,
            #[serde(default)]
            is_remote: bool,
            current: bool,
            is_default: bool,
        }
        #[derive(Deserialize)]
        struct Content {
            contents: String,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct ProjectFile {
            default_thread_env_mode: Option<Box<str>>,
        }
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Scratch {
            project_id: Id,
        }
        #[derive(Deserialize)]
        struct Matches {
            matches: Vec<MessageMatch>,
        }

        let (value, reason) = match exit {
            Exit::Success(value) => (*value, String::new()),
            Exit::Failure { message, .. } => (None, shortened(message)),
            Exit::Interrupted => (None, "The server gave up on it".to_owned()),
        };
        match call {
            Call::Shell => return Err(socket::Error::Lost),
            Call::Thread(id) => {
                if let Some(loaded) = self.loaded(&id) {
                    loaded.failures += 1;
                    loaded.subscribe_at = Some(Instant::now() + retry_after(loaded.failures));
                }
            }
            Call::Configuration => {
                if let Some(models) = value.and_then(|value| Models::parse(value).ok()) {
                    _ = self.updates.send(Update::Models(models.into()));
                }
                if let Some(setup) = value.and_then(|value| Setup::parse(value).ok()) {
                    _ = self.updates.send(Update::Setup(setup.into()));
                }
                let limits = value.and_then(|value| Limits::parse(value).ok());
                _ = self.updates.send(Update::Limits(limits.map(Arc::new).ok_or(reason)));
            }
            Call::Image(image) => {
                let url = value.and_then(|value| serde_json::from_str::<Url>(value).ok()).map(|url| url.relative_url);
                match url.filter(|url| !url.ends_with(NO_FAVICON)) {
                    Some(url) => self.fetch_image(image, url),
                    None => match &image.asset {
                        // Most of them are public.
                        Asset::GithubMedia { url, .. } => self.fetch_from_web(url.clone(), image),
                        _ => self.finish(Finished::Image(image, None)),
                    },
                }
            }
            Call::File(asset) => match value.and_then(|value| serde_json::from_str::<Url>(value).ok()) {
                Some(url) => self.fetch_file(asset, url.relative_url),
                None => match &asset {
                    Asset::GithubMedia { url, .. } => self.fetch_file_from_web(asset.clone(), url.clone()),
                    _ => self.file_ended(asset, Err(reason)),
                },
            },
            Call::Item { thread, item } => {
                let content = value.and_then(|value| serde_json::from_str::<Item>(value).ok()?.item);
                let content = content.and_then(|raw| TurnItem::parse(raw.get())).map(Arc::new);
                self.wanted.remove(&Call::Item { thread: thread.clone(), item: item.clone() });
                _ = self.updates.send(Update::Item { thread, item, content });
            }
            Call::Changes(folder) => {
                let sources = value.and_then(|value| serde_json::from_str::<Comparison>(value).ok());
                let source =
                    sources.and_then(|found| found.sources.into_iter().find(|source| &*source.kind == BRANCH_RANGE));
                let changes = source.map(|source| Changes {
                    additions: source.files.iter().map(|file| file.additions).sum(),
                    deletions: source.files.iter().map(|file| file.deletions).sum(),
                    base: source.base_ref,
                    branch: source.head_ref.filter(|branch| &**branch != "HEAD"),
                });
                self.wanted.remove(&Call::Changes(folder.clone()));
                _ = self.updates.send(Update::Changes { folder, changes });
            }
            Call::Upload(id) => match value.and_then(|value| serde_json::from_str::<Place>(value).ok()) {
                Some(place) => self.upload(id, place.attachment_id, place.relative_url),
                None => self.uploaded(id, Err(reason)),
            },
            Call::Remove(_) => {}
            Call::Prompt(id) => {
                let failure = (!matches!(exit, Exit::Success(_))).then_some(reason);
                self.prompt_ended(&id, failure);
            }
            Call::Edit(edit) => {
                self.wanted.remove(&Call::Edit(edit.clone()));
                let result = if matches!(exit, Exit::Success(_)) { Ok(()) } else { Err(reason) };
                _ = self.updates.send(Update::Edited { edit, result });
            }
            Call::Branches(folder) => {
                let found = value.and_then(|value| serde_json::from_str::<Branches>(value).ok());
                let checkout = found.map(|found| {
                    let branch = found.refs.iter().find(|branch| branch.current);
                    let base = found.refs.iter().find(|branch| branch.is_default).or(branch);
                    Checkout {
                        is_repository: found.is_repo,
                        branch: branch.map(|branch| branch.name.clone()),
                        base: base.map(|branch| branch.name.clone()),
                        has_remote: found.has_primary_remote && base.is_some_and(|branch| !branch.is_remote),
                        prefers_worktree: None,
                    }
                });
                self.checkouts.insert(folder.clone(), checkout.unwrap_or_default());
                self.call(Call::ProjectFile(folder));
            }
            Call::ProjectFile(folder) => {
                self.wanted.remove(&Call::Branches(folder.clone()));
                let Some(mut checkout) = self.checkouts.remove(&folder) else { return Ok(()) };
                let file = value.and_then(|value| serde_json::from_str::<Content>(value).ok());
                let file = file.and_then(|file| serde_json::from_str::<ProjectFile>(&file.contents).ok());
                checkout.prefers_worktree =
                    file.and_then(|file| file.default_thread_env_mode).map(|mode| &*mode == "worktree");
                _ = self.updates.send(Update::Checkout { folder, checkout });
            }
            Call::Scratch => {
                self.wanted.remove(&Call::Scratch);
                let project = value.and_then(|value| serde_json::from_str::<Scratch>(value).ok());
                _ = self.updates.send(Update::Scratch(project.map(|project| project.project_id).ok_or(reason)));
            }
            Call::Pin { is_pinned, .. } => {
                if !matches!(exit, Exit::Success(_)) {
                    _ = self.updates.send(Update::NotPinned { is_pinned, reason });
                }
            }
            Call::Ask(ask) => {
                let answer = match exit {
                    Exit::Success(value) => {
                        ask.answer(*value).ok_or_else(|| "The answer was not understood".to_owned())
                    }
                    _ => Err(reason),
                };
                self.answer(ask, answer);
            }
            // Servers that can't clone don't know this. Without the list, only the terminals of
            // this app show. The next connection asks again.
            Call::Clones | Call::Terminals => {}
            Call::Terminal(key, Next::Attach) => {
                // The next attempt is up to the user, or to the next connection.
                self.terminals.leave(&key);
                let event = match exit {
                    Exit::Failure { .. } => TerminalEvent::Problem(reason),
                    _ => TerminalEvent::Ended,
                };
                _ = self.updates.send(Update::Terminal(key, event));
            }
            Call::Terminal(key, done) => {
                if let Some(next) = self.terminals.done(&key, done) {
                    self.call(Call::Terminal(key, next));
                }
            }
            Call::CloseTerminal(key) => {
                self.wanted.remove(&Call::CloseTerminal(key));
                if !matches!(exit, Exit::Success(_)) {
                    _ = self.updates.send(Update::NotClosed(reason));
                }
            }
            Call::Search(query) => {
                self.wanted.remove(&Call::Search(query.clone()));
                let found = value.and_then(|value| serde_json::from_str::<Matches>(value).ok());
                let matches = found.map(|found| found.matches).ok_or(reason);
                _ = self.updates.send(Update::Found { query, matches });
            }
            Call::Files(files) => {
                self.wanted.remove(&Call::Files(files.clone()));
                _ = self.updates.send(Update::Files(files_answer(files, exit, value, reason)));
            }
            Call::Usage { window, stage, fresh } => {
                if !self.wanted.remove(&Call::Usage { window: window.clone(), stage, fresh }) {
                    // The user wanted another window since.
                    return Ok(());
                }
                let summary = value.and_then(|value| usage::Summary::parse(value).ok());
                let next = match (&summary, stage) {
                    (Some(summary), Stage::Provisional) if summary.is_refreshing() => Some(Stage::Read),
                    (Some(summary), Stage::Read) if summary.is_refreshing() => Some(Stage::Settled),
                    // A provisional answer is only a head start.
                    (None, Stage::Provisional) => Some(Stage::Read),
                    _ => None,
                };
                let summary = match summary {
                    Some(summary) => Some(Ok(Arc::new(summary))),
                    None if stage == Stage::Read => Some(Err(reason)),
                    // What came before stays.
                    None => None,
                };
                _ = self.updates.send(Update::Usage { window: window.clone(), summary, is_final: next.is_none() });
                if let Some(stage) = next {
                    self.want(Call::Usage { window, stage, fresh });
                }
            }
            Call::RefreshLimits { fresh } => {
                self.wanted.remove(&Call::RefreshLimits { fresh });
                match exit {
                    Exit::Success(_) => self.call(Call::Configuration),
                    _ => _ = self.updates.send(Update::Limits(Err(reason))),
                }
            }
            Call::PullRequest { reference, part } => {
                self.wanted.remove(&Call::PullRequest { reference: reference.clone(), part: part.clone() });
                let content = match value.map(|value| part.read(value)) {
                    Some(Ok(content)) => Ok(content),
                    Some(Err(_)) => Err("The server's answer was not understood".to_owned()),
                    None => Err(reason),
                };
                _ = self.updates.send(Update::PullRequest { reference, part, content });
            }
            // Even if the server could not forget it, it can be read.
            Call::ForgetPullRequest(reference) => {
                self.wanted.remove(&Call::ForgetPullRequest(reference.clone()));
                for part in [Part::Detail, Part::Activity] {
                    self.want(Call::PullRequest { reference: reference.clone(), part });
                }
            }
            Call::ChangePullRequest(change) => {
                let result = if matches!(exit, Exit::Success(_)) { Ok(()) } else { Err(reason) };
                _ = self.updates.send(Update::PullRequestChanged { change, result });
            }
        }
        Ok(())
    }

    fn answer(&self, ask: Ask, answer: Result<Answer, String>) {
        _ = self.updates.send(Update::Answered(ask, answer));
    }

    /// Hands a file over at the place the server named.
    fn upload(&self, id: Id, attachment: Arc<str>, url: String) {
        let (Some(server), Some(upload)) = (self.server.clone(), self.uploads.get(&id)) else { return };
        let (finished, file) = (self.finished.clone(), upload.file.clone());
        tokio::spawn(async move {
            let result = http::post(&server.host, &url, file.mime_type, file.bytes.clone(), None).await;
            let uploaded = result.map(|_| Uploaded {
                kind: file.kind,
                id: attachment,
                name: file.name.clone(),
                mime_type: file.mime_type,
                size_bytes: file.bytes.len(),
            });
            _ = finished.send(Finished::Upload { id, uploaded });
        });
    }

    /// Reads an image that was handed over. There is no need to be connected.
    fn draw_upload(&self, id: Id, request: ImageRequest) {
        let finished = self.finished.clone();
        let file = self.uploads.get(&id).map(|upload| upload.file.clone());
        tokio::spawn(async move {
            let draw = move || raster::decode(&file?.bytes, request.space).ok();
            let pixels = spawn_blocking(draw).await.ok().flatten();
            _ = finished.send(Finished::Image(request, pixels));
        });
    }

    fn uploaded(&mut self, id: Id, result: Result<Uploaded, String>) {
        self.wanted.remove(&Call::Upload(id.clone()));
        let Some(upload) = self.uploads.get_mut(&id) else {
            // It was removed from the prompt in the meantime.
            if let Ok(uploaded) = result {
                self.call(Call::Remove(uploaded.id));
            }
            return;
        };
        let reported = result.as_ref().map(drop).map_err(Clone::clone);
        upload.state = result.map_or_else(Progress::Failed, Progress::Done);
        _ = self.updates.send(Update::Uploaded { id, result: reported });
        self.send_prompts();
    }

    fn load_diff(&mut self, request: Arc<DiffRequest>) {
        let Some(server) = self.server.clone() else {
            _ = self.updates.send(Update::Diff(request, DiffEvent::Failed(NOT_CONNECTED.to_owned())));
            return;
        };
        let is_whole = request.path.is_none();
        let load = pull_requests::load(server.host.clone(), server.token.clone(), request, self.updates.clone());
        let task = tokio::spawn(load).abort_handle();
        if is_whole && let Some(before) = self.diff.replace(task) {
            before.abort();
        }
    }

    /// Loads an image from elsewhere. There is no need to be connected.
    fn fetch_from_web(&self, url: Arc<str>, request: ImageRequest) {
        let finished = self.finished.clone();
        tokio::spawn(async move {
            let space = request.space;
            let pixels = match web::get(&url).await {
                Some(file) => spawn_blocking(move || raster::decode(&file, space).ok()).await.ok().flatten(),
                None => None,
            };
            _ = finished.send(Finished::Image(request, pixels));
        });
    }

    fn fetch_file_from_web(&self, asset: Asset, url: Arc<str>) {
        let finished = self.finished.clone();
        tokio::spawn(async move {
            let file = web::get(&url).await.ok_or_else(|| http::Error::Refused("The image can't be loaded".to_owned()));
            _ = finished.send(Finished::File { asset, file });
        });
    }

    fn fetch_image(&self, request: ImageRequest, url: String) {
        let Some(server) = self.server.clone() else { return };
        let finished = self.finished.clone();
        tokio::spawn(async move {
            let space = request.space;
            let file = match (http::get(&server.host, &url, None).await, &request.asset) {
                (Ok(file), _) => Some(file),
                // The server may not reach GitHub with the user's access. Most images are public.
                (Err(_), Asset::GithubMedia { url, .. }) => web::get(url).await,
                (Err(_), _) => None,
            };
            let pixels = match file {
                Some(file) => spawn_blocking(move || raster::decode(&file, space).ok()).await.ok().flatten(),
                None => None,
            };
            _ = finished.send(Finished::Image(request, pixels));
        });
    }

    fn fetch_file(&self, asset: Asset, url: String) {
        let Some(server) = self.server.clone() else { return };
        let finished = self.finished.clone();
        tokio::spawn(async move {
            let file = http::get(&server.host, &url, None).await;
            _ = finished.send(Finished::File { asset, file });
        });
    }

    fn file_ended(&mut self, asset: Asset, file: Result<Bytes, String>) {
        self.wanted.remove(&Call::File(asset.clone()));
        _ = self.updates.send(Update::File { asset, file });
    }

    fn finish(&mut self, result: Finished) {
        match result {
            Finished::History { thread, cursor, page } => {
                let Some(loaded) = self.loaded(&thread) else { return };
                // A new snapshot in the meantime starts over.
                if loaded.loading.take().as_ref() != Some(&cursor) {
                    return;
                }
                if let Ok(page) = page
                    && let Ok(page) = std::str::from_utf8(&page)
                {
                    loaded.thread.add_history(page, &cursor);
                }
                loaded.is_changed = true;
            }
            Finished::Image(request, pixels) => {
                self.wanted.remove(&Call::Image(request.clone()));
                _ = self.updates.send(Update::Image(request, pixels));
            }
            // The next connection starts over with files that were on their way.
            Finished::Upload { uploaded: Err(http::Error::Unreachable), .. }
            | Finished::File { file: Err(http::Error::Unreachable), .. }
                if self.server.is_none() => {}
            Finished::File { asset, file } => self.file_ended(asset, file.map_err(|error| error.to_string())),
            Finished::Upload { id, uploaded } => self.uploaded(id, uploaded.map_err(|error| error.to_string())),
        }
    }

    /// When [`Self::on_time`] has something to do next.
    fn due(&self) -> Option<Instant> {
        let open = || self.threads.iter().filter(|loaded| self.is_open(&loaded.thread.id));
        let has_changes = self.shell_changed || open().any(|open| open.is_changed);
        let publish = has_changes.then_some(self.published_at + PUBLISH_INTERVAL);
        publish.into_iter().chain(open().filter_map(|open| open.subscribe_at)).min()
    }

    fn on_time(&mut self) {
        let now = Instant::now();
        if self.published_at + PUBLISH_INTERVAL <= now {
            self.publish();
            let is_answered = self.open[0]
                .clone()
                .is_none_or(|open| self.loaded(&open).is_some_and(|open| open.thread.is_loaded() || open.failures > 0));
            if is_answered && std::mem::take(&mut self.needs_configuration) {
                self.call(Call::Configuration);
                self.call(Call::Terminals);
                self.call(Call::Clones);
            }
        }
        for open in self.open.clone().iter().flatten() {
            if self.loaded(open).is_some_and(|open| open.subscribe_at.is_some_and(|at| at <= now)) {
                self.subscribe(open);
            }
        }
    }

    /// Hands what changed to the interface.
    fn publish(&mut self) {
        if std::mem::take(&mut self.shell_changed) {
            self.published_at = Instant::now();
            _ = self.updates.send(Update::Shell(Arc::new(self.shell.shell().clone())));
        }
        for open in self.open.iter().flatten() {
            let Some(loaded) = self.threads.iter_mut().find(|loaded| loaded.thread.id == *open) else { continue };
            let folder = self.shell.shell().folder(open);
            let has_moved = loaded.thread.is_loaded() && loaded.cache.folder() != folder;
            if (std::mem::take(&mut loaded.is_changed) || has_moved) && loaded.thread.is_loaded() {
                self.published_at = Instant::now();
                let timeline = Timeline::new(&loaded.thread, &mut loaded.cache, folder);
                _ = self.updates.send(Update::Thread(ThreadUpdate {
                    id: open.clone(),
                    timeline: Arc::new(timeline),
                    has_history: loaded.thread.history_cursor().is_some(),
                    last_work: loaded.thread.last_work(),
                }));
            }
        }
    }
}

fn request(id: &str, tag: &str, payload: impl Serialize) -> String {
    ClientMessage::Request { id, tag, payload, headers: [] }.encode()
}

/// `value` and `reason` are what [`State::ended`] made of `exit`.
fn files_answer(request: files::Request, exit: &Exit, value: Option<&str>, reason: String) -> files::Answer {
    let list = || value.and_then(|value| serde_json::from_str::<Listing>(value).ok());
    let kind = match exit {
        Exit::Failure { kind, .. } => kind.as_deref(),
        _ => None,
    };
    let problem = |reason| files::Problem::new(kind, reason);
    match request {
        files::Request::List { root, folder } => files::Answer::Listed { root, folder, listing: list().ok_or(reason) },
        files::Request::Find { root, query } => files::Answer::Found { root, query, listing: list().ok_or(reason) },
        files::Request::Read { root, path } => {
            let file = value.and_then(|value| serde_json::from_str(value).ok());
            files::Answer::Read { root, path, file: file.ok_or_else(|| problem(reason)) }
        }
        files::Request::Write(write) => {
            let result = if matches!(exit, Exit::Success(_)) { Ok(()) } else { Err(problem(reason)) };
            files::Answer::Written { write, result }
        }
    }
}

fn retry_after(attempts: u32) -> Duration {
    (FIRST_RETRY * 2u32.pow(attempts.clamp(1, 6) - 1)).min(LAST_RETRY)
}

/// Keeps what fits on one line.
fn shortened(reason: &str) -> String {
    let line = reason.lines().find(|line| !line.trim().is_empty()).unwrap_or("The request failed").trim();
    match line.char_indices().nth(LONGEST_REASON) {
        Some((end, _)) => format!("{}…", line[..end].trim_end()),
        None => line.to_owned(),
    }
}

/// Escapes everything that has a meaning in a URL.
pub fn percent_encode(text: &str) -> String {
    use std::fmt::Write;
    let mut encoded = String::with_capacity(text.len());
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            _ = write!(encoded, "%{byte:02X}");
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn state() -> (State, UnboundedReceiver<Update>) {
        let ((updates, received), (finished, _)) = (unbounded_channel(), unbounded_channel());
        (State::new(updates, finished), received)
    }

    fn connect(state: &mut State) {
        let environment = serde_json::from_str(r#"{"environmentId":"e"}"#).unwrap();
        state.connected(Arc::new(Server { host: "localhost:1".into(), token: "t".into() }), environment);
    }

    /// The messages sent since the last call.
    fn sent(state: &mut State) -> Vec<Value> {
        state.outbox.drain(..).map(|message| serde_json::from_str(&message).unwrap()).collect()
    }

    fn chunk(request: &Value, value: &Value) -> String {
        json!({ "_tag": "Chunk", "requestId": request["id"], "values": [value] }).to_string()
    }

    fn snapshot(sequence: u64) -> Value {
        json!({ "kind": "snapshot", "snapshotSequence": sequence, "eventLogId": "log", "projection": { "runs": [] } })
    }

    #[test]
    fn a_reconnection_continues_where_the_last_one_ended() {
        let (mut state, mut updates) = state();
        state.command(Command::Open(Some("a".into())));
        assert!(state.outbox.is_empty(), "nothing is sent without a connection");
        connect(&mut state);
        let requests = sent(&mut state);
        assert_eq!(requests[0]["tag"], "orchestration.subscribeShell");
        assert_eq!(
            (&requests[1]["tag"], &requests[1]["payload"]["threadId"]),
            (&"orchestration.subscribeThread".into(), &"a".into())
        );
        assert_eq!(requests[1]["payload"].get("afterSequence"), None);

        state.receive(&chunk(&requests[1], &snapshot(41))).unwrap();
        assert_eq!(sent(&mut state), [json!({ "_tag": "Ack", "requestId": requests[1]["id"] })]);
        assert!(state.due().is_some());
        state.publish();
        assert_eq!(state.due(), None);
        assert!(matches!(updates.try_recv(), Ok(Update::Connection(Connection::Online(_)))));
        assert!(matches!(updates.try_recv(), Ok(Update::Thread(thread)) if &*thread.id == "a"));

        state.disconnected(&socket::Error::Lost.into());
        state.disconnected(&socket::Error::Lost.into());
        assert!(matches!(updates.try_recv(), Ok(Update::Connection(Connection::Offline(_)))));
        assert!(updates.try_recv().is_err(), "the same problem is reported once");
        connect(&mut state);
        let resumed = &sent(&mut state)[1]["payload"];
        assert_eq!((&resumed["afterSequence"], &resumed["eventLogId"]), (&41.into(), &"log".into()));
    }

    #[test]
    fn only_the_open_thread_is_kept_current() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        state.command(Command::Open(Some("a".into())));
        let first = sent(&mut state).pop().unwrap();
        state.command(Command::Open(Some("b".into())));
        let messages = sent(&mut state);
        assert_eq!(messages[0], json!({ "_tag": "Interrupt", "requestId": first["id"] }));
        assert_eq!(messages[1]["payload"]["threadId"], "b");
        state.receive(&chunk(&first, &snapshot(1))).unwrap();
        assert!(state.outbox.is_empty() && state.due().is_none(), "late answers are ignored");

        state.receive(&chunk(&messages[1], &snapshot(1))).unwrap();
        state.publish();
        for index in 0..KEPT_THREADS {
            state.command(Command::Open(Some(format!("t{index}").into())));
        }
        assert_eq!(state.threads.len(), KEPT_THREADS);
        assert!(state.threads.iter().all(|loaded| &*loaded.thread.id != "b"));
        while updates.try_recv().is_ok() {}
        state.command(Command::Open(Some("t3".into())));
        assert_eq!(&*state.threads[0].thread.id, "t3");
    }

    #[test]
    fn a_side_chat_is_kept_current_next_to_its_thread() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        state.command(Command::Open(Some("a".into())));
        state.command(Command::OpenSideChat(Some("s".into())));
        let requests = sent(&mut state);
        let threads = &requests[requests.len() - 2..];
        for (request, id) in threads.iter().zip(["a", "s"]) {
            assert_eq!(request["payload"]["threadId"], id, "neither takes the other's place");
            state.receive(&chunk(request, &snapshot(1))).unwrap();
        }
        state.publish();
        let shown = std::iter::from_fn(|| updates.try_recv().ok()).filter_map(|update| match update {
            Update::Thread(thread) => Some(thread.id),
            _ => None,
        });
        assert_eq!(shown.collect::<Vec<_>>(), ["a".into(), Id::from("s")]);

        // It stays while the user goes through other threads, and comes back with the connection.
        for index in 0..KEPT_THREADS {
            state.command(Command::Open(Some(format!("t{index}").into())));
        }
        assert!(state.loaded("s").is_some() && state.threads.len() == KEPT_THREADS);
        state.disconnected(&socket::Error::Lost.into());
        connect(&mut state);
        let threads: Vec<_> = sent(&mut state)
            .into_iter()
            .filter(|request| request["tag"] == "orchestration.subscribeThread")
            .map(|request| request["payload"]["threadId"].clone())
            .collect();
        assert_eq!(threads, [format!("t{}", KEPT_THREADS - 1), "s".to_owned()]);
        state.command(Command::OpenSideChat(None));
        assert_eq!(sent(&mut state).len(), 1, "only the side chat ends");
    }

    #[test]
    fn updates_that_do_not_fit_start_over() {
        let (mut state, _updates) = state();
        connect(&mut state);
        state.command(Command::Open(Some("a".into())));
        let mut request = sent(&mut state).pop().unwrap();
        let delta = json!({ "kind": "text-delta", "sequence": 50, "target": "turn-item", "id": "unknown", "offset": 7,
            "chunk": "x", "occurredAt": "2026-01-01T00:00:00.000Z" });
        for round in 1..=3 {
            state.receive(&chunk(&request, &snapshot(40))).unwrap();
            assert_eq!(state.apply(&Call::Thread("a".into()), &delta.to_string()), Applied::OutOfSync);
            let loaded = state.loaded("a").unwrap();
            assert_eq!(loaded.mismatches, round);
            loaded.subscribe_at = Some(Instant::now());
            sent(&mut state);
            state.on_time();
            request = sent(&mut state).pop().unwrap();
            assert_eq!(request["payload"].get("afterSequence"), None, "a snapshot is needed");
            assert_eq!(request["payload"].get("acceptTextDeltas").is_some(), round < TOLERATED_MISMATCHES);
        }
    }

    #[test]
    fn unanswered_requests_are_repeated_after_a_reconnection() {
        use crate::raster::{Fit, Space};
        let (mut state, mut updates) = state();
        let space = Space { width: 10, height: 10, fit: Fit::Icon };
        let image = ImageRequest { asset: Asset::ProjectFavicon { cwd: "/p".into(), path: None }, space };
        state.command(Command::LoadImage(image.clone()));
        connect(&mut state);
        let request = sent(&mut state).pop().unwrap();
        assert_eq!(request["payload"], json!({ "resource": { "_tag": "project-favicon", "cwd": "/p" } }));
        state.command(Command::LoadImage(image.clone()));
        assert!(state.outbox.is_empty(), "one request is enough");
        let url = json!({ "relativeUrl": format!("/api/assets/token/{NO_FAVICON}") });
        let exit = json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Success", "value": url } });
        state.receive(&exit.to_string()).unwrap();
        while let Ok(update) = updates.try_recv() {
            assert!(matches!(update, Update::Connection(_) | Update::Image(_, None)));
        }
        assert!(state.wanted.is_empty());
    }

    #[test]
    fn files_wait_for_a_connection_and_say_what_went_wrong() {
        let (mut state, mut updates) = state();
        let asset = Asset::Attachment { attachment_id: "image".into() };
        state.command(Command::LoadFile(asset.clone()));
        connect(&mut state);
        let request = sent(&mut state).pop().unwrap();
        let resource = json!({ "_tag": "attachment", "attachmentId": "image" });
        assert_eq!((&request["tag"], &request["payload"]["resource"]), (&"assets.createUrl".into(), &resource));
        // The connection goes away while the file is on its way.
        state.disconnected(&socket::Error::Lost.into());
        state.finish(Finished::File { asset: asset.clone(), file: Err(http::Error::Unreachable) });
        connect(&mut state);
        let request = sent(&mut state).pop().unwrap();
        assert_eq!(request["payload"]["resource"], resource, "it is asked for again");
        state.receive(&failure(&request, "It is gone")).unwrap();
        let answers = std::iter::from_fn(|| updates.try_recv().ok());
        let files: Vec<_> = answers.filter(|update| matches!(update, Update::File { .. })).collect();
        assert!(
            matches!(&files[..], [Update::File { asset: of, file: Err(reason) }] if *of == asset && reason == "It is gone"),
            "{files:?}"
        );
        assert!(state.wanted.is_empty());
    }

    #[test]
    fn the_user_can_end_the_wait_for_the_next_attempt() {
        let runtime = runtime::Builder::new_current_thread().build().unwrap();
        let (mut state, _updates) = state();
        let ((sender, mut commands), (_finished, mut results)) = (unbounded_channel(), unbounded_channel());
        sender.send(Command::Open(Some("a".into()))).unwrap();
        sender.send(Command::Reconnect).unwrap();
        assert!(!runtime.block_on(wait(&mut state, &mut commands, &mut results)));
        assert_eq!(state.open[0].as_deref(), Some("a"), "what was asked for meanwhile counts");
        drop(sender);
        assert!(runtime.block_on(wait(&mut state, &mut commands, &mut results)), "the interface is gone");
    }

    #[test]
    fn models_wait_for_what_shows_first() {
        let (mut state, mut updates) = state();
        state.command(Command::Open(Some("a".into())));
        connect(&mut state);
        let requests = sent(&mut state);
        assert_eq!(requests.len(), 2);
        let list = json!({ "kind": "snapshot", "snapshot": { "snapshotSequence": 1, "projects": [], "threads": [] } });
        for (request, answer, asks) in [(&requests[0], list, false), (&requests[1], snapshot(1), true)] {
            state.receive(&chunk(request, &answer)).unwrap();
            state.published_at -= PUBLISH_INTERVAL;
            state.on_time();
            assert_eq!(sent(&mut state).iter().any(|message| message["tag"] == "server.getConfig"), asks);
        }
        let exit = json!({ "_tag": "Success", "value": { "providers": [] } });
        state.receive(&json!({ "_tag": "Exit", "requestId": "3", "exit": exit }).to_string()).unwrap();
        assert!(std::iter::from_fn(|| updates.try_recv().ok()).any(|update| matches!(update, Update::Models(_))));
    }

    #[test]
    fn models_do_not_wait_for_a_thread_that_is_gone() {
        let (mut state, _updates) = state();
        state.command(Command::Open(Some("gone".into())));
        connect(&mut state);
        let request = sent(&mut state).pop().unwrap();
        let exit = json!({ "_tag": "Failure", "cause": [] });
        state.receive(&json!({ "_tag": "Exit", "requestId": request["id"], "exit": exit }).to_string()).unwrap();
        assert!(state.due().is_some());
        state.on_time();
        assert_eq!(sent(&mut state)[0]["tag"], "server.getConfig");
    }

    #[test]
    fn changes_are_added_up() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        state.command(Command::LoadChanges("/w".into()));
        let request = sent(&mut state).pop().unwrap();
        assert_eq!(request["tag"], "review.getDiffPreview");
        assert_eq!(
            (&request["payload"]["cwd"], &request["payload"]["sourceKind"]),
            (&"/w".into(), &"branch-range".into())
        );
        let file =
            |additions: u64, deletions: u64| json!({ "path": "a", "additions": additions, "deletions": deletions });
        let source = json!({ "kind": "branch-range", "baseRef": "origin/main", "headRef": "sorting", "files": [file(3, 1), file(4, 0)] });
        let value = json!({ "cwd": "/w", "sources": [source] });
        let exit = json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Success", "value": value } });
        state.receive(&exit.to_string()).unwrap();
        while let Ok(update) = updates.try_recv() {
            let Update::Changes { folder, changes } = update else { continue };
            assert_eq!(&*folder, "/w");
            let expected = Changes {
                branch: Some("sorting".into()),
                base: Some("origin/main".into()),
                additions: 7,
                deletions: 1,
            };
            assert_eq!(changes, Some(expected));
            return;
        }
        panic!("no answer");
    }

    #[test]
    fn urls_are_escaped() {
        assert_eq!(percent_encode("import:claude/é a-1._~"), "import%3Aclaude%2F%C3%A9%20a-1._~");
        assert_eq!([1, 2, 5, 60].map(|n| retry_after(n).as_millis()), [250, 500, 4000, 5000]);
    }

    #[test]
    fn terminals_come_back_after_a_reconnection() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        sent(&mut state);
        let key = terminal::Key { thread: "a".into(), terminal: "term-1".into() };
        let launch = terminal::Launch { project: "/p".into(), worktree: None };
        let grid = terminal::Grid { cols: 80, rows: 24 };
        let tell = |state: &mut State, command| state.command(Command::Terminal(key.clone(), command));
        tell(&mut state, TerminalCommand::Open { launch: launch.clone(), grid });
        tell(&mut state, TerminalCommand::Open { launch, grid });
        let request = sent(&mut state).pop().unwrap();
        assert!(state.outbox.is_empty(), "once is enough");
        assert_eq!((&request["tag"], &request["payload"]["cwd"]), (&"terminal.attach".into(), &"/p".into()));
        let write = |text: &str| TerminalCommand::Write { text: text.into(), is_reply: false };
        tell(&mut state, write("too early"));
        assert!(state.outbox.is_empty());
        let snapshot = json!({ "status": "running", "history": "$ ", "sequence": 1, "sessionGeneration": "g" });
        state.receive(&chunk(&request, &json!({ "type": "snapshot", "snapshot": snapshot }))).unwrap();
        let shown = std::iter::from_fn(|| updates.try_recv().ok())
            .any(|update| matches!(update, Update::Terminal(_, TerminalEvent::Replaced(text)) if text == "$ "));
        assert!(shown);
        sent(&mut state);
        tell(&mut state, write("ls\r"));
        let typed = sent(&mut state).pop().unwrap();
        assert_eq!((&typed["tag"], &typed["payload"]["data"]), (&"terminal.write".into(), &"ls\r".into()));

        state.disconnected(&socket::Error::Lost.into());
        connect(&mut state);
        let requests = sent(&mut state);
        let resumed = requests.iter().find(|request| request["tag"] == "terminal.attach").unwrap();
        assert_eq!(resumed["payload"]["afterSequence"], 1);
        assert!(requests.iter().all(|request| request["tag"] != "terminal.write"), "nothing runs twice");

        tell(&mut state, TerminalCommand::Close);
        let messages = sent(&mut state);
        assert_eq!(messages[0], json!({ "_tag": "Interrupt", "requestId": resumed["id"] }));
        assert_eq!(messages[1]["tag"], "terminal.close");
        state.receive(&failure(&messages[1], "Still busy")).unwrap();
        assert!(
            std::iter::from_fn(|| updates.try_recv().ok())
                .any(|update| matches!(update, Update::NotClosed(reason) if reason == "Still busy"))
        );
        assert!(state.wanted.is_empty());
    }

    fn success(request: &Value, value: &Value) -> String {
        json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Success", "value": value } }).to_string()
    }

    fn failure(request: &Value, message: &str) -> String {
        let cause = json!([{ "_tag": "Fail", "error": { "_tag": "SomeError", "message": message } }]);
        json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Failure", "cause": cause } }).to_string()
    }

    fn prompt(attachments: &[&str]) -> Arc<Prompt> {
        Arc::new(Prompt {
            id: "c".into(),
            thread: "a".into(),
            text: "Hello".into(),
            attachments: attachments.iter().map(|&id| id.into()).collect(),
            references: Vec::new(),
            model: serde_json::from_str(r#"{"instanceId":"i","model":"m"}"#).unwrap(),
            target: crate::prompt::Target::Thread { is_steer: false },
        })
    }

    fn uploaded(id: &str) -> Uploaded {
        Uploaded { kind: Kind::File, id: id.into(), name: "a.txt".into(), mime_type: "text/plain", size_bytes: 1 }
    }

    fn file() -> Arc<File> {
        Arc::new(File::new("a.txt", b"a".to_vec()).unwrap())
    }

    /// How the last prompt ended, if one did since the last call.
    fn end(updates: &mut UnboundedReceiver<Update>) -> Option<Result<(), String>> {
        std::iter::from_fn(|| updates.try_recv().ok())
            .filter_map(|update| match update {
                Update::Sent { result, .. } => Some(result),
                _ => None,
            })
            .last()
    }

    /// The answers about files since the last call.
    fn answers(updates: &mut UnboundedReceiver<Update>) -> Vec<files::Answer> {
        let answer = |update| match update {
            Update::Files(answer) => Some(answer),
            _ => None,
        };
        std::iter::from_fn(|| updates.try_recv().ok()).filter_map(answer).collect()
    }

    #[test]
    fn files_are_read_anew_and_found_once() {
        use files::{Answer, Problem, Request};
        let (mut state, mut updates) = state();
        connect(&mut state);
        sent(&mut state);
        let read = Request::Read { root: "/p".into(), path: "a.rs".into() };
        state.command(Command::Files(read.clone()));
        let first = sent(&mut state).pop().unwrap();
        state.command(Command::Files(read));
        let messages = sent(&mut state);
        assert_eq!(messages[0], json!({ "_tag": "Interrupt", "requestId": first["id"] }));
        let file = json!({ "relativePath": "a.rs", "contents": "x", "byteLength": 1, "truncated": false });
        state.receive(&success(&messages[1], &file)).unwrap();
        let read = answers(&mut updates);
        assert!(matches!(&read[..], [Answer::Read { file: Ok(file), .. }] if &*file.text == "x"), "{read:?}");

        for query in ["a", "ab"] {
            state.command(Command::Files(Request::Find { root: "/p".into(), query: query.into() }));
        }
        let messages = sent(&mut state);
        assert_eq!((messages.len(), &messages[1]["_tag"]), (3, &"Interrupt".into()));
        let entries = json!({ "entries": [{ "path": "ab", "kind": "file" }], "truncated": false });
        state.receive(&success(&messages[2], &entries)).unwrap();
        let found = answers(&mut updates);
        assert!(matches!(&found[..], [Answer::Found { query, listing: Ok(_), .. }] if &**query == "ab"), "{found:?}");

        let write = files::Write { root: "/p".into(), path: "a.rs".into(), text: "y".into(), replaces: None };
        state.command(Command::Files(Request::Write(write.into())));
        let request = sent(&mut state).pop().unwrap();
        let error = json!({ "_tag": "ProjectWriteFileError", "failure": "changed_on_disk", "message": "No" });
        let exit = json!({ "_tag": "Failure", "cause": [{ "_tag": "Fail", "error": error }] });
        state.receive(&json!({ "_tag": "Exit", "requestId": request["id"], "exit": exit }).to_string()).unwrap();
        let written = answers(&mut updates);
        assert!(matches!(&written[..], [Answer::Written { result: Err(Problem::Changed), .. }]), "{written:?}");
        assert!(state.wanted.is_empty());
    }

    #[test]
    fn prompts_wait_for_their_files() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        sent(&mut state);
        for id in ["one", "two"] {
            state.command(Command::Upload { id: id.into(), file: file() });
        }
        let requests = sent(&mut state);
        assert_eq!(
            (&requests[0]["tag"], &requests[0]["payload"]),
            (
                &"attachments.createUploadUrl".into(),
                &json!({ "type": "file", "name": "a.txt", "mimeType": "text/plain", "sizeBytes": 1 })
            )
        );
        state.finish(Finished::Upload { id: "one".into(), uploaded: Ok(uploaded("1")) });
        state.command(Command::Send(prompt(&["one", "two"])));
        assert!(state.outbox.is_empty(), "the second file is not there yet");
        state.finish(Finished::Upload { id: "two".into(), uploaded: Ok(uploaded("2")) });
        let request = sent(&mut state).pop().unwrap();
        assert_eq!(request["tag"], "orchestration.dispatchCommand");
        let ids = request["payload"]["attachments"].as_array().unwrap().iter().map(|file| &file["id"]);
        assert!(ids.eq(["1", "2"]));

        // A lost connection leaves open whether the server got it, so the same prompt goes out again.
        state.disconnected(&socket::Error::Lost.into());
        connect(&mut state);
        let repeated = sent(&mut state).pop().unwrap();
        assert_eq!(repeated["payload"], request["payload"]);
        state.receive(&success(&repeated, &json!({ "sequence": 1 }))).unwrap();
        assert_eq!(end(&mut updates), Some(Ok(())));
        assert!(state.uploads.is_empty() && state.prompts.is_empty() && state.wanted.is_empty());
    }

    #[test]
    fn pull_requests_are_read_again_after_the_server_forgot_them() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        sent(&mut state);
        while updates.try_recv().is_ok() {}
        let reference =
            Arc::new(Reference { project_id: "p".into(), host: None, repository: "acme/app".into(), number: 7 });
        state.command(Command::RefreshPullRequest(reference.clone()));
        let request = sent(&mut state).pop().unwrap();
        assert_eq!(request["tag"], "pullRequests.invalidate");
        assert_eq!(request["payload"]["reference"]["number"], 7);
        state.receive(&failure(&request, "Unknown method")).unwrap();
        let requests = sent(&mut state);
        let tags: Vec<_> = requests.iter().map(|request| &request["tag"]).collect();
        assert_eq!(tags, ["pullRequests.detail", "pullRequests.activity"]);

        let activity = json!({ "comments": [], "commits": [] });
        state.receive(&success(&requests[1], &activity)).unwrap();
        let Ok(Update::PullRequest { content: Ok(Content::Activity(_)), .. }) = updates.try_recv() else {
            panic!("the conversation should be there")
        };
        state.receive(&success(&requests[0], &json!({}))).unwrap();
        let Ok(Update::PullRequest { part: Part::Detail, content: Err(_), .. }) = updates.try_recv() else {
            panic!("an answer that says nothing is a failure")
        };
        assert!(state.wanted.is_empty());
    }

    #[test]
    fn changes_to_a_pull_request_are_never_sent_twice() {
        use crate::pull_request::change::Kind;
        let (mut state, mut updates) = state();
        let reference =
            Arc::new(Reference { project_id: "p".into(), host: None, repository: "acme/app".into(), number: 7 });
        let change = Arc::new(Change { reference, kind: Kind::Comment("Nice".into()) });
        let mut result = |state: &mut State| {
            assert!(!state.outbox.iter().any(|message| message.contains("pullRequests.comment")));
            loop {
                if let Update::PullRequestChanged { result, .. } = updates.try_recv().expect("an answer") {
                    return result;
                }
            }
        };
        state.command(Command::ChangePullRequest(change.clone()));
        assert_eq!(result(&mut state), Err(NOT_CONNECTED.into()));

        connect(&mut state);
        sent(&mut state);
        state.command(Command::ChangePullRequest(change.clone()));
        let request = sent(&mut state).pop().unwrap();
        assert_eq!((&request["tag"], &request["payload"]["body"]), (&"pullRequests.comment".into(), &"Nice".into()));
        state.disconnected(&socket::Error::Lost.into());
        connect(&mut state);
        assert!(result(&mut state).is_err(), "nobody knows whether it arrived");

        sent(&mut state);
        state.command(Command::ChangePullRequest(change));
        let request = sent(&mut state).pop().unwrap();
        state.receive(&success(&request, &json!({}))).unwrap();
        assert_eq!(result(&mut state), Ok(()));
    }

    #[test]
    fn a_failed_prompt_can_be_sent_again() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        state.command(Command::Upload { id: "one".into(), file: file() });
        let request = sent(&mut state).pop().unwrap();
        state.command(Command::Send(prompt(&["one"])));
        state.receive(&failure(&request, "No space\nat line 1")).unwrap();
        assert_eq!(end(&mut updates), Some(Err("No space".into())));

        // Another try with the same file.
        state.command(Command::Upload { id: "one".into(), file: file() });
        state.finish(Finished::Upload { id: "one".into(), uploaded: Ok(uploaded("1")) });
        sent(&mut state);
        state.command(Command::Send(prompt(&["one"])));
        let request = sent(&mut state).pop().unwrap();
        state.receive(&failure(&request, &"x".repeat(5000))).unwrap();
        let reason = end(&mut updates).unwrap().unwrap_err();
        assert_eq!(reason.chars().count(), LONGEST_REASON + 1);
        assert!(state.uploads.contains_key("one"), "the file is still there for the next attempt");
        state.command(Command::Send(prompt(&["one"])));
        assert_eq!(sent(&mut state).len(), 1);
    }

    #[test]
    fn files_that_no_prompt_needs_are_removed() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        for id in ["one", "two"] {
            state.command(Command::Upload { id: id.into(), file: file() });
        }
        state.finish(Finished::Upload { id: "one".into(), uploaded: Ok(uploaded("1")) });
        sent(&mut state);
        for (id, name) in [("one", "1"), ("two", "2")] {
            state.command(Command::Discard(id.into()));
            // The second one only arrives after it was removed.
            state.finish(Finished::Upload { id: id.into(), uploaded: Ok(uploaded(name)) });
            let messages = sent(&mut state);
            assert_eq!(messages[0]["tag"], "attachments.delete");
            assert_eq!(messages[0]["payload"], json!({ "attachmentId": name }));
        }
        assert!(state.wanted.is_empty());
        state.command(Command::Send(prompt(&["one"])));
        assert!(matches!(end(&mut updates), Some(Err(_))));
    }

    #[test]
    fn new_threads_start_from_the_default_branch() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        let mut checkout = |refs: Value, file: Value| {
            sent(&mut state);
            state.command(Command::LoadCheckout("/w".into()));
            let request = sent(&mut state).pop().unwrap();
            assert_eq!((&request["tag"], &request["payload"]["cwd"]), (&"vcs.listRefs".into(), &"/w".into()));
            state.receive(&success(&request, &refs)).unwrap();
            let request = sent(&mut state).pop().unwrap();
            assert_eq!(request["tag"], "projects.readFile");
            state.receive(&success(&request, &file)).unwrap();
            let found = std::iter::from_fn(|| updates.try_recv().ok()).find_map(|update| match update {
                Update::Checkout { checkout, .. } => Some(checkout),
                _ => None,
            });
            found.unwrap()
        };
        let branch = |name: &str, current: bool, is_default: bool| json!({ "name": name, "current": current, "isDefault": is_default, "worktreePath": null });
        let refs = json!({ "isRepo": true, "hasPrimaryRemote": true, "refs": [branch("fix", true, false), branch("main", false, true)] });
        assert_eq!(
            checkout(refs, json!({ "contents": r#"{"defaultThreadEnvMode":"worktree"}"# })),
            Checkout {
                is_repository: true,
                branch: Some("fix".into()),
                base: Some("main".into()),
                has_remote: true,
                prefers_worktree: Some(true)
            }
        );
        let refs = json!({ "isRepo": false, "hasPrimaryRemote": false, "refs": [] });
        assert_eq!(checkout(refs, json!({ "contents": "", "exists": false })), Checkout::default());
        assert!(state.wanted.is_empty() && state.checkouts.is_empty());
    }

    #[test]
    fn every_question_is_answered_once() {
        let (mut state, mut updates) = state();
        let ask = Ask::Create("Star map".into());
        state.command(Command::Ask(ask.clone()));
        let failed = |update| matches!(update, Ok(Update::Answered(answered, Err(_))) if answered == ask);
        assert!(failed(updates.try_recv()), "there is no connection");

        connect(&mut state);
        sent(&mut state);
        state.command(Command::Ask(ask.clone()));
        let request = sent(&mut state).pop().unwrap();
        assert_eq!((&request["tag"], &request["payload"]["name"]), (&"projects.createNew".into(), &"Star map".into()));
        let value = json!({ "projectId": "p", "workspaceRoot": "/srv/star-map" });
        let exit = json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Success", "value": value } });
        state.receive(&exit.to_string()).unwrap();
        let answers = std::iter::from_fn(|| updates.try_recv().ok());
        let answers = answers.filter(|update| matches!(update, Update::Answered(..))).collect::<Vec<_>>();
        assert!(matches!(&*answers, [Update::Answered(_, Ok(Answer::Created(created)))] if &*created.project == "p"));

        // The server may have made the project, so this does not ask a second time.
        state.command(Command::Ask(ask.clone()));
        state.disconnected(&socket::Error::Lost.into());
        assert!(failed(updates.try_recv()));
        connect(&mut state);
        assert!(sent(&mut state).iter().all(|message| message["tag"] != "projects.createNew"));
    }

    #[test]
    fn clones_are_followed() {
        let (mut state, mut updates) = state();
        connect(&mut state);
        sent(&mut state);
        state.call(Call::Clones);
        let request = sent(&mut state).pop().unwrap();
        let clones =
            json!([{ "projectId": "p", "destinationPath": "/srv/a", "phase": "running", "stage": "counting" }]);
        state.receive(&chunk(&request, &clones)).unwrap();
        let clones = std::iter::from_fn(|| updates.try_recv().ok()).find_map(|update| match update {
            Update::Clones(clones) => Some(clones),
            _ => None,
        });
        assert_eq!(clones.unwrap()[0].about(), "Counting objects");
    }
}
