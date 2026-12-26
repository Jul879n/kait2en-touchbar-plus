// SPDX-License-Identifier: GPL-3.0-or-later

/// Horizontal multi-finger swipe, quantized into fixed-size steps.
#[derive(Clone, Copy, Debug)]
pub struct Swipe {
    pub kind: SwipeKind,
    anchor: f64,
    step: f64,
    fired: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SwipeKind {
    /// Dark bar: every step is one volume key.
    Volume,
    /// Dark bar, three fingers: every step is one brightness key.
    Brightness,
    /// Lit bar: the first step switches the layer, the rest of the swipe is
    /// ignored.
    Mode,
}

impl Swipe {
    pub fn new(kind: SwipeKind, x: f64, step: f64) -> Self {
        Self {
            kind,
            anchor: x,
            step: step.max(1.0),
            fired: false,
        }
    }

    /// Feeds the current centroid and returns the signed number of steps
    /// crossed since the previous call. A mode swipe reports at most one.
    pub fn advance(&mut self, x: f64) -> i32 {
        if self.kind == SwipeKind::Mode && self.fired {
            return 0;
        }
        let steps = ((x - self.anchor) / self.step).trunc() as i32;
        if steps == 0 {
            return 0;
        }
        self.fired = true;
        if self.kind == SwipeKind::Mode {
            return steps.signum();
        }
        self.anchor += f64::from(steps) * self.step;
        steps
    }
}

/// Finger travel that turns a touch on the workspace block into a scroll.
const SCROLL_SLOP_PX: f64 = 12.0;

/// One finger dragging the workspace block. Counted in cells.
#[derive(Clone, Copy, Debug)]
pub struct Scroll {
    start_x: f64,
    first: f64,
    pub moved: bool,
}

impl Scroll {
    pub fn new(x: f64, first: usize) -> Self {
        Self { start_x: x, first: first as f64, moved: false }
    }

    /// The first cell shown with the finger at `x`, `None` while it can
    /// still be a tap. The cells follow the finger, up to `max`.
    pub fn advance(&mut self, x: f64, pitch: f64, max: usize) -> Option<f32> {
        self.moved |= (x - self.start_x).abs() >= SCROLL_SLOP_PX;
        self.moved
            .then(|| (self.first - (x - self.start_x) / pitch.max(1.0)).clamp(0.0, max as f64) as f32)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_swipe_steps_both_ways_without_drift() {
        let mut swipe = Swipe::new(SwipeKind::Volume, 1000.0, 40.0);
        assert_eq!(swipe.advance(1039.0), 0);
        assert_eq!(swipe.advance(1041.0), 1);
        assert_eq!(swipe.advance(1125.0), 2);
        assert_eq!(swipe.advance(1080.0), -1);
        assert_eq!(swipe.advance(1040.0), -1);
    }

    #[test]
    fn workspace_scroll_taps_still_and_drags_within_bounds() {
        let mut scroll = Scroll::new(100.0, 2);
        assert_eq!(scroll.advance(108.0, 80.0, 6), None, "still a tap");
        assert_eq!(scroll.advance(20.0, 80.0, 6), Some(3.0), "dragging left shows later ones");
        assert_eq!(scroll.advance(100.0, 80.0, 6), Some(2.0), "and back stays a drag");
        assert_eq!(scroll.advance(900.0, 80.0, 6), Some(0.0));
        assert_eq!(scroll.advance(-900.0, 80.0, 6), Some(6.0));
    }

    #[test]
    fn mode_swipe_fires_once() {
        let mut swipe = Swipe::new(SwipeKind::Mode, 500.0, 160.0);
        assert_eq!(swipe.advance(400.0), 0);
        assert_eq!(swipe.advance(300.0), -1);
        assert_eq!(swipe.advance(0.0), 0);
        assert_eq!(swipe.advance(900.0), 0);
    }
}
