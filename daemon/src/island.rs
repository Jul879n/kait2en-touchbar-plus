// SPDX-License-Identifier: GPL-3.0-or-later

//! The island: what is going on right now, one activity at a time by priority.
//! This is the model only: it keeps no clock of its own and draws nothing.

use crate::{
    activity::{Command, Op, State},
    i18n::{self, Msg},
    sense::{Load, Mic},
};

/// An expanded island folds back after this long without a touch.
const EXPANDED_MS: u64 = 6_000;
const COPIED_MS: u64 = 1_500;
const CHARGING_MS: u64 = 8_000;
const TASK_END_MS: u64 = 10_000;
const CLAUDE_END_MS: u64 = 120_000;
/// An activity nobody updates for this long is forgotten.
const STALE_MS: u64 = 30 * 60_000;
const MAX_ACTIVITIES: usize = 16;
pub const LOW_BATTERY: u8 = 15;
/// Ids of Claude Code sessions, sent by `--claude-hook`.
pub const CLAUDE_PREFIX: &str = "claude:";

/// Which activity is shown; its order is the priority.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Kind {
    Song,
    Load,
    Charging,
    Task(String),
    ClaudeWorking(String),
    Pomodoro,
    TaskEnd(String),
    ClaudeEnd(String),
    Copied,
    LowBattery,
    Mic,
    Ask(String),
}

impl Kind {
    pub fn priority(&self) -> u8 {
        match self {
            Self::Song => 0,
            Self::Load => 1,
            Self::Charging => 2,
            Self::Task(_) => 3,
            Self::ClaudeWorking(_) => 4,
            Self::Pomodoro => 5,
            Self::TaskEnd(_) => 6,
            Self::ClaudeEnd(_) => 7,
            Self::Copied => 8,
            Self::LowBattery => 9,
            Self::Mic => 10,
            Self::Ask(_) => 11,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Press {
    Expand,
    /// The window of the activity, never an answer to what it asks.
    Focus,
    Dismiss,
    Previous,
    PlayPause,
    Next,
    PomoToggle,
    PomoCancel,
    MicToggle,
    OpenMonitor,
    OpenPower,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Tone {
    Normal,
    Danger,
    Ask,
    Done,
}

/// Movement of an activity that is still going on.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Motion {
    Still,
    Spin,
    Pulse,
    Flow,
}

#[derive(Clone, Debug, PartialEq)]
pub struct View {
    pub kind: Kind,
    pub icon: &'static str,
    pub label: String,
    pub progress: Option<f32>,
    pub tone: Tone,
    pub motion: Motion,
    /// Recent CPU use in percent, oldest first.
    pub spark: Vec<u8>,
    /// What a touch on the text does.
    pub tap: Press,
    /// Keys beside the text.
    pub actions: Vec<(&'static str, Press)>,
    /// Window to bring up for `Press::Focus`.
    pub window: Option<u64>,
}

pub struct Song {
    pub line: String,
    pub playing: bool,
    pub fraction: f32,
}

pub struct Timer {
    pub running: bool,
    pub resting: bool,
    pub clock: String,
    /// Time left of the phase, 1 full.
    pub left: f32,
}

#[derive(Debug)]
struct Activity {
    id: String,
    state: State,
    label: String,
    progress: Option<u8>,
    window: Option<u64>,
    updated_ms: u64,
}

impl Activity {
    fn claude(&self) -> bool {
        self.id.starts_with(CLAUDE_PREFIX)
    }

    fn expires_ms(&self) -> u64 {
        self.updated_ms
            + match self.state {
                State::Working | State::Ask => STALE_MS,
                State::Done | State::Error if self.claude() => CLAUDE_END_MS,
                State::Done | State::Error => TASK_END_MS,
            }
    }

    fn kind(&self) -> Kind {
        let id = self.id.clone();
        match (self.state, self.claude()) {
            (State::Ask, _) => Kind::Ask(id),
            (State::Working, true) => Kind::ClaudeWorking(id),
            (State::Working, false) => Kind::Task(id),
            (_, true) => Kind::ClaudeEnd(id),
            (_, false) => Kind::TaskEnd(id),
        }
    }
}

#[derive(Default)]
pub struct Island {
    activities: Vec<Activity>,
    mic: Option<Mic>,
    load: Option<Load>,
    copied_until: Option<u64>,
    charging_until: Option<u64>,
    /// Percent and whether it charges.
    battery: Option<(u8, bool)>,
    low_dismissed: bool,
    load_dismissed: bool,
    /// The song the user put away, until another one plays.
    song_dismissed: Option<String>,
    expanded: Option<(Kind, u64)>,
    urgent_only: bool,
}

impl Island {
    /// Leaves only what cannot wait: a question, low battery and the microphone.
    pub fn set_urgent_only(&mut self, urgent_only: bool) {
        self.urgent_only = urgent_only;
    }

    /// Applies a command of the socket. Returns whether it starts to ask.
    pub fn command(&mut self, command: Command, now: u64) -> bool {
        let found = self.activities.iter().position(|activity| activity.id == command.id);
        if command.op == Op::End {
            if let Some(at) = found {
                self.activities.remove(at);
            }
            return false;
        }
        let before = found.map(|at| self.activities[at].state);
        let asked = before == Some(State::Ask);
        let mut activity = match found {
            Some(at) => self.activities.remove(at),
            None => Activity {
                id: command.id,
                state: State::Working,
                label: String::new(),
                progress: None,
                window: None,
                updated_ms: now,
            },
        };
        activity.state = command.state.unwrap_or(activity.state);
        activity.label = command.label.unwrap_or(activity.label);
        activity.progress = command.progress.or(activity.progress);
        activity.window = command.window.or(activity.window);
        activity.updated_ms = now;
        let asks = !asked && activity.state == State::Ask;
        if self.activities.len() >= MAX_ACTIVITIES {
            self.activities.remove(0);
        }
        // The last to change state goes last and wins among equals. A mere
        // refresh keeps its place, or busy sessions would take turns.
        match found.filter(|_| before == Some(activity.state)) {
            Some(at) => self.activities.insert(at, activity),
            None => self.activities.push(activity),
        }
        asks
    }

    pub fn set_mic(&mut self, mic: Option<Mic>) {
        self.mic = mic;
    }

    pub fn mic(&self) -> Option<&Mic> {
        self.mic.as_ref()
    }

    pub fn set_load(&mut self, load: Option<Load>) {
        if load.is_none() {
            self.load_dismissed = false;
        }
        self.load = load;
    }

    pub fn copied(&mut self, now: u64) {
        self.copied_until = Some(now + COPIED_MS);
    }

    /// Charging shows for a moment after plugging in; the low battery stays.
    pub fn set_battery(&mut self, percent: u8, charging: bool, now: u64) {
        if self.battery.is_some_and(|(_, was)| !was) && charging {
            self.charging_until = Some(now + CHARGING_MS);
        }
        if !charging {
            self.charging_until = None;
        }
        if charging || percent > LOW_BATTERY {
            self.low_dismissed = false;
        }
        self.battery = Some((percent, charging));
    }

    pub fn expand(&mut self, kind: Kind, now: u64) {
        self.expanded = Some((kind, now + EXPANDED_MS));
    }

    /// Puts away what is shown.
    pub fn dismiss(&mut self, view: &View) {
        self.expanded = None;
        match &view.kind {
            Kind::Song => self.song_dismissed = Some(view.label.clone()),
            Kind::Load => self.load_dismissed = true,
            Kind::Charging => self.charging_until = None,
            Kind::Copied => self.copied_until = None,
            Kind::LowBattery => self.low_dismissed = true,
            Kind::Task(id) | Kind::TaskEnd(id) | Kind::ClaudeWorking(id) | Kind::ClaudeEnd(id) | Kind::Ask(id) => {
                self.activities.retain(|activity| activity.id != *id);
            }
            Kind::Pomodoro | Kind::Mic => {}
        }
    }

    /// When something shown changes by itself; `None` with nothing to expire.
    pub fn next_expiry(&self) -> Option<u64> {
        self.activities
            .iter()
            .map(Activity::expires_ms)
            .chain(self.copied_until)
            .chain(self.charging_until)
            .chain(self.expanded.as_ref().map(|(_, until)| *until))
            .min()
    }

    pub fn expire(&mut self, now: u64) {
        self.activities.retain(|activity| now < activity.expires_ms());
        self.copied_until = self.copied_until.filter(|&until| now < until);
        self.charging_until = self.charging_until.filter(|&until| now < until);
        self.expanded = self.expanded.take().filter(|(_, until)| now < *until);
    }

    /// The activity to show now.
    pub fn view(&self, now: u64, song: Option<Song>, timer: Option<Timer>) -> Option<View> {
        let mut found: Vec<View> = self.activities.iter().filter(|a| now < a.expires_ms()).map(|a| self.activity(a)).collect();
        if let Some(mic) = &self.mic {
            let (icon, label) = if mic.muted {
                ("mic-off", Msg::MicMuted)
            } else {
                ("mic", Msg::MicInUse)
            };
            let tone = if mic.muted { Tone::Normal } else { Tone::Danger };
            let motion = if mic.muted { Motion::Still } else { Motion::Pulse };
            found.push(View { tone, motion, tap: Press::MicToggle, ..plain(Kind::Mic, icon, i18n::t(label).into()) });
        }
        if let Some((percent, charging)) = self.battery {
            let level = Some(f32::from(percent) / 100.0);
            if !charging && percent <= LOW_BATTERY && !self.low_dismissed {
                found.push(View {
                    progress: level,
                    tone: Tone::Danger,
                    motion: Motion::Pulse,
                    actions: vec![("sliders-horizontal", Press::OpenPower), ("x", Press::Dismiss)],
                    ..plain(Kind::LowBattery, "battery-low", format!("{} {percent} %", i18n::t(Msg::LowBattery)))
                });
            }
            if self.charging_until.is_some_and(|until| now < until) {
                found.push(View {
                    progress: level,
                    tone: Tone::Done,
                    motion: Motion::Flow,
                    tap: Press::Dismiss,
                    ..plain(Kind::Charging, "battery-charging", format!("{} {percent} %", i18n::t(Msg::Charging)))
                });
            }
        }
        if self.copied_until.is_some_and(|until| now < until) {
            found.push(View { tone: Tone::Done, tap: Press::Dismiss, ..plain(Kind::Copied, "check", i18n::t(Msg::Copied).into()) });
        }
        if let Some(load) = self.load.as_ref().filter(|_| !self.load_dismissed) {
            let temp = load.temp_c.map_or(String::new(), |temp| format!("  {temp}\u{b0}"));
            found.push(View {
                spark: load.history.clone(),
                actions: vec![("app-window", Press::OpenMonitor), ("x", Press::Dismiss)],
                ..plain(Kind::Load, "cpu", format!("{} %{temp}", load.percent))
            });
        }
        if let Some(timer) = timer {
            let phase = i18n::t(if timer.resting { Msg::Break } else { Msg::Focus });
            let toggle = if timer.running { "pause" } else { "play" };
            found.push(View {
                progress: Some(timer.left),
                actions: vec![(toggle, Press::PomoToggle), ("x", Press::PomoCancel)],
                ..plain(Kind::Pomodoro, "timer", format!("{phase}  {}", timer.clock))
            });
        }
        if let Some(song) = song.filter(|song| song.playing && self.song_dismissed.as_ref() != Some(&song.line)) {
            found.push(View {
                progress: Some(song.fraction),
                actions: vec![
                    ("skip-back", Press::Previous),
                    ("pause", Press::PlayPause),
                    ("skip-forward", Press::Next),
                    ("x", Press::Dismiss),
                ],
                ..plain(Kind::Song, "play", song.line)
            });
        }
        if self.urgent_only {
            found.retain(|view| matches!(view.kind, Kind::Ask(_) | Kind::LowBattery | Kind::Mic));
        }
        // `max_by_key` keeps the last of equals: the newest activity.
        let mut view = found.into_iter().max_by_key(|view| view.kind.priority())?;
        // Claude, the mic and the plain notices act at once: their keys are
        // always there. The others fold theirs until touched.
        if view.tap == Press::Expand && self.expanded.as_ref().is_some_and(|(kind, until)| *kind == view.kind && now < *until) {
            view.tap = Press::Dismiss;
            if view.kind == Kind::Song {
                view.tap = Press::PlayPause;
            }
        } else if view.tap == Press::Expand {
            view.actions.clear();
        }
        Some(view)
    }

    fn activity(&self, activity: &Activity) -> View {
        let claude = activity.claude();
        let kind = activity.kind();
        let (icon, tone, motion, text) = match activity.state {
            State::Working => ("rotate-cw", Tone::Normal, Motion::Spin, claude.then_some(Msg::ClaudeWorking)),
            State::Ask => ("bell", Tone::Ask, Motion::Pulse, Some(Msg::ClaudeAsk)),
            State::Done => ("check", Tone::Done, Motion::Still, Some(if claude { Msg::ClaudeDone } else { Msg::TaskDone })),
            State::Error => ("x", Tone::Danger, Motion::Still, Some(if claude { Msg::ClaudeError } else { Msg::TaskError })),
        };
        let mut label = activity.label.clone();
        if let Some(text) = text {
            let text = i18n::t(text);
            label = if label.is_empty() { text.into() } else { format!("{label} - {text}") };
        }
        if claude {
            let others = self.activities.iter().filter(|a| a.claude()).count().saturating_sub(1);
            if others > 0 {
                label = format!("{label}  +{others}");
            }
        }
        if let Some(progress) = activity.progress.filter(|_| activity.state == State::Working) {
            label = format!("{label}  {progress} %");
        }
        let tap = match activity.window {
            Some(_) => Press::Focus,
            None => Press::Dismiss,
        };
        View {
            progress: activity.progress.map(|progress| f32::from(progress) / 100.0),
            tone,
            motion,
            tap,
            actions: vec![("x", Press::Dismiss)],
            window: activity.window,
            ..plain(kind, icon, label)
        }
    }
}

fn plain(kind: Kind, icon: &'static str, label: String) -> View {
    View {
        kind,
        icon,
        label,
        progress: None,
        tone: Tone::Normal,
        motion: Motion::Still,
        spark: Vec::new(),
        tap: Press::Expand,
        actions: Vec::new(),
        window: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(id: &str, op: Op, state: Option<State>) -> Command {
        Command { op, id: id.into(), state, label: Some("x".into()), progress: None, window: Some(0xab) }
    }

    fn song() -> Option<Song> {
        Some(Song { line: "Queen - Song".into(), playing: true, fraction: 0.5 })
    }

    fn kind(island: &Island, now: u64) -> Option<Kind> {
        island.view(now, song(), None).map(|view| view.kind)
    }

    #[test]
    fn saving_power_keeps_only_what_cannot_wait() {
        let mut island = Island::default();
        island.copied(0);
        island.set_urgent_only(true);
        assert!(island.view(1, None, None).is_none());
        island.set_battery(10, false, 1);
        assert_eq!(island.view(2, None, None).unwrap().kind, Kind::LowBattery);
    }

    #[test]
    fn asking_beats_the_mic_and_the_mic_beats_work() {
        let mut island = Island::default();
        assert_eq!(kind(&island, 0), Some(Kind::Song));
        assert!(!island.command(command("claude:a", Op::Start, Some(State::Working)), 0));
        assert_eq!(kind(&island, 0), Some(Kind::ClaudeWorking("claude:a".into())));
        island.set_mic(Some(Mic { muted: false, sources: vec![1] }));
        assert_eq!(kind(&island, 0), Some(Kind::Mic));
        assert!(island.command(command("claude:a", Op::Update, Some(State::Ask)), 1));
        assert!(!island.command(command("claude:a", Op::Update, Some(State::Ask)), 2), "still the same question");
        let view = island.view(3, None, None).unwrap();
        assert_eq!((view.tap, view.window), (Press::Focus, Some(0xab)));
        assert!(view.actions.iter().all(|(_, press)| *press == Press::Dismiss), "never approves");
        island.command(command("claude:a", Op::End, None), 4);
        assert_eq!(kind(&island, 4), Some(Kind::Mic));
    }

    #[test]
    fn refreshes_of_equal_sessions_do_not_take_turns() {
        let mut island = Island::default();
        island.command(command("claude:a", Op::Start, Some(State::Working)), 0);
        island.command(command("claude:b", Op::Start, Some(State::Working)), 1);
        island.command(command("claude:a", Op::Update, Some(State::Working)), 2);
        assert_eq!(kind(&island, 2), Some(Kind::ClaudeWorking("claude:b".into())));
    }

    #[test]
    fn expanding_shows_the_keys_and_folds_back() {
        let mut island = Island::default();
        assert!(island.view(0, song(), None).unwrap().actions.is_empty());
        island.expand(Kind::Song, 0);
        assert_eq!(island.view(1, song(), None).unwrap().actions.len(), 4);
        assert_eq!(island.next_expiry(), Some(EXPANDED_MS));
        island.expire(EXPANDED_MS);
        assert!(island.view(EXPANDED_MS, song(), None).unwrap().actions.is_empty());
        assert_eq!(island.next_expiry(), None);
    }

    #[test]
    fn events_end_by_themselves_and_dismissals_hold() {
        let mut island = Island::default();
        island.copied(0);
        assert_eq!(kind(&island, 0), Some(Kind::Copied));
        assert_eq!(kind(&island, COPIED_MS), Some(Kind::Song));
        island.set_battery(50, false, 0);
        assert_eq!(kind(&island, COPIED_MS), Some(Kind::Song), "discharging is not news");
        island.set_battery(50, true, 5_000);
        assert_eq!(kind(&island, 5_000), Some(Kind::Charging));
        island.set_battery(10, false, 20_000);
        let low = island.view(20_000, None, None).unwrap();
        island.dismiss(&low);
        island.set_battery(9, false, 30_000);
        assert_eq!(island.view(30_000, None, None), None);
        let playing = island.view(30_000, song(), None).unwrap();
        island.dismiss(&playing);
        assert_eq!(island.view(30_000, song(), None), None, "the same song stays away");
    }

    #[test]
    fn a_finished_task_goes_and_the_list_is_bounded() {
        let mut island = Island::default();
        island.command(command("build", Op::Start, Some(State::Done)), 0);
        assert!(island.view(0, None, None).is_some());
        island.expire(TASK_END_MS);
        assert_eq!(island.next_expiry(), None);
        for index in 0..MAX_ACTIVITIES * 2 {
            island.command(command(&index.to_string(), Op::Start, None), 0);
        }
        assert_eq!(island.activities.len(), MAX_ACTIVITIES);
    }
}
