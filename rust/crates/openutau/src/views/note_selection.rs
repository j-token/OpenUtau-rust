//! `NoteSelectionViewModel`'s keyboard moves over the open part's notes, which stay in position
//! order: the selection's head is its last note, or its first while `reversed`.

use openutau_core::ustx::{NoteId, UVoicePart};

/// The selection in part order, with the direction its head moves from.
pub struct NoteSelection<'a> {
    part: &'a UVoicePart,
    /// Indices into `part.notes`, ascending.
    indices: Vec<usize>,
    pub reversed: bool,
}

impl<'a> NoteSelection<'a> {
    pub fn new(part: &'a UVoicePart, selection: &[NoteId], reversed: bool) -> Self {
        let indices = part.notes.iter().enumerate().filter(|(_, n)| selection.contains(&n.id)).map(|(i, _)| i).collect();
        NoteSelection { part, indices, reversed }
    }

    pub fn ids(&self) -> Vec<NoteId> {
        self.indices.iter().map(|&i| self.part.notes[i].id).collect()
    }

    pub fn head(&self) -> Option<NoteId> {
        let index = if self.reversed { self.indices.first() } else { self.indices.last() };
        index.map(|&i| self.part.notes[i].id)
    }

    fn select(&mut self, index: usize) {
        self.indices = vec![index];
        self.reversed = false;
    }

    /// `PianoRoll` on Escape: one note or every note is deselected, more collapse to the head.
    pub fn escape(&mut self) {
        if self.indices.len() == 1 || self.indices.len() == self.part.notes.len() {
            self.indices.clear();
            self.reversed = false;
        } else if let Some(&head) = if self.reversed { self.indices.first() } else { self.indices.last() } {
            self.select(head);
        }
    }

    /// `MoveCursor`: a selection moves by `delta` notes, collapsing first when it holds several;
    /// without one, the note nearest the view centre without passing it is selected.
    pub fn move_cursor(&mut self, delta: i32, tick_offset: f64, viewport_ticks: f64) {
        let count = self.part.notes.len();
        if self.indices.is_empty() {
            if count == 0 {
                return;
            }
            let center = tick_offset + viewport_ticks * 0.5;
            let mut target = 0;
            while target + 1 < count {
                let note = &self.part.notes[target];
                let next = &self.part.notes[target + 1];
                if (note.position as f64) < tick_offset || (next.position as f64) < center {
                    target += 1;
                } else {
                    break;
                }
            }
            self.select(target);
            return;
        }
        if self.indices.len() > 1 {
            let edge = if delta > 0 { *self.indices.last().unwrap() } else { self.indices[0] };
            self.select(edge);
            return;
        }
        let head = if self.reversed { self.indices[0] } else { *self.indices.last().unwrap() };
        let target = head as i64 + delta as i64;
        if (0..count as i64).contains(&target) {
            self.select(target as usize);
        }
    }

    /// `ExtendSelection(delta)`: the head grows the selection away from it, or shrinks it when
    /// moving back towards the other end.
    pub fn extend(&mut self, delta: i32) {
        if self.indices.is_empty() || delta == 0 {
            return;
        }
        let forward = delta > 0;
        let mut head = if self.reversed { self.indices[0] } else { *self.indices.last().unwrap() };
        for _ in 0..delta.unsigned_abs() {
            let Some(cursor) = (if forward { head.checked_add(1).filter(|&i| i < self.part.notes.len()) } else { head.checked_sub(1) }) else {
                break;
            };
            if self.indices.len() == 1 {
                self.reversed = !forward;
            }
            let shrink = if self.reversed { forward } else { !forward };
            if shrink {
                self.indices.retain(|&i| i != head);
            } else if let Err(at) = self.indices.binary_search(&cursor) {
                self.indices.insert(at, cursor);
            }
            head = cursor;
        }
    }

    /// `ExtendSelection(note)`: the selection grows to a note, which becomes its head.
    pub fn extend_to(&mut self, note: NoteId) {
        let Some(target) = self.part.notes.iter().position(|n| n.id == note) else {
            return;
        };
        let (Some(&first), Some(&last)) = (self.indices.first(), self.indices.last()) else {
            self.select(target);
            return;
        };
        self.reversed = self.part.notes[target].position <= self.part.notes[first].position;
        let range = if self.reversed { target..first } else { last + 1..target + 1 };
        for index in range {
            if let Err(at) = self.indices.binary_search(&index) {
                self.indices.insert(at, index);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UProject;

    fn part_with(count: i32) -> UVoicePart {
        let project = UProject::default();
        let mut part = UVoicePart { duration: 3840, ..Default::default() };
        for i in 0..count {
            part.insert_note(project.create_note_at(60, i * 480, 480));
        }
        part
    }

    fn ids(part: &UVoicePart, indices: &[usize]) -> Vec<NoteId> {
        indices.iter().map(|&i| part.notes[i].id).collect()
    }

    #[test]
    fn escape_collapses_a_partial_selection_to_its_head_and_clears_a_full_one() {
        let part = part_with(4);
        let mut partial = NoteSelection::new(&part, &ids(&part, &[1, 2]), false);
        let mut full = NoteSelection::new(&part, &ids(&part, &[0, 1, 2, 3]), false);

        partial.escape();
        full.escape();

        assert_eq!(partial.ids(), ids(&part, &[2]));
        assert!(full.ids().is_empty());
    }

    #[test]
    fn the_cursor_without_a_selection_picks_the_last_note_starting_before_the_view_centre() {
        let part = part_with(4);
        let mut selection = NoteSelection::new(&part, &[], false);

        selection.move_cursor(1, 0.0, 1500.0);

        assert_eq!(selection.ids(), ids(&part, &[1]));
    }

    #[test]
    fn extending_left_from_one_note_grows_backwards_and_extending_right_then_shrinks_it() {
        let part = part_with(4);
        let mut selection = NoteSelection::new(&part, &ids(&part, &[2]), false);

        selection.extend(-2);
        assert_eq!((selection.ids(), selection.head()), (ids(&part, &[0, 1, 2]), Some(part.notes[0].id)));
        selection.extend(1);

        assert_eq!(selection.ids(), ids(&part, &[1, 2]));
    }

    #[test]
    fn extending_to_an_earlier_note_selects_the_notes_between() {
        let part = part_with(4);
        let mut selection = NoteSelection::new(&part, &ids(&part, &[3]), false);

        selection.extend_to(part.notes[1].id);

        assert_eq!((selection.ids(), selection.head()), (ids(&part, &[1, 2, 3]), Some(part.notes[1].id)));
    }
}
