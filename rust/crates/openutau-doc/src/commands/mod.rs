//! Ports of `OpenUtau.Core/Commands`. Commands address parts by `PartId` and notes by `NoteId`;
//! tracks, which have no identity, by their index.

mod exp;
mod masked_curve;
mod note;
mod part;
mod project;
mod track;

pub use exp::*;
pub(crate) use exp::part_exp_table;
pub use masked_curve::*;
pub use note::*;
pub use part::*;
pub use project::*;
pub use track::*;

use openutau_core::ustx::{NoteId, PartId, UNote, UProject, UVoicePart, ValidateOptions};

pub(crate) fn voice_part(project: &UProject, part_id: PartId) -> Option<&UVoicePart> {
    project.part(part_id).and_then(|p| p.as_voice())
}

pub(crate) fn voice_part_mut(project: &mut UProject, part_id: PartId) -> Option<&mut UVoicePart> {
    project.part_mut(part_id).and_then(|p| p.as_voice_mut())
}

pub(crate) fn note_ref(project: &UProject, part_id: PartId, note_id: NoteId) -> Option<&UNote> {
    voice_part(project, part_id).and_then(|p| p.notes.iter().find(|n| n.id == note_id))
}

pub(crate) fn note_mut(project: &mut UProject, part_id: PartId, note_id: NoteId) -> Option<&mut UNote> {
    voice_part_mut(project, part_id).and_then(|p| p.notes.iter_mut().find(|n| n.id == note_id))
}

pub(crate) fn part_options(part_id: PartId) -> ValidateOptions {
    ValidateOptions { skip_timing: true, part: Some(part_id), ..Default::default() }
}
