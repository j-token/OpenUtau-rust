//! The render status the tracks view shows on voice parts: `PartControl.phraseBlocks` and the
//! `PartsCanvas` handlers that update them.

use std::collections::HashMap;

use openutau_core::ustx::{PartId, UProject};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhraseBlock {
    /// Absolute ticks.
    pub position: i32,
    pub end: i32,
    pub hash: u64,
    pub rendered: bool,
}

#[derive(Default)]
pub struct PhraseBlocks {
    parts: HashMap<PartId, Vec<PhraseBlock>>,
}

impl PhraseBlocks {
    pub fn get(&self, part: PartId) -> &[PhraseBlock] {
        self.parts.get(&part).map_or(&[], Vec::as_slice)
    }

    /// `RebuildPhraseBlocks`: the part's current phrases, keeping the status of those whose hash
    /// was rendered. Returns whether the drawing changed.
    pub fn rebuild(&mut self, project: &UProject, part_id: PartId) -> bool {
        let Some(part) = project.part(part_id).and_then(|p| p.as_voice()) else {
            return false;
        };
        let Some(track) = project.tracks.get(part.track_no) else {
            return false;
        };
        let old = self.parts.remove(&part_id).unwrap_or_default();
        let blocks: Vec<PhraseBlock> = openutau_render::phrases_from_part(project, track, part)
            .iter()
            .map(|phrase| PhraseBlock {
                position: phrase.position,
                end: phrase.end,
                hash: phrase.hash,
                rendered: old.iter().any(|b| b.rendered && b.hash == phrase.hash),
            })
            .collect();
        let changed = blocks.len() != old.len() || blocks.iter().zip(&old).any(|(new, old)| new.rendered != old.rendered);
        self.parts.insert(part_id, blocks);
        changed
    }

    /// `UpdateRenderStatus(startTick, endTick, rendered)`: every phrase overlapping the range.
    pub fn update_range(&mut self, part_id: PartId, start_tick: i32, end_tick: i32, rendered: bool) -> bool {
        if start_tick > end_tick {
            log::error!("StartTick cannot be greater than EndTick in UpdateRenderStatus, update ignored.");
            return false;
        }
        let mut changed = false;
        for block in self.parts.get_mut(&part_id).into_iter().flatten() {
            if block.end <= start_tick || end_tick <= block.position || block.rendered == rendered {
                continue;
            }
            block.rendered = rendered;
            changed = true;
        }
        changed
    }

    /// `SetAllBlocks`.
    pub fn set_part(&mut self, project: &UProject, part_id: PartId, rendered: bool) -> bool {
        let Some(part) = project.part(part_id) else {
            return false;
        };
        self.update_range(part_id, part.position(), part.position() + part.duration(), rendered)
    }

    /// `SetAllRenderPhrases(UTrack, state)`. The original stops at the track's first part.
    pub fn set_track(&mut self, project: &UProject, track_no: usize, rendered: bool) -> bool {
        match project.parts.iter().find(|p| p.track_no() == track_no) {
            Some(part) => self.set_part(project, part.id(), rendered),
            None => false,
        }
    }

    /// `SetAllRenderPhrases(state)`.
    pub fn set_all(&mut self, project: &UProject, rendered: bool) -> bool {
        let ids: Vec<PartId> = project.parts.iter().map(|p| p.id()).collect();
        ids.into_iter().fold(false, |changed, id| self.set_part(project, id, rendered) | changed)
    }

    /// A part control goes away with its part, and a new one starts without blocks.
    pub fn retain_parts(&mut self, project: &UProject) {
        self.parts.retain(|id, _| project.part(*id).is_some());
    }

    pub fn clear(&mut self) {
        self.parts.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(spans: &[(i32, i32, bool)]) -> PhraseBlocks {
        let mut blocks = PhraseBlocks::default();
        let list = spans.iter().map(|&(position, end, rendered)| PhraseBlock { position, end, hash: position as u64, rendered }).collect();
        blocks.parts.insert(1, list);
        blocks
    }

    #[test]
    fn a_range_update_marks_only_overlapping_phrases() {
        let mut blocks = blocks(&[(0, 480, false), (480, 960, false), (960, 1440, false)]);

        let changed = blocks.update_range(1, 480, 960, true);

        assert!(changed);
        let rendered: Vec<bool> = blocks.get(1).iter().map(|b| b.rendered).collect();
        assert_eq!(rendered, vec![false, true, false]);
    }

    #[test]
    fn a_range_update_to_the_same_state_reports_no_change() {
        let mut blocks = blocks(&[(0, 480, true)]);

        assert!(!blocks.update_range(1, 0, 480, true));
    }

    #[test]
    fn an_inverted_range_is_ignored() {
        let mut blocks = blocks(&[(0, 480, false)]);

        assert!(!blocks.update_range(1, 480, 0, true));
        assert!(!blocks.get(1)[0].rendered);
    }
}
