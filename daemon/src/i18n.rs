// SPDX-License-Identifier: GPL-3.0-or-later

//! Texts the bar draws itself, in Spanish or English.

use std::sync::atomic::{AtomicU8, Ordering};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Lang {
    Es = 0,
    En = 1,
}

#[derive(Clone, Copy)]
pub enum Msg {
    NoEvents,
    Break,
    Work,
    CopyFailed,
    Unlock,
    WithTouchId,
    TryAgain,
    UsePassword,
    Unlocked,
    Copied,
    MicInUse,
    MicMuted,
    Charging,
    LowBattery,
    Focus,
    ClaudeWorking,
    ClaudeAsk,
    ClaudeDone,
    ClaudeError,
    TaskDone,
    TaskError,
}

static CURRENT: AtomicU8 = AtomicU8::new(Lang::Es as u8);

/// `auto` follows the locale (`en*` is English, anything else Spanish).
pub fn resolve(setting: &str, locale: &str) -> Lang {
    match setting {
        "en" => Lang::En,
        "es" => Lang::Es,
        _ if locale.starts_with("en") => Lang::En,
        _ => Lang::Es,
    }
}

pub fn set(setting: &str) {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    CURRENT.store(resolve(setting, &locale) as u8, Ordering::Relaxed);
}

/// Language code, as in `Name[es]=` of a desktop entry.
pub fn code() -> &'static str {
    if CURRENT.load(Ordering::Relaxed) == Lang::En as u8 { "en" } else { "es" }
}

pub fn t(msg: Msg) -> &'static str {
    let english = CURRENT.load(Ordering::Relaxed) == Lang::En as u8;
    match (msg, english) {
        (Msg::NoEvents, false) => "sin eventos",
        (Msg::NoEvents, true) => "no events",
        (Msg::Break, false) => "Descanso",
        (Msg::Break, true) => "Break",
        (Msg::Work, false) => "A trabajar",
        (Msg::Work, true) => "Back to work",
        (Msg::CopyFailed, false) => "No se pudo copiar",
        (Msg::CopyFailed, true) => "Could not copy",
        (Msg::Unlock, false) => "Desbloquear",
        (Msg::Unlock, true) => "Unlock",
        (Msg::WithTouchId, false) => " con Touch ID",
        (Msg::WithTouchId, true) => " with Touch ID",
        (Msg::TryAgain, false) => "Intentar de nuevo",
        (Msg::TryAgain, true) => "Try Again",
        (Msg::UsePassword, false) => "Usar contrase\u{f1}a",
        (Msg::UsePassword, true) => "Use Password",
        (Msg::Unlocked, false) => "Desbloqueado",
        (Msg::Unlocked, true) => "Unlocked",
        (Msg::Copied, false) => "Copiado",
        (Msg::Copied, true) => "Copied",
        (Msg::MicInUse, false) => "Micr\u{f3}fono en uso",
        (Msg::MicInUse, true) => "Microphone in use",
        (Msg::MicMuted, false) => "Micr\u{f3}fono silenciado",
        (Msg::MicMuted, true) => "Microphone muted",
        (Msg::Charging, false) => "Cargando",
        (Msg::Charging, true) => "Charging",
        (Msg::LowBattery, false) => "Bater\u{ed}a baja",
        (Msg::LowBattery, true) => "Low battery",
        (Msg::Focus, false) => "Pomodoro",
        (Msg::Focus, true) => "Pomodoro",
        (Msg::ClaudeWorking, false) => "Trabajando",
        (Msg::ClaudeWorking, true) => "Working",
        (Msg::ClaudeAsk, false) => "Pide permiso",
        (Msg::ClaudeAsk, true) => "Needs permission",
        (Msg::ClaudeDone, false) => "Listo",
        (Msg::ClaudeDone, true) => "Done",
        (Msg::ClaudeError, false) => "Error de la API",
        (Msg::ClaudeError, true) => "API error",
        (Msg::TaskDone, false) => "Terminado",
        (Msg::TaskDone, true) => "Finished",
        (Msg::TaskError, false) => "Fall\u{f3}",
        (Msg::TaskError, true) => "Failed",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_setting_and_locale() {
        assert_eq!(resolve("auto", "en_US.UTF-8"), Lang::En);
        assert_eq!(resolve("auto", "es_CL.UTF-8"), Lang::Es);
        assert_eq!(resolve("auto", ""), Lang::Es);
        assert_eq!(resolve("en", "es_CL.UTF-8"), Lang::En);
        assert_eq!(resolve("es", "en_US.UTF-8"), Lang::Es);
    }
}
