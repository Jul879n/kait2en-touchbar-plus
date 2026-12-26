// SPDX-License-Identifier: GPL-3.0-or-later

//! State and switching of the quick toggles. Every command runs on its own
//! short-lived thread, never in the render loop, and reports through the bus.

use std::{
    process::{Child, Command, Stdio},
    sync::{
        Mutex,
        atomic::{AtomicU8, Ordering},
    },
    thread,
};

use crate::{
    events::{Bus, Ext},
    hypr,
    layout::Toggle,
};

static CAFFEINE: Mutex<Option<Child>> = Mutex::new(None);
/// Toggles some row of the layout has: only those are worth a process to read.
static WANTED: AtomicU8 = AtomicU8::new(0);

pub fn set_wanted(toggles: impl IntoIterator<Item = Toggle>) {
    WANTED.store(toggles.into_iter().fold(0, |mask, toggle| mask | 1 << toggle.index()), Ordering::Relaxed);
}

fn output(program: &str, args: &[&str]) -> Option<String> {
    let out = Command::new(program).args(args).output().ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

fn run(program: &str, args: &[&str]) {
    if let Err(error) = Command::new(program)
        .args(args)
        .stdout(Stdio::null())
        .status()
    {
        eprintln!("kait2en-touchbar-plus: {program}: {error}");
    }
}

/// A DankMaterialShell IPC call and its answer.
fn dms(target: &str, function: &str) -> Option<String> {
    output("dms", &["ipc", "call", target, function])
}

/// The state DMS saves on every change. Reading it is free, while each
/// `dms ipc` call takes some 50 ms of CPU. It omits what is off.
fn saved_dms(toggle: Toggle) -> Option<bool> {
    let key = match toggle {
        Toggle::Dnd => "doNotDisturb",
        Toggle::NightLight => "nightModeEnabled",
        Toggle::Caffeine => "idleInhibited",
        Toggle::Wifi | Toggle::Bluetooth => return None,
    };
    let state = std::env::var_os("XDG_STATE_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".local/state")))?;
    let session = std::fs::read(state.join("dms/session.json")).ok()?;
    let session: serde_json::Value = serde_json::from_slice(&session).ok()?;
    Some(session.as_object()?.get(key).and_then(serde_json::Value::as_bool).unwrap_or(false))
}

/// Do not disturb, night light and caffeine live in DMS on Hyprland.
fn read_dms(toggle: Toggle) -> Option<bool> {
    if let Some(on) = saved_dms(toggle) {
        return Some(on);
    }
    let (target, function, on) = match toggle {
        Toggle::Dnd => ("notifications", "getDoNotDisturb", "true"),
        Toggle::NightLight => ("night", "status", "Night mode: enabled"),
        Toggle::Caffeine => ("inhibit", "status", "Idle inhibit is enabled"),
        Toggle::Wifi | Toggle::Bluetooth => return None,
    };
    Some(dms(target, function).is_some_and(|answer| answer.starts_with(on)))
}

fn set_dms(toggle: Toggle, on: bool) -> bool {
    let (target, function) = match (toggle, on) {
        (Toggle::Dnd, true) => ("notifications", "enableDoNotDisturbIndefinitely"),
        (Toggle::Dnd, false) => ("notifications", "disableDoNotDisturb"),
        (Toggle::NightLight, true) => ("night", "enable"),
        (Toggle::NightLight, false) => ("night", "disable"),
        (Toggle::Caffeine, true) => ("inhibit", "enable"),
        (Toggle::Caffeine, false) => ("inhibit", "disable"),
        (Toggle::Wifi | Toggle::Bluetooth, _) => return false,
    };
    if dms(target, function).is_none() {
        eprintln!("kait2en-touchbar-plus: dms ipc call {target} {function} failed");
    }
    true
}

fn caffeine_on() -> bool {
    let mut child = CAFFEINE.lock().unwrap_or_else(|e| e.into_inner());
    match child.as_mut() {
        Some(process) => match process.try_wait() {
            Ok(None) => true,
            _ => {
                *child = None;
                false
            }
        },
        None => false,
    }
}

pub fn read(toggle: Toggle) -> bool {
    if hypr::active()
        && let Some(on) = read_dms(toggle)
    {
        return on;
    }
    match toggle {
        Toggle::Dnd => output("gsettings", &["get", "org.gnome.desktop.notifications", "show-banners"])
            .is_some_and(|v| v == "false"),
        Toggle::NightLight => output(
            "gsettings",
            &["get", "org.gnome.settings-daemon.plugins.color", "night-light-enabled"],
        )
        .is_some_and(|v| v == "true"),
        Toggle::Caffeine => caffeine_on(),
        Toggle::Wifi => output("nmcli", &["radio", "wifi"]).is_some_and(|v| v == "enabled"),
        Toggle::Bluetooth => {
            output("bluetoothctl", &["show"]).is_some_and(|v| v.contains("Powered: yes"))
        }
    }
}

fn read_all() -> [bool; 5] {
    let mut states = [false; 5];
    let wanted = WANTED.load(Ordering::Relaxed);
    for toggle in Toggle::ALL {
        if wanted & 1 << toggle.index() != 0 {
            states[toggle.index()] = read(toggle);
        }
    }
    states
}

/// Reads every state in the background.
pub fn refresh(bus: &Bus) {
    let bus = bus.clone();
    thread::spawn(move || bus.send(Ext::Toggles(read_all())));
}

/// Switches `toggle` to `on` in the background, then reports all states.
pub fn set(toggle: Toggle, on: bool, bus: &Bus) {
    let bus = bus.clone();
    thread::spawn(move || {
        let word = if on { "on" } else { "off" };
        if hypr::active() && set_dms(toggle, on) {
            bus.send(Ext::Toggles(read_all()));
            return;
        }
        match toggle {
            Toggle::Dnd => run(
                "gsettings",
                &["set", "org.gnome.desktop.notifications", "show-banners", if on { "false" } else { "true" }],
            ),
            Toggle::NightLight => run(
                "gsettings",
                &["set", "org.gnome.settings-daemon.plugins.color", "night-light-enabled", if on { "true" } else { "false" }],
            ),
            Toggle::Caffeine => {
                let mut child = CAFFEINE.lock().unwrap_or_else(|e| e.into_inner());
                if on && child.is_none() {
                    *child = Command::new("gnome-session-inhibit")
                        .args([
                            "--app-id=kait2en-touchbar-plus",
                            "--reason=Cafeina",
                            "--inhibit=idle",
                            "--inhibit=suspend",
                            "--inhibit-only",
                        ])
                        .stdout(Stdio::null())
                        .spawn()
                        .map_err(|error| eprintln!("kait2en-touchbar-plus: gnome-session-inhibit: {error}"))
                        .ok();
                } else if !on && let Some(mut process) = child.take() {
                    let _ = process.kill();
                    let _ = process.wait();
                }
            }
            Toggle::Wifi => run("nmcli", &["radio", "wifi", word]),
            Toggle::Bluetooth => run("bluetoothctl", &["power", word]),
        }
        bus.send(Ext::Toggles(read_all()));
    });
}

/// Ends the caffeine inhibitor when the daemon exits.
pub fn shutdown() {
    if let Some(mut process) = CAFFEINE.lock().unwrap_or_else(|e| e.into_inner()).take() {
        let _ = process.kill();
        let _ = process.wait();
    }
}
