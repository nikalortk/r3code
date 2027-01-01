//! Other computers with T3 Code, which the user let this app connect to.
//!
//! `t3 pair` prints a link with a code that works once. The server trades it for a session, which
//! is all this app keeps.

use std::{fs, path::PathBuf, sync::Arc};

use http::StatusCode;
use serde::{Deserialize, Serialize};
use tokio::runtime;

use super::{Options, http as requests, session};
use crate::{PROTOCOL_VERSION, model::Environment, preferences, time::Ts};

const GRANT: &str = "urn:ietf:params:oauth:grant-type:token-exchange";
const CODE: &str = "urn:t3:params:oauth:token-type:environment-bootstrap";
const ACCESS: &str = "urn:ietf:params:oauth:token-type:access_token";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("This is no pairing link. Run `t3 pair` on the other computer to get one.")]
    Link,
    #[error("This link needs https://, and R3 Code only supports http:// so far. `t3 serve --lan` makes one.")]
    Encrypted,
    #[error("This link is for the T3 Code on this computer, which R3 Code always connects to")]
    ThisComputer,
    #[error("The code in this link was already used, or it is too old. Run `t3 pair` again.")]
    Refused,
    #[error("T3 Code on that computer speaks another protocol version than this app")]
    Incompatible,
    #[error("The answer of that computer was not understood")]
    Answer,
    #[error(transparent)]
    Request(#[from] requests::Error),
    #[error("Couldn't keep the session: {0}")]
    Store(#[from] std::io::Error),
}

/// An environment on another computer.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Paired {
    pub environment_id: Arc<str>,
    pub label: Arc<str>,
    pub machine: Option<Arc<str>>,
    /// Such as "http://192.168.1.20:3773".
    server: String,
    token: String,
    expires_at: Ts,
}

impl Paired {
    pub(super) fn options(&self) -> Options {
        Options {
            server: Some(self.server.clone()),
            token: Some(self.token.clone()),
            environment: Some(self.environment_id.clone()),
            ..Options::default()
        }
    }

    fn file(&self) -> PathBuf {
        let name: String = self.environment_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
        folder().join(format!("{name}.json"))
    }
}

fn folder() -> PathBuf {
    preferences::folder().join("environments")
}

/// Everything that was paired so far, by name.
pub fn paired() -> Vec<Paired> {
    let files = fs::read_dir(folder()).into_iter().flatten().flatten().map(|entry| entry.path());
    let files = files.filter(|file| file.extension().is_some_and(|ending| ending == "json"));
    let mut paired: Vec<Paired> = files.filter_map(|file| serde_json::from_slice(&fs::read(file).ok()?).ok()).collect();
    paired.sort_by(|a, b| (&a.label, &a.environment_id).cmp(&(&b.label, &b.environment_id)));
    paired
}

/// Uses a pairing link. The next start of the app connects to that computer, too.
pub fn pair(link: &str) -> Result<Paired, Error> {
    let runtime = runtime::Builder::new_current_thread().enable_all().build()?;
    let paired = runtime.block_on(exchange(link))?;
    session::store(&paired.file(), &paired)?;
    Ok(paired)
}

async fn exchange(link: &str) -> Result<Paired, Error> {
    #[derive(Deserialize)]
    struct Granted {
        access_token: String,
        expires_in: f64,
    }
    let Target { host, code } = Target::parse(link)?;
    let environment = requests::get(&host, "/.well-known/t3/environment", None).await?;
    let environment: Environment = serde_json::from_slice(&environment).map_err(|_| Error::Answer)?;
    if environment.orchestration_protocol_version.is_some_and(|version| version != PROTOCOL_VERSION) {
        return Err(Error::Incompatible);
    }
    let own = fs::read_to_string(session::t3_home().join("userdata/environment-id"));
    if own.is_ok_and(|own| own.trim() == &*environment.environment_id) {
        return Err(Error::ThisComputer);
    }
    let scopes = session::SCOPES.join(" ");
    let fields = [
        ("grant_type", GRANT),
        ("subject_token", &code),
        ("subject_token_type", CODE),
        ("requested_token_type", ACCESS),
        ("scope", &scopes),
        ("client_label", "R3 Code"),
        ("client_device_type", "desktop"),
    ];
    let form: Vec<String> =
        fields.iter().map(|(name, value)| format!("{name}={}", requests::percent_encode(value))).collect();
    let answer =
        requests::post(&host, "/oauth/token", "application/x-www-form-urlencoded", form.join("&").into()).await;
    let granted = match answer {
        Err(requests::Error::Status(StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN)) => {
            return Err(Error::Refused);
        }
        answer => serde_json::from_slice::<Granted>(&answer?).map_err(|_| Error::Answer)?,
    };
    Ok(Paired {
        label: if environment.label.is_empty() { host.as_str().into() } else { environment.label },
        environment_id: environment.environment_id,
        machine: environment.platform.machine,
        server: format!("http://{host}"),
        token: granted.access_token,
        expires_at: Ts(Ts::now().0 + (granted.expires_in * 1000.) as i64),
    })
}

/// What a pairing link says.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    /// Such as "192.168.1.20:3773".
    host: String,
    code: String,
}

impl Target {
    /// Reads the links that T3 Code prints, shows as a QR code and opens in its app.
    fn parse(link: &str) -> Result<Self, Error> {
        let link = link.trim();
        let (address, fields) = split(link);
        if let Some(app) = address.strip_prefix("t3code")
            && app.trim_end_matches('/').ends_with("://pair")
        {
            let inner = field(&fields, "pairingUrl").ok_or(Error::Link)?;
            // Links in links in links would never end.
            return if inner.starts_with("t3code") { Err(Error::Link) } else { Self::parse(&inner) };
        }
        let code = field(&fields, "token").ok_or(Error::Link)?;
        // T3 Code's website can hand a link on to the computer it names.
        let server = field(&fields, "host").unwrap_or_else(|| address.to_owned());
        let rest = match server.split_once("://") {
            Some(("http" | "ws", rest)) => rest,
            Some(("https" | "wss", _)) | None => return Err(Error::Encrypted),
            Some(_) => return Err(Error::Link),
        };
        let host = rest.split('/').next().unwrap_or_default();
        if host.is_empty() || host.contains(['@', ' ']) {
            return Err(Error::Link);
        }
        Ok(Self { host: session::with_port(host), code })
    }
}

/// Takes the fields after "?" and "#" off a link. Those after "#" count more, and come first.
fn split(link: &str) -> (&str, Vec<(&str, String)>) {
    let (link, hash) = link.split_once('#').unwrap_or((link, ""));
    let (address, query) = link.split_once('?').unwrap_or((link, ""));
    let fields = hash.split('&').chain(query.split('&')).filter_map(|field| field.split_once('='));
    (address, fields.map(|(name, value)| (name, decoded(value))).collect())
}

fn field(fields: &[(&str, String)], name: &str) -> Option<String> {
    let value = fields.iter().find(|(known, value)| *known == name && !value.trim().is_empty());
    value.map(|(_, value)| value.trim().to_owned())
}

fn decoded(text: &str) -> String {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.as_bytes();
    while let [first, after @ ..] = rest {
        let hex = after.get(..2).filter(|_| *first == b'%').and_then(|hex| std::str::from_utf8(hex).ok());
        match hex.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                bytes.push(byte);
                rest = &after[2..];
            }
            None => {
                bytes.push(if *first == b'+' { b' ' } else { *first });
                rest = after;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

#[cfg(test)]
mod tests {
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };

    use super::*;

    #[test]
    fn links_name_a_computer_and_a_code() {
        let expected = Target { host: "192.168.1.20:3773".into(), code: "AB12".into() };
        for link in [
            "http://192.168.1.20:3773/pair#token=AB12",
            " http://192.168.1.20:3773/pair?token=AB12\n",
            "http://192.168.1.20:3773/pair?token=old#token=AB12",
            "t3code://pair?pairingUrl=http%3A%2F%2F192.168.1.20%3A3773%2Fpair%23token%3DAB12",
            "https://app.example.com/pair?host=http%3A%2F%2F192.168.1.20%3A3773#token=AB12",
        ] {
            assert_eq!(Target::parse(link).unwrap(), expected, "{link}");
        }
        assert_eq!(Target::parse("http://laptop/pair#token=x").unwrap().host, "laptop:80");
        assert!(matches!(Target::parse("https://laptop.example.net/pair#token=AB12"), Err(Error::Encrypted)));
        for link in ["", "AB12", "http://192.168.1.20:3773", "ftp://laptop/pair#token=x", "http:///pair#token=x"] {
            assert!(matches!(Target::parse(link), Err(Error::Link)), "{link}");
        }
    }

    /// Answers with one body after the other, and returns the requests.
    async fn answers(bodies: Vec<(&'static str, String)>) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let served = tokio::spawn(async move {
            let mut requests = Vec::new();
            for (status, body) in bodies {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut request = Vec::new();
                loop {
                    let mut part = [0; 4096];
                    let count = stream.read(&mut part).await.unwrap();
                    request.extend_from_slice(&part[..count]);
                    let text = String::from_utf8_lossy(&request);
                    let Some((head, body)) = text.split_once("\r\n\r\n") else { continue };
                    let length = head
                        .lines()
                        .find_map(|line| line.to_lowercase().strip_prefix("content-length: ")?.parse().ok());
                    if body.len() >= length.unwrap_or(0) {
                        break;
                    }
                }
                requests.push(String::from_utf8(request).unwrap());
                let answer = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\n\r\n{body}", body.len());
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
            requests
        });
        (address, served)
    }

    const LAPTOP: &str = r#"{"environmentId":"not-this-computer","label":"Laptop","platform":{"machine":"laptop"}}"#;

    #[tokio::test]
    async fn a_code_is_traded_for_a_session() {
        let granted = r#"{"access_token":"secret","token_type":"Bearer","expires_in":3600}"#;
        let (address, served) = answers(vec![("200 OK", LAPTOP.into()), ("200 OK", granted.into())]).await;
        let paired = exchange(&format!("http://{address}/pair#token=AB%2B12")).await.unwrap();
        assert_eq!((&*paired.label, &*paired.token, paired.machine.as_deref()), ("Laptop", "secret", Some("laptop")));
        assert_eq!(paired.server, format!("http://{address}"));
        assert!((3_500_000..=3_600_000).contains(&paired.expires_at.since(Ts::now())));
        let requests = served.await.unwrap();
        assert!(requests[1].starts_with("POST /oauth/token "));
        assert!(
            requests[1].contains("subject_token=AB%2B12&") && requests[1].contains("&scope=orchestration%3Aread%20")
        );
        assert!(!requests[0].contains("AB"), "the code only goes where it is traded");
    }

    #[tokio::test]
    async fn a_code_only_works_once() {
        let (address, _served) = answers(vec![("200 OK", LAPTOP.into()), ("401 Unauthorized", "{}".into())]).await;
        assert!(matches!(exchange(&format!("http://{address}/pair#token=AB12")).await, Err(Error::Refused)));
    }
}
