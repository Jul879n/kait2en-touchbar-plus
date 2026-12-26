// SPDX-License-Identifier: GPL-3.0-or-later

//! Whether the screen is locked or the monitors are off. The bar follows
//! both: a dark screen means a dark bar.
//!
//! Hyprland has no Mutter: monitor power is polled, and so is the lock state in
//! case the `ActiveChanged` signal of the shell's screen saver does not arrive.

use std::{
    collections::HashMap,
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::Duration,
};

use anyhow::{Context, Result};
use zbus::blocking::{Connection, MessageIterator};
use zbus::zvariant::OwnedValue;
use zbus::{MatchRule, message::Type};

use crate::{
    events::{Bus, Ext},
    hypr,
};

static SAVING: AtomicBool = AtomicBool::new(false);

/// Battery saving: half as many Hyprland wake-ups.
pub fn set_saving(saving: bool) {
    SAVING.store(saving, Ordering::Relaxed);
}

const MUTTER: &str = "org.gnome.Mutter.DisplayConfig";
const MUTTER_PATH: &str = "/org/gnome/Mutter/DisplayConfig";

pub fn watch(bus: Bus) -> Result<()> {
    let power = bus.clone();
    thread::Builder::new()
        .name("screensaver-signals".to_owned())
        .spawn(move || retry("screen lock listener", || lock_listen(&bus)))?;
    thread::Builder::new()
        .name("display-power".to_owned())
        .spawn(move || {
            retry("display power listener", || {
                if hypr::active() { hypr_poll(&power) } else { power_listen(&power) }
            })
        })?;
    Ok(())
}

fn retry(name: &str, listen: impl Fn() -> Result<()>) {
    // Los primeros fallos son gnome-shell aún sin iniciar: se informa solo el tercero.
    let mut failures = 0u32;
    loop {
        if let Err(error) = listen() {
            failures += 1;
            if failures == 3 {
                eprintln!("kait2en-touchbar-plus: {name}: {error:#}");
            }
        }
        thread::sleep(Duration::from_secs(5));
    }
}

fn lock_listen(bus: &Bus) -> Result<()> {
    let connection = Connection::session().context("connect session bus")?;
    // The first state, so a lock that began before the daemon is not missed.
    bus.send(Ext::ScreenLocked(locked(&connection)?));
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .path("/org/gnome/ScreenSaver")?
        .interface("org.gnome.ScreenSaver")?
        .member("ActiveChanged")?
        .build();
    for message in MessageIterator::for_match_rule(rule, &connection, None)? {
        let Ok((active,)) = message?.body().deserialize::<(bool,)>() else {
            continue;
        };
        bus.send(Ext::ScreenLocked(active));
    }
    Err(anyhow::anyhow!("session bus iterator ended"))
}

fn locked(connection: &Connection) -> Result<bool> {
    let (active,): (bool,) = connection
        .call_method(
            Some("org.gnome.ScreenSaver"),
            "/org/gnome/ScreenSaver",
            Some("org.gnome.ScreenSaver"),
            "GetActive",
            &(),
        )?
        .body()
        .deserialize()?;
    Ok(active)
}

/// Reports changes of the lock (every 2 s) and of monitor power (every 4 s);
/// both every 4 s while saving power.
fn hypr_poll(bus: &Bus) -> Result<()> {
    let connection = Connection::session().context("connect session bus")?;
    let (mut was_locked, mut was_on) = (None, None);
    let mut reported = false;
    for tick in (0..2u8).cycle() {
        // Without a screen saver the monitor power is still worth reporting.
        match locked(&connection) {
            Ok(now_locked) => {
                if was_locked.replace(now_locked) != Some(now_locked) {
                    bus.send(Ext::ScreenLocked(now_locked));
                }
            }
            Err(error) if !reported => {
                eprintln!("kait2en-touchbar-plus: screen lock state: {error:#}");
                reported = true;
            }
            Err(_) => {}
        }
        let saving = SAVING.load(Ordering::Relaxed);
        if tick == 0 || saving {
            let on = hypr::monitors_on()?;
            if was_on.replace(on) != Some(on) {
                bus.send(Ext::ScreenPower(on));
            }
        }
        thread::sleep(Duration::from_secs(if saving { 4 } else { 2 }));
    }
    Ok(())
}

/// Mutter's `PowerSaveMode` is 0 while the monitors are on.
fn power_listen(bus: &Bus) -> Result<()> {
    let connection = Connection::session().context("connect session bus")?;
    let (mode,): (OwnedValue,) = connection
        .call_method(
            Some(MUTTER),
            MUTTER_PATH,
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &(MUTTER, "PowerSaveMode"),
        )?
        .body()
        .deserialize()?;
    bus.send(Ext::ScreenPower(i32::try_from(mode)? == 0));
    let rule = MatchRule::builder()
        .msg_type(Type::Signal)
        .path(MUTTER_PATH)?
        .interface("org.freedesktop.DBus.Properties")?
        .member("PropertiesChanged")?
        .build();
    for message in MessageIterator::for_match_rule(rule, &connection, None)? {
        let message = message?;
        let Ok((interface, changed, _)) =
            message.body().deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>()
        else {
            continue;
        };
        if interface != MUTTER {
            continue;
        }
        if let Some(mode) = changed.get("PowerSaveMode").and_then(|value| i32::try_from(value).ok()) {
            bus.send(Ext::ScreenPower(mode == 0));
        }
    }
    Err(anyhow::anyhow!("session bus iterator ended"))
}
