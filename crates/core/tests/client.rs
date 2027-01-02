//! Runs the client against a small server that speaks T3 Code's protocol.

use std::{io::Cursor, sync::Arc, time::Duration};

use futures_util::{SinkExt, StreamExt};
use r3code_core::{
    attachment::File,
    client::{Asset, Client, Command, Connection, ImageRequest, Options, Update, Updates},
    edit::{Change, Edit},
    model::{Author, ModelSelection},
    prompt::{Prompt, Target, Workspace},
    raster::{Fit, Space},
    search::MessageQuery,
    time::Ts,
    timeline::rows::{Kind, Open},
    usage::{self, Period},
};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    sync::mpsc,
    time::timeout,
};
use tokio_tungstenite::tungstenite::{
    Message,
    handshake::server::{ErrorResponse, Request, Response},
};

const AT: &str = "2026-01-01T00:00:00.000Z";
const FILE: &[u8] = b"Some notes";

fn item(id: &str, ordinal: u32, text: &str) -> Value {
    json!({ "visibility": "local", "sourceThreadId": "a", "item": {
        "id": id, "threadId": "a", "runId": format!("run-{id}"), "ordinal": ordinal, "status": "completed", "type": "assistant_message",
        "messageId": id, "text": text, "startedAt": AT, "completedAt": AT, "updatedAt": AT } })
}

fn picture() -> Vec<u8> {
    let mut file = Vec::new();
    let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([1, 2, 3, 255]));
    image.write_to(&mut Cursor::new(&mut file), image::ImageFormat::Png).unwrap();
    file
}

fn answer(request: &str) -> (&'static str, Vec<u8>) {
    if request.starts_with("GET /.well-known/t3/environment ") {
        return ("200 OK", br#"{"environmentId":"test","label":"Test","orchestrationProtocolVersion":2}"#.to_vec());
    }
    if request.starts_with("GET /api/orchestration/threads/a/history?cursor=older%2F1 ")
        && request.to_lowercase().contains("authorization: bearer secret")
    {
        let page = json!({ "snapshotSequence": 3, "items": [item("old", 1, "Before")], "nextCursor": null, "hasMoreHistory": false });
        return ("200 OK", page.to_string().into());
    }
    if request.starts_with("GET /api/assets/token/image.png ") {
        return ("200 OK", picture());
    }
    ("404 Not Found", Vec::new())
}

/// Accepts one certain file.
async fn take_file(head: &str, stream: &mut TcpStream) -> (&'static str, Vec<u8>) {
    let head = head.to_lowercase();
    let mut file = vec![0; FILE.len()];
    stream.read_exact(&mut file).await.unwrap();
    let is_right = head.starts_with("post /api/attachments/upload/token ")
        && head.contains("content-type: text/plain\r\n")
        && head.contains(&format!("content-length: {}\r\n", FILE.len()))
        && file == FILE;
    (if is_right { "204 No Content" } else { "400 Bad Request" }, Vec::new())
}

async fn serve(mut stream: TcpStream, requests: mpsc::UnboundedSender<Value>) {
    let mut start = [0; 8];
    while stream.peek(&mut start).await.unwrap() < start.len() {}
    if !start.starts_with(b"GET /ws") {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(stream.read_u8().await.unwrap());
        }
        let head = String::from_utf8(request).unwrap();
        let (status, body) =
            if head.starts_with("POST ") { take_file(&head, &mut stream).await } else { answer(&head) };
        let head = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n", body.len());
        stream.write_all(head.as_bytes()).await.unwrap();
        stream.write_all(&body).await.unwrap();
        return;
    }
    #[allow(clippy::result_large_err, reason = "the library's callback returns this type")]
    let check = |request: &Request, response: Response| -> Result<Response, ErrorResponse> {
        assert_eq!(request.headers()["authorization"], "Bearer secret");
        assert_eq!(request.uri().query(), Some("orchestrationProtocol=2"));
        Ok(response)
    };
    let mut socket = tokio_tungstenite::accept_hdr_async(stream, check).await.unwrap();
    while let Some(Ok(message)) = socket.next().await {
        let Ok(text) = message.into_text() else { return };
        let Ok(request) = serde_json::from_str::<Value>(&text) else { continue };
        let resumes = request["payload"].get("afterSequence").is_some();
        let value = match request["tag"].as_str() {
            Some("orchestration.subscribeShell") => json!({ "kind": "snapshot", "snapshot": { "snapshotSequence": 1,
                "projects": [{ "id": "p", "title": "Project", "workspaceRoot": "/p" }],
                "threads": [{ "id": "a", "projectId": "p", "title": "Thread", "lineage": {}, "createdAt": AT, "updatedAt": AT }] } }),
            Some("orchestration.subscribeThread") if resumes => json!({ "kind": "event", "sequence": 4, "event": {
                "type": "turn-item.updated", "threadId": "a", "payload": item("new", 3, "After")["item"] } }),
            Some("orchestration.subscribeThread") => {
                json!({ "kind": "snapshot", "snapshotSequence": 3, "eventLogId": "log",
                "historyCursor": "older/1", "hasMoreHistory": true,
                "projection": { "runs": [], "visibleTurnItems": [item("now", 2, "Now")] } })
            }
            Some("assets.createUrl") => json!({ "relativeUrl": "/api/assets/token/image.png", "expiresAt": 1 }),
            Some("orchestration.getTurnItem") => json!({ "item": item("now", 2, "Everything")["item"] }),
            Some("attachments.createUploadUrl") => {
                json!({ "attachmentId": "stored", "relativeUrl": "/api/attachments/upload/token", "expiresAt": AT })
            }
            Some("projects.mutate") => json!({ "sequence": 5 }),
            Some("orchestration.dispatchCommand") => json!({ "sequence": 1 }),
            Some("orchestration.launchThread") => json!({ "threadId": request["payload"]["threadId"] }),
            Some("orchestration.searchThreads") if request["payload"]["query"] == "slow" => {
                requests.send(request).unwrap();
                continue;
            }
            Some("orchestration.searchThreads") => json!({ "matches": [{ "threadId": "a", "projectId": "p",
                "source": "user", "snippet": "the sidebar", "messageCreatedAt": AT, "quality": 1, "hits": 2 }] }),
            // The records are read again until the client waits for them.
            Some("server.getUsageSummary") => {
                let is_settled = request["payload"]["awaitRefresh"] == true;
                json!({ "contractVersion": 5,
                    "buckets": [{ "day": "2026-01-01", "provider": "claude", "model": "m",
                        "totals": { "outputTokens": if is_settled { 20 } else { 10 } }, "costUsd": 1, "records": 1 }],
                    "sources": [{ "fingerprint": { "provider": "claude" }, "status": "ok", "refreshing": !is_settled }] })
            }
            _ => continue,
        };
        let is_stream = request["tag"].as_str().is_some_and(|tag| tag.contains("subscribe"));
        let reply = if is_stream {
            json!({ "_tag": "Chunk", "requestId": request["id"], "values": [value] })
        } else if request["payload"]["threadId"] == "gone" {
            let cause = json!([{ "_tag": "Fail", "error": { "_tag": "NotFound", "message": "No such thread" } }]);
            json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Failure", "cause": cause } })
        } else {
            json!({ "_tag": "Exit", "requestId": request["id"], "exit": { "_tag": "Success", "value": value } })
        };
        socket.send(Message::text(reply.to_string())).await.unwrap();
        let is_item = request["tag"] == "orchestration.getTurnItem";
        requests.send(request).unwrap();
        if is_item {
            // The connection breaks once everything was tried.
            return;
        }
    }
}

async fn next(updates: &mut Updates) -> Update {
    timeout(Duration::from_secs(10), updates.next()).await.expect("no update in time").unwrap()
}

/// Waits until the thread shows these replies. Each belongs to its own turn, or it would be folded.
async fn shows(updates: &mut Updates, expected: &[&str]) {
    loop {
        if let Update::Thread(thread) = next(updates).await {
            let rows = thread.timeline.rows(&Open::default());
            let replies = rows.iter().filter_map(|row| match &row.kind {
                Kind::Meta { reply, .. } => Some(&*reply.text),
                _ => None,
            });
            if replies.eq(expected.iter().copied()) {
                return;
            }
        }
    }
}

/// The next update that is not about the thread or the list of threads.
async fn answer_to_request(updates: &mut Updates) -> Update {
    loop {
        match next(updates).await {
            Update::Thread(_) | Update::Shell(_) | Update::Models(_) => {}
            update => return update,
        }
    }
}

/// A client of a new server, and the requests that arrive there.
async fn start() -> (Client, Updates, mpsc::UnboundedReceiver<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let (sender, requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, sender.clone()));
        }
    });
    let (client, updates) =
        Client::start(Options { server: Some(server), token: Some("secret".into()), fake_models: false });
    (client, updates, requests)
}

#[tokio::test]
async fn starts_a_thread_with_a_file() {
    let (client, mut updates, mut requests) = start().await;
    assert!(matches!(next(&mut updates).await, Update::Connection(Connection::Online(_))));
    let file = File::new("notes.txt", FILE.to_vec()).unwrap();
    client.send(Command::Upload { id: "file".into(), file: file.into() });
    let prompt = Prompt {
        id: "command".into(),
        thread: "new".into(),
        text: "Read this".into(),
        attachments: vec!["file".into()],
        references: Vec::new(),
        model: ModelSelection { instance_id: "i".into(), model: "m".into(), options: Vec::new() },
        target: Target::New {
            project: "p".into(),
            title: "Read this".into(),
            workspace: Workspace::Folder,
            runtime_mode: "full-access".into(),
        },
    };
    // Nobody has to wait for the file before this.
    client.send(Command::Send(prompt.into()));
    let uploaded = answer_to_request(&mut updates).await;
    assert!(matches!(uploaded, Update::Uploaded { result: Ok(()), .. }), "{uploaded:?}");
    let sent = answer_to_request(&mut updates).await;
    assert!(matches!(&sent, Update::Sent { prompt, result: Ok(()) } if &*prompt.thread == "new"), "{sent:?}");
    let launch =
        std::iter::from_fn(|| requests.try_recv().ok()).find(|request| request["tag"] == "orchestration.launchThread");
    let message = &launch.unwrap()["payload"]["initialMessage"];
    let file = json!({ "type": "file", "id": "stored", "name": "notes.txt", "mimeType": "text/plain", "sizeBytes": FILE.len() });
    assert_eq!((&message["text"], &message["attachments"]), (&"Read this".into(), &json!([file])));
}

#[tokio::test]
async fn changes_a_thread() {
    let (client, mut updates, mut requests) = start().await;
    assert!(matches!(next(&mut updates).await, Update::Connection(Connection::Online(_))));
    let mut edited = async |thread: &str, change: Change| {
        client.send(Command::Edit(Edit::new(thread.into(), change).into()));
        let Update::Edited { edit, result } = answer_to_request(&mut updates).await else { panic!("no answer") };
        assert_eq!(&*edit.thread, thread);
        result
    };
    assert_eq!(edited("a", Change::Rename("Better".into())).await, Ok(()));
    assert_eq!(edited("gone", Change::Delete).await, Err("No such thread".into()));
    assert_eq!(edited("a", Change::StartSideChat("s".into())).await, Ok(()));
    let commands = std::iter::from_fn(|| requests.try_recv().ok())
        .filter(|request| request["tag"] == "orchestration.dispatchCommand")
        .map(|request| request["payload"]["type"].clone());
    assert_eq!(commands.collect::<Vec<_>>(), ["thread.metadata.update", "thread.delete", "thread.fork"]);
}

#[tokio::test]
async fn follows_a_thread_across_connections() {
    let (client, mut updates, mut requests) = start().await;
    client.send(Command::Open(Some("a".into())));
    assert!(matches!(next(&mut updates).await, Update::Connection(Connection::Online(_))));
    shows(&mut updates, &["Now"]).await;
    client.send(Command::LoadHistory("a".into()));
    shows(&mut updates, &["Before", "Now"]).await;

    let space = Space { width: 10, height: 10, fit: Fit::Contain };
    let image = ImageRequest { asset: Asset::Attachment { attachment_id: "image".into() }, space };
    client.send(Command::LoadImage(image.clone()));
    let Update::Image(answered, Some(pixels)) = answer_to_request(&mut updates).await else { panic!("no image") };
    assert_eq!((answered, pixels.width, pixels.height, pixels.natural), (image, 10, 5, (40, 20)));

    // Its file comes as it is, whatever size it shows in.
    let asset = Asset::Attachment { attachment_id: "image".into() };
    client.send(Command::LoadFile(asset.clone()));
    let Update::File { asset: answered, file: Ok(file) } = answer_to_request(&mut updates).await else {
        panic!("no file")
    };
    assert_eq!((answered, &file[..]), (asset, &picture()[..]));

    client.send(Command::LoadItem { thread: "a".into(), item: "now".into() });
    let Update::Item { content: Some(content), .. } = answer_to_request(&mut updates).await else { panic!("no item") };
    assert_eq!(&*content.id, "now");

    assert!(matches!(answer_to_request(&mut updates).await, Update::Connection(Connection::Offline(_))));
    shows(&mut updates, &["Before", "Now", "After"]).await;
    drop(client);
    while updates.next().await.is_some() {}
    let mut resumed = Vec::new();
    while let Ok(request) = requests.try_recv() {
        if request["tag"] == "orchestration.subscribeThread" {
            resumed.push(request["payload"].get("afterSequence").cloned());
        }
    }
    assert_eq!(resumed, [None, Some(3.into())]);
}

#[tokio::test]
async fn only_the_last_search_is_answered() {
    let (client, mut updates, mut requests) = start().await;
    assert!(matches!(next(&mut updates).await, Update::Connection(Connection::Online(_))));
    let mut search = async |text: &str, projects: Option<Vec<_>>| {
        let query = Arc::new(MessageQuery::new(text, projects).unwrap());
        client.send(Command::Search(Some(query.clone())));
        loop {
            let request = timeout(Duration::from_secs(10), requests.recv()).await.unwrap().unwrap();
            if request["tag"] == "orchestration.searchThreads" {
                break (query, request["payload"].clone());
            }
        }
    };
    assert_eq!(search("slow", None).await.1, json!({ "query": "slow" }));
    let (asked, payload) = search("sidebar", Some(vec!["p".into()])).await;
    assert_eq!(payload, json!({ "query": "sidebar", "projectIds": ["p"] }));
    let Update::Found { query, matches: Ok(matches) } = answer_to_request(&mut updates).await else {
        panic!("nothing found")
    };
    assert_eq!(query, asked);
    assert_eq!((&*matches[0].thread_id, matches[0].author, matches[0].hits), ("a", Author::User, Some(2)));
}

#[tokio::test]
async fn pins_a_project() {
    let (client, mut updates, mut requests) = start().await;
    client.send(Command::Pin { project: "p".into(), is_pinned: true });
    let refused = next(&mut updates).await;
    assert!(matches!(refused, Update::NotPinned { is_pinned: true, .. }), "it doesn't wait for later: {refused:?}");
    assert!(matches!(next(&mut updates).await, Update::Connection(Connection::Online(_))));
    let Update::Shell(shell) = next(&mut updates).await else { panic!("no projects") };
    assert!(!shell.projects[0].environment.is_empty());
    client.send(Command::Pin { project: "p".into(), is_pinned: true });
    let request = loop {
        let request = timeout(Duration::from_secs(10), requests.recv()).await.unwrap().unwrap();
        if request["tag"] == "projects.mutate" {
            break request["payload"].clone();
        }
    };
    assert_eq!((&request["type"], &request["projectId"]), (&"project.update".into(), &"p".into()));
    assert_eq!(request["pinned"], true);
}

#[tokio::test]
async fn reads_usage_in_steps() {
    let (client, mut updates, mut requests) = start().await;
    assert!(matches!(next(&mut updates).await, Update::Connection(Connection::Online(_))));
    let window = Arc::new(usage::Window::new(Period::Week, Ts::parse(AT).unwrap(), &jiff::tz::TimeZone::UTC));
    client.send(Command::LoadUsage { window: window.clone(), fresh: false });
    let mut outputs = Vec::new();
    loop {
        let Update::Usage { window: answered, summary: Some(Ok(summary)), is_final } =
            answer_to_request(&mut updates).await
        else {
            panic!("no usage")
        };
        assert_eq!(answered, window);
        outputs.push(summary.buckets[0].totals.output_tokens);
        if is_final {
            break;
        }
    }
    // What the server has at hand shows first, then records that are at most a minute old.
    assert_eq!(outputs, [10, 10, 20]);
    let mut asked = Vec::new();
    while asked.len() < 3 {
        let request = timeout(Duration::from_secs(10), requests.recv()).await.unwrap().unwrap();
        if request["tag"] == "server.getUsageSummary" {
            let payload = &request["payload"];
            assert_eq!((&payload["sinceDay"], &payload["untilDay"]), (&"2025-12-26".into(), &"2026-01-01".into()));
            asked.push(json!([payload.get("provisional"), payload.get("maxStaleMs"), payload.get("awaitRefresh")]));
        }
    }
    assert_eq!(asked, [json!([true, null, null]), json!([null, 60_000, null]), json!([null, 60_000, true])]);
}
