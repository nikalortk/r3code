//! Images from the web. They come from strangers' texts, so a request says nothing about the user.

use std::{
    sync::{Arc, LazyLock},
    time::Duration,
};

use http::{Request, Uri, header};
use http_body_util::{BodyExt, Empty, Limited};
use hyper::body::Bytes;
use hyper_util::rt::TokioIo;
use tokio::{net::TcpStream, time::timeout};
use tokio_rustls::{
    TlsConnector,
    rustls::{ClientConfig, RootCertStore, pki_types::ServerName},
};

const TIMEOUT: Duration = Duration::from_secs(20);
const MAX_BODY: usize = 32 << 20;
/// Avatars and attachments lead on to where they are stored.
const MAX_REDIRECTS: usize = 5;

#[expect(deprecated, reason = "it only warns that ring has no algorithms against quantum computers yet")]
static TLS: LazyLock<TlsConnector> = LazyLock::new(|| {
    let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.into() };
    Arc::new(ClientConfig::builder().with_root_certificates(roots).with_no_client_auth()).into()
});

/// Loads what is at an address. `None` if it is not there, or too large. Without encryption,
/// nothing is loaded.
pub async fn get(url: &str) -> Option<Bytes> {
    timeout(TIMEOUT, follow(url)).await.ok()?
}

async fn follow(url: &str) -> Option<Bytes> {
    let mut url: Uri = url.split('#').next()?.parse().ok()?;
    for _ in 0..=MAX_REDIRECTS {
        match request(&url).await? {
            Answer::Body(body) => return Some(body),
            Answer::Elsewhere(place) => url = resolve(&url, &place)?,
        }
    }
    None
}

enum Answer {
    Body(Bytes),
    Elsewhere(String),
}

/// Where a redirect leads, which may leave out the host.
fn resolve(from: &Uri, place: &str) -> Option<Uri> {
    if let Some(rest) = place.strip_prefix("//") {
        return format!("https://{rest}").parse().ok();
    }
    if place.starts_with('/') {
        return format!("https://{}{place}", from.authority()?).parse().ok();
    }
    place.parse().ok()
}

async fn request(url: &Uri) -> Option<Answer> {
    if url.scheme_str() != Some("https") {
        return None;
    }
    let host = url.host()?;
    let stream = TcpStream::connect((host.trim_matches(['[', ']']), url.port_u16().unwrap_or(443))).await.ok()?;
    let name = ServerName::try_from(host.to_owned()).ok()?;
    let stream = TLS.connect(name, stream).await.ok()?;
    let (mut sender, connection) = hyper::client::conn::http1::handshake(TokioIo::new(stream)).await.ok()?;
    tokio::spawn(connection);
    let request = Request::get(url.path_and_query().map_or("/", |path| path.as_str()))
        .header(header::HOST, url.authority()?.host())
        .header(header::USER_AGENT, "r3code")
        .header(header::ACCEPT, "image/*");
    let response = sender.send_request(request.body(Empty::<Bytes>::new()).ok()?).await.ok()?;
    if response.status().is_redirection() {
        return Some(Answer::Elsewhere(response.headers().get(header::LOCATION)?.to_str().ok()?.to_owned()));
    }
    if !response.status().is_success() {
        return None;
    }
    let body = Limited::new(response.into_body(), MAX_BODY).collect().await.ok()?;
    Some(Answer::Body(body.to_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redirects_can_leave_out_the_host() {
        let from: Uri = "https://github.com/a.png".parse().unwrap();
        let to = |place| resolve(&from, place).unwrap().to_string();
        assert_eq!(to("https://b.c/d"), "https://b.c/d");
        assert_eq!(to("/d?e"), "https://github.com/d?e");
        assert_eq!(to("//b.c/d"), "https://b.c/d");
    }

    #[tokio::test]
    async fn nothing_is_loaded_without_encryption() {
        assert!(get("http://127.0.0.1:1/a.png").await.is_none());
        assert!(get("nonsense").await.is_none());
    }

    #[test]
    fn encryption_is_set_up() {
        LazyLock::force(&TLS);
    }
}
