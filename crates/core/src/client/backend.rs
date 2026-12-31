//! Keeps the list of threads and the open thread current.

use std::{future::pending, sync::Arc, time::Duration};

use hyper::body::Bytes;
use rustc_hash::{FxHashMap, FxHashSet};
use serde::{Deserialize, Serialize};
use tokio::{
    runtime,
    sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel},
    task::spawn_blocking,
    time::{Instant, MissedTickBehavior, interval_at, sleep, sleep_until},
};

use super::{Asset, ImageRequest, Options, http, session, socket, socket::Socket};
use crate::{
    PROTOCOL_VERSION,
    model::{Environment, Id, TurnItem},
    models::Models,
    raster::{self, Pixels},
    shell::{Applied, Shell, ShellState},
    thread::ThreadState,
    timeline::{entry::Cache, rows::Timeline},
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

#[derive(Clone, Debug)]
pub enum Command {
    /// Shows this thread and keeps it current, instead of the one before.
    Open(Option<Id>),
    /// Loads what came before the oldest loaded turns.
    LoadHistory(Id),
    LoadImage(ImageRequest),
    /// Loads everything about a step, which threads only outline.
    LoadItem {
        thread: Id,
        item: Id,
    },
    /// Counts what changed in a folder's repository.
    LoadChanges(Arc<str>),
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
    Item {
        thread: Id,
        item: Id,
    },
    Changes(Arc<str>),
}

enum Finished {
    History { thread: Id, cursor: Arc<str>, page: Result<Bytes, http::Error> },
    Image(ImageRequest, Option<Pixels>),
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
    open: Option<Id>,
    /// The thread opened last comes first.
    threads: Vec<Loaded>,
    published_at: Instant,
    /// The answer is large, so it waits for everything that shows first.
    needs_configuration: bool,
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
            open: None,
            threads: Vec::new(),
            published_at: Instant::now() - PUBLISH_INTERVAL,
            needs_configuration: false,
            offline_reason: None,
        }
    }

    fn connected(&mut self, server: Arc<Server>, environment: Environment) {
        self.server = Some(server);
        self.offline_reason = None;
        _ = self.updates.send(Update::Connection(Connection::Online(environment.into())));
        self.call(Call::Shell);
        if let Some(open) = self.open.clone() {
            self.subscribe(&open);
        }
        self.needs_configuration = true;
        for call in self.wanted.clone() {
            self.call(call);
        }
    }

    fn disconnected(&mut self, error: &Error) {
        self.server = None;
        self.outbox.clear();
        self.calls.clear();
        let reason = error.to_string();
        if self.offline_reason.as_ref() != Some(&reason) {
            _ = self.updates.send(Update::Connection(Connection::Offline(reason.clone())));
            self.offline_reason = Some(reason);
        }
    }

    fn command(&mut self, command: Command) {
        match command {
            Command::Open(thread) => self.open(thread),
            Command::LoadHistory(thread) => self.load_history(&thread),
            Command::LoadImage(request) => self.want(Call::Image(request)),
            Command::LoadItem { thread, item } => self.want(Call::Item { thread, item }),
            Command::LoadChanges(folder) => self.want(Call::Changes(folder)),
            Command::Reconnect => {}
        }
    }

    fn want(&mut self, call: Call) {
        if self.wanted.insert(call.clone()) {
            self.call(call);
        }
    }

    fn open(&mut self, id: Option<Id>) {
        if self.open == id {
            return;
        }
        if let Some(before) = std::mem::replace(&mut self.open, id) {
            self.unsubscribe(&before);
        }
        let Some(id) = self.open.clone() else { return };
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
                self.threads.truncate(KEPT_THREADS);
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
        let call = Call::Thread(id.clone());
        if let Some(number) = self.calls.iter().find_map(|(&number, known)| (*known == call).then_some(number)) {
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
            Call::Item { thread, item } => {
                request(&id, "orchestration.getTurnItem", GetItem { thread_id: thread, item_id: item })
            }
            Call::Changes(folder) => {
                let payload =
                    Compare { cwd: folder, source_kind: BRANCH_RANGE, ignore_whitespace: true, metadata_only: true };
                request(&id, "review.getDiffPreview", payload)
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
            Call::Configuration | Call::Image(_) | Call::Item { .. } | Call::Changes(_) => Applied::Unchanged,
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
            files: Vec<File>,
        }
        #[derive(Deserialize)]
        struct File {
            additions: u64,
            deletions: u64,
        }

        let value = match exit {
            Exit::Success(value) => *value,
            Exit::Failure { .. } | Exit::Interrupted => None,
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
            }
            Call::Image(image) => {
                let url = value.and_then(|value| serde_json::from_str::<Url>(value).ok()).map(|url| url.relative_url);
                match url.filter(|url| !url.ends_with(NO_FAVICON)) {
                    Some(url) => self.fetch_image(image, url),
                    None => self.finish(Finished::Image(image, None)),
                }
            }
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
        }
        Ok(())
    }

    fn fetch_image(&self, request: ImageRequest, url: String) {
        let Some(server) = self.server.clone() else { return };
        let finished = self.finished.clone();
        tokio::spawn(async move {
            let space = request.space;
            let pixels = match http::get(&server.host, &url, None).await {
                Ok(file) => spawn_blocking(move || raster::decode(&file, space).ok()).await.ok().flatten(),
                Err(_) => None,
            };
            _ = finished.send(Finished::Image(request, pixels));
        });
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
        }
    }

    /// When [`Self::on_time`] has something to do next.
    fn due(&self) -> Option<Instant> {
        let open = self.open.as_ref().and_then(|open| self.threads.first().filter(|loaded| loaded.thread.id == *open));
        let has_changes = self.shell_changed || open.is_some_and(|open| open.is_changed);
        let publish = has_changes.then_some(self.published_at + PUBLISH_INTERVAL);
        let subscribe = open.and_then(|open| open.subscribe_at);
        publish.into_iter().chain(subscribe).min()
    }

    fn on_time(&mut self) {
        let now = Instant::now();
        if self.published_at + PUBLISH_INTERVAL <= now {
            self.publish();
            let open = self.open.clone();
            let is_answered = open
                .is_none_or(|open| self.loaded(&open).is_some_and(|open| open.thread.is_loaded() || open.failures > 0));
            if is_answered && std::mem::take(&mut self.needs_configuration) {
                self.call(Call::Configuration);
            }
        }
        if let Some(open) = self.open.clone()
            && self.loaded(&open).is_some_and(|open| open.subscribe_at.is_some_and(|at| at <= now))
        {
            self.subscribe(&open);
        }
    }

    /// Hands what changed to the interface.
    fn publish(&mut self) {
        if std::mem::take(&mut self.shell_changed) {
            self.published_at = Instant::now();
            _ = self.updates.send(Update::Shell(Arc::new(self.shell.shell().clone())));
        }
        let Some(open) = &self.open else { return };
        let Some(loaded) = self.threads.first_mut().filter(|loaded| loaded.thread.id == *open) else { return };
        let folder = self.shell.shell().folder(open);
        let has_moved = loaded.thread.is_loaded() && loaded.cache.folder() != folder;
        if (std::mem::take(&mut loaded.is_changed) || has_moved) && loaded.thread.is_loaded() {
            self.published_at = Instant::now();
            let timeline = Timeline::new(&loaded.thread, &mut loaded.cache, folder);
            _ = self.updates.send(Update::Thread(ThreadUpdate {
                id: open.clone(),
                timeline: Arc::new(timeline),
                has_history: loaded.thread.history_cursor().is_some(),
            }));
        }
    }
}

fn request(id: &str, tag: &str, payload: impl Serialize) -> String {
    ClientMessage::Request { id, tag, payload, headers: [] }.encode()
}

fn retry_after(attempts: u32) -> Duration {
    (FIRST_RETRY * 2u32.pow(attempts.clamp(1, 6) - 1)).min(LAST_RETRY)
}

/// Escapes everything that has a meaning in a URL.
fn percent_encode(text: &str) -> String {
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
    fn the_user_can_end_the_wait_for_the_next_attempt() {
        let runtime = runtime::Builder::new_current_thread().build().unwrap();
        let (mut state, _updates) = state();
        let ((sender, mut commands), (_finished, mut results)) = (unbounded_channel(), unbounded_channel());
        sender.send(Command::Open(Some("a".into()))).unwrap();
        sender.send(Command::Reconnect).unwrap();
        assert!(!runtime.block_on(wait(&mut state, &mut commands, &mut results)));
        assert_eq!(state.open.as_deref(), Some("a"), "what was asked for meanwhile counts");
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
}
