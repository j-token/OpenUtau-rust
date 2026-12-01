//! `DiffSingerRetake.cs`: which pitch frames a partial re-render may change.

use std::collections::HashSet;

pub fn map_selected_positions_to_note_indexes(
    phrase_position: i32,
    note_relative_positions: &[i32],
    selected_absolute_positions: Option<&HashSet<i32>>,
) -> HashSet<usize> {
    let Some(selected) = selected_absolute_positions else {
        return HashSet::new();
    };
    (0..note_relative_positions.len()).filter(|&i| selected.contains(&(phrase_position + note_relative_positions[i]))).collect()
}

/// `padded_to_real_note_index` has one entry per padded note duration: the real note the segment
/// follows, or -1 for a segment that is never retaken. Frames past `total_frames` are dropped.
pub fn build_retake_frame_mask(
    padded_note_durations: &[i32],
    padded_to_real_note_index: &[i32],
    retake_note_indexes: Option<&HashSet<usize>>,
    total_frames: usize,
) -> Vec<bool> {
    let mut mask = vec![false; total_frames];
    let Some(retake) = retake_note_indexes.filter(|indexes| !indexes.is_empty()) else {
        return mask;
    };
    let mut frame_offset = 0usize;
    for (&duration, &real_index) in padded_note_durations.iter().zip(padded_to_real_note_index) {
        let should_retake = real_index >= 0 && retake.contains(&(real_index as usize));
        let duration = duration.max(0) as usize;
        let end = (frame_offset + duration).min(total_frames);
        if frame_offset < end {
            mask[frame_offset..end].fill(should_retake);
        }
        frame_offset += duration;
    }
    mask
}

/// Half-open frame ranges to retake; without a mask, all `frame_count` frames.
pub fn get_retake_frame_ranges(retake_mask: Option<&[bool]>, frame_count: usize) -> Vec<(usize, usize)> {
    let Some(mask) = retake_mask else {
        return if frame_count > 0 { vec![(0, frame_count)] } else { vec![] };
    };
    let limit = mask.len().min(frame_count);
    let mut ranges = Vec::new();
    let mut start = None;
    for (i, &retake) in mask[..limit].iter().enumerate() {
        match (retake, start) {
            (true, None) => start = Some(i),
            (false, Some(s)) => {
                ranges.push((s, i));
                start = None;
            }
            _ => {}
        }
    }
    if let Some(s) = start {
        ranges.push((s, limit));
    }
    ranges
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(items: &[usize]) -> HashSet<usize> {
        items.iter().copied().collect()
    }

    #[test]
    fn selected_positions_pick_the_matching_notes() {
        let selected: HashSet<i32> = [580, 1540].into_iter().collect();

        let result = map_selected_positions_to_note_indexes(100, &[0, 480, 960, 1440], Some(&selected));

        assert_eq!(result, set(&[1, 3]));
    }

    #[test]
    fn no_selection_maps_to_no_notes() {
        assert!(map_selected_positions_to_note_indexes(0, &[0, 480], Some(&HashSet::new())).is_empty());
        assert!(map_selected_positions_to_note_indexes(0, &[0, 480], None).is_empty());
    }

    #[test]
    fn all_notes_selected_retakes_every_frame() {
        let mask = build_retake_frame_mask(&[2, 5, 5, 2], &[0, 0, 1, 1], Some(&set(&[0, 1])), 14);

        assert_eq!(mask, vec![true; 14]);
    }

    #[test]
    fn no_notes_selected_retakes_no_frame() {
        let mask = build_retake_frame_mask(&[2, 5, 5, 2], &[0, 0, 1, 1], Some(&set(&[])), 14);

        assert_eq!(mask, vec![false; 14]);
    }

    #[test]
    fn a_middle_note_retakes_only_its_frames() {
        let mask = build_retake_frame_mask(&[2, 3, 4, 3, 2], &[0, 0, 1, 2, 2], Some(&set(&[1])), 14);

        assert_eq!(mask, [vec![false; 5], vec![true; 4], vec![false; 5]].concat());
    }

    #[test]
    fn the_first_note_includes_the_head_padding() {
        let mask = build_retake_frame_mask(&[2, 3, 4, 3, 2], &[0, 0, 1, 2, 2], Some(&set(&[0])), 14);

        assert_eq!(mask, [vec![true; 5], vec![false; 9]].concat());
    }

    #[test]
    fn the_last_note_includes_the_tail_padding() {
        let mask = build_retake_frame_mask(&[2, 3, 4, 3, 2], &[0, 0, 1, 2, 2], Some(&set(&[2])), 14);

        assert_eq!(mask, [vec![false; 9], vec![true; 5]].concat());
    }

    #[test]
    fn frames_past_the_total_are_dropped() {
        let mask = build_retake_frame_mask(&[2, 4, 4], &[0, 0, 0], Some(&set(&[0])), 8);

        assert_eq!(mask, vec![true; 8]);
    }

    #[test]
    fn empty_durations_retake_nothing() {
        assert_eq!(build_retake_frame_mask(&[], &[], Some(&set(&[0])), 4), vec![false; 4]);
    }

    #[test]
    fn a_gap_rest_follows_the_previous_note() {
        let durations = [2, 3, 2, 4, 2];
        let padded_to_real = [0, 0, 0, 1, 1];

        let first = build_retake_frame_mask(&durations, &padded_to_real, Some(&set(&[0])), 13);
        let second = build_retake_frame_mask(&durations, &padded_to_real, Some(&set(&[1])), 13);

        assert_eq!(first, [vec![true; 7], vec![false; 6]].concat());
        assert_eq!(second, [vec![false; 7], vec![true; 6]].concat());
    }

    #[test]
    fn a_segment_marked_minus_one_is_never_retaken() {
        let mask = build_retake_frame_mask(&[2, 3, 2, 4, 2], &[0, 0, -1, 1, 1], Some(&set(&[0, 1])), 13);

        assert_eq!(mask, [vec![true; 5], vec![false; 2], vec![true; 6]].concat());
    }

    #[test]
    fn without_a_mask_the_whole_range_is_retaken() {
        assert_eq!(get_retake_frame_ranges(None, 5), vec![(0, 5)]);
    }

    #[test]
    fn non_adjacent_retake_regions_are_separate_ranges() {
        let mask = [false, true, true, false, false, true, true, false];

        assert_eq!(get_retake_frame_ranges(Some(&mask), 8), vec![(1, 3), (5, 7)]);
    }

    #[test]
    fn frames_past_the_mask_are_unselected() {
        assert_eq!(get_retake_frame_ranges(Some(&[false, true, true]), 6), vec![(1, 3)]);
    }

    #[test]
    fn an_empty_selection_has_no_ranges() {
        assert!(get_retake_frame_ranges(Some(&[false, false, false]), 3).is_empty());
    }
}
