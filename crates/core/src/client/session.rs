//! Finds the T3 Code server on this computer and signs in to it.

use std::{
    env, fs,
    io::Write,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use tokio::{process::Command, time::timeout};

use super::Options;
use crate::{preferences, time::Ts};

/// What this app may do: read everything, start threads, send prompts, write files, use terminals and
/// the server's browser, clone and publish repositories, and read what the agents cost.
const SCOPES: [&str; 9] = [
    "orchestration:read",
    "orchestration:operate",
    "filesystem:read",
    "filesystem:write",
    "terminal:read",
    "terminal:operate",
    "preview:operate",
    "source-control:write",
    "diagnostics:read",
];
const RENEW_BEFORE_MS: i64 = 24 * 60 * 60 * 1000;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("T3 Code isn't running on this computer")]
    NotRunning,
    #[error("Only http:// addresses are supported")]
    Address,
    #[error("Couldn't find T3 Code's command line tool to sign in")]
    NoCli,
    #[error("Couldn't sign in to T3 Code: {0}")]
    SignIn(String),
    #[error("Couldn't start T3 Code with fake models: {0}")]
    Dev(String),
}

/// Access to one server.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Session {
    /// `t3 auth session revoke` takes this.
    pub session_id: String,
    pub token: String,
    pub expires_at: Ts,
    /// Sessions of earlier versions could only read, and don't say so.
    #[serde(default)]
    scopes: Vec<String>,
}

impl Session {
    fn is_enough(&self) -> bool {
        self.expires_at.since(Ts::now()) > RENEW_BEFORE_MS
            && SCOPES.iter().all(|scope| self.scopes.iter().any(|known| known == scope))
    }
}

fn home() -> PathBuf {
    env::var_os("HOME").map(PathBuf::from).unwrap_or_default()
}

pub fn t3_home() -> PathBuf {
    env::var_os("T3CODE_HOME").filter(|home| !home.is_empty()).map_or_else(|| home().join(".t3"), PathBuf::from)
}

/// The server's address without its scheme, such as "127.0.0.1:3773".
pub fn find_server(options: &Options) -> Result<String, Error> {
    #[derive(Deserialize)]
    struct Runtime {
        origin: String,
    }
    let origin = match &options.server {
        Some(url) => url.clone(),
        None => {
            let runtime =
                fs::read(options.t3_home().join("userdata/server-runtime.json")).map_err(|_| Error::NotRunning)?;
            serde_json::from_slice::<Runtime>(&runtime).map_err(|_| Error::NotRunning)?.origin
        }
    };
    let host = origin.trim().trim_end_matches('/').strip_prefix("http://").ok_or(Error::Address)?;
    Ok(if host.contains(':') { host.to_owned() } else { format!("{host}:80") })
}

/// Every server has its own sessions.
fn session_file(environment_id: &str) -> PathBuf {
    let name: String = environment_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
    preferences::folder().join(format!("sessions/{name}.json"))
}

/// Returns the token of the session from an earlier start, or asks T3 Code's own command line tool
/// for a new one.
pub async fn sign_in(options: &Options, environment_id: &str, renew: bool) -> Result<String, Error> {
    if let Some(token) = &options.token {
        return Ok(token.clone());
    }
    let file = session_file(environment_id);
    if !renew
        && let Ok(session) =
            fs::read(&file).map_err(drop).and_then(|raw| serde_json::from_slice::<Session>(&raw).map_err(drop))
        && session.is_enough()
    {
        return Ok(session.token);
    }
    let session = issue(&options.t3_home()).await?;
    // Without the file the next start only signs in again.
    _ = store(&file, &session);
    Ok(session.token)
}

fn store(file: &Path, session: &Session) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::create_dir_all(folder)?;
    }
    // Never readable by others, not even while it is written.
    let new = file.with_extension("new");
    _ = fs::remove_file(&new);
    let mut opened = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&new)?;
    opened.write_all(&serde_json::to_vec(session)?)?;
    fs::rename(new, file)
}

async fn issue(t3_home: &Path) -> Result<Session, Error> {
    let bundled = t3_home.join("bin/t3");
    let program = if bundled.is_file() { bundled } else { PathBuf::from("t3") };
    let mut command = Command::new(program);
    command
        .args(["auth", "session", "issue", "--label", "R3 Code", "--json"])
        .env("T3CODE_HOME", t3_home)
        .kill_on_drop(true);
    for scope in SCOPES {
        command.args(["--scope", scope]);
    }
    let output = timeout(Duration::from_secs(30), command.output())
        .await
        .map_err(|_| Error::SignIn("the command took too long".into()))?
        .map_err(|_| Error::NoCli)?;
    if !output.status.success() {
        let reason = String::from_utf8_lossy(&output.stderr);
        let reason = reason.lines().rev().find(|line| !line.trim().is_empty()).unwrap_or("the command failed");
        return Err(Error::SignIn(reason.trim().to_owned()));
    }
    let text = String::from_utf8_lossy(&output.stdout);
    let json = text.find('{').map_or("", |start| &text[start..]);
    let mut session: Session =
        serde_json::from_str(json).map_err(|_| Error::SignIn("the answer was not understood".into()))?;
    session.scopes = SCOPES.map(str::to_owned).into();
    Ok(session)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_sessions_are_private_and_replaceable() {
        use std::os::unix::fs::PermissionsExt;
        let folder = env::temp_dir().join(format!("r3code-session-{}", std::process::id()));
        let file = folder.join("r3code/sessions/a.json");
        for token in ["first", "second"] {
            let session =
                Session { session_id: "s".into(), token: token.into(), expires_at: Ts(1), scopes: Vec::new() };
            store(&file, &session).unwrap();
            let read: Session = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            assert_eq!((read.token.as_str(), read.expires_at), (token, Ts(1)));
            assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
        }
        fs::remove_dir_all(folder).unwrap();
    }

    #[test]
    fn sessions_that_may_do_less_are_replaced() {
        let session = |scopes: &str| {
            let raw = format!(r#"{{"sessionId":"s","token":"t","expiresAt":"2999-01-01T00:00:00.000Z"{scopes}}}"#);
            serde_json::from_str::<Session>(&raw).unwrap().is_enough()
        };
        assert!(!session(""));
        assert!(!session(r#","scopes":["orchestration:read","filesystem:read"]"#));
        assert!(!session(r#","scopes":["orchestration:read","orchestration:operate","filesystem:read"]"#));
        let all = SCOPES.map(|scope| format!("\"{scope}\"")).join(",");
        assert!(session(&format!(r#","scopes":[{all}]"#)));
    }
}
