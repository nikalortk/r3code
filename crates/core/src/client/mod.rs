//! The connection to a T3 Code server. It lives on a thread of its own, together with everything
//! that takes longer than a frame may: reading JSON and Markdown, and decoding images.

mod backend;
#[cfg(debug_assertions)]
mod dev;
mod http;
mod pull_requests;
mod session;
mod socket;
mod terminals;
mod web;

use std::{path::PathBuf, sync::Arc};

pub use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::mpsc;

pub use self::backend::{Changes, Checkout, Command, Connection, ThreadUpdate, Update};
pub use self::pull_requests::{DiffEvent, DiffRequest};
pub use self::terminals::{TerminalCommand, TerminalEvent};
pub(crate) use self::{backend::percent_encode, session::t3_home};
use crate::{model::Id, raster::Space};

/// An image the server can provide.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize)]
#[serde(tag = "_tag", rename_all = "kebab-case", rename_all_fields = "camelCase")]
pub enum Asset {
    Attachment {
        attachment_id: Arc<str>,
    },
    /// A file for a prompt that is still being written. It comes from this app, not from the server.
    #[serde(skip)]
    Upload(Id),
    /// A file an agent looked at or shows in its reply.
    MediaFile {
        thread_id: Id,
        path: Arc<str>,
    },
    /// A file in the folder that a new thread will work in.
    DraftWorkspaceFile {
        cwd: Arc<str>,
        path: Arc<str>,
    },
    ProjectFavicon {
        cwd: Arc<str>,
        #[serde(skip_serializing_if = "Option::is_none")]
        path: Option<Arc<str>>,
    },
    /// An image on GitHub, which private repositories only show to those who are signed in.
    GithubMedia {
        cwd: Arc<str>,
        url: Arc<str>,
        /// The repository of the text that shows it, such as "owner/name".
        #[serde(skip_serializing_if = "Option::is_none")]
        repository: Option<Arc<str>>,
    },
    /// An image on the web. This app loads it, not the server.
    #[serde(skip)]
    Web(Arc<str>),
}

impl Asset {
    /// An image that a text about a repository on GitHub shows.
    pub fn in_text(url: &str, folder: Option<&Arc<str>>, repository: Option<&Arc<str>>) -> Self {
        match (folder, github_media(url)) {
            (Some(folder), Some(url)) => {
                Self::GithubMedia { cwd: folder.clone(), url: url.into(), repository: repository.cloned() }
            }
            _ => Self::Web(if url.starts_with("//") { format!("https:{url}").into() } else { url.into() }),
        }
    }
}

/// Where the bytes of an image on GitHub are, if it is one that may only show to those who are
/// signed in. Links that are signed already work for everyone.
fn github_media(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?.split('#').next()?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    match &*host {
        "raw.githubusercontent.com" | "media.githubusercontent.com" => return Some(format!("https://{host}/{path}")),
        "github.com" | "www.github.com" => {}
        _ => return None,
    }
    let path = path.split('?').next()?;
    let parts: Vec<&str> = path.split('/').collect();
    if parts.iter().any(|part| part.is_empty()) {
        return None;
    }
    match parts[..] {
        ["user-attachments", "assets", _] | [_, _, "assets", _, _] | [_, _, "releases", "download", _, _] => {
            Some(format!("https://github.com/{path}"))
        }
        [owner, name, "raw" | "blob", ref file @ ..] if !file.is_empty() => {
            Some(format!("https://raw.githubusercontent.com/{owner}/{name}/{}", file.join("/")))
        }
        _ => None,
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageRequest {
    pub asset: Asset,
    pub space: Space,
}

/// Which server to use. Without options, that is the one T3 Code runs on this computer.
#[derive(Clone, Debug, Default)]
pub struct Options {
    /// Such as "http://127.0.0.1:3773".
    pub server: Option<String>,
    pub token: Option<String>,
    /// Start a server of our own that only has fake models. Only debug builds can.
    pub fake_models: bool,
}

impl Options {
    /// Debug builds use fake models, unless they are given a server or `R3CODE_FAKE_MODELS=0`.
    pub fn from_env() -> Self {
        let read = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
        let server = read("R3CODE_SERVER_URL");
        let fake_models =
            cfg!(debug_assertions) && server.is_none() && read("R3CODE_FAKE_MODELS").as_deref() != Some("0");
        Self { server, token: read("R3CODE_TOKEN"), fake_models }
    }

    /// T3 Code's folder.
    fn t3_home(&self) -> PathBuf {
        #[cfg(debug_assertions)]
        if self.fake_models {
            return dev::home();
        }
        t3_home()
    }

    /// Makes sure that the server these options name runs.
    async fn start_server(&self) -> Result<(), session::Error> {
        #[cfg(debug_assertions)]
        if self.fake_models {
            return dev::start().await;
        }
        Ok(())
    }
}

/// Talks to the thread that is connected to the server. That thread ends when this is dropped.
#[derive(Clone)]
pub struct Client(mpsc::UnboundedSender<Command>);

impl Client {
    pub fn start(options: Options) -> (Self, Updates) {
        let (commands, received) = mpsc::unbounded_channel();
        let (updates, receiver) = mpsc::unbounded_channel();
        // Without this thread the app shows that it is not connected.
        _ = std::thread::Builder::new().name("client".into()).spawn(move || backend::run(&options, received, updates));
        (Self(commands), Updates(receiver))
    }

    pub fn send(&self, command: Command) {
        _ = self.0.send(command);
    }
}

pub struct Updates(mpsc::UnboundedReceiver<Update>);

impl Updates {
    /// Waits for the next update.
    pub async fn next(&mut self) -> Option<Update> {
        self.0.recv().await
    }

    /// The next update, if it is already there.
    pub fn ready(&mut self) -> Option<Update> {
        self.0.try_recv().ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn images_on_github_need_the_users_access() {
        let folder: Arc<str> = "/p".into();
        let place = |url: &str| match Asset::in_text(url, Some(&folder), None) {
            Asset::GithubMedia { url, .. } => format!("server {url}"),
            Asset::Web(url) => format!("web {url}"),
            other => panic!("{other:?}"),
        };
        let attachment = "https://github.com/user-attachments/assets/12-ab";
        assert_eq!(place(attachment), format!("server {attachment}"));
        let raw = "https://raw.githubusercontent.com/o/r/main/a b.png";
        assert_eq!(place(raw), format!("server {raw}"));
        for form in ["blob", "raw"] {
            let file = format!("https://github.com/o/r/{form}/main/a b.png?raw=true");
            assert_eq!(place(&file), format!("server {raw}"));
        }
        for url in [
            "https://github.com/o/r",
            "https://github.com/o/r/raw/",
            "https://private-user-images.githubusercontent.com/1/2.png?jwt=x",
            "https://img.shields.io/badge/a-b",
        ] {
            assert_eq!(place(url), format!("web {url}"), "it needs nothing, or is signed already");
        }
        assert_eq!(place("//a.b/c.png"), "web https://a.b/c.png");
        assert!(matches!(Asset::in_text(attachment, None, None), Asset::Web(_)));
    }
}
