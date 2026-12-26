// SPDX-License-Identifier: GPL-3.0-or-later

//! Local interface of the island: a Unix socket in the runtime directory
//! (mode 0600), the `--activity` command and the Claude Code hook. Commands
//! carry only data to show; nothing received is ever executed.

use std::{
    fs,
    io::{Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
    },
    path::PathBuf,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, anyhow, bail};
use serde::{Deserialize, Serialize};

use crate::{
    events::{Bus, Ext},
    hypr,
    island::CLAUDE_PREFIX,
};

const SOCKET: &str = "kait2en-touchbar-plus.sock";
const MAX_MESSAGE: u64 = 2048;
/// What the hook reads from Claude Code; tool inputs can be large.
const MAX_HOOK_INPUT: u64 = 8 << 20;
const TIMEOUT: Duration = Duration::from_millis(300);
const MAX_ID: usize = 80;
const MAX_LABEL: usize = 80;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Op {
    Start,
    Update,
    End,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    Working,
    Ask,
    Done,
    Error,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub op: Op,
    pub id: String,
    pub state: Option<State>,
    pub label: Option<String>,
    pub progress: Option<u8>,
    /// Hyprland window address.
    pub window: Option<u64>,
}

impl Command {
    /// Rejects a bad id or progress and makes the label one short line.
    fn checked(mut self) -> Result<Self> {
        let allowed = |c: char| c.is_ascii_alphanumeric() || "._:-".contains(c);
        if self.id.is_empty() || self.id.len() > MAX_ID || !self.id.chars().all(allowed) {
            bail!("id must be 1 to {MAX_ID} characters of a-z A-Z 0-9 . _ : -");
        }
        if self.progress.is_some_and(|progress| progress > 100) {
            bail!("progress must be 0 to 100");
        }
        self.label = self.label.map(|label| {
            let line: String = label.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_LABEL).collect();
            line.trim().to_owned()
        });
        Ok(self)
    }
}

fn parse_window(text: &str) -> Result<u64> {
    let digits = text.strip_prefix("0x").unwrap_or(text);
    u64::from_str_radix(digits, 16).map_err(|_| anyhow!("window must be a hex address, as in hyprctl clients"))
}

/// `--activity <start|update|end> --id ID [--state S] [--label T] [--progress N] [--window A]`
pub fn parse_args(args: &[String]) -> Result<Command> {
    let mut args = args.iter();
    let op = match args.next().map(String::as_str) {
        Some("start") => Op::Start,
        Some("update") => Op::Update,
        Some("end") => Op::End,
        _ => bail!("--activity needs start, update or end"),
    };
    let mut command = Command { op, id: String::new(), state: None, label: None, progress: None, window: None };
    while let Some(flag) = args.next() {
        let value = args.next().with_context(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--id" => command.id = value.clone(),
            "--state" => {
                command.state = Some(match value.as_str() {
                    "working" => State::Working,
                    "ask" => State::Ask,
                    "done" => State::Done,
                    "error" => State::Error,
                    _ => bail!("state must be working, ask, done or error"),
                });
            }
            "--label" => command.label = Some(value.clone()),
            "--progress" => command.progress = Some(value.parse().context("progress must be 0 to 100")?),
            "--window" => command.window = Some(parse_window(value)?),
            _ => bail!("unknown option {flag}"),
        }
    }
    command.checked()
}

fn socket_path() -> Result<PathBuf> {
    let dir = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    Ok(PathBuf::from(dir).join(SOCKET))
}

pub fn send(command: &Command) -> Result<()> {
    let mut stream = UnixStream::connect(socket_path()?).context("the bar is not listening")?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(&serde_json::to_vec(command)?)?;
    stream.shutdown(std::net::Shutdown::Write)?;
    let mut reply = String::new();
    stream.take(MAX_MESSAGE).read_to_string(&mut reply)?;
    if reply != "ok" {
        bail!("{reply}");
    }
    Ok(())
}

fn receive(stream: &mut UnixStream) -> Result<Command> {
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    let mut message = Vec::new();
    stream.take(MAX_MESSAGE + 1).read_to_end(&mut message)?;
    if message.len() as u64 > MAX_MESSAGE {
        bail!("message too long");
    }
    serde_json::from_slice::<Command>(&message)?.checked()
}

fn bind(path: &std::path::Path) -> Result<UnixListener> {
    // A socket left by a daemon that died refuses the new one.
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

pub fn watch(bus: Bus) -> Result<()> {
    let listener = bind(&socket_path()?).context("activity socket")?;
    thread::Builder::new().name("activity-socket".to_owned()).spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let reply = match receive(&mut stream) {
                Ok(command) => {
                    bus.send(Ext::Activity(command));
                    "ok".to_owned()
                }
                Err(error) => format!("{error:#}"),
            };
            let _ = stream.write_all(reply.as_bytes());
        }
    })?;
    Ok(())
}

/// The fields of a Claude Code hook the island uses (code.claude.com/docs/en/hooks).
#[derive(Deserialize)]
struct Hook {
    session_id: String,
    hook_event_name: String,
    #[serde(default)]
    cwd: String,
    #[serde(default)]
    notification_type: String,
}

/// What a hook event means for the island, without the window.
fn hook_command(input: &[u8]) -> Option<Command> {
    let hook: Hook = serde_json::from_slice(input).ok()?;
    let (op, state) = match hook.hook_event_name.as_str() {
        "UserPromptSubmit" => (Op::Start, Some(State::Working)),
        "PostToolUse" | "PostToolUseFailure" => (Op::Update, Some(State::Working)),
        "PermissionRequest" => (Op::Update, Some(State::Ask)),
        "Notification" if matches!(hook.notification_type.as_str(), "permission_prompt" | "elicitation_dialog") => {
            (Op::Update, Some(State::Ask))
        }
        "Stop" => (Op::Update, Some(State::Done)),
        "StopFailure" => (Op::Update, Some(State::Error)),
        "Interrupt" | "SessionEnd" => (Op::End, None),
        _ => return None,
    };
    let session: String = hook.session_id.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '-').take(64).collect();
    let project = std::path::Path::new(&hook.cwd).file_name().map(|name| name.to_string_lossy().into_owned());
    Command { op, id: format!("{CLAUDE_PREFIX}{session}"), state, label: project, progress: None, window: None }.checked().ok()
}

/// Parent of a process, from `/proc/<pid>/stat`.
fn parent(pid: u32) -> Option<u32> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    // The name may hold spaces and parentheses: fields start after the last one.
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

/// The window of the terminal this process runs in. Under tmux the ancestors
/// lead to its server, so the walk starts at the attached client.
fn own_window() -> Option<u64> {
    if !hypr::active() {
        return None;
    }
    let mut pid = std::process::id();
    if std::env::var_os("TMUX").is_some() {
        let out = std::process::Command::new("tmux").args(["display-message", "-p", "#{client_pid}"]).output().ok()?;
        pid = String::from_utf8_lossy(&out.stdout).trim().parse().ok()?;
    }
    let windows = hypr::window_pids().ok()?;
    std::iter::successors(Some(pid), |&pid| parent(pid).filter(|&up| up > 1))
        .take(32)
        .find_map(|pid| windows.iter().find(|(_, owner)| *owner == pid).map(|(window, _)| *window))
}

/// `--claude-hook`: reads the hook JSON from stdin. It never fails and never
/// prints, so it cannot block or answer anything in Claude Code.
pub fn claude_hook() {
    let mut input = Vec::new();
    if std::io::stdin().take(MAX_HOOK_INPUT).read_to_end(&mut input).is_err() {
        return;
    }
    let Some(mut command) = hook_command(&input) else {
        return;
    };
    // After a tool the window is already known.
    if command.op == Op::Start || command.state.is_some_and(|state| state != State::Working) {
        command.window = own_window();
    }
    let _ = send(&command);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(text: &str) -> Vec<String> {
        text.split(' ').map(str::to_owned).collect()
    }

    #[test]
    fn arguments_are_checked_and_bounded() {
        let command = parse_args(&args("start --id build.1 --state working --label Hola --progress 40 --window 0x1f")).unwrap();
        assert_eq!((command.progress, command.window), (Some(40), Some(31)));
        for bad in [
            "run --id a",
            "start",
            "start --id a/b",
            "start --id a --progress 101",
            "start --id a --state approve",
            "start --id a --window kitty",
            "start --id a --exec rm",
        ] {
            assert!(parse_args(&args(bad)).is_err(), "{bad}");
        }
        let long = Command { label: Some(format!("a\n{}", "b".repeat(500))), ..command };
        let label = long.checked().unwrap().label.unwrap();
        assert_eq!(label.chars().count(), MAX_LABEL);
        assert!(!label.contains('\n'));
    }

    #[test]
    fn hook_events_map_to_states() {
        let hook = |event: &str, extra: &str| {
            let input = format!(r#"{{"session_id":"abc-1","cwd":"/home/x/proj","hook_event_name":"{event}"{extra}}}"#);
            hook_command(input.as_bytes()).map(|command| (command.op, command.state, command.id, command.label))
        };
        let id = "claude:abc-1".to_owned();
        let label = Some("proj".to_owned());
        assert_eq!(hook("PermissionRequest", r#","tool_name":"Bash","tool_input":{}"#), Some((Op::Update, Some(State::Ask), id.clone(), label.clone())));
        assert_eq!(hook("Stop", ""), Some((Op::Update, Some(State::Done), id.clone(), label.clone())));
        assert_eq!(hook("SessionEnd", ""), Some((Op::End, None, id, label)));
        assert_eq!(hook("Notification", r#","notification_type":"idle_prompt""#), None);
        assert_eq!(hook_command(b"not json"), None);
    }

    #[test]
    fn socket_is_private_and_answers() {
        let path = std::env::temp_dir().join(format!("tbp-{}.sock", std::process::id()));
        let listener = bind(&path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let mut client = UnixStream::connect(&path).unwrap();
        client.write_all(br#"{"op":"start","id":"a","exec":"rm"}"#).unwrap();
        client.shutdown(std::net::Shutdown::Write).unwrap();
        let (mut stream, _) = listener.accept().unwrap();
        assert!(receive(&mut stream).is_err(), "unknown fields are refused");
        fs::remove_file(&path).unwrap();
    }
}
