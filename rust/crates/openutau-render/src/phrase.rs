//! The render unit (C# `Render/RenderPhrase.cs`, `Render/PhraseLayout.cs`).

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use indexmap::IndexMap;
use openutau_classic::frq::OtoFrq;
use openutau_classic::ClassicSinger;
use openutau_core::ustx::{abbr, PitchPointShape, SingerRef, UOto, UTempo};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::{music_math, TimeAxis};
use openutau_expression_graph::{GraphContext, PhrasePitch};
use parking_lot::Mutex;

use crate::hash::HashWriter;
use crate::pipeline::source::{CurveSource, NoteSource, PhonemeSource, PhraseSource};
use crate::renderer::Renderer;
use crate::spline::CubicSplineSegment;

pub const PITCH_INTERVAL: i32 = 5;

/// Masks the hashes of an xsy secondary-variant render so its cache files stay distinct from the
/// primary render's.
pub(crate) const OTO2_HASH_MASK: u64 = 0x5858585858585858;

/// The `[start_ms, end_ms)` range (absolute ms) of a phrase's rendered audio, including the
/// leading pre-utter and the release tail, matching the slot layout of the mix.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PhraseLayout {
    pub start_ms: f64,
    pub end_ms: f64,
    pub leading_ms: f64,
    pub estimated_ms: f64,
}

#[derive(Clone, Debug)]
pub struct RenderNote {
    pub lyric: String,
    pub tone: i32,
    pub tuning: i32,
    pub adjusted_tone: f32,
    pub note_index: usize,
    pub extends: Option<usize>,
    /// Ticks relative to the phrase position.
    pub position: i32,
    pub duration: i32,
    pub end: i32,
    pub position_ms: f64,
    pub duration_ms: f64,
    pub end_ms: f64,
}

impl RenderNote {
    fn new(note: &NoteSource, axis: &TimeAxis, part_position: i32, phrase_position: i32) -> Self {
        let position = part_position + note.position - phrase_position;
        let position_ms = axis.tick_pos_to_ms_pos((part_position + note.position) as f64);
        let end_ms = axis.tick_pos_to_ms_pos((part_position + note.end) as f64);
        Self {
            lyric: note.lyric.clone(),
            tone: note.tone,
            tuning: note.tuning,
            adjusted_tone: note.adjusted_tone,
            note_index: note.index,
            extends: note.extends,
            position,
            duration: note.duration,
            end: position + note.duration,
            position_ms,
            duration_ms: end_ms - position_ms,
            end_ms,
        }
    }
}

#[derive(Clone, Debug)]
pub struct RenderPhone {
    /// Ticks relative to the phrase position.
    pub position: i32,
    pub duration: i32,
    pub end: i32,
    pub leading: i32,
    /// Absolute milliseconds.
    pub position_ms: f64,
    pub duration_ms: f64,
    pub end_ms: f64,
    pub leading_ms: f64,

    pub phoneme: String,
    pub tone: i32,
    pub note_index: Option<usize>,
    pub tempo: f64,
    pub tempos: Vec<UTempo>,

    pub preutter_ms: f64,
    pub overlap_ms: f64,
    pub dur_correction_ms: f64,
    pub resampler: Option<String>,
    pub adjusted_tempo: f64,
    /// `(flag, value, abbr)`.
    pub flags: Vec<(String, Option<i32>, String)>,
    pub suffix: String,
    /// Only set when the part has an xsy curve.
    pub suffix2: Option<String>,
    pub volume: f32,
    pub velocity: f32,
    pub modulation: f32,
    pub direct: bool,
    pub envelope: Vec<(f32, f32)>,
    /// The per-phoneme values the expression graph drove, for display. Not part of the hash.
    pub driven_expressions: Option<HashMap<String, f32>>,
    pub tone_shift: i32,

    pub oto: Option<Arc<UOto>>,
    pub oto2: Option<Arc<UOto>>,
    pub hash: u64,
}

impl RenderPhone {
    fn new(part_position: i32, phoneme: &PhonemeSource, phrase_position: i32) -> Self {
        let position = part_position + phoneme.position - phrase_position;
        let mut phone = Self {
            position,
            duration: phoneme.duration,
            end: position + phoneme.duration,
            leading: phoneme.leading,
            position_ms: phoneme.position_ms,
            duration_ms: phoneme.duration_ms,
            end_ms: phoneme.end_ms,
            leading_ms: phoneme.preutter,
            phoneme: phoneme.phoneme.clone(),
            tone: phoneme.tone,
            note_index: phoneme.note_index,
            tempo: phoneme.tempo,
            tempos: phoneme.tempos.clone(),
            preutter_ms: phoneme.preutter,
            overlap_ms: phoneme.overlap,
            dur_correction_ms: phoneme.preutter - phoneme.tail_intrude + phoneme.tail_overlap,
            resampler: phoneme.resampler.clone(),
            adjusted_tempo: phoneme.adjusted_tempo,
            flags: phoneme.flags.clone(),
            suffix: phoneme.suffix.clone(),
            suffix2: phoneme.suffix2.clone(),
            volume: phoneme.volume,
            velocity: phoneme.velocity,
            modulation: phoneme.modulation,
            direct: phoneme.direct,
            envelope: phoneme.envelope.clone(),
            driven_expressions: phoneme.driven.clone(),
            tone_shift: phoneme.tone_shift,
            oto: phoneme.oto.clone(),
            oto2: phoneme.oto2.clone(),
            hash: 0,
        };
        phone.hash = phone.compute_hash();
        phone
    }

    fn compute_hash(&self) -> u64 {
        let mut writer = HashWriter::new();
        writer.f64(self.adjusted_tempo);
        writer.i32(self.duration);
        writer.string(&self.phoneme);
        writer.i32(self.tone);
        writer.string(self.resampler.as_deref().unwrap_or(""));
        for (flag, value, _) in &self.flags {
            writer.string(flag);
            if let Some(value) = value {
                writer.i32(*value);
            }
        }
        writer.string(&self.suffix);
        if let Some(suffix2) = &self.suffix2 {
            writer.string(suffix2);
        }
        writer.f32(self.volume);
        writer.f32(self.velocity);
        writer.f32(self.modulation);
        writer.bool(self.direct);
        writer.f64(self.leading_ms);
        for &(x, y) in &self.envelope {
            writer.f32(x);
            writer.f32(y);
        }
        writer.digest()
    }

    fn with_oto(&self, oto: Arc<UOto>) -> Self {
        Self { oto: Some(oto), hash: self.hash ^ OTO2_HASH_MASK, ..self.clone() }
    }
}

#[derive(Clone, Copy)]
struct BuildPitchPoint {
    x: f32,
    y: f32,
    shape: PitchPointShape,
    auto_completed: bool,
}

impl BuildPitchPoint {
    fn auto(x: f32, y: f32) -> Self {
        Self { x, y, shape: PitchPointShape::Io, auto_completed: true }
    }
}

#[derive(Clone)]
pub struct RenderPhrase {
    pub singer: Option<SingerRef>,
    pub time_axis: Arc<TimeAxis>,

    /// Absolute ticks.
    pub position: i32,
    pub duration: i32,
    pub end: i32,
    pub leading: i32,

    pub position_ms: f64,
    pub duration_ms: f64,
    pub end_ms: f64,
    pub leading_ms: f64,

    pub notes: Arc<Vec<RenderNote>>,
    pub phones: Vec<Arc<RenderPhone>>,

    pub pitches: Arc<Vec<f32>>,
    pub pitches_before_deviation: Arc<Vec<f32>>,
    pub dynamics: Option<Arc<Vec<f32>>>,
    pub gender: Option<Arc<Vec<f32>>>,
    pub breathiness: Option<Arc<Vec<f32>>>,
    pub tone_shift: Option<Arc<Vec<f32>>>,
    pub tension: Option<Arc<Vec<f32>>>,
    pub voicing: Option<Arc<Vec<f32>>>,
    pub xsy: Option<Arc<Vec<f32>>>,
    /// Custom curves supported by the renderer.
    pub curves: Arc<Vec<(String, Vec<f32>)>>,
    /// The curves the expression graph drove, in the curves' own units on the pitch grid, for
    /// display. Not part of the hash.
    pub driven_curves: Option<Arc<HashMap<String, Vec<f32>>>>,
    pub pre_effect_hash: u64,
    pub hash: u64,

    pub renderer: Arc<dyn Renderer>,
    pub wavtool: Option<String>,
    pub layout: PhraseLayout,

    /// Shared with the xsy variant, so both variants' cache files are cleaned up together.
    cache_files: Arc<Mutex<Vec<String>>>,
}

#[derive(Default)]
struct SampledCurves {
    dynamics: Option<Vec<f32>>,
    gender: Option<Vec<f32>>,
    breathiness: Option<Vec<f32>>,
    tone_shift: Option<Vec<f32>>,
    tension: Option<Vec<f32>>,
    voicing: Option<Vec<f32>>,
    xsy: Option<Vec<f32>>,
    custom: Vec<(String, Vec<f32>)>,
    driven: Option<HashMap<String, Vec<f32>>>,
}

impl RenderPhrase {
    /// The heavy phrase build over an immutable source; safe off the UI thread.
    pub(crate) fn build(source: &PhraseSource, phonemes: &[PhonemeSource], phrase_start: usize, phrase_end: usize) -> Self {
        let phrase_phonemes = &phonemes[phrase_start..phrase_end];
        let notes_of = &source.notes;
        let mut note_indices = source.phrase_notes(phrase_start, phrase_end);
        let first = &notes_of[note_indices[0]];
        if let Some(prev) = first.prev.filter(|&p| notes_of[p].end == first.position) {
            note_indices.insert(0, prev);
        }
        let last = &notes_of[*note_indices.last().unwrap()];
        if let Some(next) = last.next.filter(|&n| last.end == notes_of[n].position) {
            note_indices.push(next);
        }

        let part_position = source.part_position;
        let axis = source.axis.clone();
        let position = part_position + phrase_phonemes[0].position;
        let end = part_position + phrase_phonemes.last().unwrap().end;

        let notes: Vec<RenderNote> =
            note_indices.iter().map(|&n| RenderNote::new(&notes_of[n], &axis, part_position, position)).collect();
        let phones: Vec<Arc<RenderPhone>> =
            phrase_phonemes.iter().map(|p| Arc::new(RenderPhone::new(part_position, p, position))).collect();

        let leading = phones[0].leading;
        let position_ms = phones[0].position_ms;
        let end_ms = phones.last().unwrap().end_ms;
        let leading_ms = phones[0].leading_ms;

        let pitch_start = position - part_position - leading;
        let pitch_count = ((end - part_position - pitch_start) / PITCH_INTERVAL + 1) as usize;
        let has_graph = source.expression_graph.is_some();
        let mut pitches = flat_pitches(notes_of, &note_indices, pitch_start, pitch_count);
        // The note pitch as steps, for graphs to tell vibrato from bends.
        let pitches_before_vibrato = has_graph.then(|| pitches.clone());
        add_vibrato(notes_of, &note_indices, pitch_start, &mut pitches);
        let vibrato_pitches = has_graph.then(|| pitches.clone());
        add_pitch_points(source, &note_indices, pitch_start, &mut pitches);
        let parametric_pitches = has_graph.then(|| pitches.clone());
        if source.modp_supported {
            if let Some(singer) = source.singer.as_ref().and_then(|s| s.as_any().downcast_ref::<ClassicSinger>()) {
                add_mod_plus(source, singer, phrase_phonemes, pitch_start, &mut pitches);
            }
        }

        let pitches_before_deviation = pitches.clone();
        if let Some(pitd) = source.curves.iter().find(|c| c.abbr == abbr::PITD).filter(|c| !c.is_empty) {
            for (i, pitch) in pitches.iter_mut().enumerate() {
                *pitch += pitd.sample(pitch_start + i as i32 * PITCH_INTERVAL) as f32;
            }
        }

        let mut graph_curves = None;
        if let (Some(graph), Some(inputs), Some(before_vibrato), Some(vibrato_pitches), Some(parametric)) = (
            source.expression_graph.as_ref(),
            source.graph_inputs.as_ref(),
            pitches_before_vibrato,
            vibrato_pitches,
            parametric_pitches,
        ) {
            let ticks: Vec<i32> = (0..pitches.len()).map(|i| pitch_start + i as i32 * PITCH_INTERVAL).collect();
            let mod_plus: Vec<f32> = pitches_before_deviation.iter().zip(&parametric).map(|(a, b)| a - b).collect();
            let vibrato: Vec<f32> = vibrato_pitches.iter().zip(&before_vibrato).map(|(a, b)| a - b).collect();
            let pitch_bend: Vec<f32> = parametric.iter().zip(&vibrato).map(|(a, b)| a - b).collect();
            let phrase_pitch = PhrasePitch::new(pitch_start, PITCH_INTERVAL, pitch_bend, vibrato, mod_plus, before_vibrato);
            let context = GraphContext::new(inputs).for_phrase(phrase_start).with_pitch(&phrase_pitch);
            if let Some(driven_pitch) = graph.evaluate_pitch(&context, &ticks) {
                let n = pitches.len().min(driven_pitch.len());
                pitches[..n].copy_from_slice(&driven_pitch[..n]);
            }
            graph_curves = Some(graph.evaluate(&context, &ticks));
        }

        let mut sampled = sample_curves(source, &phones, pitch_start, pitches.len(), graph_curves.as_ref());
        link_vibrato_volume(notes_of, &note_indices, pitch_start, pitches.len(), &mut sampled.dynamics);

        let arc = |v: Option<Vec<f32>>| v.map(Arc::new);
        let mut phrase = Self {
            singer: source.singer.clone(),
            time_axis: axis,
            position,
            duration: end - position,
            end,
            leading,
            position_ms,
            duration_ms: end_ms - position_ms,
            end_ms,
            leading_ms,
            notes: Arc::new(notes),
            phones,
            pitches: Arc::new(pitches),
            pitches_before_deviation: Arc::new(pitches_before_deviation),
            dynamics: arc(sampled.dynamics),
            gender: arc(sampled.gender),
            breathiness: arc(sampled.breathiness),
            tone_shift: arc(sampled.tone_shift),
            tension: arc(sampled.tension),
            voicing: arc(sampled.voicing),
            xsy: arc(sampled.xsy),
            curves: Arc::new(sampled.custom),
            driven_curves: sampled.driven.map(Arc::new),
            pre_effect_hash: 0,
            hash: 0,
            renderer: source.renderer.clone(),
            wavtool: source.wavtool.clone(),
            layout: PhraseLayout::default(),
            cache_files: Arc::default(),
        };
        phrase.pre_effect_hash = phrase.compute_hash(false);
        phrase.hash = phrase.compute_hash(true);
        phrase.layout = match phrase.renderer.layout(&phrase) {
            Ok(layout) => {
                let start_ms = layout.position_ms - layout.leading_ms;
                PhraseLayout {
                    start_ms,
                    end_ms: start_ms + layout.estimated_length_ms,
                    leading_ms: layout.leading_ms,
                    estimated_ms: layout.estimated_length_ms,
                }
            }
            // Layout fails when the singer is not usable; the phoneme span stands in.
            Err(_) => PhraseLayout { start_ms: position_ms, end_ms, leading_ms: 0.0, estimated_ms: end_ms - position_ms },
        };
        phrase
    }

    /// Phrase ticks of the pitch and curve arrays start here, relative to the part.
    pub fn pitch_start_tick(&self) -> i32 {
        self.position - self.leading
    }

    fn compute_hash(&self, post_effect: bool) -> u64 {
        let mut writer = HashWriter::new();
        writer.string(&self.singer.as_ref().map(|s| s.id()).unwrap_or_default());
        writer.string(self.renderer.name());
        writer.string(self.wavtool.as_deref().unwrap_or(""));
        // The C# time axis clone drops its timestamp, so phrases always hash 0 here.
        writer.i64(0);
        for phone in &self.phones {
            writer.u64(phone.hash);
        }
        if post_effect {
            let arrays = [
                Some(&self.pitches),
                self.dynamics.as_ref(),
                self.gender.as_ref(),
                self.breathiness.as_ref(),
                self.tone_shift.as_ref(),
                self.tension.as_ref(),
                self.voicing.as_ref(),
                self.xsy.as_ref(),
            ];
            for array in arrays {
                match array {
                    None => writer.string("null"),
                    Some(values) => values.iter().for_each(|&v| writer.f32(v)),
                }
            }
            for (abbr, values) in self.curves.iter() {
                writer.string(abbr);
                values.iter().for_each(|&v| writer.f32(v));
            }
        }
        writer.digest()
    }

    /// The secondary variant of an xsy cross-synthesis render: every phone with an oto2 carries
    /// it instead of the oto, with the xsy hash mask applied. The live phrase is not mutated.
    pub fn build_xsy_variant(&self) -> RenderPhrase {
        let phones = self
            .phones
            .iter()
            .map(|phone| match &phone.oto2 {
                Some(oto2) => Arc::new(phone.with_oto(oto2.clone())),
                None => phone.clone(),
            })
            .collect();
        RenderPhrase { phones, hash: self.hash ^ OTO2_HASH_MASK, ..self.clone() }
    }

    pub fn shares_cache_files_with(&self, other: &RenderPhrase) -> bool {
        Arc::ptr_eq(&self.cache_files, &other.cache_files)
    }

    pub fn add_cache_file(&self, file: &Path) {
        let Some(name) = file.file_stem().map(|s| s.to_string_lossy().into_owned()) else {
            return;
        };
        if name.trim().is_empty() {
            return;
        }
        let mut files = self.cache_files.lock();
        if !files.contains(&name) {
            files.push(name);
        }
    }

    pub fn delete_cache_files(&self) {
        let names = std::mem::take(&mut *self.cache_files.lock());
        let cache_path = &PathManager::inst().cache_path;
        if let Ok(entries) = std::fs::read_dir(cache_path) {
            for entry in entries.flatten() {
                let file_name = entry.file_name().to_string_lossy().into_owned();
                if names.iter().any(|name| file_name.starts_with(name.as_str())) {
                    if let Err(e) = std::fs::remove_file(entry.path()) {
                        log::error!("Failed to delete file {}: {e}", entry.path().display());
                    }
                }
            }
        }
        if let Some(singer) = self.singer.as_ref().and_then(|s| s.as_any().downcast_ref::<ClassicSinger>()) {
            let mut frqs = singer.frqs();
            for phone in &self.phones {
                if let Some(oto) = &phone.oto {
                    frqs.remove(&oto.file);
                }
            }
        }
    }
}

fn flat_pitches(notes_of: &[NoteSource], note_indices: &[usize], pitch_start: i32, pitch_count: usize) -> Vec<f32> {
    let mut pitches = vec![0f32; pitch_count];
    let mut index = 0;
    for &n in note_indices {
        let note = &notes_of[n];
        while pitch_start + index as i32 * PITCH_INTERVAL < note.end && index < pitch_count {
            pitches[index] = note.adjusted_tone * 100.0;
            index += 1;
        }
    }
    for i in index.max(1)..pitch_count {
        pitches[i] = pitches[i - 1];
    }
    pitches
}

fn vibrato_range(note: &NoteSource, pitch_start: i32, pitch_count: usize) -> std::ops::Range<usize> {
    let start = ((note.position - pitch_start) as f32 / PITCH_INTERVAL as f32).ceil().max(0.0) as usize;
    let end = ((note.end - pitch_start) / PITCH_INTERVAL).clamp(0, pitch_count as i32) as usize;
    start..end.max(start)
}

fn add_vibrato(notes_of: &[NoteSource], note_indices: &[usize], pitch_start: i32, pitches: &mut [f32]) {
    for &n in note_indices {
        let note = &notes_of[n];
        if note.vibrato.length <= 0.0 {
            continue;
        }
        // The period uses the tempo at the note start.
        let n_period = (note.vibrato.period as f64 / note.duration_ms) as f32;
        for i in vibrato_range(note, pitch_start, pitches.len()) {
            let n_pos = (pitch_start + i as i32 * PITCH_INTERVAL - note.position) as f32 / note.duration as f32;
            let (_, tone) = note.vibrato.evaluate(n_pos, n_period, note);
            pitches[i] = tone * 100.0;
        }
    }
}

fn add_pitch_points(source: &PhraseSource, note_indices: &[usize], pitch_start: i32, pitches: &mut [f32]) {
    let notes_of = &source.notes;
    let part_position = source.part_position;
    let axis = &source.axis;
    for (k, &n) in note_indices.iter().enumerate() {
        let note = &notes_of[n];
        let base_tone = note.adjusted_tone * 100.0;
        let node_pos_ms = axis.tick_pos_to_ms_pos((part_position + note.position) as f64);
        let mut points: Vec<BuildPitchPoint> = note
            .pitch_points
            .iter()
            .map(|p| BuildPitchPoint {
                x: (axis.ms_pos_to_tick_pos(node_pos_ms + p.x as f64) - part_position) as f32,
                y: p.y * 10.0 + base_tone,
                shape: p.shape,
                auto_completed: false,
            })
            .collect();
        if points.is_empty() {
            points.push(BuildPitchPoint::auto(note.position as f32, base_tone));
            points.push(BuildPitchPoint::auto(note.end as f32, base_tone));
        }
        if k == 0 && points[0].x > pitch_start as f32 {
            points.insert(0, BuildPitchPoint::auto(pitch_start as f32, points[0].y));
        } else if points[0].x > note.position as f32 {
            points.insert(0, BuildPitchPoint::auto(note.position as f32, points[0].y));
        }
        let last = *points.last().unwrap();
        if last.x < note.end as f32 {
            points.push(BuildPitchPoint::auto(note.end as f32, last.y));
        }

        let base_pitch_at = |x: i32| match note.prev {
            Some(prev) if x < notes_of[prev].end => notes_of[prev].adjusted_tone * 100.0,
            _ => base_tone,
        };
        let mut index = (((points[0].x - pitch_start as f32) / PITCH_INTERVAL as f32) as i32).max(0) as usize;
        for i in 0..points.len() - 1 {
            let point_1 = points[i.saturating_sub(1)];
            let point0 = points[i];
            let point1 = points[i + 1];
            let point2 = points[(i + 2).min(points.len() - 1)];
            let mut x = pitch_start + index as i32 * PITCH_INTERVAL;
            let use_spline = note.pitch_points.len() > 2 && point0.shape == PitchPointShape::Sp && !point1.auto_completed;
            let spline = use_spline.then(|| {
                CubicSplineSegment::new(
                    point_1.x as f64,
                    point_1.y as f64,
                    point0.x as f64,
                    point0.y as f64,
                    point1.x as f64,
                    point1.y as f64,
                    point2.x as f64,
                    point2.y as f64,
                )
            });
            while (x as f32) < point1.x && index < pitches.len() {
                let pitch = match &spline {
                    Some(curve) => curve.y_at(x as f64) as f32,
                    None => music_math::interpolate_shape(
                        point0.x as f64,
                        point1.x as f64,
                        point0.y as f64,
                        point1.y as f64,
                        x as f64,
                        point0.shape,
                    ) as f32,
                };
                pitches[index] += pitch - base_pitch_at(x);
                index += 1;
                x += PITCH_INTERVAL;
            }
        }
    }
}

fn add_mod_plus(source: &PhraseSource, singer: &ClassicSinger, phonemes: &[PhonemeSource], pitch_start: i32, pitches: &mut [f32]) {
    for phoneme in phonemes {
        let modp = phoneme.modp_raw;
        if modp == 0.0 {
            continue;
        }
        let Some(oto) = &phoneme.oto else {
            continue;
        };
        let frq = OtoFrq::new(oto, &mut singer.frqs(), &|e| log::error!("Failed to compute mod plus. {e}"));
        if !frq.loaded || frq.tone_diff_stretch.is_empty() || frq.tone_diff_fix.is_empty() || phoneme.envelope.len() < 5 {
            continue;
        }
        // The tempo at the note start is a compromise for notes spanning tempo changes.
        let tempo = phoneme.note_tempos.first().map_or(source.default_bpm, |t| t.bpm);
        let frq_interval_tick = music_math::tempo_ms_to_tick(tempo, 1.0 * 1000.0 / 44100.0 * frq.hop_size as f64);
        let consonant_stretch = 2f64.powf((1.0f32 - phoneme.vel_raw / 100.0) as f64);

        let preutter = music_math::tempo_ms_to_tick(tempo, phoneme.preutter.min(oto.preutter * consonant_stretch));
        let start_index = (((phoneme.position - pitch_start) as f64 - preutter) / PITCH_INTERVAL as f64).floor().max(0.0) as i32;
        let position = (phoneme.position - pitch_start) / PITCH_INTERVAL;
        let start_stretch = position
            + (music_math::tempo_ms_to_tick(tempo, (oto.consonant - oto.preutter) * consonant_stretch) / PITCH_INTERVAL as f64)
                .round_ties_even() as i32;
        let tail_ticks = music_math::tempo_ms_to_tick(tempo, phoneme.tail_intrude - phoneme.tail_overlap);
        let end_index =
            (((phoneme.end - pitch_start) as f64 - tail_ticks).ceil() as i32 / PITCH_INTERVAL).min(pitches.len() as i32);

        let stretch_len = frq.tone_diff_stretch.len() as f64;
        let mut stretch = 1.0;
        if stretch_len * frq_interval_tick < (end_index - start_stretch) as f64 * PITCH_INTERVAL as f64 {
            stretch = (end_index - start_stretch) as f64 * PITCH_INTERVAL as f64 / (stretch_len * frq_interval_tick);
        }
        let env = &phoneme.envelope;
        let env_span = env[4].0 - env[0].0;
        let env1 = (((env[1].0 - env[0].0) / env_span) as f64, 100.0);
        let env3 = (((env[3].0 - env[0].0) / env_span) as f64, 100.0);
        let fade = |diff: f64, pit: i32| {
            let percentage = (pit - start_index) as f64 / (end_index - start_index) as f64;
            let mut diff = diff;
            if phoneme.next_adjacent && percentage > env3.0 {
                diff = diff * music_math::linear(env3.0, 1.0, env3.1, 0.0, percentage).clamp(0.0, 100.0) / 100.0;
            }
            if phoneme.prev_adjacent && percentage < env1.0 {
                diff = diff * music_math::linear(0.0, env1.0, 0.0, env1.1, percentage).clamp(0.0, 100.0) / 100.0;
            }
            diff
        };
        let sample = |table: &[f64], point: f64| {
            let max = table.len() as i32 - 1;
            let lo = (point.floor() as i32).clamp(0, max);
            let hi = (point.ceil() as i32).clamp(0, max);
            music_math::linear(lo as f64, hi as f64, table[lo as usize], table[hi as usize], point)
        };
        let step = PITCH_INTERVAL as f64 / frq_interval_tick;

        let mut i = 0;
        while start_stretch + i <= end_index {
            let pit = start_stretch + i;
            if pit >= pitches.len() as i32 {
                break;
            }
            let diff = sample(&frq.tone_diff_stretch, i as f64 * step / stretch) * modp as f64 / 100.0;
            if pit >= 0 {
                pitches[pit as usize] += (fade(diff, pit) * 100.0) as f32;
            }
            i += 1;
        }
        let mut i = 0;
        while start_stretch + i - 1 >= start_index {
            let pit = start_stretch + i - 1;
            i -= 1;
            if pit > end_index || pit >= pitches.len() as i32 {
                continue;
            }
            let point = frq.tone_diff_fix.len() as f64 + ((i + 1) as f64 * step / consonant_stretch);
            let diff = sample(&frq.tone_diff_fix, point) * modp as f64 / 100.0;
            pitches[pit as usize] += (fade(diff, pit) * 100.0) as f32;
        }
    }
}

fn sample_curves(
    source: &PhraseSource,
    phones: &[Arc<RenderPhone>],
    pitch_start: i32,
    length: usize,
    graph_curves: Option<&IndexMap<String, Vec<f32>>>,
) -> SampledCurves {
    let mut sampled = SampledCurves::default();
    for descriptor in &source.curve_descriptors {
        let empty;
        let curve = match source.curves.iter().find(|c| c.abbr == descriptor.abbr) {
            Some(curve) => curve,
            None => {
                empty = CurveSource::empty(&descriptor.abbr, descriptor.default_value as i32, descriptor.min);
                &empty
            }
        };
        let is_dyn = curve.abbr == abbr::DYN;
        let convert = |x: f32| {
            if !is_dyn {
                x
            } else if x == curve.min {
                0.0
            } else {
                music_math::decibel_to_linear(x as f64 * 0.1) as f32
            }
        };
        let driven = graph_curves.filter(|_| curve.abbr != abbr::PITD).and_then(|g| g.get(&curve.abbr));
        let values: Vec<f32> = match driven {
            Some(driven) => {
                // Kept within the range the curve could be drawn in.
                let shown: Vec<f32> = driven.iter().map(|v| v.clamp(descriptor.min, descriptor.max)).collect();
                let values = shown.iter().map(|&v| convert(v)).collect();
                sampled.driven.get_or_insert_with(HashMap::new).insert(curve.abbr.clone(), shown);
                values
            }
            None => (0..length).map(|i| convert(curve.sample(pitch_start + i as i32 * PITCH_INTERVAL) as f32)).collect(),
        };
        match curve.abbr.as_str() {
            abbr::PITD => {}
            abbr::DYN => sampled.dynamics = Some(values),
            abbr::SHFC => sampled.tone_shift = Some(values),
            abbr::GENC => sampled.gender = Some(values),
            abbr::TENC => sampled.tension = Some(values),
            abbr::BREC => sampled.breathiness = Some(values),
            abbr::VOIC => sampled.voicing = Some(values),
            abbr::XSY => {
                let mut xsy = values;
                for phone in phones {
                    let start = ((phone.position - phone.leading - pitch_start) / PITCH_INTERVAL).max(0) as usize;
                    let end = ((phone.position - pitch_start) / PITCH_INTERVAL).max(0).min(xsy.len() as i32) as usize;
                    for v in xsy.iter_mut().take(end).skip(start) {
                        *v = 0.0;
                    }
                }
                sampled.xsy = Some(xsy);
            }
            _ => sampled.custom.push((curve.abbr.clone(), values)),
        }
    }
    sampled
}

fn link_vibrato_volume(
    notes_of: &[NoteSource],
    note_indices: &[usize],
    pitch_start: i32,
    length: usize,
    dynamics: &mut Option<Vec<f32>>,
) {
    for &n in note_indices {
        let note = &notes_of[n];
        if note.vibrato.length <= 0.0 || note.vibrato.vol_link == 0.0 {
            continue;
        }
        let dynamics = dynamics.get_or_insert_with(|| vec![0.0; length]);
        let n_period = (note.vibrato.period as f64 / note.duration_ms) as f32;
        for i in vibrato_range(note, pitch_start, length) {
            let n_pos = (pitch_start + i as i32 * PITCH_INTERVAL - note.position) as f32 / note.duration as f32;
            dynamics[i] *= note.vibrato.evaluate_volume(n_pos, n_period);
        }
    }
}
