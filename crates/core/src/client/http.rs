//! Plain HTTP requests to the server, which runs on this computer or in its network.

use std::time::Duration;

use http::{Request, StatusCode, header};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use tokio::{net::TcpStream, time::timeout};

use crate::PROTOCOL_VERSION;

const TIMEOUT: Duration = Duration::from_secs(20);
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
    timeout(TIMEOUT, send(host, path, token)).await.map_err(|_| Error::TimedOut)?
}

async fn send(host: &str, path: &str, token: Option<&str>) -> Result<Bytes, Error> {
    let unreachable = |_| Error::Unreachable;
    let stream = TcpStream::connect(host).await.map_err(unreachable)?;
    stream.set_nodelay(true).map_err(unreachable)?;
    let mut request =
        Request::get(path).header(header::HOST, host).header("x-t3-orchestration-protocol", PROTOCOL_VERSION);
    if let Some(token) = token {
        request = request.header(header::AUTHORIZATION, format!("Bearer {token}"));
    }
    let request = request.body(Empty::<Bytes>::new()).map_err(|_| Error::Unreachable)?;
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
