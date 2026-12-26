// SPDX-License-Identifier: GPL-3.0-or-later

//! Short animations of the lit bar. Each one starts from an event and ends by
//! itself: with none running there is no frame to wake for.

/// Frame interval while something moves.
pub const FRAME_MS: u64 = 20;
/// Frame interval of the lite set.
const LITE_FRAME_MS: u64 = 40;
const CASCADE_KEY_MS: u64 = 220;
const CASCADE_STAGGER_MS: u64 = 45;
const CASCADE_TOTAL_MS: u64 = 400;
const RIPPLE_MS: u64 = 300;
const DROP_MS: u64 = 380;
const LEVEL_MS: u64 = 400;
/// Volume, brightness, keyboard light and battery.
pub const LEVELS: usize = 4;

/// A wave from the finger, inside the key spanning `left..right`.
#[derive(Clone, Copy)]
pub struct Ripple {
    pub left: u16,
    pub right: u16,
    pub x: f32,
    pub y: f32,
    pub start_ms: u64,
}

/// The workspace highlight on its way, as (left, right) edges.
#[derive(Clone, Copy)]
struct Drop {
    from: (f32, f32),
    to: (f32, f32),
    start_ms: u64,
}

#[derive(Clone, Copy, Default)]
struct Level {
    from: f32,
    to: f32,
    start_ms: u64,
    known: bool,
}

impl Level {
    fn at(&self, now: u64) -> f32 {
        self.from + (self.to - self.from) * smooth(progress(now, self.start_ms, LEVEL_MS))
    }

    fn moving(&self, now: u64) -> bool {
        self.known && self.from != self.to && now.saturating_sub(self.start_ms) < LEVEL_MS
    }
}

#[derive(Default)]
pub struct Animator {
    cascade: Option<u64>,
    ripple: Option<Ripple>,
    drop: Option<Drop>,
    levels: [Level; LEVELS],
    scroll: Level,
    /// Only the drop and the cascade move, at fewer frames.
    lite: bool,
    /// When the next frame is due, `None` at rest.
    pub next_ms: Option<u64>,
}

fn ease(level: &mut Level, target: f32, animate: bool, now: u64) -> f32 {
    if !level.known || !animate {
        *level = Level { from: target, to: target, start_ms: now, known: true };
    } else if level.to != target {
        *level = Level { from: level.at(now), to: target, start_ms: now, known: true };
    }
    level.at(now)
}

fn progress(now: u64, start: u64, duration: u64) -> f32 {
    (now.saturating_sub(start) as f32 / duration as f32).clamp(0.0, 1.0)
}

fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Ease out that goes a little past the end and comes back.
fn ease_out_back(t: f32, overshoot: f32) -> f32 {
    let u = t.clamp(0.0, 1.0) - 1.0;
    1.0 + (overshoot + 1.0) * u * u * u + overshoot * u * u
}

impl Animator {
    pub fn start_cascade(&mut self, now: u64) {
        self.cascade = Some(now);
    }

    pub fn set_lite(&mut self, lite: bool) {
        self.lite = lite;
    }

    pub fn start_ripple(&mut self, ripple: Ripple) {
        self.ripple = (!self.lite).then_some(ripple);
    }

    pub fn cancel_ripple(&mut self) {
        self.ripple = None;
    }

    /// Moves the highlight from `from` (or from where it is now) to `to`.
    pub fn start_drop(&mut self, from: (f32, f32), to: (f32, f32), now: u64) {
        let from = self.drop_at(now).unwrap_or(from);
        self.drop = Some(Drop { from, to, start_ms: now });
    }

    /// Edges of the travelling highlight. The leading edge runs ahead and the
    /// trailing one follows, so it stretches like a drop.
    pub fn drop_at(&mut self, now: u64) -> Option<(f32, f32)> {
        self.drop = self.drop.filter(|drop| now.saturating_sub(drop.start_ms) < DROP_MS);
        let drop = self.drop?;
        let t = progress(now, drop.start_ms, DROP_MS);
        let lead = ease_out_back(t / 0.7, 1.2);
        let trail = ease_out_back((t - 0.25) / 0.75, 1.2);
        let (left, right) = if drop.to.0 > drop.from.0 { (trail, lead) } else { (lead, trail) };
        let mix = |from: f32, to: f32, share: f32| from + (to - from) * share;
        let left = mix(drop.from.0, drop.to.0, left);
        let right = mix(drop.from.1, drop.to.1, right);
        Some((left, right.max(left + (drop.to.1 - drop.to.0) * 0.6)))
    }

    /// The fill each level shows now, easing towards `targets` (0 to 1). With
    /// `animate` off it jumps there.
    pub fn levels(&mut self, targets: [Option<f32>; LEVELS], animate: bool, now: u64) -> [Option<f32>; LEVELS] {
        std::array::from_fn(|index| {
            let level = &mut self.levels[index];
            let Some(target) = targets[index] else {
                level.known = false;
                return None;
            };
            Some(ease(level, target, animate && !self.lite, now))
        })
    }

    /// Cells the workspace block has scrolled past, easing towards `target`.
    pub fn scroll(&mut self, target: f32, animate: bool, now: u64) -> f32 {
        ease(&mut self.scroll, target, animate && !self.lite, now)
    }

    /// Ends everything in place: levels keep their target.
    pub fn stop(&mut self) {
        self.cascade = None;
        self.ripple = None;
        self.drop = None;
        for level in self.levels.iter_mut().chain([&mut self.scroll]) {
            level.from = level.to;
        }
        self.next_ms = None;
    }

    /// Books the next frame after one drawn at `now`, if anything still moves.
    pub fn schedule(&mut self, now: u64) {
        let moving = self.cascade.is_some()
            || self.ripple.is_some()
            || self.drop.is_some()
            || self.scroll.moving(now)
            || self.levels.iter().any(|level| level.moving(now));
        let frame = if self.lite { LITE_FRAME_MS } else { FRAME_MS };
        self.next_ms = moving.then_some(now + frame);
    }

    /// Puts the cascade and the ripple over the finished `frame`, into `out`.
    /// `false` leaves `out` alone: the frame goes as it is. `keys` are the
    /// spans of all keys, `zone` the app zone the cascade moves.
    #[allow(clippy::too_many_arguments)]
    pub fn compose(
        &mut self,
        frame: &[u32],
        out: &mut Vec<u32>,
        width: usize,
        keys: &[(u16, u16)],
        zone: (u16, u16),
        radius: f32,
        color: u32,
        now: u64,
    ) -> bool {
        self.cascade = self.cascade.filter(|&start| now.saturating_sub(start) < CASCADE_TOTAL_MS);
        // A rebuilt row may have no key where the finger was.
        self.ripple = self.ripple.filter(|ripple| {
            now.saturating_sub(ripple.start_ms) < RIPPLE_MS && keys.contains(&(ripple.left, ripple.right))
        });
        if self.cascade.is_none() && self.ripple.is_none() {
            return false;
        }
        out.clear();
        out.extend_from_slice(frame);
        if let Some(start) = self.cascade {
            compose_cascade(frame, out, width, keys, zone, now.saturating_sub(start));
        }
        if let Some(ripple) = self.ripple {
            draw_ripple(out, width, ripple, radius, color, progress(now, ripple.start_ms, RIPPLE_MS));
        }
        true
    }
}

fn mix_pixel(from: u32, to: u32, share: f32) -> u32 {
    let channel = |shift: u32| {
        let (a, b) = (((from >> shift) & 0xff) as f32, ((to >> shift) & 0xff) as f32);
        ((a + (b - a) * share).round().clamp(0.0, 255.0) as u32) << shift
    };
    channel(16) | channel(8) | channel(0)
}

/// The keys of the app zone come up one after another.
fn compose_cascade(frame: &[u32], out: &mut [u32], width: usize, keys: &[(u16, u16)], zone: (u16, u16), elapsed: u64) {
    let height = out.len() / width.max(1);
    let right = usize::from(zone.1).min(width);
    let left = usize::from(zone.0).min(right);
    for row in out.chunks_mut(width) {
        row[left..right].fill(0);
    }
    let inside: Vec<_> = keys.iter().filter(|key| key.0 >= zone.0 && key.1 <= zone.1).collect();
    let stagger = (CASCADE_TOTAL_MS - CASCADE_KEY_MS)
        .checked_div(inside.len().saturating_sub(1) as u64)
        .map_or(0, |fit| fit.min(CASCADE_STAGGER_MS));
    for (index, &&(key_left, key_right)) in inside.iter().enumerate() {
        let t = progress(elapsed, index as u64 * stagger, CASCADE_KEY_MS);
        let offset = ((1.0 - ease_out_back(t, 1.7)) * height as f32 * 0.7).round() as isize;
        let opacity = (t * 1.5).min(1.0);
        for y in 0..height {
            let source = y as isize - offset;
            if source < 0 || source >= height as isize {
                continue;
            }
            for x in usize::from(key_left)..usize::from(key_right).min(width) {
                out[y * width + x] = mix_pixel(0, frame[source as usize * width + x], opacity);
            }
        }
    }
}

/// A circle growing from the finger and fading, clipped to the rounded key.
fn draw_ripple(out: &mut [u32], width: usize, ripple: Ripple, radius: f32, color: u32, t: f32) {
    let height = out.len() / width.max(1);
    let (left, right) = (f32::from(ripple.left), f32::from(ripple.right));
    let (top, bottom) = (1.0, height as f32 - 1.0);
    let radius = radius.min((right - left) / 2.0).min((bottom - top) / 2.0).max(0.0);
    let far = (ripple.x - left).max(right - ripple.x).hypot((ripple.y - top).max(bottom - ripple.y));
    let reach = far * (1.0 - (1.0 - t) * (1.0 - t));
    let share = 0.45 * (1.0 - t);
    for y in 0..height {
        let cy = y as f32 + 0.5;
        if cy < top || cy > bottom {
            continue;
        }
        for x in usize::from(ripple.left)..usize::from(ripple.right).min(width) {
            let cx = x as f32 + 0.5;
            let corner_x = (left + radius - cx).max(cx - (right - radius)).max(0.0);
            let corner_y = (top + radius - cy).max(cy - (bottom - radius)).max(0.0);
            if corner_x.hypot(corner_y) <= radius && (cx - ripple.x).hypot(cy - ripple.y) <= reach {
                let pixel = &mut out[y * width + x];
                *pixel = mix_pixel(*pixel, color, share);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDTH: usize = 200;
    const HEIGHT: usize = 60;
    const KEYS: [(u16, u16); 3] = [(10, 40), (50, 80), (120, 160)];

    fn frame() -> Vec<u32> {
        vec![0x0040_8020; WIDTH * HEIGHT]
    }

    fn at(out: &[u32], x: usize, y: usize) -> u32 {
        out[y * WIDTH + x]
    }

    #[test]
    fn nothing_running_books_no_frame() {
        let mut anim = Animator::default();
        let mut out = Vec::new();
        assert!(!anim.compose(&frame(), &mut out, WIDTH, &KEYS, (0, 100), 8.0, 0xffffff, 0));
        anim.schedule(0);
        assert_eq!(anim.next_ms, None);
    }

    #[test]
    fn cascade_staggers_the_zone_and_leaves_the_rest() {
        let mut anim = Animator::default();
        anim.start_cascade(0);
        let mut out = Vec::new();
        assert!(anim.compose(&frame(), &mut out, WIDTH, &KEYS, (0, 100), 8.0, 0xffffff, 30));
        // The first key is on its way up, the second has not started, the
        // gaps of the zone are black and the strip does not move.
        assert_eq!(at(&out, 20, 2), 0);
        assert_ne!(at(&out, 20, 58), 0);
        assert_eq!(at(&out, 60, 58), 0);
        assert_eq!(at(&out, 45, 30), 0);
        assert_eq!(at(&out, 130, 2), 0x0040_8020);
        assert!(!anim.compose(&frame(), &mut out, WIDTH, &KEYS, (0, 100), 8.0, 0xffffff, CASCADE_TOTAL_MS));
        anim.schedule(CASCADE_TOTAL_MS);
        assert_eq!(anim.next_ms, None);
    }

    #[test]
    fn cascade_ends_complete_with_many_keys() {
        let keys: Vec<(u16, u16)> = (0..12).map(|i| (i * 16, i * 16 + 12)).collect();
        let mut out = frame();
        compose_cascade(&frame(), &mut out, WIDTH, &keys, (0, 200), CASCADE_TOTAL_MS);
        assert!(keys.iter().all(|key| at(&out, usize::from(key.0), 30) == 0x0040_8020));
    }

    #[test]
    fn ripple_grows_from_the_finger_inside_its_key() {
        let mut anim = Animator::default();
        anim.start_ripple(Ripple { left: 50, right: 80, x: 55.0, y: 30.0, start_ms: 0 });
        let mut out = Vec::new();
        assert!(anim.compose(&frame(), &mut out, WIDTH, &KEYS, (0, 100), 8.0, 0xffffff, 40));
        assert_ne!(at(&out, 55, 30), 0x0040_8020);
        assert_eq!(at(&out, 79, 30), 0x0040_8020, "the wave has not arrived");
        assert_eq!(at(&out, 49, 30), 0x0040_8020, "outside the key");
        assert_eq!(at(&out, 50, 1), 0x0040_8020, "outside the rounded corner");
        // Without that key in the row the wave is dropped.
        assert!(!anim.compose(&frame(), &mut out, WIDTH, &KEYS[..1], (0, 100), 8.0, 0xffffff, 60));
    }

    #[test]
    fn drop_stretches_towards_its_target_and_ends() {
        let mut anim = Animator::default();
        anim.start_drop((0.0, 70.0), (160.0, 230.0), 0);
        let (left, right) = anim.drop_at(120).unwrap();
        assert!(right - left > 100.0, "stretched: {left} {right}");
        let (left, _) = anim.drop_at(DROP_MS - 1).unwrap();
        assert!((left - 160.0).abs() < 3.0);
        assert_eq!(anim.drop_at(DROP_MS), None);
    }

    #[test]
    fn lite_keeps_the_drop_at_fewer_frames() {
        let mut anim = Animator::default();
        anim.set_lite(true);
        anim.start_ripple(Ripple { left: 50, right: 80, x: 55.0, y: 30.0, start_ms: 0 });
        anim.levels([Some(0.2), None, None, None], true, 0);
        assert_eq!(anim.levels([Some(0.8), None, None, None], true, 10)[0], Some(0.8));
        anim.schedule(10);
        assert_eq!(anim.next_ms, None);
        anim.start_drop((0.0, 70.0), (160.0, 230.0), 10);
        anim.schedule(10);
        assert_eq!(anim.next_ms, Some(10 + LITE_FRAME_MS));
    }

    #[test]
    fn levels_ease_only_after_a_change() {
        let mut anim = Animator::default();
        let level = |value| [Some(value), None, None, None];
        assert_eq!(anim.levels(level(0.2), true, 0)[0], Some(0.2));
        anim.schedule(0);
        assert_eq!(anim.next_ms, None, "a first value is not a change");
        anim.levels(level(0.8), true, 10);
        anim.schedule(10);
        assert_eq!(anim.next_ms, Some(10 + FRAME_MS));
        let middle = anim.levels(level(0.8), true, 210)[0].unwrap();
        assert!(middle > 0.2 && middle < 0.8);
        assert_eq!(anim.levels(level(0.8), true, 500)[0], Some(0.8));
        assert_eq!(anim.levels(level(0.1), false, 600)[0], Some(0.1), "switched off");
    }
}
