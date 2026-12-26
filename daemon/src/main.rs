// SPDX-License-Identifier: GPL-3.0-or-later

mod activity;
mod anim;
mod backlight;
mod art;
mod auto;
mod calendar;
mod config;
mod display;
mod events;
mod gesture;
mod haptic;
mod i18n;
mod island;
mod kbdlight;
mod keyboard;
mod keys;
mod layout;
mod levels;
mod apps;
mod lucide;
mod atspi;
mod mpris;
mod notify;
mod policy;
mod power;
mod hilda;
mod hypr;
mod pomodoro;
mod renderer;
mod theme;
mod screensaver;
mod sense;
mod shell;
mod toggles;
mod touchid;
mod upower;
mod usb;
mod weather;
mod widgets;

use std::{
    collections::HashMap,
    fs::{File, OpenOptions},
    io::Read,
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{fs::OpenOptionsExt, net::UnixStream},
    },
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    },
    time::{Duration, Instant},
};

use anyhow::{Context, Result};
use input::{
    Device as InputDevice, DeviceCapability, Libinput, LibinputInterface, SendEventsMode,
    event::{
        DeviceEvent, Event, EventTrait,
        keyboard::{KeyState, KeyboardEvent, KeyboardEventTrait},
        touch::{TouchEvent, TouchEventPosition, TouchEventSlot},
    },
};
use input_linux::Key;
use libc::{O_ACCMODE, O_RDONLY, O_RDWR, O_WRONLY, pollfd};

use backlight::Backlight;
use config::{Config, state_path};
use display::Display;
use gesture::{Scroll, Swipe, SwipeKind};
use haptic::Haptic;
use keyboard::VirtualKeyboard;
use keys::{CustomAction, CustomKey};
use layout::{ItemKind, KeySpec, LayoutConfig, Slot};
use anim::{Animator, Ripple};
use levels::{Level, Reader as LevelReader};
use mpris::{Mpris, Track};
use policy::{Mode, PersistentState, TimeoutLearner};
use power::Profile;
use renderer::{Action, Canvas, Layout, LayoutCtx, LevelKind, TrackLayout};
use touchid::TouchIdState;
use widgets::WidgetData;

/// How long the esc key stays lit after it was used on the dark bar, so even
/// a quick tap is visible.
const ESC_LINGER_MS: u64 = 150;
/// Swipe feedback stays a little after the fingers lift to show the result.
const LEVEL_LINGER_MS: u64 = 700;
const LEVEL_FADE_MS: u64 = 350;
const LEVEL_FRAME_MS: u64 = 33;
const ACTIVITY_FADE_MS: u64 = 700;
const ACTIVITY_FRAME_MS: u64 = 33;
/// The desktop applies a volume or brightness key asynchronously, so the
/// value is read back repeatedly for a short while after each step.
const LEVEL_POLL_MS: u64 = 50;
const LEVEL_POLL_WINDOW_MS: u64 = 600;
/// Deja terminar al hilo `level-writer` antes de releer volumen y teclado.
const PANEL_REREAD_MS: u64 = 300;
/// The level feedback crossfades to the other side of the fingers once
/// they pass the middle of the bar by this much.
const LEVEL_SIDE_HYSTERESIS_PX: f64 = 60.0;
const LEVEL_SIDE_FADE_MS: u64 = 700;
/// Switching rows move far enough to read as a swipe across the bar.
const LAYER_SLIDE_PX: f32 = 190.0;
/// Switching rows take 195 ms.
const LAYER_FADE_MS: u64 = 195;
const VIVID_FADE_MS: u64 = 260;
const LAYER_FRAME_MS: u64 = 20;
/// Track overlay timeline: fade in, hold, fade out.
const TRACK_FADE_MS: u64 = 700;
const TRACK_HOLD_MS: u64 = 5_000;
/// About 30 fps while the overlay fades.
const TRACK_FRAME_MS: u64 = 33;
/// Frame time of the now playing visualizer.
const VISUALIZER_FRAME_MS: u64 = 100;
const BALANCED_VISUALIZER_FRAME_MS: u64 = 500;
/// Terminals paste with Ctrl+Shift+V.
const TERMINALS: [&str; 3] = ["org.gnome.Ptyxis.desktop", "com.mitchellh.ghostty.desktop", "kitty.desktop"];
/// With the screen dark, a touch lights the bar for this long without touches.
const SCREEN_OFF_AWAKE_MS: u64 = 120_000;
/// Notification card: slide in, hold, slide out; a newer one swaps in.
const NOTICE_ENTER_MS: u64 = 240;
const NOTICE_EXIT_MS: u64 = 180;
const NOTICE_SWAP_MS: u64 = 160;
/// While the card holds, the bar under it needs a frame this often.
const NOTICE_HOLD_FRAME_MS: u64 = 100;
/// A notice kept for later is dropped after this long, and rechecked this often.
const PENDING_CARD_MS: u64 = 30_000;
const PENDING_CARD_POLL_MS: u64 = 500;
/// Holding previous/next this long from touch-down starts seeking.
/// The Touch ID arrow swings towards the sensor once per period, at about
/// 30 fps.
const PROMPT_PERIOD_MS: u64 = 1_800;
const PROMPT_FRAME_MS: u64 = 33;
const MEDIA_HOLD_MS: u64 = 450;
const CAFFEINE_HOLD_MS: u64 = 3000;
/// A tap on the finger each second tells that the hold is counting.
const CAFFEINE_PULSE_MS: u64 = 1000;
/// The fill of the key redraws this often while held.
const CAFFEINE_FRAME_MS: u64 = 50;
const CLOSE_HOLD_MS: u64 = 1_500;
/// The island comes in, then moves slowly while something is going on.
const ISLAND_ENTER_MS: u64 = 240;
/// Frame and period of a pulse, which runs only for a moment after arriving:
/// an activity can last for hours.
const ISLAND_PULSE_MS: (u64, u64) = (200, 1_600);
const ISLAND_PULSING_MS: u64 = 5_000;
const SEEK_INTERVAL_MS: u64 = 250;
/// Seek steps grow after this long, so long distances stay quick.
const SEEK_FAST_AFTER_MS: u64 = 1_500;
const SEEK_STEP: Duration = Duration::from_secs(5);
const SEEK_FAST_STEP: Duration = Duration::from_secs(15);

static STOP: AtomicBool = AtomicBool::new(false);
/// Write end of the pipe SIGUSR1 wakes the main loop with.
static DUMP_FD: AtomicI32 = AtomicI32::new(-1);

extern "C" fn request_dump(_: libc::c_int) {
    // `write` is async-signal-safe; the signal may land on any thread.
    unsafe { libc::write(DUMP_FD.load(Ordering::Relaxed), [1u8].as_ptr().cast(), 1) };
}

extern "C" fn stop(_: i32) {
    STOP.store(true, Ordering::Relaxed);
}

struct Interface;

impl LibinputInterface for Interface {
    fn open_restricted(&mut self, path: &Path, flags: i32) -> std::result::Result<OwnedFd, i32> {
        let mode = flags & O_ACCMODE;
        OpenOptions::new()
            .custom_flags(flags)
            .read(mode == O_RDONLY || mode == O_RDWR)
            .write(mode == O_WRONLY || mode == O_RDWR)
            .open(path)
            .map(Into::into)
            .map_err(|error| error.raw_os_error().unwrap_or(libc::EIO))
    }

    fn close_restricted(&mut self, fd: OwnedFd) {
        drop(File::from(fd));
    }
}

#[derive(Clone, Copy, Debug)]
enum Contact {
    Wake,
    Button(usize),
    TouchIdEsc(usize),
    Cancelled,
    /// First finger, waiting whether a second one turns this into a swipe.
    Pending,
    Swipe,
    /// Esc held on the dark bar. The bar stays dark.
    DarkEsc,
    /// Previous/next held: a tap on release, seeking once held long enough.
    MediaHold(usize),
    /// A finger on the now playing widget: a tap pauses, a drag seeks.
    Scrub(usize),
    /// A finger on slider `n` of the open controls panel.
    Panel(usize),
    /// A finger on a cell of a workspace block with more of them than it
    /// shows: a tap focuses it, a drag scrolls the block.
    Workspaces(usize, Scroll),
    /// Dedo sobre la tarjeta: toque abre la app, deslizar la descarta.
    NoticeTouch { start_x: f64, x: f64 },
    /// Volumen o brillo mantenido: toque al soltar; tras `hold_slider_ms`
    /// repite ±1 %.
    LevelHold(usize),
    /// Pomodoro key: a tap pauses or starts, a long hold resets. Holds the
    /// touch time.
    PomoHold(usize, u64),
    /// Caffeine or close window key: acts only once held, so a stray touch
    /// never does.
    CaffeineHold,
    /// A key of the track overlay on the dark bar; `true` is next.
    TrackKey(bool),
}

/// Crossfade from the previous row to the current one.
struct LayerFade {
    /// The frame that was on screen when the switch started.
    from: Vec<u32>,
    start_ms: u64,
    next_ms: u64,
    /// `1` when the new row comes in from the right, `-1` from the left.
    direction: i32,
    /// Everything left of this column (esc) stays in place.
    clip_left: usize,
    /// Everything from this column on (control strip) stays in place too.
    clip_right: usize,
    /// A swipe switched the row: a firm click confirms it once the new row
    /// has settled.
    confirm: bool,
}

/// "Artist – Title" shown on the dark bar when a new track starts.
struct TrackToast {
    track: Track,
    /// Origin of the fade in / hold / fade out timeline.
    start_ms: u64,
    next_ms: Option<u64>,
    layout: TrackLayout,
    pressed: Option<bool>,
    /// A notification or timer message: no skip keys.
    notice: bool,
    /// The card of a notification, and the one it replaced with when.
    card: Option<renderer::NoticeCard>,
    replaced: Option<(renderer::NoticeCard, u64)>,
    /// Ms que la tarjeta queda quieta antes de salir.
    hold_ms: u64,
}

struct BacklightFade {
    start_ms: u64,
    next_ms: u64,
    from: u32,
    to: u32,
}

struct EscapeFade {
    start_ms: u64,
    next_ms: u64,
    from: f32,
    to: f32,
}

/// Previous/next under a finger. Released early it skips the track, held
/// past `MEDIA_HOLD_MS` it seeks in steps until released.
/// The open controls panel: one slider per configured control.
struct Panel {
    levels: [Option<u32>; 3],
    /// The sound is muted: the volume icon shows it and taps flip it.
    muted: bool,
    repeat: Option<PanelRepeat>,
    until_ms: u64,
    /// Relectura del brillo real tras pulsar las teclas del sistema.
    /// Relectura de volumen y teclado tras soltar −/+.
    reread_ms: Option<u64>,
}

/// Botón −/+ del panel mantenido: repite ±1 % acelerando.
struct PanelRepeat {
    slider: usize,
    part: renderer::PanelPart,
    delta: i32,
    start_ms: u64,
    next_ms: u64,
    stop_felt: bool,
}

struct LevelHold {
    slot: u32,
    control: layout::Control,
    delta: i32,
    due_ms: u64,
    start_ms: Option<u64>,
    level: Option<u32>,
    stop_felt: bool,
}

/// Held keys that open a slider instead of repeating.
const TRANSIENT_IDLE_MS: u64 = 10_000;

fn close_key() -> ItemKind {
    ItemKind::Transient(layout::TransientKey {
        glyph: layout::TransientGlyph::Icon("x"),
        action: layout::TransientAction::Close,
    })
}

/// Running apps shown by the apps button, most recent first.
struct Switcher {
    apps: shell::AppList,
}

/// One icon per running app; a touch focuses its latest window.
/// What a tap on an info widget opens: DMS panels on Hyprland, GNOME apps otherwise.
fn shortcut_command(kind: &ItemKind, hyprland: bool) -> &'static str {
    match (kind, hyprland) {
        (ItemKind::Clock, false) => "gnome-clocks",
        (ItemKind::Weather, false) => "gnome-weather",
        (ItemKind::NextEvent, false) => "gnome-calendar",
        (ItemKind::Battery, false) => "gnome-control-center power",
        (_, false) => "gnome-system-monitor",
        (ItemKind::Clock | ItemKind::NextEvent, true) => "dms ipc call dash toggle \"\"",
        (ItemKind::Weather, true) => "dms ipc call dash toggle weather",
        (ItemKind::Battery, true) => "dms ipc call control-center toggle",
        (_, true) => "dms ipc call processlist focusOrToggle",
    }
}

fn switcher_row(switcher: &Switcher) -> Vec<ItemKind> {
    let key = |glyph, action| ItemKind::Transient(layout::TransientKey { glyph, action });
    switcher
        .apps
        .iter()
        .enumerate()
        .take(SWITCHER_APPS)
        .map(|(index, (id, name, _))| {
            let glyph = match apps::icon_path(id) {
                Some(path) => layout::TransientGlyph::App(layout::intern(&path.to_string_lossy()), false),
                None => {
                    let initial: String = fold_ascii(name).chars().take(1).collect::<String>().to_uppercase();
                    layout::TransientGlyph::Tone(layout::intern(&initial), layout::DialogTone::Neutral)
                }
            };
            key(glyph, layout::TransientAction::SwitchApp(index))
        })
        .chain(std::iter::once(close_key()))
        .collect()
}

/// Widest the app icons go.
const SWITCHER_APPS: usize = 10;

/// A dialog keeps its row until the app closes it.
const DIALOG_HOLD_MS: u64 = 3_600_000;

/// The title and one key per button of a dialog.
fn dialog_row(title: &str, labels: &[&str]) -> Vec<ItemKind> {
    let key = |text: &str, tone, action| {
        ItemKind::Transient(layout::TransientKey {
            glyph: layout::TransientGlyph::Tone(layout::intern(&ascii_label(text)), tone),
            action,
        })
    };
    let mut items = Vec::new();
    if !title.is_empty() {
        items.push(key(title, layout::DialogTone::Title, layout::TransientAction::Label));
    }
    for (index, label) in labels.iter().enumerate() {
        let tone = dialog_tone(label, index + 1 == labels.len());
        items.push(key(label, tone, layout::TransientAction::Dialog(index)));
    }
    items
}

/// Color role of a dialog button by its wording: the dialog's own style is
/// not exposed over AT-SPI. Destructive words are red, dismissals neutral, and
/// the last other button is the accent.
fn dialog_tone(label: &str, last: bool) -> layout::DialogTone {
    use layout::DialogTone::{Accent, Danger, Neutral};
    let text = ascii_label(label).to_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| text.starts_with(word));
    if has(&[
        "close", "delete", "quit", "discard", "remove", "erase", "terminate", "exit", "log out", "sign out",
        "shut", "restart", "reboot", "cerrar", "eliminar", "borrar", "salir", "descartar", "quitar",
        "terminar", "apagar", "reiniciar",
    ]) {
        Danger
    } else if text == "no" || has(&["cancel", "not now", "later", "dismiss", "mas tarde", "ahora no", "back", "volver"]) {
        Neutral
    } else if last {
        Accent
    } else {
        Neutral
    }
}

/// `text` en una línea: caracteres de control como espacios, sin bordes.
/// Conserva tildes; nunca vacío si había texto.
fn one_line(text: &str) -> String {
    let line: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let line = line.trim();
    if line.is_empty() && !text.trim().is_empty() { "-".to_owned() } else { line.to_owned() }
}

/// `text` as plain ASCII on one line: accents folded, control characters
/// turned into spaces, anything else non-ASCII dropped. Text that has only
/// such characters becomes `-`, never an empty label.
fn fold_ascii(text: &str) -> String {
    let mut out = String::new();
    for c in text.chars() {
        match c {
            'á' | 'à' | 'ä' | 'â' => out.push('a'),
            'é' | 'è' | 'ë' | 'ê' => out.push('e'),
            'í' | 'ì' | 'ï' | 'î' => out.push('i'),
            'ó' | 'ò' | 'ö' | 'ô' => out.push('o'),
            'ú' | 'ù' | 'ü' | 'û' => out.push('u'),
            'ñ' => out.push('n'),
            'ç' => out.push('c'),
            'Á' | 'À' | 'Ä' | 'Â' => out.push('A'),
            'É' | 'È' | 'Ë' | 'Ê' => out.push('E'),
            'Í' | 'Ì' | 'Ï' | 'Î' => out.push('I'),
            'Ó' | 'Ò' | 'Ö' | 'Ô' => out.push('O'),
            'Ú' | 'Ù' | 'Ü' | 'Û' => out.push('U'),
            'Ñ' => out.push('N'),
            'Ç' => out.push('C'),
            'ß' => out.push_str("ss"),
            c if c.is_control() => out.push(' '),
            c if c.is_ascii() => out.push(c),
            _ => {}
        }
    }
    let out = out.trim();
    if out.is_empty() && !text.trim().is_empty() { "-".to_owned() } else { out.to_owned() }
}

/// Notification bodies may carry `<b>`-style markup and entities. A `<` that
/// does not open a tag stays as text.
fn strip_markup(text: &str) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(open) = rest.find('<') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let starts_tag = after.starts_with(|c: char| c.is_ascii_alphabetic() || c == '/');
        match (after.find('>'), after.find('<')) {
            (Some(close), next) if starts_tag && next.is_none_or(|next| close < next) => rest = &after[close + 1..],
            _ => {
                out.push('<');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    // `&amp;` last, so `&amp;lt;` stays `&lt;`.
    out.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&amp;", "&")
}

/// A label of at most 12 ASCII characters for a key.
fn ascii_label(text: &str) -> String {
    let label: String = fold_ascii(text).chars().take(12).collect();
    let label = label.trim().to_owned();
    if label.is_empty() { "-".into() } else { label }
}

/// A row that temporarily replaces the app zone.
struct Transient {
    items: Vec<ItemKind>,
    until_ms: u64,
    /// The window list and page, while the windows row is open.
    windows: Option<(shell::WindowList, usize)>,
}

/// Teclas que, mantenidas, repiten ±1 % del nivel.
fn hold_control(action: Action) -> Option<(layout::Control, i32)> {
    match action {
        Action::Key(Key::VolumeUp) => Some((layout::Control::Volume, 1)),
        Action::Key(Key::VolumeDown) => Some((layout::Control::Volume, -1)),
        Action::Key(Key::BrightnessUp) => Some((layout::Control::Brightness, 1)),
        Action::Key(Key::BrightnessDown) => Some((layout::Control::Brightness, -1)),
        _ => None,
    }
}

struct Scrub {
    start_x: f64,
    x: f64,
}

struct MediaHold {
    forward: bool,
    next_ms: u64,
    seeking_since: Option<u64>,
    player: Option<String>,
}

/// A first touch held back for `two_finger_window_ms`. On the dark bar it
/// becomes a wake, on the lit bar a key press, unless a second finger joins.
#[derive(Clone, Copy, Debug)]
struct PendingTouch {
    slot: u32,
    deadline_ms: u64,
    dark: bool,
    button: Option<usize>,
    /// Where the finger landed.
    x: f64,
}

struct Runtime {
    config: Config,
    state: PersistentState,
    state_path: std::path::PathBuf,
    learner: TimeoutLearner,
    started: Instant,
    visible: bool,
    touch_id: TouchIdState,
    deadline_ms: Option<u64>,
    fn_down_ms: Option<u64>,
    fn_toggled: bool,
    contacts: HashMap<u32, Contact>,
    positions: HashMap<u32, f64>,
    pending: Option<PendingTouch>,
    swipe: Option<Swipe>,
    /// The dark bar currently lights only the esc key.
    overlay_shown: bool,
    overlay_hide_ms: Option<u64>,
    /// Level feedback while a dark-bar swipe runs.
    level_kind: Option<LevelKind>,
    level: Level,
    /// Leftmost and rightmost finger the feedback was last placed against.
    level_fingers: (f64, f64),
    /// How much of the feedback shows right of the fingers, moving towards
    /// `level_right_target` for the crossfade.
    level_right: f32,
    level_right_target: bool,
    level_right_ms: u64,
    level_poll_ms: Option<u64>,
    level_poll_until_ms: u64,
    /// The level feedback changed and is drawn once the pending input is
    /// processed, so a burst of touch events costs one frame.
    level_dirty: bool,
    level_fade_start_ms: Option<u64>,
    level_frame_ms: Option<u64>,
    /// This swipe has sent a key, so a level at 0 or 100 was reached by it.
    level_stepped: bool,
    /// The stop the level sits at was already felt as a firm click.
    level_stop_felt: bool,
    /// OLED care: dim after idle, and move the picture one pixel now and then.
    dim_deadline_ms: Option<u64>,
    /// Idle period after which the whole bar goes dark (a touch wakes it).
    off_deadline_ms: Option<u64>,
    dimmed: bool,
    shift_index: usize,
    shift_next_ms: Option<u64>,
    activity_deadline_ms: Option<u64>,
    activity_dimmed: bool,
    /// Only one idle dimmer may drive the keyboard light, see
    /// `system_dimmer_active`.
    dims_keyboard: bool,
    activity_restore_brightness: Option<u32>,
    activity_max_brightness: Option<u32>,
    activity_esc_shown: bool,
    activity_current_brightness: Option<u32>,
    backlight_fade: Option<BacklightFade>,
    escape_opacity: f32,
    escape_fade: Option<EscapeFade>,
    /// Last values seen per kind, shown until a fresh read arrives.
    level_cache: [Level; 2],
    level_reader: LevelReader,
    level_wake: UnixStream,
    key_level: u32,
    media_hold: Option<MediaHold>,
    mpris: Mpris,
    toast: Option<TrackToast>,
    /// The screen is locked, or the monitors are off.
    locked: bool,
    monitors_on: bool,
    layer_fade: Option<LayerFade>,
    /// The blended frame while a crossfade runs.
    blended: Vec<u32>,
    touches_armed: bool,
    active_button: Option<usize>,
    layout: Layout,
    canvas: Canvas,
    display: Display,
    backlight: Backlight,
    keyboard: VirtualKeyboard,
    haptic: Haptic,
    physical_escape: bool,
    /// Personal keys from keys.toml, shown in the special row.
    custom_keys: Vec<CustomKey>,
    custom_labels: Vec<&'static str>,
    /// Configured media row (layout.toml) and the app that has the focus.
    plus: LayoutConfig,
    focus_app: String,
    /// Items of the visible media row: app zone, then control strip.
    items: Vec<ItemKind>,
    layout_ctx: LayoutCtx,
    widgets: WidgetData,
    events: Vec<calendar::Event>,
    bus: Option<events::Bus>,
    panel: Option<Panel>,
    panel_zone: (u16, u16),
    recent_notices: std::collections::VecDeque<(String, String, u64)>,
    /// A notice kept while Touch ID or a slider has the bar, and when it expires.
    pending_card: Option<(renderer::NoticeCard, u64)>,
    pending_card_ms: Option<u64>,
    transient: Option<Transient>,
    /// Dialog of the focused window shown as the bar's row, and the switch
    /// that lets its poller run while the bar is lit.
    switcher: Option<Switcher>,
    /// The apps button was pressed and the list is on its way.
    switch_wanted: bool,
        dialog: Option<atspi::Dialog>,
    dialog_poll: Arc<AtomicBool>,
    suggest: Option<Vec<ItemKind>>,
    pomodoro: pomodoro::Pomodoro,
    pomo_next_ms: Option<u64>,
    windows_missing_until_ms: Option<u64>,
    level_hold: Option<LevelHold>,
    /// Finger held on a key that needs holding: slot, key index, touch time and the
    /// next frame of the progress bar and the second last pulsed.
    caffeine_due: Option<(u32, usize, u64, u64, u8)>,
    /// The level overlay covers the lit bar.
    slider_shown: bool,
    player: Option<mpris::PlayerInfo>,
    /// Position at `position_at_ms`; interpolated while playing.
    position_us: i64,
    position_at_ms: u64,
    position_read_ms: u64,
    art: Option<(String, Vec<u8>)>,
    scrub: Option<Scrub>,
    np_next_ms: Option<u64>,
    viz: [u8; 9],
    viz_seed: u32,
    theme_mtime: Option<std::time::SystemTime>,
    toggles_next_ms: Option<u64>,
    sampler: widgets::Sampler,
    widgets_next_ms: Option<u64>,
    clock_next_ms: Option<u64>,
    animation_start_ms: u64,
    next_animation_ms: Option<u64>,
    anim: Animator,
    island: island::Island,
    /// What the island of the current row shows, and since when.
    island_view: Option<island::View>,
    island_since_ms: u64,
    island_next_ms: Option<u64>,
    /// Volume, brightness and keyboard light as last learned, for the fill of
    /// their keys. `None` after sending a key whose result is not read back.
    known_levels: [Option<u32>; 3],
    /// The next redraw shows a change that happened unseen: no animation.
    snap: bool,
    /// Where the finger holds the workspace block while it drags it.
    workspace_drag: Option<f32>,
    /// The power profile in force.
    profile: Profile,
    discharging: bool,
}

impl Runtime {
    fn new(config: Config, state: PersistentState) -> Result<Self> {
        let mut display = Display::open()?;
        let (width, height) = display.dimensions();
        let canvas = new_canvas(&config, width, height)?;
        display.present(&canvas.pixels, width, height)?;
        let mut backlight = Backlight::open()?;
        backlight.set(0)?;
        let physical_escape = has_physical_escape();
        let custom_keys = keys::load();
        let custom_labels: Vec<&'static str> = custom_keys.iter().map(|key| key.icon.unwrap_or(key.label)).collect();
        let plus = layout::load();
        let (work_min, break_min) = (plus.work_min, plus.break_min);
        let configured = plus
            .default
            .iter()
            .chain(&plus.strip)
            .chain(plus.profiles.iter().flat_map(|profile| &profile.items));
        let custom_codes: Vec<Key> = custom_keys
            .iter()
            .flat_map(|key| key.keys().iter().copied())
            .chain(auto::send_keys())
            .chain(configured.flat_map(|item| match item {
                ItemKind::Key(KeySpec {
                    action: CustomAction::Send(keys),
                    ..
                }) => keys.clone(),
                _ => Vec::new(),
            }))
            .collect();
        let layout = Layout::with_custom(state.mode, width, physical_escape, &custom_labels);
        let haptic = Haptic::open(config.haptic_feedback, config.haptic_touch_up);
        let (level_reader, level_wake) = LevelReader::spawn()?;
        level_wake.set_nonblocking(true)?;
        let dims_keyboard = config.activity_backlight && !system_dimmer_active();
        let initial_keyboard_brightness = dims_keyboard
            .then(|| kbdlight::brightness().ok())
            .flatten();
        let activity_restore_brightness =
            initial_keyboard_brightness.filter(|brightness| *brightness > 0);
        let activity_dimmed = dims_keyboard && initial_keyboard_brightness == Some(0);
        let activity_deadline_ms = config
            .activity_backlight
            .then_some(config.activity_timeout_ms);
        let theme_mtime = theme::modified(&config.theme);
        let pixel_shift_first_ms = config
            .pixel_shift
            .then_some(config.pixel_shift_interval_ms);
        Ok(Self {
            config,
            state,
            state_path: state_path(),
            learner: TimeoutLearner::new(),
            started: Instant::now(),
            visible: false,
            touch_id: TouchIdState::Idle,
            deadline_ms: None,
            fn_down_ms: None,
            fn_toggled: false,
            contacts: HashMap::new(),
            positions: HashMap::new(),
            pending: None,
            swipe: None,
            overlay_shown: false,
            overlay_hide_ms: None,
            level_kind: None,
            level: Level::default(),
            level_fingers: (0.0, 0.0),
            level_right: 1.0,
            level_right_target: true,
            level_right_ms: 0,
            level_poll_ms: None,
            level_poll_until_ms: 0,
            level_dirty: false,
            level_fade_start_ms: None,
            level_frame_ms: None,
            level_stepped: false,
            level_stop_felt: false,
            activity_deadline_ms,
            activity_dimmed,
            dims_keyboard,
            activity_restore_brightness,
            activity_max_brightness: None,
            activity_esc_shown: false,
            activity_current_brightness: initial_keyboard_brightness,
            backlight_fade: None,
            escape_opacity: 0.0,
            escape_fade: None,
            dim_deadline_ms: None,
            off_deadline_ms: None,
            dimmed: false,
            shift_index: 0,
            shift_next_ms: pixel_shift_first_ms,
            level_cache: [Level::default(); 2],
            level_reader,
            level_wake,
            key_level: 100,
            media_hold: None,
            mpris: Mpris::default(),
            toast: None,
            locked: false,
            monitors_on: true,
            layer_fade: None,
            blended: Vec::new(),
            touches_armed: true,
            active_button: None,
            layout,
            canvas,
            display,
            backlight,
            keyboard: VirtualKeyboard::open(&custom_codes)?,
            haptic,
            physical_escape,
            custom_keys,
            custom_labels,
            plus,
            focus_app: String::new(),
            items: Vec::new(),
            layout_ctx: LayoutCtx::default(),
            widgets: WidgetData {
                next_event: Some(i18n::t(i18n::Msg::NoEvents).into()),
                pomodoro: Some(("timer", format!("{:02}:00", work_min))),
                ..WidgetData::default()
            },
            events: Vec::new(),
            bus: None,
            panel: None,
            panel_zone: (0, 0),
            recent_notices: std::collections::VecDeque::new(),
            pending_card: None,
            pending_card_ms: None,
            transient: None,
            switcher: None,
            switch_wanted: false,
                        dialog: None,
            dialog_poll: Arc::new(AtomicBool::new(false)),
            suggest: None,
            pomodoro: pomodoro::Pomodoro::new(work_min, break_min),
            pomo_next_ms: None,
            windows_missing_until_ms: None,
            level_hold: None,
            caffeine_due: None,
            slider_shown: false,
            player: None,
            position_us: 0,
            position_at_ms: 0,
            position_read_ms: 0,
            art: None,
            scrub: None,
            np_next_ms: None,
            viz: [4; 9],
            viz_seed: 0x2545_f491,
            theme_mtime,
            toggles_next_ms: None,
            sampler: widgets::Sampler::default(),
            widgets_next_ms: None,
            clock_next_ms: Some(0),
            animation_start_ms: 0,
            next_animation_ms: None,
            anim: Animator::default(),
            island: island::Island::default(),
            island_view: None,
            island_since_ms: 0,
            island_next_ms: None,
            known_levels: [None, None, kbdlight::percent()],
            snap: false,
            workspace_drag: None,
            profile: Profile::Performance,
            discharging: false,
        })
    }

    /// Writes what the bar shows right now to the runtime directory.
    fn dump_frame(&mut self) {
        let level = self.backlight.current();
        let result = (|| -> Result<std::path::PathBuf> {
            let dir = std::env::var_os("XDG_RUNTIME_DIR").context("XDG_RUNTIME_DIR is not set")?;
            let path = std::path::PathBuf::from(dir).join("kait2en-touchbar-plus.png");
            let (width, height) = self.display.dimensions();
            let mut pixels = self.display.shown()?;
            // The PNG has no backlight: off is black and dimmed is darker.
            if level == 0 {
                pixels.fill(0);
            } else if self.dimmed {
                pixels.iter_mut().for_each(|pixel| *pixel = (*pixel >> 1) & 0x007f_7f7f);
            }
            let partial = path.with_extension("part.png");
            save_png(&pixels, width, height, &partial)?;
            std::fs::rename(&partial, &path)?;
            Ok(path)
        })();
        match result {
            Ok(path) => eprintln!(
                "kait2en-touchbar-plus: frame saved to {} (backlight={level}, dimmed={})",
                path.display(),
                self.dimmed
            ),
            Err(error) => eprintln!("kait2en-touchbar-plus: save frame: {error:#}"),
        }
    }

    fn now_ms(&self) -> u64 {
        self.started.elapsed().as_millis() as u64
    }

    fn save(&self) {
        if let Err(error) = self.state.save(&self.state_path) {
            eprintln!("kait2en-touchbar-plus: could not save state: {error:#}");
        }
    }

    /// The app zone of `app`: its profile in layout.toml, else the automatic
    /// row for its kind, else `default`, else the fallback row.
    fn app_zone(&self, app: &str) -> (Vec<ItemKind>, Vec<Slot>) {
        if self.config.auto_profiles && self.plus.profile_for(app).is_none() {
            let strip = renderer::row_cols(&self.plus.strip, &self.plus.strip_slots, &self.layout_ctx);
            let room = self.plus.strip_col.unwrap_or_else(|| layout::GRID_COLS.saturating_sub(strip));
            // None when nothing of the row would show.
            let shown = |mut items: Vec<ItemKind>| {
                // What the strip already has is not repeated.
                items.retain(|item| !self.plus.strip.contains(item));
                auto::fit(&mut items, room, |items| renderer::row_cols(items, &[], &self.layout_ctx));
                (renderer::row_cols(&items, &[], &self.layout_ctx) > 0).then_some(items)
            };
            let row = auto::profile_for(app).and_then(shown).or_else(|| {
                self.plus.default.is_empty().then(|| auto::fallback(app)).and_then(shown)
            });
            if let Some(items) = row {
                return (items, Vec::new());
            }
        }
        let (items, slots) = self.plus.zone_for(app);
        (items.to_vec(), slots.to_vec())
    }

    /// The media row for the focused app.
    fn media_layout(&mut self) -> Layout {
        let zone: Vec<ItemKind> = if self.panel.is_some() {
            vec![ItemKind::Controls]
        } else if let Some(transient) = &self.transient {
            transient.items.clone()
        } else if let Some(suggestions) = &self.suggest {
            suggestions.clone()
        } else {
            self.app_zone(&self.focus_app).0
        };
        // The panel keeps the Controls button where it sits in the normal row.
        let slots: Vec<Slot> = if self.panel.is_some() {
            let (items, slots) = self.app_zone(&self.focus_app);
            items
                .iter()
                .position(|item| *item == ItemKind::Controls)
                .and_then(|at| slots.get(at).copied())
                .into_iter()
                .collect()
        } else if self.transient.is_some() || self.suggest.is_some() {
            Vec::new()
        } else {
            self.app_zone(&self.focus_app).1
        };
        // It skips what a key of the row shows, so it needs the items first.
        let strip = if self.panel.is_some() { &[][..] } else { &self.plus.strip };
        self.items = zone.iter().chain(strip).cloned().collect();
        self.update_island();
        // With the panel open the strip steps aside so the sliders use the whole bar.
        let (strip, strip_slots, strip_col): (&[ItemKind], &[Slot], Option<u16>) = if self.panel.is_some() {
            (&[], &[], None)
        } else {
            (&self.plus.strip, &self.plus.strip_slots, self.plus.strip_col)
        };
        if let Some(panel) = &self.panel {
            for control in &self.plus.controls.items {
                let index = control.index();
                let muted = panel.muted && *control == layout::Control::Volume;
                if let Some(level) = panel.levels[index] {
                    self.known_levels[index] = Some(if muted { 0 } else { level });
                }
            }
        }
        let (mut zone, mut slots) = (zone, slots);
        // A temporary row keeps all its keys: its close or answer keys are last.
        let fixed = self.panel.is_some() || self.transient.is_some() || self.suggest.is_some();
        let layout = if fixed {
            Layout::from_placed(&zone, &slots, strip, strip_slots, strip_col, self.canvas.width, self.physical_escape, &self.layout_ctx)
        } else {
            let view = self.island_view.as_ref();
            Layout::fitted(&mut zone, &mut slots, strip, strip_slots, strip_col, self.canvas.width, self.physical_escape, &self.layout_ctx, view)
        };
        // `Action::Item` counts over what was laid out.
        self.items = zone.iter().chain(strip).cloned().collect();
        hilda::set_layout(layout.hilda_width().map(u32::from));
        self.widgets.panel = self.panel.as_ref().map(|panel| {
            let button = layout
                .buttons
                .iter()
                .find(|button| matches!(button.action, Action::Item(_)));
            let left = button.map_or(layout.zone.0, |button| button.right + 40);
            let width = self.plus.controls.width_px;
            let right = if width == 0 {
                layout.zone.1
            } else {
                left.saturating_add(width).min(layout.zone.1)
            };
            self.panel_zone = (left, right.max(left.saturating_add(120)).min(layout.zone.1.max(left)));
            widgets::PanelView {
                zone: self.panel_zone,
                rows: self
                    .plus
                    .controls
                    .items
                    .iter()
                    .map(|control| widgets::PanelRow {
                        icon: if *control == layout::Control::Volume && panel.muted {
                            "volume-x"
                        } else {
                            control.icon()
                        },
                        percent: panel.levels[control.index()],
                    })
                    .collect(),
                pressed: panel.repeat.as_ref().map(|r| (r.slider, r.part)),
            }
        });
        layout
    }

    /// Picks what the island shows. It holds still under a finger, so held
    /// keys do not move.
    fn update_island(&mut self) {
        if !self.config.island || self.panel.is_some() || self.transient.is_some() || self.suggest.is_some() {
            self.island_view = None;
            return;
        }
        if !self.contacts.is_empty() {
            return;
        }
        let now = self.now_ms();
        // What a key of the row already shows is not repeated.
        let song = self.player.as_ref().filter(|_| !self.items.contains(&ItemKind::NowPlaying)).map(|info| {
            let track = &info.track;
            let line = if track.artist.is_empty() {
                track.title.clone()
            } else {
                format!("{} - {}", track.artist, track.title)
            };
            let fraction = mpris::progress_fraction(self.current_position_us(now), track.length_us);
            island::Song { line, playing: info.playing, fraction }
        });
        let timer = (self.pomodoro.phase != pomodoro::Phase::Idle && !self.items.contains(&ItemKind::Pomodoro)).then(|| {
            island::Timer {
                running: self.pomodoro.running,
                resting: self.pomodoro.phase == pomodoro::Phase::Break,
                clock: self.pomodoro.view().1,
                left: self.pomodoro.left(),
            }
        });
        let view = self.island.view(now, song, timer);
        // It comes in again only for a different sort of activity.
        if view.as_ref().map(|view| view.kind.priority()) != self.island_view.as_ref().map(|view| view.kind.priority()) {
            self.island_since_ms = now;
        }
        self.island_view = view;
    }

    /// Draws the island over the keys and books its next frame.
    fn draw_island(&mut self, now: u64, animate: bool) {
        self.island_next_ms = None;
        let Some(view) = self.island_view.as_ref().filter(|_| self.state.mode == Mode::Media) else {
            return;
        };
        // The island neither slides in nor pulses below performance.
        let animate = animate && !self.reduced();
        let elapsed = now.saturating_sub(self.island_since_ms);
        let enter = if animate { (elapsed as f32 / ISLAND_ENTER_MS as f32).min(1.0) } else { 1.0 };
        // Work in progress has a still spinner: redrawing it costs CPU for as
        // long as the work lasts.
        let pace = matches!(view.motion, island::Motion::Pulse | island::Motion::Flow)
            .then_some(ISLAND_PULSE_MS)
            .filter(|_| animate && elapsed < ISLAND_PULSING_MS);
        let phase = pace.map(|(_, period)| (now % period) as f32 / period as f32);
        self.canvas.island(&self.layout, view, renderer::IslandFrame { enter, phase }, self.active_button);
        if !self.shows_keys() {
            return;
        }
        let wait = if enter < 1.0 {
            Some(anim::FRAME_MS)
        } else {
            // A song moves once a second even without animations; the timer
            // has its own tick.
            let clock = view.kind == island::Kind::Song;
            pace.map(|(frame, _)| frame).or(clock.then_some(1_000))
        };
        self.island_next_ms = wait.map(|wait| now + wait);
    }

    /// Redraws only the island over what the canvas holds, when its keys are
    /// the ones on screen. `false` asks for a full redraw.
    fn redraw_island(&mut self) -> Result<bool> {
        let now = self.now_ms();
        let covered = !self.visible
            || self.touch_id != TouchIdState::Idle
            || self.toast.is_some()
            || self.level_kind.is_some()
            || self.overlay_shown
            || self.slider_shown
            || self.layer_fade.is_some()
            || self.anim.next_ms.is_some()
            || self.state.mode != Mode::Media
            || now.saturating_sub(self.island_since_ms) < ISLAND_ENTER_MS;
        let Some(view) = self.island_view.as_ref().filter(|_| !covered) else {
            return Ok(false);
        };
        let shown = self.layout.buttons.iter().filter_map(|button| match button.action {
            Action::Island(press) => Some(press),
            _ => None,
        });
        if !shown.eq(std::iter::once(view.tap).chain(view.actions.iter().map(|&(_, press)| press))) {
            return Ok(false);
        }
        self.draw_island(now, self.animates());
        self.display.present(&self.canvas.pixels, self.canvas.width, self.canvas.height)?;
        Ok(true)
    }

    /// Something the island may show changed; nothing is drawn if it does not.
    fn island_changed(&mut self) -> Result<()> {
        let before = self.island_view.clone();
        self.update_island();
        if self.island_view == before || self.redraw_island()? {
            return Ok(());
        }
        self.refresh_widgets()
    }

    fn island_tick(&mut self, now: u64) -> Result<()> {
        if self.island.next_expiry().is_some_and(|due| now >= due) {
            self.island.expire(now);
            self.island_changed()?;
        }
        if self.island_next_ms.is_some_and(|due| now >= due) {
            self.island_next_ms = None;
            if self.shows_keys() {
                let song = self.island_view.as_ref().is_some_and(|view| view.kind == island::Kind::Song);
                if song && now.saturating_sub(self.position_read_ms) >= 5_000 {
                    self.read_position(now);
                }
                self.update_island();
                if !self.redraw_island()? {
                    self.present_keys()?;
                }
            }
        }
        Ok(())
    }

    /// A key of the island. It only shows, opens or controls: nothing here
    /// answers what an activity asks.
    fn island_press(&mut self, press: island::Press, now: u64) -> Result<()> {
        use island::{Kind, Press};
        let Some(view) = self.island_view.clone() else {
            return Ok(());
        };
        match press {
            Press::Expand => self.island.expand(view.kind, now),
            Press::Dismiss => self.island.dismiss(&view),
            Press::Focus => {
                if let Some(window) = view.window {
                    std::thread::spawn(move || shell::activate_window(window));
                }
                if matches!(view.kind, Kind::TaskEnd(_) | Kind::ClaudeEnd(_)) {
                    self.island.dismiss(&view);
                }
            }
            Press::Previous | Press::Next => {
                let key = if press == Press::Next { Key::NextSong } else { Key::PreviousSong };
                self.keyboard.press(key)?;
                self.keyboard.release()?;
                self.island.expand(view.kind, now);
            }
            Press::PlayPause => {
                if let Some(player) = self.player.as_ref().map(|info| info.player.clone())
                    && let Err(error) = self.mpris.play_pause(&player)
                {
                    eprintln!("kait2en-touchbar-plus: play/pause: {error:#}");
                }
            }
            Press::PomoToggle => self.pomodoro_tap(now)?,
            Press::PomoCancel => {
                self.pomodoro.reset();
                self.pomodoro_updated(now)?;
            }
            Press::MicToggle => {
                if let Some(mic) = self.island.mic() {
                    sense::set_mute(mic, !mic.muted);
                }
            }
            Press::OpenMonitor => CustomKey::run(shortcut_command(&ItemKind::Cpu, hypr::active())),
            Press::OpenPower => CustomKey::run(shortcut_command(&ItemKind::Battery, hypr::active())),
        }
        Ok(())
    }

    fn activity_received(&mut self, command: activity::Command) -> Result<()> {
        let now = self.now_ms();
        if self.island.command(command, now) && self.visible {
            // A new question is worth seeing on a dimmed bar.
            self.touch_dim(now);
            self.haptic.click();
        }
        self.island_changed()
    }

    fn mic_changed(&mut self, mic: Option<sense::Mic>) -> Result<()> {
        self.island.set_mic(mic);
        self.island_changed()
    }

    fn copied(&mut self) -> Result<()> {
        self.island.copied(self.now_ms());
        self.island_changed()
    }

    fn load_changed(&mut self, load: Option<sense::Load>) -> Result<()> {
        self.island.set_load(load);
        self.island_changed()
    }

    /// Slides the controls panel in (`1`) or out (`-1`), keeping the Controls
    /// button in place. Only when nothing else is animating or in the way.
    fn start_panel_fade(&mut self, direction: i32, now: u64) {
        if !self.visible || self.state.mode != Mode::Media || self.touch_id != TouchIdState::Idle {
            return;
        }
        let from = match self.layer_fade {
            Some(_) => self.blended.clone(),
            None => self.canvas.pixels.clone(),
        };
        let clip_left = self
            .layout
            .buttons
            .iter()
            .find(|button| {
                matches!(button.action, Action::Item(index)
                    if matches!(self.items.get(index), Some(ItemKind::Controls)))
            })
            .map_or(0, |button| usize::from(button.right) + 1);
        self.layer_fade = Some(LayerFade {
            from,
            start_ms: now,
            next_ms: now,
            direction,
            clip_left,
            clip_right: usize::MAX,
            confirm: false,
        });
    }

    fn toggle_panel(&mut self, now: u64) {
        if self.panel.take().is_some() {
            self.start_panel_fade(-1, now);
            self.restore_dialog_row(now);
            return;
        }
        self.start_panel_fade(1, now);
        // Una tarjeta ya visible no se queda sobre los controles: espera a que se cierren.
        if let Some(card) = self.toast.as_mut().and_then(|toast| toast.card.take()) {
            self.toast = None;
            self.pending_card = Some((card, now + PENDING_CARD_MS));
            self.pending_card_ms = Some(now + PENDING_CARD_POLL_MS);
        }
        self.transient = None;
        self.suggest = None;
        let mut levels = [None; 3];
        for control in &self.plus.controls.items {
            levels[control.index()] = levels::read_control(*control);
        }
        self.panel = Some(Panel {
            levels,
            muted: levels::volume().muted,
            repeat: None,
            until_ms: now + self.plus.controls.timeout_ms,
            reread_ms: None,
        });
    }

    /// Control y parte bajo un toque, con el panel abierto.
    fn panel_touch(&self, x: f64, y: f64) -> Option<(usize, renderer::PanelPart)> {
        self.panel.as_ref()?;
        if y < 5.0 || y > f64::from(self.canvas.height.saturating_sub(5)) {
            return None;
        }
        renderer::panel_hit(self.panel_zone, self.plus.controls.items.len(), x)
    }

    /// Un paso de ±1 % del botón mantenido.
    fn panel_step(&mut self, now: u64) -> Result<()> {
        let timeout = self.plus.controls.timeout_ms;
        let Some(panel) = self.panel.as_mut() else {
            return Ok(());
        };
        let Some(repeat) = panel.repeat.as_mut() else {
            return Ok(());
        };
        let Some(control) = self.plus.controls.items.get(repeat.slider).copied() else {
            return Ok(());
        };
        panel.until_ms = now + timeout;
        if let Some(level) = panel.levels[control.index()] {
            let new = levels::stepped(level, repeat.delta);
            if new == level {
                if !repeat.stop_felt {
                    self.haptic.firm();
                    repeat.stop_felt = true;
                }
            } else {
                panel.levels[control.index()] = Some(new);
                if control == layout::Control::Volume {
                    panel.muted = new == 0;
                }
                levels::set_control(control, new);
                if levels::repeat_interval_ms(now.saturating_sub(repeat.start_ms)) >= 90 || new.is_multiple_of(5) {
                    self.haptic.click();
                }
                repeat.stop_felt = false;
            }
        }
        self.refresh_widgets()
    }

    fn panel_repeat_due(&mut self, now: u64) -> Result<()> {
        let due = self
            .panel
            .as_ref()
            .and_then(|p| p.repeat.as_ref())
            .is_some_and(|r| r.next_ms <= now);
        if !due {
            return Ok(());
        }
        self.panel_step(now)?;
        if let Some(r) = self.panel.as_mut().and_then(|p| p.repeat.as_mut()) {
            r.next_ms = now + levels::repeat_interval_ms(now.saturating_sub(r.start_ms));
        }
        Ok(())
    }

    fn panel_tick(&mut self, now: u64) -> Result<()> {
        // Con −/+ pulsado de nuevo la relectura quedaría vieja: espera a soltar.
        if self
            .panel
            .as_ref()
            .is_some_and(|p| p.repeat.is_none() && p.reread_ms.is_some_and(|due| now >= due))
        {
            if let Some(panel) = self.panel.as_mut() {
                let items = &self.plus.controls.items;
                for control in items.iter() {
                    panel.levels[control.index()] = levels::read_control(*control);
                }
                if items.contains(&layout::Control::Volume) {
                    panel.muted = levels::volume().muted;
                }
                panel.reread_ms = None;
            }
            self.refresh_widgets()?;
        }
        if self
            .panel
            .as_ref()
            .is_some_and(|panel| panel.repeat.is_none() && now >= panel.until_ms)
        {
            self.panel = None;
            self.start_panel_fade(-1, now);
            if self.layer_fade.is_some() {
                return self.present_keys();
            }
            self.refresh_widgets()?;
        }
        Ok(())
    }

    /// Drops every key index held by a finger once the row under it is rebuilt:
    /// it could point at another key, or at none.
    fn forget_held_keys(&mut self) -> Result<()> {
        for contact in self.contacts.values_mut() {
            if matches!(
                contact,
                Contact::Button(_)
                    | Contact::MediaHold(_)
                    | Contact::LevelHold(_)
                    | Contact::PomoHold(..)
                    | Contact::Scrub(_)
                    | Contact::CaffeineHold
            ) || matches!(contact, Contact::Workspaces(_, scroll) if !scroll.moved)
            {
                *contact = Contact::Cancelled;
                self.keyboard.release()?;
            }
        }
        // The dark esc slot never moves.
        if let Some(pending) = self.pending.as_mut().filter(|pending| !pending.dark) {
            pending.button = None;
        }
        self.media_hold = None;
        // A level already repeating no longer depends on the key.
        if self.level_hold.as_ref().is_some_and(|hold| hold.start_ms.is_none()) {
            self.level_hold = None;
        }
        self.scrub = None;
        self.caffeine_due = None;
        self.canvas.hold_progress = None;
        self.active_button = None;
        Ok(())
    }

    fn present_keys(&mut self) -> Result<()> {
        let previous_items = self.items.clone();
        let previous_workspace = lit_workspace(&self.layout);
        let layout = if self.state.mode == Mode::Media {
            self.media_layout()
        } else {
            Layout::with_custom(
                self.state.mode,
                self.canvas.width,
                self.physical_escape,
                &self.custom_labels,
            )
        };
        let rebuilt = self.items != previous_items || !renderer::same_keys(&self.layout.buttons, &layout.buttons);
        self.layout = layout;
        if rebuilt {
            self.forget_held_keys()?;
        }
        if self.state.mode == Mode::Media {
            self.widgets.clock = widgets::format_clock(&self.plus.clock_format);
        }
        if self.animates()
            && let (Some(old), Some(new)) = (previous_workspace, lit_workspace(&self.layout))
            && old != new
            && let Some(block) = &self.layout.workspaces
            && let Some(from) = block.ids.iter().position(|&id| id == old)
            && let Some(to) = block.ids.iter().position(|&id| id == new)
        {
            let cells = |at: usize| (at as f32, at as f32 + 1.0);
            self.anim.start_drop(cells(from), cells(to), self.now_ms());
        }
        self.draw_keys()
    }

    /// The bar shows its keys and nothing covers them.
    fn shows_keys(&self) -> bool {
        self.visible
            && !self.dimmed
            && !self.screen_off()
            && self.touch_id == TouchIdState::Idle
            && self.toast.is_none()
            && self.level_kind.is_none()
            && !self.overlay_shown
            && !self.slider_shown
    }

    fn animates(&self) -> bool {
        self.config.animations && self.profile != Profile::Saver && !self.snap && self.shows_keys()
    }

    /// Draws the current row as it is now and presents it, under whatever
    /// card, row fade or animation is running.
    fn draw_keys(&mut self) -> Result<()> {
        let now = self.now_ms();
        let animate = self.animates();
        if !animate {
            self.anim.stop();
        }
        let [volume, brightness, keyboard] = self.known_levels;
        let battery = self.widgets.battery.map(|(percent, _)| u32::from(percent));
        let targets = [volume, brightness, keyboard, battery].map(|level| level.map(|level| level.min(100) as f32 / 100.0));
        self.canvas.levels = self.anim.levels(targets, animate, now);
        self.canvas.drop = self.anim.drop_at(now);
        let drag = self.workspace_drag;
        self.canvas.scroll = self.layout.workspaces.as_ref().map(|block| {
            let target = drag.unwrap_or(block.first as f32);
            self.anim.scroll(target, animate && drag.is_none(), now)
        });
        if self.state.mode == Mode::Media {
            self.canvas
                .keys_with(&self.layout, self.active_button, Some(&self.widgets));
        } else {
            self.canvas.keys(&self.layout, self.active_button);
        }
        self.draw_island(now, animate);
        if self.profile == Profile::Saver && self.state.mode == Mode::Media {
            self.draw_saving_badge();
        }
        let composed = animate && self.layer_fade.is_none() && {
            let keys: Vec<(u16, u16)> = self.layout.buttons.iter().map(|button| (button.left, button.right)).collect();
            self.anim.compose(
                &self.canvas.pixels,
                &mut self.blended,
                usize::from(self.canvas.width),
                &keys,
                self.layout.zone,
                self.canvas.radius(),
                self.canvas.glyph_color(),
                now,
            )
        };
        self.anim.schedule(now);
        if self.visible && self.toast.as_ref().is_some_and(|t| t.card.is_some()) {
            // El strip redibujado queda bajo la tarjeta, sin parpadeo.
            return self.notice_frame(self.now_ms());
        }
        if self.layer_fade.is_some() {
            return self.present_layer_fade(self.now_ms());
        }
        let frame = if composed { &self.blended } else { &self.canvas.pixels };
        self.display
            .present(frame, self.canvas.width, self.canvas.height)
    }

    /// Marks the battery key, or the controls key in rows without one.
    fn draw_saving_badge(&mut self) {
        let find = |kind: ItemKind| {
            self.layout.buttons.iter().find(|button| {
                matches!(button.action, Action::Item(index) if self.items.get(index) == Some(&kind))
            })
        };
        if let Some(button) = find(ItemKind::Battery).or_else(|| find(ItemKind::Controls)).copied() {
            self.canvas.saving_badge(&button);
        }
    }

    /// Below performance: no transitions beyond the drop and the cascade.
    fn reduced(&self) -> bool {
        self.profile != Profile::Performance
    }

    /// Applies the power profile after the battery or the mode changed.
    fn update_profile(&mut self) -> Result<()> {
        let battery = self.widgets.battery.map(|(percent, _)| (percent, self.discharging));
        let profile = power::resolve(&self.config.power_mode, self.config.power_save_percent, battery);
        if profile == self.profile {
            return Ok(());
        }
        let less_saving = profile < self.profile;
        let was_saver = self.profile == Profile::Saver;
        self.profile = profile;
        let saver = profile == Profile::Saver;
        eprintln!("kait2en-touchbar-plus: power profile {profile:?}");
        let now = self.now_ms();
        self.anim.stop();
        self.anim.set_lite(profile == Profile::Balanced);
        sense::set_paused(saver);
        atspi::set_saving(saver);
        screensaver::set_saving(saver);
        hilda::set_profile(profile);
        self.island.set_urgent_only(saver);
        if saver {
            // A stopped monitor shows no number rather than an old one.
            self.island.set_load(None);
            (self.widgets.cpu, self.widgets.memory, self.widgets.temp_c) = (None, None, None);
            (self.widgets.fan_rpm, self.widgets.net) = (None, None);
        } else if was_saver {
            self.sampler = widgets::Sampler::default();
        }
        self.widgets_next_ms = Some(now);
        self.np_next_ms = Some(now);
        self.update_now_playing(now);
        if self.visible {
            self.touch_dim(now);
            if self.touch_id == TouchIdState::Idle {
                self.backlight.set(self.lit_brightness())?;
            }
            self.refresh_widgets()
        } else if less_saving && self.config.always_on && !self.screen_off() {
            // The shorter idle limit may be what darkened it.
            self.wake(false)
        } else {
            Ok(())
        }
    }

    /// Shows the crossfade between the previous row and the freshly drawn
    /// current one for `now`, and ends it once the current row is complete.
    fn present_layer_fade(&mut self, now: u64) -> Result<()> {
        let duration = match (self.reduced(), self.canvas.vivid()) {
            (true, _) => 0,
            (false, true) => VIVID_FADE_MS,
            (false, false) => LAYER_FADE_MS,
        };
        let Some(fade) = self.layer_fade.as_mut() else {
            return Ok(());
        };
        let elapsed = now.saturating_sub(fade.start_ms);
        if elapsed >= duration {
            if fade.confirm {
                self.haptic.firm();
            }
            self.layer_fade = None;
            return self.display.present(
                &self.canvas.pixels,
                self.canvas.width,
                self.canvas.height,
            );
        }
        fade.next_ms = now + LAYER_FRAME_MS;
        let progress = elapsed as f32 / duration as f32;
        self.blended.resize(self.canvas.pixels.len(), 0);
        compose_slide(
            &fade.from,
            &self.canvas.pixels,
            &mut self.blended,
            usize::from(self.canvas.width),
            (fade.clip_left, fade.clip_right),
            fade.direction,
            progress,
        );
        self.display
            .present(&self.blended, self.canvas.width, self.canvas.height)
    }

    /// Sleeping deadline for the bar; `always_on` keeps it lit until locked.
    fn arm_deadline(&mut self, now: u64) {
        self.deadline_ms = if self.screen_off() {
            Some(now + SCREEN_OFF_AWAKE_MS)
        } else {
            (!self.config.always_on).then(|| now + self.state.learned(self.state.mode).timeout_ms)
        };
    }

    /// The screen is dark: locked or with the monitors off.
    fn screen_off(&self) -> bool {
        self.locked || !self.monitors_on
    }

    fn screen_locked(&mut self, locked: bool) -> Result<()> {
        let was_off = self.screen_off();
        self.locked = locked;
        self.screen_changed(was_off)
    }

    fn screen_power(&mut self, on: bool) -> Result<()> {
        let was_off = self.screen_off();
        self.monitors_on = on;
        self.screen_changed(was_off)
    }

    fn screen_changed(&mut self, was_off: bool) -> Result<()> {
        let off = self.screen_off();
        if off != was_off {
            eprintln!("kait2en-touchbar-plus: screen {}", if off { "off" } else { "on" });
        }
        match screen_transition(was_off, off, self.config.screen_lock_dark, self.config.always_on) {
            Some(false) => self.go_dark(false),
            Some(true) => self.wake(false),
            None => Ok(()),
        }
    }

    fn wake(&mut self, quarantine_touch: bool) -> Result<()> {
        if self.touch_id != TouchIdState::Idle {
            return Ok(());
        }
        let now = self.now_ms();
        self.refresh_key_level();
        let was_dark = !self.visible;
        if was_dark {
            self.learner.wake(now, &self.config);
        }
        self.visible = true;
        // Whatever the panel holds after being dark, send the whole frame.
        self.display.invalidate();
        self.dialog_poll.store(true, Ordering::Relaxed);
        atspi::poke();
        self.overlay_shown = false;
        self.activity_esc_shown = false;
        self.escape_fade = None;
        self.escape_opacity = 0.0;
        self.overlay_hide_ms = None;
        self.level_kind = None;
        self.level_poll_ms = None;
        self.toast = None;
        self.layer_fade = None;
        if quarantine_touch {
            self.touches_armed = false;
        }
        self.arm_deadline(now);
        self.reload_theme();
        if self.backlight_fade.is_none() && !self.activity_dimmed {
            self.known_levels[2] = kbdlight::percent();
        }
        self.dimmed = false;
        self.snap = was_dark;
        self.present_keys()?;
        self.snap = false;
        self.widgets_next_ms = Some(now);
        self.np_next_ms = Some(now);
        // Not read while dark: they may have changed meanwhile.
        self.toggles_next_ms = Some(if was_dark { now } else { now + 10_000 });
        self.backlight.set(self.lit_brightness())?;
        self.touch_dim(now);
        Ok(())
    }

    /// DMS rewrites its colors with the wallpaper; applies them if it did.
    fn reload_theme(&mut self) -> bool {
        let theme_mtime = theme::modified(&self.config.theme);
        if theme_mtime == self.theme_mtime {
            return false;
        }
        self.theme_mtime = theme_mtime;
        apply_theme(&mut self.canvas, &self.config);
        true
    }

    fn go_dark(&mut self, learned_off: bool) -> Result<()> {
        self.go_dark_inner(learned_off, false)
    }

    fn go_dark_to_activity_esc(&mut self, learned_off: bool) -> Result<()> {
        self.go_dark_inner(learned_off, true)
    }

    fn go_dark_inner(&mut self, learned_off: bool, preserve_activity_esc: bool) -> Result<()> {
        let now = self.now_ms();
        let escape = (preserve_activity_esc
            && self.config.activity_backlight
            && self.touch_id == TouchIdState::Idle
            && self
                .activity_deadline_ms
                .is_some_and(|deadline| now < deadline))
        .then(|| {
            self.layout
                .buttons
                .iter()
                .position(|button| button.action == Action::Key(Key::Esc))
        })
        .flatten();
        self.keyboard.release()?;
        self.active_button = None;
        self.clear_touches();
        self.anim.stop();
        self.layout_ctx.workspace_scroll = None;
        self.touches_armed = true;
        self.deadline_ms = None;
        self.dim_deadline_ms = None;
        self.off_deadline_ms = None;
        self.dimmed = false;
        if self.visible && learned_off {
            self.learner
                .auto_off(self.now_ms(), self.state.mode, &self.config);
        }
        self.visible = false;
        self.dialog_poll.store(false, Ordering::Relaxed);
        self.overlay_shown = escape.is_some();
        self.activity_esc_shown = escape.is_some();
        self.escape_fade = None;
        self.escape_opacity = if escape.is_some() { 1.0 } else { 0.0 };
        self.overlay_hide_ms = None;
        self.level_kind = None;
        self.level_poll_ms = None;
        self.toast = None;
        self.layer_fade = None;
        if let Some(index) = escape {
            self.canvas.single_key(&self.layout, index, false, 100);
        } else {
            self.canvas.clear();
        }
        self.display
            .present(&self.canvas.pixels, self.canvas.width, self.canvas.height)?;
        if escape.is_none() {
            self.backlight.set(0)?;
        }
        Ok(())
    }

    fn clear_touches(&mut self) {
        self.caffeine_due = None;
        self.canvas.hold_progress = None;
        self.contacts.clear();
        self.positions.clear();
        self.pending = None;
        self.swipe = None;
        self.media_hold = None;
        self.workspace_drag = None;
    }

    /// Whether `index` is a cell of a block that can scroll.
    fn scrolls(&self, index: usize) -> bool {
        let cell = self.layout.buttons.get(index).is_some_and(|b| matches!(b.action, Action::Workspace(_)));
        cell && self.layout.workspaces.as_ref().is_some_and(|block| block.max_scroll() > 0)
    }

    /// Starts following a finger on the block, `false` if it cannot scroll.
    fn hold_workspaces(&mut self, pending: PendingTouch) -> bool {
        let Some(index) = pending.button.filter(|&index| !pending.dark && self.scrolls(index)) else {
            return false;
        };
        let first = self.layout.workspaces.as_ref().map_or(0, |block| block.first);
        self.pending = None;
        self.contacts.insert(pending.slot, Contact::Workspaces(index, Scroll::new(pending.x, first)));
        true
    }

    fn workspaces_dragged(&mut self, slot: u32, x: f64) -> Result<()> {
        let Some(Contact::Workspaces(index, mut scroll)) = self.contacts.get(&slot).copied() else {
            return Ok(());
        };
        let Some(block) = &self.layout.workspaces else {
            return Ok(());
        };
        let Some(first) = scroll.advance(x, f64::from(block.pitch), block.max_scroll()) else {
            return Ok(());
        };
        self.contacts.insert(slot, Contact::Workspaces(index, scroll));
        // A drag is not a tap on the cell.
        self.anim.cancel_ripple();
        self.active_button = None;
        self.workspace_drag = Some(first);
        self.present_keys()
    }

    fn touch_down(&mut self, slot: u32, x: f64, y: f64) -> Result<()> {
        let now = self.now_ms();
        self.touch_dim(now);
        if self.toast.as_ref().is_some_and(|toast| toast.notice)
            && (!self.notice_keeps_strip() || x < f64::from(self.notice_zone_right()))
        {
            self.contacts.insert(slot, Contact::NoticeTouch { start_x: x, x });
            return Ok(());
        }
        if let Some((slider, part)) = self.panel_touch(x, y) {
            // Usar el panel cuenta como actividad, sin re-encender el teclado.
            if self.config.activity_backlight {
                self.activity_deadline_ms = Some(now + self.config.activity_timeout_ms);
            }
            use renderer::PanelPart;
            let control = self.plus.controls.items.get(slider).copied();
            match part {
                PanelPart::Icon if control == Some(layout::Control::Volume) => {
                    // El ícono de volumen es el botón de silencio.
                    levels::toggle_mute();
                    self.haptic.click();
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.touches_armed = true;
                    if let Some(panel) = self.panel.as_mut() {
                        panel.muted = !panel.muted;
                        panel.until_ms = now + self.plus.controls.timeout_ms;
                    }
                    return self.refresh_widgets();
                }
                PanelPart::Minus | PanelPart::Plus => {
                    let delta = if part == PanelPart::Minus { -1 } else { 1 };
                    if let Some(panel) = self.panel.as_mut() {
                        panel.repeat = Some(PanelRepeat {
                            slider,
                            part,
                            delta,
                            start_ms: now,
                            next_ms: now + levels::REPEAT_FIRST_MS,
                            stop_felt: false,
                        });
                    }
                    self.contacts.insert(slot, Contact::Panel(slider));
                    self.touches_armed = true;
                    return self.panel_step(now);
                }
                PanelPart::Icon | PanelPart::Value => {
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.touches_armed = true;
                    if let Some(panel) = self.panel.as_mut() {
                        panel.until_ms = now + self.plus.controls.timeout_ms;
                    }
                    return Ok(());
                }
            }
        }
        self.user_activity(now, false)?;
        self.resolve_pending(now)?;
        self.positions.insert(slot, x);
        if self.touch_id == TouchIdState::Idle
            && self
                .swipe
                .is_some_and(|swipe| swipe.kind != SwipeKind::Mode)
        {
            return self.join_dark_swipe(slot);
        }
        if self.touch_id != TouchIdState::Idle {
            let esc_index = self
                .layout
                .buttons
                .iter()
                .position(|button| button.action == Action::Key(Key::Esc));
            if let Some(index) = esc_index.filter(|&index| {
                self.layout.hit(x, y, self.canvas.height) == Some(index)
            }) {
                self.active_button = Some(index);
                self.contacts.insert(slot, Contact::TouchIdEsc(index));
                self.render_touch_id(now)?;
            } else {
                self.contacts.insert(slot, Contact::Cancelled);
            }
            return Ok(());
        }
        if self.swipe.is_some() {
            self.contacts.insert(slot, Contact::Cancelled);
            return Ok(());
        }
        if let Some(pending) = self.pending.take() {
            return self.start_swipe(pending, slot);
        }
        if !self.contacts.is_empty()
            || (self.visible && (!self.touches_armed || self.active_button.is_some()))
        {
            self.contacts.insert(slot, Contact::Cancelled);
            return Ok(());
        }
        if !self.visible
            && let Some(toast) = self.toast.as_mut()
        {
            let inside = |(left, right): (u16, u16)| x >= f64::from(left) && x < f64::from(right);
            let forward = if inside(toast.layout.next) {
                Some(true)
            } else if inside(toast.layout.prev) {
                Some(false)
            } else {
                None
            };
            if let Some(forward) = forward {
                toast.pressed = Some(forward);
                self.contacts.insert(slot, Contact::TrackKey(forward));
                return self.track_frame(now);
            }
            // Anything else on the bar takes over from the overlay.
            self.toast = None;
        }
        let button = self.layout.hit(x, y, self.canvas.height);
        // The esc slot never moves, so it stays usable while the bar is dark.
        let button = if self.visible {
            button
        } else {
            button.filter(|&index| self.is_esc(index))
        };
        self.pending = Some(PendingTouch {
            slot,
            deadline_ms: now + self.config.two_finger_window_ms,
            dark: !self.visible,
            button,
            x,
        });
        self.contacts.insert(slot, Contact::Pending);
        if let Some(index) = button {
            if self.visible {
                // Highlight at once. Only the key event waits for the window.
                self.active_button = button;
                if let Some(key) = self.layout.buttons.get(index) {
                    self.anim.start_ripple(Ripple { left: key.left, right: key.right, x: x as f32, y: y as f32, start_ms: now });
                }
                self.present_keys()?;
            } else {
                self.show_dark_esc(index)?;
            }
        }
        Ok(())
    }

    /// Volumen o brillo mantenido: repite ±1 % acelerando, con el overlay
    /// de nivel como indicador.
    fn level_hold_due(&mut self, now: u64) -> Result<()> {
        let Some(hold) = self.level_hold.as_ref().filter(|hold| now >= hold.due_ms) else {
            return Ok(());
        };
        let (control, delta, slot) = (hold.control, hold.delta, hold.slot);
        let start = match hold.start_ms {
            Some(start) => start,
            None => {
                let level = levels::read_control(control);
                if level.is_none() {
                    self.level_hold = None;
                    self.contacts.insert(slot, Contact::Cancelled);
                    return Ok(());
                }
                self.known_levels[control.index()] = level;
                if let Some(hold) = self.level_hold.as_mut() {
                    hold.start_ms = Some(now);
                    hold.level = level;
                }
                let kind = if control == layout::Control::Volume {
                    LevelKind::Volume
                } else {
                    LevelKind::Brightness
                };
                self.active_button = None;
                self.slider_shown = true;
                self.begin_level(kind)?;
                self.level.percent = level;
                now
            }
        };
        let Some(hold) = self.level_hold.as_mut() else {
            return Ok(());
        };
        if let Some(level) = hold.level {
            let new = levels::stepped(level, delta);
            if new == level {
                if !hold.stop_felt {
                    hold.stop_felt = true;
                    self.haptic.firm();
                }
            } else {
                hold.level = Some(new);
                hold.stop_felt = false;
                levels::set_control(control, new);
                self.level.percent = Some(new);
                self.known_levels[control.index()] = Some(new);
                if control == layout::Control::Volume {
                    self.level.muted = new == 0;
                }
                self.level_dirty = true;
                if levels::repeat_interval_ms(now.saturating_sub(start)) >= 90 || new.is_multiple_of(5) {
                    self.haptic.click();
                }
            }
        }
        hold.due_ms = now + levels::repeat_interval_ms(now.saturating_sub(start));
        self.overlay_hide_ms = None;
        self.flush_level()
    }

    fn start_swipe(&mut self, pending: PendingTouch, slot: u32) -> Result<()> {
        let (kind, step) = if pending.dark {
            (SwipeKind::Volume, self.config.volume_swipe_step_px)
        } else {
            (SwipeKind::Mode, self.config.mode_swipe_px)
        };
        // Two fingers are a swipe, not a tap on a key.
        self.anim.cancel_ripple();
        self.contacts.insert(pending.slot, Contact::Swipe);
        self.contacts.insert(slot, Contact::Swipe);
        self.swipe = Some(Swipe::new(kind, self.swipe_centroid(), f64::from(step)));
        if pending.dark {
            return self.begin_level(LevelKind::Volume);
        }
        if pending.button.is_some() {
            self.active_button = None;
            self.present_keys()?;
        }
        Ok(())
    }

    /// Three fingers on the dark bar always mean brightness.
    fn join_dark_swipe(&mut self, slot: u32) -> Result<()> {
        if self
            .swipe
            .is_some_and(|swipe| swipe.kind == SwipeKind::Brightness)
        {
            self.contacts.insert(slot, Contact::Cancelled);
            return Ok(());
        }
        self.contacts.insert(slot, Contact::Swipe);
        self.swipe = Some(Swipe::new(
            SwipeKind::Brightness,
            self.swipe_centroid(),
            f64::from(self.config.brightness_swipe_step_px),
        ));
        self.begin_level(LevelKind::Brightness)
    }

    fn swipe_span(&self) -> (f64, f64) {
        let xs = self
            .contacts
            .iter()
            .filter(|(_, contact)| matches!(contact, Contact::Swipe))
            .filter_map(|(slot, _)| self.positions.get(slot).copied());
        xs.fold((f64::MAX, f64::MIN), |(first, last), x| {
            (first.min(x), last.max(x))
        })
    }

    fn swipe_centroid(&self) -> f64 {
        let xs: Vec<f64> = self
            .contacts
            .iter()
            .filter(|(_, contact)| matches!(contact, Contact::Swipe))
            .filter_map(|(slot, _)| self.positions.get(slot).copied())
            .collect();
        xs.iter().sum::<f64>() / xs.len().max(1) as f64
    }

    /// Turns a first touch whose window has expired into its single-finger
    /// meaning: a wake on the dark bar, a held key on the lit bar.
    fn resolve_pending(&mut self, now: u64) -> Result<()> {
        let Some(pending) = self.pending.filter(|pending| now >= pending.deadline_ms) else {
            return Ok(());
        };
        self.pending = None;
        if pending.dark && pending.button.is_some() {
            self.contacts.insert(pending.slot, Contact::DarkEsc);
            self.keyboard.press(Key::Esc)?;
            self.haptic.key_press();
            return Ok(());
        }
        if pending.dark {
            self.contacts.insert(pending.slot, Contact::Wake);
            return self.wake(true);
        }
        if self.hold_workspaces(pending) {
            return Ok(());
        }
        match pending.button {
            Some(index) if self.media_direction(index).is_some() => {
                // Stays highlighted. The action is decided on release or hold.
                let touched = pending.deadline_ms - self.config.two_finger_window_ms;
                self.contacts
                    .insert(pending.slot, Contact::MediaHold(index));
                self.media_hold = Some(MediaHold {
                    forward: self.media_direction(index) == Some(true),
                    next_ms: touched + MEDIA_HOLD_MS,
                    seeking_since: None,
                    player: None,
                });
                self.arm_deadline(now);
                Ok(())
            }
            Some(index) if self.held_control(index).is_some() => {
                let (control, delta) = self.held_control(index).expect("checked by the guard");
                let touched = pending.deadline_ms - self.config.two_finger_window_ms;
                self.contacts.insert(pending.slot, Contact::LevelHold(index));
                self.level_hold = Some(LevelHold {
                    slot: pending.slot,
                    control,
                    delta,
                    due_ms: touched + self.config.hold_slider_ms,
                    start_ms: None,
                    level: None,
                    stop_felt: false,
                });
                Ok(())
            }
            Some(index) if self.hold_to_act(index).is_some() => {
                let touched = pending.deadline_ms - self.config.two_finger_window_ms;
                self.contacts
                    .insert(pending.slot, Contact::CaffeineHold);
                self.caffeine_due = Some((pending.slot, index, touched, now + CAFFEINE_FRAME_MS, 0));
                self.canvas.hold_progress = Some((index, 0.0));
                eprintln!("kait2en-touchbar-plus: hold armed");
                Ok(())
            }
            Some(index)
                if matches!(
                    self.layout.buttons.get(index).map(|button| button.action),
                    Some(Action::Item(item)) if self.items.get(item) == Some(&ItemKind::Pomodoro)
                ) =>
            {
                let touched = pending.deadline_ms - self.config.two_finger_window_ms;
                self.contacts
                    .insert(pending.slot, Contact::PomoHold(index, touched));
                Ok(())
            }
            Some(index) if self.layout.now_playing_index() == Some(index) => {
                let x = self.positions.get(&pending.slot).copied().unwrap_or_default();
                self.contacts.insert(pending.slot, Contact::Scrub(index));
                self.scrub = Some(Scrub { start_x: x, x });
                self.haptic.key_press();
                Ok(())
            }
            Some(index) => {
                self.contacts.insert(pending.slot, Contact::Button(index));
                self.press_button(index, now)
            }
            None => {
                self.contacts.insert(pending.slot, Contact::Cancelled);
                Ok(())
            }
        }
    }

    fn track_changed(&mut self, track: Track) -> Result<()> {
        let now = self.now_ms();
        // A notification card keeps its own timeline; the track is not shown over it.
        if self.toast.as_ref().is_some_and(|toast| toast.card.is_some()) {
            return Ok(());
        }
        if let Some(toast) = self.toast.as_mut() {
            toast.track = track;
            toast.start_ms = now.saturating_sub(TRACK_FADE_MS);
            return self.track_frame(now);
        }
        // Only on a quiet dark bar: never over keys, gestures or Touch ID.
        // The esc key from activity stays and is drawn alongside.
        if self.visible
            || self.screen_off()
            || (self.overlay_shown && !self.activity_esc_shown)
            || self.touch_id != TouchIdState::Idle
            || !self.contacts.is_empty()
        {
            return Ok(());
        }
        self.refresh_key_level();
        self.toast = Some(TrackToast {
            track,
            start_ms: now,
            next_ms: None,
            layout: self.track_keys(),
            pressed: None,
            notice: false,
            card: None,
            replaced: None,
            hold_ms: 0,
        });
        self.track_frame(now)
    }

    /// Draws the track overlay for `now` and schedules the next frame: about
    /// 30 fps while fading, nothing while it holds or a key is pressed.
    fn track_frame(&mut self, now: u64) -> Result<()> {
        if self.toast.as_ref().is_some_and(|toast| toast.card.is_some()) {
            return self.notice_frame(now);
        }
        let Some(toast) = self.toast.as_mut() else {
            return Ok(());
        };
        let elapsed = now.saturating_sub(toast.start_ms);
        let fade = if self.profile != Profile::Performance { 0 } else { TRACK_FADE_MS };
        let fade_out = fade + TRACK_HOLD_MS;
        let (opacity, next) = if toast.pressed.is_some() {
            (1.0, None)
        } else if elapsed < fade {
            (
                elapsed as f32 / fade as f32,
                Some(now + TRACK_FRAME_MS),
            )
        } else if elapsed < fade_out {
            (1.0, Some(toast.start_ms + fade_out))
        } else if elapsed < fade_out + fade {
            (
                1.0 - (elapsed - fade_out) as f32 / fade as f32,
                Some(now + TRACK_FRAME_MS),
            )
        } else {
            return self.toast_done();
        };
        // Smoothstep, so the fades start and end softly.
        let eased = opacity * opacity * (3.0 - 2.0 * opacity);
        toast.next_ms = next;
        let (track, pressed, keys) = (toast.track.clone(), toast.pressed, toast.layout);
        let esc = self
            .activity_esc_shown
            .then(|| {
                self.layout
                    .buttons
                    .iter()
                    .find(|button| button.action == Action::Key(Key::Esc))
                    .copied()
            })
            .flatten()
            .map(|button| (button, (self.escape_opacity * 100.0).round() as u32));
        self.canvas.track(
            &track.artist,
            &track.title,
            (eased * 100.0).round() as u32,
            pressed,
            keys,
            esc,
        );
        self.present_overlay()
    }

    /// The overlay is over: back to the keys, the activity key or the dark bar.
    fn toast_done(&mut self) -> Result<()> {
        self.toast = None;
        if self.visible {
            return self.present_keys();
        }
        if self.activity_esc_shown {
            return self.render_activity_esc();
        }
        self.hide_overlay()
    }

    /// La tarjeta deja visible y usable el strip derecho (modo Media).
    fn notice_keeps_strip(&self) -> bool {
        self.visible && self.state.mode == Mode::Media
    }

    /// Dónde termina la tarjeta; más allá queda el strip si se conserva.
    fn notice_zone_right(&self) -> f32 {
        if self.notice_keeps_strip() {
            // `zone.1` deja un hueco antes del strip y los botones de la zona
            // pueden pasarlo: la tarjeta llega hasta el primer botón del strip.
            let from = self.layout.zone.1.saturating_add(renderer::GROUP_GAP);
            let strip_left = self.layout.buttons.iter().map(|b| b.left).filter(|&left| left >= from).min();
            f32::from(strip_left.unwrap_or(self.layout.zone.1))
        } else {
            f32::from(self.layout.zone.1.max(self.canvas.width / 2))
        }
    }

    /// One frame of the notification card: 30 fps while it moves, a slower
    /// pace while it holds and its bar runs down.
    fn notice_frame(&mut self, now: u64) -> Result<()> {
        let Some(toast) = self.toast.as_mut() else {
            return Ok(());
        };
        let elapsed = now.saturating_sub(toast.start_ms);
        if elapsed >= NOTICE_ENTER_MS + toast.hold_ms + NOTICE_EXIT_MS {
            return self.toast_done();
        }
        let enter = (elapsed as f32 / NOTICE_ENTER_MS as f32).min(1.0);
        let leave = (elapsed.saturating_sub(NOTICE_ENTER_MS + toast.hold_ms) as f32 / NOTICE_EXIT_MS as f32).min(1.0);
        let remain = 1.0 - (elapsed.saturating_sub(NOTICE_ENTER_MS) as f32 / toast.hold_ms as f32).min(1.0);
        let swap = toast
            .replaced
            .as_ref()
            .map(|(_, at)| now.saturating_sub(*at) as f32 / NOTICE_SWAP_MS as f32)
            .filter(|t| *t < 1.0);
        if swap.is_none() {
            toast.replaced = None;
        }
        let moving = enter < 1.0 || leave > 0.0 || swap.is_some();
        toast.next_ms = Some(now + if moving { TRACK_FRAME_MS } else { NOTICE_HOLD_FRAME_MS });
        // Below performance: one still frame until it goes.
        let (enter, leave, remain, swap) = if self.profile != Profile::Performance {
            toast.next_ms = Some(toast.start_ms + NOTICE_ENTER_MS + toast.hold_ms + NOTICE_EXIT_MS);
            (1.0, 0.0, 1.0, None)
        } else {
            (enter, leave, remain, swap)
        };
        let card = toast.card.clone().expect("a card toast has its card");
        let old = toast.replaced.as_ref().map(|(old, _)| old.clone());
        let scroll_ms = if self.profile != Profile::Performance { 0 } else { elapsed.saturating_sub(NOTICE_ENTER_MS) };
        let motion = renderer::NoticeMotion { enter, leave, remain, swap, scroll_ms };
        let keep_strip = self.notice_keeps_strip();
        let zone_right = self.notice_zone_right();
        self.canvas.notice_card(&card, old.as_ref(), motion, zone_right, keep_strip);
        self.present_overlay()
    }

    /// The overlay's previous key takes the first key slot after esc. Next
    /// mirrors it on the right, as if an invisible esc sat there too. The
    /// keys stay in fixed places, esc keeps working and the text centers on
    /// the bar.
    fn track_keys(&self) -> TrackLayout {
        // Taken from the media row, whose keys fill the whole bar.
        let media = Layout::new(Mode::Media, self.canvas.width, self.physical_escape);
        let first = &media.buttons[usize::from(!self.physical_escape)];
        let width = self.canvas.width;
        TrackLayout {
            prev: (first.left, first.right),
            next: (width - first.right, width - first.left),
        }
    }

    fn show_dark_esc(&mut self, index: usize) -> Result<()> {
        self.refresh_key_level();
        self.level_kind = None;
        self.activity_esc_shown = self.config.activity_backlight;
        self.escape_fade = None;
        self.escape_opacity = 1.0;
        self.level_fade_start_ms = None;
        self.level_frame_ms = None;
        self.toast = None;
        self.overlay_hide_ms = None;
        self.canvas.single_key(&self.layout, index, true, 100);
        self.present_overlay()
    }

    fn begin_level(&mut self, kind: LevelKind) -> Result<()> {
        self.refresh_key_level();
        self.toast = None;
        self.level_kind = Some(kind);
        self.activity_esc_shown = false;
        self.escape_fade = None;
        self.escape_opacity = 0.0;
        self.level_fade_start_ms = None;
        self.level_frame_ms = None;
        self.level = self.level_cache[cache_slot(kind)];
        self.level_stepped = false;
        self.level_stop_felt = false;
        self.level_reader.request(kind);
        self.level_fingers = self.swipe_span();
        self.update_level_side(self.now_ms(), true);
        self.overlay_hide_ms = None;
        self.level_dirty = true;
        Ok(())
    }

    /// Places the feedback on the side of the fingers with more room. A
    /// change crossfades unless `snap` is set.
    fn update_level_side(&mut self, now: u64, snap: bool) {
        let centre = (self.level_fingers.0 + self.level_fingers.1) / 2.0;
        let middle = f64::from(self.canvas.width) / 2.0;
        // Progress so far counts towards the old target.
        self.advance_level_side(now);
        let margin = if snap { 0.0 } else { LEVEL_SIDE_HYSTERESIS_PX };
        if centre < middle - margin {
            self.level_right_target = true;
        } else if centre >= middle + margin {
            self.level_right_target = false;
        }
        if snap || self.reduced() {
            self.level_right = f32::from(u8::from(self.level_right_target));
        }
        if self.level_right != f32::from(u8::from(self.level_right_target)) {
            self.level_frame_ms.get_or_insert(now + LEVEL_FRAME_MS);
        }
    }

    /// Moves the side crossfade on to `now`. Returns whether it still runs.
    fn advance_level_side(&mut self, now: u64) -> bool {
        let target = f32::from(u8::from(self.level_right_target));
        let step = now.saturating_sub(self.level_right_ms) as f32 / LEVEL_SIDE_FADE_MS as f32;
        self.level_right_ms = now;
        self.level_right = if self.level_right < target {
            (self.level_right + step).min(target)
        } else {
            (self.level_right - step).max(target)
        };
        self.level_right != target
    }

    /// Draws the level feedback if anything changed since the last frame.
    fn flush_level(&mut self) -> Result<()> {
        if !std::mem::take(&mut self.level_dirty) {
            return Ok(());
        }
        let Some(kind) = self.level_kind.filter(|_| !self.visible || self.slider_shown) else {
            return Ok(());
        };
        let now = self.now_ms();
        self.advance_level_side(now);
        let right = self.level_right * self.level_right * (3.0 - 2.0 * self.level_right);
        let opacity = self.level_fade_start_ms.map_or(100, |start| {
            let elapsed = self.now_ms().saturating_sub(start).min(LEVEL_FADE_MS);
            let opacity = 1.0 - elapsed as f32 / LEVEL_FADE_MS as f32;
            (opacity * opacity * (3.0 - 2.0 * opacity) * 100.0).round() as u32
        });
        self.canvas.level(
            kind,
            self.level.percent,
            self.level.muted,
            (self.level_fingers.0 as f32, self.level_fingers.1 as f32),
            right,
            opacity,
        );
        self.present_overlay()
    }

    /// Shows whatever the canvas holds on the otherwise dark bar.
    fn present_overlay(&mut self) -> Result<()> {
        self.display
            .present(&self.canvas.pixels, self.canvas.width, self.canvas.height)?;
        if self.visible {
            return Ok(());
        }
        if !self.overlay_shown {
            self.backlight.set(self.lit_brightness())?;
            self.overlay_shown = true;
        }
        Ok(())
    }

    fn hide_overlay(&mut self) -> Result<()> {
        self.overlay_hide_ms = None;
        self.level_kind = None;
        self.toast = None;
        self.level_poll_ms = None;
        self.level_fade_start_ms = None;
        self.level_frame_ms = None;
        self.activity_esc_shown = false;
        self.escape_fade = None;
        self.escape_opacity = 0.0;
        if std::mem::take(&mut self.slider_shown) {
            return self.present_keys();
        }
        if !self.overlay_shown || self.visible {
            return Ok(());
        }
        self.overlay_shown = false;
        self.canvas.clear();
        self.display
            .present(&self.canvas.pixels, self.canvas.width, self.canvas.height)?;
        self.backlight.set(0)
    }

    fn poll_level(&mut self, now: u64) {
        self.level_poll_ms = (now < self.level_poll_until_ms).then_some(now + LEVEL_POLL_MS);
        if let Some(kind) = self.level_kind {
            self.level_reader.request(kind);
        }
    }

    fn levels_read(&mut self) {
        let now = self.now_ms();
        let results: Vec<_> = self.level_reader.results().collect();
        for (kind, level) in results {
            self.level_cache[cache_slot(kind)] = level;
            if let Some(percent) = level.percent {
                let control = match kind {
                    LevelKind::Volume => layout::Control::Volume,
                    LevelKind::Brightness => layout::Control::Brightness,
                };
                self.known_levels[control.index()] = Some(if level.muted { 0 } else { percent });
            }
            if self.level_kind != Some(kind) || level == self.level {
                continue;
            }
            // La lectura asíncrona no debe pisar el valor que se está subiendo.
            if self
                .level_hold
                .as_ref()
                .is_some_and(|h| h.start_ms.is_some())
            {
                continue;
            }
            self.level = level;
            self.level_dirty = true;
            // Reaching a stop is only known once the desktop has applied
            // the key, so the firm click follows the read.
            if !at_stop(kind, level, None) {
                self.level_stop_felt = false;
            } else if self.level_stepped && !self.level_stop_felt {
                self.level_stop_felt = true;
                self.haptic.firm();
            }
            // Keep a lingering overlay alive until the value has settled.
            self.overlay_hide_ms = self
                .overlay_hide_ms
                .map(|deadline| deadline.max(now + LEVEL_POLL_MS));
        }
    }

    /// Follows the keyboard backlight. Returns whether the level changed.
    fn refresh_key_level(&mut self) -> bool {
        let level = if self.config.follow_keyboard_backlight {
            kbdlight::key_level().unwrap_or(100)
        } else {
            100
        };
        if level == self.key_level {
            return false;
        }
        self.key_level = level;
        self.canvas.set_level(level);
        true
    }

    fn step_keyboard_backlight(&mut self, up: bool) -> Result<()> {
        // During an idle fade the LED is not at the level the user chose.
        let chosen = (self.backlight_fade.is_some() || self.activity_dimmed)
            .then_some(self.activity_restore_brightness)
            .flatten();
        let current = match chosen {
            Some(level) => level,
            None => kbdlight::brightness()?,
        };
        let level = kbdlight::stepped(current, kbdlight::maximum_brightness()?, up);
        kbdlight::set_brightness(level)?;
        self.backlight_fade = None;
        self.activity_dimmed = false;
        self.activity_current_brightness = Some(level);
        self.activity_restore_brightness = Some(level);
        self.refresh_key_level();
        Ok(())
    }

    fn keyboard_backlight_changed(&mut self) -> Result<()> {
        if let Ok(brightness) = kbdlight::brightness() {
            let chosen = self.backlight_fade.is_none()
                && !self.activity_dimmed
                && self.activity_current_brightness != Some(brightness);
            self.activity_current_brightness = Some(brightness);
            if chosen {
                // Un cambio ajeno al fade (panel, teclas, GNOME) es el nivel a restaurar, incluso 0.
                self.activity_restore_brightness = Some(brightness);
            }
            if self.activity_dimmed && self.backlight_fade.is_none() && brightness > 0 {
                self.activity_restore_brightness = Some(brightness);
                self.activity_dimmed = false;
                self.user_activity(self.now_ms(), true)?;
            }
        }
        // An idle fade is not a level the user chose.
        let percent = if self.backlight_fade.is_none() && !self.activity_dimmed {
            kbdlight::percent()
        } else {
            self.known_levels[2]
        };
        let moved = std::mem::replace(&mut self.known_levels[2], percent) != percent;
        let changed = self.refresh_key_level() || moved;
        if self.touch_id != TouchIdState::Idle {
            return Ok(());
        }
        if self.activity_esc_shown && changed {
            return self.render_activity_esc();
        }
        if !changed {
            return Ok(());
        }
        if self.visible {
            return self.present_keys();
        }
        self.level_dirty = true;
        Ok(())
    }

    /// Backlight level for a lit bar: `active_brightness`, or low (1) while the
    /// display is at 50 % or less when `follow_display_brightness` is set.
    fn lit_brightness(&self) -> u32 {
        let active = self.config.active_brightness;
        let low = self.config.follow_display_brightness
            && levels::brightness().percent.is_some_and(|percent| percent <= 50);
        if low || self.profile == Profile::Saver { active.min(1) } else { active }
    }

    /// Restores full brightness and rearms the idle dimming.
    fn touch_dim(&mut self, now: u64) {
        if self.dimmed {
            self.dimmed = false;
            // Not read while dimmed: they may have changed meanwhile.
            self.toggles_next_ms = Some(now);
            if let Err(error) = self.backlight.set(self.lit_brightness()) {
                eprintln!("kait2en-touchbar-plus: undim Touch Bar: {error:#}");
            }
        }
        let (dim, off) = power::idle_limits(self.config.dim_after_ms, self.config.off_after_ms, self.profile);
        self.dim_deadline_ms = (self.visible && dim > 0).then(|| now + dim);
        self.off_deadline_ms = (self.visible && off > 0).then(|| now + off);
    }

    fn dim_if_due(&mut self, now: u64) {
        if self.off_deadline_ms.is_some_and(|deadline| now >= deadline) {
            self.off_deadline_ms = None;
            if self.visible && self.touch_id == TouchIdState::Idle {
                eprintln!("kait2en-touchbar-plus: off after idle");
                if let Err(error) = self.go_dark(false) {
                    eprintln!("kait2en-touchbar-plus: darken Touch Bar after idle: {error:#}");
                }
            }
            return;
        }
        if self.dim_deadline_ms.is_some_and(|deadline| now >= deadline) {
            self.dim_deadline_ms = None;
            if self.visible && self.touch_id == TouchIdState::Idle {
                self.dimmed = true;
                eprintln!("kait2en-touchbar-plus: dim");
                if let Err(error) = self.backlight.set(self.config.dim_brightness) {
                    eprintln!("kait2en-touchbar-plus: dim Touch Bar: {error:#}");
                }
            }
        }
    }

    fn shift_if_due(&mut self, now: u64) -> Result<()> {
        if !self.shift_next_ms.is_some_and(|deadline| now >= deadline) {
            return Ok(());
        }
        self.shift_next_ms = Some(now + self.config.pixel_shift_interval_ms);
        self.shift_index = (self.shift_index + 1) % display::SHIFT_CYCLE.len();
        let (dx, dy) = display::SHIFT_CYCLE[self.shift_index];
        self.display.set_shift(dx, dy);
        eprintln!("kait2en-touchbar-plus: shift=({dx},{dy})");
        if self.visible && self.touch_id == TouchIdState::Idle && self.layer_fade.is_none() && self.toast.is_none() {
            self.present_keys()?;
        }
        Ok(())
    }

    fn user_activity(&mut self, now: u64, show_esc: bool) -> Result<()> {
        self.touch_dim(now);
        hilda::activity(false);
        atspi::input();
        if !self.config.activity_backlight {
            return Ok(());
        }
        self.activity_deadline_ms = Some(now + self.config.activity_timeout_ms);
        let fading_out = self
            .backlight_fade
            .as_ref()
            .is_some_and(|fade| fade.to == 0);
        if self.activity_dimmed || fading_out {
            let brightness = match self.activity_restore_brightness {
                Some(0) => None, // El usuario lo dejó apagado: no se re-enciende.
                Some(brightness) => Some(brightness),
                None => match self
                    .activity_max_brightness
                    .map(Ok)
                    .unwrap_or_else(kbdlight::maximum_brightness)
                {
                    Ok(brightness) if brightness > 0 => {
                        self.activity_max_brightness = Some(brightness);
                        Some(brightness)
                    }
                    Ok(_) => None,
                    Err(error) => {
                        eprintln!("kait2en-touchbar-plus: read maximum keyboard brightness: {error:#}");
                        None
                    }
                },
            };
            if let Some(brightness) = brightness {
                let already_fading_in = self
                    .backlight_fade
                    .as_ref()
                    .is_some_and(|fade| fade.to == brightness && brightness > 0);
                if !already_fading_in {
                    let current = self.activity_current_brightness.unwrap_or(0);
                    self.start_backlight_fade(now, current, brightness);
                }
            }
        }
        if self.visible {
            self.arm_deadline(now);
        } else if show_esc && self.touch_id == TouchIdState::Idle {
            self.show_activity_esc()?;
        }
        Ok(())
    }

    fn show_activity_esc(&mut self) -> Result<()> {
        if self.visible || self.touch_id != TouchIdState::Idle {
            return Ok(());
        }
        if self.activity_esc_shown {
            if self.escape_fade.as_ref().is_some_and(|fade| fade.to <= 0.0) {
                self.start_escape_fade(self.now_ms(), self.escape_opacity, 1.0);
            }
            return Ok(());
        }
        let Some(index) = self
            .layout
            .buttons
            .iter()
            .position(|button| button.action == Action::Key(Key::Esc))
        else {
            return Ok(());
        };
        // A track overlay stays and draws the esc key with it.
        self.level_kind = None;
        self.overlay_hide_ms = None;
        self.level_fade_start_ms = None;
        self.level_frame_ms = None;
        self.refresh_key_level();
        self.activity_esc_shown = true;
        self.start_escape_fade(self.now_ms(), self.escape_opacity, 1.0);
        self.render_activity_esc_with_index(index)
    }

    fn activity_timeout(&mut self) {
        self.activity_deadline_ms = None;
        if self.visible && self.touch_id == TouchIdState::Idle && !self.config.always_on
            && let Err(error) = self.go_dark(false) {
                eprintln!("kait2en-touchbar-plus: darken Touch Bar after inactivity: {error:#}");
            }
        if self.dims_keyboard {
            match kbdlight::brightness() {
                Ok(brightness) => {
                    self.activity_current_brightness = Some(brightness);
                    if brightness > 0 {
                        self.activity_restore_brightness = Some(brightness);
                        self.start_backlight_fade(self.now_ms(), brightness, 0);
                    } else {
                        self.backlight_fade = None;
                        self.activity_dimmed = true;
                    }
                }
                Err(error) => {
                    eprintln!("kait2en-touchbar-plus: read keyboard brightness before dimming: {error:#}")
                }
            }
        }
        if self.activity_esc_shown {
            self.start_escape_fade(self.now_ms(), self.escape_opacity, 0.0);
        }
    }

    fn start_backlight_fade(&mut self, now: u64, from: u32, to: u32) {
        if from == to {
            self.activity_current_brightness = Some(to);
            self.activity_dimmed = to == 0;
            self.backlight_fade = None;
            return;
        }
        self.backlight_fade = Some(BacklightFade {
            start_ms: now,
            next_ms: now,
            from,
            to,
        });
    }

    fn start_escape_fade(&mut self, now: u64, from: f32, to: f32) {
        if (from - to).abs() < f32::EPSILON {
            self.escape_opacity = to;
            self.escape_fade = None;
            return;
        }
        self.escape_fade = Some(EscapeFade {
            start_ms: now,
            next_ms: now,
            from,
            to,
        });
    }

    fn render_activity_esc(&mut self) -> Result<()> {
        let Some(index) = self
            .layout
            .buttons
            .iter()
            .position(|button| button.action == Action::Key(Key::Esc))
        else {
            return Ok(());
        };
        self.render_activity_esc_with_index(index)
    }

    fn render_activity_esc_with_index(&mut self, index: usize) -> Result<()> {
        if self.toast.is_some() {
            return self.track_frame(self.now_ms());
        }
        self.canvas.single_key(
            &self.layout,
            index,
            false,
            (self.escape_opacity * 100.0).round() as u32,
        );
        self.present_overlay()
    }

    fn advance_backlight_fade(&mut self, now: u64) {
        let Some(fade) = self.backlight_fade.as_mut() else {
            return;
        };
        if now < fade.next_ms {
            return;
        }
        let elapsed = now.saturating_sub(fade.start_ms).min(ACTIVITY_FADE_MS);
        let progress = elapsed as f32 / ACTIVITY_FADE_MS as f32;
        let eased = progress * progress * (3.0 - 2.0 * progress);
        let value = (fade.from as f32 + (fade.to as f32 - fade.from as f32) * eased).round() as u32;
        let target = fade.to;
        fade.next_ms = now + ACTIVITY_FRAME_MS;
        if self.activity_current_brightness != Some(value) {
            match kbdlight::set_brightness(value) {
                Ok(()) => self.activity_current_brightness = Some(value),
                Err(error) => {
                    eprintln!("kait2en-touchbar-plus: fade keyboard backlight: {error:#}");
                    self.backlight_fade = None;
                    return;
                }
            }
        }
        if elapsed >= ACTIVITY_FADE_MS {
            self.activity_current_brightness = Some(target);
            self.activity_dimmed = target == 0;
            self.backlight_fade = None;
        }
    }

    fn advance_escape_fade(&mut self, now: u64) -> Result<()> {
        let Some(fade) = self.escape_fade.as_mut() else {
            return Ok(());
        };
        if now < fade.next_ms {
            return Ok(());
        }
        let elapsed = if self.profile != Profile::Performance {
            ACTIVITY_FADE_MS
        } else {
            now.saturating_sub(fade.start_ms).min(ACTIVITY_FADE_MS)
        };
        let progress = elapsed as f32 / ACTIVITY_FADE_MS as f32;
        let eased = progress * progress * (3.0 - 2.0 * progress);
        self.escape_opacity = fade.from + (fade.to - fade.from) * eased;
        let target = fade.to;
        fade.next_ms = now + ACTIVITY_FRAME_MS;
        self.render_activity_esc()?;
        if elapsed >= ACTIVITY_FADE_MS {
            self.escape_opacity = target;
            self.escape_fade = None;
            if target <= 0.0 {
                if self.toast.is_some() {
                    // The track overlay goes on alone.
                    self.activity_esc_shown = false;
                    self.track_frame(now)?;
                } else {
                    self.hide_overlay()?;
                }
            }
        }
        Ok(())
    }

    fn restore_activity_backlight_on_exit(&mut self) {
        if self.config.activity_backlight
            && (self.activity_dimmed
                || self
                    .backlight_fade
                    .as_ref()
                    .is_some_and(|fade| fade.to == 0))
            && let Some(brightness) = self.activity_restore_brightness
            && let Err(error) = kbdlight::set_brightness(brightness) {
                eprintln!("kait2en-touchbar-plus: restore keyboard brightness on exit: {error:#}");
            }
    }

    fn held_control(&self, index: usize) -> Option<(layout::Control, i32)> {
        self.layout.buttons.get(index).and_then(|button| hold_control(button.action))
    }

    /// `Some(true)` for next, `Some(false)` for previous.
    fn media_direction(&self, index: usize) -> Option<bool> {
        match self.layout.buttons.get(index)?.action {
            Action::Key(Key::NextSong) => Some(true),
            Action::Key(Key::PreviousSong) => Some(false),
            _ => None,
        }
    }

    fn seek_step(&mut self, now: u64) -> Result<()> {
        let Some(mut hold) = self.media_hold.take() else {
            return Ok(());
        };
        let since = match hold.seeking_since {
            Some(since) => since,
            None => {
                // The hold turned into seeking: no track skip on release.
                hold.player = self.mpris.active_player();
                self.haptic.click();
                if self
                    .learner
                    .action(now, self.state.mode, &mut self.state, &self.config)
                {
                    self.save();
                }
                *hold.seeking_since.insert(now)
            }
        };
        let step = if now - since >= SEEK_FAST_AFTER_MS {
            SEEK_FAST_STEP
        } else {
            SEEK_STEP
        };
        let seeked = hold
            .player
            .as_deref()
            .is_some_and(|player| self.mpris.seek(player, step, hold.forward).is_ok());
        if !seeked {
            // No MPRIS player: leave it to whoever handles the seek keys.
            let key = if hold.forward {
                Key::FastForward
            } else {
                Key::Rewind
            };
            self.keyboard.press(key)?;
            self.keyboard.release()?;
        }
        hold.next_ms = now + SEEK_INTERVAL_MS;
        self.arm_deadline(now);
        self.media_hold = Some(hold);
        Ok(())
    }

    fn is_esc(&self, index: usize) -> bool {
        self.layout.buttons.get(index).is_some_and(|button| button.action == Action::Key(Key::Esc))
    }

    /// Redraws the media row when only widget data changed.
    fn refresh_widgets(&mut self) -> Result<()> {
        if self.visible
            && self.state.mode == Mode::Media
            && self.touch_id == TouchIdState::Idle
            && self.toast.is_none()
            && self.level_kind.is_none()
            && !self.overlay_shown
        {
            // Also during a row fade: present_keys redraws its target, or a
            // change arriving then (workspace highlight) would be lost.
            self.present_keys()?;
        }
        Ok(())
    }

    /// Redraws only one widget when the rest of the bar stays as it is, which
    /// costs far less than a whole frame.
    fn refresh_widget(&mut self, kind: renderer::WidgetKind) -> Result<()> {
        let covered = !self.visible
            || self.state.mode != Mode::Media
            || self.touch_id != TouchIdState::Idle
            || self.toast.is_some()
            || self.level_kind.is_some()
            || self.overlay_shown
            || self.slider_shown
            || self.panel.is_some()
            || self.layer_fade.is_some()
            || self.anim.next_ms.is_some();
        let Some(button) = self.layout.widget_button(kind).filter(|_| !covered) else {
            return self.refresh_widgets();
        };
        self.canvas.redraw_widget(&button, kind, &self.widgets);
        self.display.present(&self.canvas.pixels, self.canvas.width, self.canvas.height)
    }

    fn has_monitors(&self) -> bool {
        self.items.iter().any(|item| {
            matches!(
                item,
                ItemKind::Cpu
                    | ItemKind::Memory
                    | ItemKind::Temperature
                    | ItemKind::Fan
                    | ItemKind::Network
            )
        })
    }

    fn widgets_tick(&mut self, now: u64) -> Result<()> {
        if self.clock_next_ms.is_some_and(|due| now >= due) {
            self.clock_next_ms = Some(now + widgets::ms_to_next_minute() + 20);
            let clock = widgets::format_clock(&self.plus.clock_format);
            self.update_next_event()?;
            // With `always_on` the bar may never wake again to see them.
            let recolored = self.reload_theme();
            if recolored || clock != self.widgets.clock {
                self.widgets.clock = clock;
                self.refresh_widgets()?;
            }
        }
        if self.toggles_next_ms.is_some_and(|due| now >= due) {
            if self.visible && self.has_toggles() {
                self.toggles_next_ms = Some(now + match self.profile {
                    Profile::Performance => 10_000,
                    Profile::Balanced => 20_000,
                    Profile::Saver => 60_000,
                });
                // Each read starts processes: none while nobody is looking closely.
                if let Some(bus) = self.bus.as_ref().filter(|_| !self.dimmed) {
                    toggles::refresh(bus);
                }
            } else {
                self.toggles_next_ms = None;
            }
        }
        if self.widgets_next_ms.is_some_and(|due| now >= due) {
            if self.visible && self.profile != Profile::Saver && self.has_monitors() {
                self.widgets_next_ms = Some(now + if self.reduced() { 4_000 } else { 2_000 });
                if self.sampler.sample(&mut self.widgets, now) {
                    self.refresh_widgets()?;
                }
            } else {
                self.widgets_next_ms = None;
            }
        }
        Ok(())
    }

    fn has_now_playing(&self) -> bool {
        self.items.contains(&ItemKind::NowPlaying)
    }

    /// Current position, advanced by the time since it was read.
    fn current_position_us(&self, now: u64) -> i64 {
        let elapsed = if self.player.as_ref().is_some_and(|info| info.playing) {
            now.saturating_sub(self.position_at_ms) as i64 * 1000
        } else {
            0
        };
        self.position_us + elapsed
    }

    /// Shuffle and repeat of the active player, for the buttons beside the
    /// now playing widget. Returns whether anything changed.
    fn player_command(&mut self, command: renderer::PlayerCmd, now: u64) -> Result<()> {
        let Some(player) = self.player.as_ref().map(|info| info.player.clone()) else {
            return Ok(());
        };
        // The player's own signal brings the new value back; the call runs off
        // the main loop so a hung player cannot freeze the bar.
        let (shuffle, repeat) = (!self.layout_ctx.shuffle, (self.layout_ctx.repeat + 1) % 3);
        std::thread::spawn(move || {
            let mut mpris = mpris::Mpris::default();
            let result = match command {
                renderer::PlayerCmd::Shuffle => mpris.set_shuffle(&player, shuffle),
                renderer::PlayerCmd::Repeat => mpris.set_repeat(&player, repeat),
            };
            if let Err(error) = result {
                eprintln!("kait2en-touchbar-plus: player mode: {error:#}");
            }
        });
        self.np_next_ms = Some(now);
        self.refresh_widgets()
    }

    fn read_position(&mut self, now: u64) {
        let Some(player) = self.player.as_ref().map(|info| info.player.clone()) else {
            return;
        };
        if let Some(position) = self.mpris.position(&player) {
            self.position_us = position;
            self.position_at_ms = now;
        }
        self.position_read_ms = now;
    }

    /// Rebuilds what the now playing widget shows.
    fn update_now_playing(&mut self, now: u64) {
        let Some(info) = &self.player else {
            self.widgets.now_playing = None;
            return;
        };
        let track = &info.track;
        let line = if track.artist.is_empty() {
            track.title.clone()
        } else {
            format!("{} - {}", track.artist, track.title)
        };
        let fraction = match &self.scrub {
            Some(scrub) => self.scrub_fraction(scrub.x),
            None => mpris::progress_fraction(self.current_position_us(now), track.length_us),
        };
        let art = self
            .art
            .as_ref()
            .filter(|(url, _)| Some(url) == track.art_url.as_ref())
            .map(|(_, gray)| gray.clone());
        self.widgets.now_playing = Some(widgets::NowPlayingView {
            art,
            line,
            fraction,
            bars: (self.plus.visualizer && self.profile != Profile::Saver && info.playing).then_some(self.viz),
        });
    }

    fn scrub_fraction(&self, x: f64) -> f32 {
        let Some(button) = self.layout.now_playing_index().map(|index| self.layout.buttons[index])
        else {
            return 0.0;
        };
        let has_art = self
            .widgets
            .now_playing
            .as_ref()
            .is_some_and(|view| view.art.is_some());
        let (left, right) = renderer::now_playing_bar(&button, has_art, self.canvas.now_playing_inset());
        (((x as f32) - left) / (right - left).max(1.0)).clamp(0.0, 1.0)
    }

    fn player_changed(&mut self, info: Option<mpris::PlayerInfo>) -> Result<()> {
        let now = self.now_ms();
        let had = self.player.is_some();
        let art_url = info.as_ref().and_then(|info| info.track.art_url.clone());
        let new_art = art_url
            .as_ref()
            .filter(|url| self.art.as_ref().map(|(old, _)| old) != Some(*url))
            .cloned();
        self.player = info;
        self.layout_ctx.player_active = self.player.is_some();
        self.position_us = 0;
        self.position_at_ms = now;
        (self.layout_ctx.shuffle, self.layout_ctx.repeat) = self
            .player
            .as_ref()
            .map_or((false, 0), |info| (info.shuffle, info.repeat));
        self.read_position(now);
        if let (Some(url), Some(bus)) = (new_art, &self.bus) {
            art::load(url, bus.clone());
        }
        self.np_next_ms = Some(now);
        self.update_now_playing(now);
        if had != self.player.is_some() || self.visible {
            self.refresh_widgets()?;
        }
        Ok(())
    }

    fn art_loaded(&mut self, url: String, gray: Vec<u8>) -> Result<()> {
        self.art = Some((url, gray));
        self.update_now_playing(self.now_ms());
        self.refresh_widgets()
    }

    /// Hilda sets the pace: each frame she publishes redraws the bar.
    fn hilda_frame(&mut self, sprite: hilda::Sprite) -> Result<()> {
        self.widgets.hilda = Some(sprite);
        if self.items.contains(&ItemKind::Hilda) {
            self.refresh_widget(renderer::WidgetKind::Hilda)?;
        }
        Ok(())
    }

    fn now_playing_tick(&mut self, now: u64) -> Result<()> {
        if !self.np_next_ms.is_some_and(|due| now >= due) {
            return Ok(());
        }
        let playing = self.player.as_ref().is_some_and(|info| info.playing);
        if !(self.visible && self.has_now_playing() && self.player.is_some()) {
            self.np_next_ms = None;
            return Ok(());
        }
        let saver = self.profile == Profile::Saver;
        let animated = playing && self.plus.visualizer && !self.dimmed && !saver;
        let frame = if self.reduced() { BALANCED_VISUALIZER_FRAME_MS } else { VISUALIZER_FRAME_MS };
        self.np_next_ms = ((playing && !saver) || self.scrub.is_some())
            .then(|| now + if animated { frame } else { 1_000 });
        if playing && now.saturating_sub(self.position_read_ms) >= 5_000 {
            self.read_position(now);
        }
        if animated {
            for bar in &mut self.viz {
                self.viz_seed ^= self.viz_seed << 13;
                self.viz_seed ^= self.viz_seed >> 17;
                self.viz_seed ^= self.viz_seed << 5;
                let target = 3 + (self.viz_seed % 14) as u8;
                *bar = ((u16::from(*bar) * 2 + u16::from(target)) / 3) as u8;
            }
        }
        let before = self.widgets.now_playing.clone();
        self.update_now_playing(now);
        if self.widgets.now_playing != before {
            self.refresh_widget(renderer::WidgetKind::NowPlaying)?;
        }
        Ok(())
    }

    fn toggles_changed(&mut self, states: [bool; 5]) -> Result<()> {
        if self.layout_ctx.toggles != states {
            self.layout_ctx.toggles = states;
            self.refresh_widgets()?;
        }
        Ok(())
    }

    fn workspaces_changed(&mut self, mask: u16, active: u8) -> Result<()> {
        if (self.layout_ctx.workspaces, self.layout_ctx.active_workspace) == (mask, active) {
            return Ok(());
        }
        if active != self.layout_ctx.active_workspace {
            // Back to the active one, also under a finger that was dragging.
            self.layout_ctx.workspace_scroll = None;
            self.workspace_drag = None;
            for contact in self.contacts.values_mut() {
                if matches!(contact, Contact::Workspaces(..)) {
                    *contact = Contact::Cancelled;
                }
            }
        }
        (self.layout_ctx.workspaces, self.layout_ctx.active_workspace) = (mask, active);
        // Cells come and go: with a finger down the redraw waits for its release,
        // so held button indices stay valid.
        if self.contacts.is_empty() {
            self.refresh_widgets()?;
        }
        Ok(())
    }

    fn has_toggles(&self) -> bool {
        self.items.iter().any(|item| matches!(item, ItemKind::Toggle(_)))
    }

    fn events_changed(&mut self, events: Vec<calendar::Event>) -> Result<()> {
        self.events = events;
        self.update_next_event()
    }

    fn update_next_event(&mut self) -> Result<()> {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs() as i64);
        let next = calendar::next_label(&self.events, now, |t| {
            widgets::format_time(Some(t), "%H:%M")
        })
        .unwrap_or_else(|| i18n::t(i18n::Msg::NoEvents).into());
        if self.widgets.next_event.as_deref() != Some(&next) {
            self.widgets.next_event = Some(next);
            self.refresh_widgets()?;
        }
        Ok(())
    }

    fn weather_changed(&mut self, weather: widgets::Weather) -> Result<()> {
        if self.widgets.weather.as_ref() != Some(&weather) {
            self.widgets.weather = Some(weather);
            self.refresh_widgets()?;
        }
        Ok(())
    }

    fn battery_changed(&mut self, percent: u8, charging: bool, discharging: bool) -> Result<()> {
        let unplugged = std::mem::replace(&mut self.discharging, discharging) != discharging;
        if self.widgets.battery != Some((percent, charging)) {
            self.widgets.battery = Some((percent, charging));
            self.island.set_battery(percent, charging, self.now_ms());
            self.refresh_widgets()?;
        } else if !unplugged {
            return Ok(());
        }
        self.update_profile()
    }

    fn item_pressed(&mut self, item: usize) -> Result<()> {
        let Some(kind) = self.items.get(item).cloned() else {
            return Ok(());
        };
        let now = self.now_ms();
        match kind {
            ItemKind::Key(spec) => match &spec.action {
                CustomAction::Send(keys) => self.keyboard.tap_combination(keys)?,
                CustomAction::Run(command) => CustomKey::run(command),
            },
            ItemKind::Toggle(toggle) => {
                if let Some(bus) = &self.bus {
                    toggles::set(toggle, !self.layout_ctx.toggles[toggle.index()], bus);
                    // Some services apply the change after the command returns.
                    self.toggles_next_ms = Some(now + 1_000);
                }
            }
            ItemKind::NowPlaying => {
                if let Some(player) = self.player.as_ref().map(|info| info.player.clone())
                    && let Err(error) = self.mpris.play_pause(&player) {
                        eprintln!("kait2en-touchbar-plus: play/pause: {error:#}");
                    }
            }
            ItemKind::Clock
            | ItemKind::Weather
            | ItemKind::NextEvent
            | ItemKind::Battery
            | ItemKind::Cpu
            | ItemKind::Memory
            | ItemKind::Temperature
            | ItemKind::Fan
            | ItemKind::Network => CustomKey::run(shortcut_command(&kind, hypr::active())),
            ItemKind::Pomodoro => self.pomodoro_tap(now)?,
            ItemKind::Hilda => hilda::touch(),
            ItemKind::Controls => self.toggle_panel(now),
            ItemKind::Emoji => self.open_emoji(now),
            ItemKind::CloseWindow => {
                if hypr::active()
                    && let Err(error) = hypr::close_active_window()
                {
                    eprintln!("kait2en-touchbar-plus: close window: {error:#}");
                }
            }
            ItemKind::Windows => {
                if let Some(bus) = &self.bus {
                    shell::list_windows(bus.clone());
                }
            }
            ItemKind::Apps => {
                if self.switcher.is_some() {
                    return self.switcher_close();
                }
                if let Some(bus) = &self.bus {
                    self.switch_wanted = true;
                    shell::list_apps(bus.clone());
                }
            }
            ItemKind::Transient(key) => self.transient_pressed(key.action, now)?,
            _ => {}
        }
        Ok(())
    }

    /// Widest the windows row goes before it pages.
    const WINDOWS_PER_PAGE: usize = 8;

    fn close_transient(&mut self) -> Result<()> {
        self.switcher = None;
        self.switch_wanted = false;
        if self.transient.take().is_some() {
            self.refresh_widgets()?;
        }
        Ok(())
    }

    fn open_emoji(&mut self, now: u64) {
        let mut order: Vec<usize> = self
            .state
            .recent_emoji
            .iter()
            .copied()
            .filter(|index| *index < self.plus.favorites.len())
            .collect();
        for index in 0..self.plus.favorites.len() {
            if !order.contains(&index) {
                order.push(index);
            }
        }
        let mut items: Vec<ItemKind> = order
            .into_iter()
            .map(|index| {
                ItemKind::Transient(layout::TransientKey {
                    glyph: layout::TransientGlyph::Icon(self.plus.favorites[index].icon),
                    action: layout::TransientAction::Emoji(index),
                })
            })
            .collect();
        items.push(close_key());
        self.transient = Some(Transient {
            items,
            until_ms: now + TRANSIENT_IDLE_MS,
            windows: None,
        });
    }

    fn windows_row(&self, windows: &shell::WindowList, page: usize) -> Vec<ItemKind> {
        let per = Self::WINDOWS_PER_PAGE;
        let mut items: Vec<ItemKind> = windows
            .iter()
            .skip(page * per)
            .take(per)
            .map(|(id, _, title)| {
                let label: String = title.chars().take(12).collect();
                let label = if label.trim().is_empty() { "-".into() } else { label };
                ItemKind::Transient(layout::TransientKey {
                    glyph: layout::TransientGlyph::Text(layout::intern(label.trim_end())),
                    action: layout::TransientAction::Window(*id),
                })
            })
            .collect();
        if windows.len() > per {
            items.push(ItemKind::Transient(layout::TransientKey {
                glyph: layout::TransientGlyph::Icon("chevron-right"),
                action: layout::TransientAction::NextPage,
            }));
        }
        items.push(close_key());
        items
    }

    fn windows_listed(&mut self, windows: Option<shell::WindowList>) -> Result<()> {
        let now = self.now_ms();
        match windows {
            Some(windows) if !windows.is_empty() => {
                let items = self.windows_row(&windows, 0);
                self.transient = Some(Transient {
                    items,
                    until_ms: now + TRANSIENT_IDLE_MS,
                    windows: Some((windows, 0)),
                });
            }
            Some(_) => {}
            None => {
                self.layout_ctx.windows_missing = true;
                self.windows_missing_until_ms = Some(now + 2_000);
            }
        }
        self.refresh_widgets()
    }

    fn transient_pressed(&mut self, action: layout::TransientAction, now: u64) -> Result<()> {
        use layout::TransientAction as A;
        match action {
            A::Suggest(index) => shell::select_suggestion(index),
            A::Emoji(index) => {
                if let Some(favorite) = self.plus.favorites.get(index).cloned() {
                    policy::push_recent(&mut self.state.recent_emoji, index, 12);
                    self.save();
                    self.paste(&favorite.text)?;
                }
                self.transient = None;
                self.restore_dialog_row(now);
            }
            A::Window(id) => {
                std::thread::spawn(move || shell::activate_window(id));
                self.transient = None;
                self.restore_dialog_row(now);
            }
            A::NextPage => {
                let next = self.transient.as_ref().and_then(|t| t.windows.as_ref()).map(
                    |(windows, page)| {
                        let pages = windows.len().div_ceil(Self::WINDOWS_PER_PAGE);
                        (windows.clone(), (page + 1) % pages.max(1))
                    },
                );
                if let Some((windows, page)) = next {
                    let items = self.windows_row(&windows, page);
                    self.transient = Some(Transient {
                        items,
                        until_ms: now + TRANSIENT_IDLE_MS,
                        windows: Some((windows, page)),
                    });
                }
            }
            A::Close => {
                self.switcher = None;
                self.transient = None;
                self.restore_dialog_row(now);
            }
            A::Dialog(index) => {
                if let Some(button) = self.dialog.as_ref().and_then(|d| d.buttons.get(index)) {
                    atspi::press(button);
                }
            }
            A::Label => {}
            A::SwitchApp(index) => self.switcher_pick(index, now)?,
        }
        Ok(())
    }

    fn switcher_close(&mut self) -> Result<()> {
        self.switch_wanted = false;
        if self.switcher.take().is_some() {
            self.transient = None;
            self.restore_dialog_row(self.now_ms());
            return self.refresh_widgets();
        }
        Ok(())
    }

    fn apps_listed(&mut self, apps: Option<shell::AppList>) -> Result<()> {
        let now = self.now_ms();
        if !self.switch_wanted {
            return Ok(());
        }
        self.switch_wanted = false;
        let Some(apps) = apps.filter(|apps| !apps.is_empty()) else {
            return Ok(());
        };
        self.switcher = Some(Switcher { apps });
        self.show_switcher(now);
        self.refresh_widgets()
    }

    fn show_switcher(&mut self, now: u64) {
        let Some(switcher) = &self.switcher else { return };
        self.transient = Some(Transient {
            items: switcher_row(switcher),
            until_ms: now + TRANSIENT_IDLE_MS,
            windows: None,
        });
    }

    /// A touch on an app: focuses its latest window and closes the row.
    fn switcher_pick(&mut self, index: usize, now: u64) -> Result<()> {
        let window = self
            .switcher
            .as_ref()
            .and_then(|switcher| switcher.apps.get(index))
            .and_then(|(_, _, windows)| windows.first())
            .map(|(id, _)| *id);
        self.switcher = None;
        self.transient = None;
        self.restore_dialog_row(now);
        if let Some(id) = window {
            std::thread::spawn(move || shell::activate_window(id));
        }
        self.refresh_widgets()
    }

    /// Shows the buttons of a dialog of the focused window as the bar's row,
    /// and takes the row away when the dialog is gone.
    /// Puts the open dialog's buttons back on the bar after another row closed.
    fn restore_dialog_row(&mut self, now: u64) {
        if self.transient.is_some() {
            return;
        }
        if let Some(open) = self.dialog.as_ref().filter(|open| !open.buttons.is_empty()) {
            let labels: Vec<&str> = open.buttons.iter().map(|button| button.label.as_str()).collect();
            self.transient = Some(Transient {
                items: dialog_row(&open.title, &labels),
                until_ms: now + DIALOG_HOLD_MS,
                windows: None,
            });
        }
    }

    fn dialog_changed(&mut self, dialog: Option<atspi::Dialog>) -> Result<()> {
        let now = self.now_ms();
        match &dialog {
            Some(open) => eprintln!("kait2en-touchbar-plus: dialog with {} buttons", open.buttons.len()),
            None => eprintln!("kait2en-touchbar-plus: dialog closed"),
        }
        let showing = self.transient.as_ref().is_some_and(|transient| {
            transient.items.iter().any(|item| {
                matches!(item, ItemKind::Transient(key) if matches!(key.action, layout::TransientAction::Dialog(_)))
            })
        });
        match &dialog {
            // Emoji, windows and the app switcher keep the row; the dialog
            // comes back when they close.
            Some(open) if !open.buttons.is_empty() && (self.transient.is_none() || showing) => {
                let labels: Vec<&str> = open.buttons.iter().map(|button| button.label.as_str()).collect();
                let items = dialog_row(&open.title, &labels);
                self.transient = Some(Transient {
                    items,
                    until_ms: now + DIALOG_HOLD_MS,
                    windows: None,
                });
            }
            None if showing => self.transient = None,
            _ => {}
        }
        self.dialog = dialog;
        self.refresh_widgets()
    }

    /// Copies `text` through the shell and pastes it into the focused app.
    fn paste(&mut self, text: &str) -> Result<()> {
        if !shell::insert_text(text) {
            self.show_notice("Touch Bar", i18n::t(i18n::Msg::CopyFailed), self.now_ms())?;
            return Ok(());
        }
        let terminal = TERMINALS.contains(&self.focus_app.as_str());
        let keys: &[Key] = if terminal {
            &[Key::LeftCtrl, Key::LeftShift, Key::V]
        } else {
            &[Key::LeftCtrl, Key::V]
        };
        self.keyboard.tap_combination(keys)
    }

    fn pomodoro_tap(&mut self, now: u64) -> Result<()> {
        self.pomodoro.tap(now);
        self.pomodoro_updated(now)
    }

    fn pomodoro_updated(&mut self, now: u64) -> Result<()> {
        self.widgets.pomodoro = Some(self.pomodoro.view());
        self.pomo_next_ms = self.pomodoro.running.then_some(now + 1_000);
        if self.items.contains(&ItemKind::Pomodoro) {
            self.refresh_widgets()
        } else {
            self.island_changed()
        }
    }

    fn pomodoro_tick(&mut self, now: u64) -> Result<()> {
        if !self.pomo_next_ms.is_some_and(|due| now >= due) {
            return Ok(());
        }
        if let Some(phase) = self.pomodoro.advance(now) {
            let text = if phase == pomodoro::Phase::Break {
                i18n::t(i18n::Msg::Break)
            } else {
                i18n::t(i18n::Msg::Work)
            };
            self.show_notice("Pomodoro", text, now)?;
        }
        self.pomodoro_updated(now)
    }

    fn focus_changed(&mut self, app: String) -> Result<()> {
        // A window with no desktop file (`window:<n>`: a popup or helper that
        // flashes focus) is not an app switch; keep the current row.
        if app.starts_with("window:") || app == self.focus_app {
            return Ok(());
        }
        let changed = self.app_zone(&app) != self.app_zone(&self.focus_app);
        self.focus_app = app;
        if !changed {
            return Ok(());
        }
        let now = self.now_ms();
        let idle = self.visible
            && self.state.mode == Mode::Media
            && self.touch_id == TouchIdState::Idle
            && self.transient.is_none()
            && self.suggest.is_none()
            && self.toast.is_none()
            && self.level_kind.is_none()
            && self.contacts.is_empty();
        if idle && self.panel.is_none() {
            // The new keys come in one after another; workspaces and the
            // control strip do not change with the app.
            self.layer_fade = None;
            self.anim.start_cascade(now);
            return self.present_keys();
        }
        self.refresh_widgets()
    }

    fn suggestions_changed(&mut self, items: Vec<String>) -> Result<()> {
        if !self.config.suggestions {
            return Ok(());
        }
        self.suggest = Some(
            items
                .iter()
                .take(5)
                .enumerate()
                .map(|(index, text)| {
                    let label: String = text.chars().take(14).collect();
                    ItemKind::Transient(layout::TransientKey {
                        glyph: layout::TransientGlyph::Text(layout::intern(&label)),
                        action: layout::TransientAction::Suggest(index as u32),
                    })
                })
                .collect(),
        );
        self.refresh_widgets()
    }

    fn suggestions_hidden(&mut self) -> Result<()> {
        if self.suggest.take().is_some() {
            self.refresh_widgets()?;
        }
        Ok(())
    }

    /// A notification or timer message, over the keys or the dark bar.
    /// A plain message (timer, copy failure): `text` as the title, the sender below.
    fn show_notice(&mut self, app: &str, text: &str, now: u64) -> Result<()> {
        let card = renderer::NoticeCard {
            title: one_line(text),
            body: one_line(app),
            icon: renderer::NoticeIcon::Lucide("bell"),
            app: String::new(),
            actions: self.config.island,
        };
        self.show_card(card, now, false)
    }

    /// Shows `card`, or keeps the latest one for later while Touch ID, a slider or the controls panel has the bar. `quiet` skips the haptic tap (an update).
    fn show_card(&mut self, card: renderer::NoticeCard, now: u64, quiet: bool) -> Result<()> {
        if self.screen_off() {
            return Ok(());
        }
        if self.touch_id != TouchIdState::Idle || self.level_kind.is_some() || self.panel.is_some() {
            self.pending_card = Some((card, now + PENDING_CARD_MS));
            self.pending_card_ms = Some(now + PENDING_CARD_POLL_MS);
            return Ok(());
        }
        let over = self.canvas.notice_overflow(&card, self.notice_zone_right());
        let hold_ms = self.config.notice_hold_ms.max(
            renderer::SCROLL_PAUSE_MS + (over * 1000.0 / 50.0) as u64 + renderer::SCROLL_END_MS,
        );
        if let Some(toast) = self.toast.as_mut().filter(|toast| toast.card.is_some()) {
            // Already showing one: swap the text and restart the hold.
            if now.saturating_sub(toast.start_ms) < NOTICE_ENTER_MS + toast.hold_ms {
                toast.hold_ms = hold_ms;
                toast.replaced = toast.card.take().map(|old| (old, now));
                toast.card = Some(card);
                toast.start_ms = now.saturating_sub(NOTICE_ENTER_MS);
                if !quiet {
                    self.haptic.click();
                }
                return self.track_frame(now);
            }
        }
        self.refresh_key_level();
        if !quiet {
            self.haptic.click();
        }
        self.toast = Some(TrackToast {
            track: Track {
                artist: String::new(),
                title: card.title.clone(),
                length_us: None,
                art_url: None,
                track_id: None,
            },
            start_ms: now,
            next_ms: None,
            layout: self.track_keys(),
            pressed: None,
            notice: true,
            card: Some(card),
            replaced: None,
            hold_ms,
        });
        self.track_frame(now)
    }

    /// Shows the notice kept while Touch ID, a slider or the controls panel was up, once they are done.
    fn pending_card_due(&mut self, now: u64) -> Result<()> {
        if !self.pending_card_ms.is_some_and(|due| now >= due) {
            return Ok(());
        }
        self.pending_card_ms = None;
        let Some((card, expires)) = self.pending_card.take() else {
            return Ok(());
        };
        if now >= expires || self.screen_off() {
            return Ok(());
        }
        if self.touch_id != TouchIdState::Idle || self.level_kind.is_some() || self.panel.is_some() {
            // Con el panel en uso la tarjeta espera a que se cierre, sin caducar.
            let expires = if self.panel.is_some() { expires.max(now + PENDING_CARD_MS) } else { expires };
            self.pending_card = Some((card, expires));
            self.pending_card_ms = Some(now + PENDING_CARD_POLL_MS);
            return Ok(());
        }
        self.show_card(card, now, false)
    }

    fn notification(
        &mut self,
        app: String,
        title: String,
        text: String,
        icon: Option<String>,
        replaces: bool,
    ) -> Result<()> {
        // A dark screen shows nothing: GNOME keeps the notice in its list.
        if !self.config.notifications || self.screen_off() {
            return Ok(());
        }
        let now = self.now_ms();
        let (title, body) = if title.trim().is_empty() { (text, String::new()) } else { (title, text) };
        let (title, body) = (one_line(&strip_markup(&title)), one_line(&strip_markup(&body)));
        if title.is_empty() && body.is_empty() {
            return Ok(());
        }
        let icon = match icon {
            Some(path) => renderer::NoticeIcon::App(layout::intern(&path)),
            None => renderer::NoticeIcon::Lucide("bell"),
        };
        // The monitor and the shell extension can both report one notice.
        self.recent_notices.retain(|(_, _, at)| now.saturating_sub(*at) < 1500);
        if self.recent_notices.iter().any(|(t, b, _)| *t == title && *b == body) {
            // The copy with an icon completes a card that showed the bell.
            let showing = self.toast.as_ref().and_then(|toast| toast.card.clone());
            if let Some(shown) = showing.filter(|card| card.title == title && card.icon == renderer::NoticeIcon::Lucide("bell"))
                && icon != renderer::NoticeIcon::Lucide("bell")
                    && let Some(toast) = self.toast.as_mut() {
                        toast.card = Some(renderer::NoticeCard { icon, ..shown });
                    }
            return Ok(());
        }
        if self.recent_notices.len() >= 8 {
            self.recent_notices.pop_front();
        }
        self.recent_notices.push_back((title.clone(), body.clone(), now));
        eprintln!("kait2en-touchbar-plus: notice from {app} ({} chars)", title.len() + body.len());
        let updating = replaces && self.toast.as_ref().is_some_and(|toast| toast.card.is_some());
        self.show_card(renderer::NoticeCard { title, body, icon, app, actions: self.config.island }, now, updating)
    }

    fn transient_tick(&mut self, now: u64) -> Result<()> {
        if self
            .transient
            .as_ref()
            .is_some_and(|transient| now >= transient.until_ms)
        {
            self.close_transient()?;
        }
        if self.windows_missing_until_ms.is_some_and(|due| now >= due) {
            self.windows_missing_until_ms = None;
            self.layout_ctx.windows_missing = false;
            self.refresh_widgets()?;
        }
        Ok(())
    }

    /// The caffeine key was held long enough: switches it while still held.
    fn caffeine_hold_due(&mut self, now: u64) -> Result<()> {
        let Some((slot, index, start, _, stage)) =
            self.caffeine_due.take_if(|(_, _, _, due, _)| now >= *due)
        else {
            return Ok(());
        };
        let elapsed = now.saturating_sub(start);
        let hold = self.hold_to_act(index).unwrap_or(CAFFEINE_HOLD_MS);
        if elapsed < hold {
            // Still counting: the key fills up, and a tap each second.
            let second = (elapsed / CAFFEINE_PULSE_MS) as u8;
            if second > stage {
                self.haptic.click();
            }
            self.canvas.hold_progress = Some((index, elapsed as f32 / hold as f32));
            self.caffeine_due = Some((slot, index, start, now + CAFFEINE_FRAME_MS, second));
            return self.present_keys();
        }
        eprintln!("kait2en-touchbar-plus: hold fired");
        self.canvas.hold_progress = None;
        self.contacts.insert(slot, Contact::Cancelled);
        if let Some(Action::Item(item)) = self.layout.buttons.get(index).map(|button| button.action) {
            self.item_pressed(item)?;
        }
        self.haptic.click();
        self.active_button = None;
        self.present_keys()
    }

    /// How long the key must be held to act, for those that need it.
    fn hold_to_act(&self, index: usize) -> Option<u64> {
        let Some(Action::Item(item)) = self.layout.buttons.get(index).map(|button| button.action) else {
            return None;
        };
        match self.items.get(item)? {
            ItemKind::Toggle(layout::Toggle::Caffeine) => Some(CAFFEINE_HOLD_MS),
            ItemKind::CloseWindow => Some(CLOSE_HOLD_MS),
            _ => None,
        }
    }

    fn press_button(&mut self, index: usize, now: u64) -> Result<()> {
        self.touch_dim(now);
        let Some(action) = self.layout.buttons.get(index).map(|button| button.action) else {
            return Ok(());
        };
        // The desktop applies these and nothing reads the result back.
        match action {
            Action::Key(Key::VolumeUp | Key::VolumeDown | Key::Mute) => self.known_levels[0] = None,
            Action::Key(Key::BrightnessUp | Key::BrightnessDown) => self.known_levels[1] = None,
            _ => {}
        }
        match action {
            // No compositor binds these keys by default, so set the light here.
            Action::Key(key @ (Key::IllumUp | Key::IllumDown)) => {
                if let Err(error) = self.step_keyboard_backlight(key == Key::IllumUp) {
                    eprintln!("kait2en-touchbar-plus: step keyboard backlight: {error:#}");
                }
            }
            Action::Key(key) => self.keyboard.press(key)?,
            // Personal keys act once per tap. Holding repeats nothing.
            Action::Custom(custom) => match self.custom_keys.get(custom).map(|key| &key.action) {
                Some(CustomAction::Send(keys)) => self.keyboard.tap_combination(keys)?,
                Some(CustomAction::Run(command)) => CustomKey::run(command),
                None => {}
            },
            Action::Item(item) => self.item_pressed(item)?,
            Action::Island(press) => self.island_press(press, now)?,
            Action::Player(command) => self.player_command(command, now)?,
            Action::Workspace(id) => {
                if let Err(error) = hypr::focus_workspace(id) {
                    eprintln!("kait2en-touchbar-plus: focus workspace {id}: {error:#}");
                }
            }
        }
        self.haptic.key_press();
        self.active_button = Some(index);
        if self
            .learner
            .action(now, self.state.mode, &mut self.state, &self.config)
        {
            self.save();
        }
        self.arm_deadline(now);
        self.present_keys()
    }

    fn touch_motion(&mut self, slot: u32, x: f64, y: f64) -> Result<()> {
        let now = self.now_ms();
        self.user_activity(now, false)?;
        self.resolve_pending(now)?;
        self.positions.insert(slot, x);
        match self.contacts.get(&slot).copied() {
            Some(Contact::Swipe) => self.swipe_moved(now),
            Some(Contact::NoticeTouch { start_x, .. }) => {
                self.contacts.insert(slot, Contact::NoticeTouch { start_x, x });
                Ok(())
            }
            Some(Contact::Workspaces(..)) => self.workspaces_dragged(slot, x),
            Some(Contact::Pending) => {
                let Some(pending) = self.pending else {
                    return Ok(());
                };
                // On a block that scrolls, moving along it is a drag.
                if (x - pending.x).abs() >= 12.0 && self.hold_workspaces(pending) {
                    return self.workspaces_dragged(slot, x);
                }
                if let Some(index) = pending.button
                    && !self.scrolls(index)
                    && self.layout.hit(x, y, self.canvas.height) != Some(index)
                {
                    if pending.dark {
                        // Slid off the dark esc slot: an ordinary wake touch.
                        self.pending = Some(PendingTouch {
                            button: None,
                            ..pending
                        });
                        return self.hide_overlay();
                    }
                    self.pending = None;
                    self.active_button = None;
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.present_keys()?;
                }
                Ok(())
            }
            Some(Contact::Panel(slider)) => {
                let part = self.panel.as_ref().and_then(|p| p.repeat.as_ref()).map(|r| r.part);
                if self.panel_touch(x, y) != part.map(|part| (slider, part)) {
                    if let Some(panel) = self.panel.as_mut() {
                        panel.repeat = None;
                    }
                    self.contacts.insert(slot, Contact::Cancelled);
                    return self.refresh_widgets();
                }
                Ok(())
            }
            Some(Contact::Scrub(_)) => {
                if let Some(scrub) = self.scrub.as_mut() {
                    scrub.x = x;
                }
                self.np_next_ms = Some(now);
                self.update_now_playing(now);
                self.refresh_widgets()
            }
            Some(Contact::Button(index)) => {
                if self.layout.hit(x, y, self.canvas.height) != Some(index) {
                    self.keyboard.release()?;
                    self.active_button = None;
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.present_keys()?;
                }
                Ok(())
            }
            Some(Contact::TouchIdEsc(index)) => {
                if self.layout.hit(x, y, self.canvas.height) != Some(index) {
                    self.active_button = None;
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.render_touch_id(now)?;
                }
                Ok(())
            }
            Some(Contact::MediaHold(index)) => {
                if self.layout.hit(x, y, self.canvas.height) != Some(index) {
                    self.media_hold = None;
                    self.active_button = None;
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.present_keys()?;
                }
                Ok(())
            }
            Some(Contact::TrackKey(forward)) => {
                let Some(toast) = self.toast.as_mut() else {
                    return Ok(());
                };
                let (left, right) = if forward {
                    toast.layout.next
                } else {
                    toast.layout.prev
                };
                if x < f64::from(left) || x >= f64::from(right) {
                    toast.pressed = None;
                    toast.start_ms = now.saturating_sub(TRACK_FADE_MS);
                    self.contacts.insert(slot, Contact::Cancelled);
                    return self.track_frame(now);
                }
                Ok(())
            }
            Some(Contact::DarkEsc) => {
                if !self
                    .layout
                    .hit(x, y, self.canvas.height)
                    .is_some_and(|index| self.is_esc(index))
                {
                    self.keyboard.release()?;
                    self.contacts.insert(slot, Contact::Cancelled);
                    self.hide_overlay()?;
                    self.show_activity_esc()?;
                }
                Ok(())
            }
            _ => Ok(()),
        }
    }

    fn swipe_moved(&mut self, now: u64) -> Result<()> {
        let centroid = self.swipe_centroid();
        let Some(swipe) = self.swipe.as_mut() else {
            return Ok(());
        };
        let steps = swipe.advance(centroid);
        let kind = swipe.kind;
        let span = self.swipe_span();
        if self.level_kind.is_some()
            && ((span.0 - self.level_fingers.0).abs() >= 3.0
                || (span.1 - self.level_fingers.1).abs() >= 3.0)
        {
            // The feedback follows the fingers.
            self.level_fingers = span;
            self.level_dirty = true;
            self.update_level_side(now, false);
        }
        if steps == 0 {
            return Ok(());
        }
        match kind {
            SwipeKind::Volume | SwipeKind::Brightness => {
                // A fast swipe steps more often than the poll interval, so
                // a pending poll is never pushed back.
                self.level_poll_ms.get_or_insert(now + LEVEL_POLL_MS);
                self.level_poll_until_ms = now + LEVEL_POLL_WINDOW_MS;
                let key = match (kind, steps > 0) {
                    (SwipeKind::Volume, true) => Key::VolumeUp,
                    (SwipeKind::Volume, false) => Key::VolumeDown,
                    (_, true) => Key::BrightnessUp,
                    (_, false) => Key::BrightnessDown,
                };
                for _ in 0..steps.unsigned_abs() {
                    self.keyboard.press(key)?;
                    self.keyboard.release()?;
                }
                self.level_stepped = true;
                // Pushing against a stop clicks firmly once, then stays
                // silent like the level does.
                if self
                    .level_kind
                    .is_some_and(|level_kind| at_stop(level_kind, self.level, Some(steps > 0)))
                {
                    if !std::mem::replace(&mut self.level_stop_felt, true) {
                        self.haptic.firm();
                    }
                } else {
                    self.haptic.click();
                }
                Ok(())
            }
            SwipeKind::Mode => {
                // The rows follow the fingers: swiping left brings in the
                // next row from the right. The ring wraps around.
                let mode = if steps < 0 {
                    self.state.mode.next()
                } else {
                    self.state.mode.previous()
                };
                self.switch_mode(mode, now)?;
                if let Some(fade) = self.layer_fade.as_mut() {
                    fade.confirm = true;
                }
                Ok(())
            }
        }
    }

    fn touch_up(&mut self, slot: u32) -> Result<()> {
        let now = self.now_ms();
        self.resolve_pending(now)?;
        self.positions.remove(&slot);
        match self.contacts.remove(&slot) {
            Some(Contact::NoticeTouch { start_x, x }) => {
                // The dismiss key is the last one of the card.
                let actions = self.toast.as_ref().and_then(|toast| toast.card.as_ref()).is_some_and(|card| card.actions);
                let dismiss = actions && start_x >= f64::from(self.notice_zone_right()) - 92.0;
                if dismiss || (x - start_x).abs() >= 40.0 {
                    // Deslizada: sale con la animación de salida.
                    if let Some(toast) = self.toast.as_mut().filter(|toast| toast.notice) {
                        toast.start_ms = now.saturating_sub(NOTICE_ENTER_MS + toast.hold_ms);
                        self.haptic.click();
                        return self.track_frame(now);
                    }
                    return Ok(());
                }
                // Un toque en un mensaje lleva a la app que lo envió.
                let app = self
                    .toast
                    .as_ref()
                    .and_then(|toast| toast.card.as_ref())
                    .map(|card| card.app.clone())
                    .filter(|app| !app.is_empty());
                if let Some(app) = app {
                    std::thread::spawn(move || shell::focus_app(&app));
                }
                if self.toast.as_ref().is_some_and(|toast| toast.notice) {
                    self.toast_done()?;
                }
            }
            Some(Contact::Pending) => {
                // Lifted within the window: a plain tap.
                if let Some(pending) = self.pending.take() {
                    if pending.dark && pending.button.is_some() {
                        self.keyboard.press(Key::Esc)?;
                        self.keyboard.release()?;
                        self.haptic.key_press();
                        self.haptic.key_release();
                        self.overlay_hide_ms = Some(now + ESC_LINGER_MS);
                    } else if pending.dark {
                        self.wake(true)?;
                    } else if pending.button.is_some_and(|index| self.hold_to_act(index).is_some()) {
                        // A tap is not enough for caffeine: drop the highlight.
                        eprintln!("kait2en-touchbar-plus: tap on a hold key ignored");
                        self.active_button = None;
                        self.present_keys()?;
                    } else if let Some(index) = pending.button {
                        self.press_button(index, now)?;
                        self.keyboard.release()?;
                        self.haptic.key_release();
                        self.active_button = None;
                        self.present_keys()?;
                    }
                }
            }
            Some(Contact::Workspaces(index, scroll)) => {
                if scroll.moved {
                    // Snaps to whole cells from where the finger left it.
                    self.layout_ctx.workspace_scroll = self.workspace_drag.take().map(|first| first.round() as u8);
                } else {
                    self.press_button(index, now)?;
                    self.keyboard.release()?;
                    self.haptic.key_release();
                }
                self.active_button = None;
                self.present_keys()?;
            }
            Some(Contact::Panel(_)) => {
                if let Some(panel) = self.panel.as_mut() {
                    panel.repeat = None;
                    panel.until_ms = now + self.plus.controls.timeout_ms;
                    panel.reread_ms = Some(now + PANEL_REREAD_MS);
                }
                self.refresh_widgets()?;
            }
            Some(Contact::CaffeineHold) => {
                // Lifted before the time was up: nothing changes.
                eprintln!("kait2en-touchbar-plus: released early");
                self.caffeine_due = None;
                self.canvas.hold_progress = None;
                self.active_button = None;
                self.present_keys()?;
            }
            Some(Contact::PomoHold(index, touched)) => {
                if now.saturating_sub(touched) >= self.config.hold_slider_ms {
                    self.pomodoro.reset();
                    self.haptic.click();
                    self.pomodoro_updated(now)?;
                } else {
                    self.press_button(index, now)?;
                    self.keyboard.release()?;
                }
                self.haptic.key_release();
                self.active_button = None;
                self.present_keys()?;
            }
            Some(Contact::LevelHold(index)) => match self.level_hold.take() {
                Some(LevelHold { start_ms: Some(_), .. }) => {
                    self.overlay_hide_ms = Some(now + LEVEL_LINGER_MS);
                    self.touches_armed = true;
                }
                _ => {
                    // Soltado antes de repetir: toque normal de la tecla.
                    self.press_button(index, now)?;
                    self.keyboard.release()?;
                    self.haptic.key_release();
                    self.active_button = None;
                    self.present_keys()?;
                }
            },
            Some(Contact::Scrub(index)) => {
                if let Some(scrub) = self.scrub.take() {
                    if (scrub.x - scrub.start_x).abs() < 12.0 {
                        self.press_button(index, now)?;
                    } else {
                        let fraction = self.scrub_fraction(scrub.x);
                        let target = self.player.as_ref().and_then(|info| {
                            Some((
                                info.player.clone(),
                                info.track.track_id.clone()?,
                                (f64::from(fraction) * info.track.length_us? as f64) as i64,
                            ))
                        });
                        if let Some((player, track_id, micros)) = target {
                            if let Err(error) = self.mpris.set_position(&player, &track_id, micros) {
                                eprintln!("kait2en-touchbar-plus: seek: {error:#}");
                            }
                            self.position_us = micros;
                            self.position_at_ms = now;
                        }
                    }
                }
                self.keyboard.release()?;
                self.haptic.key_release();
                self.active_button = None;
                self.np_next_ms = Some(now);
                self.update_now_playing(now);
                self.present_keys()?;
            }
            Some(Contact::Button(_)) => {
                self.keyboard.release()?;
                self.haptic.key_release();
                self.active_button = None;
                self.present_keys()?;
            }
            Some(Contact::TouchIdEsc(_)) => {
                self.keyboard.press(Key::Esc)?;
                self.keyboard.release()?;
                self.haptic.key_press();
                self.haptic.key_release();
                self.active_button = None;
                self.render_touch_id(now)?;
            }
            Some(Contact::MediaHold(index)) => {
                let seeking = self
                    .media_hold
                    .take()
                    .is_some_and(|hold| hold.seeking_since.is_some());
                if !seeking {
                    self.press_button(index, now)?;
                    self.keyboard.release()?;
                }
                self.haptic.key_release();
                self.active_button = None;
                self.present_keys()?;
            }
            Some(Contact::DarkEsc) => {
                self.keyboard.release()?;
                self.haptic.key_release();
                if self.activity_esc_shown {
                    self.escape_opacity = 1.0;
                    self.escape_fade = None;
                    self.render_activity_esc()?;
                } else {
                    self.overlay_hide_ms = Some(now + ESC_LINGER_MS);
                }
            }
            Some(Contact::TrackKey(forward)) => {
                let key = if forward {
                    Key::NextSong
                } else {
                    Key::PreviousSong
                };
                self.keyboard.press(key)?;
                self.keyboard.release()?;
                self.haptic.key_press();
                self.haptic.key_release();
                if let Some(toast) = self.toast.as_mut() {
                    // Stay fully visible. The next track replaces the text.
                    toast.pressed = None;
                    toast.start_ms = now.saturating_sub(TRACK_FADE_MS);
                }
                self.track_frame(now)?;
            }
            Some(Contact::Swipe) => {
                let swipe_fingers = self
                    .contacts
                    .values()
                    .filter(|contact| matches!(contact, Contact::Swipe))
                    .count();
                if swipe_fingers >= 2 {
                    // Lifting to two fingers drops the swipe back to volume.
                    self.swipe = Some(Swipe::new(
                        SwipeKind::Volume,
                        self.swipe_centroid(),
                        f64::from(self.config.volume_swipe_step_px),
                    ));
                    return self.begin_level(LevelKind::Volume);
                }
                // The centroid would jump to the remaining finger, so the
                // first lift ends the swipe.
                self.swipe = None;
                if self.level_kind.is_some() {
                    self.overlay_hide_ms = Some(now + LEVEL_LINGER_MS);
                }
                for contact in self.contacts.values_mut() {
                    if matches!(contact, Contact::Swipe) {
                        *contact = Contact::Cancelled;
                    }
                }
            }
            _ => {}
        }
        if self.contacts.is_empty() {
            self.touches_armed = true;
            self.swipe = None;
        }
        Ok(())
    }

    fn fn_event(&mut self, pressed: bool) -> Result<()> {
        if self.touch_id != TouchIdState::Idle {
            return Ok(());
        }
        let now = self.now_ms();
        if pressed {
            self.fn_down_ms = Some(now);
            self.fn_toggled = false;
            self.wake(false)?;
        } else {
            self.fn_down_ms = None;
            self.fn_toggled = false;
            if self.visible {
                self.arm_deadline(now);
            }
        }
        Ok(())
    }

    fn toggle_mode_if_due(&mut self, now: u64) -> Result<()> {
        let Some(down) = self.fn_down_ms else {
            return Ok(());
        };
        if self.fn_toggled || !long_press_due(down, now, self.config.fn_long_press_ms) {
            return Ok(());
        }
        self.fn_toggled = true;
        self.switch_mode(self.state.mode.toggled(self.state.alternate), now)
    }

    fn switch_mode(&mut self, mode: Mode, now: u64) -> Result<()> {
        self.keyboard.release()?;
        self.active_button = None;
        // Fade from whatever is on screen, even from a running fade.
        let from = match self.layer_fade {
            Some(_) => self.blended.clone(),
            None => self.canvas.pixels.clone(),
        };
        // Forward around the ring comes in from the right, like a swipe to
        // the left; Fn hold picks its direction the same way.
        let direction = if mode == self.state.mode.next() {
            1
        } else {
            -1
        };
        let clip_left = if self.physical_escape {
            0
        } else {
            self.layout.buttons.first().map_or(0, |button| usize::from(button.right) + 1)
        };
        self.layer_fade = Some(LayerFade {
            from,
            start_ms: now,
            next_ms: now,
            direction,
            clip_left,
            clip_right: usize::MAX,
            confirm: false,
        });
        self.anim.stop();
        self.state.set_mode(mode);
        self.save();
        self.arm_deadline(now);
        self.present_keys()
    }

    fn touch_id_changed(&mut self, state: TouchIdState) -> Result<()> {
        self.touch_id = state;
        self.layer_fade = None;
        self.keyboard.release()?;
        self.active_button = None;
        self.clear_touches();
        self.touches_armed = false;
        self.deadline_ms = None;
        if state == TouchIdState::Idle {
            self.next_animation_ms = None;
            if self.config.always_on && !self.screen_off() {
                return self.wake(false);
            }
            return self.go_dark_to_activity_esc(false);
        }
        self.visible = true;
        let now = self.now_ms();
        // Waiting, scanning and retry share the arrow. Keep its swing smooth
        // across those transitions.
        if self.next_animation_ms.is_none() {
            self.animation_start_ms = now;
        }
        self.next_animation_ms = None;
        self.render_touch_id(now)?;
        self.backlight.set(self.lit_brightness())
    }

    /// Draws the prompt and schedules the next frame while it shows an arrow.
    fn render_touch_id(&mut self, now: u64) -> Result<()> {
        let animated = matches!(
            self.touch_id,
            TouchIdState::Waiting | TouchIdState::Scanning | TouchIdState::Retry
        );
        let phase = if animated {
            // A still look draws one frame and waits for the next state.
            self.next_animation_ms =
                (!self.reduced() && self.config.touch_id_look().motion > 0).then(|| now + PROMPT_FRAME_MS);
            let period = PROMPT_PERIOD_MS * 100 / u64::from(self.config.touch_id_speed.max(1));
            let elapsed = now.saturating_sub(self.animation_start_ms) % period.max(1);
            elapsed as f32 / period.max(1) as f32
        } else {
            self.next_animation_ms = None;
            0.0
        };
        let esc = self
            .layout
            .buttons
            .iter()
            .find(|button| button.action == Action::Key(Key::Esc))
            .copied();
        let active = esc.is_some_and(|button| {
            self.active_button.is_some_and(|index| {
                self.layout
                    .buttons
                    .get(index)
                    .is_some_and(|active_button| active_button.action == button.action)
            })
        });
        let mut look = self.config.touch_id_look();
        if self.reduced() {
            look.motion = 0;
        }
        self.canvas.touch_id(&look, self.touch_id.as_str(), phase, esc, active);
        self.display
            .present(&self.canvas.pixels, self.canvas.width, self.canvas.height)
    }

    fn tick(&mut self) -> Result<()> {
        let now = self.now_ms();
        self.resolve_pending(now)?;
        if self
            .layer_fade
            .as_ref()
            .is_some_and(|fade| now >= fade.next_ms)
        {
            self.present_layer_fade(now)?;
        }
        if self
            .toast
            .as_ref()
            .and_then(|toast| toast.next_ms)
            .is_some_and(|deadline| now >= deadline)
        {
            self.track_frame(now)?;
        }
        if self.level_poll_ms.is_some_and(|deadline| now >= deadline) {
            self.poll_level(now);
        }
        if self.overlay_hide_ms.is_some_and(|deadline| now >= deadline) {
            if self.level_kind.is_some() && !self.reduced() {
                self.overlay_hide_ms = None;
                self.level_fade_start_ms = Some(now);
                self.level_frame_ms = Some(now + LEVEL_FRAME_MS);
                self.level_dirty = true;
                self.flush_level()?;
            } else {
                self.hide_overlay()?;
            }
        }
        if self.level_frame_ms.is_some_and(|deadline| now >= deadline) {
            if self
                .level_fade_start_ms
                .is_some_and(|start| now.saturating_sub(start) >= LEVEL_FADE_MS)
            {
                self.hide_overlay()?;
            } else {
                self.level_dirty = true;
                self.flush_level()?;
                // Frames run while fading out or crossfading sides.
                let moving = self.level_right != f32::from(u8::from(self.level_right_target));
                self.level_frame_ms =
                    (self.level_fade_start_ms.is_some() || moving).then_some(now + LEVEL_FRAME_MS);
            }
        }
        if self
            .activity_deadline_ms
            .is_some_and(|deadline| now >= deadline)
        {
            self.activity_timeout();
        }
        self.level_hold_due(now)?;
        self.caffeine_hold_due(now)?;
        self.panel_repeat_due(now)?;
        self.panel_tick(now)?;
        self.transient_tick(now)?;
        self.pomodoro_tick(now)?;
        self.widgets_tick(now)?;
        self.now_playing_tick(now)?;
        self.island_tick(now)?;
        self.dim_if_due(now);
        self.shift_if_due(now)?;
        self.advance_backlight_fade(now);
        self.advance_escape_fade(now)?;
        if self
            .media_hold
            .as_ref()
            .is_some_and(|hold| now >= hold.next_ms)
        {
            self.seek_step(now)?;
        }
        self.pending_card_due(now)?;
        self.toggle_mode_if_due(now)?;
        if self.anim.next_ms.is_some_and(|due| now >= due) {
            if self.shows_keys() {
                self.draw_keys()?;
            } else {
                self.anim.stop();
            }
        }
        if self.touch_id == TouchIdState::Idle
            && self.visible
            && self.deadline_ms.is_some_and(|deadline| now >= deadline)
        {
            if self.screen_off() {
                self.go_dark(false)?;
            } else {
                self.go_dark_to_activity_esc(true)?;
            }
        }
        if self.learner.settle(now, &mut self.state, &self.config) {
            self.save();
        }
        if self
            .next_animation_ms
            .is_some_and(|deadline| now >= deadline)
        {
            self.render_touch_id(now)?;
        }
        Ok(())
    }

    fn next_timeout(&self) -> i32 {
        let now = self.now_ms();
        let mut deadlines = Vec::new();
        if let Some(fade) = &self.layer_fade {
            deadlines.push(fade.next_ms);
        }
        if let Some(deadline) = self.toast.as_ref().and_then(|toast| toast.next_ms) {
            deadlines.push(deadline);
        }
        if let Some(hold) = &self.media_hold {
            deadlines.push(hold.next_ms);
        }
        if let Some(deadline) = self.deadline_ms {
            deadlines.push(deadline);
        }
        if let Some(down) = self.fn_down_ms
            && !self.fn_toggled
        {
            deadlines.push(down + self.config.fn_long_press_ms);
        }
        if let Some(deadline) = self.learner.next_settle_ms(&self.config) {
            deadlines.push(deadline);
        }
        if let Some(deadline) = self.next_animation_ms {
            deadlines.push(deadline);
        }
        deadlines.extend(self.anim.next_ms);
        if let Some(pending) = self.pending {
            deadlines.push(pending.deadline_ms);
        }
        if let Some(deadline) = self.level_poll_ms {
            deadlines.push(deadline);
        }
        if let Some(deadline) = self.overlay_hide_ms {
            deadlines.push(deadline);
        }
        if let Some(deadline) = self.level_frame_ms {
            deadlines.push(deadline);
        }
        if let Some(deadline) = self.activity_deadline_ms {
            deadlines.push(deadline);
        }
        deadlines.extend(self.dim_deadline_ms);
        deadlines.extend(self.off_deadline_ms);
        deadlines.extend(self.level_hold.as_ref().map(|hold| hold.due_ms));
        deadlines.extend(self.caffeine_due.map(|(_, _, _, due, _)| due));
        deadlines.extend(self.transient.as_ref().map(|t| t.until_ms));
        deadlines.extend(self.windows_missing_until_ms);
        deadlines.extend(self.pomo_next_ms);
        deadlines.extend(self.panel.as_ref().map(|panel| panel.until_ms));
        deadlines.extend(self.panel.as_ref().and_then(|p| p.repeat.as_ref()).map(|r| r.next_ms));
        deadlines.extend(self.widgets_next_ms);
        deadlines.extend(self.np_next_ms);
        deadlines.extend(self.island_next_ms);
        deadlines.extend(self.island.next_expiry());
        deadlines.extend(self.toggles_next_ms);
        deadlines.extend(self.clock_next_ms);
        deadlines.extend(self.shift_next_ms);
        deadlines.extend(self.pending_card_ms);
        if let Some(fade) = &self.backlight_fade {
            deadlines.push(fade.next_ms);
        }
        if let Some(fade) = &self.escape_fade {
            deadlines.push(fade.next_ms);
        }
        deadlines
            .into_iter()
            .min()
            .map(|deadline| deadline.saturating_sub(now).min(i32::MAX as u64) as i32)
            .unwrap_or(-1)
    }
}

/// The active workspace of a row that has the block.
fn lit_workspace(layout: &Layout) -> Option<u8> {
    layout.workspaces.as_ref().map(|block| block.active)
}

/// One frame of a row switch. The old row leaves before the new row fully
/// appears, while both travel farther than a simple crossfade. Columns left
/// of `clip_left` show the new row as is.
fn compose_slide(
    from: &[u32],
    to: &[u32],
    out: &mut [u32],
    width: usize,
    (clip_left, clip_right): (usize, usize),
    direction: i32,
    progress: f32,
) {
    let progress = progress.clamp(0.0, 1.0);
    let shift_out = (direction as f32 * LAYER_SLIDE_PX * progress).round() as isize;
    let shift_in = (direction as f32 * LAYER_SLIDE_PX * (1.0 - progress)).round() as isize;
    let smooth = |value: f32| value * value * (3.0 - 2.0 * value);
    let old_opacity = 1.0 - smooth((progress / 0.68).clamp(0.0, 1.0));
    let new_opacity = smooth(((progress - 0.24) / 0.76).clamp(0.0, 1.0));
    let sample = |frame: &[u32], row: usize, x: isize| -> u32 {
        if x < clip_left as isize || x >= width.min(clip_right) as isize {
            0
        } else {
            frame[row + x as usize]
        }
    };
    for (row_index, out_row) in out.chunks_mut(width).enumerate() {
        let row = row_index * width;
        for (x, pixel) in out_row.iter_mut().enumerate() {
            if x < clip_left || x >= clip_right {
                *pixel = to[row + x];
                continue;
            }
            // The old row moved by -shift_out, the new one still lags by
            // shift_in, so each samples its source that far to the side.
            let old = sample(from, row, x as isize + shift_out);
            let new = sample(to, row, x as isize - shift_in);
            let channel = |shift: u32| {
                let a = ((old >> shift) & 0xff) as f32 * old_opacity;
                let b = ((new >> shift) & 0xff) as f32 * new_opacity;
                ((a + b).round().min(255.0) as u32) << shift
            };
            *pixel = channel(16) | channel(8) | channel(0);
        }
    }
}

/// Full-color icons bring their own hue; text and outlines stay neutral
/// instead of taking the (usually green) key color.
fn new_canvas(config: &Config, width: u16, height: u16) -> Result<Canvas> {
    let mut canvas = Canvas::new(width, height, canvas_color(config))?;
    canvas.key_style = config.key_style.chars().next().unwrap_or('A');
    apply_theme(&mut canvas, config);
    Ok(canvas)
}

/// The theme of the configuration; without one, its icon colors.
fn apply_theme(canvas: &mut Canvas, config: &Config) {
    canvas.full_color = config.icon_color == "full";
    canvas.set_palette(theme::Palette::load(&config.theme), canvas_color(config));
}

fn canvas_color(config: &Config) -> u32 {
    if config.icon_color == "full" {
        0x00dce6ff
    } else {
        config.key_color()
    }
}

/// Draws the bar and the open controls panel to PNGs, without hardware.
/// `<prefix>-<style>-<state>.png` of the Touch ID prompt for each style, with
/// the colors, texts and motion of the configuration.
fn snapshot_touch_id(prefix: &str, styles: &str) -> Result<()> {
    let config = Config::load()?;
    let mut canvas = new_canvas(&config, 2008, 60)?;
    for style in styles.chars() {
        let mut look = config.touch_id_look();
        look.style = style;
        for state in renderer::TOUCH_ID_STATES {
            canvas.touch_id(&look, state, 0.7, None, false);
            save_png(&canvas.pixels, canvas.width, canvas.height, format!("{prefix}-{style}-{state}.png"))?;
        }
    }
    Ok(())
}

/// `<prefix>-<style>-<layer>.png` of the F and special layers in each key style.
fn snapshot_keys(prefix: &str, styles: &str) -> Result<()> {
    let config = Config::load()?;
    let mut canvas = new_canvas(&config, 2008, 60)?;
    for style in styles.chars() {
        canvas.key_style = style;
        for (mode, name) in [(Mode::Function, "function"), (Mode::Special, "special")] {
            canvas.keys_with(&Layout::new(mode, 2008, false), None, None);
            save_png(&canvas.pixels, canvas.width, canvas.height, format!("{prefix}-{style}-{name}.png"))?;
        }
    }
    Ok(())
}

fn save_png(pixels: &[u32], width: u16, height: u16, path: impl AsRef<Path>) -> Result<()> {
    let mut rgb = Vec::with_capacity(pixels.len() * 3);
    for pixel in pixels {
        rgb.extend_from_slice(&[(pixel >> 16) as u8, (pixel >> 8) as u8, *pixel as u8]);
    }
    image::save_buffer(
        path,
        &rgb,
        u32::from(width),
        u32::from(height),
        image::ExtendedColorType::Rgb8,
    )?;
    Ok(())
}

fn snapshot(path: &str) -> Result<()> {
    let config = Config::load()?;
    let plus = layout::load();
    let mut canvas = new_canvas(&config, 2008, 60)?;
    let ctx = LayoutCtx { player_active: true, workspaces: 0b111, active_workspace: 2, ..LayoutCtx::default() };
    let mut data = widgets::WidgetData {
        clock: "19:45".into(),
        weather: Some(widgets::Weather { temp_c: 23, icon: "cloud-sun" }),
        now_playing: Some(widgets::NowPlayingView {
            line: "Queen - Bohemian Rhapsody".into(),
            fraction: 0.4,
            bars: Some([6, 14, 9, 16, 7, 12, 5, 15, 10]),
            ..Default::default()
        }),
        ..Default::default()
    };
    let save = |canvas: &Canvas, path: &std::path::Path| save_png(&canvas.pixels, canvas.width, canvas.height, path);
    let bar = Layout::from_placed(&plus.default, &plus.default_slots, &plus.strip, &plus.strip_slots, plus.strip_col, 2008, true, &ctx);
    canvas.keys_with(&bar, None, Some(&data));
    save(&canvas, std::path::Path::new(path))?;

    let zone = [ItemKind::Controls];
    let controls_slot = plus
        .default
        .iter()
        .position(|item| *item == ItemKind::Controls)
        .and_then(|at| plus.default_slots.get(at).copied())
        .unwrap_or_default();
    let layout = Layout::from_placed(&zone, &[controls_slot], &plus.strip, &plus.strip_slots, plus.strip_col, 2008, true, &ctx);
    let left = layout
        .buttons
        .iter()
        .find(|button| matches!(button.action, Action::Item(_)))
        .map_or(layout.zone.0, |button| button.right + 40);
    let right = if plus.controls.width_px == 0 {
        layout.zone.1
    } else {
        left.saturating_add(plus.controls.width_px).min(layout.zone.1)
    };
    data.panel = Some(widgets::PanelView {
        zone: (left, right.max(left.saturating_add(120)).min(layout.zone.1.max(left))),
        rows: plus
            .controls
            .items
            .iter()
            .map(|control| widgets::PanelRow { icon: control.icon(), percent: Some(if control.index() == 0 { 100 } else { 50 }) })
            .collect(),
        pressed: None,
    });
    canvas.keys_with(&layout, None, Some(&data));
    let panel_path = std::path::Path::new(path).with_extension("panel.png");
    save(&canvas, &panel_path)?;
    for state in ["waiting", "retry", "failed", "matched"] {
        canvas.touch_id(&config.touch_id_look(), state, 0.25, None, false);
        save(&canvas, &std::path::Path::new(path).with_extension(format!("touchid-{state}.png")))?;
    }
    canvas.clear();
    data.panel = None;
    let dialog = dialog_row("Close Tab?", &["Cancel", "Close"]);
    let dialog_layout = Layout::from_placed(&dialog, &[], &plus.strip, &plus.strip_slots, plus.strip_col, 2008, true, &ctx);
    canvas.keys_with(&dialog_layout, None, Some(&data));
    save(&canvas, &std::path::Path::new(path).with_extension("dialog.png"))?;
    let app = |id: &str, name: &str, windows: &[&str]| {
        (id.to_owned(), name.to_owned(), windows.iter().enumerate().map(|(i, t)| (i as u64, (*t).to_owned())).collect())
    };
    let switcher = Switcher {
        apps: vec![
            app("com.mitchellh.ghostty.desktop", "Ghostty", &["~/dev/kait2en-touchbar-plus", "~ claude"]),
            app("org.gnome.Nautilus.desktop", "Archivos", &["Documentos"]),
            app("org.gnome.Ptyxis.desktop", "Terminal", &["ptyxis"]),
            app("org.mozilla.firefox.desktop", "Firefox", &["Inicio"]),
        ],
    };
    let row = switcher_row(&switcher);
    let switcher_layout = Layout::from_placed(&row, &[], &plus.strip, &plus.strip_slots, plus.strip_col, 2008, true, &ctx);
    canvas.clear();
    canvas.keys_with(&switcher_layout, None, Some(&data));
    save(&canvas, &std::path::Path::new(path).with_extension("switcher.png"))?;
    let card = renderer::NoticeCard {
        actions: true,
        title: "Build finished".into(),
        body: "cargo test: 53 passed, 0 failed".into(),
        icon: renderer::NoticeIcon::App(layout::intern(
            &apps::icon_path("com.mitchellh.ghostty.desktop").map(|p| p.to_string_lossy().into_owned()).unwrap_or_default(),
        )),
        app: String::new(),
    };
    let next = renderer::NoticeCard { actions: true, title: "New message".into(), body: "Ana: are we still on for lunch?".into(), icon: renderer::NoticeIcon::Lucide("bell"), app: String::new() };
    for (name, enter, leave, swap) in [("enter", 0.55, 0.0, None), ("hold", 1.0, 0.0, None), ("swap", 1.0, 0.0, Some(0.5)), ("leave", 1.0, 0.5, None)] {
        let motion = renderer::NoticeMotion { enter, leave, remain: 0.6, swap, scroll_ms: 0 };
        if swap.is_some() {
            canvas.notice_card(&next, Some(&card), motion, 1500.0, false);
        } else {
            canvas.notice_card(&card, None, motion, 1500.0, false);
        }
        save(&canvas, &std::path::Path::new(path).with_extension(format!("notice-{name}.png")))?;
    }
    println!("{path}\n{}", panel_path.display());
    Ok(())
}

/// El servicio parte antes de que logind dé el ACL del asiento sobre `/dev/uinput`.
fn wait_for_uinput() {
    for _ in 0..120 {
        match OpenOptions::new().write(true).open("/dev/uinput") {
            Err(error) if error.kind() == std::io::ErrorKind::PermissionDenied => {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            _ => return,
        }
    }
}

fn main() -> Result<()> {
    // First: the text of an activity may look like any other option.
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("--claude-hook") => {
            activity::claude_hook();
            return Ok(());
        }
        Some("--activity") => return activity::parse_args(&args[1..]).and_then(|command| activity::send(&command)),
        _ => {}
    }
    if std::env::args().any(|arg| arg == "--attach") {
        return usb::ensure_display_configuration();
    }
    if std::env::args().any(|arg| arg == "--detach") {
        return usb::restore_firmware_configuration();
    }
    if std::env::args().any(|arg| arg == "--list-app-types") {
        i18n::set(&Config::load()?.language);
        use std::io::Write as _;
        // A closed pipe (`| head`) is not an error.
        let _ = writeln!(std::io::stdout(), "{}", auto::types(&apps::installed(), i18n::code()));
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--check-config") {
        return match Config::load()
            .and_then(|config| theme::check(&config.theme))
            .and_then(|()| layout::check())
            .and_then(|()| keys::check()) {
            Ok(()) => {
                println!("ok");
                Ok(())
            }
            Err(error) => {
                println!("{error:#}");
                std::process::exit(1);
            }
        };
    }
    if let Some(position) = std::env::args().position(|arg| arg == "--snapshot-touchid") {
        let prefix = std::env::args()
            .nth(position + 1)
            .context("--snapshot-touchid needs an output prefix")?;
        let styles = std::env::args().nth(position + 2).unwrap_or_else(|| "ABCDEF".into());
        return snapshot_touch_id(&prefix, &styles);
    }
    if let Some(position) = std::env::args().position(|arg| arg == "--snapshot-keys") {
        let prefix = std::env::args()
            .nth(position + 1)
            .context("--snapshot-keys needs an output prefix")?;
        let styles = std::env::args().nth(position + 2).unwrap_or_else(|| "ABCD".into());
        return snapshot_keys(&prefix, &styles);
    }
    if let Some(position) = std::env::args().position(|arg| arg == "--snapshot") {
        let path = std::env::args()
            .nth(position + 1)
            .context("--snapshot needs an output path")?;
        return snapshot(&path);
    }
    let config = Config::load()?;
    let state_file = state_path();
    if std::env::args().any(|arg| arg == "--reset-learning") {
        let state = PersistentState::reset(&config);
        state.save(&state_file)?;
        println!("reset {}", state_file.display());
        return Ok(());
    }
    if std::env::args().any(|arg| arg == "--status") {
        let state = PersistentState::load(&state_file, &config);
        println!(
            "mode={:?}\nmedia_timeout_ms={}\nfunction_timeout_ms={}",
            state.mode, state.media.timeout_ms, state.function.timeout_ms
        );
        return Ok(());
    }

    i18n::set(&config.language);
    let state = PersistentState::load(&state_file, &config);
    wait_for_uinput();
    let mut runtime = Runtime::new(config, state)?;
    if runtime.config.always_on {
        runtime.wake(false)?;
    } else {
        runtime.go_dark(false)?;
    }
    // A fixed `power_mode` needs no battery event.
    runtime.update_profile()?;
    let (bus, ext_rx, mut ext_wake) = events::channel()?;
    runtime.bus = Some(bus.clone());
    let plus = &runtime.plus;
    let every_item = plus.default.iter().chain(&plus.strip).chain(plus.profiles.iter().flat_map(|p| &p.items));
    toggles::set_wanted(every_item.filter_map(|item| match item {
        ItemKind::Toggle(toggle) => Some(*toggle),
        _ => None,
    }));
    toggles::refresh(&bus);
    if runtime.config.island {
        // The bar works without them.
        if let Err(error) = activity::watch(bus.clone()) {
            eprintln!("kait2en-touchbar-plus: {error:#}");
        }
        sense::watch(bus.clone())?;
    }
    screensaver::watch(bus.clone())?;
    upower::watch(bus.clone())?;
    notify::watch(bus.clone())?;
    shell::watch(bus.clone())?;
    atspi::watch(bus.clone(), runtime.dialog_poll.clone())?;
    weather::watch(bus.clone(), runtime.plus.weather.clone())?;
    let configured = |kind: ItemKind| {
        let plus = &runtime.plus;
        plus.default.iter().chain(&plus.strip).chain(plus.profiles.iter().flat_map(|p| &p.items)).any(|item| *item == kind)
    };
    // Without the input events both threads keep their own polling.
    hilda::set_input_events(runtime.config.activity_backlight);
    atspi::set_input_events(runtime.config.activity_backlight);
    if configured(ItemKind::Hilda) {
        hilda::watch(bus.clone())?;
    }
    if configured(ItemKind::NextEvent) {
        calendar::watch(bus.clone())?;
    }

    unsafe {
        libc::signal(libc::SIGINT, stop as *const () as libc::sighandler_t);
        libc::signal(libc::SIGTERM, stop as *const () as libc::sighandler_t);
    }
    let (dump_writer, mut dump_wake) = UnixStream::pair()?;
    dump_writer.set_nonblocking(true)?;
    dump_wake.set_nonblocking(true)?;
    DUMP_FD.store(dump_writer.as_raw_fd(), Ordering::Relaxed);
    unsafe { libc::signal(libc::SIGUSR1, request_dump as *const () as libc::sighandler_t) };

    let mut touch_input = Libinput::new_with_udev(Interface);
    let mut main_input = Libinput::new_with_udev(Interface);
    touch_input
        .udev_assign_seat("seat-touchbar")
        .map_err(|()| anyhow::anyhow!("assign Touch Bar seat"))?;
    main_input
        .udev_assign_seat("seat0")
        .map_err(|()| anyhow::anyhow!("assign main seat"))?;
    let (touch_id_rx, mut touch_id_wake) = touchid::watch()?;
    touch_id_wake.set_nonblocking(true)?;
    let mut kbd_wake = kbdlight::watch()?;
    kbd_wake.set_nonblocking(true)?;
    let tracks = {
        let (receiver, wake) = mpris::watch_tracks(bus.clone())?;
        wake.set_nonblocking(true)?;
        Some((receiver, wake))
    };
    let mut touch_device: Option<InputDevice> = None;

    while !STOP.load(Ordering::Relaxed) {
        let mut poll_fds = [
            pollfd {
                fd: touch_input.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                fd: main_input.as_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                fd: touch_id_wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                fd: kbd_wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                fd: runtime.level_wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                // poll ignores negative descriptors.
                fd: tracks.as_ref().map_or(-1, |(_, wake)| wake.as_raw_fd()),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                fd: ext_wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            pollfd {
                fd: dump_wake.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        let result = unsafe {
            libc::poll(
                poll_fds.as_mut_ptr(),
                poll_fds.len() as _,
                runtime.next_timeout(),
            )
        };
        if result < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(std::io::Error::last_os_error()).context("poll input devices");
        }

        if poll_fds[2].revents & libc::POLLIN != 0 {
            let mut discard = [0u8; 64];
            while touch_id_wake.read(&mut discard).is_ok() {}
            while let Ok(state) = touch_id_rx.try_recv() {
                runtime.touch_id_changed(state)?;
            }
        }

        if poll_fds[3].revents & libc::POLLIN != 0 {
            let mut discard = [0u8; 64];
            while kbd_wake.read(&mut discard).is_ok() {}
            runtime.keyboard_backlight_changed()?;
        }

        if poll_fds[5].revents & libc::POLLIN != 0
            && let Some((receiver, wake)) = &tracks
        {
            let mut discard = [0u8; 64];
            while (&*wake).read(&mut discard).is_ok() {}
            while let Ok(track) = receiver.try_recv() {
                if runtime.config.show_track_changes {
                    runtime.track_changed(track)?;
                }
            }
        }

        if poll_fds[6].revents & libc::POLLIN != 0 {
            let mut discard = [0u8; 64];
            while ext_wake.read(&mut discard).is_ok() {}
            while let Ok(event) = ext_rx.try_recv() {
                match event {
                    events::Ext::ScreenLocked(locked) => runtime.screen_locked(locked)?,
                    events::Ext::ScreenPower(on) => runtime.screen_power(on)?,
                    events::Ext::Focus(app) => runtime.focus_changed(app)?,
                    events::Ext::Notification { app, title, text, icon, replaces } => {
                        runtime.notification(app, title, text, icon, replaces)?
                    }
                    events::Ext::Suggestions(items) => runtime.suggestions_changed(items)?,
                    events::Ext::SuggestionsHidden => runtime.suggestions_hidden()?,
                    events::Ext::Windows(windows) => runtime.windows_listed(windows)?,
                    events::Ext::Player(info) => runtime.player_changed(info)?,
                    events::Ext::PlayerGone(name) => {
                        if runtime.player.as_ref().is_some_and(|info| info.player == name) {
                            runtime.player_changed(None)?
                        }
                    }
                    events::Ext::Dialog(dialog) => runtime.dialog_changed(dialog)?,
                    events::Ext::Apps(apps) => runtime.apps_listed(apps)?,
                    events::Ext::Art(url, gray) => runtime.art_loaded(url, gray)?,
                    events::Ext::HildaFrame(sprite) => runtime.hilda_frame(sprite)?,
                    events::Ext::Activity(command) => runtime.activity_received(command)?,
                    events::Ext::Mic(mic) => runtime.mic_changed(mic)?,
                    events::Ext::Clipboard => runtime.copied()?,
                    events::Ext::Load(load) => runtime.load_changed(load)?,
                    events::Ext::Toggles(states) => runtime.toggles_changed(states)?,
                    events::Ext::Workspaces(mask, active) => runtime.workspaces_changed(mask, active)?,
                    events::Ext::Events(events) => runtime.events_changed(events)?,
                    events::Ext::Weather(weather) => runtime.weather_changed(weather)?,
                    events::Ext::Battery(percent, charging, discharging) => {
                        runtime.battery_changed(percent, charging, discharging)?
                    }
                }
            }
        }

        if poll_fds[4].revents & libc::POLLIN != 0 {
            let mut discard = [0u8; 64];
            while (&runtime.level_wake).read(&mut discard).is_ok() {}
            runtime.levels_read();
        }

        if poll_fds[0].revents & libc::POLLIN != 0 {
            touch_input.dispatch()?;
            for event in &mut touch_input {
                match event {
                    Event::Device(DeviceEvent::Added(added))
                        if is_touch_bar(added.device().name()) =>
                    {
                        touch_device = Some(added.device());
                    }
                    Event::Touch(event)
                        if touch_device
                            .as_ref()
                            .is_none_or(|device| *device == event.device()) =>
                    {
                        match event {
                            TouchEvent::Down(down) => runtime.touch_down(
                                down.seat_slot(),
                                down.x_transformed(runtime.canvas.width as u32),
                                down.y_transformed(runtime.canvas.height as u32),
                            )?,
                            TouchEvent::Motion(motion) => runtime.touch_motion(
                                motion.seat_slot(),
                                motion.x_transformed(runtime.canvas.width as u32),
                                motion.y_transformed(runtime.canvas.height as u32),
                            )?,
                            TouchEvent::Up(up) => runtime.touch_up(up.seat_slot())?,
                            TouchEvent::Cancel(cancel) => runtime.touch_up(cancel.seat_slot())?,
                            _ => {}
                        }
                    }
                    _ => {}
                }
            }
        }

        if poll_fds[1].revents & libc::POLLIN != 0 {
            main_input.dispatch()?;
            for event in &mut main_input {
                match event {
                    Event::Device(DeviceEvent::Added(added)) => {
                        let device = added.device();
                        if !provides_fn(&device)
                            && !(runtime.config.activity_backlight && provides_activity(&device))
                        {
                            let _ = device.config_send_events_set_mode(SendEventsMode::DISABLED);
                        }
                    }
                    Event::Keyboard(KeyboardEvent::Key(key))
                        if key.device().name() != "T2 Touch Bar" =>
                    {
                        let pressed = key.key_state() == KeyState::Pressed;
                        runtime.user_activity(runtime.now_ms(), true)?;
                        if key.key() == Key::Fn as u32 {
                            runtime.fn_event(pressed)?;
                        }
                    }
                    Event::Pointer(pointer) if pointer.device().name() != "T2 Touch Bar" => {
                        hilda::activity(true);
                        runtime.user_activity(runtime.now_ms(), true)?;
                    }
                    _ => {}
                }
            }
        }
        runtime.tick()?;
        runtime.flush_level()?;
        hilda::set_lit(runtime.visible && !runtime.dimmed);
        if poll_fds[7].revents & libc::POLLIN != 0 {
            let mut discard = [0u8; 64];
            while dump_wake.read(&mut discard).is_ok() {}
            runtime.dump_frame();
        }
    }
    toggles::shutdown();
    runtime.go_dark(false)?;
    runtime.restore_activity_backlight_on_exit();
    Ok(())
}

fn provides_fn(device: &InputDevice) -> bool {
    device.has_capability(DeviceCapability::Keyboard)
        && device.keyboard_has_key(Key::Fn as u32) == Ok(true)
}

fn provides_activity(device: &InputDevice) -> bool {
    device.name() != "T2 Touch Bar"
        && (device.has_capability(DeviceCapability::Keyboard)
            || device.has_capability(DeviceCapability::Pointer))
}

/// Whether `level` sits at the bottom or at 100, or only at the one `up`
/// points to. GNOME never dims the display below 1%, which is its bottom.
fn at_stop(kind: LevelKind, level: Level, up: Option<bool>) -> bool {
    let Some(percent) = level.percent else {
        return false;
    };
    let bottom = match kind {
        LevelKind::Volume => 0,
        LevelKind::Brightness => 1,
    };
    match up {
        Some(true) => percent >= 100,
        Some(false) => percent <= bottom,
        None => percent <= bottom || percent >= 100,
    }
}

fn cache_slot(kind: LevelKind) -> usize {
    match kind {
        LevelKind::Volume => 0,
        LevelKind::Brightness => 1,
    }
}

fn is_touch_bar(name: &str) -> bool {
    name.contains("Touch Bar") || name.contains("TouchBar")
}

fn long_press_due(down_ms: u64, now_ms: u64, threshold_ms: u64) -> bool {
    now_ms.saturating_sub(down_ms) >= threshold_ms
}

fn has_physical_escape() -> bool {
    let Ok(product) = std::fs::read_to_string("/sys/class/dmi/id/product_name") else {
        return false;
    };
    product
        .trim()
        .strip_prefix("MacBookPro")
        .and_then(|rest| rest.split(',').next())
        .and_then(|major| major.parse::<u32>().ok())
        .is_some_and(|major| major >= 16)
}

/// What the bar does when the screen changes: `Some(false)` goes dark,
/// `Some(true)` lights up, `None` leaves it.
fn screen_transition(was_off: bool, now_off: bool, enabled: bool, always_on: bool) -> Option<bool> {
    match (enabled && was_off != now_off, now_off) {
        (true, true) => Some(false),
        (true, false) if always_on => Some(true),
        _ => None,
    }
}

/// KaiT2en's `t2-kbd-backlight` service fades the same LED on its own timer.
/// With two dimmers, one reads the other's faded level and each restores a
/// different one, so a level the user just lowered comes back up.
fn system_dimmer_active() -> bool {
    std::process::Command::new("systemctl")
        .args(["is-active", "--quiet", "t2-kbd-backlight.service"])
        .status()
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    #[test]
    fn slide_leaves_columns_outside_the_zone_alone() {
        let (from, to) = (vec![0x00ff_0000; 100], vec![0x0000_ff00; 100]);
        let mut out = vec![0; 100];
        super::compose_slide(&from, &to, &mut out, 100, (20, 80), 1, 0.5);
        assert!(out[..20].iter().chain(&out[80..]).all(|&pixel| pixel == 0x0000_ff00));
        assert!(out[20..80].iter().any(|&pixel| pixel != 0x0000_ff00));
    }

    #[test]
    fn strip_markup_keeps_loose_less_than() {
        assert_eq!(super::strip_markup("a < b"), "a < b");
        assert_eq!(super::strip_markup("<b>x</b> &amp;lt;"), "x &lt;");
        assert_eq!(super::strip_markup("x<5 and y>3"), "x<5 and y>3");
    }

    #[test]
    fn one_line_keeps_accents() {
        assert_eq!(super::one_line("Árbol\tñandú\n"), "Árbol ñandú");
        assert_eq!(super::one_line("   "), "");
    }

    #[test]
    fn fold_ascii_never_returns_empty() {
        assert_eq!(super::fold_ascii("日本"), "-");
        assert_eq!(super::fold_ascii("Árbol\tß"), "Arbol ss");
        assert_eq!(super::fold_ascii("   "), "");
    }

    #[test]
    fn screen_transition_turns_off_and_back_on() {
        use super::screen_transition as t;
        assert_eq!(t(false, true, true, false), Some(false));
        assert_eq!(t(true, false, true, true), Some(true));
        assert_eq!(t(true, false, true, false), None);
        assert_eq!(t(false, true, false, true), None);
        assert_eq!(t(true, true, true, true), None);
    }

    use super::*;

    #[test]
    fn keyboard_light_steps_a_tenth_and_stops_at_the_ends() {
        assert_eq!(kbdlight::stepped(14660, 14660, false), 13194);
        assert_eq!(kbdlight::stepped(14000, 14660, true), 14660);
        assert_eq!(kbdlight::stepped(100, 14660, false), 0);
        assert_eq!(kbdlight::stepped(0, 3, true), 1);
    }

    #[test]
    fn hold_repeats_volume_and_brightness() {
        use layout::Control;
        assert_eq!(hold_control(Action::Key(Key::VolumeUp)), Some((Control::Volume, 1)));
        assert_eq!(hold_control(Action::Key(Key::BrightnessDown)), Some((Control::Brightness, -1)));
        assert_eq!(hold_control(Action::Key(Key::Mute)), None);
        assert_eq!(hold_control(Action::Key(Key::PlayPause)), None);
        assert_eq!(hold_control(Action::Item(0)), None);
        // One finger then steps like the multi-finger swipe does.
        let mut swipe = Swipe::new(SwipeKind::Volume, 500.0, 40.0);
        assert_eq!(swipe.advance(581.0), 2);
    }

    #[test]
    fn reloading_without_a_palette_keeps_full_color_icons() {
        let mut canvas = Canvas::new(100, 60, 0x00dce6ff).unwrap();
        let config = Config { icon_color: "full".into(), theme: "classic".into(), ..Config::default() };
        // As a theme with colors of its own leaves it.
        canvas.full_color = false;
        apply_theme(&mut canvas, &config);
        assert!(canvas.full_color);
    }

    #[test]
    fn touch_bar_names_are_narrow() {
        assert!(is_touch_bar("Apple Inc. Touch Bar Display Touchpad"));
        assert!(!is_touch_bar("Apple Internal Keyboard / Trackpad"));
    }

    #[test]
    fn row_switch_slides_and_keeps_esc() {
        // One row, 300 px: esc left of column 10, a lit pixel at 150.
        let width = 300;
        let mut from = vec![0; width];
        let mut to = vec![0; width];
        from[150] = 0x00ff_ffff;
        to[150] = 0x00ff_ffff;
        from[5] = 0x0011_1111;
        to[5] = 0x0022_2222;
        let mut out = vec![0; width];
        // Halfway through a forward switch, the rows have moved apart and
        // each is independently fading through black.
        compose_slide(&from, &to, &mut out, width, (10, usize::MAX), 1, 0.5);
        assert_eq!(out[55], 0x002c_2c2c);
        assert_eq!(out[245], 0x0045_4545);
        assert_eq!(out[150], 0);
        assert_eq!(out[5], 0x0022_2222, "esc is never moved or blended");
        // At the end only the new row remains, in place.
        compose_slide(&from, &to, &mut out, width, (10, usize::MAX), 1, 1.0);
        assert_eq!(out[150], 0x00ff_ffff);
        assert_eq!(out[100], 0);
    }

    #[test]
    fn fn_hold_switches_at_the_configured_boundary() {
        assert!(!long_press_due(1_000, 1_599, 600));
        assert!(long_press_due(1_000, 1_600, 600));
    }
}
