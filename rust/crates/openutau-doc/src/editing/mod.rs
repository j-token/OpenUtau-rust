//! Ports of `OpenUtau.Core/Editing` and `Util/SplitLyrics.cs`.

mod lyric_edits;
mod note_edits;
mod reset_edits;
pub mod split_lyrics;

pub use lyric_edits::*;
pub use note_edits::*;
pub use reset_edits::*;

use openutau_core::ustx::{NoteId, PartId, UNote, UVoicePart};

use crate::commands::voice_part;
use crate::DocManager;

/// A batch edit of the piano roll's menus. `selected_notes` empty means all notes of the part.
pub trait BatchEdit {
    /// A string resource key, or a plain name for external edits.
    fn name(&self) -> &str;
    fn is_async(&self) -> bool {
        false
    }
    fn run(&self, doc: &mut DocManager, part_id: PartId, selected_notes: &[NoteId]);
}

fn part_of(doc: &DocManager, part_id: PartId) -> Option<&UVoicePart> {
    voice_part(doc.project(), part_id)
}

fn note_of(doc: &DocManager, part_id: PartId, note_id: NoteId) -> Option<&UNote> {
    part_of(doc, part_id).and_then(|p| p.notes.iter().find(|n| n.id == note_id))
}

/// The selected notes, or every note of the part when none is selected.
fn target_notes(doc: &DocManager, part_id: PartId, selected: &[NoteId]) -> Vec<NoteId> {
    if !selected.is_empty() {
        return selected.to_vec();
    }
    part_of(doc, part_id).map(|p| p.notes.iter().map(|n| n.id).collect()).unwrap_or_default()
}

/// Random numbers for the randomize edits; .NET's `Random` sequence is not reproduced.
struct Random(u64);

impl Random {
    fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0x9E37_79B9_7F4A_7C15, |d| d.as_nanos() as u64);
        Random(seed | 1)
    }

    fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    /// A value in `[min, max_exclusive)`, like `Random.Next(min, max)`.
    fn next_range(&mut self, min: i32, max_exclusive: i32) -> i32 {
        if max_exclusive <= min {
            return min;
        }
        let span = (max_exclusive - min) as u64;
        min + (self.next_u64() % span) as i32
    }
}
