//! One page of the server's browser: pictures of it arrive, and the user's input goes back.

use std::{
    future::pending,
    io,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};

use futures_util::{SinkExt, StreamExt};
use hyper::body::Bytes;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::{
    net::TcpStream,
    sync::mpsc::{UnboundedReceiver, UnboundedSender},
    task::{JoinHandle, spawn_blocking},
    time::{Instant, sleep_until},
};
use tokio_tungstenite::{
    WebSocketStream,
    tungstenite::{Message, protocol::CloseFrame},
};
use zune_core::{bytestream::ZCursor, colorspace::ColorSpace, options::DecoderOptions};
use zune_jpeg::JpegDecoder;

use super::{
    backend::{Server, Update, percent_encode},
    browsers::BrowserEvent,
    http, socket,
};
use crate::{
    browser::{Control, FileChooser, Frames, Input, Key, Room, SelectMenu, Trouble},
    model::new_id,
    raster::Pixels,
};

/// Pages are laid out again at most this often while their room changes.
const RESIZE_INTERVAL: Duration = Duration::from_millis(150);
/// A new picture size costs the browser more, so it waits until the room no longer changes.
const SETTLE: Duration = Duration::from_millis(300);
/// Pictures that are only a little too large stay as they are.
const TOLERATED_EXCESS: f32 = 0.85;
const FIRST_RETRY: Duration = Duration::from_millis(500);
const LAST_RETRY: Duration = Duration::from_secs(10);
const SETUP_COMMAND: &str = "sudo npx t3 browser setup";

const GONE: u16 = 4404;
const HOST_SETUP: u16 = 4503;
const UNAVAILABLE: u16 = 4500;
const REFUSED: [u16; 2] = [1008, 4401];

/// What the server takes at once.
const MOST_FILES: usize = 20;
const MOST_BYTES: u64 = 100 << 20;

/// What happens with a page that shows.
#[derive(Clone, Debug)]
pub enum PageEvent {
    /// There is a new picture.
    Frame(Arc<Frames>),
    /// How large the page is, in its own units.
    Viewport {
        width: f32,
        height: f32,
    },
    Control(Control),
    /// The connection to the page is gone. It comes back by itself.
    Disconnected,
    Trouble(Trouble),
    /// The page copied something.
    Clipboard(String),
    /// An agent moved its pointer, or clicked.
    Pointer {
        x: f32,
        y: f32,
        is_click: bool,
    },
    /// The page shows the choices of a field, or no longer does.
    Select(Option<SelectMenu>),
    Files(Option<FileChooser>),
    /// The page opened another tab.
    Popup(Arc<str>),
    Download(crate::browser::Download),
}

/// What to tell a page.
#[derive(Debug)]
pub(super) enum ToPage {
    Room(Room),
    Input(Input),
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
enum FromPage {
    FrameCapSupported,
    Viewport {
        width: f32,
        height: f32,
    },
    Control(Control),
    Clipboard {
        text: String,
    },
    Pointer {
        phase: Box<str>,
        x: f32,
        y: f32,
    },
    SelectMenu(SelectMenu),
    SelectMenuClosed {
        id: Arc<str>,
    },
    FileChooser(FileChooser),
    FileChooserClosed {
        id: Arc<str>,
    },
    Popup {
        tab_id: Arc<str>,
    },
    Download(crate::browser::Download),
    HostSetup(Setup),
    Unavailable {
        message: Arc<str>,
    },
    #[serde(other)]
    Unknown,
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct Setup {
    need: Box<str>,
    command: Arc<str>,
}

impl From<Setup> for Trouble {
    fn from(setup: Setup) -> Self {
        let command = if setup.command.is_empty() { SETUP_COMMAND.into() } else { setup.command };
        Self::HostSetup { needs_libraries: &*setup.need == "libraries", command }
    }
}

/// How a connection to a page ended.
enum End {
    /// Nobody looks at the page any more, or it can't show.
    Final(Option<Trouble>),
    Lost,
}

/// Shows a page until nobody sends messages any more.
pub(super) async fn show(
    server: Arc<Server>,
    key: Key,
    room: Room,
    mut messages: UnboundedReceiver<ToPage>,
    updates: UnboundedSender<Update>,
) {
    let mut room = room;
    let mut retry = FIRST_RETRY;
    let tell = |event| _ = updates.send(Update::Browser(BrowserEvent::Page(key.clone(), event)));
    loop {
        let path = format!(
            "/api/preview-stream/ws?threadId={}&tabId={}&maxWidth={}&maxHeight={}",
            percent_encode(&key.thread),
            percent_encode(&key.tab),
            room.pixels.0,
            room.pixels.1
        );
        let end = match socket::open(&server.host, &path, &server.token).await {
            Ok(socket) => {
                let mut page = Connected::new(socket, room, &tell);
                let end = page.run(&mut messages).await;
                room = page.room;
                if page.has_heard {
                    retry = FIRST_RETRY;
                }
                end
            }
            Err(socket::Error::Unauthorized | socket::Error::Incompatible) => End::Final(Some(Trouble::Refused)),
            Err(socket::Error::Lost) => End::Lost,
        };
        match end {
            End::Final(trouble) => {
                if let Some(trouble) = trouble {
                    tell(PageEvent::Trouble(trouble));
                }
                return;
            }
            End::Lost => tell(PageEvent::Disconnected),
        }
        let again = Instant::now() + retry;
        loop {
            tokio::select! {
                message = messages.recv() => match message {
                    Some(ToPage::Room(next)) => room = next,
                    // Nobody expects it to still happen later.
                    Some(ToPage::Input(_)) => {}
                    None => return,
                },
                () = sleep_until(again) => break,
            }
        }
        retry = (retry * 2).min(LAST_RETRY);
    }
}

struct Connected<'a> {
    socket: WebSocketStream<TcpStream>,
    tell: &'a (dyn Fn(PageEvent) + Sync),
    control: Control,
    room: Room,
    /// What the server was told.
    sent_room: Room,
    resize_at: Option<Instant>,
    cap_at: Option<Instant>,
    can_cap: bool,
    resized_at: Option<Instant>,
    frames: Arc<Frames>,
    /// The newest picture that is still to be read.
    waiting: Option<Bytes>,
    decoding: Option<JoinHandle<Option<Pixels>>>,
    select: Option<Arc<str>>,
    chooser: Option<Arc<str>>,
    trouble: Option<Trouble>,
    has_heard: bool,
}

impl<'a> Connected<'a> {
    fn new(socket: WebSocketStream<TcpStream>, room: Room, tell: &'a (dyn Fn(PageEvent) + Sync)) -> Self {
        Self {
            socket,
            tell,
            control: Control::default(),
            room,
            sent_room: room,
            resize_at: None,
            cap_at: None,
            can_cap: false,
            resized_at: None,
            frames: Arc::default(),
            waiting: None,
            decoding: None,
            select: None,
            chooser: None,
            trouble: None,
            has_heard: false,
        }
    }

    async fn run(&mut self, messages: &mut UnboundedReceiver<ToPage>) -> End {
        let end = loop {
            let due = self.resize_at.into_iter().chain(self.cap_at).min();
            let step = tokio::select! {
                biased;
                message = messages.recv() => match message {
                    Some(ToPage::Room(room)) => {
                        self.make_room(room);
                        Ok(())
                    }
                    Some(ToPage::Input(input)) => self.input(&input).await,
                    None => {
                        _ = self.socket.close(None).await;
                        return End::Final(None);
                    }
                },
                frame = async { match &mut self.decoding { Some(decoding) => decoding.await, None => pending().await } } => {
                    self.decoding = None;
                    if let Ok(Some(frame)) = frame && self.frames.put(frame) {
                        (self.tell)(PageEvent::Frame(self.frames.clone()));
                    }
                    self.decode();
                    Ok(())
                }
                () = async { match due { Some(due) => sleep_until(due).await, None => pending().await } } => {
                    self.on_time().await
                }
                message = self.socket.next() => match message {
                    Some(Ok(Message::Binary(frame))) => self.frame(frame).await,
                    Some(Ok(Message::Text(text))) => self.message(&text).await,
                    Some(Ok(Message::Close(frame))) => break self.closed(frame.as_ref()),
                    Some(Ok(_)) => Ok(()),
                    Some(Err(_)) | None => break self.trouble.take().map_or(End::Lost, |trouble| End::Final(Some(trouble))),
                },
            };
            if step.is_err() {
                break End::Lost;
            }
        };
        // What they belong to is gone with the connection.
        if self.select.take().is_some() {
            (self.tell)(PageEvent::Select(None));
        }
        if self.chooser.take().is_some() {
            (self.tell)(PageEvent::Files(None));
        }
        end
    }

    fn closed(&mut self, frame: Option<&CloseFrame>) -> End {
        let Some(frame) = frame else { return End::Lost };
        match u16::from(frame.code) {
            GONE => End::Final(None),
            HOST_SETUP => End::Final(Some(
                self.trouble
                    .take()
                    .unwrap_or_else(|| serde_json::from_str::<Setup>(&frame.reason).unwrap_or_default().into()),
            )),
            UNAVAILABLE => End::Final(Some(
                self.trouble.take().unwrap_or_else(|| Trouble::Unavailable(frame.reason.as_str().into())),
            )),
            code if REFUSED.contains(&code) => End::Final(Some(Trouble::Refused)),
            _ => End::Lost,
        }
    }

    async fn send(&mut self, message: &Value) -> Result<(), socket::Error> {
        Ok(self.socket.send(Message::text(message.to_string())).await?)
    }

    /// Sends what the user did, if the server would listen.
    async fn input(&mut self, input: &Input) -> Result<(), socket::Error> {
        if self.control.is_mine() || self.control.can_operate && *input == Input::TakeControl {
            self.send(&serde_json::to_value(input).unwrap_or_default()).await?;
        }
        Ok(())
    }

    async fn frame(&mut self, frame: Bytes) -> Result<(), socket::Error> {
        self.has_heard = true;
        // The server sends the next one then. An empty one only measures how long that takes.
        self.send(&json!({ "type": "ack" })).await?;
        if !frame.is_empty() {
            self.waiting = Some(frame);
            self.decode();
        }
        Ok(())
    }

    /// Reads the newest picture, unless another one is being read.
    fn decode(&mut self) {
        if self.decoding.is_none()
            && let Some(frame) = self.waiting.take()
        {
            self.decoding = Some(spawn_blocking(move || decode(&frame)));
        }
    }

    async fn message(&mut self, text: &str) -> Result<(), socket::Error> {
        let Ok(message) = serde_json::from_str::<FromPage>(text) else { return Ok(()) };
        let event = match message {
            FromPage::FrameCapSupported => {
                self.can_cap = true;
                return Ok(());
            }
            FromPage::Viewport { width, height } => {
                self.has_heard = true;
                PageEvent::Viewport { width, height }
            }
            FromPage::Control(control) => {
                let was_mine = std::mem::replace(&mut self.control, control.clone()).is_mine();
                if self.control.is_mine() && !was_mine {
                    self.resize().await?;
                }
                PageEvent::Control(control)
            }
            FromPage::Clipboard { text } => PageEvent::Clipboard(text),
            FromPage::Pointer { phase, x, y } => PageEvent::Pointer { x, y, is_click: &*phase == "click" },
            FromPage::SelectMenu(menu) => {
                self.select = Some(menu.id.clone());
                PageEvent::Select(Some(menu))
            }
            FromPage::SelectMenuClosed { id } if self.select.as_ref() == Some(&id) => {
                self.select = None;
                PageEvent::Select(None)
            }
            FromPage::FileChooser(chooser) => {
                self.chooser = Some(chooser.id.clone());
                PageEvent::Files(Some(chooser))
            }
            FromPage::FileChooserClosed { id } if self.chooser.as_ref() == Some(&id) => {
                self.chooser = None;
                PageEvent::Files(None)
            }
            FromPage::Popup { tab_id } => PageEvent::Popup(tab_id),
            FromPage::Download(download) => PageEvent::Download(download),
            FromPage::HostSetup(setup) => {
                // The server closes the connection right after this.
                self.trouble = Some(setup.into());
                return Ok(());
            }
            FromPage::Unavailable { message } => {
                self.trouble = Some(Trouble::Unavailable(message));
                return Ok(());
            }
            FromPage::SelectMenuClosed { .. } | FromPage::FileChooserClosed { .. } | FromPage::Unknown => {
                return Ok(());
            }
        };
        (self.tell)(event);
        Ok(())
    }

    fn make_room(&mut self, room: Room) {
        let now = Instant::now();
        self.room = room;
        let soonest = self.resized_at.map_or(now, |at| at + RESIZE_INTERVAL);
        self.resize_at.get_or_insert(soonest.max(now));
        self.cap_at = Some(now + SETTLE);
    }

    async fn on_time(&mut self) -> Result<(), socket::Error> {
        let now = Instant::now();
        if self.resize_at.is_some_and(|at| at <= now) {
            self.resize_at = None;
            if self.room.page != self.sent_room.page {
                self.resize().await?;
            }
        }
        if self.cap_at.is_some_and(|at| at <= now) {
            self.cap_at = None;
            if self.can_cap && needs_new_size(self.sent_room.pixels, self.room.pixels) {
                self.sent_room.pixels = self.room.pixels;
                let (width, height) = self.room.pixels;
                self.send(&json!({ "type": "frameCap", "maxWidth": width, "maxHeight": height })).await?;
            }
        }
        Ok(())
    }

    /// Gives the page the room that it has here.
    async fn resize(&mut self) -> Result<(), socket::Error> {
        if self.control.is_mine() {
            self.sent_room.page = self.room.page;
            self.resized_at = Some(Instant::now());
            let (width, height) = self.room.page;
            self.send(&json!({ "type": "resize", "width": width, "height": height })).await?;
        }
        Ok(())
    }
}

/// Whether pictures of one size are too small for another, or much too large.
fn needs_new_size(now: (u32, u32), wanted: (u32, u32)) -> bool {
    let is_larger = wanted.0 > now.0 || wanted.1 > now.1;
    let is_much_smaller = |now: u32, wanted: u32| (wanted as f32) < now as f32 * TOLERATED_EXCESS;
    is_larger || is_much_smaller(now.0, wanted.0) || is_much_smaller(now.1, wanted.1)
}

/// Reads a picture of a page.
fn decode(jpeg: &[u8]) -> Option<Pixels> {
    let options = DecoderOptions::new_fast().jpeg_set_out_colorspace(ColorSpace::BGRA);
    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(jpeg), options);
    let bgra = decoder.decode().ok()?;
    let info = decoder.info()?;
    let (width, height) = (info.width.into(), info.height.into());
    Some(Pixels { width, height, bgra, natural: (width, height), dark: None })
}

fn of_page(action: &str, key: &Key) -> String {
    let (thread, tab) = (percent_encode(&key.thread), percent_encode(&key.tab));
    format!("/api/preview-stream/{action}?threadId={thread}&tabId={tab}")
}

/// Stores a file that a page gave.
pub(super) async fn save(server: &Server, key: &Key, download: &str, to: PathBuf) -> Result<(), String> {
    let path = format!("{}&id={}", of_page("download", key), percent_encode(download));
    let file = http::get_file(&server.host, &path, &server.token).await.map_err(|error| error.to_string())?;
    let stored = spawn_blocking(move || std::fs::write(to, file)).await;
    stored.map_err(io::Error::other).flatten().map_err(|error| error.to_string())
}

/// Hands files to a page that waits for them.
pub(super) async fn give(server: &Server, key: &Key, chooser: &str, files: Vec<PathBuf>) -> Result<(), String> {
    let boundary = format!("r3code-{}", new_id());
    let form = {
        let boundary = boundary.clone();
        spawn_blocking(move || form(&files, &boundary)).await
    };
    let form = form.map_err(io::Error::other).flatten().map_err(|error| error.to_string())?;
    let path = format!("{}&chooser={}", of_page("upload", key), percent_encode(chooser));
    let kind = format!("multipart/form-data; boundary={boundary}");
    match http::post(&server.host, &path, Some(&server.token), &kind, form.into()).await {
        Ok(_) => Ok(()),
        Err(http::Error::Status(status)) if status.as_u16() == 409 => {
            Err("The page's file picker is no longer open.".into())
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Puts files together the way that web pages send them.
fn form(files: &[PathBuf], boundary: &str) -> io::Result<Vec<u8>> {
    let sizes = files.iter().map(|file| Ok(std::fs::metadata(file)?.len())).sum::<io::Result<u64>>()?;
    if files.len() > MOST_FILES || sizes > MOST_BYTES {
        return Err(io::Error::other("Pages take up to 20 files, and 100 MB together."));
    }
    let mut form = Vec::with_capacity(sizes as usize + 256 * (files.len() + 1));
    for file in files {
        let name = file_name(file);
        let head = format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        );
        form.extend_from_slice(head.as_bytes());
        form.extend_from_slice(&std::fs::read(file)?);
        form.extend_from_slice(b"\r\n");
    }
    form.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
    Ok(form)
}

/// A name that can't end the line it is in.
fn file_name(file: &Path) -> String {
    let name = file.file_name().unwrap_or_default().to_string_lossy();
    name.replace('"', "%22").replace('\r', "%0D").replace('\n', "%0A")
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tokio::{net::TcpListener, sync::mpsc::unbounded_channel, time::timeout};
    use tokio_tungstenite::{accept_hdr_async, tungstenite::handshake::server};

    use super::*;

    const ROOM: Room = Room { page: (800, 600), pixels: (1600, 1200) };

    fn key() -> Key {
        Key { thread: "t 1".into(), tab: "tab_1".into() }
    }

    fn jpeg(width: u32, height: u32) -> Vec<u8> {
        let image = image::RgbImage::from_pixel(width, height, image::Rgb([250, 10, 20]));
        let mut file = io::Cursor::new(Vec::new());
        image.write_to(&mut file, image::ImageFormat::Jpeg).unwrap();
        file.into_inner()
    }

    async fn event(updates: &mut UnboundedReceiver<Update>) -> PageEvent {
        let update = timeout(Duration::from_secs(5), updates.recv()).await.unwrap().unwrap();
        let Update::Browser(BrowserEvent::Page(of, event)) = update else { panic!("{update:?}") };
        assert_eq!(of, key());
        event
    }

    async fn heard(socket: &mut WebSocketStream<TcpStream>) -> Value {
        let message = timeout(Duration::from_secs(5), socket.next()).await.unwrap().unwrap().unwrap();
        serde_json::from_str(message.to_text().unwrap()).unwrap()
    }

    #[tokio::test]
    async fn pages_show_and_take_input_once_the_user_has_control() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server { host: listener.local_addr().unwrap().to_string(), token: "secret".into() };
        let ((messages, received), (updates, mut events)) = (unbounded_channel(), unbounded_channel());
        tokio::spawn(show(Arc::new(server), key(), ROOM, received, updates));

        let (stream, _) = listener.accept().await.unwrap();
        #[allow(clippy::result_large_err, reason = "the library wants it so")]
        let check = |request: &server::Request, response| {
            assert_eq!(request.uri().query(), Some("threadId=t%201&tabId=tab_1&maxWidth=1600&maxHeight=1200"));
            assert_eq!(request.headers()["authorization"], "Bearer secret");
            Ok(response)
        };
        let mut page = accept_hdr_async(stream, check).await.unwrap();
        page.send(Message::text(r#"{"type":"frameCapSupported"}"#)).await.unwrap();
        page.send(Message::text(r#"{"type":"viewport","width":800,"height":600}"#)).await.unwrap();
        assert!(matches!(event(&mut events).await, PageEvent::Viewport { width: 800., height: 600. }));

        page.send(Message::binary(jpeg(32, 16))).await.unwrap();
        assert_eq!(heard(&mut page).await, json!({ "type": "ack" }));
        let PageEvent::Frame(frames) = event(&mut events).await else { panic!() };
        let frame = frames.take().unwrap();
        assert_eq!((frame.width, frame.height, frame.bgra.len()), (32, 16, 32 * 16 * 4));
        assert!(frame.bgra[0] < 60 && frame.bgra[2] > 200 && frame.bgra[3] == 255, "{:?}", &frame.bgra[..4]);

        messages.send(ToPage::Input(Input::StopLoading)).unwrap();
        messages.send(ToPage::Input(Input::TakeControl)).unwrap();
        let control = |controller| {
            Message::text(
                json!({ "type": "control", "canOperate": true, "controller": controller, "generation": 1,
                "dialog": null })
                .to_string(),
            )
        };
        page.send(control("agent")).await.unwrap();
        assert!(matches!(event(&mut events).await, PageEvent::Control(control) if !control.is_mine()));
        messages.send(ToPage::Input(Input::StopLoading)).unwrap();
        messages.send(ToPage::Input(Input::TakeControl)).unwrap();
        assert_eq!(heard(&mut page).await, json!({ "type": "takeControl" }), "nothing else is allowed yet");
        page.send(control("you")).await.unwrap();
        assert_eq!(heard(&mut page).await, json!({ "type": "resize", "width": 800, "height": 600 }));
        messages.send(ToPage::Input(Input::StopLoading)).unwrap();
        assert_eq!(heard(&mut page).await, json!({ "type": "stopLoading" }));
        messages.send(ToPage::Room(Room { page: (700, 600), pixels: (1000, 1200) })).unwrap();
        assert_eq!(heard(&mut page).await, json!({ "type": "resize", "width": 700, "height": 600 }));
        assert_eq!(heard(&mut page).await, json!({ "type": "frameCap", "maxWidth": 1000, "maxHeight": 1200 }));

        drop(messages);
        assert!(timeout(Duration::from_secs(5), page.next()).await.is_ok(), "it ends with its last message");
    }

    #[tokio::test]
    async fn trouble_is_told_and_ends_it() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = Server { host: listener.local_addr().unwrap().to_string(), token: "secret".into() };
        let ((_messages, received), (updates, mut events)) = (unbounded_channel(), unbounded_channel());
        let task = tokio::spawn(show(Arc::new(server), key(), ROOM, received, updates));
        let (stream, _) = listener.accept().await.unwrap();
        let mut page = tokio_tungstenite::accept_async(stream).await.unwrap();
        let close = CloseFrame { code: HOST_SETUP.into(), reason: r#"{"need":"libraries","command":"fix it"}"#.into() };
        page.close(Some(close)).await.unwrap();
        let expected = Trouble::HostSetup { needs_libraries: true, command: "fix it".into() };
        assert!(matches!(event(&mut events).await, PageEvent::Trouble(trouble) if trouble == expected));
        timeout(Duration::from_secs(5), task).await.unwrap().unwrap();
    }

    #[test]
    fn pictures_keep_their_size_while_it_nearly_fits() {
        assert!(!needs_new_size((1000, 1000), (1000, 900)));
        assert!(needs_new_size((1000, 1000), (1001, 900)));
        assert!(needs_new_size((1000, 1000), (1000, 800)));
    }

    #[test]
    fn forms_hold_whole_files() {
        let file = std::env::temp_dir().join(format!("r3code-\"form\"-{}.txt", std::process::id()));
        std::fs::write(&file, "hello\r\n").unwrap();
        let form = String::from_utf8(form(std::slice::from_ref(&file), "b").unwrap()).unwrap();
        std::fs::remove_file(&file).unwrap();
        assert!(
            form.starts_with("--b\r\nContent-Disposition: form-data; name=\"file\"; filename=\"r3code-%22form%22-")
        );
        assert!(form.ends_with("\r\n\r\nhello\r\n\r\n--b--\r\n"));
        assert_eq!(super::form(&[], "b").unwrap(), b"--b--\r\n", "the user wants none");
    }
}
