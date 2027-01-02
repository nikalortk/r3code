//! The WebSocket that carries requests and live updates.

use futures_util::{SinkExt, StreamExt};
use http::{HeaderValue, StatusCode, header};
use tokio::net::TcpStream;
use tokio_tungstenite::{
    WebSocketStream, client_async_with_config,
    tungstenite::{self, Message, Utf8Bytes, client::IntoClientRequest, protocol::WebSocketConfig},
};

use crate::PROTOCOL_VERSION;

/// The longest threads arrive as one message of a few megabytes.
const MAX_MESSAGE: usize = 512 << 20;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("The connection to the server was lost")]
    Lost,
    #[error("The server doesn't accept this app's session")]
    Unauthorized,
    #[error("The server speaks another protocol version than this app")]
    Incompatible,
}

impl From<tungstenite::Error> for Error {
    fn from(error: tungstenite::Error) -> Self {
        match error {
            tungstenite::Error::Http(response) => match response.status() {
                StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN => Self::Unauthorized,
                StatusCode::UPGRADE_REQUIRED => Self::Incompatible,
                _ => Self::Lost,
            },
            _ => Self::Lost,
        }
    }
}

/// Opens a WebSocket at `path`, such as "/ws".
pub async fn open(host: &str, path: &str, token: &str) -> Result<WebSocketStream<TcpStream>, Error> {
    let mut request = format!("ws://{host}{path}").into_client_request()?;
    let token = HeaderValue::try_from(format!("Bearer {token}")).map_err(|_| Error::Unauthorized)?;
    request.headers_mut().insert(header::AUTHORIZATION, token);
    let stream = TcpStream::connect(host).await.map_err(|_| Error::Lost)?;
    stream.set_nodelay(true).map_err(|_| Error::Lost)?;
    let config = WebSocketConfig::default().max_message_size(Some(MAX_MESSAGE)).max_frame_size(Some(MAX_MESSAGE));
    let (stream, _) = client_async_with_config(request, stream, Some(config)).await?;
    Ok(stream)
}

pub struct Socket(WebSocketStream<TcpStream>);

impl Socket {
    pub async fn connect(host: &str, token: &str) -> Result<Self, Error> {
        let path = format!("/ws?orchestrationProtocol={PROTOCOL_VERSION}");
        Ok(Self(open(host, &path, token).await?))
    }

    /// Queues a message. [`Self::flush`] sends all queued ones together.
    pub async fn queue(&mut self, message: String) -> Result<(), Error> {
        Ok(self.0.feed(Message::text(message)).await?)
    }

    pub async fn flush(&mut self) -> Result<(), Error> {
        Ok(self.0.flush().await?)
    }

    /// Waits for the next frame. Nothing is lost when this is cancelled.
    pub async fn receive(&mut self) -> Result<Utf8Bytes, Error> {
        loop {
            match self.0.next().await.ok_or(Error::Lost)?? {
                Message::Text(frame) => return Ok(frame),
                Message::Close(_) => return Err(Error::Lost),
                _ => {}
            }
        }
    }
}
