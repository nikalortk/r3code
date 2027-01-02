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
const FILE_TIMEOUT: Duration = Duration::from_secs(5 * 60);
const MAX_BODY: usize = 128 << 20;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The server can't be reached")]
    Unreachable,
    #[error("The server took too long to answer")]
    TimedOut,
    #[error("The server answered with {0}")]
    Status(StatusCode),
}

/// Requests `path` from `host`, such as "127.0.0.1:3773".
pub async fn get(host: &str, path: &str, token: Option<&str>) -> Result<Bytes, Error> {
    let request = authorized(Request::get(path), token);
    timeout(TIMEOUT, send(host, request, Bytes::new())).await.map_err(|_| Error::TimedOut)?
}

/// Requests a file, which can be a large one.
pub async fn get_file(host: &str, path: &str, token: &str) -> Result<Bytes, Error> {
    let request = authorized(Request::get(path), Some(token));
    timeout(FILE_TIMEOUT, send(host, request, Bytes::new())).await.map_err(|_| Error::TimedOut)?
}

/// Hands a file over to `host`.
pub async fn post(
    host: &str,
    path: &str,
    token: Option<&str>,
    content_type: &str,
    body: Bytes,
) -> Result<Bytes, Error> {
    let request = authorized(Request::post(path).header(header::CONTENT_TYPE, content_type), token);
    timeout(FILE_TIMEOUT, send(host, request, body)).await.map_err(|_| Error::TimedOut)?
}

fn authorized(request: request::Builder, token: Option<&str>) -> request::Builder {
    match token {
        Some(token) => request.header(header::AUTHORIZATION, format!("Bearer {token}")),
        None => request,
    }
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
    if !response.status().is_success() {
        return Err(Error::Status(response.status()));
    }
    let body = Limited::new(response.into_body(), MAX_BODY).collect().await.map_err(|_| Error::Unreachable)?;
    Ok(body.to_bytes())
}
