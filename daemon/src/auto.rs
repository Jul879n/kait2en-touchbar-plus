// SPDX-License-Identifier: GPL-3.0-or-later

//! The app zone of an app without a profile in `layout.toml`: its kind, told
//! from its id and `.desktop` entry, picks the keys; its `Actions` follow.

use std::{
    collections::HashMap,
    sync::Mutex,
};

use input_linux::Key;
use serde_json::{Value, json};

use crate::{
    apps, ascii_label, i18n,
    keys::{self, CustomAction},
    layout::{self, ItemKind, KeySpec},
};

/// Lucide icon and combination of one key.
type Shortcut = (&'static str, &'static str);

/// What an app is for, as far as its keys go.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Browser,
    WebApp,
    Terminal,
    Files,
    Ide,
    Editor,
    Chat,
    Mail,
    Music,
    Video,
    Pdf,
    ImageViewer,
    Graphics,
    Office,
    Game,
    Settings,
}

impl Kind {
    const ALL: [Self; 16] = [
        Self::Browser, Self::WebApp, Self::Terminal, Self::Files, Self::Ide, Self::Editor, Self::Chat, Self::Mail,
        Self::Music, Self::Video, Self::Pdf, Self::ImageViewer, Self::Graphics, Self::Office, Self::Game, Self::Settings,
    ];

    fn shortcuts(self) -> &'static [Shortcut] {
        match self {
            Self::Browser => &[("arrow-left", "alt+left"), ("arrow-right", "alt+right"), ("rotate-cw", "ctrl+r"), ("plus", "ctrl+t"), ("x", "ctrl+w")],
            // A web app has no tabs.
            Self::WebApp => &[("arrow-left", "alt+left"), ("arrow-right", "alt+right"), ("rotate-cw", "ctrl+r"), ("zoom-in", "ctrl+="), ("zoom-out", "ctrl+-")],
            Self::Terminal => &[("plus", "ctrl+shift+t"), ("copy", "ctrl+shift+c"), ("clipboard-paste", "ctrl+shift+v"), ("eraser", "ctrl+l")],
            Self::Files => &[("arrow-left", "alt+left"), ("arrow-right", "alt+right"), ("arrow-up", "alt+up"), ("folder-plus", "ctrl+shift+n"), ("search", "ctrl+f")],
            Self::Ide => &[("save", "ctrl+s"), ("undo-2", "ctrl+z"), ("redo-2", "ctrl+shift+z"), ("search", "ctrl+shift+f"), ("command", "ctrl+shift+p")],
            Self::Editor => &[("save", "ctrl+s"), ("undo-2", "ctrl+z"), ("redo-2", "ctrl+shift+z"), ("search", "ctrl+f")],
            // Quick switcher, search and previous/next conversation.
            Self::Chat => &[("command", "ctrl+k"), ("search", "ctrl+f"), ("chevrons-up", "alt+up"), ("chevrons-down", "alt+down")],
            Self::Mail => &[("plus", "ctrl+n"), ("reply", "ctrl+r"), ("reply-all", "ctrl+shift+r"), ("send", "ctrl+enter")],
            Self::Video => &[("arrow-left", "left"), ("arrow-right", "right"), ("maximize", "f")],
            Self::Pdf => &[("zoom-in", "ctrl+="), ("zoom-out", "ctrl+-"), ("search", "ctrl+f"), ("printer", "ctrl+p")],
            Self::ImageViewer => &[("arrow-left", "left"), ("arrow-right", "right"), ("zoom-in", "ctrl+="), ("zoom-out", "ctrl+-")],
            Self::Graphics => &[("save", "ctrl+s"), ("undo-2", "ctrl+z"), ("redo-2", "ctrl+shift+z"), ("zoom-in", "ctrl+="), ("zoom-out", "ctrl+-")],
            Self::Office => &[("save", "ctrl+s"), ("undo-2", "ctrl+z"), ("redo-2", "ctrl+y"), ("search", "ctrl+f"), ("printer", "ctrl+p")],
            Self::Settings => &[("arrow-left", "alt+left"), ("search", "ctrl+f")],
            // Their own widget says more than any key.
            Self::Music | Self::Game => &[],
        }
    }

    /// The bar's own item this kind also gets.
    fn extra(self) -> Option<ItemKind> {
        match self {
            Self::Chat => Some(ItemKind::Emoji),
            Self::Music => Some(ItemKind::NowPlaying),
            Self::Game => Some(ItemKind::Screenshot),
            _ => None,
        }
    }
}

/// Entries filed under `Game` that are not one.
const LAUNCHERS: [&str; 6] = [
    "steam.desktop",
    "heroic.desktop",
    "net.lutris.Lutris.desktop",
    "io.github.benjamimgois.goverlay.desktop",
    "lfm-app.desktop",
    "hermes.desktop",
];

/// Sites and names that make a web app a chat.
const CHATS: [&str; 6] = ["whatsapp", "discord", "slack", "teams", "telegram", "element"];

const MAX_ACTIONS: usize = 2;

/// A Chromium `--app` window or installed web app, by its window class.
fn is_web_app(stem: &str) -> bool {
    ["chrome-", "chromium-", "brave-", "msedge-"].iter().any(|prefix| stem.starts_with(prefix))
        && (stem.contains("__") || stem.ends_with("-Default") || stem.contains("-Profile_"))
}

fn classify(id: &str, body: Option<&str>) -> Option<Kind> {
    let stem = id.strip_suffix(".desktop").unwrap_or(id);
    let value = |key| body.and_then(|body| apps::group_value(body, "Desktop Entry", key));
    if is_web_app(stem) {
        let name = format!("{stem} {}", value("Name=").unwrap_or_default()).to_lowercase();
        return Some(if CHATS.iter().any(|chat| name.contains(chat)) { Kind::Chat } else { Kind::WebApp });
    }
    if LAUNCHERS.contains(&id) {
        return None;
    }
    if body.is_none() {
        // Proton and Wine windows carry no desktop entry.
        let game = stem.starts_with("steam_app_") || stem.to_ascii_lowercase().ends_with(".exe") || stem == "gamescope";
        return game.then_some(Kind::Game);
    }
    let categories: Vec<&str> = value("Categories=").unwrap_or_default().split(';').collect();
    let mimes: Vec<&str> = value("MimeType=").unwrap_or_default().split(';').collect();
    let has = |names: &[&str]| names.iter().any(|name| categories.contains(name));
    let opens = |prefix: &str| mimes.iter().any(|mime| mime.starts_with(prefix));
    let kind = if has(&["WebBrowser"]) {
        Kind::Browser
    } else if has(&["TerminalEmulator"]) {
        Kind::Terminal
    } else if has(&["FileManager"]) {
        Kind::Files
    } else if has(&["InstantMessaging", "Chat", "IRCClient"]) {
        Kind::Chat
    } else if has(&["Email"]) {
        Kind::Mail
    } else if has(&["IDE"]) {
        Kind::Ide
    } else if has(&["TextEditor"]) {
        Kind::Editor
    } else if has(&["Game"]) {
        Kind::Game
    } else if has(&["Viewer"]) {
        if has(&["Office", "VectorGraphics"]) || opens("application/pdf") { Kind::Pdf } else { Kind::ImageViewer }
    } else if has(&["Office"]) && !has(&["Calendar", "ContactManagement"]) {
        Kind::Office
    } else if has(&["Graphics"]) && !has(&["Scanning"]) {
        Kind::Graphics
    } else if has(&["Video"]) && has(&["Player"]) {
        Kind::Video
    } else if has(&["Music", "Player"]) {
        Kind::Music
    } else if has(&["Settings", "DesktopSettings", "HardwareSettings"]) {
        Kind::Settings
    // Categories say nothing useful: what the app opens may.
    } else if mimes.contains(&"x-scheme-handler/http") {
        Kind::Browser
    } else if mimes.contains(&"x-scheme-handler/mailto") {
        Kind::Mail
    } else if opens("application/pdf") {
        Kind::Pdf
    } else if opens("image/") {
        Kind::ImageViewer
    } else if opens("text/plain") {
        Kind::Editor
    } else if opens("audio/") {
        Kind::Music
    } else if opens("video/") {
        Kind::Video
    } else {
        return None;
    };
    Some(kind)
}

fn combination(send: &str) -> Vec<Key> {
    keys::combination(send).expect("built-in combination is valid")
}

/// Every key an automatic row may send, for the virtual keyboard.
pub fn send_keys() -> impl Iterator<Item = Key> {
    Kind::ALL.iter().flat_map(|kind| kind.shortcuts()).flat_map(|(_, send)| combination(send))
}

/// The automatic row of an app, or none when its kind is unknown.
pub fn profile_for(desktop_id: &str) -> Option<Vec<ItemKind>> {
    static CACHE: Mutex<Option<HashMap<String, Option<Vec<ItemKind>>>>> = Mutex::new(None);
    // The id comes from a window class: never let it name a path.
    if !apps::is_desktop_id(desktop_id) {
        return None;
    }
    CACHE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .entry(desktop_id.to_owned())
        .or_insert_with(|| profile(desktop_id, apps::desktop_body(desktop_id).as_deref(), i18n::code()))
        .clone()
}

/// The row of an app of no known kind and without a `default`: its own
/// `.desktop` actions, else the time, the weather and the battery.
pub fn fallback(desktop_id: &str) -> Vec<ItemKind> {
    let body = apps::is_desktop_id(desktop_id).then(|| apps::desktop_body(desktop_id)).flatten();
    fallback_row(body.as_deref(), i18n::code())
}

fn fallback_row(body: Option<&str>, lang: &str) -> Vec<ItemKind> {
    let mut items = body.map(|body| actions(body, lang)).unwrap_or_default();
    if items.is_empty() {
        items = vec![ItemKind::Clock, ItemKind::Weather, ItemKind::Battery];
    }
    items.extend([ItemKind::Playback, ItemKind::Controls]);
    items
}

fn key(label: Option<&'static str>, icon: Option<&'static str>, action: CustomAction) -> ItemKind {
    ItemKind::Key(KeySpec { app_icon: None, label, icon, action })
}

/// Text keys for the first `.desktop` actions.
fn actions(body: &str, lang: &str) -> Vec<ItemKind> {
    let found: Vec<(&str, String)> = apps::group_value(body, "Desktop Entry", "Actions=")
        .unwrap_or_default()
        .split(';')
        .filter_map(|id| {
            let group = format!("Desktop Action {id}");
            let name = apps::group_value(body, &group, &format!("Name[{lang}]="))
                // Some entries (Firefox) only ship regional names.
                .or_else(|| apps::group_value(body, &group, &format!("Name[{lang}_ES]=")))
                .or_else(|| apps::group_value(body, &group, "Name="))?;
            let exec = strip_field_codes(apps::group_value(body, &group, "Exec=")?);
            Some((name, exec))
        })
        .take(MAX_ACTIONS)
        .collect();
    let mut seen: Vec<(&str, String)> = Vec::new();
    found
        .into_iter()
        .map(|(name, exec)| {
            let mut label = ascii_label(name);
            // "New window" and "New private window" cut to the same text:
            // the later one keeps only the words that tell them apart.
            if let Some((first, _)) = seen.iter().find(|(_, other)| *other == label) {
                let apart: Vec<_> =
                    name.split_whitespace().filter(|word| !first.split_whitespace().any(|w| w == *word)).collect();
                let apart: Vec<_> = apart.iter().skip_while(|word| word.len() <= 2).copied().collect();
                if !apart.is_empty() {
                    label = ascii_label(&apart.join(" "));
                }
            }
            seen.push((name, label.clone()));
            key(Some(layout::intern(&label)), None, CustomAction::Run(exec))
        })
        .collect()
}

fn profile(id: &str, body: Option<&str>, lang: &str) -> Option<Vec<ItemKind>> {
    let kind = classify(id, body)?;
    let mut items: Vec<ItemKind> = kind
        .shortcuts()
        .iter()
        .map(|(icon, send)| key(None, Some(*icon), CustomAction::Send(combination(send))))
        .collect();
    items.extend(kind.extra());
    items.extend(body.map(|body| actions(body, lang)).unwrap_or_default());
    items.extend([ItemKind::Playback, ItemKind::Controls]);
    Some(items)
}

/// Every kind with its keys and the installed apps that fall in it, for the
/// settings app (`--list-app-types`). Keys and actions are `layout.toml` items.
pub fn types(apps: &[(String, String)], lang: &str) -> Value {
    let kinds: Vec<Value> = Kind::ALL
        .iter()
        .map(|&kind| {
            let mut items: Vec<Value> = kind
                .shortcuts()
                .iter()
                .map(|(icon, send)| json!({ "type": "key", "icon": icon, "send": send }))
                .collect();
            items.extend(kind.extra().map(|item| {
                let name = match item {
                    ItemKind::Emoji => "emoji",
                    ItemKind::NowPlaying => "now_playing",
                    _ => "screenshot",
                };
                json!({ "type": name })
            }));
            let apps: Vec<Value> = apps
                .iter()
                .filter(|(id, body)| classify(id, Some(body)) == Some(kind))
                .map(|(id, body)| {
                    let name = apps::group_value(body, "Desktop Entry", &format!("Name[{lang}]="))
                        .or_else(|| apps::group_value(body, "Desktop Entry", "Name="))
                        .unwrap_or(id);
                    let actions: Vec<Value> = actions(body, lang)
                        .into_iter()
                        .filter_map(|item| match item {
                            ItemKind::Key(KeySpec { label: Some(label), action: CustomAction::Run(run), .. }) => {
                                Some(json!({ "type": "key", "label": label, "run": run }))
                            }
                            _ => None,
                        })
                        .collect();
                    json!({ "id": id, "name": name, "actions": actions })
                })
                .collect();
            json!({ "kind": format!("{kind:?}"), "items": items, "apps": apps })
        })
        .collect();
    Value::Array(kinds)
}

/// `Exec=` without its `%u`-like codes; `%%` is a literal percent.
fn strip_field_codes(exec: &str) -> String {
    let mut out = String::new();
    let mut chars = exec.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
        } else if chars.next() == Some('%') {
            out.push('%');
        }
    }
    out.trim().to_owned()
}

/// Drops `.desktop` actions, last first, while the row is wider than `room` columns.
pub fn fit(items: &mut Vec<ItemKind>, room: u16, cols: impl Fn(&[ItemKind]) -> u16) {
    let is_action = |item: &ItemKind| matches!(item, ItemKind::Key(KeySpec { action: CustomAction::Run(_), .. }));
    while cols(items) > room {
        let Some(at) = items.iter().rposition(is_action) else { break };
        items.remove(at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::renderer::{LayoutCtx, row_cols};

    const KITTY: &str = "[Desktop Entry]\nCategories=System;TerminalEmulator;\nActions=a;b;c;\n\
        [Desktop Action a]\nName=New window\nName[es]=Ventana\nExec=kitty %U --x=100%%\n\
        [Desktop Action b]\nName=B\nExec=b\n[Desktop Action c]\nName=C\nExec=c\n";

    #[test]
    fn category_picks_keys_and_two_actions() {
        let items = profile("kitty.desktop", Some(KITTY), "es").unwrap();
        assert_eq!(items.len(), 4 + 2 + 2);
        assert!(matches!(&items[0], ItemKind::Key(spec) if spec.icon == Some("plus")));
        assert!(matches!(&items[4], ItemKind::Key(spec)
            if spec.label == Some("Ventana") && spec.action == CustomAction::Run("kitty  --x=100%".into())));
        assert_eq!(items[6..], [ItemKind::Playback, ItemKind::Controls]);
        assert_eq!(profile("x.desktop", Some("[Desktop Entry]\nCategories=Utility;\n"), "es"), None);
        assert!(send_keys().count() > 0);
    }

    #[test]
    fn colliding_action_labels_keep_what_differs() {
        let body = "[Desktop Entry]\nActions=a;b;\n[Desktop Action a]\nName=Nueva ventana\nExec=x\n\
                    [Desktop Action b]\nName=Nueva ventana de incognito\nExec=x -i\n";
        let labels: Vec<_> = actions(body, "es")
            .into_iter()
            .filter_map(|item| match item {
                ItemKind::Key(spec) => spec.label,
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["Nueva ventan", "incognito"]);
    }

    #[test]
    fn narrow_rows_lose_actions_first() {
        let mut items = profile("kitty.desktop", Some(KITTY), "en").unwrap();
        let ctx = LayoutCtx::default();
        fit(&mut items, 12, |items| row_cols(items, &[], &ctx));
        assert_eq!(items.len(), 4 + 1 + 2);
        fit(&mut items, 1, |items| row_cols(items, &[], &ctx));
        assert_eq!(items.len(), 4 + 2);
    }

    #[test]
    fn kinds_from_entry_and_class() {
        let entry = |categories: &str, mime: &str| format!("[Desktop Entry]\nCategories={categories}\nMimeType={mime}\n");
        let of = |categories: &str, mime: &str| classify("x.desktop", Some(&entry(categories, mime)));
        for (categories, mime, kind) in [
            ("Network;WebBrowser;", "application/pdf;", Some(Kind::Browser)),
            ("Network;InstantMessaging;", "", Some(Kind::Chat)),
            ("Network;Email;", "", Some(Kind::Mail)),
            ("Development;IDE;TextEditor;", "", Some(Kind::Ide)),
            ("Utility;TextEditor;", "", Some(Kind::Editor)),
            ("Office;Viewer;Graphics;VectorGraphics;", "", Some(Kind::Pdf)),
            ("Graphics;RasterGraphics;Viewer;", "image/png;", Some(Kind::ImageViewer)),
            ("Office;Spreadsheet;", "", Some(Kind::Office)),
            ("Office;Calendar;", "text/calendar;", None),
            ("Graphics;2DGraphics;", "", Some(Kind::Graphics)),
            ("Graphics;Scanning;", "", None),
            ("AudioVideo;Video;Player;", "", Some(Kind::Video)),
            ("AudioVideo;Video;Recorder;", "", None),
            ("Audio;AudioVideo;Player;", "", Some(Kind::Music)),
            ("Audio;Mixer;Settings;", "", Some(Kind::Settings)),
            ("Game;", "", Some(Kind::Game)),
            ("System;Filesystem;", "inode/directory;", None),
            ("Utility;", "text/markdown;text/plain;", Some(Kind::Editor)),
            ("", "x-scheme-handler/http;", Some(Kind::Browser)),
        ] {
            assert_eq!(of(categories, mime), kind, "{categories} {mime}");
        }
        for (id, kind) in [
            ("steam_app_582010.desktop", Some(Kind::Game)),
            ("GTA5.exe.desktop", Some(Kind::Game)),
            ("chrome-web.whatsapp.com__-Default.desktop", Some(Kind::Chat)),
            ("chrome-habitos.example.com__-Default.desktop", Some(Kind::WebApp)),
            ("chromium-browser.desktop", None),
            ("sunna.desktop", None),
        ] {
            assert_eq!(classify(id, None), kind, "{id}");
        }
        let pwa = "[Desktop Entry]\nName=Discord\n";
        assert_eq!(classify("chrome-abcdef-Default.desktop", Some(pwa)), Some(Kind::Chat));
        assert_eq!(classify("heroic.desktop", Some(&entry("Game;", ""))), None);
    }

    #[test]
    fn every_kind_has_a_row() {
        for kind in Kind::ALL {
            assert!(!kind.shortcuts().is_empty() || kind.extra().is_some(), "{kind:?}");
            for (icon, send) in kind.shortcuts() {
                assert!(crate::lucide::exists(icon), "{icon}");
                assert!(!combination(send).is_empty());
            }
        }
    }

    #[test]
    fn fallback_prefers_actions() {
        assert_eq!(fallback_row(Some(KITTY), "en").len(), 2 + 2);
        assert_eq!(
            fallback_row(None, "en"),
            [ItemKind::Clock, ItemKind::Weather, ItemKind::Battery, ItemKind::Playback, ItemKind::Controls]
        );
    }

    #[test]
    fn types_list_apps_under_their_kind_with_layout_items() {
        let apps = [("kitty.desktop".to_owned(), KITTY.to_owned()), ("x.desktop".to_owned(), "[Desktop Entry]\n".to_owned())];
        let types = types(&apps, "es");
        assert_eq!(types.as_array().unwrap().len(), Kind::ALL.len());
        let terminal = types.as_array().unwrap().iter().find(|kind| kind["kind"] == "Terminal").unwrap();
        assert_eq!(terminal["items"][0], json!({ "type": "key", "icon": "plus", "send": "ctrl+shift+t" }));
        assert_eq!(terminal["apps"][0]["id"], "kitty.desktop");
        assert_eq!(terminal["apps"][0]["actions"][0]["label"], "Ventana");
        assert_eq!(types.to_string().matches("x.desktop").count(), 0);
    }

    #[test]
    fn manual_profile_wins() {
        let config = layout::defaults();
        assert!(config.profile_for("org.gnome.Nautilus.desktop").is_some());
        assert!(config.profile_for("kitty.desktop").is_none());
    }
}
