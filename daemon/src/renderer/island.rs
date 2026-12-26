// SPDX-License-Identifier: GPL-3.0-or-later

//! The island at the right end of the app zone: its place in the row and its
//! drawing.

use super::*;
use crate::island::{Motion, Tone, View};

/// Width of the text part, and of each key beside it.
const BODY: u16 = 360;
const ACTION: u16 = 84;
const PADDING: f32 = 18.0;
const ICON_SPACE: f32 = 40.0;
const SPARK: f32 = 110.0;
const TEXT_SIZE: f32 = 22.0;
const ASK: u32 = 0x00ff_c83d;
const DONE: u32 = 0x003d_dc97;
const DANGER: u32 = 0x00ff_5a67;
/// Narrowest text part of the island; its label is cut to fit.
const BODY_MIN: u16 = 200;
/// How far the island travels as it comes in.
const ENTER_PX: f32 = 40.0;

/// What moves in the island right now.
#[derive(Clone, Copy, Debug)]
pub struct IslandFrame {
    /// 0 just arrived, 1 in place.
    pub enter: f32,
    /// Position in the running movement, 0 to 1; `None` keeps it still.
    pub phase: Option<f32>,
}

/// Narrowest width at which a key still reads.
fn min_width(glyph: Glyph) -> u16 {
    match glyph {
        Glyph::Blank => 0,
        Glyph::Widget(WidgetKind::Clock | WidgetKind::Weather | WidgetKind::Cpu | WidgetKind::Memory) => 100,
        Glyph::Widget(WidgetKind::Temperature | WidgetKind::Fan) => 100,
        Glyph::Widget(WidgetKind::Battery | WidgetKind::Pomodoro) => 110,
        Glyph::Widget(WidgetKind::NowPlaying | WidgetKind::Hilda) => 140,
        Glyph::Widget(WidgetKind::Network | WidgetKind::NextEvent) => 180,
        _ => 56,
    }
}

impl Layout {
    /// The row of `app` and `strip`, with the island. When they do not all fit
    /// at a readable width, items of the app zone are left out whole, from the
    /// end, and removed from `app` and `slots`.
    #[allow(clippy::too_many_arguments)]
    pub fn fitted(
        app: &mut Vec<ItemKind>,
        slots: &mut Vec<Slot>,
        strip: &[ItemKind],
        strip_slots: &[Slot],
        strip_col: Option<u16>,
        width: u16,
        physical_escape: bool,
        ctx: &LayoutCtx,
        view: Option<&View>,
    ) -> Self {
        loop {
            let mut layout =
                Self::from_placed(app, slots, strip, strip_slots, strip_col, width, physical_escape, ctx);
            if let Some(view) = view {
                layout.add_island(view);
            }
            // The workspaces stay: they open the row whatever happens.
            let last = app.iter().rposition(|item| *item != ItemKind::Workspaces);
            match last {
                Some(at) if !layout.readable() => {
                    app.remove(at);
                    if at < slots.len() {
                        slots.remove(at);
                    }
                }
                _ => return layout,
            }
        }
    }

    /// Keys of the app zone: between its start and the strip.
    fn in_zone(&self, button: &Button) -> bool {
        let (from, limit) = self.zone;
        button.left >= from
            && button.left < limit
            && !matches!(button.action, Action::Workspace(_) | Action::Island(_))
    }

    /// Whether every key of a squeezed zone keeps a readable width and stays
    /// clear of the island.
    pub fn readable(&self) -> bool {
        let island = self.buttons.iter().find(|button| matches!(button.action, Action::Island(_))).map(|b| b.left);
        !self.squeezed
            || self.buttons.iter().filter(|button| self.in_zone(button)).all(|button| {
                button.right.saturating_sub(button.left) >= min_width(button.glyph)
                    && island.is_none_or(|island| button.right <= island)
            })
    }

    /// Puts the island of `view` at the right end of the app zone. The keys of
    /// the zone get narrower when they would be under it.
    pub fn add_island(&mut self, view: &View) {
        let (from, limit) = self.zone;
        // The strip may start well past the limit: the island uses that room.
        let strip = self.buttons.iter().map(|b| b.left).filter(|&left| left >= limit + GROUP_GAP).min();
        let edge = strip.map_or(limit, |left| left - GROUP_GAP);
        let room = edge.saturating_sub(from);
        let actions = view.actions.len() as u16;
        let keys = actions * (ACTION + KEY_GAP);
        // Too narrow a zone for the text and its keys: nothing to show.
        if room < keys + BODY_MIN {
            return;
        }
        // The island leaves room for the first two keys of the zone.
        let mut zone: Vec<&Button> = self.buttons.iter().filter(|button| self.in_zone(button)).collect();
        zone.sort_by_key(|button| button.left);
        let need: u16 = zone.iter().take(2).map(|button| min_width(button.glyph) + KEY_GAP).sum();
        let width = (BODY + keys).min(room.saturating_sub(need).max(keys + BODY_MIN));
        // Keys of the zone may run past its limit, into the gap before the
        // strip: they start inside it all the same.
        let used = zone.iter().map(|button| button.right).max();
        let end = used.map_or(edge, |used| used.max(edge));
        let left = end - width;
        let free = left.saturating_sub(KEY_GAP);
        if let Some(used) = used.filter(|&used| used > free) {
            self.squeezed = true;
            if free > from {
                let share = f32::from(free - from) / f32::from(used - from);
                let scale = |x: u16| from + (f32::from(x - from) * share).round() as u16;
                let inside: Vec<usize> = (0..self.buttons.len()).filter(|&at| self.in_zone(&self.buttons[at])).collect();
                for at in inside {
                    let button = &mut self.buttons[at];
                    (button.left, button.right) = (scale(button.left), scale(button.right));
                }
            }
        }
        let key = |left, right, press| Button { left, right, glyph: Glyph::Blank, action: Action::Island(press), on: false };
        let body = end - keys;
        self.buttons.push(key(left, body, view.tap));
        for (index, &(_, press)) in view.actions.iter().enumerate() {
            let at = body + KEY_GAP + index as u16 * (ACTION + KEY_GAP);
            self.buttons.push(key(at, at + ACTION, press));
        }
    }
}

impl Canvas {
    /// Draws the island over the keys already on the canvas.
    pub fn island(&mut self, layout: &Layout, view: &View, frame: IslandFrame, pressed: Option<usize>) {
        let keys: Vec<(usize, Button)> = layout
            .buttons
            .iter()
            .enumerate()
            .filter(|(_, button)| matches!(button.action, Action::Island(_)))
            .map(|(index, button)| (index, *button))
            .collect();
        let Some(&(body_index, body)) = keys.first() else {
            return;
        };
        let full = self.color;
        let t = frame.enter.clamp(0.0, 1.0);
        let shift = (1.0 - t) * (1.0 - t) * ENTER_PX;
        self.color = full.scale((t * 100.0).round() as u32);
        let (left, right) = (f32::from(body.left) + shift, f32::from(body.right) + shift);
        let height = f32::from(self.height);
        let cy = height / 2.0;
        // The wave of a pulse: 0 at rest.
        let wave = frame.phase.map_or(0.0, |phase| 1.0 - (2.0 * phase - 1.0).abs());
        let background = self.island_key(left, right, view.tone, wave, pressed == Some(body_index));
        let (content, hue) = match view.tone {
            Tone::Ask => (self.themed(0x0010_1216), self.themed(0x0010_1216)),
            Tone::Danger => (self.color, self.themed(DANGER)),
            Tone::Done => (self.color, self.themed(DONE)),
            Tone::Normal => (self.color, self.color),
        };
        if let Some(progress) = view.progress {
            let filled = (right - left) * progress.clamp(0.0, 1.0);
            if filled >= 2.0 {
                let tint = match view.tone {
                    Tone::Danger => DANGER,
                    Tone::Done => DONE,
                    _ => self.theme.map_or(0x004d_a3ff, |palette| palette.active),
                };
                let fill = background.mix(self.themed(tint), 40);
                let bottom = height - KEY_INSET;
                self.fill(&rounded_rect(left, KEY_INSET, left + filled, bottom, self.radius()), fill);
                // The current of a charging battery runs along the fill.
                if view.motion == Motion::Flow
                    && let Some(phase) = frame.phase
                {
                    let width = (filled / 4.0).max(8.0);
                    let at = left + (filled - width) * phase;
                    let shine = fill.mix(self.themed(tint), 45);
                    self.fill(&rounded_rect(at, KEY_INSET, at + width, bottom, self.radius()), shine);
                }
            }
        }
        let cx = left + PADDING + 12.0;
        let saved = self.color;
        if view.motion == Motion::Spin {
            let turn = frame.phase.unwrap_or(0.0) * 360.0;
            let mut path = PathBuilder::new();
            arc(&mut path, cx, cy, 12.0, turn, turn + 270.0);
            if let Some(path) = path.finish() {
                self.stroke(&path, hue, 3.5);
            }
        } else if let Some(shapes) = lucide::shapes(view.icon) {
            self.color = if view.motion == Motion::Pulse { hue.scale(100 - (wave * 45.0) as u32) } else { hue };
            self.shapes_sized(cx, cy, shapes, background, 1.0);
            self.color = saved;
        }
        let mut end = right - PADDING;
        if view.spark.len() > 1 && end - left > SPARK * 2.0 {
            self.spark(end - SPARK, end, &view.spark);
            end -= SPARK + 12.0;
        }
        let x = left + PADDING + ICON_SPACE;
        let label = self.fit_ascii(&view.label, TEXT_SIZE, (end - x).max(0.0), FONT_WEIGHT);
        let width = self.text_width(&label, TEXT_SIZE);
        self.center_text(x + width / 2.0, cy, &label, TEXT_SIZE, content);
        for (&(index, button), &(icon, _)) in keys.iter().skip(1).zip(&view.actions) {
            let (left, right) = (f32::from(button.left) + shift, f32::from(button.right) + shift);
            let background = self.island_key(left, right, Tone::Normal, 0.0, pressed == Some(index));
            if let Some(shapes) = lucide::shapes(icon) {
                self.shapes_sized((left + right) / 2.0, cy, shapes, background, 1.0);
            }
        }
        self.color = full;
        self.flush();
    }

    /// The surface of an island key; returns what its content sits on.
    fn island_key(&mut self, left: f32, right: f32, tone: Tone, wave: f32, pressed: bool) -> Rgb {
        let bottom = f32::from(self.height) - KEY_INSET;
        let shape = rounded_rect(left, KEY_INSET, right, bottom, self.radius());
        let key = match self.theme {
            Some(palette) if !palette.vivid => self.themed(palette.key),
            _ => self.color.scale(14),
        };
        let mut background = match tone {
            Tone::Ask => self.themed(ASK).scale(100 - (wave * 25.0) as u32),
            Tone::Danger => key.mix(self.themed(DANGER), 15 + (wave * 25.0) as u32),
            _ => key,
        };
        if pressed {
            background = background.mix(self.color, 25);
        }
        self.fill(&shape, background);
        if self.theme.is_none() {
            let half = KEY_OUTLINE / 2.0;
            let radius = (self.radius() - half).max(0.0);
            let border = rounded_rect(left + half, KEY_INSET + half, right - half, bottom - half, radius);
            self.stroke(&border, self.color.scale(30), KEY_OUTLINE);
        }
        background
    }

    fn spark(&mut self, left: f32, right: f32, values: &[u8]) {
        let height = f32::from(self.height);
        let (top, bottom) = (14.0, height - 14.0);
        let step = (right - left) / (values.len() - 1) as f32;
        let mut path = PathBuilder::new();
        for (index, &value) in values.iter().enumerate() {
            let x = left + step * index as f32;
            let y = bottom - (bottom - top) * f32::from(value.min(100)) / 100.0;
            if index == 0 {
                path.move_to(x, y);
            } else {
                path.line_to(x, y);
            }
        }
        if let Some(path) = path.finish() {
            let color = self.themed(DONE);
            self.stroke(&path, color, 2.5);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::island::{Island, Song};

    fn working() -> View {
        let mut island = Island::default();
        let command = crate::activity::Command {
            op: crate::activity::Op::Start,
            id: "claude:a".into(),
            state: Some(crate::activity::State::Working),
            label: Some("my-project".into()),
            progress: None,
            window: Some(1),
        };
        island.command(command, 0);
        island.view(1, None, None).unwrap()
    }

    /// The reported case: the user's strip with workspaces 1 to 5, the
    /// fallback row of clock, weather and battery, and Claude working.
    #[test]
    fn a_crowded_zone_hides_items_instead_of_crushing_them() {
        use crate::layout::Toggle;
        let at = |col, span| Slot { col: Some(col), span: Some(span) };
        let strip = [
            ItemKind::Controls,
            ItemKind::Apps,
            ItemKind::Workspaces,
            ItemKind::Toggle(Toggle::Caffeine),
            ItemKind::Screenshot,
            ItemKind::Hilda,
        ];
        let strip_slots = [at(12, 2), at(14, 2), Slot::default(), at(16, 2), at(18, 2), at(20, 4)];
        let ctx = LayoutCtx { workspaces: 0b1_1111, active_workspace: 2, player_active: true, ..LayoutCtx::default() };
        let expanded = {
            let mut island = Island::default();
            island.expand(crate::island::Kind::Song, 0);
            let song = Song { line: "A - B".into(), playing: true, fraction: 0.1 };
            island.view(1, Some(song), None).unwrap()
        };
        for escape in [false, true] {
            for view in [None, Some(&working()), Some(&expanded)] {
                for count in 1..=12 {
                    let pool = [ItemKind::Clock, ItemKind::Weather, ItemKind::Battery, ItemKind::Playback];
                    let mut app: Vec<ItemKind> = pool.iter().cycle().take(count).cloned().collect();
                    let mut slots = Vec::new();
                    let layout = Layout::fitted(&mut app, &mut slots, &strip, &strip_slots, Some(11), 2008, escape, &ctx, view);
                    assert!(layout.readable(), "{count}");
                    let mut spans: Vec<(u16, u16)> = layout.buttons.iter().map(|b| (b.left, b.right)).collect();
                    spans.sort_unstable();
                    assert!(spans.windows(2).all(|pair| pair[0].1 <= pair[1].0), "{count} {spans:?}");
                    let widgets: Vec<u16> = layout
                        .buttons
                        .iter()
                        .filter(|b| matches!(b.glyph, Glyph::Widget(WidgetKind::Clock | WidgetKind::Weather | WidgetKind::Battery)))
                        .map(|b| b.right - b.left)
                        .collect();
                    assert!(widgets.iter().all(|&width| width >= 100), "{count} {widgets:?}");
                    if count >= 3 && view.is_some_and(|view| view.actions.len() == 1) {
                        assert!(!app.is_empty(), "room for at least one item beside the island");
                        assert!(layout.buttons.iter().any(|b| matches!(b.action, Action::Island(_))));
                    }
                }
            }
        }
    }

    fn row() -> Layout {
        let items = [ItemKind::Playback, ItemKind::Volume, ItemKind::Screenshot];
        let strip = [ItemKind::Brightness];
        Layout::from_placed(&items, &[], &strip, &[], None, 2008, false, &LayoutCtx::default())
    }

    fn view(expanded: bool) -> View {
        let mut island = Island::default();
        if expanded {
            island.expand(crate::island::Kind::Song, 0);
        }
        let song = Song { line: "Artist - A very long title that will not fit in the island".into(), playing: true, fraction: 0.4 };
        island.view(1, Some(song), None).unwrap()
    }

    #[test]
    fn island_takes_room_without_overlapping() {
        for expanded in [false, true] {
            let view = view(expanded);
            let mut layout = row();
            let before = layout.buttons.len();
            layout.add_island(&view);
            assert_eq!(layout.buttons.len(), before + 1 + view.actions.len());
            let mut spans: Vec<(u16, u16)> = layout.buttons.iter().map(|b| (b.left, b.right)).collect();
            spans.sort_unstable();
            assert!(spans.windows(2).all(|pair| pair[0].1 <= pair[1].0), "{spans:?}");
        }
    }

    #[test]
    fn island_draws_in_every_look_and_stays_in_its_place() {
        let view = view(true);
        for theme in [None, Palette::load("macos"), Palette::load("vivid")] {
            let mut canvas = Canvas::new(2008, 60, 0x00dc_e6ff).unwrap();
            canvas.set_palette(theme, 0x00dc_e6ff);
            let mut layout = row();
            layout.add_island(&view);
            canvas.keys(&layout, None);
            let before = canvas.pixels.clone();
            canvas.island(&layout, &view, IslandFrame { enter: 1.0, phase: Some(0.5) }, None);
            let start = layout.buttons.iter().find(|b| matches!(b.action, Action::Island(_))).unwrap().left;
            let changed: Vec<usize> = (0..before.len()).filter(|&i| before[i] != canvas.pixels[i]).map(|i| i % 2008).collect();
            assert!(!changed.is_empty());
            assert!(changed.iter().all(|&x| x >= usize::from(start) && x < usize::from(layout.zone.1 + 2 * GROUP_GAP)));
        }
    }
}
