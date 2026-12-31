//! Notices when T3 Code's theme changes.

use std::{
    ffi::OsStr,
    io,
    mem::MaybeUninit,
    os::{fd::OwnedFd, unix::ffi::OsStrExt},
    path::Path,
    thread,
    time::Duration,
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::inotify::{self, CreateFlags, ReadFlags, Reader, WatchFlags},
};
use tokio::sync::mpsc;

use super::{Choice, Places};

/// One change writes several files.
const SETTLE: Duration = Duration::from_millis(100);
/// How often to look for folders that weren't there yet.
const RETRY: Timespec = Timespec { tv_sec: 30, tv_nsec: 0 };

/// What [`follow`] finds out, one after the other.
pub type Choices = mpsc::UnboundedReceiver<Choice>;

/// Reads the theme, and then again whenever it changes. Every choice is sent only once.
pub fn follow() -> Choices {
    let (choices, receiver) = mpsc::unbounded_channel();
    // Without this thread the app has T3 Code's own look.
    _ = thread::Builder::new().name("theme".into()).spawn(move || run(&Places::of_this_computer(), &choices));
    receiver
}

fn run(places: &Places, choices: &mpsc::UnboundedSender<Choice>) {
    // Watching starts first, so that no change is missed.
    let mut watch = Watch::new(places);
    let mut last = places.read().unwrap_or_default();
    if choices.send(last.clone()).is_err() {
        return;
    }
    while let Ok(watch) = &mut watch {
        if watch.wait().is_err() {
            return;
        }
        thread::sleep(SETTLE);
        // Settings that can't be read are most likely about to change again.
        match places.read() {
            Ok(choice) if choice != last => last = choice,
            _ => continue,
        }
        if choices.send(last.clone()).is_err() {
            return;
        }
    }
}

struct Watch<'a> {
    places: &'a Places,
    events: OwnedFd,
    /// By the numbers of the watches, or `None` for a folder that isn't there.
    storage: Option<i32>,
    server: Option<i32>,
    themes: Option<i32>,
}

impl<'a> Watch<'a> {
    fn new(places: &'a Places) -> io::Result<Self> {
        let events = inotify::init(CreateFlags::CLOEXEC | CreateFlags::NONBLOCK)?;
        let mut watch = Self { places, events, storage: None, server: None, themes: None };
        watch.look();
        Ok(watch)
    }

    /// Starts to watch the folders that are there, and returns whether any of them is new.
    fn look(&mut self) -> bool {
        const REPLACED: WatchFlags = WatchFlags::CLOSE_WRITE.union(WatchFlags::MOVED_TO).union(WatchFlags::DELETE);
        let Self { places, events, .. } = self;
        let watch = |known: &mut Option<i32>, folder: &Path, flags| {
            let is_new = known.is_none();
            *known = known.or_else(|| inotify::add_watch(&*events, folder, flags | WatchFlags::ONLYDIR).ok());
            is_new && known.is_some()
        };
        // The desktop app keeps its files open while it writes to them.
        let storage = watch(&mut self.storage, &places.storage, REPLACED | WatchFlags::MODIFY);
        let server = watch(&mut self.server, &places.server, REPLACED | WatchFlags::CREATE);
        let themes = watch(&mut self.themes, &places.themes(), REPLACED | WatchFlags::MOVED_FROM);
        storage | server | themes
    }

    /// Returns when something about the theme may have changed.
    fn wait(&mut self) -> io::Result<()> {
        loop {
            let is_complete = self.storage.is_some() && self.server.is_some() && self.themes.is_some();
            let mut waiting = [PollFd::new(&self.events, PollFlags::IN)];
            match poll(&mut waiting, (!is_complete).then_some(&RETRY)) {
                Ok(_) | Err(rustix::io::Errno::INTR) => {}
                Err(error) => return Err(error.into()),
            }
            let has_changed = self.read_events()?;
            if self.look() || has_changed {
                return Ok(());
            }
        }
    }

    /// Reads everything that happened so far, and returns whether any of it matters.
    fn read_events(&mut self) -> io::Result<bool> {
        let mut has_changed = false;
        let mut buffer = [MaybeUninit::uninit(); 4096];
        let mut reader = Reader::new(&self.events, &mut buffer);
        loop {
            let event = match reader.next() {
                Ok(event) => event,
                Err(rustix::io::Errno::AGAIN) => return Ok(has_changed),
                Err(rustix::io::Errno::INTR) => continue,
                Err(error) => return Err(error.into()),
            };
            let folder = Some(event.wd());
            if event.events().contains(ReadFlags::IGNORED) {
                // The folder is gone. It may come back.
                for watch in [&mut self.storage, &mut self.server, &mut self.themes] {
                    watch.take_if(|watch| Some(*watch) == folder);
                }
                has_changed = true;
                continue;
            }
            let name = event.file_name().map(|name| OsStr::from_bytes(name.to_bytes()));
            has_changed |= if folder == self.server {
                // The server's database is in this folder, too.
                name.is_some_and(|name| {
                    ["settings.json", "environment-id", "themes"].iter().any(|known| *known == name)
                })
            } else if folder == self.storage {
                name.is_some_and(|name| {
                    Path::new(name).extension().is_some() || name.as_bytes().starts_with(b"MANIFEST")
                })
            } else {
                true
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use std::{fs, time::Instant};

    use super::{super::storage::tests::write, *};
    use crate::theme::Appearance;

    #[test]
    fn changes_are_noticed() {
        let folder = std::env::temp_dir().join(format!("r3code-theme-{}", std::process::id()));
        let places = Places { storage: folder.join("storage"), server: folder.join("server") };
        fs::create_dir_all(&places.server).unwrap();
        fs::write(places.server.join("environment-id"), "here").unwrap();
        write(&places.storage, &[("t3code:theme", "light")]);
        let (choices, mut received) = mpsc::unbounded_channel();
        let watched = places.clone();
        thread::spawn(move || run(&watched, &choices));
        let mut next = || {
            let started = Instant::now();
            loop {
                match received.try_recv() {
                    Ok(choice) => return choice.theme(Appearance::Light),
                    Err(_) if started.elapsed() > Duration::from_secs(10) => panic!("nothing was noticed"),
                    Err(_) => thread::sleep(Duration::from_millis(5)),
                }
            }
        };
        assert_eq!(next().appearance, Appearance::Light);

        write(&places.storage, &[("t3code:theme", "dark")]);
        assert_eq!(next().appearance, Appearance::Dark);

        // The server's folder for themes only appears together with the first theme.
        fs::create_dir(places.server.join("themes")).unwrap();
        let theme = r##"{"name": "Mine", "appearance": "light", "canvas": "#ffffff", "accent": "#0000ff"}"##;
        fs::write(places.server.join("themes/mine.json"), theme).unwrap();
        fs::write(places.server.join("new"), r#"{"defaultTheme": "mine"}"#).unwrap();
        fs::rename(places.server.join("new"), places.server.join("settings.json")).unwrap();
        let first = next();
        assert_eq!((first.appearance, first.palette.is_some()), (Appearance::Light, true));

        fs::write(places.server.join("themes/mine.json"), theme.replace("#0000ff", "#ff0000")).unwrap();
        assert_ne!(next().palette, first.palette);

        fs::remove_dir_all(&places.storage).unwrap();
        fs::remove_file(places.server.join("settings.json")).unwrap();
        assert_eq!(next().palette, None);
        fs::remove_dir_all(&folder).unwrap();
    }
}
