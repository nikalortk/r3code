//! Plain HTTP requests to the server, which runs on this computer or in its network.

use std::time::Duration;

use http::{Request, StatusCode, header, request};
use http_body_util::{BodyExt, Full, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use tokio::{net::TcpStream, time::timeout};

use crate::PROTOCOL_VERSION;

const TIMEOUT: Duration = Duration::from_secs(20);
/// Files can take longer, if the server is on another computer.
const UPLOAD_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_BODY: usize = 128 << 20;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The server can't be reached")]
    Unreachable,
    #[error("The server took too long to answer")]
    TimedOut,
    #[error("The server answered with {0}")]
    Status(StatusCode),
    /// The server said why.
    #[error("{0}")]
    Refused(String),
}

/// Requests `path` from `host`, such as "127.0.0.1:3773".
pub async fn get(host: &str, path: &str, token: Option<&str>) -> Result<Bytes, Error> {
    let mut request = Request::get(path);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    timeout(TIMEOUT, send(host, request, Bytes::new())).await.map_err(|_| Error::TimedOut)?
}

/// Hands something over to `host`, such as a file.
pub async fn post(
    host: &str,
    path: &str,
    content_type: &str,
    body: Bytes,
    token: Option<&str>,
) -> Result<Bytes, Error> {
    let mut request = Request::post(path).header(header::CONTENT_TYPE, content_type);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    timeout(UPLOAD_TIMEOUT, send(host, request, body)).await.map_err(|_| Error::TimedOut)?
}

async fn send(host: &str, request: request::Builder, body: Bytes) -> Result<Bytes, Error> {
    let request = request.header(header::HOST, host).header("x-t3-orchestration-protocol", PROTOCOL_VERSION);
    let request = request.body(Full::new(body)).map_err(|_| Error::Unreachable)?;
    let unreachable = |_| Error::Unreachable;
    let stream = TcpStream::connect(host).await.map_err(unreachable)?;
    stream.set_nodelay(true).map_err(unreachable)?;
    let unreachable = |_| Error::Unreachable;
    let (mut sender, connection) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.map_err(unreachable)?;
    tokio::spawn(connection);
    let response = sender.send_request(request).await.map_err(unreachable)?;
    let status = response.status();
    let body = Limited::new(response.into_body(), MAX_BODY).collect().await;
    if !status.is_success() {
        let reason = body.ok().and_then(|body| reason(&body.to_bytes()));
        return Err(reason.map_or(Error::Status(status), Error::Refused));
    }
    Ok(body.map_err(|_| Error::Unreachable)?.to_bytes())
}

/// What an error says, if it says anything.
fn reason(body: &[u8]) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Refusal {
        message: String,
    }
    let refusal: Refusal = serde_json::from_slice(body).ok()?;
    Some(refusal.message).filter(|message| !message.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn errors_say_why_if_the_server_does() {
        assert_eq!(reason(br#"{"_tag":"PullRequestError","message":"Rate limited"}"#).as_deref(), Some("Rate limited"));
        for body in [&br#"{"message":" "}"#[..], b"{}", b"<html>", b""] {
            assert_eq!(reason(body), None);
        }
    }
}
