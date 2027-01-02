//! Tabs of the server's browser: which ones a thread has, and the pages that show here.

use std::{path::PathBuf, sync::Arc};

use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

use super::{
    backend::{Server, Update},
    page::{PageEvent, ToPage, show},
};
use crate::{
    browser::{Adjustment, Appearance, Download, Input, Key, LocalServer, Page, Room, Tab, address::Settings},
    model::{Id, nullable},
};

/// What the interface wants of the browser.
#[derive(Clone, Debug)]
pub enum BrowserCommand {
    /// Keeps the tabs of this thread current, instead of those of the one before.
    Follow(Option<Id>),
    Open {
        thread: Id,
        url: Option<String>,
        settings: Settings,
    },
    Close(Key),
    Adjust(Key, Adjustment),
    /// Shows a page in this much room, until [`Self::Leave`].
    Show(Key, Room),
    Leave(Key),
    /// Tries again to show a page.
    Retry(Key),
    Input(Key, Input),
    /// Keeps the list of servers on T3 Code's computer current, or no longer does.
    FindServers(bool),
    /// Stores a file that a page gave.
    Save {
        key: Key,
        download: Arc<str>,
        to: PathBuf,
    },
    /// Gives a page the files it waits for. None at all tells it that there won't be any.
    GiveFiles {
        key: Key,
        chooser: Arc<str>,
        files: Vec<PathBuf>,
    },
}

#[derive(Clone, Debug)]
pub enum BrowserEvent {
    /// All tabs of the thread that is followed.
    Tabs {
        thread: Id,
        tabs: Arc<[Tab]>,
    },
    Opened {
        thread: Id,
        result: Result<Tab, String>,
    },
    /// Why a tab could not be changed.
    NotChanged(String),
    Servers(Arc<[LocalServer]>),
    Page(Key, PageEvent),
    /// Why a file could not be stored, or be given to a page.
    FileProblem(String),
}

/// What a request to the server is for.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) enum BrowserCall {
    Events,
    Tabs(Id),
    /// The second part is the whole request.
    Open(Id, Arc<str>),
    Close(Key),
    Adjust(Key, Adjustment),
    Servers,
}

/// The server counts everything that happens to tabs, and starts over with a new epoch.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Moment {
    epoch: Arc<str>,
    revision: u64,
}

impl Moment {
    /// Whether the other one is known to be later.
    fn is_before(&self, other: &Self) -> bool {
        self.epoch == other.epoch && self.revision < other.revision
    }
}

struct Shown {
    room: Room,
    /// Without a connection, nobody listens.
    sender: Option<UnboundedSender<ToPage>>,
}

#[derive(Default)]
pub(super) struct Browsers {
    /// Whether the server has a browser at all.
    pub is_available: bool,
    /// Whether the list of local servers is wanted.
    pub finds_servers: bool,
    followed: Option<Id>,
    tabs: Vec<Tab>,
    /// Whether [`Self::tabs`] is complete.
    is_listed: bool,
    /// The last thing that is known to have happened to the tabs that are followed.
    newest: Option<Moment>,
    shown: FxHashMap<Key, Shown>,
}

/// What news about tabs lead to.
#[derive(Debug, PartialEq)]
pub(super) enum News {
    Nothing,
    Tabs,
    /// Something is missing, so the server has to list all tabs again.
    Gap,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct List {
    sessions: Vec<Tab>,
    server_epoch: Arc<str>,
    revision: u64,
}

/// What a kind of event does not have stays empty.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Event {
    #[serde(rename = "type")]
    kind: Box<str>,
    thread_id: Id,
    tab_id: Id,
    server_epoch: Arc<str>,
    revision: u64,
    /// The whole tab. Only failures do not have it.
    #[serde(default)]
    snapshot: Option<Tab>,
    #[serde(default, deserialize_with = "nullable")]
    url: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    title: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    code: i64,
    #[serde(default, deserialize_with = "nullable")]
    description: Arc<str>,
    #[serde(default)]
    download: Option<Download>,
    #[serde(default)]
    can_go_back: Option<bool>,
    #[serde(default)]
    can_go_forward: Option<bool>,
}

impl Browsers {
    pub fn followed(&self) -> Option<&Id> {
        self.followed.as_ref()
    }

    pub fn tabs(&self) -> Arc<[Tab]> {
        self.tabs.clone().into()
    }

    /// Returns whether that is another thread than before.
    pub fn follow(&mut self, thread: Option<Id>) -> bool {
        if self.followed == thread {
            return false;
        }
        (self.followed, self.is_listed, self.newest) = (thread, false, None);
        self.tabs.clear();
        true
    }

    /// Reads the tabs of a thread.
    pub fn list(&mut self, thread: &Id, raw: &str) -> News {
        if self.followed.as_ref() != Some(thread) {
            return News::Nothing;
        }
        let Ok(list) = serde_json::from_str::<List>(raw) else { return News::Nothing };
        let moment = Moment { epoch: list.server_epoch, revision: list.revision };
        if self.newest.as_ref().is_some_and(|newest| moment.is_before(newest)) {
            // Something happened while the list was on its way.
            return News::Gap;
        }
        (self.tabs, self.newest, self.is_listed) = (list.sessions, Some(moment), true);
        News::Tabs
    }

    /// Reads something that happened to a tab.
    pub fn apply(&mut self, raw: &str) -> News {
        let Ok(event) = serde_json::from_str::<Event>(raw) else { return News::Nothing };
        if self.followed.as_ref() != Some(&event.thread_id) {
            return News::Nothing;
        }
        let moment = Moment { epoch: event.server_epoch, revision: event.revision };
        let before = self.newest.clone();
        if let Some(before) = &before
            && (moment.is_before(before) || moment == *before)
        {
            return News::Nothing;
        }
        let is_same_server = before.is_none_or(|before| before.epoch == moment.epoch);
        self.newest = Some(moment);
        if !is_same_server {
            return News::Gap;
        }
        if !self.is_listed {
            return News::Nothing;
        }
        let place = self.tabs.iter().position(|tab| tab.id == event.tab_id);
        match (&*event.kind, event.snapshot, place) {
            (_, Some(snapshot), Some(place)) => self.tabs[place] = snapshot,
            (_, Some(snapshot), None) => self.tabs.push(snapshot),
            ("failed", None, Some(place)) => {
                let Event { url, title, code, description, download, .. } = event;
                let tab = &mut self.tabs[place];
                tab.page = Page::Failed { url, title, code, description, download };
                tab.can_go_back = event.can_go_back.unwrap_or(tab.can_go_back);
                tab.can_go_forward = event.can_go_forward.unwrap_or(tab.can_go_forward);
            }
            ("closed", None, Some(place)) => drop(self.tabs.remove(place)),
            _ => return News::Nothing,
        }
        News::Tabs
    }

    /// A tab that this app opened is there before the server says so to everyone.
    pub fn opened(&mut self, thread: &Id, tab: Tab) -> News {
        if self.followed.as_ref() != Some(thread) || self.tabs.iter().any(|known| known.id == tab.id) {
            return News::Nothing;
        }
        self.tabs.push(tab);
        News::Tabs
    }

    pub fn show(&mut self, key: Key, room: Room, server: Option<&Arc<Server>>, updates: &UnboundedSender<Update>) {
        if let Some(shown) = self.shown.get_mut(&key) {
            if shown.room != room {
                shown.room = room;
                self.tell(&key, ToPage::Room(room));
            }
            return;
        }
        self.shown.insert(key.clone(), Shown { room, sender: None });
        self.start(&key, server, updates);
    }

    /// Connects to a page that should show, whatever became of the last attempt.
    pub fn start(&mut self, key: &Key, server: Option<&Arc<Server>>, updates: &UnboundedSender<Update>) {
        let (Some(server), Some(shown)) = (server, self.shown.get_mut(key)) else { return };
        let (sender, messages) = unbounded_channel();
        shown.sender = Some(sender);
        tokio::spawn(show(server.clone(), key.clone(), shown.room, messages, updates.clone()));
    }

    pub fn leave(&mut self, key: &Key) {
        self.shown.remove(key);
    }

    pub fn shown(&self) -> Vec<Key> {
        self.shown.keys().cloned().collect()
    }

    pub fn tell(&self, key: &Key, message: ToPage) {
        if let Some(sender) = self.shown.get(key).and_then(|shown| shown.sender.as_ref()) {
            _ = sender.send(message);
        }
    }

    /// Pages end together with the connection.
    pub fn disconnected(&mut self) {
        self.is_listed = false;
        for shown in self.shown.values_mut() {
            shown.sender = None;
        }
    }
}

/// Asks for a new tab that is as the user's settings say.
pub(super) fn open_request(thread: &str, url: Option<&str>, settings: &Settings) -> String {
    #[derive(Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Open<'a> {
        thread_id: &'a str,
        runtime: &'a str,
        #[serde(skip_serializing_if = "Option::is_none")]
        url: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        viewport: Option<&'a serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        color_scheme: Option<&'a str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        zoom_factor: Option<f32>,
        #[serde(skip_serializing_if = "Option::is_none")]
        profile_id: Option<&'a str>,
    }
    let open = Open {
        thread_id: thread,
        runtime: "server",
        url,
        viewport: settings.viewport.as_ref(),
        color_scheme: settings.scheme.as_deref(),
        zoom_factor: settings.zoom,
        profile_id: settings.profile.as_deref(),
    };
    serde_json::to_string(&open).unwrap_or_default()
}

impl BrowserCall {
    /// The request's name, and what goes with it.
    pub fn request(&self) -> (&'static str, Box<RawValue>) {
        #[derive(Serialize)]
        struct Empty {}
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Thread<'a> {
            thread_id: &'a str,
        }
        #[derive(Default, Serialize)]
        #[serde(rename_all = "camelCase")]
        struct OfTab<'a> {
            thread_id: &'a str,
            tab_id: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            color_scheme: Option<Appearance>,
            #[serde(skip_serializing_if = "Option::is_none")]
            zoom_factor: Option<f64>,
            #[serde(skip_serializing_if = "Option::is_none")]
            hard_reload: Option<bool>,
            #[serde(skip_serializing_if = "Option::is_none")]
            clear: Option<&'a str>,
        }
        fn raw(payload: &impl Serialize) -> Box<RawValue> {
            serde_json::value::to_raw_value(payload).unwrap_or_default()
        }
        match self {
            Self::Events => ("subscribePreviewEvents", raw(&Empty {})),
            Self::Servers => ("subscribeDiscoveredLocalServers", raw(&Empty {})),
            Self::Tabs(thread) => ("preview.list", raw(&Thread { thread_id: thread })),
            Self::Open(_, request) => ("preview.open", RawValue::from_string(request.to_string()).unwrap_or_default()),
            Self::Close(key) => {
                ("preview.close", raw(&OfTab { thread_id: &key.thread, tab_id: &key.tab, ..OfTab::default() }))
            }
            Self::Adjust(key, adjustment) => {
                let mut tab = OfTab { thread_id: &key.thread, tab_id: &key.tab, ..OfTab::default() };
                match adjustment {
                    Adjustment::Appearance(appearance) => tab.color_scheme = Some(*appearance),
                    Adjustment::Zoom(percent) => tab.zoom_factor = Some(f64::from(*percent) / 100.),
                    Adjustment::HardReload => tab.hard_reload = Some(true),
                    Adjustment::ClearCookies => tab.clear = Some("cookies"),
                    Adjustment::ClearCache => tab.clear = Some("cache"),
                }
                ("preview.adjust", raw(&tab))
            }
        }
    }
}

/// Reads the servers that were found.
pub(super) fn servers(raw: &str) -> Option<Arc<[LocalServer]>> {
    #[derive(Deserialize)]
    struct Found {
        servers: Vec<LocalServer>,
    }
    serde_json::from_str::<Found>(raw).ok().map(|found| found.servers.into())
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn tab(id: &str, url: &str) -> Value {
        json!({ "threadId": "t", "tabId": id, "navStatus": { "_tag": "Success", "url": url, "title": "" },
            "canGoBack": false, "canGoForward": false, "runtime": "server", "colorScheme": "dark",
            "revealRequest": { "id": "1", "force": true } })
    }

    fn list(revision: u64, tabs: &[Value]) -> String {
        json!({ "sessions": tabs, "serverEpoch": "e", "revision": revision }).to_string()
    }

    fn event(kind: &str, epoch: &str, revision: u64, more: Value) -> String {
        let mut event = json!({ "type": kind, "threadId": "t", "tabId": "tab_1", "serverEpoch": epoch,
            "revision": revision, "createdAt": "" });
        event.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        event.to_string()
    }

    fn urls(browsers: &Browsers) -> Vec<&str> {
        browsers.tabs.iter().filter_map(|tab| tab.page.url()).map(|url| &**url).collect()
    }

    #[test]
    fn tabs_follow_what_happens_on_the_server() {
        let mut browsers = Browsers::default();
        let thread: Id = "t".into();
        assert!(browsers.follow(Some(thread.clone())));
        assert!(!browsers.follow(Some(thread.clone())));
        assert_eq!(browsers.list(&"other".into(), &list(9, &[])), News::Nothing);
        assert_eq!(browsers.list(&thread, &list(3, &[tab("tab_1", "http://a/")])), News::Tabs);
        let old = event("navigated", "e", 3, json!({ "snapshot": tab("tab_1", "http://old/") }));
        assert_eq!(browsers.apply(&old), News::Nothing, "the list has it already");
        let new = event("navigated", "e", 4, json!({ "snapshot": tab("tab_1", "http://b/") }));
        assert_eq!(browsers.apply(&new), News::Tabs);
        assert_eq!(urls(&browsers), ["http://b/"]);
        let failed = json!({ "url": "http://c/", "title": "", "code": -102, "description": "ERR_CONNECTION_REFUSED",
            "canGoBack": true });
        assert_eq!(browsers.apply(&event("failed", "e", 6, failed)), News::Tabs);
        assert!(matches!(browsers.tabs[0].page, Page::Failed { code: -102, .. }) && browsers.tabs[0].can_go_back);
        assert_eq!(browsers.apply(&event("closed", "e", 7, json!({}))), News::Tabs);
        assert!(browsers.tabs.is_empty());
        assert_eq!(browsers.apply(&event("later", "e", 8, json!({}))), News::Nothing);
        assert_eq!(browsers.apply(&event("closed", "new", 1, json!({}))), News::Gap, "the server started again");
    }

    #[test]
    fn a_list_that_is_too_old_is_asked_for_again() {
        let mut browsers = Browsers::default();
        let thread: Id = "t".into();
        browsers.follow(Some(thread.clone()));
        let opened = event("opened", "e", 5, json!({ "snapshot": tab("tab_1", "http://a/") }));
        assert_eq!(browsers.apply(&opened), News::Nothing, "there is no list yet");
        assert_eq!(browsers.list(&thread, &list(4, &[])), News::Gap);
        assert_eq!(browsers.list(&thread, &list(5, &[tab("tab_1", "http://a/")])), News::Tabs);
        assert_eq!(urls(&browsers), ["http://a/"]);
    }

    #[test]
    fn requests_say_only_what_matters() {
        let settings: Settings = serde_json::from_str(
            r#"{"browserDefaultViewport":{"_tag":"fill"},"browserDefaultAppearance":"dark","browserDefaultProfileId":"default"}"#,
        )
        .unwrap();
        let open: Value = serde_json::from_str(&open_request("t", Some("http://a/"), &settings)).unwrap();
        assert_eq!(
            open,
            json!({ "threadId": "t", "runtime": "server", "url": "http://a/", "viewport": { "_tag": "fill" },
                "colorScheme": "dark", "profileId": "default" })
        );
        let key = Key { thread: "t".into(), tab: "tab_1".into() };
        let (tag, payload) = BrowserCall::Adjust(key.clone(), Adjustment::Zoom(110)).request();
        assert_eq!((tag, payload.get()), ("preview.adjust", r#"{"threadId":"t","tabId":"tab_1","zoomFactor":1.1}"#));
        assert_eq!(BrowserCall::Close(key).request().1.get(), r#"{"threadId":"t","tabId":"tab_1"}"#);
    }
}
