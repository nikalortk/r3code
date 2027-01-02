//! Web pages that the server's own browser shows. It sends pictures of them, and takes the keys
//! and clicks that are meant for them.

pub mod address;
pub mod keys;

use std::sync::{Arc, Mutex, PoisonError};

use serde::{Deserialize, Serialize};

use crate::{
    model::{Id, lenient, nullable},
    raster::Pixels,
};

/// The steps that pages can be zoomed in, in percent.
const ZOOM: [u16; 17] = [25, 33, 50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200, 250, 300, 400, 500];

/// Names one tab of a thread.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub thread: Id,
    pub tab: Id,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "_tag")]
pub enum Page {
    /// Nothing has been opened yet.
    #[default]
    Idle,
    Loading {
        url: Arc<str>,
        title: Arc<str>,
    },
    #[serde(rename = "Success")]
    Loaded {
        url: Arc<str>,
        title: Arc<str>,
    },
    #[serde(rename = "LoadFailed")]
    Failed {
        url: Arc<str>,
        title: Arc<str>,
        code: i64,
        description: Arc<str>,
        #[serde(default)]
        download: Option<Download>,
    },
}

impl Page {
    pub fn url(&self) -> Option<&Arc<str>> {
        match self {
            Self::Idle => None,
            Self::Loading { url, .. } | Self::Loaded { url, .. } | Self::Failed { url, .. } => Some(url),
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::Idle => "",
            Self::Loading { title, .. } | Self::Loaded { title, .. } | Self::Failed { title, .. } => title.trim(),
        }
    }
}

/// A file that a page gave instead of something to show.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Download {
    pub id: Arc<str>,
    pub file_name: Arc<str>,
}

/// Whether pages are light or dark.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Appearance {
    #[default]
    System,
    Light,
    Dark,
}

/// Someone wants the user to see a tab.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Reveal {
    pub id: Arc<str>,
    /// Whether the tab shows even if the user looks at something else.
    #[serde(default, rename = "force", deserialize_with = "nullable")]
    pub is_forced: bool,
}

/// What the server knows of a tab.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Tab {
    #[serde(rename = "tabId")]
    pub id: Id,
    #[serde(rename = "navStatus")]
    pub page: Page,
    #[serde(default)]
    pub can_go_back: bool,
    #[serde(default)]
    pub can_go_forward: bool,
    #[serde(default, rename = "colorScheme", deserialize_with = "forgiving")]
    pub appearance: Appearance,
    #[serde(default)]
    zoom_factor: Option<f32>,
    #[serde(default)]
    runtime: Option<Arc<str>>,
    #[serde(default)]
    reveal: Option<bool>,
    #[serde(default, rename = "revealRequest", deserialize_with = "lenient")]
    pub wants_reveal: Option<Reveal>,
    /// The tab whose page opened this one.
    #[serde(default, rename = "openerTabId")]
    pub opener: Option<Id>,
}

/// A value this client does not understand reads as the default.
fn forgiving<'de, D: serde::Deserializer<'de>, T: serde::de::DeserializeOwned + Default>(
    deserializer: D,
) -> Result<T, D::Error> {
    Ok(lenient(deserializer)?.unwrap_or_default())
}

impl Tab {
    /// Whether the server's browser shows it. Otherwise it is in T3 Code's desktop app.
    pub fn is_on_server(&self) -> bool {
        self.runtime.as_deref() == Some("server")
    }

    /// Whether only an agent needs it so far.
    pub fn is_hidden(&self) -> bool {
        self.is_on_server() && self.reveal == Some(false)
    }

    /// In percent.
    pub fn zoom(&self) -> u16 {
        (self.zoom_factor.unwrap_or(1.) * 100.).round() as u16
    }

    /// The page's title, or the place it is at.
    pub fn name(&self) -> Arc<str> {
        let title = self.page.title();
        if !title.is_empty() && self.page.url().is_none_or(|url| **url != *title) {
            return title.into();
        }
        self.page.url().and_then(|url| address::host(url)).map_or_else(|| "Browser".into(), Into::into)
    }
}

/// A change to a tab, which doesn't need control of its page.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Adjustment {
    Appearance(Appearance),
    /// In percent.
    Zoom(u16),
    /// Loads everything again, even what is known.
    HardReload,
    /// For all tabs, because they share them.
    ClearCookies,
    ClearCache,
}

/// The next larger or smaller zoom step, if there is one.
pub fn zoom_step(zoom: u16, is_in: bool) -> Option<u16> {
    if is_in { ZOOM.into_iter().find(|step| *step > zoom) } else { ZOOM.into_iter().rev().find(|step| *step < zoom) }
}

/// Says in plain words why a page did not load.
pub fn why(description: &str) -> &str {
    match description {
        "ERR_NAME_NOT_RESOLVED" | "ERR_NAME_RESOLUTION_FAILED" => "DNS address could not be found",
        "ERR_CONNECTION_REFUSED" => "Connection refused",
        "ERR_SOCKS_CONNECTION_FAILED" => "Could not reach this port on the environment",
        "ERR_CONNECTION_RESET" => "Connection was reset",
        "ERR_CONNECTION_CLOSED" => "Connection was closed",
        "ERR_CONNECTION_TIMED_OUT" | "ERR_TIMED_OUT" => "Connection timed out",
        "ERR_INTERNET_DISCONNECTED" => "No internet connection",
        "ERR_CERT_AUTHORITY_INVALID" => "Certificate authority is not trusted",
        "ERR_CERT_COMMON_NAME_INVALID" => "Certificate hostname mismatch",
        "ERR_CERT_DATE_INVALID" => "Certificate is expired or not yet valid",
        "ERR_TOO_MANY_REDIRECTS" => "Too many redirects",
        "" => "Network error",
        other => other,
    }
}

/// A server on the computer that T3 Code runs on, such as one for development.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalServer {
    pub host: Arc<str>,
    pub port: u16,
    pub url: Arc<str>,
    #[serde(default)]
    pub process_name: Option<Arc<str>>,
}

/// Who uses a page right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Controller {
    Agent,
    You,
    AnotherViewer,
    #[default]
    Unclaimed,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Control {
    /// Whether the user may use the page at all.
    pub can_operate: bool,
    pub controller: Controller,
    /// A question that stops the page until it is answered.
    #[serde(default)]
    pub dialog: Option<Dialog>,
}

impl Control {
    pub fn is_mine(&self) -> bool {
        self.can_operate && self.controller == Controller::You
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Dialog {
    #[serde(default)]
    pub dialog_id: Option<Arc<str>>,
    /// Such as "alert", "confirm" or "prompt".
    #[serde(rename = "type", default)]
    pub kind: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub message: Arc<str>,
    #[serde(default, deserialize_with = "nullable")]
    pub default_value: Arc<str>,
    /// Set when the page wants a name and a password.
    #[serde(default)]
    pub auth_challenge_id: Option<Arc<str>>,
}

/// The choices of one of the page's own fields. The browser draws them outside of the page.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectMenu {
    pub id: Arc<str>,
    pub options: Vec<SelectOption>,
    /// Below zero when none is chosen.
    pub selected_index: i32,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct SelectOption {
    pub label: Arc<str>,
    #[serde(default, deserialize_with = "nullable", rename = "disabled")]
    pub is_disabled: bool,
}

/// A page waits for files.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct FileChooser {
    pub id: Arc<str>,
    #[serde(rename = "multiple")]
    pub takes_many: bool,
}

/// What keeps pages from showing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// The server's computer is not ready. The command makes it so.
    HostSetup {
        needs_libraries: bool,
        command: Arc<str>,
    },
    Unavailable(Arc<str>),
    Refused,
}

/// The newest picture of a page. Older ones are not worth drawing.
#[derive(Debug, Default)]
pub struct Frames(Mutex<Option<Pixels>>);

impl Frames {
    /// Returns whether the one before has been taken.
    pub(crate) fn put(&self, frame: Pixels) -> bool {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).replace(frame).is_none()
    }

    pub fn take(&self) -> Option<Pixels> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner).take()
    }
}

/// How much room there is for a page.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// In the units that pages are laid out in.
    pub page: (u32, u32),
    /// On the screen.
    pub pixels: (u32, u32),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Button {
    #[default]
    None,
    Left,
    Middle,
    Right,
}

impl Button {
    /// Its bit among the buttons that are held.
    pub fn bit(self) -> u8 {
        match self {
            Self::None => 0,
            Self::Left => 1,
            Self::Right => 2,
            Self::Middle => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Press {
    Move,
    Down,
    Up,
}

/// The keys that are held with others, as the browser counts them.
pub fn modifiers(alt: bool, ctrl: bool, meta: bool, shift: bool) -> u8 {
    u8::from(alt) | u8::from(ctrl) << 1 | u8::from(meta) << 2 | u8::from(shift) << 3
}

/// What the user does with a page.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
pub enum Input {
    TakeControl,
    ReleaseControl,
    Mouse {
        action: Press,
        x: f32,
        y: f32,
        button: Button,
        buttons: u8,
        click_count: usize,
        modifiers: u8,
    },
    Wheel {
        x: f32,
        y: f32,
        delta_x: f32,
        delta_y: f32,
        modifiers: u8,
    },
    Key {
        action: Press,
        key: String,
        code: String,
        key_code: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        text: Option<String>,
        modifiers: u8,
    },
    /// Writes all at once, such as what was copied elsewhere.
    Text {
        text: String,
    },
    Navigate {
        url: String,
    },
    History {
        delta: i8,
    },
    Reload {},
    StopLoading,
    SelectMenu {
        id: Arc<str>,
        index: usize,
    },
    Dialog {
        #[serde(skip_serializing_if = "Option::is_none")]
        dialog_id: Option<Arc<str>>,
        accept: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        prompt_text: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        auth_challenge_id: Option<Arc<str>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        username: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        password: Option<String>,
    },
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn tab(page: &Value) -> Tab {
        let tab = json!({
            "threadId": "t", "tabId": "tab_1", "navStatus": page, "canGoBack": true, "canGoForward": false,
            "runtime": "server", "reveal": false, "colorScheme": "sepia", "updatedAt": "2026-01-01T00:00:00.000Z",
        });
        serde_json::from_str(&tab.to_string()).unwrap()
    }

    #[test]
    fn tabs_are_named_after_their_page() {
        let idle = tab(&json!({ "_tag": "Idle" }));
        assert_eq!((&*idle.name(), idle.zoom(), idle.appearance), ("Browser", 100, Appearance::System));
        assert!(idle.is_hidden() && idle.can_go_back);
        let page = |title: &str| tab(&json!({ "_tag": "Success", "url": "http://localhost:5173/a", "title": title }));
        assert_eq!(&*page(" Shop ").name(), "Shop");
        assert_eq!(&*page("").name(), "localhost:5173");
        let failed = json!({ "_tag": "LoadFailed", "url": "https://a.b/", "title": "", "code": -105,
            "description": "ERR_NAME_NOT_RESOLVED" });
        let Page::Failed { description, download: None, .. } = tab(&failed).page else { panic!() };
        assert_eq!(why(&description), "DNS address could not be found");
    }

    #[test]
    fn zoom_goes_in_steps() {
        assert_eq!(zoom_step(100, true), Some(110));
        assert_eq!(zoom_step(110, false), Some(100));
        assert_eq!(zoom_step(70, false), Some(67));
        assert_eq!((zoom_step(500, true), zoom_step(25, false)), (None, None));
    }

    #[test]
    fn input_is_written_as_the_server_reads_it() {
        let written = |input: &Input| serde_json::to_value(input).unwrap();
        assert_eq!(written(&Input::TakeControl), json!({ "type": "takeControl" }));
        assert_eq!(written(&Input::Reload {}), json!({ "type": "reload" }));
        let click = Input::Mouse {
            action: Press::Down,
            x: 1.5,
            y: 2.,
            button: Button::Left,
            buttons: Button::Left.bit(),
            click_count: 1,
            modifiers: modifiers(false, true, false, true),
        };
        assert_eq!(
            written(&click),
            json!({ "type": "mouse", "action": "down", "x": 1.5, "y": 2.0, "button": "left", "buttons": 1,
                "clickCount": 1, "modifiers": 10 })
        );
        let key = Input::Key {
            action: Press::Up,
            key: "a".into(),
            code: "KeyA".into(),
            key_code: 65,
            text: None,
            modifiers: 0,
        };
        assert_eq!(
            written(&key),
            json!({ "type": "key", "action": "up", "key": "a", "code": "KeyA", "keyCode": 65, "modifiers": 0 })
        );
        assert_eq!(written(&Input::SelectMenu { id: "1".into(), index: 2 })["type"], "selectMenu");
    }

    #[test]
    fn only_the_newest_frame_is_kept() {
        let frames = Frames::default();
        let frame = |width| Pixels::from_rgba(width, 1, vec![0; width as usize * 4]);
        assert!(frames.put(frame(1)));
        assert!(!frames.put(frame(2)), "the first one still waits");
        assert_eq!(frames.take().map(|frame| frame.width), Some(2));
        assert!(frames.put(frame(3)));
    }
}
