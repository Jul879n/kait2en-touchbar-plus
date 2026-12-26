// SPDX-License-Identifier: GPL-3.0-or-later

use std::{fs, ops::RangeInclusive};

use ab_glyph::{Font, FontVec, GlyphId, OutlineCurve, VariableFont};
use anyhow::{Context, Result, anyhow};
use input_linux::Key;
use tiny_skia::{
    Color, FillRule, GradientStop, LineCap, LineJoin, LinearGradient, Paint, Path, PathBuilder, Pixmap,
    Point, Rect, SpreadMode, Stroke, Transform,
};

use crate::{
    anim::LEVELS,
    layout::{DialogTone, GRID_COLS, ItemKind, Slot, Toggle, TransientAction, TransientGlyph},
    lucide,
    policy::Mode,
    theme::{Palette, Style},
    widgets::{self, NowPlayingView, PanelView, WidgetData},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Action {
    Key(Key),
    /// Index into the personal keys from keys.toml.
    Custom(usize),
    /// Index into the resolved items of the media row (app zone, then strip).
    Item(usize),
    /// Shuffle and repeat of the active player.
    Player(PlayerCmd),
    /// Focus a Hyprland workspace (1 to 10).
    Workspace(u8),
    /// A key of the island.
    Island(crate::island::Press),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PlayerCmd {
    Shuffle,
    Repeat,
}

#[derive(Clone, Copy)]
enum Glyph {
    Text(&'static str),
    /// Dialog text: title, neutral, accent or destructive key.
    Tone(&'static str, DialogTone),
    Icon(Icon),
    Lucide(&'static str),
    /// Hardware key (F row, special layer, esc) with its own hue; drawn as
    /// plain text unless a color key style is set.
    Hw { label: &'static str, icon: Option<&'static str>, hue: u32 },
    /// PNG of an application, drawn in color.
    App(&'static str),
    Widget(WidgetKind),
    /// Takes room but draws nothing.
    Blank,
}

impl Glyph {
    /// Icon name that picks the hue of the key in the `vivid` theme.
    fn hue_name(self) -> Option<&'static str> {
        Some(match self {
            Self::Lucide(name) => name,
            Self::Icon(Icon::Brightness(_)) => "sun",
            Self::Icon(Icon::Keyboard(_)) => "keyboard",
            Self::Icon(Icon::Previous | Icon::PlayPause | Icon::Next) => "play",
            Self::Icon(Icon::Microphone | Icon::Mute | Icon::Volume(_)) => "volume-2",
            _ => return None,
        })
    }
}

/// Items drawn as plain text and icons without a key outline, like the
/// control strip of a MacBook.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WidgetKind {
    Clock,
    Weather,
    Battery,
    Cpu,
    Memory,
    Temperature,
    Fan,
    Network,
    NextEvent,
    Pomodoro,
    NowPlaying,
    Hilda,
}

/// What the layout needs to know about the world to pick its keys.
#[derive(Clone, Copy, Debug, Default)]
pub struct LayoutCtx {
    pub player_active: bool,
    /// On state of each `Toggle`, indexed by `Toggle::index`.
    pub toggles: [bool; 5],
    /// The windows key shows `--` because the shell extension is missing.
    pub windows_missing: bool,
    /// Shuffle on and repeat mode (0 off, 1 playlist, 2 track) of the player.
    pub shuffle: bool,
    pub repeat: u8,
    /// Existing Hyprland workspaces: bit 0 is workspace 1. Zero outside Hyprland.
    pub workspaces: u16,
    pub active_workspace: u8,
    /// First workspace of the block after a drag; `None` follows the active one.
    pub workspace_scroll: Option<u8>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LevelKind {
    Volume,
    Brightness,
}

#[derive(Clone, Copy)]
enum Icon {
    Brightness(bool),
    Microphone,
    Keyboard(bool),
    Previous,
    PlayPause,
    Next,
    Mute,
    Volume(bool),
}

const KEY_GAP: u16 = 10;
const KEY_GAP_F: f32 = KEY_GAP as f32;
/// Swipe level feedback: icon slot, gap and meter.
const LEVEL_ICON_SLOT: f32 = 60.0;
const LEVEL_SPACING: f32 = 22.0;
const LEVEL_METER: f32 = 320.0;
pub const GROUP_GAP: u16 = 56;
const ART: usize = 52;
const PANEL_GAP: f32 = 24.0;

/// Left and right edge of slider `index` of `count` in the panel `zone`.
pub fn panel_slice(zone: (u16, u16), count: usize, index: usize) -> (f32, f32) {
    let (left, right) = (f32::from(zone.0), f32::from(zone.1));
    let count = count.max(1) as f32;
    let width = (right - left - PANEL_GAP * (count - 1.0)) / count;
    let start = left + index as f32 * (width + PANEL_GAP);
    (start, start + width)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PanelPart {
    Icon,
    Minus,
    Value,
    Plus,
}

/// Zonas de un control: ícono, botón −, centro del valor, botón +.
pub struct PanelGeom {
    pub icon: (f32, f32),
    pub minus: (f32, f32),
    pub value_cx: f32,
    pub plus: (f32, f32),
}

pub fn panel_geom(left: f32, right: f32) -> PanelGeom {
    let icon = (left, left + 44.0);
    let (inner_l, inner_r) = (left + 48.0, right - 4.0);
    let mid = (inner_l + inner_r) / 2.0;
    let half_value = 34.0_f32.min((inner_r - inner_l) / 6.0);
    PanelGeom {
        icon,
        minus: (inner_l, mid - half_value),
        value_cx: mid,
        plus: (mid + half_value, inner_r),
    }
}

/// Qué control y qué parte cae bajo `x`.
pub fn panel_hit(zone: (u16, u16), count: usize, x: f64) -> Option<(usize, PanelPart)> {
    (0..count).find_map(|index| {
        let (left, right) = panel_slice(zone, count, index);
        let reach = PANEL_GAP / 2.0;
        if x < f64::from(left - reach) || x >= f64::from(right + reach) {
            return None;
        }
        let geom = panel_geom(left, right);
        let part = if x < f64::from(left) {
            PanelPart::Minus
        } else if x >= f64::from(right) {
            PanelPart::Plus
        } else if x < f64::from(geom.icon.1) {
            PanelPart::Icon
        } else if x < f64::from(geom.minus.1) {
            PanelPart::Minus
        } else if x >= f64::from(geom.plus.0) {
            PanelPart::Plus
        } else {
            PanelPart::Value
        };
        Some((index, part))
    })
}
const NP_FONT_SIZE: f32 = 20.0;
const NP_LINE_Y: f32 = 20.0;
const NP_BAR_Y: f32 = 42.0;
const NP_BAR_HEIGHT: f32 = 4.0;

/// Left and right edge of the progress bar of the now playing widget.
pub fn now_playing_bar(button: &Button, has_art: bool, inset: f32) -> (f32, f32) {
    let left = f32::from(button.left) + inset + if has_art { ART as f32 + 10.0 } else { 0.0 };
    (left, f32::from(button.right) - inset)
}

struct Cell {
    /// Columns of the 24-column grid.
    cols: u16,
    glyph: Glyph,
    action: Action,
    on: bool,
}

impl Cell {
    fn key(glyph: Glyph, action: Action) -> Self {
        Self {
            cols: 2,
            glyph,
            action,
            on: false,
        }
    }

    fn button(self, left: u16, right: u16) -> Button {
        Button {
            left,
            right,
            glyph: self.glyph,
            action: self.action,
            on: self.on,
        }
    }
}

/// Columns a widget spans: wide enough for its text.
fn widget_cols(kind: WidgetKind) -> u16 {
    match kind {
        WidgetKind::Clock
        | WidgetKind::Battery
        | WidgetKind::Pomodoro
        | WidgetKind::Weather
        | WidgetKind::Cpu
        | WidgetKind::Memory
        | WidgetKind::Temperature
        | WidgetKind::Fan => 2,
        WidgetKind::Network | WidgetKind::NextEvent => 4,
        WidgetKind::NowPlaying => 8,
        WidgetKind::Hilda => 4,
    }
}

/// Player buttons beside the now playing widget by the span the item gets:
/// 10 columns add play/pause, 14 previous and next, 18 shuffle and repeat.
fn now_playing_cells(span: Option<u16>, at: Action, ctx: &LayoutCtx) -> Vec<Cell> {
    let width = widget_cols(WidgetKind::NowPlaying);
    let span = span.unwrap_or(width).clamp(2, GRID_COLS);
    let key = |icon, key| Cell::key(Glyph::Icon(icon), Action::Key(key));
    let mut buttons = Vec::new();
    if span >= 14 {
        buttons.push(key(Icon::Previous, Key::PreviousSong));
    }
    if span >= 10 {
        buttons.push(key(Icon::PlayPause, Key::PlayPause));
    }
    if span >= 14 {
        buttons.push(key(Icon::Next, Key::NextSong));
    }
    if span >= 18 {
        let mut shuffle = Cell::key(Glyph::Lucide("shuffle"), Action::Player(PlayerCmd::Shuffle));
        shuffle.on = ctx.shuffle;
        let icon = if ctx.repeat == 2 { "repeat-1" } else { "repeat" };
        let mut repeat = Cell::key(Glyph::Lucide(icon), Action::Player(PlayerCmd::Repeat));
        repeat.on = ctx.repeat != 0;
        buttons.push(shuffle);
        buttons.push(repeat);
    }
    let taken: u16 = buttons.iter().map(|cell| cell.cols).sum();
    let main = Cell {
        cols: span.saturating_sub(taken).max(2),
        glyph: Glyph::Widget(WidgetKind::NowPlaying),
        action: at,
        on: false,
    };
    std::iter::once(main).chain(buttons).collect()
}

/// Columns an item takes by itself, 0 when it shows nothing yet.
pub(crate) fn natural_cols(kind: &ItemKind) -> u16 {
    item_cells(std::slice::from_ref(kind), &[Slot::default()], 0, &LayoutCtx::default())
        .first()
        .map_or(0, |(_, cells)| cells.iter().map(|cell| cell.cols).sum())
}

/// Columns a row takes with its slot spans applied.
pub(crate) fn row_cols(items: &[ItemKind], slots: &[Slot], ctx: &LayoutCtx) -> u16 {
    let mut groups = item_cells(items, slots, 0, ctx);
    item_cols(&mut groups, slots);
    groups.iter().flat_map(|(_, cells)| cells).map(|cell| cell.cols).sum()
}

/// The cells of every visible item, with the item's index. `base` offsets
/// `Action::Item`.
fn item_cells(items: &[ItemKind], slots: &[Slot], base: usize, ctx: &LayoutCtx) -> Vec<(usize, Vec<Cell>)> {
    let mut groups: Vec<(usize, Vec<Cell>)> = Vec::new();
    for (index, item) in items.iter().enumerate() {
        let at = Action::Item(base + index);
        let icon_pair = |a: (Icon, Key), b: (Icon, Key), rest: &[(Icon, Key)]| -> Vec<Cell> {
            [a, b]
                .into_iter()
                .chain(rest.iter().copied())
                .map(|(icon, key)| Cell::key(Glyph::Icon(icon), Action::Key(key)))
                .collect()
        };
        let widget = |kind: WidgetKind| {
            vec![Cell {
                cols: widget_cols(kind),
                glyph: Glyph::Widget(kind),
                action: at,
                on: false,
            }]
        };
        let cells: Vec<Cell> = match item {
            ItemKind::Brightness => icon_pair(
                    (Icon::Brightness(false), Key::BrightnessDown),
                    (Icon::Brightness(true), Key::BrightnessUp),
                    &[],
                ),
            ItemKind::KeyboardLight => icon_pair(
                    (Icon::Keyboard(false), Key::IllumDown),
                    (Icon::Keyboard(true), Key::IllumUp),
                    &[],
                ),
            ItemKind::Playback => {
                // Nothing to control while no player is running.
                if !ctx.player_active {
                    continue;
                }
                icon_pair(
                    (Icon::Previous, Key::PreviousSong),
                    (Icon::PlayPause, Key::PlayPause),
                    &[(Icon::Next, Key::NextSong)],
                )
            }
            ItemKind::Volume => icon_pair(
                    (Icon::Microphone, Key::MicMute),
                    (Icon::Mute, Key::Mute),
                    &[
                        (Icon::Volume(false), Key::VolumeDown),
                        (Icon::Volume(true), Key::VolumeUp),
                    ],
                ),
            ItemKind::Key(spec) => vec![Cell::key(
                    spec.app_icon
                        .map(Glyph::App)
                        .or(spec.icon.map(Glyph::Lucide))
                        .or(spec.label.map(Glyph::Text))
                        .unwrap_or(Glyph::Blank),
                    at,
                )],
            ItemKind::Screenshot => vec![Cell::key(Glyph::Lucide("camera"), Action::Key(Key::Sysrq))],
            ItemKind::Toggle(toggle) => {
                let on = ctx.toggles[toggle.index()];
                let icon = match (toggle, on) {
                    (Toggle::Dnd, _) => "bell-off",
                    (Toggle::NightLight, _) => "sun-moon",
                    (Toggle::Caffeine, _) => "coffee",
                    (Toggle::Wifi, true) => "wifi",
                    (Toggle::Wifi, false) => "wifi-off",
                    (Toggle::Bluetooth, true) => "bluetooth",
                    (Toggle::Bluetooth, false) => "bluetooth-off",
                };
                let mut cell = Cell::key(Glyph::Lucide(icon), at);
                // Radios show their state in the icon, the rest by lighting up.
                cell.on = on && !matches!(toggle, Toggle::Wifi | Toggle::Bluetooth);
                vec![cell]
            }
            ItemKind::Emoji => vec![Cell::key(Glyph::Lucide("smile"), at)],
            ItemKind::CloseWindow => vec![Cell::key(Glyph::Lucide("x"), at)],
            ItemKind::Controls => vec![Cell::key(Glyph::Lucide("sliders-horizontal"), at)],
            ItemKind::Apps => vec![Cell::key(Glyph::Lucide("layout-grid"), at)],
            ItemKind::Windows => vec![Cell::key(
                    if ctx.windows_missing {
                        Glyph::Text("--")
                    } else {
                        Glyph::Lucide("app-window")
                    },
                    at,
                )],
            ItemKind::Transient(key) => {
                let mut cell = Cell::key(
                    match key.glyph {
                        TransientGlyph::Icon(name) => Glyph::Lucide(name),
                        TransientGlyph::Text(text) => Glyph::Text(text),
                        TransientGlyph::Tone(text, tone) => Glyph::Tone(text, tone),
                        TransientGlyph::App(path, _) => Glyph::App(path),
                    },
                    at,
                );
                // Switcher: apps take one column, their windows four.
                match (&key.glyph, &key.action) {
                    (TransientGlyph::App(_, selected), _) => {
                        cell.cols = 1;
                        cell.on = *selected;
                    }
                    (TransientGlyph::Tone(_, DialogTone::Accent), TransientAction::SwitchApp(_)) => {
                        cell.cols = 1;
                        cell.on = true;
                    }
                    (TransientGlyph::Tone(..), TransientAction::SwitchApp(_)) => cell.cols = 1,
                    _ => {}
                }
                vec![cell]
            }
            ItemKind::Workspaces => {
                if ctx.workspaces == 0 {
                    continue;
                }
                let ids = workspace_ids(ctx.workspaces);
                ids.iter()
                    .skip(window_of(ctx, &ids))
                    .take(WORKSPACE_CELLS)
                    .map(|&id| Cell {
                        cols: 1,
                        glyph: Glyph::Text(WORKSPACE_LABELS[usize::from(id - 1)]),
                        action: Action::Workspace(id),
                        on: id == ctx.active_workspace,
                    })
                    .collect()
            }
            ItemKind::Spacer => vec![Cell {
                    cols: 2,
                    glyph: Glyph::Blank,
                    action: at,
                    on: false,
                }],
            ItemKind::NowPlaying => {
                if !ctx.player_active {
                    continue;
                }
                let span = slots.get(index).and_then(|slot| slot.span);
                now_playing_cells(span, at, ctx)
            }
            ItemKind::Clock => widget(WidgetKind::Clock),
            ItemKind::Weather => widget(WidgetKind::Weather),
            ItemKind::Battery => widget(WidgetKind::Battery),
            ItemKind::Cpu => widget(WidgetKind::Cpu),
            ItemKind::Memory => widget(WidgetKind::Memory),
            ItemKind::Temperature => widget(WidgetKind::Temperature),
            ItemKind::Fan => widget(WidgetKind::Fan),
            ItemKind::Network => widget(WidgetKind::Network),
            ItemKind::NextEvent => widget(WidgetKind::NextEvent),
            ItemKind::Pomodoro => widget(WidgetKind::Pomodoro),
            ItemKind::Hilda => widget(WidgetKind::Hilda),
        };
        groups.push((index, cells));
    }
    groups
}

/// Workspace cells the block shows at once; the others are a drag away.
const WORKSPACE_CELLS: usize = 4;
const WORKSPACE_LABELS: [&str; 10] = ["1", "2", "3", "4", "5", "6", "7", "8", "9", "10"];

/// Workspaces of `mask`, in order.
fn workspace_ids(mask: u16) -> Vec<u8> {
    (1..=10).filter(|id| mask & (1 << (id - 1)) != 0).collect()
}

/// The first workspace shown, as a position among the existing ones: where the
/// finger left it, else one before the active one.
fn workspace_window(count: usize, active: usize, scrolled: Option<usize>) -> usize {
    scrolled.unwrap_or_else(|| active.saturating_sub(1)).min(count.saturating_sub(WORKSPACE_CELLS))
}

fn window_of(ctx: &LayoutCtx, ids: &[u8]) -> usize {
    let active = ids.iter().position(|&id| id == ctx.active_workspace).unwrap_or(0);
    workspace_window(ids.len(), active, ctx.workspace_scroll.map(usize::from))
}

/// The workspace cells of a row, as one strip seen through a fixed block.
pub struct Block {
    pub ids: Vec<u8>,
    pub active: u8,
    /// Position among `ids` of the first cell of the row.
    pub first: usize,
    left: u16,
    right: u16,
    cell: f32,
    /// Distance from one cell to the next, in pixels.
    pub pitch: f32,
}

impl Block {
    /// How far the block can scroll, in cells; 0 when all of them show.
    pub fn max_scroll(&self) -> usize {
        self.ids.len().saturating_sub(WORKSPACE_CELLS)
    }

    /// Pixels of the cells `from` to `to` with `scroll` cells gone by on the
    /// left, cut to the block. `None` when too little shows.
    fn span(&self, from: f32, to: f32, scroll: f32) -> Option<(u16, u16)> {
        let at = |cell: f32| f32::from(self.left) + (cell - scroll) * self.pitch;
        let left = at(from).max(f32::from(self.left)).round();
        let right = (at(to) + self.cell).min(f32::from(self.right)).round();
        (right - left >= 8.0).then_some((left as u16, right as u16))
    }
}

/// Whether two rows have the same keys in the same places, lit or not.
pub(crate) fn same_keys(a: &[Button], b: &[Button]) -> bool {
    a.len() == b.len()
        && a.iter().zip(b).all(|(a, b)| (a.left, a.right, a.action) == (b.left, b.right, b.action))
}

/// Columns each item takes, by item index: the slot's span
/// shared among the item's cells, else the natural width.
fn item_cols(groups: &mut [(usize, Vec<Cell>)], slots: &[Slot]) {
    for (item, cells) in groups {
        let natural: u16 = cells.iter().map(|cell| cell.cols).sum();
        let Some(span) = slots.get(*item).and_then(|slot| slot.span) else {
            continue;
        };
        // The now playing widget always keeps room for its cover and a line.
        let floor = if matches!(cells.first().map(|cell| &cell.glyph), Some(Glyph::Widget(WidgetKind::NowPlaying | WidgetKind::Hilda))) {
            2
        } else {
            cells.len() as u16
        };
        let span = span.clamp(floor, GRID_COLS);
        if span != natural {
            let count = cells.len() as u16;
            for (at, cell) in cells.iter_mut().enumerate() {
                cell.cols = span / count + u16::from((at as u16) < span % count);
            }
        }
    }
}

/// Starting column of every item, in order and never overlapping: a slot's
/// column wins unless it would overlap the previous item.
fn item_starts(groups: &[(usize, Vec<Cell>)], slots: &[Slot], first: u16) -> Vec<u16> {
    let mut cursor = first;
    groups
        .iter()
        .map(|(item, cells)| {
            let at = slots
                .get(*item)
                .and_then(|slot| slot.col)
                .map_or(cursor, |col| col.max(cursor));
            cursor = at + cells.iter().map(|cell| cell.cols).sum::<u16>();
            at
        })
        .collect()
}

/// Previous and next key spans (left, right) of the track overlay.
#[derive(Clone, Copy, Debug, Default)]
pub struct TrackLayout {
    pub prev: (u16, u16),
    pub next: (u16, u16),
}

#[derive(Clone, Copy)]
pub struct Button {
    pub left: u16,
    pub right: u16,
    glyph: Glyph,
    pub action: Action,
    /// Drawn pressed, for switches that are on.
    pub on: bool,
}

pub struct Layout {
    pub buttons: Vec<Button>,
    /// Left and right edge of the area the app zone fills.
    pub zone: (u16, u16),
    pub workspaces: Option<Block>,
    /// Keys got narrower than their columns to make everything fit.
    squeezed: bool,
}

impl Layout {
    /// Width in pixels of Hilda's item, if the layout has one: it picks its frames by that size.
    pub fn hilda_width(&self) -> Option<u16> {
        self.widget_button(WidgetKind::Hilda).map(|button| button.right.saturating_sub(button.left))
    }

    /// The key a widget is drawn on, if the layout has it.
    pub fn widget_button(&self, kind: WidgetKind) -> Option<Button> {
        self.buttons.iter().copied().find(|button| matches!(button.glyph, Glyph::Widget(found) if found == kind))
    }

    pub fn new(mode: Mode, width: u16, physical_escape: bool) -> Self {
        Self::with_custom(mode, width, physical_escape, &[])
    }

    /// Like `new`, but the special row also shows `custom` labels in its
    /// free space next to esc, as many as fit.
    pub fn with_custom(
        mode: Mode,
        width: u16,
        physical_escape: bool,
        custom: &[&'static str],
    ) -> Self {
        // Keys inside a group sit KEY_GAP apart. Groups are separated by the
        // wider GROUP_GAP, like the clusters of a hardware function row.
        let mut groups: Vec<Vec<(Glyph, Key)>> = Vec::new();
        match mode {
            Mode::Function => {
                const LABELS: [&str; 12] = [
                    "F1", "F2", "F3", "F4", "F5", "F6", "F7", "F8", "F9", "F10", "F11", "F12",
                ];
                let keys = [
                    Key::F1,
                    Key::F2,
                    Key::F3,
                    Key::F4,
                    Key::F5,
                    Key::F6,
                    Key::F7,
                    Key::F8,
                    Key::F9,
                    Key::F10,
                    Key::F11,
                    Key::F12,
                ];
                groups.push(
                    LABELS
                        .into_iter()
                        .zip(keys)
                        .enumerate()
                        .map(|(i, (label, key))| (Glyph::Hw { label, icon: None, hue: F_HUES[i] }, key))
                        .collect(),
                );
            }
            Mode::Media => groups.extend([
                vec![
                    (Glyph::Icon(Icon::Brightness(false)), Key::BrightnessDown),
                    (Glyph::Icon(Icon::Brightness(true)), Key::BrightnessUp),
                ],
                vec![
                    (Glyph::Icon(Icon::Keyboard(false)), Key::IllumDown),
                    (Glyph::Icon(Icon::Keyboard(true)), Key::IllumUp),
                ],
                vec![
                    (Glyph::Icon(Icon::Previous), Key::PreviousSong),
                    (Glyph::Icon(Icon::PlayPause), Key::PlayPause),
                    (Glyph::Icon(Icon::Next), Key::NextSong),
                ],
                vec![
                    (Glyph::Icon(Icon::Microphone), Key::MicMute),
                    (Glyph::Icon(Icon::Mute), Key::Mute),
                    (Glyph::Icon(Icon::Volume(false)), Key::VolumeDown),
                    (Glyph::Icon(Icon::Volume(true)), Key::VolumeUp),
                ],
            ]),
            Mode::Special => groups.extend([
                vec![(hw("print", Some("printer"), 0xb88cff), Key::Sysrq)],
                vec![
                    (hw("insert", Some("text-cursor-input"), 0x4cd964), Key::Insert),
                    (hw("delete", Some("delete"), 0xff6b81), Key::Delete),
                ],
                vec![
                    (hw("home", Some("arrow-left-to-line"), 0x4da3ff), Key::Home),
                    (hw("end", Some("arrow-right-to-line"), 0x4da3ff), Key::End),
                    (hw("page up", Some("chevrons-up"), 0xff9f45), Key::PageUp),
                    (hw("page down", Some("chevrons-down"), 0xff9f45), Key::PageDown),
                ],
            ]),
        }

        // esc keeps the same slot in every mode, so switching layers only
        // swaps the keys to its right and never moves or resizes it.
        let mut buttons = Vec::new();
        let mut start = KEY_GAP;
        if !physical_escape {
            let right = start + width / 14;
            buttons.push(Button {
                left: start,
                right,
                glyph: hw("esc", None, 0xffc83d),
                action: Action::Key(Key::Esc),
                on: false,
            });
            start = right + GROUP_GAP;
        }

        if mode == Mode::Special {
            // Fewer keys than fit: keep the media key width and align them
            // to the right edge, leaving the space next to esc free.
            let media = Self::new(Mode::Media, width, physical_escape);
            let cell = media
                .buttons
                .last()
                .map_or(width / 14, |button| button.right - button.left);
            let mut right = width.saturating_sub(KEY_GAP);
            let mut placed = Vec::new();
            for group in groups.into_iter().rev() {
                for (glyph, key) in group.into_iter().rev() {
                    let left = right.saturating_sub(cell);
                    placed.push(Button {
                        left,
                        right,
                        glyph,
                        action: Action::Key(key),
                        on: false,
                    });
                    right = left.saturating_sub(KEY_GAP);
                }
                right = right.saturating_sub(GROUP_GAP - KEY_GAP);
            }
            // Personal keys form one more group in the space that is left.
            let space = right.saturating_sub(start);
            let fit = usize::from((space + KEY_GAP) / (cell + KEY_GAP));
            for (index, label) in custom.iter().enumerate().take(fit).rev() {
                let left = right.saturating_sub(cell);
                placed.push(Button {
                    left,
                    right,
                    glyph: if label.ends_with(".svg") { Glyph::Lucide(label) } else { Glyph::Text(label) },
                    action: Action::Custom(index),
                    on: false,
                });
                right = left.saturating_sub(KEY_GAP);
            }
            buttons.extend(placed.into_iter().rev());
            return Self {
                buttons,
                zone: (0, width),
                workspaces: None,
                squeezed: false,
            };
        }

        // The remaining span is filled edge to edge. Rounding leftovers widen
        // the first keys by one pixel instead of shifting the row.
        let count = groups.iter().map(Vec::len).sum::<usize>().max(1) as u16;
        let group_count = groups.len().max(1) as u16;
        let spacing = KEY_GAP * (count - group_count) + GROUP_GAP * (group_count - 1);
        let usable = width.saturating_sub(start + KEY_GAP + spacing);
        let cell = usable / count;
        let mut extra = usable - cell * count;
        let mut left = start;
        for group in groups {
            for (glyph, key) in group {
                let mut right = left + cell;
                if extra > 0 {
                    right += 1;
                    extra -= 1;
                }
                buttons.push(Button {
                    left,
                    right,
                    glyph,
                    action: Action::Key(key),
                    on: false,
                });
                left = right + KEY_GAP;
            }
            left += GROUP_GAP - KEY_GAP;
        }
        Self {
            buttons,
            zone: (0, width),
            workspaces: None,
            squeezed: false,
        }
    }

    /// The media row built from configured items: the app zone fills the
    /// space left of the control strip, which stays right-aligned.
    #[cfg(test)]
    pub fn from_items(
        app: &[ItemKind],
        strip: &[ItemKind],
        width: u16,
        physical_escape: bool,
        ctx: &LayoutCtx,
    ) -> Self {
        Self::from_placed(app, &[], strip, &[], None, width, physical_escape, ctx)
    }

    /// Like `from_items`, with each item's grid slot (column and width).
    #[allow(clippy::too_many_arguments)]
    pub fn from_placed(
        app: &[ItemKind],
        app_slots: &[Slot],
        strip: &[ItemKind],
        strip_slots: &[Slot],
        strip_col: Option<u16>,
        width: u16,
        physical_escape: bool,
        ctx: &LayoutCtx,
    ) -> Self {
        let mut buttons = Vec::new();
        let mut start = KEY_GAP;
        if !physical_escape {
            let right = start + width / 14;
            buttons.push(Button {
                left: start,
                right,
                glyph: hw("esc", None, 0xffc83d),
                action: Action::Key(Key::Esc),
                on: false,
            });
            start = right + GROUP_GAP;
        }
        let edge = width.saturating_sub(KEY_GAP);

        // 24-column grid: items sit where their slot says, or after the
        // previous one; the control strip defaults to flush right.
        let mut zone_groups = item_cells(app, app_slots, 0, ctx);
        item_cols(&mut zone_groups, app_slots);
        let mut strip_groups = item_cells(strip, strip_slots, app.len(), ctx);
        item_cols(&mut strip_groups, strip_slots);
        // Workspaces always open the row, wherever they were configured.
        let is_workspaces =
            |(_, cells): &(usize, Vec<Cell>)| matches!(cells.first().map(|cell| cell.action), Some(Action::Workspace(_)));
        let strip_had_workspaces = strip_groups.iter().any(is_workspaces);
        let mut lead_groups: Vec<_> = strip_groups.extract_if(.., |group| is_workspaces(group)).collect();
        lead_groups.extend(zone_groups.extract_if(.., |group| is_workspaces(group)));
        let lead: u16 = lead_groups.iter().flat_map(|(_, cells)| cells).map(|cell| cell.cols).sum();
        let zone_starts = item_starts(&zone_groups, app_slots, lead);
        let zone_end = zone_groups
            .iter()
            .zip(&zone_starts)
            .map(|((_, cells), at)| at + cells.iter().map(|cell| cell.cols).sum::<u16>())
            .max()
            .unwrap_or(lead);
        let strip_cols: u16 = strip_groups.iter().flat_map(|(_, cells)| cells).map(|cell| cell.cols).sum();
        let mut strip_first = strip_col.unwrap_or_else(|| GRID_COLS.saturating_sub(strip_cols)).max(zone_end);
        let mut strip_starts = item_starts(&strip_groups, strip_slots, strip_first);
        let strip_end = strip_groups
            .iter()
            .zip(&strip_starts)
            .map(|((_, cells), at)| at + cells.iter().map(|cell| cell.cols).sum::<u16>())
            .max()
            .unwrap_or(0);
        // Too many items squeeze the columns instead of overlapping.
        let columns = GRID_COLS.max(zone_end).max(strip_end);
        // The columns the workspaces left behind stay with the app zone, so the
        // rest of their strip moves to the right edge.
        if strip_had_workspaces {
            let end = strip_groups
                .iter()
                .zip(&strip_starts)
                .map(|((_, cells), at)| at + cells.iter().map(|cell| cell.cols).sum::<u16>())
                .max()
                .unwrap_or(columns);
            let slack = columns.saturating_sub(end);
            strip_first += slack;
            strip_starts.iter_mut().for_each(|at| *at += slack);
        }
        let pitch = f32::from(edge.saturating_sub(start) + KEY_GAP) / f32::from(columns);
        let x = |column: u16| f32::from(start) + pitch * f32::from(column);
        let span = |from: u16, cols: u16| {
            (x(from).round() as u16, (x(from + cols) - f32::from(KEY_GAP)).round() as u16)
        };
        let strip_left = match strip_col {
            Some(_) => Some(span(strip_first, 1).0),
            None => strip_starts.first().map(|at| span(*at, 1).0),
        };
        let zone_limit = strip_left.map_or(edge, |left| left.saturating_sub(GROUP_GAP));
        let lead_starts = item_starts(&lead_groups, &[], 0);
        let zone_left = x(lead).round() as u16;
        for (groups, starts) in [(lead_groups, lead_starts), (zone_groups, zone_starts), (strip_groups, strip_starts)] {
            for ((_, cells), at) in groups.into_iter().zip(starts) {
                let mut column = at;
                for cell in cells {
                    let (left, right) = span(column, cell.cols);
                    column += cell.cols;
                    buttons.push(cell.button(left, right));
                }
            }
        }
        let cells: Vec<_> = buttons.iter().filter(|button| matches!(button.action, Action::Workspace(_))).collect();
        let workspaces = cells.first().zip(cells.last()).map(|(first, last)| {
            let ids = workspace_ids(ctx.workspaces);
            let cell = f32::from(first.right - first.left);
            let pitch = cells.get(1).map_or(cell + KEY_GAP_F, |next| f32::from(next.left - first.left));
            Block {
                active: ctx.active_workspace,
                first: window_of(ctx, &ids),
                ids,
                left: first.left,
                right: last.right,
                cell,
                pitch,
            }
        });
        Self {
            buttons,
            zone: (zone_left, zone_limit),
            workspaces,
            squeezed: columns > GRID_COLS,
        }
    }

    /// Index of the now playing widget, if the row has one.
    pub fn now_playing_index(&self) -> Option<usize> {
        self.buttons
            .iter()
            .position(|button| matches!(button.glyph, Glyph::Widget(WidgetKind::NowPlaying)))
    }

    pub fn hit(&self, x: f64, y: f64, height: u16) -> Option<usize> {
        if y < 5.0 || y > f64::from(height.saturating_sub(5)) {
            return None;
        }
        self.buttons
            .iter()
            .position(|button| {
                // Let the virtual Esc key respond all the way to the left edge
                let left = if button.action == Action::Key(Key::Esc) {
                    0.0
                } else {
                    f64::from(button.left)
                };
                x >= left && x < f64::from(button.right)
            })
    }
}

/// Variable sans fonts that match the San Francisco legends of the keyboard
/// closely enough. Adwaita Sans ships with GNOME on Fedora.
const FONT_PATHS: [&str; 3] = [
    "/usr/share/fonts/adwaita-sans-fonts/AdwaitaSans-Regular.ttf",
    "/usr/share/fonts/rsms-inter-vf-fonts/InterVariable.ttf",
    "/usr/share/fonts/abattis-cantarell-vf-fonts/Cantarell-VF.otf",
];
const FONT_WEIGHT: f32 = 500.0;

struct Fallback {
    path: &'static str,
    /// Face in a font collection.
    index: u32,
    ranges: &'static [RangeInclusive<char>],
}

const FALLBACKS: [Fallback; 4] = [
    // Japanese is the first face of the collection. Its Han, kana and Hangul
    // syllables cover Chinese and Korean titles as well.
    Fallback {
        path: "/usr/share/fonts/google-noto-sans-cjk-vf-fonts/NotoSansCJK-VF.ttc",
        index: 0,
        ranges: &[
            '\u{2e80}'..='\u{2fdf}',
            '\u{3000}'..='\u{30ff}',
            '\u{3100}'..='\u{318f}',
            '\u{31f0}'..='\u{4dbf}',
            '\u{4e00}'..='\u{9fff}',
            '\u{ac00}'..='\u{d7af}',
            '\u{f900}'..='\u{faff}',
            '\u{fe30}'..='\u{fe4f}',
            '\u{ff00}'..='\u{ffef}',
            '\u{20000}'..='\u{3134f}',
        ],
    },
    Fallback {
        path: "/usr/share/fonts/google-noto-vf/NotoSansArmenian[wght].ttf",
        index: 0,
        ranges: &['\u{530}'..='\u{58f}', '\u{fb13}'..='\u{fb17}'],
    },
    Fallback {
        path: "/usr/share/fonts/google-noto-vf/NotoSansGeorgian[wght].ttf",
        index: 0,
        ranges: &['\u{10a0}'..='\u{10ff}', '\u{1c90}'..='\u{1cbf}', '\u{2d00}'..='\u{2d2f}'],
    },
    Fallback {
        path: "/usr/share/fonts/google-noto-vf/NotoSansEthiopic[wght].ttf",
        index: 0,
        ranges: &['\u{1200}'..='\u{139f}', '\u{2d80}'..='\u{2ddf}', '\u{ab00}'..='\u{ab2f}'],
    },
];
/// Emphasis in the Touch ID prompt ("**Unlock** with Touch ID").
const STRONG_WEIGHT: f32 = 700.0;
const TRACK_FONT_SIZE: f32 = 24.0;
const TRACK_GAP: f32 = 40.0;
const PROMPT_FONT_SIZE: f32 = 26.0;
/// Space between the prompt and the right edge, where the sensor is.
const PROMPT_RIGHT: f32 = 96.0;
const PROMPT_ICON_SLOT: f32 = 44.0;
const PROMPT_ICON_GAP: f32 = 14.0;
const KEY_FONT_SIZE: f32 = 23.0;
/// Hue of each F key: the strip's seven icon tones, cycled.
const F_HUES: [u32; 12] = [
    0xff6b81, 0xff9f45, 0xffc83d, 0x4cd964, 0x7fd4ff, 0x4da3ff, 0xb88cff, 0xff6b81, 0xff9f45, 0xffc83d, 0x4cd964, 0x7fd4ff,
];

fn hw(label: &'static str, icon: Option<&'static str>, hue: u32) -> Glyph {
    Glyph::Hw { label, icon, hue }
}

mod prompt;
pub use prompt::{STATES as TOUCH_ID_STATES, TouchIdLook};
mod notice;
mod island;
pub use island::IslandFrame;
pub use notice::{NoticeCard, NoticeIcon, NoticeMotion, SCROLL_END_MS, SCROLL_PAUSE_MS};

/// Icons are drawn on a 24 px design grid and centered by their bounds so
/// every key gets the same optical margin.
const ICON_SCALE: f32 = 1.3;
const ICON_STROKE: f32 = 2.3;
const KEY_INSET: f32 = 1.0;
const KEY_RADIUS: f32 = 8.0;
const KEY_OUTLINE: f32 = 1.5;

/// The level a key shows, as an index into `Canvas::levels`.
fn level_index(button: &Button) -> Option<usize> {
    match button.action {
        Action::Key(Key::VolumeUp | Key::VolumeDown) => Some(0),
        Action::Key(Key::BrightnessUp | Key::BrightnessDown) => Some(1),
        Action::Key(Key::IllumUp | Key::IllumDown) => Some(2),
        _ if matches!(button.glyph, Glyph::Widget(WidgetKind::Battery)) => Some(3),
        _ => None,
    }
}

pub struct Canvas {
    pub width: u16,
    pub height: u16,
    pub pixels: Vec<u32>,
    pixmap: Pixmap,
    fonts: Fonts,
    /// `None` is the classic outline look.
    theme: Option<Palette>,
    /// The configured key color at full intensity.
    base: Rgb,
    /// `base` dimmed to the current key level.
    color: Rgb,
    /// Draw icons with their own colors.
    pub full_color: bool,
    /// Style of the F, special and esc keys: A outline, B tinted, C solid, D neon.
    pub key_style: char,
    app_icons: std::collections::HashMap<&'static str, Option<std::rc::Rc<[u8]>>>,
    notice_fits: std::collections::HashMap<(String, String), notice::NoticeFit>,
    /// A key held for a long press: its index and how full its bar is (0..1).
    pub hold_progress: Option<(usize, f32)>,
    /// Fill (0..1) of the volume, brightness, keyboard light and battery keys.
    pub levels: [Option<f32>; LEVELS],
    /// The travelling workspace highlight instead of the lit cell, as the
    /// cells it spans (left edge, right edge) in the block's strip.
    pub drop: Option<(f32, f32)>,
    /// Cells of the workspace strip left of the block while it scrolls.
    pub scroll: Option<f32>,
    /// Where the level fill of the key being drawn ends, in pixels.
    cut: Option<f32>,
}

#[derive(Clone, Copy)]
struct Rgb(u8, u8, u8);

impl Rgb {
    fn from_u32(color: u32) -> Self {
        Self((color >> 16) as u8, (color >> 8) as u8, color as u8)
    }

    fn scale(self, percent: u32) -> Self {
        let channel = |value: u8| (u32::from(value) * percent / 100).min(255) as u8;
        Self(channel(self.0), channel(self.1), channel(self.2))
    }

    /// `percent` of the way to `other`.
    fn mix(self, other: Self, percent: u32) -> Self {
        let channel = |a: u8, b: u8| ((u32::from(a) * (100 - percent) + u32::from(b) * percent) / 100) as u8;
        Self(channel(self.0, other.0), channel(self.1, other.1), channel(self.2, other.2))
    }

    fn paint(self) -> Paint<'static> {
        let mut paint = Paint::default();
        paint.set_color_rgba8(self.0, self.1, self.2, 255);
        paint.anti_alias = true;
        paint
    }
}

const BLACK: Rgb = Rgb(0, 0, 0);

/// Color of a Lucide icon in full-color mode, at the current key level.
fn full_tint(name: &str, level: Rgb, base: Rgb) -> Rgb {
    hue_of(name).map_or(level, |hue| at_level(hue, level, base))
}

/// Must match `full` in the app's Theme.qml.
fn hue_of(name: &str) -> Option<Rgb> {
    Some(match name {
        "volume-2" | "bluetooth" | "bluetooth-off" | "sliders-horizontal" | "wifi" | "wifi-off" | "clock" => Rgb(0x4d, 0xa3, 0xff),
        "sun" | "sun-moon" | "coffee" | "cloud-sun" | "keyboard" | "moon" => Rgb(0xff, 0xc8, 0x3d),
        "play" | "pause" | "timer" => Rgb(0xff, 0x9f, 0x45),
        "battery-full" | "battery-medium" | "battery-charging" | "check" | "thumbs-up" => Rgb(0x4c, 0xd9, 0x64),
        "camera" | "smile" | "laugh" | "heart" | "flame" | "party-popper" | "thermometer" | "battery-low" => Rgb(0xff, 0x6b, 0x81),
        "bell-off" | "calendar" | "app-window" | "cpu" | "memory-stick" => Rgb(0xb8, 0x8c, 0xff),
        "cloud" | "cloud-fog" | "cloud-drizzle" | "cloud-rain" | "cloud-snow" | "cloud-lightning" | "fan" | "arrow-down-up" => Rgb(0x7f, 0xd4, 0xff),
        _ => return None,
    })
}

/// Dark or white text over a solid theme color.
fn contrast(color: u32) -> u32 {
    let Rgb(r, g, b) = Rgb::from_u32(color);
    let lightness = (u16::from(r.max(g).max(b)) + u16::from(r.min(g).min(b))) / 2;
    if lightness > 153 { 0x101216 } else { 0xffffff }
}

/// `hue` dimmed like the key color `level` is dimmed from `base`.
fn at_level(hue: Rgb, level: Rgb, base: Rgb) -> Rgb {
    let percent = u32::from(level.0.max(level.1).max(level.2)) * 100 / u32::from(base.0.max(base.1).max(base.2)).max(1);
    hue.scale(percent)
}

impl Canvas {
    pub fn new(width: u16, height: u16, key_color: u32) -> Result<Self> {
        let pixmap = Pixmap::new(u32::from(width), u32::from(height))
            .ok_or_else(|| anyhow!("invalid canvas size {width}x{height}"))?;
        let mut canvas = Self {
            width,
            height,
            pixels: vec![0; width as usize * height as usize],
            pixmap,
            fonts: Fonts::new(load_font()?),
            theme: None,
            base: Rgb::from_u32(key_color),
            color: Rgb::from_u32(key_color),
            full_color: false,
            key_style: 'A',
            app_icons: std::collections::HashMap::new(),
            notice_fits: std::collections::HashMap::new(),
            hold_progress: None,
            levels: [None; LEVELS],
            drop: None,
            scroll: None,
            cut: None,
        };
        canvas.clear();
        Ok(canvas)
    }

    /// Color of an icon: its own hue in full-color mode, else the key color.
    fn tint(&self, name: &str) -> Rgb {
        if self.full_color {
            full_tint(name, self.color, self.base)
        } else {
            self.color
        }
    }

    /// Applies a theme; without one the key color is `fallback`.
    pub fn set_palette(&mut self, palette: Option<Palette>, fallback: u32) {
        let level = self.level_percent();
        self.theme = palette;
        self.base = Rgb::from_u32(palette.map_or(fallback, |palette| palette.fg));
        self.color = self.base.scale(level);
        if let Some(palette) = palette {
            self.full_color = palette.vivid;
        }
    }

    /// Room between the now playing content and the edge of its filled key.
    pub fn now_playing_inset(&self) -> f32 {
        if self.theme.is_some() { 10.0 } else { 0.0 }
    }

    pub fn vivid(&self) -> bool {
        self.theme.is_some_and(|palette| palette.vivid)
    }

    /// Corner radius of the keys.
    pub fn radius(&self) -> f32 {
        self.theme.map_or(KEY_RADIUS, |palette| f32::from(palette.radius))
    }

    /// Color of the glyphs, as XRGB8888.
    pub fn glyph_color(&self) -> u32 {
        u32::from(self.color.0) << 16 | u32::from(self.color.1) << 8 | u32::from(self.color.2)
    }

    /// Fills a key, up to the level cut in `level` color when it has one.
    fn key_rect(&mut self, left: f32, right: f32, color: Rgb, level: Rgb) {
        let bottom = f32::from(self.height) - KEY_INSET;
        let shape = rounded_rect(left, KEY_INSET, right, bottom, self.radius());
        let Some(cut) = self.cut.filter(|&cut| cut > left) else {
            return self.fill(&shape, color);
        };
        if cut >= right {
            return self.fill(&shape, level);
        }
        let stop = |at, color: Rgb| GradientStop::new(at, Color::from_rgba8(color.0, color.1, color.2, 255));
        let mut paint = level.paint();
        if let Some(shader) = LinearGradient::new(
            Point::from_xy(cut - 0.5, 0.0),
            Point::from_xy(cut + 0.5, 0.0),
            vec![stop(0.0, level), stop(1.0, color)],
            SpreadMode::Pad,
            Transform::identity(),
        ) {
            paint.shader = shader;
        }
        self.pixmap.fill_path(&shape, &paint, FillRule::Winding, Transform::identity(), None);
    }

    /// An idle or lit themed key in the theme's style. Returns what its
    /// content sits on. A `solid` key is filled whatever the style.
    fn surface(&mut self, palette: Palette, left: f32, right: f32, color: Rgb, solid: bool, accent: Rgb) -> Rgb {
        let filled = solid || palette.style == Style::Filled;
        let background = if filled { color } else { BLACK };
        if filled || self.cut.is_some() {
            self.key_rect(left, right, background, background.mix(accent, 45));
        }
        if palette.style == Style::Outline && !solid {
            let half = KEY_OUTLINE / 2.0;
            let bottom = f32::from(self.height) - KEY_INSET - half;
            let radius = (self.radius() - half).max(0.0);
            let border = self.themed(palette.key);
            self.stroke(&rounded_rect(left + half, KEY_INSET + half, right - half, bottom, radius), border, KEY_OUTLINE);
        }
        background
    }

    /// The color a level fills with: the accent, or the icon's own in vivid.
    fn accent(&self, palette: Palette, name: Option<&str>) -> Rgb {
        match name.and_then(hue_of).filter(|_| palette.vivid) {
            Some(hue) => at_level(hue, self.color, self.base),
            None => self.themed(palette.active),
        }
    }

    fn level_percent(&self) -> u32 {
        let max = |color: Rgb| u32::from(color.0.max(color.1).max(color.2));
        max(self.color) * 100 / max(self.base).max(1)
    }

    /// Dims everything drawn in the key color, in percent of full intensity.
    pub fn set_level(&mut self, percent: u32) {
        self.color = self.base.scale(percent.min(100));
    }

    pub fn clear(&mut self) {
        self.pixmap.fill(Color::BLACK);
        self.pixels.fill(0);
    }

    pub fn keys(&mut self, layout: &Layout, active: Option<usize>) {
        self.keys_with(layout, active, None);
    }

    /// Like `keys`, plus the strip widgets when `data` is given.
    pub fn keys_with(&mut self, layout: &Layout, active: Option<usize>, data: Option<&WidgetData>) {
        self.pixmap.fill(Color::BLACK);
        self.workspace_block(layout, active);
        for (index, button) in layout.buttons.iter().enumerate() {
            if matches!(button.glyph, Glyph::Widget(_) | Glyph::Blank) || matches!(button.action, Action::Workspace(_)) {
                continue;
            }
            self.cut = self.level_cut(layout, index);
            self.button(button, active == Some(index));
            self.cut = None;
        }
        if let Some((index, progress)) = self.hold_progress
            && let Some(button) = layout.buttons.get(index)
        {
            let (left, right) = (f32::from(button.left), f32::from(button.right));
            let filled = (right - left) * progress.clamp(0.0, 1.0);
            if filled >= 2.0 {
                let height = f32::from(self.height);
                self.fill(&rounded_rect(left, 2.0, left + filled, height - 2.0, self.radius()), self.color.scale(45));
            }
        }
        if let Some(data) = data {
            for (index, button) in layout.buttons.iter().enumerate() {
                if let Glyph::Widget(kind) = button.glyph {
                    self.cut = self.level_cut(layout, index);
                    self.widget(button, kind, data);
                    self.cut = None;
                }
            }
            if let Some(panel) = &data.panel {
                self.panel(panel);
            }
        }
        self.flush();
    }

    /// Redraws one widget over the frame the canvas holds.
    pub fn redraw_widget(&mut self, button: &Button, kind: WidgetKind, data: &WidgetData) {
        let (left, right) = (f32::from(button.left), f32::from(button.right));
        if let Some(rect) = tiny_skia::Rect::from_ltrb(left, 0.0, right, f32::from(self.height)) {
            let mut paint = tiny_skia::Paint::default();
            paint.set_color(Color::BLACK);
            self.pixmap.fill_rect(rect, &paint, Transform::identity(), None);
        }
        self.widget(button, kind, data);
        self.flush();
    }

    /// Where the fill of the level key `index` ends. The down and up keys of
    /// a level make one gauge, from the first to the last.
    fn level_cut(&self, layout: &Layout, index: usize) -> Option<f32> {
        let kind = level_index(layout.buttons.get(index)?)?;
        let fraction = self.levels[kind]?.clamp(0.0, 1.0);
        let same = |button: &&Button| level_index(button) == Some(kind);
        let left = layout.buttons[..=index].iter().rev().take_while(same).last()?.left;
        let right = layout.buttons[index..].iter().take_while(same).last()?.right;
        Some(f32::from(left) + f32::from(right.saturating_sub(left)) * fraction)
    }

    /// The workspace cells: the strip seen through the block, the highlight
    /// travelling over it and a chevron on the sides with more of them.
    fn workspace_block(&mut self, layout: &Layout, active: Option<usize>) {
        let Some(block) = &layout.workspaces else {
            return;
        };
        let scroll = self.scroll.unwrap_or(block.first as f32);
        let pressed = active.and_then(|index| layout.buttons.get(index)).map(|button| button.action);
        for (index, &id) in block.ids.iter().enumerate() {
            let Some((left, right)) = block.span(index as f32, index as f32, scroll) else {
                continue;
            };
            let text = Glyph::Text(WORKSPACE_LABELS[usize::from(id - 1)]);
            // A cell going out of the block loses its number first.
            let glyph = if right - left < 36 { Glyph::Blank } else { text };
            let action = Action::Workspace(id);
            let on = self.drop.is_none() && id == block.active;
            self.button(&Button { left, right, glyph, action, on }, pressed == Some(action));
        }
        let active_at = block.ids.iter().position(|&id| id == block.active);
        let lit = self.drop.or_else(|| active_at.map(|at| (at as f32, at as f32 + 1.0)));
        let lit = lit.and_then(|(from, to)| block.span(from, to - 1.0, scroll));
        let on_lit = |x: f32| lit.is_some_and(|(left, right)| x >= f32::from(left) && x < f32::from(right));
        let cy = f32::from(self.height) / 2.0;
        if let (Some((from, to)), Some((left, right))) = (self.drop, lit) {
            // Thinner the more it stretches.
            let thin = ((to - from - 1.0) * block.pitch * 0.05).clamp(0.0, 6.0);
            let (top, bottom) = (KEY_INSET + thin, f32::from(self.height) - KEY_INSET - thin);
            let shape = rounded_rect(f32::from(left), top, f32::from(right), bottom, self.radius());
            match self.theme {
                Some(palette) => self.fill(&shape, self.themed(palette.active)),
                None => {
                    self.fill(&shape, self.color.scale(20));
                    self.stroke(&shape, self.color.scale(34), KEY_OUTLINE);
                }
            }
            for (index, &id) in block.ids.iter().enumerate() {
                let Some((left, right)) = block.span(index as f32, index as f32, scroll).filter(|(l, r)| r - l >= 36)
                else {
                    continue;
                };
                let cx = (f32::from(left) + f32::from(right)) / 2.0;
                let color = match self.theme {
                    Some(palette) if on_lit(cx) => self.themed(contrast(palette.active)),
                    _ => self.color,
                };
                self.center_text(cx, cy, WORKSPACE_LABELS[usize::from(id - 1)], KEY_FONT_SIZE, color);
            }
        }
        for (name, more, x) in [
            ("chevron-left", scroll > 0.5, f32::from(block.left) + 10.0),
            ("chevron-right", scroll < block.max_scroll() as f32 - 0.5, f32::from(block.right) - 10.0),
        ] {
            if let Some(shapes) = lucide::shapes(name).filter(|_| more) {
                let saved = self.color;
                self.color = match self.theme {
                    Some(palette) if on_lit(x) => self.themed(contrast(palette.active)),
                    _ => saved.scale(60),
                };
                self.shapes_sized(x, cy, shapes, BLACK, 0.5);
                self.color = saved;
            }
        }
    }

    /// Icon and ASCII value centered in the button's span, no outline.
    fn widget(&mut self, button: &Button, kind: WidgetKind, data: &WidgetData) {
        if kind == WidgetKind::Hilda {
            if let Some(sprite) = &data.hilda {
                self.hilda(button, sprite);
            }
            return;
        }
        if kind == WidgetKind::NowPlaying {
            if let Some(view) = &data.now_playing {
                self.widget_key(button.left, button.right, Some("play"));
                self.now_playing(button, view);
            }
            return;
        }
        let (icon, text) = widgets::view(kind, data);
        let name = icon.or((kind == WidgetKind::Clock).then_some("clock"));
        self.widget_key(button.left, button.right, name);
        let cy = f32::from(self.height) / 2.0;
        let size = 22.0;
        let max = f32::from(button.right.saturating_sub(button.left)) - 8.0;
        let mut text_width = self.text_width(&text, size);
        // Too narrow for both: the icon goes first, then the text is cut.
        let mut text = text;
        let icon = icon.filter(|_| text.is_empty() || text_width + 34.0 <= max);
        if text_width > max {
            text = self.fit_ascii(&text, size, max, FONT_WEIGHT);
            text_width = self.text_width(&text, size);
        }
        let icon_slot = if icon.is_some() { 30.0 } else { 0.0 };
        let gap = if icon.is_some() && !text.is_empty() { 4.0 } else { 0.0 };
        let total = icon_slot + gap + text_width;
        let cx = (f32::from(button.left) + f32::from(button.right)) / 2.0;
        let left = cx - total / 2.0;
        if let Some(shapes) = icon.and_then(lucide::shapes) {
            let saved = self.color;
            self.color = self.tint(icon.unwrap_or_default());
            self.shapes_sized(left + icon_slot / 2.0, cy, shapes, BLACK, 0.8);
            self.color = saved;
        }
        self.center_text(left + icon_slot + gap + text_width / 2.0, cy, &text, size, self.color);
    }

    /// The battery saving mark, small in the top right corner of a key.
    pub fn saving_badge(&mut self, button: &Button) {
        let Some(shapes) = lucide::shapes("leaf") else { return };
        let saved = self.color;
        self.color = Rgb(0x4c, 0xd9, 0x64);
        self.shapes_sized(f32::from(button.right) - 13.0, 14.0, shapes, BLACK, 0.45);
        self.color = saved;
        self.flush();
    }

    /// Widgets sit on a key only in the themes that fill their keys.
    fn widget_key(&mut self, left: u16, right: u16, name: Option<&str>) {
        let (left, right) = (f32::from(left), f32::from(right));
        if let Some(palette) = self.theme {
            let fill = self.key_fill(palette, name);
            let accent = self.accent(palette, name);
            self.surface(palette, left, right, fill, false, accent);
        } else if self.cut.is_some() {
            self.key_rect(left, right, BLACK, self.color.scale(24));
        }
    }

    /// The sliders that replace the app zone while the controls are open.
    fn panel(&mut self, panel: &PanelView) {
        let (left, right) = panel.zone;
        // Clear the zone: the keys beneath are not drawn while it is open.
        if let Some(rect) = Rect::from_ltrb(f32::from(left), 0.0, f32::from(right), f32::from(self.height)) {
            self.pixmap.fill_rect(rect, &BLACK.paint(), Transform::identity(), None);
        }
        let cy = f32::from(self.height) / 2.0;
        for (index, row) in panel.rows.iter().enumerate() {
            let (slice_left, slice_right) = panel_slice(panel.zone, panel.rows.len(), index);
            let geom = panel_geom(slice_left, slice_right);
            let dim = if panel.pressed.is_some_and(|(pressed, _)| pressed != index) { 55 } else { 100 };
            let color = self.color.scale(dim);
            if let Some(shapes) = lucide::shapes(row.icon) {
                let saved = self.color;
                self.color = if self.full_color { full_tint(row.icon, color, self.base) } else { color };
                self.shapes_sized(geom.icon.0 + 20.0, cy, shapes, BLACK, 0.85);
                self.color = saved;
            }
            let height = f32::from(self.height);
            for (part, (l, r), glyph) in [(PanelPart::Minus, geom.minus, "minus"), (PanelPart::Plus, geom.plus, "plus")] {
                let down = panel.pressed == Some((index, part));
                let fill = match self.theme {
                    Some(palette) => {
                        let fill = self.key_fill(palette, Some(row.icon)).scale(dim);
                        if down { fill.mix(color, 25) } else { fill }
                    }
                    None => color.scale(if down { 40 } else { 16 }),
                };
                let shape = rounded_rect(l, 6.0, r, height - 6.0, self.radius());
                match self.theme.map(|palette| (palette.style, self.themed(palette.key))) {
                    Some((Style::Flat, _)) if !down => {}
                    Some((Style::Outline, border)) if !down => self.stroke(&shape, border.scale(dim), KEY_OUTLINE),
                    _ => self.fill(&shape, fill),
                }
                if let Some(shapes) = lucide::shapes(glyph) {
                    let saved = self.color;
                    self.color = color;
                    self.shapes_sized((l + r) / 2.0, cy, shapes, BLACK, 0.85);
                    self.color = saved;
                }
            }
            let text = row.percent.map_or_else(|| "--".to_owned(), |p| format!("{p}%"));
            self.center_text(geom.value_cx, cy, &text, 20.0, color);
        }
    }

    /// Hilda's eyes centered in their span.
    fn hilda(&mut self, button: &Button, sprite: &crate::hilda::Sprite) {
        let span = i32::from(button.right.saturating_sub(button.left));
        let left = i32::from(button.left) + (span - sprite.width as i32).max(0) / 2;
        let top = ((i32::from(self.height) - sprite.height as i32) / 2).max(0);
        self.blit_rgba(left, top, sprite.width, &sprite.rgba);
    }

    /// Cover, `Artist - Title`, progress bar and the optional visualizer.
    fn now_playing(&mut self, button: &Button, view: &NowPlayingView) {
        let inset = self.now_playing_inset();
        let height = f32::from(self.height);
        let left = f32::from(button.left) + inset;
        let (text_left, right) = now_playing_bar(button, view.art.is_some(), inset);
        if let Some(art) = &view.art {
            self.draw_art(left as usize, ((height - ART as f32) / 2.0) as usize, art);
        }
        let count = if self.vivid() { 9 } else { 5 };
        let viz = if view.bars.is_some() { count as f32 * 6.0 + 5.0 } else { 0.0 };
        let line = self.fit_ascii(&view.line, NP_FONT_SIZE, right - text_left - viz, FONT_WEIGHT);
        let baseline = (NP_LINE_Y + self.cap_height(NP_FONT_SIZE) / 2.0).round();
        let mut path = PathBuilder::new();
        self.append_text(&mut path, text_left, baseline, &line, NP_FONT_SIZE, FONT_WEIGHT);
        if let Some(path) = path.finish() {
            self.fill(&path, self.color);
        }
        let (top, bottom) = (NP_BAR_Y, NP_BAR_Y + NP_BAR_HEIGHT);
        self.fill(&rounded_rect(text_left, top, right, bottom, 2.0), self.color.scale(25));
        let filled = (right - text_left) * view.fraction.clamp(0.0, 1.0);
        if filled >= 1.0 {
            self.fill(&rounded_rect(text_left, top, text_left + filled, bottom, 2.0), self.color);
        }
        if let Some(bars) = view.bars {
            for (index, bar) in bars.iter().take(count).enumerate() {
                let x = right - (count as f32 * 6.0 - 3.0) + index as f32 * 6.0;
                let half = f32::from((*bar).max(2)) / 2.0;
                self.fill(
                    &rounded_rect(x, NP_LINE_Y - half, x + 3.0, NP_LINE_Y + half, 1.5),
                    self.color,
                );
            }
        }
    }

    /// Application icon in its own colors (dimmed with the key level).
    fn draw_app_icon(&mut self, cx: f32, cy: f32, path: &'static str) {
        const SIZE: u32 = 34;
        if self.app_icons.len() >= 128 {
            self.app_icons.clear();
        }
        let pixels = self
            .app_icons
            .entry(path)
            .or_insert_with(|| crate::apps::load_rgba(std::path::Path::new(path), SIZE).map(Into::into))
            .clone();
        let Some(pixels) = pixels else { return };
        let (left, top) = ((cx - SIZE as f32 / 2.0) as i32, (cy - SIZE as f32 / 2.0) as i32);
        self.blit_rgba(left, top, SIZE, &pixels);
    }

    /// The user's SVG, painted in the current color through its alpha.
    fn draw_user_icon(&mut self, cx: f32, cy: f32, name: &'static str) {
        let pixels = self
            .app_icons
            .entry(name)
            .or_insert_with(|| crate::apps::load_user_icon(name).map(Into::into))
            .clone();
        let Some(pixels) = pixels else { return };
        let size = crate::apps::USER_ICON_SIZE;
        let (left, top) = ((cx - size as f32 / 2.0) as i32, (cy - size as f32 / 2.0) as i32);
        let color = self.color;
        self.blit(left, top, size, &pixels, Some(color));
    }

    /// Straight RGBA pixels of the given width over the canvas, dimmed with the key level.
    fn blit_rgba(&mut self, left: i32, top: i32, size: u32, pixels: &[u8]) {
        self.blit(left, top, size, pixels, None);
    }

    /// Like `blit_rgba`; with `tint` only the alpha of the image is used.
    fn blit(&mut self, left: i32, top: i32, size: u32, pixels: &[u8], tint: Option<Rgb>) {
        let level = self.level_percent();
        let width = self.width as i32;
        let target = self.pixmap.pixels_mut();
        for (index, rgba) in pixels.as_chunks::<4>().0.iter().enumerate() {
            let (x, y) = (left + (index as u32 % size) as i32, top + (index as u32 / size) as i32);
            if x < 0 || y < 0 || x >= width || y >= i32::from(self.height) || rgba[3] == 0 {
                continue;
            }
            let alpha = u32::from(rgba[3]);
            let shade = |c: u8| (u32::from(c) * alpha * level / (255 * 100)) as u8;
            let color = match tint {
                Some(Rgb(r, g, b)) => [r, g, b].map(|c| (u32::from(c) * alpha / 255) as u8),
                None => [shade(rgba[0]), shade(rgba[1]), shade(rgba[2])],
            };
            // Over what is already there: a tinted key keeps its tint at the edges.
            let below = target[(y * width + x) as usize];
            let keep = 255 - u32::from(rgba[3]);
            let over = |new: u8, old: u8| (u32::from(new) + u32::from(old) * keep / 255).min(255) as u8;
            if let Some(pixel) = tiny_skia::PremultipliedColorU8::from_rgba(
                over(color[0], below.red()),
                over(color[1], below.green()),
                over(color[2], below.blue()),
                255,
            ) {
                target[(y * width + x) as usize] = pixel;
            }
        }
    }

    /// Grayscale cover tinted with the key color.
    fn draw_art(&mut self, left: usize, top: usize, gray: &[u8]) {
        let width = self.width as usize;
        let color = self.color;
        let pixels = self.pixmap.pixels_mut();
        for (index, value) in gray.iter().enumerate().take(ART * ART) {
            let (x, y) = (left + index % ART, top + index / ART);
            if x >= width || y >= self.height as usize {
                continue;
            }
            let shade = |channel: u8| (u32::from(channel) * u32::from(*value) / 255) as u8;
            if let Some(pixel) = tiny_skia::PremultipliedColorU8::from_rgba(
                shade(color.0),
                shade(color.1),
                shade(color.2),
                255,
            ) {
                pixels[y * width + x] = pixel;
            }
        }
    }

    /// `text` cut to `max` px with a trailing `...`.
    /// `text` cut with "..." so it measures at most `max` at `weight`.
    fn fit_ascii(&mut self, text: &str, size: f32, max: f32, weight: f32) -> String {
        let chars: Vec<char> = text.chars().collect();
        if self.text_width_at(text, size, weight) <= max {
            return text.to_owned();
        }
        let cut = |count: usize| format!("{}...", chars[..count].iter().collect::<String>().trim_end());
        // The widest prefix that fits: widths only grow with the prefix.
        let (mut low, mut high) = (0, chars.len());
        while low < high {
            let middle = (low + high).div_ceil(2);
            if self.text_width_at(&cut(middle), size, weight) <= max {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        if self.text_width_at(&cut(low), size, weight) <= max { cut(low) } else { String::new() }
    }

    /// Level feedback for a swipe on the dark bar: icon and meter beside the
    /// fingers. `fingers` is the x range from the leftmost to the rightmost
    /// finger. `right` is how much of it shows on their right side (0 to 1),
    /// the rest shows on their left, so a side change can crossfade.
    pub fn level(
        &mut self,
        kind: LevelKind,
        percent: Option<u32>,
        muted: bool,
        fingers: (f32, f32),
        right: f32,
        fade: u32,
    ) {
        // From the touch point of the finger nearest to the feedback, so any
        // number of fingers keeps the same clearance.
        const DISTANCE: f32 = 110.0;
        let total = LEVEL_ICON_SLOT + LEVEL_SPACING + LEVEL_METER;
        let width = f32::from(self.width);
        let (first, last) = fingers;
        let full = self.color;
        self.pixmap.fill(Color::BLACK);
        let right = right.clamp(0.0, 1.0);
        for (left, share) in [
            (first - DISTANCE - total, 1.0 - right),
            (last + DISTANCE, right),
        ] {
            let opacity = (fade.min(100) as f32 * share).round() as u32;
            if opacity == 0 {
                continue;
            }
            let left = left.clamp(KEY_GAP_F, width - KEY_GAP_F - total).round();
            self.color = full.scale(opacity);
            self.level_at(left, kind, percent, muted);
        }
        self.flush();
        self.color = full;
    }

    fn level_at(&mut self, left: f32, kind: LevelKind, percent: Option<u32>, muted: bool) {
        const ICON_SIZE: f32 = 1.6;
        const METER_HEIGHT: f32 = 10.0;
        let cy = f32::from(self.height) / 2.0;
        let icon = match (kind, muted) {
            (LevelKind::Volume, true) => Icon::Mute,
            (LevelKind::Volume, false) => Icon::Volume(true),
            (LevelKind::Brightness, _) => Icon::Brightness(true),
        };
        self.icon_sized(left + LEVEL_ICON_SLOT / 2.0, cy, icon, BLACK, ICON_SIZE);

        let meter_left = left + LEVEL_ICON_SLOT + LEVEL_SPACING;
        let (top, bottom) = (cy - METER_HEIGHT / 2.0, cy + METER_HEIGHT / 2.0);
        let radius = METER_HEIGHT / 2.0;
        let track = rounded_rect(meter_left, top, meter_left + LEVEL_METER, bottom, radius);
        self.fill(&track, self.color.scale(22));
        let fraction = percent.map_or(0.0, |percent| percent.min(100) as f32 / 100.0);
        if fraction > 0.0 && !muted {
            let right = meter_left + (LEVEL_METER * fraction).max(METER_HEIGHT);
            self.fill(
                &rounded_rect(meter_left, top, right, bottom, radius),
                self.color,
            );
        }
    }

    /// "**Artist** – Title" on the dark bar with borderless previous/next
    /// keys at `keys`, the fixed slots at both ends of the bar. `fade`
    /// scales everything (percent) for the fade in and out; `pressed`
    /// highlights next (`true`) or previous (`false`). `esc` is the esc
    /// key with its own opacity, drawn while it is shown on the dark bar.
    pub fn track(
        &mut self,
        artist: &str,
        title: &str,
        fade: u32,
        pressed: Option<bool>,
        keys: TrackLayout,
        esc: Option<(Button, u32)>,
    ) {
        let space_left = f32::from(keys.prev.1) + TRACK_GAP;
        let space_right = f32::from(keys.next.0) - TRACK_GAP;
        let (artist, title) = self.fit_track(artist, title, space_right - space_left);
        let separator = if artist.is_empty() { "" } else { " – " };
        let parts = [
            (artist.as_str(), STRONG_WEIGHT),
            (separator, FONT_WEIGHT),
            (title.as_str(), FONT_WEIGHT),
        ];
        let text_width: f32 = parts
            .iter()
            .map(|(text, weight)| self.text_width_at(text, TRACK_FONT_SIZE, *weight))
            .sum();

        let full = self.color;
        self.pixmap.fill(Color::BLACK);
        if let Some((esc, opacity)) = esc {
            self.color = full.scale(opacity.min(100));
            self.button(&esc, false);
        }
        self.color = full.scale(fade.min(100));
        let top = KEY_INSET;
        let bottom = f32::from(self.height) - KEY_INSET;
        let cy = f32::from(self.height) / 2.0;
        for ((left, right), icon, forward) in [
            (keys.prev, Icon::Previous, false),
            (keys.next, Icon::Next, true),
        ] {
            let (left, right) = (f32::from(left), f32::from(right));
            let background = if pressed == Some(forward) {
                let fill = self.color.scale(20);
                self.fill(&rounded_rect(left, top, right, bottom, KEY_RADIUS), fill);
                fill
            } else {
                BLACK
            };
            self.icon((left + right) / 2.0, cy, icon, background);
        }
        let baseline = (cy + self.cap_height(TRACK_FONT_SIZE) / 2.0).round();
        let mut path = PathBuilder::new();
        let mut x = ((space_left + space_right - text_width) / 2.0).round();
        for (text, weight) in parts {
            x = self.append_text(&mut path, x, baseline, text, TRACK_FONT_SIZE, weight);
        }
        if let Some(path) = path.finish() {
            self.fill(&path, self.color);
        }
        self.color = full;
        self.flush();
    }

    /// Shortens the title, then the artist, with an ellipsis until the line
    /// fits.
    fn fit_track(&mut self, artist: &str, title: &str, max: f32) -> (String, String) {
        let mut artist: Vec<char> = artist.chars().collect();
        let mut title: Vec<char> = title.chars().collect();
        let (mut artist_cut, mut title_cut) = (false, false);
        loop {
            let shown = |chars: &[char], cut: bool| {
                let mut text: String = chars.iter().collect();
                if cut {
                    text = format!("{}…", text.trim_end());
                }
                text
            };
            let (a, t) = (shown(&artist, artist_cut), shown(&title, title_cut));
            let separator = if a.is_empty() {
                0.0
            } else {
                self.text_width_at(" – ", TRACK_FONT_SIZE, FONT_WEIGHT)
            };
            let width = self.text_width_at(&a, TRACK_FONT_SIZE, STRONG_WEIGHT)
                + separator
                + self.text_width_at(&t, TRACK_FONT_SIZE, FONT_WEIGHT);
            if width <= max || (artist.len() <= 1 && title.len() <= 1) {
                return (a, t);
            }
            if title.len() > 12 || artist.len() <= 12 && !title.is_empty() {
                title.pop();
                title_cut = true;
            } else {
                artist.pop();
                artist_cut = true;
            }
        }
    }

    /// One key on an otherwise black bar, with optional pressed styling and
    /// opacity for the activity escape key.
    pub fn single_key(&mut self, layout: &Layout, index: usize, active: bool, fade: u32) {
        let full = self.color;
        self.color = full.scale(fade.min(100));
        self.pixmap.fill(Color::BLACK);
        if let Some(button) = layout.buttons.get(index) {
            self.button(button, active);
        }
        self.flush();
        self.color = full;
    }

    fn button(&mut self, button: &Button, active: bool) {
        let top = KEY_INSET;
        let bottom = f32::from(self.height) - KEY_INSET;
        let (left, right) = (f32::from(button.left), f32::from(button.right));
        if let Glyph::Hw { label, icon, hue } = button.glyph
            && (self.theme.is_some() || self.key_style != 'A')
        {
            self.hw_key(left, right, label, icon, hue, active || button.on);
            return;
        }
        if let Some(palette) = self.theme {
            self.themed_key(palette, button, active);
            return;
        }
        let active = active || button.on;
        // Dialog keys: accent and destructive ones get their own color in full
        // color; in monochrome they share the key color and only the title dims.
        let tone = match button.glyph {
            Glyph::Tone(_, tone) => Some(tone),
            _ => None,
        };
        let hue = match tone {
            Some(DialogTone::Accent) if self.full_color => at_level(Rgb(0x4d, 0xa3, 0xff), self.color, self.base),
            Some(DialogTone::Danger) if self.full_color => at_level(Rgb(0xff, 0x5a, 0x67), self.color, self.base),
            Some(DialogTone::Title) => self.color.scale(65),
            _ => self.color,
        };
        // The selected app of the switcher gets the accent outline.
        let chosen_app = matches!(button.glyph, Glyph::App(_)) && button.on;
        let hue = if chosen_app && self.full_color {
            at_level(Rgb(0x4d, 0xa3, 0xff), self.color, self.base)
        } else {
            hue
        };
        let loud = chosen_app || matches!(tone, Some(DialogTone::Accent | DialogTone::Danger));
        let background = if active || loud {
            let fill = if loud { hue.scale(24) } else { self.color.scale(20) };
            self.key_rect(left, right, fill, fill.mix(self.color, 20));
            fill
        } else {
            if self.cut.is_some() {
                self.key_rect(left, right, BLACK, self.color.scale(24));
            }
            BLACK
        };
        let half = KEY_OUTLINE / 2.0;
        if tone != Some(DialogTone::Title) {
            self.stroke(
                &rounded_rect(
                    left + half,
                    top + half,
                    right - half,
                    bottom - half,
                    KEY_RADIUS,
                ),
                if loud { hue.scale(70) } else { self.color.scale(if active { 34 } else { 22 }) },
                KEY_OUTLINE,
            );
        }
        self.key_content(button, background, hue, self.full_color);
    }

    /// Filled key without outline; only what is on or highlighted takes the
    /// accent color.
    fn themed_key(&mut self, palette: Palette, button: &Button, pressed: bool) {
        let tone = match button.glyph {
            Glyph::Tone(_, tone) => Some(tone),
            _ => None,
        };
        let solid = match tone {
            Some(DialogTone::Danger) => Some(palette.danger),
            Some(DialogTone::Accent) => Some(palette.active),
            _ => button.on.then_some(palette.active),
        };
        let name = button.glyph.hue_name();
        let full = self.color;
        let mut background = match (tone, solid) {
            (Some(DialogTone::Title), _) => BLACK,
            (_, Some(solid)) => self.themed(solid),
            _ => self.key_fill(palette, name),
        };
        if pressed {
            background = background.mix(full, 25);
        }
        let (left, right) = (f32::from(button.left), f32::from(button.right));
        if tone != Some(DialogTone::Title) {
            let accent = self.accent(palette, name);
            background = self.surface(palette, left, right, background, solid.is_some() || pressed, accent);
        }
        let content = match solid {
            Some(solid) => self.themed(contrast(solid)),
            None if tone == Some(DialogTone::Title) => full.scale(65),
            None if palette.vivid => name.map_or(full, |name| full_tint(name, full, self.base)),
            None => full,
        };
        // App icons keep their colors: they are dimmed from the key level.
        if !matches!(button.glyph, Glyph::App(_)) {
            self.color = content;
        }
        self.key_content(button, background, content, false);
        self.color = full;
    }

    /// Background of an idle themed key.
    fn key_fill(&self, palette: Palette, name: Option<&str>) -> Rgb {
        if palette.vivid {
            name.and_then(hue_of).map_or(self.color, |hue| at_level(hue, self.color, self.base)).scale(24)
        } else {
            self.themed(palette.key)
        }
    }

    /// A theme color at the current key level.
    fn themed(&self, color: u32) -> Rgb {
        at_level(Rgb::from_u32(color), self.color, self.base)
    }

    fn key_content(&mut self, button: &Button, background: Rgb, hue: Rgb, full_color: bool) {
        let cy = f32::from(self.height) / 2.0;
        let (left, right) = (f32::from(button.left), f32::from(button.right));
        let cx = (left + right) / 2.0;
        match button.glyph {
            Glyph::Text(text) | Glyph::Hw { label: text, .. } => {
                let text = self.fit_ascii(text, KEY_FONT_SIZE, right - left - 12.0, FONT_WEIGHT);
                self.center_text(cx, cy, &text, KEY_FONT_SIZE, self.color);
            }
            Glyph::Tone(text, _) => {
                let text = self.fit_ascii(text, KEY_FONT_SIZE, right - left - 12.0, FONT_WEIGHT);
                self.center_text(cx, cy, &text, KEY_FONT_SIZE, hue);
            }
            Glyph::Icon(icon) => self.icon(cx, cy, icon, background),
            Glyph::Lucide(name) if name.ends_with(".svg") => self.draw_user_icon(cx, cy, name),
            Glyph::Lucide(name) => {
                if let Some(shapes) = lucide::shapes(name) {
                    let saved = self.color;
                    if full_color {
                        self.color = full_tint(name, saved, self.base);
                    }
                    self.shapes_sized(cx, cy, shapes, background, 1.0);
                    self.color = saved;
                }
            }
            Glyph::App(path) => self.draw_app_icon(cx, cy, path),
            Glyph::Widget(_) | Glyph::Blank => {}
        }
    }

    /// Hardware key with icon and label: filled like the rest of the bar under a
    /// theme, else in one of the color styles (B tinted, C solid, D neon).
    fn hw_key(&mut self, left: f32, right: f32, label: &str, icon: Option<&str>, hue: u32, active: bool) {
        let top = KEY_INSET;
        let bottom = f32::from(self.height) - KEY_INSET;
        let cy = f32::from(self.height) / 2.0;
        let hue = at_level(Rgb::from_u32(hue), self.color, self.base);
        let radius = self.radius();
        let shape = |inset: f32| rounded_rect(left + inset, top + inset, right - inset, bottom - inset, (radius - inset).max(0.0));
        let content = match self.key_style {
            _ if self.theme.is_some() => {
                let palette = self.theme.unwrap();
                let (background, content) = if active {
                    (self.themed(palette.active), self.themed(contrast(palette.active)))
                } else if palette.vivid {
                    (hue.scale(24), hue)
                } else {
                    (self.themed(palette.key), self.color)
                };
                self.surface(palette, left, right, background, active, background);
                content
            }
            'B' => {
                self.fill(&shape(0.0), hue.scale(if active { 40 } else { 22 }));
                self.stroke(&shape(KEY_OUTLINE / 2.0), hue.scale(75), KEY_OUTLINE);
                hue
            }
            'C' => {
                self.fill(&shape(0.0), if active { hue } else { hue.scale(85) });
                at_level(Rgb(0x10, 0x10, 0x14), self.color, self.base)
            }
            _ => {
                if active {
                    self.fill(&shape(0.0), hue.scale(20));
                }
                self.stroke(&shape(3.0), hue.scale(30), 6.0);
                self.stroke(&shape(1.25), hue, 2.5);
                hue
            }
        };
        let cx = (left + right) / 2.0;
        let shapes = icon.and_then(lucide::shapes);
        let Some(shapes) = shapes else {
            self.center_text(cx, cy, label, KEY_FONT_SIZE, content);
            return;
        };
        // Icon and label centered as a group; icon alone if they do not fit.
        const ICON_SIZE: f32 = 0.85;
        const ICON_WIDTH: f32 = 24.0 * ICON_SCALE * ICON_SIZE;
        const GAP: f32 = 8.0;
        let size = KEY_FONT_SIZE * 0.8;
        let text_width = self.text_width_at(label, size, FONT_WEIGHT);
        let saved = self.color;
        self.color = content;
        if ICON_WIDTH + GAP + text_width > right - left - 12.0 {
            self.shapes_sized(cx, cy, shapes, BLACK, ICON_SIZE);
        } else {
            let start = cx - (ICON_WIDTH + GAP + text_width) / 2.0;
            self.shapes_sized(start + ICON_WIDTH / 2.0, cy, shapes, BLACK, ICON_SIZE);
            self.center_text(start + ICON_WIDTH + GAP + text_width / 2.0, cy, label, size, content);
        }
        self.color = saved;
    }

    /// Converts the premultiplied, always opaque RGBA pixmap into XRGB8888.
    fn flush(&mut self) {
        for (target, pixel) in self.pixels.iter_mut().zip(self.pixmap.pixels()) {
            *target = (u32::from(pixel.red()) << 16)
                | (u32::from(pixel.green()) << 8)
                | u32::from(pixel.blue());
        }
    }

    fn fill(&mut self, path: &Path, color: Rgb) {
        self.pixmap.fill_path(
            path,
            &color.paint(),
            FillRule::Winding,
            Transform::identity(),
            None,
        );
    }

    fn stroke(&mut self, path: &Path, color: Rgb, width: f32) {
        let stroke = Stroke {
            width,
            line_cap: LineCap::Round,
            line_join: LineJoin::Round,
            ..Stroke::default()
        };
        self.pixmap
            .stroke_path(path, &color.paint(), &stroke, Transform::identity(), None);
    }

    fn icon(&mut self, cx: f32, cy: f32, icon: Icon, background: Rgb) {
        self.icon_sized(cx, cy, icon, background, 1.0);
    }

    /// `size` scales the key-sized icon, including its stroke weight.
    fn icon_sized(&mut self, cx: f32, cy: f32, icon: Icon, background: Rgb, size: f32) {
        self.shapes_sized(cx, cy, icon_shapes(icon), background, size);
    }

    fn shapes_sized(&mut self, cx: f32, cy: f32, shapes: Vec<Shape>, background: Rgb, size: f32) {
        let scale = ICON_SCALE * size;
        let stroke = ICON_STROKE * size;
        let mut bounds: Option<Rect> = None;
        for shape in &shapes {
            let pad = shape.pad() * size;
            let Some(path) = shape
                .path()
                .clone()
                .transform(Transform::from_scale(scale, scale))
            else {
                continue;
            };
            let path_bounds = path.bounds();
            let rect = Rect::from_ltrb(
                path_bounds.left() - pad,
                path_bounds.top() - pad,
                path_bounds.right() + pad,
                path_bounds.bottom() + pad,
            );
            bounds = match (bounds, rect) {
                (Some(old), Some(new)) => Rect::from_ltrb(
                    old.left().min(new.left()),
                    old.top().min(new.top()),
                    old.right().max(new.right()),
                    old.bottom().max(new.bottom()),
                ),
                (old, new) => old.or(new),
            };
        }
        let Some(bounds) = bounds else { return };
        let dx = (cx - (bounds.left() + bounds.right()) / 2.0).round();
        let dy = (cy - (bounds.top() + bounds.bottom()) / 2.0).round();
        let transform = Transform::from_row(scale, 0.0, 0.0, scale, dx, dy);
        for shape in shapes {
            match shape {
                Shape::Stroke(path) => {
                    if let Some(path) = path.transform(transform) {
                        self.stroke(&path, self.color, stroke);
                    }
                }
                Shape::Solid(path) => {
                    if let Some(path) = path.transform(transform) {
                        // A thin round-joined stroke softens the corners the
                        // same way the keycap glyphs are rounded.
                        self.fill(&path, self.color);
                        self.stroke(&path, self.color, 1.4 * size);
                    }
                }
                Shape::Slash(path) => {
                    if let Some(path) = path.transform(transform) {
                        self.stroke(&path, background, stroke * 2.6);
                        self.stroke(&path, self.color, stroke);
                    }
                }
            }
        }
    }

    fn text_width(&mut self, text: &str, size: f32) -> f32 {
        let mut width = 0.0;
        let mut previous = None;
        for character in text.chars() {
            let (slot, id) = self.fonts.glyph(character);
            let font = self.fonts.font(slot);
            let scale = size / font.units_per_em().unwrap_or(1000.0);
            if let Some((previous_slot, previous)) = previous
                && previous_slot == slot
            {
                width += font.kern_unscaled(previous, id) * scale;
            }
            width += font.h_advance_unscaled(id) * scale;
            previous = Some((slot, id));
        }
        width
    }

    fn cap_height(&self, size: f32) -> f32 {
        let font = &self.fonts.primary;
        let scale = size / font.units_per_em().unwrap_or(1000.0);
        font.outline(font.glyph_id('H'))
            .map_or(size * 0.7, |outline| outline.bounds.height().abs() * scale)
    }

    fn text_width_at(&mut self, text: &str, size: f32, weight: f32) -> f32 {
        self.fonts.set_weight(weight);
        let width = self.text_width(text, size);
        self.fonts.set_weight(FONT_WEIGHT);
        width
    }

    fn center_text(&mut self, cx: f32, cy: f32, text: &str, size: f32, color: Rgb) {
        let x = (cx - self.text_width(text, size) / 2.0).round();
        let baseline = (cy + self.cap_height(size) / 2.0).round();
        let mut path = PathBuilder::new();
        self.append_text(&mut path, x, baseline, text, size, FONT_WEIGHT);
        if let Some(path) = path.finish() {
            self.fill(&path, color);
        }
    }

    /// Appends the glyph outlines of `text` at `weight` and returns the pen
    /// position after the last glyph.
    fn append_text(
        &mut self,
        path: &mut PathBuilder,
        mut x: f32,
        baseline: f32,
        text: &str,
        size: f32,
        weight: f32,
    ) -> f32 {
        self.fonts.set_weight(weight);
        let mut previous = None;
        for character in text.chars() {
            let (slot, id) = self.fonts.glyph(character);
            let font = self.fonts.font(slot);
            let scale = size / font.units_per_em().unwrap_or(1000.0);
            if let Some((previous_slot, previous)) = previous
                && previous_slot == slot
            {
                x += font.kern_unscaled(previous, id) * scale;
            }
            if let Some(outline) = font.outline(id) {
                let point = |p: ab_glyph::Point| (x + p.x * scale, baseline - p.y * scale);
                let mut last = None;
                for curve in outline.curves {
                    let start = match curve {
                        OutlineCurve::Line(a, _)
                        | OutlineCurve::Quad(a, _, _)
                        | OutlineCurve::Cubic(a, _, _, _) => a,
                    };
                    if last != Some(start) {
                        let (sx, sy) = point(start);
                        path.move_to(sx, sy);
                    }
                    last = Some(match curve {
                        OutlineCurve::Line(_, b) => {
                            let (bx, by) = point(b);
                            path.line_to(bx, by);
                            b
                        }
                        OutlineCurve::Quad(_, c, b) => {
                            let ((cx, cy), (bx, by)) = (point(c), point(b));
                            path.quad_to(cx, cy, bx, by);
                            b
                        }
                        OutlineCurve::Cubic(_, c1, c2, b) => {
                            let ((ax, ay), (cx, cy), (bx, by)) = (point(c1), point(c2), point(b));
                            path.cubic_to(ax, ay, cx, cy, bx, by);
                            b
                        }
                    });
                }
            }
            x += font.h_advance_unscaled(id) * scale;
            previous = Some((slot, id));
        }
        self.fonts.set_weight(FONT_WEIGHT);
        x
    }
}

/// The main font plus the fallbacks, each loaded on the first character
/// from its ranges.
struct Fonts {
    primary: FontVec,
    /// One entry per `FALLBACKS` item: `None` until first needed, then the
    /// font or `None` when it could not be loaded.
    fallbacks: Vec<Option<Option<FontVec>>>,
    weight: f32,
}

impl Fonts {
    fn new(primary: FontVec) -> Self {
        Self {
            primary,
            fallbacks: FALLBACKS.iter().map(|_| None).collect(),
            weight: FONT_WEIGHT,
        }
    }

    fn set_weight(&mut self, weight: f32) {
        self.weight = weight;
        self.primary.set_variation(b"wght", weight);
        for font in self.fallbacks.iter_mut().flatten().flatten() {
            font.set_variation(b"wght", weight);
        }
    }

    /// The font slot (0 the main font, then the fallbacks) and glyph that
    /// draw `character`. Without a fallback glyph the main font's missing
    /// glyph box stays.
    fn glyph(&mut self, character: char) -> (usize, GlyphId) {
        let id = self.primary.glyph_id(character);
        if id.0 != 0 {
            return (0, id);
        }
        let Some(index) = FALLBACKS
            .iter()
            .position(|fallback| fallback.ranges.iter().any(|range| range.contains(&character)))
        else {
            return (0, id);
        };
        let weight = self.weight;
        let slot = self.fallbacks[index].get_or_insert_with(|| load_fallback(&FALLBACKS[index], weight));
        match slot {
            Some(font) => match font.glyph_id(character) {
                GlyphId(0) => (0, id),
                fallback_id => (index + 1, fallback_id),
            },
            None => (0, id),
        }
    }

    fn font(&self, slot: usize) -> &FontVec {
        match slot {
            0 => &self.primary,
            _ => self.fallbacks[slot - 1]
                .as_ref()
                .and_then(Option::as_ref)
                .unwrap_or(&self.primary),
        }
    }
}

fn load_fallback(fallback: &Fallback, weight: f32) -> Option<FontVec> {
    let loaded = fs::read(fallback.path)
        .context("read")
        .and_then(|data| FontVec::try_from_vec_and_index(data, fallback.index).context("parse"));
    match loaded {
        Ok(mut font) => {
            font.set_variation(b"wght", weight);
            Some(font)
        }
        Err(error) => {
            eprintln!("kait2en-touchbar-plus: fallback font {}: {error:#}", fallback.path);
            None
        }
    }
}

fn load_font() -> Result<FontVec> {
    for path in FONT_PATHS {
        let Ok(data) = fs::read(path) else { continue };
        let mut font = FontVec::try_from_vec(data).with_context(|| format!("parse font {path}"))?;
        font.set_variation(b"wght", FONT_WEIGHT);
        return Ok(font);
    }
    Err(anyhow!(
        "no Touch Bar font found; install adwaita-sans-fonts ({})",
        FONT_PATHS.join(", ")
    ))
}

#[derive(Clone)]
pub(crate) enum Shape {
    Stroke(Path),
    Solid(Path),
    /// A crossing stroke that cuts a gap into the strokes below it.
    Slash(Path),
}

impl Shape {
    pub(crate) fn path(&self) -> &Path {
        match self {
            Self::Stroke(path) | Self::Solid(path) | Self::Slash(path) => path,
        }
    }

    fn pad(&self) -> f32 {
        match self {
            Self::Stroke(_) | Self::Slash(_) => ICON_STROKE / 2.0,
            Self::Solid(_) => 0.7,
        }
    }
}

fn icon_shapes(icon: Icon) -> Vec<Shape> {
    let mut shapes = Vec::new();
    let build = |build: &dyn Fn(&mut PathBuilder)| {
        let mut path = PathBuilder::new();
        build(&mut path);
        path.finish()
    };
    match icon {
        Icon::Brightness(up) => {
            let (core, inner, outer) = if up {
                (4.6, 8.2, 11.0)
            } else {
                (3.6, 7.0, 8.0)
            };
            if let Some(path) = build(&|path| {
                path.push_circle(0.0, 0.0, core);
                rays(path, 0.0, 0.0, inner, outer, 0.0, 360.0, 8);
            }) {
                shapes.push(Shape::Stroke(path));
            }
        }
        Icon::Keyboard(up) => {
            let (inner, outer) = if up { (7.5, 10.5) } else { (7.0, 8.0) };
            if let Some(path) = build(&|path| {
                arc(path, 0.0, 3.0, 4.2, 180.0, 360.0);
                path.close();
                rays(path, 0.0, 3.0, inner, outer, 180.0, 360.0, 5);
                path.move_to(-6.0, 8.0);
                path.line_to(6.0, 8.0);
            }) {
                shapes.push(Shape::Stroke(path));
            }
        }
        Icon::Microphone => {
            if let Some(path) = build(&|path| {
                path.push_path(&rounded_rect(-3.6, -11.0, 3.6, 2.5, 3.6));
                arc(path, 0.0, -2.0, 7.4, 0.0, 180.0);
                path.move_to(0.0, 5.4);
                path.line_to(0.0, 9.5);
            }) {
                shapes.push(Shape::Stroke(path));
            }
            if let Some(path) = build(&|path| {
                path.move_to(-8.5, -10.0);
                path.line_to(8.5, 9.0);
            }) {
                shapes.push(Shape::Slash(path));
            }
        }
        Icon::Previous | Icon::Next => {
            let side = if matches!(icon, Icon::Next) {
                1.0
            } else {
                -1.0
            };
            if let Some(path) = build(&|path| {
                for offset in [-9.0f32, 0.5] {
                    path.move_to(side * offset, -6.8);
                    path.line_to(side * (offset + 9.5), 0.0);
                    path.line_to(side * offset, 6.8);
                    path.close();
                }
                // The bar at the tips marks a track skip (|◀◀, ▶▶|).
                let (near, far) = (side * 11.2, side * 13.8);
                path.push_path(&rounded_rect(near.min(far), -6.8, near.max(far), 6.8, 0.6));
            }) {
                shapes.push(Shape::Solid(path));
            }
        }
        Icon::PlayPause => {
            if let Some(path) = build(&|path| {
                path.move_to(-11.0, -6.8);
                path.line_to(-1.5, 0.0);
                path.line_to(-11.0, 6.8);
                path.close();
                path.push_path(&rounded_rect(2.5, -6.8, 5.5, 6.8, 0.6));
                path.push_path(&rounded_rect(8.0, -6.8, 11.0, 6.8, 0.6));
            }) {
                shapes.push(Shape::Solid(path));
            }
        }
        Icon::Mute | Icon::Volume(_) => {
            if let Some(path) = build(&|path| {
                path.move_to(-10.0, -3.6);
                path.line_to(-6.0, -3.6);
                path.line_to(-0.8, -8.4);
                path.line_to(-0.8, 8.4);
                path.line_to(-6.0, 3.6);
                path.line_to(-10.0, 3.6);
                path.close();
            }) {
                shapes.push(Shape::Solid(path));
            }
            let waves: &[f32] = match icon {
                Icon::Volume(true) => &[4.6, 8.4, 12.2],
                Icon::Volume(false) => &[4.6],
                _ => &[],
            };
            if let Some(path) = build(&|path| {
                for radius in waves {
                    let sweep = 46.0 - radius * 1.2;
                    arc(path, 0.8, 0.0, *radius, -sweep, sweep);
                }
            }) {
                shapes.push(Shape::Stroke(path));
            }
            if matches!(icon, Icon::Mute)
                && let Some(path) = build(&|path| {
                    path.move_to(-11.0, -9.5);
                    path.line_to(6.0, 9.5);
                })
            {
                shapes.push(Shape::Slash(path));
            }
        }
    }
    shapes
}

/// Appends an open arc. Angles are in degrees, clockwise from +x.
fn arc(path: &mut PathBuilder, cx: f32, cy: f32, radius: f32, from: f32, to: f32) {
    let steps = ((to - from).abs() / 6.0).ceil().max(2.0) as usize;
    for step in 0..=steps {
        let angle = (from + (to - from) * step as f32 / steps as f32).to_radians();
        let (x, y) = (cx + radius * angle.cos(), cy + radius * angle.sin());
        if step == 0 {
            path.move_to(x, y);
        } else {
            path.line_to(x, y);
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn rays(
    path: &mut PathBuilder,
    cx: f32,
    cy: f32,
    inner: f32,
    outer: f32,
    from: f32,
    to: f32,
    count: usize,
) {
    let full = (to - from - 360.0).abs() < f32::EPSILON;
    let divisions = if full { count } else { count - 1 };
    for index in 0..count {
        let angle = (from + (to - from) * index as f32 / divisions as f32).to_radians();
        let (sin, cos) = angle.sin_cos();
        path.move_to(cx + inner * cos, cy + inner * sin);
        path.line_to(cx + outer * cos, cy + outer * sin);
    }
}

fn rounded_rect(left: f32, top: f32, right: f32, bottom: f32, radius: f32) -> Path {
    let radius = radius.min((right - left) / 2.0).min((bottom - top) / 2.0);
    let mut path = PathBuilder::new();
    // Cubic quarter circles with the usual 0.5523 control distance.
    let k = radius * (1.0 - 0.552_284_8);
    path.move_to(left + radius, top);
    path.line_to(right - radius, top);
    path.cubic_to(right - k, top, right, top + k, right, top + radius);
    path.line_to(right, bottom - radius);
    path.cubic_to(right, bottom - k, right - k, bottom, right - radius, bottom);
    path.line_to(left + radius, bottom);
    path.cubic_to(left + k, bottom, left, bottom - k, left, bottom - radius);
    path.line_to(left, top + radius);
    path.cubic_to(left, top + k, left + k, top, left + radius, top);
    path.close();
    path.finish()
        .expect("rounded rectangle has a non-empty outline")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cjk_and_armenian_come_from_fallback_fonts() {
        let mut fonts = Fonts::new(load_font().unwrap());
        for (character, fallback) in [('\u{65e5}', 1), ('\u{531}', 2)] {
            let (slot, id) = fonts.glyph(character);
            assert_eq!(slot, fallback, "{character}");
            assert_ne!(id.0, 0);
        }
        assert_eq!(fonts.glyph('a').0, 0);
    }

    #[test]
    fn themed_keys_are_filled_and_active_ones_take_the_accent() {
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        canvas.set_palette(Palette::load("macos"), 0x00dce6ff);
        let ctx = LayoutCtx { workspaces: 0b11, active_workspace: 2, ..LayoutCtx::default() };
        let layout = Layout::from_items(&[], &[ItemKind::Workspaces], 2008, true, &ctx);
        canvas.keys(&layout, None);
        let at = |canvas: &Canvas, index: usize| canvas.pixels[5 * 2008 + usize::from(layout.buttons[index].left) + 12];
        assert_eq!(at(&canvas, 0), 0x2c2c2e);
        assert_eq!(at(&canvas, 1), 0x0a84ff);
        canvas.set_level(50);
        canvas.keys(&layout, None);
        assert_eq!(at(&canvas, 0), 0x151516);
    }

    #[test]
    fn level_keys_fill_as_one_gauge_and_the_drop_replaces_the_lit_cell() {
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        canvas.set_palette(Palette::load("macos"), 0x00dce6ff);
        let layout = Layout::from_items(&[ItemKind::Brightness], &[], 2008, true, &LayoutCtx::default());
        let (down, up) = (layout.buttons[0], layout.buttons[1]);
        let at = |canvas: &Canvas, x: u16| canvas.pixels[5 * 2008 + usize::from(x)];
        canvas.levels = [None, Some(0.25), None, None];
        canvas.keys(&layout, None);
        assert_ne!(at(&canvas, down.left + 12), 0x2c2c2e, "filled");
        assert_eq!(at(&canvas, down.right - 12), 0x2c2c2e, "a quarter of the pair");
        assert_eq!(at(&canvas, up.left + 12), 0x2c2c2e);
        canvas.levels = [None, Some(1.0), None, None];
        canvas.keys(&layout, None);
        assert_ne!(at(&canvas, up.right - 12), 0x2c2c2e);

        let ctx = LayoutCtx { workspaces: 0b11, active_workspace: 2, ..LayoutCtx::default() };
        let cells = Layout::from_items(&[], &[ItemKind::Workspaces], 2008, true, &ctx);
        let first = cells.buttons[0];
        canvas.drop = Some((0.0, 1.0));
        canvas.keys(&cells, None);
        assert_eq!(at(&canvas, first.left + 12), 0x0a84ff);
        assert_eq!(at(&canvas, cells.buttons[1].left + 12), 0x2c2c2e);
    }

    #[test]
    fn outline_and_flat_keys_have_no_fill_until_lit() {
        let items = [ItemKind::Brightness];
        let layout = Layout::from_items(&items, &[], 2008, true, &LayoutCtx::default());
        let left = usize::from(layout.buttons[0].left);
        let mut palette = Palette::load("macos").unwrap();
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        for (style, border) in [(Style::Outline, 0x2c2c2e), (Style::Flat, 0)] {
            (palette.style, palette.radius) = (style, 0);
            canvas.set_palette(Some(palette), 0x00dce6ff);
            canvas.keys(&layout, None);
            assert_eq!(canvas.pixels[5 * 2008 + left + 12], 0, "{style:?} inside");
            // Complete border: the left edge and the top one, or neither.
            assert_eq!(canvas.pixels[30 * 2008 + left] != 0, border != 0, "{style:?}");
            assert_eq!(canvas.pixels[2008 + left + 12] != 0, border != 0, "{style:?}");
            canvas.keys(&layout, Some(0));
            assert_ne!(canvas.pixels[5 * 2008 + left + 12], 0, "{style:?} pressed");
        }
    }

    #[test]
    fn themed_function_keys_match_the_bar_whatever_the_key_style() {
        let layout = Layout::new(Mode::Function, 2008, false);
        let at = |canvas: &Canvas| canvas.pixels[5 * 2008 + usize::from(layout.buttons[3].left) + 12];
        for style in ['A', 'C'] {
            let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
            canvas.key_style = style;
            canvas.set_palette(Palette::load("macos"), 0x00dce6ff);
            canvas.keys(&layout, None);
            assert_eq!(at(&canvas), 0x2c2c2e);
        }
    }

    #[test]
    fn workspaces_draw_one_cell_each_without_overlap() {
        let items = [ItemKind::Workspaces, ItemKind::Clock];
        let ctx = LayoutCtx { workspaces: 0b10_0000_0101, active_workspace: 3, ..LayoutCtx::default() };
        let layout = Layout::from_items(&[], &items, 2170, true, &ctx);
        let cells: Vec<_> = layout.buttons.iter().take(3).map(|button| (button.action, button.on)).collect();
        assert_eq!(cells, [(Action::Workspace(1), false), (Action::Workspace(3), true), (Action::Workspace(10), false)]);
        assert!(layout.buttons.windows(2).all(|pair| pair[0].right < pair[1].left));
        assert_eq!(row_cols(&items, &[], &ctx), 5);
        assert_eq!(row_cols(&items, &[], &LayoutCtx::default()), 2);
    }

    #[test]
    fn workspace_block_is_four_cells_that_follow_the_active_one() {
        assert_eq!(workspace_window(3, 2, None), 0);
        assert_eq!(workspace_window(10, 0, None), 0);
        assert_eq!(workspace_window(10, 5, None), 4);
        assert_eq!(workspace_window(10, 9, None), 6);
        assert_eq!(workspace_window(10, 0, Some(5)), 5, "dragged away from the active one");
        assert_eq!(workspace_window(5, 0, Some(9)), 1);

        let zone = [ItemKind::Playback, ItemKind::Controls];
        let strip = [ItemKind::Volume, ItemKind::Workspaces, ItemKind::Clock];
        let layout = |mask, active| {
            let ctx = LayoutCtx { workspaces: mask, active_workspace: active, ..LayoutCtx::default() };
            Layout::from_items(&zone, &strip, 2008, true, &ctx)
        };
        let ids = |layout: &Layout| -> Vec<u8> {
            let of = |b: &Button| if let Action::Workspace(id) = b.action { Some(id) } else { None };
            layout.buttons.iter().filter_map(of).collect()
        };
        let (four, ten) = (layout(0xf, 1), layout(0x3ff, 7));
        assert_eq!(ids(&four), [1, 2, 3, 4]);
        assert_eq!(ids(&ten), [6, 7, 8, 9]);
        assert_eq!(four.workspaces.as_ref().unwrap().max_scroll(), 0);
        assert_eq!(ten.workspaces.as_ref().unwrap().max_scroll(), 6);
        // Nothing else moves between 4 and 10 of them, and nothing is left out.
        let others = |layout: &Layout| -> Vec<(u16, u16)> {
            let other = |b: &&Button| !matches!(b.action, Action::Workspace(_));
            layout.buttons.iter().filter(other).map(|b| (b.left, b.right)).collect()
        };
        assert_eq!(others(&four), others(&ten));
        assert!((0..zone.len()).all(|i| ten.buttons.iter().any(|b| b.action == Action::Item(i)) || i == 0));
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        canvas.keys(&ten, None);
        // Halfway through a cell, the strip stays inside the block.
        canvas.scroll = Some(2.5);
        canvas.keys(&ten, None);
        let block = ten.workspaces.as_ref().unwrap();
        let row = &canvas.pixels[30 * 2008..31 * 2008];
        assert!(row[usize::from(block.right)..usize::from(block.right) + 10].iter().all(|&p| p == 0));
    }

    #[test]
    fn workspaces_open_the_row_and_the_strip_stays_flush_right() {
        let ctx = LayoutCtx { workspaces: 0b111, active_workspace: 1, ..LayoutCtx::default() };
        let layout = Layout::from_placed(
            &[],
            &[],
            &[ItemKind::Clock, ItemKind::Workspaces],
            &[Slot { col: Some(12), span: Some(4) }, Slot { col: Some(21), span: None }],
            Some(11),
            2008,
            true,
            &ctx,
        );
        assert_eq!(layout.buttons[0].action, Action::Workspace(1));
        assert_eq!(layout.buttons[0].left, KEY_GAP);
        assert_eq!(layout.buttons.last().unwrap().right, 2008 - KEY_GAP);
    }

    #[test]
    fn same_keys_ignores_highlight_but_not_new_keys() {
        let row = |workspaces, active_workspace| {
            let ctx = LayoutCtx { workspaces, active_workspace, ..LayoutCtx::default() };
            Layout::from_items(&[], &[ItemKind::Workspaces], 2008, true, &ctx)
        };
        assert!(same_keys(&row(0b11, 1).buttons, &row(0b11, 2).buttons));
        assert!(!same_keys(&row(0b11, 1).buttons, &row(0b101, 1).buttons));
        assert!(!same_keys(&row(0b11, 1).buttons, &row(0b111, 1).buttons));
    }

    #[test]
    fn layouts_have_no_overlapping_buttons() {
        for mode in [Mode::Media, Mode::Function, Mode::Special] {
            let layout = Layout::new(mode, 2170, false);
            for pair in layout.buttons.windows(2) {
                assert!(pair[0].right < pair[1].left);
            }
        }
    }

    fn sample_layouts(ctx: &LayoutCtx) -> Vec<Layout> {
        let config = crate::layout::defaults();
        let mut zones: Vec<&[ItemKind]> = vec![&config.default[..]];
        zones.extend(config.profiles.iter().map(|p| &p.items[..]));
        zones
            .into_iter()
            .map(|zone| Layout::from_items(zone, &config.strip, 2008, true, ctx))
            .collect()
    }

    #[test]
    fn panel_hit_maps_x_to_part() {
        let zone = (100, 1000);
        let (l0, r0) = panel_slice(zone, 3, 0);
        let g0 = panel_geom(l0, r0);
        assert_eq!(panel_hit(zone, 3, f64::from(g0.icon.0 + 5.0)), Some((0, PanelPart::Icon)));
        assert_eq!(panel_hit(zone, 3, f64::from(g0.minus.0 + 1.0)), Some((0, PanelPart::Minus)));
        assert_eq!(panel_hit(zone, 3, f64::from(g0.value_cx)), Some((0, PanelPart::Value)));
        let (l2, r2) = panel_slice(zone, 3, 2);
        let g2 = panel_geom(l2, r2);
        assert_eq!(panel_hit(zone, 3, f64::from(g2.plus.1 - 1.0)), Some((2, PanelPart::Plus)));
        assert_eq!(panel_hit(zone, 3, 2000.0), None);
        assert!(panel_slice(zone, 3, 0).1 < panel_slice(zone, 3, 1).0);
    }

    #[test]
    fn items_layout_has_no_overlap_at_2008() {
        for player_active in [false, true] {
            let ctx = LayoutCtx {
                player_active,
                ..LayoutCtx::default()
            };
            for layout in sample_layouts(&ctx) {
                assert!(!layout.buttons.is_empty());
                for pair in layout.buttons.windows(2) {
                    assert!(pair[0].right < pair[1].left, "{} {}", pair[0].right, pair[1].left);
                }
                assert!(layout.buttons.last().unwrap().right <= 2008 - KEY_GAP);
            }
        }
    }

    #[test]
    fn slots_pin_items_to_grid_columns() {
        let items = [ItemKind::Screenshot, ItemKind::Screenshot, ItemKind::Screenshot];
        let slots = [
            Slot::default(),
            Slot { col: Some(4), span: Some(4) },
            // Overlaps the previous item, so it is pushed after it.
            Slot { col: Some(5), span: None },
        ];
        let layout = Layout::from_placed(&items, &slots, &[], &[], None, 2008, true, &LayoutCtx::default());
        let pitch = f32::from(2008 - 2 * KEY_GAP + KEY_GAP) / 24.0;
        let at = |index: usize| f32::from(layout.buttons[index].left);
        let width = |index: usize| f32::from(layout.buttons[index].right - layout.buttons[index].left);
        assert!((at(1) - at(0) - 4.0 * pitch).abs() <= 2.0, "{} {}", at(1), at(0));
        assert!((width(0) - (2.0 * pitch - f32::from(KEY_GAP))).abs() <= 2.0);
        assert!((width(1) - (4.0 * pitch - f32::from(KEY_GAP))).abs() <= 2.0);
        assert!((at(2) - at(1) - 4.0 * pitch).abs() <= 2.0);
        assert!(layout.buttons.windows(2).all(|pair| pair[0].right < pair[1].left));
    }

    #[test]
    fn strip_col_fixes_strip_start() {
        let strip = [ItemKind::Screenshot];
        let layout = Layout::from_placed(&[], &[], &strip, &[], Some(12), 2008, true, &LayoutCtx::default());
        let pitch = f32::from(2008 - 2 * KEY_GAP + KEY_GAP) / 24.0;
        let left = f32::from(layout.buttons[0].left);
        assert!((left - (f32::from(KEY_GAP) + 12.0 * pitch)).abs() <= 2.0, "{left}");
        assert!(layout.zone.1 < layout.buttons[0].left);
    }

    #[test]
    fn solid_style_colors_special_keys() {
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        canvas.key_style = 'C';
        let layout = Layout::new(Mode::Special, 2008, false);
        canvas.keys_with(&layout, None, None);
        let print = layout
            .buttons
            .iter()
            .find(|button| matches!(button.action, Action::Key(Key::Sysrq)))
            .unwrap();
        // Near the left edge, clear of the icon and label.
        let x = usize::from(print.left) + 4;
        let pixel = canvas.pixels[30 * usize::from(canvas.width) + x];
        let (r, g, b) = ((pixel >> 16) & 255, (pixel >> 8) & 255, pixel & 255);
        assert!(r != g || g != b, "{r} {g} {b}");
    }

    #[test]
    fn strip_is_right_aligned() {
        let config = crate::layout::defaults();
        let layout = Layout::from_items(&config.default, &config.strip, 2008, true, &LayoutCtx::default());
        assert_eq!(layout.buttons.last().unwrap().right, 2008 - KEY_GAP);
        assert!(matches!(
            layout.buttons.last().unwrap().glyph,
            Glyph::Widget(WidgetKind::Battery)
        ));
    }

    #[test]
    fn now_playing_collapses_without_player() {
        let config = crate::layout::defaults();
        let build = |player_active| {
            let ctx = LayoutCtx {
                player_active,
                ..LayoutCtx::default()
            };
            Layout::from_items(&config.default, &config.strip, 2008, true, &ctx)
        };
        let (off, on) = (build(false), build(true));
        // Now playing plus the three playback keys.
        assert_eq!(on.buttons.len(), off.buttons.len() + 4);

    }

    #[test]
    fn esc_and_row_edges_stay_put_across_modes() {
        let media = Layout::new(Mode::Media, 2170, false);
        let function = Layout::new(Mode::Function, 2170, false);
        let edges = |layout: &Layout| {
            let first = layout.buttons[0];
            let last = layout.buttons[layout.buttons.len() - 1];
            (first.left, first.right, layout.buttons[1].left, last.right)
        };
        assert_eq!(edges(&media), edges(&function));
        // The special row keeps esc and the right edge, and the media width.
        let special = Layout::new(Mode::Special, 2170, false);
        let (esc, last) = (
            special.buttons[0],
            special.buttons[special.buttons.len() - 1],
        );
        let media_last = media.buttons[media.buttons.len() - 1];
        assert_eq!(
            (esc.left, esc.right),
            (media.buttons[0].left, media.buttons[0].right)
        );
        assert_eq!(last.right, media_last.right);
        assert_eq!(last.right - last.left, media_last.right - media_last.left);
    }

    #[test]
    fn personal_keys_fill_only_the_free_space() {
        let labels = ["~", "|", "a", "b", "c", "d", "e"];
        let special = Layout::with_custom(Mode::Special, 2170, false, &labels);
        let custom: Vec<_> = special
            .buttons
            .iter()
            .filter(|button| matches!(button.action, Action::Custom(_)))
            .collect();
        assert_eq!(custom.len(), 4, "four keys fit between esc and print");
        assert_eq!(custom[0].action, Action::Custom(0));
        assert!(custom[0].left > special.buttons[0].right + GROUP_GAP - 1);
        for pair in special.buttons.windows(2) {
            assert!(pair[0].right < pair[1].left);
        }
    }

    #[test]
    fn touch_id_draws_only_near_the_sensor_and_label() {
        let mut canvas = Canvas::new(2170, 60, 0x00dce6ff).unwrap();
        canvas.touch_id(&TouchIdLook::default(), "waiting", 0.5, None, false);
        assert!(canvas.pixels.iter().any(|pixel| *pixel != 0));
        assert_eq!(canvas.pixels[0], 0);
    }

    #[test]
    fn every_touch_id_look_draws_every_state_near_the_sensor() {
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        for style in ['A', 'B', 'C', 'D', 'E', 'F'] {
            for state in super::TOUCH_ID_STATES {
                for motion in [0, 1, 2] {
                    let look = TouchIdLook { style, motion, ..TouchIdLook::default() };
                    canvas.touch_id(&look, state, 0.4, None, false);
                    let lit = |range: std::ops::Range<usize>| {
                        (0..60).any(|y| range.clone().any(|x| canvas.pixels[y * 2008 + x] != 0))
                    };
                    assert!(lit(1000..2008), "{style} {state}: nothing near the sensor");
                    // The left side stays dark except for full-bar floods and the thread.
                    if !matches!(style, 'D' | 'F') {
                        assert!(!lit(0..600), "{style} {state}: drew far from the sensor");
                    }
                }
            }
        }
    }

    #[test]
    fn custom_touch_id_text_replaces_the_language_text() {
        let mut canvas = Canvas::new(2008, 60, 0x00dce6ff).unwrap();
        let plain = TouchIdLook { style: 'E', ..TouchIdLook::default() };
        canvas.touch_id(&plain, "waiting", 0.0, None, false);
        let default_lit = canvas.pixels.iter().filter(|p| **p != 0).count();
        let mut short = plain.clone();
        short.texts[0] = "Hi".into();
        canvas.touch_id(&short, "waiting", 0.0, None, false);
        assert!(canvas.pixels.iter().filter(|p| **p != 0).count() < default_lit);
    }

    /// Renders both layers and the Touch ID prompt for design review:
    /// `KAIT2EN_TOUCHBAR_PREVIEW=/tmp/tb cargo test preview -- --ignored`
    #[test]
    #[ignore]
    fn preview() {
        let dir = std::env::var("KAIT2EN_TOUCHBAR_PREVIEW").unwrap_or_else(|_| ".".into());
        let mut canvas = Canvas::new(2170, 60, 0x00dce6ff).unwrap();
        let save = |name: &str, canvas: &Canvas| {
            let mut ppm = format!("P6 {} {} 255\n", canvas.width, canvas.height).into_bytes();
            for pixel in &canvas.pixels {
                ppm.extend([(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]);
            }
            fs::write(format!("{dir}/{name}.ppm"), ppm).unwrap();
        };
        canvas.keys(&Layout::new(Mode::Media, 2170, false), None);
        save("media", &canvas);
        let mut strip = crate::layout::defaults().strip;
        strip.splice(0..0, [ItemKind::Cpu, ItemKind::Memory, ItemKind::Temperature, ItemKind::Fan, ItemKind::Network]);
        let data = WidgetData {
            clock: "19:07".into(),
            battery: Some((66, false)),
            cpu: Some(12),
            memory: Some(45),
            temp_c: Some(58),
            fan_rpm: Some(2807),
            net: Some((1_258_291, 81_920)),
            ..WidgetData::default()
        };
        let layout = Layout::from_items(&crate::layout::defaults().default, &strip, 2170, true, &LayoutCtx::default());
        canvas.keys_with(&layout, None, Some(&data));
        save("plus-widgets", &canvas);
        let ctx = LayoutCtx {
            player_active: true,
            ..LayoutCtx::default()
        };
        let layout = Layout::from_items(&crate::layout::defaults().default, &crate::layout::defaults().strip, 2170, true, &ctx);
        let data = WidgetData {
            clock: "19:07".into(),
            battery: Some((66, false)),
            now_playing: Some(NowPlayingView {
                art: Some((0..52 * 52).map(|i| ((i % 52) * 5) as u8).collect()),
                line: "Slipknot - Duality".into(),
                fraction: 0.4,
                bars: Some([4, 12, 7, 15, 9, 5, 13, 8, 11]),
            }),
            ..WidgetData::default()
        };
        canvas.keys_with(&layout, None, Some(&data));
        save("plus-nowplaying", &canvas);
        let config = crate::layout::defaults();
        for (name, zone) in [
            ("plus-default", &config.default[..]),
            ("plus-firefox", &config.profiles[0].items[..]),
            ("plus-files", &config.profiles[2].items[..]),
        ] {
            let ctx = LayoutCtx {
                player_active: true,
                ..LayoutCtx::default()
            };
            canvas.keys(&Layout::from_items(zone, &config.strip, 2170, true, &ctx), None);
            save(name, &canvas);
        }
        canvas.keys(&Layout::new(Mode::Function, 2170, false), None);
        save("function", &canvas);
        canvas.keys(
            &Layout::with_custom(Mode::Special, 2170, false, &["~", "|", "term"]),
            None,
        );
        save("special", &canvas);
        canvas.touch_id(&TouchIdLook::default(), "waiting", 0.0, None, false);
        save("touchid", &canvas);
        canvas.touch_id(&TouchIdLook::default(), "waiting", 1.0, None, false);
        save("touchid-nudged", &canvas);
        let media = Layout::new(Mode::Media, 2170, false);
        let keys = TrackLayout {
            prev: (media.buttons[1].left, media.buttons[1].right),
            next: (2170 - media.buttons[1].right, 2170 - media.buttons[1].left),
        };
        canvas.track("Slipknot", "Duality", 100, None, keys, None);
        save("track", &canvas);
        canvas.track(
            "Slipknot",
            "Duality",
            100,
            None,
            keys,
            Some((media.buttons[0], 100)),
        );
        save("track-esc", &canvas);
        canvas.track(
            "Heino",
            "Blau blüht der Enzian (Live aus der Festhalle mit Orchester und sehr langem Titel, der gekürzt werden muss, weil er sonst nicht passt)",
            60,
            Some(true),
            keys,
            None,
        );
        save("track-long", &canvas);
        canvas.touch_id(&TouchIdLook::default(), "retry", 0.0, None, false);
        save("touchid-retry", &canvas);
        canvas.level(LevelKind::Volume, Some(45), false, (560.0, 640.0), 1.0, 100);
        save("volume", &canvas);
        canvas.level(
            LevelKind::Brightness,
            Some(80),
            false,
            (1620.0, 1780.0),
            0.0,
            100,
        );
        save("brightness", &canvas);
        canvas.level(
            LevelKind::Volume,
            Some(45),
            false,
            (1000.0, 1100.0),
            0.3,
            100,
        );
        save("volume-crossfade", &canvas);
    }
}
