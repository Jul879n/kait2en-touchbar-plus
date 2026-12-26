// SPDX-License-Identifier: GPL-3.0-or-later

//! Power profiles: which one applies and the idle limits it brings.

/// Ordered from the one that does the most to the one that saves the most.
#[derive(Clone, Copy, Debug, PartialEq, PartialOrd)]
pub enum Profile {
    Performance,
    Balanced,
    Saver,
}

/// `battery` is the percent and whether the machine runs on it; `None` while
/// unknown, and on machines without one.
pub fn resolve(mode: &str, limit: u32, battery: Option<(u8, bool)>) -> Profile {
    match mode {
        "performance" => Profile::Performance,
        "balanced" => Profile::Balanced,
        "saver" => Profile::Saver,
        _ => match battery {
            Some((percent, true)) if u32::from(percent) <= limit => Profile::Saver,
            Some((_, true)) => Profile::Balanced,
            _ => Profile::Performance,
        },
    }
}

/// Dim and off delays (0 = never) as they apply now.
pub fn idle_limits(dim_ms: u64, off_ms: u64, profile: Profile) -> (u64, u64) {
    let cap = |ms: u64, most: u64| if ms == 0 { most } else { ms.min(most) };
    match profile {
        Profile::Performance => (dim_ms, off_ms),
        Profile::Balanced => (cap(dim_ms, 60_000), cap(off_ms, 180_000)),
        Profile::Saver => (cap(dim_ms, 30_000), cap(off_ms, 60_000)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_follows_the_charger_and_the_limit() {
        assert_eq!(resolve("auto", 30, Some((10, false))), Profile::Performance);
        assert_eq!(resolve("auto", 30, None), Profile::Performance);
        assert_eq!(resolve("auto", 30, Some((31, true))), Profile::Balanced);
        assert_eq!(resolve("auto", 30, Some((30, true))), Profile::Saver);
        assert_eq!(resolve("performance", 30, Some((5, true))), Profile::Performance);
        assert_eq!(resolve("balanced", 30, Some((5, true))), Profile::Balanced);
        assert_eq!(resolve("saver", 30, None), Profile::Saver);
    }

    #[test]
    fn profiles_only_shorten_the_idle_delays() {
        assert_eq!(idle_limits(120_000, 0, Profile::Performance), (120_000, 0));
        assert_eq!(idle_limits(120_000, 0, Profile::Balanced), (60_000, 180_000));
        assert_eq!(idle_limits(120_000, 0, Profile::Saver), (30_000, 60_000));
        assert_eq!(idle_limits(10_000, 20_000, Profile::Saver), (10_000, 20_000));
    }
}
