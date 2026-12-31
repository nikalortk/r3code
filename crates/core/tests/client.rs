//! Runs the client against a small server that speaks T3 Code's protocol.

use std::{io::Cursor, time::Duration};

use futures_util::{SinkExt, StreamExt};
use r3code_core::{
    client::{Asset, Client, Command, Connection, ImageRequest, Options, Update, Updates},
    raster::{Fit, Space},
    timeline::rows::{Kind, Open},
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

fn item(id: &str, ordinal: u32, text: &str) -> Value {
    json!({ "visibility": "local", "sourceThreadId": "a", "item": {
        "id": id, "threadId": "a", "runId": format!("run-{id}"), "ordinal": ordinal, "status": "completed", "type": "assistant_message",
        "messageId": id, "text": text, "startedAt": AT, "completedAt": AT, "updatedAt": AT } })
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
        let mut file = Vec::new();
        let image = image::RgbaImage::from_pixel(40, 20, image::Rgba([1, 2, 3, 255]));
        image.write_to(&mut Cursor::new(&mut file), image::ImageFormat::Png).unwrap();
        return ("200 OK", file);
    }
    ("404 Not Found", Vec::new())
}

async fn serve(mut stream: TcpStream, requests: mpsc::UnboundedSender<Value>) {
    let mut start = [0; 8];
    while stream.peek(&mut start).await.unwrap() < start.len() {}
    if !start.starts_with(b"GET /ws") {
        let mut request = Vec::new();
        while !request.ends_with(b"\r\n\r\n") {
            request.push(stream.read_u8().await.unwrap());
        }
        let (status, body) = answer(std::str::from_utf8(&request).unwrap());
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
            _ => continue,
        };
        let is_stream = request["tag"].as_str().is_some_and(|tag| tag.contains("subscribe"));
        let reply = if is_stream {
            json!({ "_tag": "Chunk", "requestId": request["id"], "values": [value] })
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
            Update::Thread(_) | Update::Shell(_) => {}
            update => return update,
        }
    }
}

#[tokio::test]
async fn follows_a_thread_across_connections() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let server = format!("http://{}", listener.local_addr().unwrap());
    let (sender, mut requests) = mpsc::unbounded_channel();
    tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            tokio::spawn(serve(stream, sender.clone()));
        }
    });

    let (client, mut updates) = Client::start(Options { server: Some(server), token: Some("secret".into()) });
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
