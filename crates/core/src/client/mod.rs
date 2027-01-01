//! The connection to a T3 Code server. It lives on a thread of its own, together with everything
//! that takes longer than a frame may: reading JSON and Markdown, and decoding images.

mod backend;
#[cfg(debug_assertions)]
mod dev;
mod http;
mod pairing;
mod session;
mod socket;

use std::{future::poll_fn, path::PathBuf, sync::Arc, task::Poll};

pub use hyper::body::Bytes;
use serde::Serialize;
use tokio::sync::mpsc;

pub use self::backend::{Changes, Checkout, Command, Connection, ThreadUpdate, Update};
pub use self::pairing::{Paired, pair};
pub(crate) use self::session::t3_home;
use crate::{
    model::{Host, Id},
    raster::Space,
};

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
    /// The environment that has it.
    pub host: Host,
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
    /// The id of the environment that has to answer. Any will do without this.
    pub environment: Option<Arc<str>>,
    /// Which one it is among all that the app is connected to.
    pub host: Host,
}

impl Options {
    /// Debug builds use fake models, unless they are given a server or `R3CODE_FAKE_MODELS=0`.
    pub fn from_env() -> Self {
        let read = |name| std::env::var(name).ok().filter(|value| !value.is_empty());
        let server = read("R3CODE_SERVER_URL");
        let fake_models =
            cfg!(debug_assertions) && server.is_none() && read("R3CODE_FAKE_MODELS").as_deref() != Some("0");
        Self { server, token: read("R3CODE_TOKEN"), fake_models, ..Self::default() }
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
    pub fn start(options: Options) -> (Self, mpsc::UnboundedReceiver<Update>) {
        let (commands, received) = mpsc::unbounded_channel();
        let (updates, receiver) = mpsc::unbounded_channel();
        // Without this thread the app shows that it is not connected.
        _ = std::thread::Builder::new().name("client".into()).spawn(move || backend::run(&options, received, updates));
        (Self(commands), receiver)
    }

    pub fn send(&self, command: Command) {
        _ = self.0.send(command);
    }
}

/// The client of every environment. The first is the one on this computer.
#[derive(Clone)]
pub struct Clients {
    all: Arc<[Client]>,
    paired: Arc<[Paired]>,
}

impl Clients {
    /// Connects to the server that `options` name, and to all computers that were paired.
    pub fn start(options: Options) -> (Self, Updates) {
        // Nothing real belongs next to fake models.
        let paired = if options.fake_models { Vec::new() } else { pairing::paired() };
        Self::start_with(options, paired)
    }

    fn start_with(options: Options, paired: Vec<Paired>) -> (Self, Updates) {
        let others =
            paired.iter().enumerate().map(|(index, paired)| Options { host: Host(index + 1), ..paired.options() });
        let (all, updates): (Vec<_>, Vec<_>) = std::iter::once(options).chain(others).map(Client::start).unzip();
        (Self { all: all.into(), paired: paired.into() }, Updates(updates))
    }

    pub fn send(&self, host: Host, command: Command) {
        if let Some(client) = self.all.get(host.0) {
            client.send(command);
        }
    }

    pub fn hosts(&self) -> impl Iterator<Item = Host> + use<> {
        (0..self.all.len()).map(Host)
    }

    /// Those on other computers, in the order of their hosts.
    pub fn paired(&self) -> &[Paired] {
        &self.paired
    }
}

/// What comes from all environments.
pub struct Updates(Vec<mpsc::UnboundedReceiver<Update>>);

impl Updates {
    /// Waits for the next update.
    pub async fn next(&mut self) -> Option<(Host, Update)> {
        poll_fn(|cx| {
            let mut is_over = true;
            for (index, updates) in self.0.iter_mut().enumerate() {
                match updates.poll_recv(cx) {
                    Poll::Ready(Some(update)) => return Poll::Ready(Some((Host(index), update))),
                    Poll::Ready(None) => {}
                    Poll::Pending => is_over = false,
                }
            }
            if is_over { Poll::Ready(None) } else { Poll::Pending }
        })
        .await
    }

    /// The next update, if it is already there.
    pub fn ready(&mut self) -> Option<(Host, Update)> {
        let mut all = self.0.iter_mut().enumerate();
        all.find_map(|(index, updates)| Some((Host(index), updates.try_recv().ok()?)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn updates_say_where_they_are_from() {
        let (first, second) = (mpsc::unbounded_channel(), mpsc::unbounded_channel());
        let mut updates = Updates(vec![first.1, second.1]);
        second.0.send(Update::NotPinned("b".into())).unwrap();
        assert!(matches!(updates.next().await, Some((Host(1), Update::NotPinned(_)))));
        assert!(updates.ready().is_none());
        drop(second.0);
        first.0.send(Update::NotPinned("a".into())).unwrap();
        assert!(matches!(updates.next().await, Some((Host(0), Update::NotPinned(_)))), "one that ended doesn't matter");
        drop(first.0);
        assert!(updates.next().await.is_none());
    }
}
