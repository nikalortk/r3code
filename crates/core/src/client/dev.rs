//! Debug builds bring a T3 Code server of their own, as T3 Code's development mode does. Its only
//! agent is T3 Code's Replay (dev), which plays recorded turns, so trying the app out costs nothing
//! and reaches no real model. Its threads live in `.t3` in this checkout, apart from yours, and it
//! stops when the app does.

use std::{
    env, fs,
    net::TcpListener,
    os::unix::{
        fs::{PermissionsExt, symlink},
        process::CommandExt,
    },
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    time::Duration,
};

use serde_json::{Map, Value, json};
use tokio::{sync::OnceCell, time::sleep};

use super::{http, session, session::Error};

/// Every provider that could reach a real model. T3 Code writes thread titles with one of them, and
/// takes Codex when all are off, so Codex gets a command that only fails.
const REAL_PROVIDERS: [&str; 10] =
    ["codex", "claudeAgent", "cursor", "githubCopilot", "muse", "pi", "opencode", "antigravity", "fx", "kiro"];
const REPLAY: &str = "devReplay";
/// Runs the server and stops it once its standard input closes.
const WATCHDOG: &str = r#"
"$0" serve --base-dir "$1" --host 127.0.0.1 --port "$2" --no-browser "$3" </dev/null &
server=$!
cat >/dev/null
kill -TERM "$server" 2>/dev/null
wait "$server"
"#;
const STARTUP: Duration = Duration::from_secs(90);

/// The server, kept for as long as the app runs. When the app ends, even by a crash, the pipe to
/// its standard input closes, and that stops it.
static SERVER: OnceCell<Child> = OnceCell::const_new();

/// T3 Code's folder for development.
pub fn home() -> PathBuf {
    checkout().join(".t3")
}

fn checkout() -> PathBuf {
    let crate_folder = Path::new(env!("CARGO_MANIFEST_DIR"));
    crate_folder.ancestors().nth(2).unwrap_or(crate_folder).to_owned()
}

/// Starts the server on the first call, and returns once it serves.
pub async fn start() -> Result<(), Error> {
    SERVER.get_or_try_init(launch).await.map(drop)
}

fn failed(reason: impl Into<String>) -> Error {
    Error::Dev(reason.into())
}

async fn launch() -> Result<Child, Error> {
    let checkout = checkout();
    let home = home();
    let source = match env::var_os("T3CODE_SOURCE").filter(|path| !path.is_empty()) {
        Some(path) => PathBuf::from(path),
        // Next to this repository, also when this is one of its worktrees.
        None => main_checkout(&checkout).await.parent().unwrap_or(&checkout).join("t3code"),
    };
    let agent = source.join("apps/server/scripts/dev-replay-agent.ts");
    if !agent.is_file() {
        return Err(failed(format!(
            "no T3 Code source in {}. Clone https://github.com/pingdotgg/t3code there, or set T3CODE_SOURCE",
            source.display()
        )));
    }
    let node = in_path("node").ok_or_else(|| failed("the replay agent needs Node.js"))?;
    let cli = env::var_os("T3CODE_CLI")
        .filter(|path| !path.is_empty())
        .map(PathBuf::from)
        .or_else(|| Some(session::t3_home().join("bin/t3")).filter(|path| path.is_file()))
        .or_else(|| in_path("t3"))
        .ok_or_else(|| failed("couldn't find T3 Code's t3 command. Set T3CODE_CLI to it"))?;

    let bin = home.join("bin");
    let io = |error: std::io::Error| failed(error.to_string());
    fs::create_dir_all(&bin).map_err(io)?;
    fs::create_dir_all(home.join("userdata")).map_err(io)?;
    // The app signs in with the t3 in T3 Code's folder.
    let linked = bin.join("t3");
    _ = fs::remove_file(&linked);
    symlink(&cli, &linked).map_err(io)?;
    let no_model = bin.join("no-model");
    fs::write(&no_model, "#!/bin/sh\necho 'R3 Code development runs no real model' >&2\nexit 1\n").map_err(io)?;
    fs::set_permissions(&no_model, fs::Permissions::from_mode(0o755)).map_err(io)?;
    write_settings(&home.join("userdata/settings.json"), &node, &agent, &no_model).map_err(io)?;

    let port = TcpListener::bind("127.0.0.1:0").and_then(|listener| listener.local_addr()).map_err(io)?.port();
    let runtime = home.join("userdata/server-runtime.json");
    _ = fs::remove_file(&runtime);
    let log = fs::File::create(home.join("server.log")).map_err(io)?;
    let mut server = Command::new("sh")
        .arg("-c")
        .arg(WATCHDOG)
        .arg(&cli)
        .arg(&home)
        .arg(port.to_string())
        .arg(&checkout)
        .env("T3CODE_HOME", &home)
        .stdin(Stdio::piped())
        .stdout(log.try_clone().map_err(io)?)
        .stderr(log)
        // Ctrl+C in the terminal stops the app, and the app stops the server.
        .process_group(0)
        .spawn()
        .map_err(io)?;

    let host = format!("127.0.0.1:{port}");
    let log = home.join("server.log");
    let mut waited = Duration::ZERO;
    loop {
        if server.try_wait().map_err(io)?.is_some() {
            return Err(failed(format!("T3 Code stopped. See {}", log.display())));
        }
        if runtime.is_file() && http::get(&host, "/.well-known/t3/environment", None).await.is_ok() {
            break;
        }
        if waited >= STARTUP {
            return Err(failed(format!("T3 Code didn't start. See {}", log.display())));
        }
        sleep(Duration::from_millis(250)).await;
        waited += Duration::from_millis(250);
    }

    // The first start has no project yet to start threads in.
    let added = home.join(".project-added");
    if !added.exists() {
        let status = tokio::process::Command::new(&cli)
            .args(["project", "add", "--title", "r3code"])
            .arg(&checkout)
            .env("T3CODE_HOME", &home)
            .stdout(Stdio::null())
            .status()
            .await;
        if status.is_ok_and(|status| status.success()) {
            _ = fs::write(added, "");
        }
    }
    Ok(server)
}

/// The checkout that holds the repository's history, which a worktree shares.
async fn main_checkout(checkout: &Path) -> PathBuf {
    let output = tokio::process::Command::new("git")
        .arg("-C")
        .arg(checkout)
        .args(["rev-parse", "--path-format=absolute", "--git-common-dir"])
        .output()
        .await;
    output
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| Some(Path::new(String::from_utf8(output.stdout).ok()?.trim()).parent()?.to_owned()))
        .unwrap_or_else(|| checkout.to_owned())
}

fn in_path(name: &str) -> Option<PathBuf> {
    env::split_paths(&env::var_os("PATH")?).map(|folder| folder.join(name)).find(|path| path.is_file())
}

/// Turns the real providers off and Replay (dev) on. Paths can move, so this runs on every start;
/// the rest of the settings stay as they are.
fn write_settings(file: &Path, node: &Path, agent: &Path, no_model: &Path) -> std::io::Result<()> {
    let mut settings =
        fs::read(file).ok().and_then(|raw| serde_json::from_slice::<Value>(&raw).ok()).unwrap_or_default();
    let root = object(&mut settings);
    let instances = object(root.entry("providerInstances").or_insert(Value::Null));
    for driver in REAL_PROVIDERS {
        let config = if driver == "codex" { json!({ "binaryPath": no_model }) } else { json!({}) };
        set(instances, driver, json!({ "driver": driver, "enabled": false }), config);
    }
    if !instances.get(REPLAY).is_some_and(|replay| replay.get("displayName").is_some()) {
        set(instances, REPLAY, json!({ "displayName": "Replay (dev)" }), json!({}));
    }
    let config = json!({ "source": "local", "commandPath": node, "commandArgs": [agent] });
    set(instances, REPLAY, json!({ "driver": "acpRegistry", "enabled": true }), config);
    root.entry("defaultModelSelection").or_insert_with(|| json!({ "instanceId": REPLAY, "model": "showcase" }));
    let mut text = serde_json::to_vec_pretty(&settings)?;
    text.push(b'\n');
    fs::write(file, text)
}

/// Sets `fields` and the `config` fields of one provider, and keeps its others.
fn set(instances: &mut Map<String, Value>, id: &str, fields: Value, config: Value) {
    let instance = object(instances.entry(id).or_insert(Value::Null));
    merge(instance, fields);
    if config.as_object().is_some_and(|config| !config.is_empty()) {
        merge(object(instance.entry("config").or_insert(Value::Null)), config);
    }
}

/// The object in `value`, which becomes an empty one if it is something else.
fn object(value: &mut Value) -> &mut Map<String, Value> {
    if !value.is_object() {
        *value = Value::Object(Map::new());
    }
    match value {
        Value::Object(map) => map,
        _ => unreachable!(),
    }
}

fn merge(into: &mut Map<String, Value>, fields: Value) {
    if let Value::Object(fields) = fields {
        into.extend(fields);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_turn_real_providers_off_and_keep_the_rest() {
        let folder = env::temp_dir().join(format!("r3code-dev-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        let file = folder.join("settings.json");
        fs::write(
            &file,
            r#"{"theme":"x","providerInstances":{"claudeAgent":{"driver":"claudeAgent","config":{"a":1}}}}"#,
        )
        .unwrap();
        for _ in 0..2 {
            write_settings(&file, Path::new("/n/node"), Path::new("/s/agent.ts"), Path::new("/b/no-model")).unwrap();
        }
        let settings: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
        fs::remove_dir_all(folder).unwrap();
        let instances = &settings["providerInstances"];
        assert_eq!(settings["theme"], "x");
        assert_eq!(
            instances["claudeAgent"],
            json!({ "driver": "claudeAgent", "config": { "a": 1 }, "enabled": false })
        );
        assert_eq!(instances["codex"]["config"]["binaryPath"], "/b/no-model");
        assert_eq!(instances[REPLAY]["displayName"], "Replay (dev)");
        assert_eq!(instances[REPLAY]["config"]["commandArgs"], json!(["/s/agent.ts"]));
        assert_eq!(settings["defaultModelSelection"]["model"], "showcase");
    }
}
