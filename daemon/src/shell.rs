// SPDX-License-Identifier: GPL-3.0-or-later

//! Link to the touchbar-plus GNOME Shell extension: focus, notifications and
//! input suggestions arrive as signals, windows and text go out as calls.
//! On Hyprland the same functions go to `hypr` and `wl-copy` instead.

use std::{
    process::{Command, Stdio},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use zbus::blocking::{Connection, MessageIterator, Proxy, connection::Builder};
use zbus::{MatchRule, message::Type};

use crate::{
    events::{Bus, Ext},
    hypr,
};

const NAME: &str = "org.kait2en.TouchbarPlus.Shell";
const PATH: &str = "/org/kait2en/TouchbarPlus/Shell";
const CALL_TIMEOUT: Duration = Duration::from_millis(200);

pub type WindowId = u64;
pub type WindowList = Vec<(WindowId, String, String)>;
/// Running apps, most recent first: desktop id, name and windows (id, title).
pub type AppList = Vec<(String, String, Vec<(WindowId, String)>)>;
/// The same list as the extension sends it.
type ShellApps = Vec<(String, String, Vec<(u32, String)>)>;

pub fn watch(bus: Bus) -> Result<()> {
    if hypr::active() {
        return hypr::watch(bus);
    }
    thread::Builder::new()
        .name("shell-signals".to_owned())
        .spawn(move || {
            let mut reported = false;
            loop {
                if let Err(error) = listen(&bus)
                    && !reported {
                        eprintln!("kait2en-touchbar-plus: shell extension link: {error:#}");
                        reported = true;
                    }
                thread::sleep(Duration::from_secs(5));
            }
        })?;
    Ok(())
}

fn listen(bus: &Bus) -> Result<()> {
    let connection = Connection::session().context("connect session bus")?;
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .sender(NAME)?
        .path(PATH)?
        .interface(NAME)?
        .build();
    let messages = MessageIterator::for_match_rule(rule, &connection, None)?;
    // The focus from before this daemon started: signals only report changes.
    if let Ok(reply) = connection.call_method(Some(NAME), PATH, Some(NAME), "GetFocus", &())
        && let Ok((app,)) = reply.body().deserialize::<(String,)>() {
            bus.send(Ext::Focus(app));
        }
    for message in messages {
        let message = message?;
        let header = message.header();
        let body = message.body();
        match header.member().map(|member| member.as_str()) {
            Some("FocusChanged") => {
                let Ok((app,)) = body.deserialize::<(String,)>() else { continue };
                crate::atspi::poke();
                bus.send(Ext::Focus(app));
            }
            Some("Notification") => {
                let Ok((app, title, text)) = body.deserialize::<(String, String, String)>() else {
                    eprintln!("kait2en-touchbar-plus: unexpected Notification signal");
                    continue;
                };
                let icon = crate::apps::notice_icon(&app, "").map(|path| path.to_string_lossy().into_owned());
                bus.send(Ext::Notification { app, title, text, icon, replaces: false });
            }
            Some("Suggestions") => {
                let Ok((items,)) = body.deserialize::<(Vec<String>,)>() else { continue };
                bus.send(Ext::Suggestions(items));
            }
            Some("SuggestionsHidden") => bus.send(Ext::SuggestionsHidden),
            _ => {}
        }
    }
    Err(anyhow::anyhow!("session bus iterator ended"))
}

fn proxy() -> Result<Proxy<'static>> {
    let connection = Builder::session()?.method_timeout(CALL_TIMEOUT).build()?;
    Ok(Proxy::new(&connection, NAME, PATH, NAME)?)
}

fn fetch_windows() -> Result<WindowList> {
    if hypr::active() {
        return hypr::windows();
    }
    let (windows,): (Vec<(u32, String, String)>,) = proxy()?.call("ListWindows", &())?;
    Ok(windows.into_iter().map(|(id, app, title)| (id.into(), app, title)).collect())
}

fn fetch_apps() -> Result<AppList> {
    if hypr::active() {
        return hypr::apps();
    }
    let (apps,): (ShellApps,) = proxy()?.call("ListApps", &())?;
    Ok(apps
        .into_iter()
        .map(|(id, name, windows)| (id, name, windows.into_iter().map(|(id, title)| (id.into(), title)).collect()))
        .collect())
}

/// Open windows, asked on a worker so a missing extension never stalls the
/// bar. `None` reports that there was no answer.
pub fn list_windows(bus: Bus) {
    thread::spawn(move || bus.send(Ext::Windows(fetch_windows().ok())));
}

/// Running apps in the order of the app switcher.
pub fn list_apps(bus: Bus) {
    thread::spawn(move || bus.send(Ext::Apps(fetch_apps().ok())));
}

pub fn activate_window(id: WindowId) {
    let result = if hypr::active() {
        hypr::activate_window(id)
    } else {
        u32::try_from(id)
            .map_err(anyhow::Error::from)
            .and_then(|id| Ok(proxy()?.call::<_, _, ()>("ActivateWindow", &(id,))?))
    };
    if let Err(error) = result {
        eprintln!("kait2en-touchbar-plus: activate window: {error:#}");
    }
}

/// Brings the latest window of the app called `name` to the front. The
/// notification source and the app list share the app's display name.
pub fn focus_app(name: &str) {
    let apps = match fetch_apps() {
        Ok(apps) => apps,
        Err(error) => {
            eprintln!("kait2en-touchbar-plus: focus app: {error:#}");
            return;
        }
    };
    let wanted = name.to_lowercase();
    let found = apps
        .iter()
        .find(|(id, app, _)| {
            let stem = id.trim_end_matches(".desktop").to_lowercase();
            app.to_lowercase() == wanted || stem == wanted
        })
        .or_else(|| {
            apps.iter().find(|(_, app, _)| {
                let app = app.to_lowercase();
                app.contains(&wanted) || wanted.contains(&app)
            })
        });
    if let Some((_, _, windows)) = found
        && let Some((id, _)) = windows.first()
    {
        activate_window(*id);
    }
}

pub fn select_suggestion(index: u32) {
    if let Err(error) = proxy().and_then(|p| Ok(p.call::<_, _, ()>("SelectSuggestion", &(index,))?)) {
        eprintln!("kait2en-touchbar-plus: select suggestion: {error:#}");
    }
}

/// Puts `text` on the clipboard through the shell or `wl-copy`.
pub fn insert_text(text: &str) -> bool {
    if hypr::active() {
        // `wl-copy` forks to serve the text; null outputs let the parent return.
        return Command::new("wl-copy")
            .args(["--type", "text/plain;charset=utf-8", "--", text])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .inspect_err(|error| eprintln!("kait2en-touchbar-plus: wl-copy: {error}"))
            .is_ok_and(|status| status.success());
    }
    match proxy().and_then(|p| Ok(p.call::<_, _, ()>("InsertText", &(text,))?)) {
        Ok(()) => true,
        Err(error) => {
            eprintln!("kait2en-touchbar-plus: insert text: {error:#}");
            false
        }
    }
}
