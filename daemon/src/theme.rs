// SPDX-License-Identifier: GPL-3.0-or-later

//! Colors of the bar themes. `classic` has none: it keeps the outline look.

use std::{fs, path::PathBuf, time::SystemTime};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Palette {
    /// Key background (unused by `vivid`, which tints it per icon).
    pub key: u32,
    pub fg: u32,
    pub active: u32,
    pub danger: u32,
    pub vivid: bool,
}

const MACOS: Palette = Palette { key: 0x2c2c2e, fg: 0xffffff, active: 0x0a84ff, danger: 0xff453a, vivid: false };
const VIVID: Palette = Palette { key: 0, fg: 0xdce6ff, active: 0x4da3ff, danger: 0xff5a67, vivid: true };

impl Palette {
    /// `None` draws the classic look, also for `dms` without its colors file.
    pub fn load(theme: &str) -> Option<Self> {
        match theme {
            "macos" => Some(MACOS),
            "vivid" => Some(VIVID),
            "dms" => dms(&fs::read_to_string(dms_path()).ok()?),
            _ => None,
        }
    }
}

/// Change time of the file the theme reads, if it reads one.
pub fn modified(theme: &str) -> Option<SystemTime> {
    (theme == "dms").then(|| fs::metadata(dms_path()).and_then(|meta| meta.modified()).ok()).flatten()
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
}
