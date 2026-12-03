//! The phoneme edit states of `NoteEditStates`: `PhonemeMoveState`, the preutter, overlap,
//! attack and release states, and `PhonemeResetState`. Points are relative to the phoneme band.

use openutau_core::ustx::{NoteId, UPhoneme, UProject, UVoicePart};
use openutau_doc::commands::{ChangePhonemeAliasCommand, PhonemeDelta, PhonemeDeltaCommand, PhonemeOffsetCommand};
use openutau_doc::UCommand;

use crate::i18n::Strings;
use crate::views::note_edit::point_to_tick;
use crate::views::phonemes::{PhonemeHandle, PhonemeHit};
use crate::views::piano_roll::NotesViewModel;

pub enum PhonemeEditKind {
    /// `PhonemeMoveState`: the offset, the pointer's x and the phoneme's position when it began.
    Move { start_offset: i32, start_x: f64, position: i32, position_ms: f64 },
    Delta(PhonemeDelta),
}

pub struct PhonemeEdit {
    pub kind: PhonemeEditKind,
    /// `note.Extends ?? note` of the phoneme's note.
    pub leading_note: NoteId,
    /// The phoneme's position in the part's phonemes.
    pub phoneme: usize,
    /// `UPhoneme.index`, within its note.
    pub index: i32,
}

impl PhonemeEdit {
    /// `PhonemeCanvasPointerPressed` on a handle; the overlap handle edits the next phoneme,
    /// and only an adjacent one.
    pub fn begin(part: &UVoicePart, hit: PhonemeHit, x: f64) -> Option<Self> {
        let phoneme_pos = match hit.handle {
            PhonemeHandle::Body => return None,
            PhonemeHandle::Overlap => {
                let next = part.phonemes.get(hit.index)?.next?;
                part.phonemes.get(next)?.adjacent.then_some(next)?
            }
            _ => hit.index,
        };
        let phoneme = part.phonemes.get(phoneme_pos)?;
        let leading_note = leading_note(part, phoneme)?;
        let kind = match hit.handle {
            PhonemeHandle::Position => {
                let start_offset = part
                    .notes
                    .iter()
                    .find(|note| note.id == leading_note)
                    .and_then(|note| note.phoneme_overrides.iter().find(|o| o.index == phoneme.index))
                    .and_then(|o| o.offset)
                    .unwrap_or(0);
                PhonemeEditKind::Move { start_offset, start_x: x, position: phoneme.position, position_ms: phoneme.position_ms }
            }
            PhonemeHandle::Preutter => PhonemeEditKind::Delta(PhonemeDelta::Preutter),
            PhonemeHandle::Overlap => PhonemeEditKind::Delta(PhonemeDelta::Overlap),
            PhonemeHandle::AttackTime => PhonemeEditKind::Delta(PhonemeDelta::AttackTime),
            PhonemeHandle::ReleaseTime => PhonemeEditKind::Delta(PhonemeDelta::ReleaseTime),
            PhonemeHandle::Body => return None,
        };
        Some(PhonemeEdit { kind, leading_note, phoneme: phoneme_pos, index: phoneme.index })
    }

    /// `Update`: the command that puts the handle at the pointer.
    pub fn update(&self, vm: &NotesViewModel, project: &UProject, part: &UVoicePart, x: f64) -> Option<Box<dyn UCommand>> {
        let phoneme = part.phonemes.get(self.phoneme)?;
        let time_axis = &project.time_axis;
        let tick = point_to_tick(vm, x);
        let pointer_ms = time_axis.tick_pos_to_ms_pos((tick + part.position) as f64);
        let delta = match self.kind {
            PhonemeEditKind::Move { start_offset, start_x, .. } => {
                let offset = start_offset + tick - point_to_tick(vm, start_x);
                return Some(Box::new(PhonemeOffsetCommand::new(project, part.id, self.leading_note, self.index, offset)));
            }
            // The preutter and the overlap measure from part ticks, as C# does.
            PhonemeEditKind::Delta(PhonemeDelta::Preutter) => {
                time_axis.ms_between_tick_pos(tick as f64, phoneme.position as f64) - phoneme.auto_preutter
            }
            PhonemeEditKind::Delta(PhonemeDelta::Overlap) => {
                let overlap = -phoneme.preutter + phoneme.auto_overlap;
                time_axis.tick_pos_to_ms_pos((tick - phoneme.position) as f64) - overlap
            }
            PhonemeEditKind::Delta(PhonemeDelta::AttackTime) => {
                let p1x = phoneme.position_ms + (-phoneme.preutter + 5.0).max(-phoneme.preutter + phoneme.fade_in());
                pointer_ms - p1x
            }
            PhonemeEditKind::Delta(PhonemeDelta::ReleaseTime) => {
                let next = phoneme.next.and_then(|index| part.phonemes.get(index));
                let data = &phoneme.envelope.data;
                let p3x = phoneme.position_ms + (data[2].0 as f64).max(data[4].0 as f64 - phoneme.fade_out(next));
                p3x - pointer_ms
            }
        };
        let PhonemeEditKind::Delta(kind) = self.kind else {
            return None;
        };
        Some(Box::new(PhonemeDeltaCommand::new(project, part.id, self.leading_note, self.phoneme, kind, delta as f32)))
    }

    /// The `ValueTip` text after the last update.
    pub fn value_tip(&self, strings: &Strings, project: &UProject, part: &UVoicePart) -> Option<String> {
        let phoneme = part.phonemes.get(self.phoneme)?;
        let text = match self.kind {
            PhonemeEditKind::Move { position, position_ms, .. } => {
                let offset = part
                    .notes
                    .iter()
                    .find(|note| note.id == self.leading_note)
                    .and_then(|note| note.phoneme_overrides.iter().find(|o| o.index == self.index))
                    .and_then(|o| o.offset)
                    .unwrap_or(0);
                let offset_ms = project.time_axis.tick_pos_to_ms_pos((position + offset + part.position) as f64) - position_ms;
                format!("{offset_ms:.1}ms")
            }
            PhonemeEditKind::Delta(PhonemeDelta::Preutter) => format!(
                "{}: {:.1}ms ({}ms)",
                strings.get("pianoroll.tooltip.preutter"),
                phoneme.preutter,
                signed(phoneme.preutter_delta.unwrap_or(0.0))
            ),
            PhonemeEditKind::Delta(PhonemeDelta::Overlap) => format!(
                "{}: {:.1}ms ({}ms)",
                strings.get("pianoroll.tooltip.overlap"),
                phoneme.overlap,
                signed(phoneme.overlap_delta.unwrap_or(0.0))
            ),
            PhonemeEditKind::Delta(PhonemeDelta::AttackTime) => {
                format!("{}: {}ms", strings.get("pianoroll.tooltip.attack"), signed(phoneme.attack_time_delta.unwrap_or(0.0)))
            }
            PhonemeEditKind::Delta(PhonemeDelta::ReleaseTime) => {
                format!("{}: {}ms", strings.get("pianoroll.tooltip.release"), signed(phoneme.release_time_delta.unwrap_or(0.0)))
            }
        };
        Some(text)
    }
}

/// `PhonemeResetState.Update`: a handle goes back to its automatic value, and a text box whose
/// alias was changed goes back to the phonemizer's.
pub fn reset_command(project: &UProject, part: &UVoicePart, hit: Option<PhonemeHit>, alias: Option<usize>) -> Option<Box<dyn UCommand>> {
    if let Some(hit) = hit {
        let phoneme = part.phonemes.get(hit.index)?;
        let (target, kind) = match hit.handle {
            PhonemeHandle::Body => return None,
            PhonemeHandle::Position => {
                let command = PhonemeOffsetCommand::new(project, part.id, leading_note(part, phoneme)?, phoneme.index, 0);
                return Some(Box::new(command));
            }
            PhonemeHandle::Preutter => (hit.index, PhonemeDelta::Preutter),
            PhonemeHandle::Overlap => (phoneme.next?, PhonemeDelta::Overlap),
            PhonemeHandle::AttackTime => (hit.index, PhonemeDelta::AttackTime),
            PhonemeHandle::ReleaseTime => (hit.index, PhonemeDelta::ReleaseTime),
        };
        let leading = leading_note(part, part.phonemes.get(target)?)?;
        return Some(Box::new(PhonemeDeltaCommand::new(project, part.id, leading, target, kind, 0.0)));
    }
    let phoneme = part.phonemes.get(alias?)?;
    if phoneme.raw_phoneme == phoneme.phoneme {
        return None;
    }
    Some(Box::new(ChangePhonemeAliasCommand::new(project, part.id, leading_note(part, phoneme)?, phoneme.index, None)))
}

/// `phoneme.Parent.Extends ?? phoneme.Parent`.
pub fn leading_note(part: &UVoicePart, phoneme: &UPhoneme) -> Option<NoteId> {
    let note = part.notes.get(phoneme.parent?)?;
    let leading = note.extends.and_then(|index| part.notes.get(index)).unwrap_or(note);
    Some(leading.id)
}

/// The `+0.0;-0.0;0` format.
fn signed(value: f64) -> String {
    if value == 0.0 {
        "0".into()
    } else if value > 0.0 {
        format!("+{value:.1}")
    } else {
        format!("-{:.1}", -value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_delta_shows_its_sign_and_zero_shows_none() {
        assert_eq!(signed(2.345), "+2.3");
        assert_eq!(signed(-0.04), "-0.0");
        assert_eq!(signed(0.0), "0");
    }
}
