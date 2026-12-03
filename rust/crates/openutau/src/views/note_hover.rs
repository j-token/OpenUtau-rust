//! `NotesCanvas`'s note hover glow: an outline that fades in around the note under the pointer
//! and fades out around the one it left.

use gpui::Rgba;
use openutau_core::ustx::NoteId;

use crate::views::paint::{Layer, Rect};

const GLOW_SECONDS: f32 = 0.12;
/// `hoverTimer`: 60 frames a second.
pub const FRAME_MS: u64 = 1000 / 60;

#[derive(Default)]
pub struct HoverGlow {
    note: Option<NoteId>,
    fading: Option<NoteId>,
    glow: f32,
    fading_glow: f32,
}

impl HoverGlow {
    /// `SetHoveredNote`. Returns whether the hovered note changed.
    pub fn set(&mut self, note: Option<NoteId>) -> bool {
        if note == self.note {
            return false;
        }
        if self.note.is_some() && self.glow > 0.001 {
            self.fading = self.note;
            self.fading_glow = self.glow;
        } else if self.note.is_some() {
            self.fading = None;
            self.fading_glow = 0.0;
        }
        self.note = note;
        self.glow = 0.0;
        true
    }

    /// `UpdateHoverGlow` after `dt` seconds. Returns whether the drawing changed and whether the
    /// animation still runs.
    pub fn step(&mut self, dt: f32) -> (bool, bool) {
        let delta = dt.clamp(0.0, 0.1) / GLOW_SECONDS;
        let target = if self.note.is_some() { 1.0 } else { 0.0 };
        let glow = move_towards(self.glow, target, delta);
        let fading_glow = move_towards(self.fading_glow, 0.0, delta);
        let changed = glow != self.glow || fading_glow != self.fading_glow;
        self.glow = glow;
        self.fading_glow = fading_glow;
        if self.fading_glow <= 0.001 {
            self.fading = None;
            self.fading_glow = 0.0;
        }
        let settled = self.glow == target && self.fading.is_none();
        (changed, !settled)
    }

    pub fn glow(&self, note: NoteId) -> f32 {
        if Some(note) == self.note {
            self.glow
        } else if Some(note) == self.fading {
            self.fading_glow
        } else {
            0.0
        }
    }
}

fn move_towards(value: f32, target: f32, delta: f32) -> f32 {
    if (target - value).abs() <= delta {
        target
    } else {
        value + (target - value).signum() * delta
    }
}

/// `DrawHoverGlow`: two outlines in the note's colour around a note body with corner radius 2.
pub fn paint(layer: &mut Layer, body: Rect, color: Rgba, glow: f32) {
    if glow <= 0.01 {
        return;
    }
    let alpha = (glow * 100.0).round().clamp(0.0, 255.0);
    let outline = |inflate: f32, thickness: f32, alpha: f32| {
        let rect = Rect::new(body.x - inflate, body.y - inflate, body.w + inflate * 2.0, body.h + inflate * 2.0);
        // Avalonia centres a pen on the edge; the border here lies inside the rectangle.
        let half = thickness / 2.0;
        let rect = Rect::new(rect.x - half, rect.y - half, rect.w + thickness, rect.h + thickness);
        (rect, 2.0 + inflate + half, Rgba { a: alpha / 255.0, ..color })
    };
    let transparent = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
    for (inflate, thickness, alpha) in [(1.0, 2.0, alpha), (2.5, 3.0, (alpha * 2.0 / 5.0).floor())] {
        let (rect, radius, color) = outline(inflate, thickness, alpha);
        layer.bordered(rect, transparent, radius, thickness, color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hovered_note_glows_fully_after_the_glow_time() {
        let mut hover = HoverGlow::default();
        hover.set(Some(1));

        let (_, running) = hover.step(0.06);
        assert!((hover.glow(1) - 0.5).abs() < 1e-4);
        assert!(running);
        let (_, running) = hover.step(0.06);
        assert_eq!(hover.glow(1), 1.0);
        assert!(!running);
    }

    #[test]
    fn the_note_left_fades_out_from_its_glow() {
        let mut hover = HoverGlow::default();
        hover.set(Some(1));
        hover.step(0.06);
        hover.step(0.06);

        hover.set(Some(2));
        hover.step(0.06);

        assert!((hover.glow(1) - 0.5).abs() < 1e-4);
        assert!((hover.glow(2) - 0.5).abs() < 1e-4);
    }
}
