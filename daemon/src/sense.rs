// SPDX-License-Identifier: GPL-3.0-or-later

//! What the island learns from the system, all of it by events: the microphone
//! (`pactl subscribe`), the clipboard (`wl-paste --watch`) and a busy CPU (a
//! pressure stall trigger of the kernel). At rest every thread sleeps.

use std::{
    fs::{self, OpenOptions},
    io::{BufRead, BufReader, Write},
    os::fd::AsRawFd,
    process::{Child, Command, Stdio},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, Thread},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail};
use serde::Deserialize;

use crate::{
    events::{Bus, Ext},
    hypr, widgets,
};

/// Battery saving: the load is not sampled.
static PAUSED: AtomicBool = AtomicBool::new(false);
static PRESSURE_THREAD: OnceLock<Thread> = OnceLock::new();

pub fn set_paused(paused: bool) {
    PAUSED.store(paused, Ordering::Relaxed);
    if let Some(thread) = PRESSURE_THREAD.get() {
        thread.unpark();
    }
}

const RETRY: Duration = Duration::from_secs(30);
/// Several audio events arrive together.
const MIC_SETTLE: Duration = Duration::from_millis(200);
/// Wake when some task waits for the CPU 300 ms within 2 s.
const PRESSURE: &str = "some 300000 2000000";
const SAMPLE: Duration = Duration::from_secs(2);
const BUSY_PERCENT: u8 = 75;
const CALM_PERCENT: u8 = 55;
/// Samples in a row to show the load (10 s) and to drop it.
const BUSY_SAMPLES: u8 = 5;
const CALM_SAMPLES: u8 = 3;
const HISTORY: usize = 30;

#[derive(Clone, Debug, PartialEq)]
pub struct Mic {
    pub muted: bool,
    /// Sources being recorded, by pactl index.
    pub sources: Vec<u32>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Load {
    pub percent: u8,
    pub temp_c: Option<i16>,
    pub history: Vec<u8>,
}

fn thread_named(name: &str, run: impl Fn() -> Result<()> + Send + 'static) -> Result<()> {
    let label = name.to_owned();
    thread::Builder::new().name(label.clone()).spawn(move || {
        let mut reported = false;
        loop {
            if let Err(error) = run()
                && !reported
            {
                eprintln!("kait2en-touchbar-plus: {label}: {error:#}");
                reported = true;
            }
            thread::sleep(RETRY);
        }
    })?;
    Ok(())
}

fn lines(program: &str, args: &[&str]) -> Result<(Child, std::io::Lines<BufReader<std::process::ChildStdout>>)> {
    let mut child = Command::new(program)
        .args(args)
        // pactl translates its event lines.
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("start {program}"))?;
    let out = child.stdout.take().context("child output")?;
    Ok((child, BufReader::new(out).lines()))
}

pub fn watch(bus: Bus) -> Result<()> {
    let mic = bus.clone();
    thread_named("microphone", move || microphone(&mic))?;
    if hypr::active() {
        let clipboard = bus.clone();
        thread_named("clipboard", move || copies(&clipboard))?;
    }
    thread_named("cpu-pressure", move || pressure(&bus))
}

#[derive(Deserialize)]
struct Recording {
    source: u32,
    #[serde(default)]
    corked: bool,
    #[serde(default)]
    properties: std::collections::HashMap<String, serde_json::Value>,
}

#[derive(Deserialize)]
struct Source {
    index: u32,
    #[serde(default)]
    mute: bool,
    #[serde(default)]
    monitor_source: String,
}

/// Whether an app is listening to a microphone. Left out: paused streams, the
/// plumbing of the audio server (filters are passive), peak meters and
/// recordings of what plays (a monitor).
fn recording(outputs: &[Recording], sources: &[Source]) -> Option<Mic> {
    let property = |output: &Recording, name: &str| {
        output.properties.get(name).and_then(serde_json::Value::as_str).unwrap_or_default().to_owned()
    };
    let used: Vec<&Source> = outputs
        .iter()
        .filter(|output| !output.corked)
        .filter(|output| property(output, "node.passive") != "true")
        .filter(|output| property(output, "stream.monitor") != "true" && property(output, "stream.capture.sink") != "true")
        .filter(|output| property(output, "application.id") != "org.PulseAudio.pavucontrol")
        .filter_map(|output| sources.iter().find(|source| source.index == output.source))
        // A monitor names the sink it copies.
        .filter(|source| source.monitor_source.is_empty())
        .collect();
    let mut indexes: Vec<u32> = used.iter().map(|source| source.index).collect();
    indexes.sort_unstable();
    indexes.dedup();
    (!used.is_empty()).then(|| Mic { muted: used.iter().all(|source| source.mute), sources: indexes })
}

fn list<T: serde::de::DeserializeOwned>(what: &str) -> Result<Vec<T>> {
    let out = Command::new("pactl").args(["-f", "json", "list", what]).env("LC_ALL", "C").output()?;
    serde_json::from_slice(&out.stdout).with_context(|| format!("pactl list {what}"))
}

fn microphone(bus: &Bus) -> Result<()> {
    let (mut child, events) = lines("pactl", &["subscribe"])?;
    let (sender, receiver) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in events.map_while(Result::ok) {
            // `source-output` and `source #n`, not clients nor sinks.
            if line.contains(" on source") && sender.send(()).is_err() {
                break;
            }
        }
    });
    let mut last = None;
    loop {
        let now = recording(&list("source-outputs")?, &list("sources")?);
        if now != last {
            last = now.clone();
            bus.send(Ext::Mic(now));
        }
        if receiver.recv().is_err() {
            break;
        }
        thread::sleep(MIC_SETTLE);
        while receiver.try_recv().is_ok() {}
    }
    let _ = child.wait();
    let _ = reader.join();
    bus.send(Ext::Mic(None));
    bail!("pactl subscribe ended")
}

/// Mutes the sources being recorded, or unmutes them.
pub fn set_mute(mic: &Mic, mute: bool) {
    let sources = mic.sources.clone();
    thread::spawn(move || {
        for source in sources {
            let result = Command::new("pactl")
                .args(["set-source-mute", &source.to_string(), if mute { "1" } else { "0" }])
                .status();
            if let Err(error) = result {
                eprintln!("kait2en-touchbar-plus: pactl: {error}");
            }
        }
    });
}

/// One line per change of the clipboard; its content is never read.
fn copies(bus: &Bus) -> Result<()> {
    let started = Instant::now();
    let (mut child, changes) = lines("wl-paste", &["--watch", "echo"])?;
    for line in changes {
        line?;
        // The first one reports what was there before the daemon.
        if started.elapsed() > Duration::from_secs(1) {
            bus.send(Ext::Clipboard);
        }
    }
    let _ = child.wait();
    bail!("wl-paste ended")
}

/// Decides from CPU samples whether the load is worth showing.
#[derive(Default)]
struct Watch {
    busy: u8,
    calm: u8,
    shown: bool,
    history: Vec<u8>,
}

impl Watch {
    /// Returns whether to go on sampling.
    fn sample(&mut self, percent: u8) -> bool {
        if self.history.len() >= HISTORY {
            self.history.remove(0);
        }
        self.history.push(percent);
        self.busy = if percent >= BUSY_PERCENT { self.busy.saturating_add(1) } else { 0 };
        // Before it shows, anything short of busy counts to give up.
        let calm = if self.shown { CALM_PERCENT } else { BUSY_PERCENT };
        self.calm = if percent < calm { self.calm.saturating_add(1) } else { 0 };
        self.shown |= self.busy >= BUSY_SAMPLES;
        self.calm < CALM_SAMPLES
    }
}

fn cpu_times() -> Result<(u64, u64)> {
    widgets::parse_proc_stat(&fs::read_to_string("/proc/stat")?).context("/proc/stat")
}

fn pressure(bus: &Bus) -> Result<()> {
    let mut trigger = OpenOptions::new().read(true).write(true).open("/proc/pressure/cpu")?;
    trigger.write_all(format!("{PRESSURE}\0").as_bytes()).context("CPU pressure trigger")?;
    let _ = PRESSURE_THREAD.set(thread::current());
    loop {
        while PAUSED.load(Ordering::Relaxed) {
            thread::park();
        }
        let mut fd = libc::pollfd { fd: trigger.as_raw_fd(), events: libc::POLLPRI, revents: 0 };
        if unsafe { libc::poll(&mut fd, 1, -1) } < 0 {
            bail!("poll: {}", std::io::Error::last_os_error());
        }
        if fd.revents & libc::POLLERR != 0 {
            bail!("CPU pressure trigger lost");
        }
        if PAUSED.load(Ordering::Relaxed) {
            continue;
        }
        let mut watch = Watch::default();
        let mut before = cpu_times()?;
        loop {
            thread::sleep(SAMPLE);
            if PAUSED.load(Ordering::Relaxed) {
                break;
            }
            let now = cpu_times()?;
            let (busy, total) = (now.0.saturating_sub(before.0), now.1.saturating_sub(before.1));
            before = now;
            let percent = (busy * 100).checked_div(total).unwrap_or(0).min(100) as u8;
            let go_on = watch.sample(percent);
            if !go_on {
                break;
            }
            if watch.shown {
                let temp_c = widgets::read_temperature();
                bus.send(Ext::Load(Some(Load { percent, temp_c, history: watch.history.clone() })));
            }
        }
        if watch.shown {
            bus.send(Ext::Load(None));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_sustained_load_shows() {
        let mut watch = Watch::default();
        assert!([90, 90, 90, 90, 40].into_iter().all(|percent| watch.sample(percent)));
        assert!(!watch.shown, "a short burst");
        assert!([90; 5].into_iter().all(|percent| watch.sample(percent)));
        assert!(watch.shown);
        assert!(watch.sample(10) && watch.sample(10));
        assert!(!watch.sample(10));
    }

    #[test]
    fn plumbing_monitors_and_paused_streams_are_not_the_mic() {
        let sources: Vec<Source> = serde_json::from_str(
            r#"[{"index":1,"mute":false,"monitor_source":""},{"index":2,"monitor_source":"alsa_output"}]"#,
        )
        .unwrap();
        let outputs = |text: &str| recording(&serde_json::from_str::<Vec<Recording>>(text).unwrap(), &sources);
        assert_eq!(outputs(r#"[{"source":1,"corked":true},{"source":2,"corked":false}]"#), None);
        assert_eq!(outputs(r#"[{"source":1,"properties":{"node.passive":"true"}}]"#), None);
        assert_eq!(outputs(r#"[{"source":1},{"source":1}]"#), Some(Mic { muted: false, sources: vec![1] }));
    }
}
