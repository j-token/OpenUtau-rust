//! `NotesCanvas`'s playback note highlight and bounce: the note under the play position fades
//! towards the selected note colour and hops once when it starts.

use gpui::Rgba;
use openutau_core::ustx::{NoteId, PartId, UProject, UVoicePart};

const FADE_IN_PER_SECOND: f32 = 8.0;
const FADE_OUT_PER_SECOND: f32 = 6.2;
const BOUNCE_SECONDS: f32 = 0.25;
const BOUNCE_HEIGHT: f64 = 12.0;
/// `highlightTimer`: 30 frames a second.
pub const FRAME_MS: u64 = 1000 / 30;

/// A note in the open part or in another part on its track.
pub type NoteRef = (PartId, NoteId);

#[derive(Default)]
pub struct PlaybackHighlight {
    active: Option<NoteRef>,
    fading: Option<NoteRef>,
    active_highlight: f32,
    fading_highlight: f32,
    bounce_elapsed: f32,
}

impl PlaybackHighlight {
    pub fn active(&self) -> Option<NoteRef> {
        self.active
    }

    /// `UpdatePlaybackHighlight` after `dt` seconds, towards `target`. Returns whether the
    /// drawing changed and whether the animation still runs.
    pub fn step(&mut self, target: Option<NoteRef>, dt: f32, show_highlight: bool, show_bounce: bool) -> (bool, bool) {
        let dt = dt.clamp(0.0, 0.1);
        let mut changed = false;
        if target != self.active {
            if self.active.is_some() && self.active_highlight > 0.001 {
                self.fading = self.active;
                self.fading_highlight = self.active_highlight;
            }
            self.active = target;
            self.active_highlight = 0.0;
            self.bounce_elapsed = 0.0;
            changed = true;
        }
        let active_target = if show_highlight && self.active.is_some() { 1.0 } else { 0.0 };
        let active = move_towards(self.active_highlight, active_target, FADE_IN_PER_SECOND * dt);
        changed |= active != self.active_highlight;
        self.active_highlight = active;
        let fading = move_towards(self.fading_highlight, 0.0, FADE_OUT_PER_SECOND * dt);
        changed |= fading != self.fading_highlight;
        self.fading_highlight = fading;
        if self.fading_highlight <= 0.001 {
            self.fading = None;
            self.fading_highlight = 0.0;
        }
        let bouncing = show_bounce && self.active.is_some() && self.bounce_elapsed < BOUNCE_SECONDS;
        if bouncing {
            self.bounce_elapsed += dt;
            changed = true;
        }
        let running = self.active_highlight > 0.001 || self.fading_highlight > 0.001 || bouncing;
        (changed, running)
    }

    /// How far a note is blended towards the highlight colour.
    pub fn highlight(&self, note: NoteRef, show_highlight: bool) -> f32 {
        if !show_highlight {
            0.0
        } else if Some(note) == self.active {
            self.active_highlight
        } else if Some(note) == self.fading {
            self.fading_highlight
        } else {
            0.0
        }
    }

    /// `GetPlaybackBounceOffset`: how far up a note is drawn.
    pub fn bounce(&self, note: NoteRef, show_bounce: bool, playing: bool, track_height: f64) -> f64 {
        if !show_bounce || !playing || Some(note) != self.active {
            return 0.0;
        }
        let progress = (self.bounce_elapsed / BOUNCE_SECONDS).clamp(0.0, 1.0) as f64;
        (progress * std::f64::consts::PI).sin() * BOUNCE_HEIGHT.min(track_height * 0.4)
    }
}

fn move_towards(value: f32, target: f32, delta: f32) -> f32 {
    if (target - value).abs() <= delta {
        target
    } else {
        value + (target - value).signum() * delta
    }
}

/// `BlendBrush`, with the amount in 255 steps.
pub fn blend(from: Rgba, to: Rgba, amount: f32) -> Rgba {
    if amount <= 0.001 {
        return from;
    }
    let t = (amount * 255.0).round().clamp(0.0, 255.0) / 255.0;
    let lerp = |a: f32, b: f32| a + (b - a) * t;
    Rgba { r: lerp(from.r, to.r), g: lerp(from.g, to.g), b: lerp(from.b, to.b), a: lerp(from.a, to.a) }
}

/// `FindVoiceNoteAtTick`: the note covering a tick of the open part, in it or in another part on
/// its track, preferring the open part's and then the one starting last.
pub fn find_note_at_tick(project: &UProject, part: &UVoicePart, tick: i32) -> Option<NoteRef> {
    let others = project.parts.iter().filter_map(|p| p.as_voice()).filter(|p| p.track_no == part.track_no && p.id != part.id);
    let candidates = |p: &UVoicePart| {
        let offset = p.position - part.position;
        p.notes
            .iter()
            .filter(move |note| note.left_bound() + offset <= tick && tick < note.right_bound() + offset)
            .map(move |note| (note.left_bound() + offset, (p.id, note.id)))
            .collect::<Vec<_>>()
    };
    let latest = |notes: Vec<(i32, NoteRef)>| notes.into_iter().max_by_key(|(left, _)| *left).map(|(_, note)| note);
    latest(candidates(part)).or_else(|| latest(others.flat_map(candidates).collect()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UPart;

    #[test]
    fn the_note_at_the_play_position_is_looked_up_in_the_open_part_then_the_others_on_its_track() {
        let mut project = UProject::default();
        let mut open = UVoicePart { id: 1, duration: 1920, ..Default::default() };
        let first = project.create_note_at(60, 0, 480);
        let second = project.create_note_at(62, 480, 480);
        let (first_id, second_id) = (first.id, second.id);
        open.insert_note(first);
        open.insert_note(second);
        let mut other = UVoicePart { id: 2, position: 1920, duration: 1920, ..Default::default() };
        let later = project.create_note_at(64, 0, 480);
        let later_id = later.id;
        other.insert_note(later);
        project.parts.push(UPart::Voice(other));

        assert_eq!(find_note_at_tick(&project, &open, 100), Some((1, first_id)));
        assert_eq!(find_note_at_tick(&project, &open, 500), Some((1, second_id)));
        assert_eq!(find_note_at_tick(&project, &open, 2000), Some((2, later_id)));
        assert_eq!(find_note_at_tick(&project, &open, 1000), None);
    }

    #[test]
    fn a_new_note_fades_in_while_the_previous_one_fades_out() {
        let mut highlight = PlaybackHighlight::default();
        highlight.step(Some((1, 10)), 0.1, true, false);

        let (changed, running) = highlight.step(Some((1, 11)), 0.05, true, false);

        assert!(changed && running);
        assert!((highlight.highlight((1, 11), true) - 0.4).abs() < 1e-6);
        assert!((highlight.highlight((1, 10), true) - 0.49).abs() < 1e-6);
    }

    #[test]
    fn the_bounce_peaks_halfway_and_stops_after_a_quarter_second() {
        let mut highlight = PlaybackHighlight::default();
        highlight.step(Some((1, 10)), 0.0, false, true);
        highlight.step(Some((1, 10)), 0.1, false, true);
        highlight.step(Some((1, 10)), 0.025, false, true);

        assert!((highlight.bounce((1, 10), true, true, 100.0) - 12.0).abs() < 1e-6);
        highlight.step(Some((1, 10)), 0.1, false, true);
        highlight.step(Some((1, 10)), 0.1, false, true);
        assert_eq!(highlight.step(Some((1, 10)), 0.1, false, true), (false, false));
    }
}
