// SPDX-License-Identifier: GPL-3.0-or-later

//! Colors of the bar themes. `classic` has none: it keeps the outline look.
//! Besides the built-in ones, `themes/<name>.toml` in the configuration
//! folder are themes of the user.

use std::{fs, path::PathBuf, time::SystemTime};

use anyhow::{Context, Result, bail, ensure};
use serde::Deserialize;

pub const BUILTIN: [&str; 4] = ["dms", "macos", "vivid", "classic"];
pub const DEFAULT_RADIUS: u8 = 8;
const MAX_RADIUS: u8 = 30;

/// How an idle key is drawn: filled, a full border in the key color, or nothing.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Style {
    #[default]
    Filled,
    Outline,
    Flat,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Key background (unused by `vivid`, which tints it per icon).
    pub key: u32,
    pub fg: u32,
    pub active: u32,
    pub danger: u32,
    pub vivid: bool,
    /// Corner radius of the keys.
    pub radius: u8,
    pub style: Style,
}

const MACOS: Palette = Palette { key: 0x2c2c2e, fg: 0xffffff, active: 0x0a84ff, danger: 0xff453a, vivid: false, radius: DEFAULT_RADIUS, style: Style::Filled };
const VIVID: Palette = Palette { key: 0, fg: 0xdce6ff, active: 0x4da3ff, danger: 0xff5a67, vivid: true, radius: DEFAULT_RADIUS, style: Style::Filled };

impl Palette {
    /// `None` draws the classic look, also for `dms` without its colors file
    /// and for a theme of the user that is missing or broken.
    pub fn load(theme: &str) -> Option<Self> {
        match theme {
            "macos" => Some(MACOS),
            "vivid" => Some(VIVID),
            "dms" => dms(&fs::read_to_string(dms_path()).ok()?),
            "classic" => None,
            name => custom(name)
                .map_err(|error| eprintln!("kait2en-touchbar-plus: theme {name}: {error:#}; using classic"))
                .ok(),
        }
    }
}

/// Only plain file names, so a theme can never point outside its folder.
pub fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn themes_dir() -> PathBuf {
    crate::config::plus_dir().join("themes")
}

fn custom(name: &str) -> Result<Palette> {
    ensure!(valid_name(name), "a theme is a file name, without a path");
    let path = themes_dir().join(format!("{name}.toml"));
    let small = fs::metadata(&path).is_ok_and(|meta| meta.is_file() && meta.len() <= 1 << 16);
    ensure!(small, "{} is not a readable theme file", path.display());
    parse(&fs::read_to_string(&path)?).with_context(|| format!("invalid {}", path.display()))
}

fn parse(body: &str) -> Result<Palette> {
    #[derive(Deserialize)]
    #[serde(deny_unknown_fields)]
    struct File {
        key: String,
        fg: String,
        active: String,
        danger: String,
        radius: Option<u8>,
        #[serde(default)]
        style: Style,
    }
    let file: File = toml::from_str(body)?;
    let color = |name: &str, value: &str| {
        crate::config::parse_color(value).with_context(|| format!("{name} must be #rrggbb"))
    };
    let fg = color("fg", &file.fg)?;
    // Everything on the black bar is drawn in it, and dimmed relative to it.
    if [fg >> 16 & 0xff, fg >> 8 & 0xff, fg & 0xff].into_iter().max() < Some(64) {
        bail!("fg is too dark to show on the black bar");
    }
    let radius = file.radius.unwrap_or(DEFAULT_RADIUS);
    ensure!(radius <= MAX_RADIUS, "radius must be 0..{MAX_RADIUS}");
    Ok(Palette {
        key: color("key", &file.key)?,
        fg,
        active: color("active", &file.active)?,
        danger: color("danger", &file.danger)?,
        vivid: false,
        radius,
        style: file.style,
    })
}

/// Every theme file of the user and the selected one, for `--check-config`.
pub fn check(selected: &str) -> Result<()> {
    if !BUILTIN.contains(&selected) {
        custom(selected).with_context(|| format!("theme {selected:?}"))?;
    }
    let Ok(entries) = fs::read_dir(themes_dir()) else {
        return Ok(());
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.extension().is_some_and(|extension| extension == "toml") {
            let name = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
            custom(name).with_context(|| format!("theme {name:?}"))?;
        }
    }
    Ok(())
}

/// Change time of the file the theme reads, if it reads one.
pub fn modified(theme: &str) -> Option<SystemTime> {
    let path = match theme {
        "dms" => dms_path(),
        "macos" | "vivid" | "classic" => return None,
        name if valid_name(name) => themes_dir().join(format!("{name}.toml")),
        _ => return None,
    };
    fs::metadata(path).and_then(|meta| meta.modified()).ok()
}

fn dms_path() -> PathBuf {
    crate::config::config_home().join("gtk-4.0/dank-colors.css")
}

fn dms(css: &str) -> Option<Palette> {
    let color = |name: &str| {
        css.lines().find_map(|line| {
            let mut words = line.trim().strip_prefix("@define-color")?.split_whitespace();
            (words.next()? == name).then_some(())?;
            let hex = words.next()?.trim_end_matches(';').strip_prefix('#')?;
            (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
        })
    };
    // Titles, sliders and F keys are drawn on black: the dark text of a light
    // scheme would not show, so it keeps the classic look.
    let fg = color("window_fg_color").filter(|&fg| {
        let channels = [fg >> 16 & 0xff, fg >> 8 & 0xff, fg & 0xff];
        channels.into_iter().max() >= Some(128)
    })?;
    Some(Palette {
        key: color("card_bg_color")?,
        fg,
        active: color("accent_bg_color")?,
        danger: color("error_bg_color")?,
        vivid: false,
        radius: DEFAULT_RADIUS,
        style: Style::Filled,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dms_colors_need_all_four_roles() {
        let css = "@define-color error_bg_color #ff7a93;\n@define-color accent_bg_color #b388ff;\n\
                   @define-color window_fg_color #ede3fa;\n@define-color card_bg_color #281b40;\n";
        assert_eq!(dms(css).map(|p| (p.key, p.fg, p.active, p.danger)), Some((0x281b40, 0xede3fa, 0xb388ff, 0xff7a93)));
        assert_eq!(dms("@define-color accent_bg_color #b388ff;"), None);
        assert_eq!(dms(&css.replace("#ede3fa", "#1d1b20")), None, "light scheme");
    }

    #[test]
    fn user_themes_are_parsed_and_checked() {
        let body = "key = \"#4a4f5c\"\nfg = \"#d8dce6\"\nactive = \"#d8dce6\"\ndanger = \"#ff453a\"\n";
        let theme = parse(body).unwrap();
        assert_eq!((theme.key, theme.radius, theme.style, theme.vivid), (0x4a4f5c, 8, Style::Filled, false));
        let outline = parse(&format!("{body}radius = 26\nstyle = \"outline\"")).unwrap();
        assert_eq!((outline.radius, outline.style), (26, Style::Outline));
        for bad in ["radius = 31", "style = \"left\"", "extra = 1"] {
            assert!(parse(&format!("{body}{bad}")).is_err(), "{bad}");
        }
        assert!(parse(&body.replace("fg = \"#d8dce6\"", "fg = \"#101010\"")).is_err(), "dark fg");
        assert!(parse(&body.replace("#4a4f5c", "red")).is_err());
        assert!(parse("fg = \"#ffffff\"").is_err(), "colors are required");
    }

    #[test]
    fn theme_names_are_plain_file_names() {
        assert!(valid_name("rojo-nocturno") && valid_name("Ambar_2.0"));
        for bad in ["", "../x", "a/b", ".hidden", "con espacio"] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
