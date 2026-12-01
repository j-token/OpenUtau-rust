use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use openutau_core::ustx::PartId;
use parking_lot::Mutex;

use super::{Pcm, SampleSlot, SlotMixSource, SlotState};

/// One pcm placement in a session. Spec order within a track is the mix order (part order, then
/// phrase order). Wave parts use phrase hash 0.
#[derive(Clone, Copy, Debug)]
pub struct SlotSpec {
    pub part: PartId,
    pub track_no: i32,
    pub phrase_hash: u64,
    pub offset_ms: f64,
    pub estimated_length_ms: f64,
    pub channels: i32,
}

impl SlotSpec {
    pub fn new(part: PartId, track_no: i32, phrase_hash: u64, offset_ms: f64, estimated_length_ms: f64, channels: i32) -> Self {
        SlotSpec { part, track_no, phrase_hash, offset_ms, estimated_length_ms, channels }
    }
}

#[derive(Clone, Debug)]
pub struct PcmPlacement {
    pub pos_ms: f64,
    pub dur_ms: f64,
    pub channels: i32,
    pub pcm: Pcm,
}

struct PartSession {
    part: PartId,
    track_no: i32,
    /// Parallel to `samples`.
    specs: Vec<SlotSpec>,
    samples: Vec<SampleSlot>,
}

#[derive(Default)]
struct State {
    /// Document lifetime, keyed by (part, content hash of the phrase).
    cache: HashMap<PartId, HashMap<u64, PcmPlacement>>,
    /// `None` when no playback session is active.
    session_parts: Option<Vec<PartSession>>,
    tracks: HashMap<i32, SlotMixSource>,
    track_order: Vec<i32>,
    /// Parts whose last render pass finished every phrase, with the hashes that pass covered.
    complete_parts: HashMap<PartId, HashSet<u64>>,
}

/// Per-phrase pcm registry and slot publisher for the transport.
///
/// The cache lives as long as the document and seeds new sessions, so a pre-rendered phrase plays
/// instantly. A session is one playback: `begin_session` builds Pending (or cached Ready) slots
/// and the render pass flips them Ready as phrases finish.
///
/// Every mutating method takes a short lock. The audio callback never does: it reads the slot
/// arrays the rebuilds publish through [`SlotMixSource`].
#[derive(Default)]
pub struct MixPlanner {
    state: Mutex<State>,
}

impl MixPlanner {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn begin_session(&self, specs: &[SlotSpec]) {
        let mut state = self.state.lock();
        let state = &mut *state;
        state.track_order.clear();
        state.tracks.clear();
        let mut session_parts: Vec<PartSession> = Vec::new();
        for spec in specs {
            if !state.tracks.contains_key(&spec.track_no) {
                state.tracks.insert(spec.track_no, SlotMixSource::default());
                state.track_order.push(spec.track_no);
            }
            let part_index = match session_parts.iter().position(|p| p.part == spec.part) {
                Some(index) => index,
                None => {
                    session_parts.push(PartSession { part: spec.part, track_no: spec.track_no, specs: Vec::new(), samples: Vec::new() });
                    session_parts.len() - 1
                }
            };
            let slot = match state.cache.get(&spec.part).and_then(|c| c.get(&spec.phrase_hash)) {
                Some(cached) => SampleSlot::new(spec.offset_ms, spec.estimated_length_ms, spec.channels, Some(cached.pcm.clone()), SlotState::Ready),
                None => SampleSlot::pending(spec.offset_ms, spec.estimated_length_ms, spec.channels),
            };
            let part = &mut session_parts[part_index];
            part.specs.push(*spec);
            part.samples.push(slot);
        }
        state.session_parts = Some(session_parts);
        state.rebuild_all();
    }

    /// Tracks without specs get an empty slot array: always ready, mixing returns 0.
    pub fn get_track_source(&self, track_no: i32) -> SlotMixSource {
        let mut state = self.state.lock();
        if let Some(source) = state.tracks.get(&track_no) {
            return source.clone();
        }
        let source = SlotMixSource::default();
        state.tracks.insert(track_no, source.clone());
        state.track_order.push(track_no);
        source
    }

    /// Publishes one rendered phrase into the cache and, when the part is in the active session,
    /// flips the matching slots Ready.
    pub fn register_pcm(&self, part: PartId, phrase_hash: u64, pos_ms: f64, dur_ms: f64, channels: i32, pcm: Vec<f32>) {
        let pcm: Pcm = Arc::new(pcm);
        let mut state = self.state.lock();
        state.cache.entry(part).or_default().insert(phrase_hash, PcmPlacement { pos_ms, dur_ms, channels, pcm: pcm.clone() });
        if state.session_parts.is_some() {
            state.replace_slots(part, |spec| {
                (spec.phrase_hash == phrase_hash)
                    .then(|| SampleSlot::new(spec.offset_ms, spec.estimated_length_ms, spec.channels, Some(pcm.clone()), SlotState::Ready))
            });
            state.rebuild_all();
        }
    }

    /// Publishes a wave part's trimmed pcm under hash 0.
    pub fn register_wave_pcm(&self, part: PartId, pos_ms: f64, dur_ms: f64, channels: i32, pcm: Vec<f32>) {
        self.register_pcm(part, 0, pos_ms, dur_ms, channels, pcm);
    }

    /// Drops the phrase's cached pcm and flips its session slots to Failed.
    pub fn mark_failed(&self, part: PartId, phrase_hash: u64) {
        let mut state = self.state.lock();
        if let Some(part_cache) = state.cache.get_mut(&part) {
            part_cache.remove(&phrase_hash);
        }
        if state.session_parts.is_some() {
            state.replace_slots(part, |spec| {
                (spec.phrase_hash == phrase_hash)
                    .then(|| SampleSlot::new(spec.offset_ms, spec.estimated_length_ms, spec.channels, None, SlotState::Failed))
            });
            state.rebuild_all();
        }
    }

    /// "Clear phrase cache" for one part: drops its cached pcm and puts its session slots back to
    /// Pending. The part stays in the session so the next render pass can re-register.
    pub fn evict_part(&self, part: PartId) {
        let mut state = self.state.lock();
        state.cache.remove(&part);
        state.complete_parts.remove(&part);
        if state.session_parts.is_some() {
            state.replace_slots(part, |spec| Some(SampleSlot::pending(spec.offset_ms, spec.estimated_length_ms, spec.channels)));
            state.rebuild_all();
        }
    }

    /// Drops the cache and the session (project load).
    pub fn clear(&self) {
        let mut state = self.state.lock();
        state.cache.clear();
        state.complete_parts.clear();
        state.session_parts = None;
        state.tracks.clear();
        state.track_order.clear();
    }

    /// Called by the render pass once every phrase of a part has samples.
    pub fn mark_part_complete(&self, part: PartId, phrase_hashes: impl IntoIterator<Item = u64>) {
        self.state.lock().complete_parts.insert(part, phrase_hashes.into_iter().collect());
    }

    /// Whether the part can serve a full, correct extraction. With an active session covering the
    /// part, every session slot must be Ready. Otherwise a completion mark must cover every one of
    /// `current_hashes`, so an edited part reads as incomplete until re-rendered.
    pub fn is_part_ready(&self, part: PartId, current_hashes: Option<&[u64]>) -> bool {
        let state = self.state.lock();
        if let Some(session) = state.session_parts.iter().flatten().find(|p| p.part == part) {
            return session.samples.iter().all(|s| s.state == SlotState::Ready);
        }
        let Some(hashes) = current_hashes else {
            return false;
        };
        if hashes.is_empty() {
            return false;
        }
        let Some(done) = state.complete_parts.get(&part) else {
            return false;
        };
        hashes.iter().all(|h| done.contains(h))
    }

    /// Content lookup of one (part, phrase) pcm, or a wave part's placement under hash 0.
    pub fn try_get_phrase_pcm(&self, part: PartId, phrase_hash: u64) -> Option<PcmPlacement> {
        self.state.lock().cache.get(&part)?.get(&phrase_hash).cloned()
    }

    /// One placement per current phrase whose pcm has rendered. Geometry comes from the caller's
    /// live phrase ranges `(hash, start_ms, end_ms)`, never from the store, and the playback
    /// session is not involved: display and extraction follow the document. `None` when nothing
    /// has rendered.
    pub fn try_get_part_placements(
        &self,
        part: PartId,
        is_wave_part: bool,
        phrases: &[(u64, f64, f64)],
    ) -> Option<Vec<PcmPlacement>> {
        let list: Vec<PcmPlacement> = if is_wave_part {
            self.try_get_phrase_pcm(part, 0).into_iter().collect()
        } else {
            phrases
                .iter()
                .filter_map(|&(hash, start_ms, end_ms)| {
                    let cached = self.try_get_phrase_pcm(part, hash)?;
                    Some(PcmPlacement { pos_ms: start_ms, dur_ms: end_ms - start_ms, channels: cached.channels, pcm: cached.pcm })
                })
                .collect()
        };
        (!list.is_empty()).then_some(list)
    }
}

impl State {
    fn replace_slots(&mut self, part: PartId, mut make: impl FnMut(&SlotSpec) -> Option<SampleSlot>) {
        for session in self.session_parts.iter_mut().flatten().filter(|p| p.part == part) {
            for (spec, slot) in session.specs.iter().zip(session.samples.iter_mut()) {
                if let Some(new_slot) = make(spec) {
                    *slot = new_slot;
                }
            }
        }
    }

    /// Publishes a fresh slot array per track, in spec order, so a part's wave slot (hash 0,
    /// added last by the engine) comes after its phrases.
    fn rebuild_all(&self) {
        let Some(session_parts) = &self.session_parts else {
            return;
        };
        for track_no in &self.track_order {
            let slots: Vec<SampleSlot> = session_parts
                .iter()
                .filter(|p| p.track_no == *track_no)
                .flat_map(|p| p.samples.iter().cloned())
                .collect();
            self.tracks[track_no].set_slots(slots);
        }
    }
}
