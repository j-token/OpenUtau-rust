//! `DiffSingerVariancePatch.cs`: re-predicting only the variance frames whose pitch or speaker
//! changed since the last render of the same phrase, and keeping the other frames exactly.

use std::collections::{HashMap, VecDeque};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct VarianceResult {
    pub energy: Option<Vec<f32>>,
    pub breathiness: Option<Vec<f32>>,
    pub voicing: Option<Vec<f32>>,
    pub tension: Option<Vec<f32>>,
    pub frame_ms: f32,
    pub head_frames: usize,
    pub tail_frames: usize,
    pub total_frames: usize,
}

#[derive(Clone, Debug)]
pub struct VariancePatchState {
    pub pitch: Vec<f32>,
    pub speaker_embed: Option<Vec<f32>>,
    pub result: VarianceResult,
}

/// Least recently used eviction.
pub struct VariancePatchStateCache {
    capacity: usize,
    entries: HashMap<u64, VariancePatchState>,
    recency: VecDeque<u64>,
}

impl VariancePatchStateCache {
    pub fn new(capacity: usize) -> Self {
        assert!(capacity > 0, "capacity must be positive");
        VariancePatchStateCache { capacity, entries: HashMap::new(), recency: VecDeque::new() }
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn get(&mut self, key: u64) -> Option<&VariancePatchState> {
        if !self.entries.contains_key(&key) {
            return None;
        }
        self.touch(key);
        self.entries.get(&key)
    }

    pub fn set(&mut self, key: u64, state: VariancePatchState) {
        let is_new = self.entries.insert(key, state).is_none();
        self.touch(key);
        if is_new && self.entries.len() > self.capacity {
            if let Some(oldest) = self.recency.pop_back() {
                self.entries.remove(&oldest);
            }
        }
    }

    fn touch(&mut self, key: u64) {
        self.recency.retain(|&k| k != key);
        self.recency.push_front(key);
    }
}

/// FNV-style mix of the phrase span into the hash of the inputs, with C#'s `(uint)` casts.
pub fn build_state_key(base_hash: u64, phrase_position: i32, phrase_end: i32) -> u64 {
    const PRIME: u64 = 1099511628211;
    let hash = (base_hash ^ phrase_position as u32 as u64).wrapping_mul(PRIME);
    (hash ^ phrase_end as u32 as u64).wrapping_mul(PRIME)
}

/// Frames past the end of either curve count as changed.
pub fn build_changed_frame_mask(previous: &[f32], current: &[f32], epsilon: f32) -> Vec<bool> {
    let length = previous.len().max(current.len());
    (0..length)
        .map(|i| i >= previous.len() || i >= current.len() || (previous[i] - current[i]).abs() > epsilon)
        .collect()
}

/// For frame-major values with several values per frame (the speaker embedding). A layout that
/// cannot be split into `frame_count` frames marks every frame changed.
pub fn build_changed_frame_mask_by_frame(previous: &[f32], current: &[f32], frame_count: usize, epsilon: f32) -> Vec<bool> {
    if frame_count == 0 {
        return vec![];
    }
    if previous.len() != current.len() || previous.len() % frame_count != 0 {
        return vec![true; frame_count];
    }
    let values_per_frame = previous.len() / frame_count;
    (0..frame_count)
        .map(|frame| {
            let range = frame * values_per_frame..(frame + 1) * values_per_frame;
            previous[range.clone()].iter().zip(&current[range]).any(|(p, c)| (p - c).abs() > epsilon)
        })
        .collect()
}

/// Frame-major `[frames, channels]` layout of the model's `retake` input.
pub fn expand_to_channels(frame_mask: &[bool], channel_count: usize) -> Vec<bool> {
    frame_mask.iter().flat_map(|&retake| std::iter::repeat(retake).take(channel_count)).collect()
}

/// Takes the predicted values where the mask is set and the previous values elsewhere. The
/// enabled channels are numbered in energy, breathiness, voicing, tension order.
pub fn hard_compose(previous: &VarianceResult, predicted: &VarianceResult, retake_mask: &[bool], channel_count: usize) -> VarianceResult {
    if !is_compatible(previous, predicted) || retake_mask.len() != previous.total_frames * channel_count {
        return predicted.clone();
    }
    let frame_count = previous.total_frames;
    let mut channel = 0;
    let mut compose = |previous: &Option<Vec<f32>>, predicted: &Option<Vec<f32>>| {
        if previous.is_none() && predicted.is_none() {
            return None;
        }
        let current_channel = channel;
        channel += 1;
        compose_channel(previous.as_deref(), predicted.as_deref(), retake_mask, frame_count, current_channel, channel_count)
    };
    VarianceResult {
        energy: compose(&previous.energy, &predicted.energy),
        breathiness: compose(&previous.breathiness, &predicted.breathiness),
        voicing: compose(&previous.voicing, &predicted.voicing),
        tension: compose(&previous.tension, &predicted.tension),
        ..predicted.clone_metadata()
    }
}

fn compose_channel(
    previous: Option<&[f32]>,
    predicted: Option<&[f32]>,
    mask: &[bool],
    frame_count: usize,
    channel: usize,
    channel_count: usize,
) -> Option<Vec<f32>> {
    let (Some(previous), Some(predicted)) = (previous, predicted) else {
        return predicted.map(<[f32]>::to_vec);
    };
    if previous.len() != frame_count || predicted.len() != frame_count {
        return Some(predicted.to_vec());
    }
    let composed = (0..frame_count).map(|frame| if mask[frame * channel_count + channel] { predicted[frame] } else { previous[frame] }).collect();
    Some(composed)
}

impl VarianceResult {
    fn clone_metadata(&self) -> VarianceResult {
        VarianceResult {
            energy: None,
            breathiness: None,
            voicing: None,
            tension: None,
            frame_ms: self.frame_ms,
            head_frames: self.head_frames,
            tail_frames: self.tail_frames,
            total_frames: self.total_frames,
        }
    }
}

pub fn is_metadata_compatible(previous: &VarianceResult, current: &VarianceResult) -> bool {
    previous.total_frames == current.total_frames
        && previous.head_frames == current.head_frames
        && previous.tail_frames == current.tail_frames
        && (previous.frame_ms - current.frame_ms).abs() < 1e-4
}

pub fn is_channel_layout_compatible(
    result: &VarianceResult,
    total_frames: usize,
    predict_energy: bool,
    predict_breathiness: bool,
    predict_voicing: bool,
    predict_tension: bool,
) -> bool {
    let matches = |values: &Option<Vec<f32>>, enabled: bool| match values {
        Some(values) => enabled && values.len() == total_frames,
        None => !enabled,
    };
    matches(&result.energy, predict_energy)
        && matches(&result.breathiness, predict_breathiness)
        && matches(&result.voicing, predict_voicing)
        && matches(&result.tension, predict_tension)
}

pub fn is_compatible(previous: &VarianceResult, current: &VarianceResult) -> bool {
    let same_length = |a: &Option<Vec<f32>>, b: &Option<Vec<f32>>| match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => a.len() == b.len(),
        _ => false,
    };
    is_metadata_compatible(previous, current)
        && same_length(&previous.energy, &current.energy)
        && same_length(&previous.breathiness, &current.breathiness)
        && same_length(&previous.voicing, &current.voicing)
        && same_length(&previous.tension, &current.tension)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn result(energy: &[f32], breathiness: Option<&[f32]>, voicing: Option<&[f32]>, tension: Option<&[f32]>) -> VarianceResult {
        VarianceResult {
            energy: Some(energy.to_vec()),
            breathiness: breathiness.map(<[f32]>::to_vec),
            voicing: voicing.map(<[f32]>::to_vec),
            tension: tension.map(<[f32]>::to_vec),
            frame_ms: 50.0,
            head_frames: 1,
            tail_frames: 1,
            total_frames: energy.len(),
        }
    }

    fn state(value: f32) -> VariancePatchState {
        VariancePatchState { pitch: vec![value], speaker_embed: None, result: result(&[value], None, None, None) }
    }

    #[test]
    fn changed_frame_mask_marks_only_changed_frames() {
        let mask = build_changed_frame_mask(&[1.0, 1.0, 1.0, 2.0], &[1.0, 2.0, 1.0, 2.0], 1e-4);

        assert_eq!(mask, vec![false, true, false, false]);
    }

    #[test]
    fn changed_frame_mask_groups_the_speaker_embedding_by_frame() {
        let mask = build_changed_frame_mask_by_frame(&[1.0, 2.0, 3.0, 4.0, 5.0, 6.0], &[1.0, 2.0, 3.0, 40.0, 5.0, 6.0], 3, 1e-4);

        assert_eq!(mask, vec![false, true, false]);
    }

    #[test]
    fn an_incompatible_embedding_shape_marks_all_frames() {
        let mask = build_changed_frame_mask_by_frame(&[1.0, 2.0, 3.0, 4.0], &[1.0, 2.0, 3.0], 2, 1e-4);

        assert_eq!(mask, vec![true, true]);
    }

    #[test]
    fn channels_share_the_frame_mask() {
        let mask = expand_to_channels(&[false, true, false], 3);

        assert_eq!(mask, vec![false, false, false, true, true, true, false, false, false]);
    }

    #[test]
    fn hard_compose_preserves_unmasked_frames_exactly() {
        let previous = result(&[1.0, 2.0, 3.0, 4.0], Some(&[5.0, 6.0, 7.0, 8.0]), None, None);
        let predicted = result(&[10.0, 20.0, 30.0, 40.0], Some(&[50.0, 60.0, 70.0, 80.0]), None, None);
        let mask = expand_to_channels(&[false, true, false, true], 2);

        let composed = hard_compose(&previous, &predicted, &mask, 2);

        assert_eq!(composed.energy, Some(vec![1.0, 20.0, 3.0, 40.0]));
        assert_eq!(composed.breathiness, Some(vec![5.0, 60.0, 7.0, 80.0]));
    }

    #[test]
    fn hard_compose_does_not_leak_model_changes_outside_the_mask() {
        let previous = result(&[1.0, 2.0, 3.0], None, None, None);
        let predicted = result(&[100.0, 200.0, 300.0], None, None, None);

        let composed = hard_compose(&previous, &predicted, &expand_to_channels(&[false, true, false], 1), 1);

        assert_eq!(composed.energy, Some(vec![1.0, 200.0, 3.0]));
    }

    #[test]
    fn hard_compose_numbers_channels_past_a_missing_one() {
        let previous = result(&[1.0, 2.0], None, Some(&[3.0, 4.0]), None);
        let predicted = result(&[10.0, 20.0], None, Some(&[30.0, 40.0]), None);

        let composed = hard_compose(&previous, &predicted, &[false, false, true, true], 2);

        assert_eq!(composed.energy, Some(vec![1.0, 20.0]));
        assert_eq!(composed.breathiness, None);
        assert_eq!(composed.voicing, Some(vec![3.0, 40.0]));
    }

    #[test]
    fn hard_compose_handles_all_channels() {
        let previous = result(&[1.0, 2.0], Some(&[3.0, 4.0]), Some(&[5.0, 6.0]), Some(&[7.0, 8.0]));
        let predicted = result(&[10.0, 20.0], Some(&[30.0, 40.0]), Some(&[50.0, 60.0]), Some(&[70.0, 80.0]));

        let composed = hard_compose(&previous, &predicted, &expand_to_channels(&[false, true], 4), 4);

        assert_eq!(composed.energy, Some(vec![1.0, 20.0]));
        assert_eq!(composed.breathiness, Some(vec![3.0, 40.0]));
        assert_eq!(composed.voicing, Some(vec![5.0, 60.0]));
        assert_eq!(composed.tension, Some(vec![7.0, 80.0]));
    }

    #[test]
    fn hard_compose_with_a_false_mask_keeps_every_previous_channel() {
        let previous = result(&[1.0, 2.0], Some(&[3.0, 4.0]), Some(&[5.0, 6.0]), Some(&[7.0, 8.0]));
        let predicted = result(&[10.0, 20.0], Some(&[30.0, 40.0]), Some(&[50.0, 60.0]), Some(&[70.0, 80.0]));

        let composed = hard_compose(&previous, &predicted, &expand_to_channels(&[false, false], 4), 4);

        assert_eq!(composed.energy, Some(vec![1.0, 2.0]));
        assert_eq!(composed.breathiness, Some(vec![3.0, 4.0]));
        assert_eq!(composed.voicing, Some(vec![5.0, 6.0]));
        assert_eq!(composed.tension, Some(vec![7.0, 8.0]));
    }

    #[test]
    fn hard_compose_falls_back_to_the_prediction_for_incompatible_metadata() {
        let previous = result(&[1.0, 2.0, 3.0], None, None, None);
        let predicted = VarianceResult { frame_ms: 60.0, ..result(&[10.0, 20.0, 30.0], None, None, None) };

        let composed = hard_compose(&previous, &predicted, &[true, false, true], 1);

        assert_eq!(composed.energy, Some(vec![10.0, 20.0, 30.0]));
    }

    #[test]
    fn channel_layout_accepts_the_expected_channels() {
        let layout = result(&[1.0, 2.0], None, Some(&[3.0, 4.0]), None);

        assert!(is_channel_layout_compatible(&layout, 2, true, false, true, false));
    }

    #[test]
    fn channel_layout_rejects_a_missing_enabled_channel() {
        assert!(!is_channel_layout_compatible(&result(&[1.0, 2.0], None, None, None), 2, true, true, false, false));
    }

    #[test]
    fn channel_layout_rejects_a_wrong_channel_length() {
        let layout = result(&[1.0, 2.0], Some(&[3.0]), None, None);

        assert!(!is_channel_layout_compatible(&layout, 2, true, true, false, false));
    }

    #[test]
    fn channel_layout_rejects_an_unexpected_disabled_channel() {
        let layout = result(&[1.0, 2.0], None, None, Some(&[3.0, 4.0]));

        assert!(!is_channel_layout_compatible(&layout, 2, true, false, false, false));
    }

    #[test]
    fn the_state_cache_evicts_the_least_recently_used_state() {
        let mut cache = VariancePatchStateCache::new(2);
        cache.set(1, state(1.0));
        cache.set(2, state(2.0));
        assert!(cache.get(1).is_some());

        cache.set(3, state(3.0));

        assert_eq!(cache.len(), 2);
        assert!(cache.get(1).is_some());
        assert!(cache.get(2).is_none());
        assert!(cache.get(3).is_some());
    }

    #[test]
    fn metadata_rejects_frame_layout_changes() {
        let previous = result(&[1.0, 2.0, 3.0], None, None, None);
        let changed = result(&[1.0, 2.0, 3.0, 4.0], None, None, None);

        assert!(!is_metadata_compatible(&previous, &changed));
    }

    #[test]
    fn the_state_key_mixes_the_phrase_span_like_csharp() {
        assert_eq!(build_state_key(0, 0, 0), 0);
        assert_eq!(build_state_key(0, 1, 0), 956575116354345);
        assert_eq!(build_state_key(0, -1, 0), 18446600213779782871);
    }
}
