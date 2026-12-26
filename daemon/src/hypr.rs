// SPDX-License-Identifier: GPL-3.0-or-later

//! Hyprland in place of the GNOME Shell extension: focus comes from the event
//! socket, windows and apps from the request socket.

use std::{
    env,
    io::{BufRead, BufReader, Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    thread,
    time::Duration,
};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, de::DeserializeOwned};

use crate::{
    apps, atspi,
    events::{Bus, Ext},
    shell::{AppList, WindowId, WindowList},
};

const TIMEOUT: Duration = Duration::from_millis(500);

/// Whether the session runs Hyprland; otherwise the GNOME path is used.
pub fn active() -> bool {
    // With lingering the variable outlives Hyprland, even into a GNOME session.
    socket(".socket.sock").is_ok_and(|path| path.exists())
}

fn socket(name: &str) -> Result<PathBuf> {
    let runtime = env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
    let signature = env::var_os("HYPRLAND_INSTANCE_SIGNATURE").context("not a Hyprland session")?;
    Ok(PathBuf::from(runtime).join("hypr").join(signature).join(name))
}

fn request(command: &str) -> Result<String> {
    let mut stream = UnixStream::connect(socket(".socket.sock")?)?;
    stream.set_read_timeout(Some(TIMEOUT))?;
    stream.set_write_timeout(Some(TIMEOUT))?;
    stream.write_all(command.as_bytes())?;
    // Window titles may be cut in the middle of a character.
    let mut reply = Vec::new();
    stream.read_to_end(&mut reply)?;
    Ok(String::from_utf8_lossy(&reply).into_owned())
}

fn query<T: DeserializeOwned>(command: &str) -> Result<T> {
    serde_json::from_str(&request(command)?).with_context(|| format!("reply to {command}"))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Client {
    address: String,
    mapped: bool,
    class: String,
    title: String,
    #[serde(rename = "focusHistoryID")]
    focus_history_id: i32,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Monitor {
    dpms_status: bool,
    focused: bool,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    scale: f64,
    transform: u8,
}

/// A monitor's place in the layout, in the same logical pixels as the cursor.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl Monitor {
    /// The reported size is physical and ignores rotation; odd transforms are a quarter turn.
    fn area(&self) -> Area {
        let logical = |pixels: u32| (f64::from(pixels) / self.scale).round() as u32;
        let (width, height) = (logical(self.width), logical(self.height));
        let (width, height) = if self.transform % 2 == 1 { (height, width) } else { (width, height) };
        Area { x: self.x, y: self.y, width, height }
    }
}

pub fn focused_monitor() -> Result<Option<Area>> {
    Ok(query::<Vec<Monitor>>("j/monitors")?.iter().find(|monitor| monitor.focused).map(Monitor::area))
}

pub fn cursor() -> Result<(i32, i32)> {
    #[derive(Deserialize)]
    struct Cursor {
        x: i32,
        y: i32,
    }
    let cursor: Cursor = query("j/cursorpos")?;
    Ok((cursor.x, cursor.y))
}

/// Whether any monitor is on.
pub fn monitors_on() -> Result<bool> {
    Ok(query::<Vec<Monitor>>("j/monitors")?.iter().any(|monitor| monitor.dpms_status))
}

/// Windows with an app, the most recently focused first.
fn recent(mut clients: Vec<Client>) -> Vec<(WindowId, String, String)> {
    clients.retain(|client| client.mapped && !client.class.is_empty());
    clients.sort_by_key(|client| client.focus_history_id);
    clients
        .into_iter()
        .filter_map(|client| {
            let id = WindowId::from_str_radix(client.address.trim_start_matches("0x"), 16).ok()?;
            Some((id, client.class, client.title))
        })
        .collect()
}

/// Address and process of every window.
pub fn window_pids() -> Result<Vec<(WindowId, u32)>> {
    #[derive(Deserialize)]
    struct Owned {
        address: String,
        pid: i64,
    }
    Ok(query::<Vec<Owned>>("j/clients")?
        .into_iter()
        .filter_map(|client| {
            let address = WindowId::from_str_radix(client.address.trim_start_matches("0x"), 16).ok()?;
            Some((address, u32::try_from(client.pid).ok()?))
        })
        .collect())
}

pub fn close_active_window() -> Result<()> {
    dispatch("hl.dsp.window.close()")
}

pub fn windows() -> Result<WindowList> {
    Ok(recent(query("j/clients")?)
        .into_iter()
        .map(|(id, class, title)| (id, apps::desktop_id_for(&class), title))
        .collect())
}

pub fn apps() -> Result<AppList> {
    let mut list = AppList::new();
    for (id, class, title) in recent(query("j/clients")?) {
        let app = apps::desktop_id_for(&class);
        match list.iter_mut().find(|(known, _, _)| *known == app) {
            Some((_, _, windows)) => windows.push((id, title)),
            None => {
                let name = apps::desktop_name(&app).unwrap_or(class);
                list.push((app, name, vec![(id, title)]));
            }
        }
    }
    Ok(list)
}

/// Workspaces 1 to 10 as a bit mask; special ones have negative ids.
fn workspace_mask(ids: impl IntoIterator<Item = i32>) -> u16 {
    ids.into_iter()
        .filter(|id| (1..=10).contains(id))
        .fold(0, |mask, id| mask | 1 << (id - 1))
}

fn workspaces() -> Result<Ext> {
    #[derive(Deserialize)]
    struct Workspace {
        id: i32,
    }
    let mask = workspace_mask(query::<Vec<Workspace>>("j/workspaces")?.iter().map(|workspace| workspace.id));
    let active = query::<Workspace>("j/activeworkspace")?.id;
    Ok(Ext::Workspaces(mask, u8::try_from(active).unwrap_or(0)))
}

fn changes_workspaces(line: &str) -> bool {
    line.split_once(">>").is_some_and(|(event, _)| {
        matches!(event, "workspace" | "createworkspace" | "destroyworkspace" | "focusedmon")
    })
}

pub fn focus_workspace(id: u8) -> Result<()> {
    dispatch(&format!("hl.dsp.focus({{ workspace = {id} }})"))
}

fn dispatch(call: &str) -> Result<()> {
    let reply = request(&format!("dispatch {call}"))?;
    if reply.trim() != "ok" {
        bail!("{}", reply.trim());
    }
    Ok(())
}

pub fn activate_window(id: WindowId) -> Result<()> {
    dispatch(&format!("hl.dsp.focus({{ window = \"address:0x{id:x}\" }})"))
}

/// The window class of an `activewindow>>class,title` event; empty without a window.
fn focused_class(line: &str) -> Option<&str> {
    let data = line.strip_prefix("activewindow>>")?;
    Some(data.split_once(',').map_or(data, |(class, _)| class))
}

pub fn watch(bus: Bus) -> Result<()> {
    thread::Builder::new()
        .name("hyprland-events".to_owned())
        .spawn(move || {
            let mut reported = false;
            loop {
                if let Err(error) = listen(&bus)
                    && !reported
                {
                    eprintln!("kait2en-touchbar-plus: Hyprland link: {error:#}");
                    reported = true;
                }
                thread::sleep(Duration::from_secs(5));
            }
        })?;
    Ok(())
}

fn listen(bus: &Bus) -> Result<()> {
    let events = UnixStream::connect(socket(".socket2.sock")?)?;
    let send = |class: &str| {
        let app = if class.is_empty() { String::new() } else { apps::desktop_id_for(class) };
        bus.send(Ext::Focus(app));
    };
    // The focus from before this daemon started: events only report changes.
    #[derive(Deserialize)]
    struct Active {
        #[serde(default)]
        class: String,
    }
    let mut last = query::<Active>("j/activewindow")?.class;
    send(&last);
    bus.send(workspaces()?);
    let mut reader = BufReader::new(events);
    let mut line = Vec::new();
    // Titles may cut a character in half, so lines are read as bytes.
    while reader.read_until(b'\n', &mut line)? > 0 {
        let text = String::from_utf8_lossy(&line);
        // A title change repeats the event: a dialog may have come with it.
        if text.starts_with("activewindow>>") {
            atspi::poke();
        }
        // For the bar only a new class matters.
        if let Some(class) = focused_class(text.trim_end())
            && class != last
        {
            last = class.to_owned();
            send(&last);
        }
        if changes_workspaces(&text) {
            bus.send(workspaces()?);
        }
        line.clear();
    }
    bail!("event socket closed")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_focus_events() {
        assert_eq!(focused_class("activewindow>>kitty,a, title"), Some("kitty"));
        assert_eq!(focused_class("activewindow>>,"), Some(""));
        assert_eq!(focused_class("activewindowv2>>563746695bc0"), None);
        assert_eq!(focused_class("windowtitle>>563746695bc0"), None);
    }

    #[test]
    fn parses_workspace_events_and_ids() {
        assert!(changes_workspaces("workspace>>2\n"));
        assert!(changes_workspaces("destroyworkspace>>2"));
        assert!(!changes_workspaces("workspacev2>>2,2"));
        assert!(!changes_workspaces("activewindow>>kitty,workspace"));
        assert_eq!(workspace_mask([1, 3, 10, 11, -98]), 0b10_0000_0101);
    }

    /// Trimmed from `hyprctl -j monitors` of Hyprland 0.56.2.
    #[test]
    fn monitor_area_is_logical() {
        let monitor: Monitor = serde_json::from_str(
            r#"{"id":1,"width":3072,"height":1920,"x":0,"y":0,"scale":1.5,"transform":1,
                "focused":true,"dpmsStatus":true}"#,
        )
        .unwrap();
        assert_eq!(monitor.area(), Area { x: 0, y: 0, width: 1280, height: 2048 });
    }

    /// Trimmed from `hyprctl -j clients` of Hyprland 0.56.2.
    #[test]
    fn parses_clients_by_focus_history() {
        let clients: Vec<Client> = serde_json::from_str(
            r#"[{"address":"0x563745b56200","mapped":true,"hidden":false,"workspace":{"id":1,"name":"1"},
                 "class":"sunna","title":"Sunna","pid":6147,"focusHistoryID":2},
                {"address":"0x563746695bc0","mapped":true,"hidden":false,"workspace":{"id":2,"name":"2"},
                 "class":"kitty","title":"shell","pid":38885,"focusHistoryID":0}]"#,
        )
        .unwrap();
        let windows = recent(clients);
        assert_eq!(windows[0], (0x563746695bc0, "kitty".to_owned(), "shell".to_owned()));
        assert_eq!(windows[1].1, "sunna");
    }
}
