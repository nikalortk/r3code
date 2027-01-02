//! The connection to a T3 Code server. It lives on a thread of its own, together with everything
//! that takes longer than a frame may: reading JSON and Markdown, and decoding images.

mod backend;
mod browsers;
#[cfg(debug_assertions)]
mod dev;
mod http;
mod page;
mod session;
mod socket;
mod terminals;

use std::{
    path::{Path, PathBuf},
    sync::Arc,
};

pub use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::mpsc;

pub use self::backend::{Changes, Checkout, Command, Connection, ThreadUpdate, Update};
pub use self::browsers::{BrowserCommand, BrowserEvent};
pub use self::page::PageEvent;
pub use self::terminals::{TerminalCommand, TerminalEvent};
pub(crate) use self::{backend::percent_encode, session::t3_home};
use crate::{browser::address::Settings, model::Id, raster::Space};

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
    },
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
pub struct Client {
    commands: mpsc::UnboundedSender<Command>,
    t3_home: Arc<Path>,
}

impl Client {
    pub fn start(options: Options) -> (Self, Updates) {
        let (commands, received) = mpsc::unbounded_channel();
        let (updates, receiver) = mpsc::unbounded_channel();
        let t3_home = options.t3_home().into();
        // Without this thread the app shows that it is not connected.
        _ = std::thread::Builder::new().name("client".into()).spawn(move || backend::run(&options, received, updates));
        (Self { commands, t3_home }, Updates(receiver))
    }

    pub fn send(&self, command: Command) {
        _ = self.commands.send(command);
    }

    /// How T3 Code's settings say that new browser tabs are.
    pub fn browser_settings(&self) -> Settings {
        Settings::read(&self.t3_home)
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
