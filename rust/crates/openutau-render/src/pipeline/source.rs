//! Immutable copies of a part's phrase-build inputs (C# `Pipeline/PhraseSource.cs`). They are
//! taken from the live document on the caller's thread; the heavy phrase build runs on them
//! anywhere.

use std::collections::HashMap;
use std::sync::Arc;

use indexmap::IndexMap;
use openutau_core::ustx::phoneme::build_resampler_flags;
use openutau_core::ustx::{
    abbr, PartId, PitchPoint, SingerRef, UCurve, UExpressionDescriptor, UExpressionType, UNote, UOto, UPhoneme, UProject, UTempo, UTrack,
    UVibrato, UVoicePart,
};
use openutau_core::util::{music_math, preferences, TimeAxis};
use openutau_expression_graph::{can_drive_phoneme_expression, ExpressionGraphProgram, GraphContext, GraphInputs, PhonemeAnchors};

use crate::phrase::RenderPhrase;
use crate::renderer::{GraphCapabilities, Renderer};

pub struct NoteSource {
    pub index: usize,
    pub position: i32,
    pub duration: i32,
    pub end: i32,
    pub extended_duration: i32,
    pub lyric: String,
    pub tone: i32,
    pub tuning: i32,
    pub adjusted_tone: f32,
    pub duration_ms: f64,
    pub overlap_error: bool,
    /// Indices into `PhraseSource::notes`.
    pub prev: Option<usize>,
    pub next: Option<usize>,
    pub extends: Option<usize>,
    pub vibrato: VibratoSource,
    pub pitch_points: Vec<PitchPoint>,
}

impl NoteSource {
    fn new(index: usize, note: &UNote, axis: &TimeAxis, part_position: i32) -> Self {
        Self {
            index,
            position: note.position,
            duration: note.duration,
            end: note.end(),
            extended_duration: note.extended_duration,
            lyric: note.lyric.clone(),
            tone: note.tone,
            tuning: note.tuning,
            adjusted_tone: note.adjusted_tone(),
            duration_ms: axis.ms_between_tick_pos((part_position + note.position) as f64, (part_position + note.end()) as f64),
            overlap_error: note.overlap_error,
            prev: note.prev,
            next: note.next,
            extends: note.extends,
            vibrato: VibratoSource::new(&note.vibrato),
            pitch_points: note.pitch.data.clone(),
        }
    }
}

/// The vibrato curve as the phrase build evaluates it. The math must stay bit-identical to the
/// C# `VibratoSource`, which differs from `UVibrato::evaluate_volume`: the phase of the volume
/// curve ignores the half-period shift of a negative volume link.
#[derive(Clone, Copy, Debug)]
pub struct VibratoSource {
    pub length: f32,
    pub period: f32,
    pub depth: f32,
    pub fade_in: f32,
    pub fade_out: f32,
    pub shift: f32,
    pub drift: f32,
    pub vol_link: f32,
}

impl VibratoSource {
    fn new(vibrato: &UVibrato) -> Self {
        Self {
            length: vibrato.length(),
            period: vibrato.period(),
            depth: vibrato.depth(),
            fade_in: vibrato.fade_in(),
            fade_out: vibrato.fade_out(),
            shift: vibrato.shift(),
            drift: vibrato.drift(),
            vol_link: vibrato.vol_link(),
        }
    }

    fn normalized_start(&self) -> f32 {
        1.0 - self.length / 100.0
    }

    /// `(tick, tone)` of a normalized position on the vibrato curve.
    pub fn evaluate(&self, n_pos: f32, n_period: f32, note: &NoteSource) -> (f32, f32) {
        let n_start = self.normalized_start();
        let n_in = self.length / 100.0 * self.fade_in / 100.0;
        let n_in_pos = n_start + n_in;
        let n_out = self.length / 100.0 * self.fade_out / 100.0;
        let n_out_pos = 1.0 - n_out;
        let t = (n_pos - n_start) / n_period + self.shift / 100.0;
        let mut y = (2.0 * std::f64::consts::PI * t as f64).sin() as f32 * self.depth + (self.depth / 100.0 * self.drift);
        if n_pos < n_start {
            y = 0.0;
        } else if n_pos < n_in_pos {
            y *= (n_pos - n_start) / n_in;
        } else if n_pos > n_out_pos {
            y *= (1.0 - n_pos) / n_out;
        }
        (note.position as f32 + note.duration as f32 * n_pos, note.adjusted_tone + y / 100.0)
    }

    pub fn evaluate_volume(&self, n_pos: f32, n_period: f32) -> f32 {
        let n_start = self.normalized_start();
        let n_in = self.length / 100.0 * self.fade_in / 100.0;
        let n_in_pos = n_start + n_in;
        let n_out = self.length / 100.0 * self.fade_out / 100.0;
        let n_out_pos = 1.0 - n_out;
        let vol_link = self.vol_link.abs();
        let t = (n_pos - n_start) / n_period + self.shift / 100.0;
        let mut reduction = (-((2.0 * std::f64::consts::PI * t as f64).sin() as f32) / 2.0 + 0.3) * vol_link / 100.0;
        if n_pos < n_start {
            reduction = 0.0;
        } else if n_pos < n_in_pos {
            reduction *= (n_pos - n_start) / n_in;
        } else if n_pos > n_out_pos {
            reduction *= (1.0 - n_pos) / n_out;
        }
        1.0 - reduction
    }
}

/// A part curve; `sample` must stay bit-identical to the C# `UCurve.Sample`.
pub struct CurveSource {
    pub abbr: String,
    pub xs: Vec<i32>,
    pub ys: Vec<i32>,
    pub default_y: i32,
    pub min: f32,
    pub is_empty: bool,
}

impl CurveSource {
    fn new(curve: &UCurve, descriptor: Option<&UExpressionDescriptor>) -> Self {
        Self {
            abbr: curve.abbr.clone(),
            xs: curve.xs.clone(),
            ys: curve.ys.clone(),
            default_y: descriptor.map_or(0, |d| d.default_value as i32),
            min: descriptor.map_or(0.0, |d| d.min),
            is_empty: curve.is_empty(),
        }
    }

    /// An absent curve: sampling always returns the default value.
    pub(crate) fn empty(abbr: &str, default_y: i32, min: f32) -> Self {
        Self { abbr: abbr.to_string(), xs: Vec::new(), ys: Vec::new(), default_y, min, is_empty: true }
    }

    pub fn sample(&self, x: i32) -> i32 {
        match self.xs.binary_search(&x) {
            Ok(index) => self.ys[index],
            Err(index) if index > 0 && index < self.xs.len() => {
                let value = music_math::linear(
                    self.xs[index - 1] as f64,
                    self.xs[index] as f64,
                    self.ys[index - 1] as f64,
                    self.ys[index] as f64,
                    x as f64,
                );
                value.round_ties_even() as i32
            }
            Err(_) => self.default_y,
        }
    }
}

/// One validated phoneme's phrase-build inputs, with expressions resolved when copied.
#[derive(Clone)]
pub struct PhonemeSource {
    /// Part-relative ticks.
    pub position: i32,
    pub duration: i32,
    pub end: i32,
    /// Absolute milliseconds.
    pub position_ms: f64,
    pub duration_ms: f64,
    pub end_ms: f64,
    pub preutter: f64,
    pub overlap: f64,
    pub tail_intrude: f64,
    pub tail_overlap: f64,
    pub leading: i32,
    pub prev_adjacent: bool,
    pub next_adjacent: bool,

    pub phoneme: String,
    pub tone: i32,
    /// Index of the owning note in the part's note list.
    pub note_index: Option<usize>,

    pub tempos: Vec<UTempo>,
    pub note_tempos: Vec<UTempo>,
    pub tempo: f64,
    pub adjusted_tempo: f64,

    pub resampler: Option<String>,
    /// `(flag, value, abbr)`; the abbreviation is kept for resampler flag filtering.
    pub flags: Vec<(String, Option<i32>, String)>,
    pub suffix: String,
    pub suffix2: Option<String>,
    pub volume: f32,
    pub velocity: f32,
    pub modulation: f32,
    pub direct: bool,
    pub tone_shift: i32,
    pub envelope: Vec<(f32, f32)>,

    pub vel_raw: f32,
    pub modp_raw: f32,

    /// The values the expression graph drove, for display; not part of the hash.
    pub driven: Option<HashMap<String, f32>>,
    /// Each numerical and options expression of the track as `UPhoneme::get_expression` resolves
    /// it. Only copied when the track has an expression graph.
    pub values: Option<HashMap<String, f32>>,

    pub oto: Option<Arc<UOto>>,
    pub oto2: Option<Arc<UOto>>,
}

struct PhonemeContext<'a> {
    project: &'a UProject,
    track: &'a UTrack,
    part: &'a UVoicePart,
    axis: &'a TimeAxis,
    track_resampler: Option<&'a str>,
    xsy_available: bool,
    graph_expressions: Option<&'a [UExpressionDescriptor]>,
}

impl PhonemeSource {
    fn new(phoneme: &UPhoneme, ctx: &PhonemeContext) -> Self {
        let PhonemeContext { project, track, part, axis, .. } = *ctx;
        let leading = axis.ticks_between_ms_pos(phoneme.position_ms - phoneme.preutter, phoneme.position_ms).max(0);
        let prev_adjacent = phoneme.prev.is_some_and(|p| part.phonemes[p].end() == phoneme.position);
        let next_adjacent = phoneme.next.is_some_and(|n| phoneme.end() == part.phonemes[n].position);

        let note_index = phoneme.parent;
        let parent = note_index.map(|i| &part.notes[i]);
        let lead = note_index.map(|i| &part.notes[part.notes[i].extends.unwrap_or(i)]);
        let table = &*track.exp_table;
        let expression = |abbr: &str| lead.map_or(0.0, |note| phoneme.get_expression(table, note, abbr).0);

        let abs_start = part.position + phoneme.position;
        let abs_end = part.position + phoneme.end();
        let tempos = axis.tempos_between_ticks(abs_start - leading, abs_end);
        let note_tempos = axis.tempos_between_ticks(abs_start, abs_end);
        let fallback_bpm = project.tempos.first().map_or(120.0, |t| t.bpm);
        let tempo = note_tempos.first().map_or(fallback_bpm, |t| t.bpm);
        let mut actual_tick_duration = 0.0;
        for (i, note_tempo) in note_tempos.iter().enumerate() {
            let tempo_start = abs_start.max(note_tempo.position);
            let tempo_end = note_tempos.get(i + 1).map_or(abs_end, |t| t.position);
            actual_tick_duration += (tempo_end - tempo_start) as f64 * (tempo / note_tempo.bpm);
        }
        let adjusted_tempo = phoneme.duration as f64 / actual_tick_duration * tempo;

        let eng = expression(abbr::ENG) as i32;
        let eng_resampler = track
            .try_get_exp_descriptor(&project.expressions, abbr::ENG)
            .and_then(|d| usize::try_from(eng).ok().and_then(|i| d.option_list().get(i)))
            .filter(|option| !option.is_empty());
        let resampler = eng_resampler.cloned().or_else(|| ctx.track_resampler.map(str::to_string));
        let flags = build_resampler_flags(table.descriptors_in_flag_order(), |abbr| expression(abbr));
        let values = ctx
            .graph_expressions
            .map(|descriptors| descriptors.iter().map(|d| (d.abbr.clone(), expression(&d.abbr))).collect());

        let subbanks = track.singer_ref.as_ref().map(|s| s.subbanks()).unwrap_or_default();
        let suffix_of = |color: &Option<String>| {
            subbanks.iter().find(|s| Some(&s.color) == color.as_ref()).map(|s| s.suffix.clone()).unwrap_or_default()
        };
        let voice_color = lead.and_then(|note| phoneme.voice_color(table, note));
        let suffix = suffix_of(&voice_color);
        let target_color = if ctx.xsy_available { lead.and_then(|note| phoneme.voice_color2(table, note)) } else { None };
        let target_color = target_color.filter(|c| !c.is_empty());
        let suffix2 = target_color.as_ref().map(|_| suffix_of(&target_color));

        let has_modp = track.try_get_exp_descriptor(&project.expressions, abbr::MODP).is_some();
        let vel = expression(abbr::VEL);

        let oto = phoneme.oto.clone();
        let oto2 = match (&oto, &target_color, &track.singer_ref, parent) {
            (Some(oto), Some(color), Some(singer), Some(note)) => {
                let base_phoneme = if oto.phonetic.is_empty() { &phoneme.phoneme } else { &oto.phonetic };
                singer.try_get_mapped_oto(base_phoneme, note.tone, Some(color))
            }
            _ => None,
        };

        Self {
            position: phoneme.position,
            duration: phoneme.duration,
            end: phoneme.end(),
            position_ms: phoneme.position_ms,
            duration_ms: phoneme.duration_ms(),
            end_ms: phoneme.end_ms,
            preutter: phoneme.preutter,
            overlap: phoneme.overlap,
            tail_intrude: phoneme.tail_intrude,
            tail_overlap: phoneme.tail_overlap,
            leading,
            prev_adjacent,
            next_adjacent,
            phoneme: phoneme.phoneme.clone(),
            tone: parent.map_or(0, |n| n.tone),
            note_index,
            tempos,
            note_tempos,
            tempo,
            adjusted_tempo,
            resampler,
            flags,
            suffix,
            suffix2,
            volume: expression(abbr::VOL) * 0.01,
            velocity: vel * 0.01,
            modulation: expression(abbr::MOD) * 0.01,
            direct: expression(abbr::DIR) == 1.0,
            tone_shift: expression(abbr::SHFT) as i32,
            envelope: phoneme.envelope.data.to_vec(),
            vel_raw: vel,
            modp_raw: if has_modp { expression(abbr::MODP) } else { 0.0 },
            driven: None,
            values,
            oto,
            oto2,
        }
    }

    /// A copy with graph-driven values in place of the drawn ones, recomputing what they feed:
    /// volume, modulation, MOD+, the envelope levels and the resampler flags.
    fn with_driven(&self, driven: HashMap<String, f32>, flag_expressions: &[UExpressionDescriptor]) -> Self {
        let value = |abbr: &str| {
            driven.get(abbr).or_else(|| self.values.as_ref().and_then(|v| v.get(abbr))).copied().unwrap_or(0.0)
        };
        let mut copy = self.clone();
        if driven.contains_key(abbr::VOL) {
            copy.volume = value(abbr::VOL) * 0.01;
        }
        if driven.contains_key(abbr::MOD) {
            copy.modulation = value(abbr::MOD) * 0.01;
        }
        if driven.contains_key(abbr::MODP) {
            copy.modp_raw = value(abbr::MODP);
        }
        let levels_driven = [abbr::VOL, abbr::ATK, abbr::DEC].iter().any(|a| driven.contains_key(*a));
        if levels_driven && copy.envelope.len() >= 4 {
            // The levels as UPhoneme validation sets them; the times don't depend on these values.
            let vol = value(abbr::VOL);
            let atk = value(abbr::ATK);
            let dec = value(abbr::DEC);
            copy.envelope[1].1 = atk * vol / 100.0;
            copy.envelope[2].1 = vol;
            copy.envelope[3].1 = vol * (1.0 - dec / 100.0);
        }
        if flag_expressions.iter().any(|d| driven.contains_key(&d.abbr)) {
            copy.flags = build_resampler_flags(flag_expressions, value);
        }
        copy.driven = Some(driven);
        copy
    }

    /// The sine fallback's stand-in phoneme spanning a whole note.
    fn for_note(note: &NoteSource, axis: &TimeAxis, part_position: i32, phoneme: &str) -> Self {
        let position_ms = axis.tick_pos_to_ms_pos((part_position + note.position) as f64);
        let end_ms = axis.tick_pos_to_ms_pos((part_position + note.end) as f64);
        let tempos = axis.tempos_between_ticks(part_position + note.position, part_position + note.end);
        let tempo = tempos.first().map_or(120.0, |t| t.bpm);
        Self {
            position: note.position,
            duration: note.duration,
            end: note.end,
            position_ms,
            duration_ms: end_ms - position_ms,
            end_ms,
            preutter: 0.0,
            overlap: 0.0,
            tail_intrude: 0.0,
            tail_overlap: 0.0,
            leading: 0,
            prev_adjacent: false,
            next_adjacent: false,
            phoneme: phoneme.to_string(),
            tone: note.tone,
            note_index: Some(note.index),
            note_tempos: tempos.clone(),
            tempos,
            tempo,
            adjusted_tempo: tempo,
            resampler: None,
            flags: Vec::new(),
            suffix: String::new(),
            suffix2: None,
            volume: 1.0,
            velocity: 1.0,
            modulation: 0.0,
            direct: false,
            tone_shift: 0,
            envelope: Vec::new(),
            vel_raw: 100.0,
            modp_raw: 0.0,
            driven: None,
            values: None,
            oto: None,
            oto2: None,
        }
    }
}

/// Everything the phrase build reads, copied off the live document.
pub struct PhraseSource {
    pub part_id: PartId,
    /// Monotonic per-part build generation; stale results are dropped.
    pub generation: i64,
    pub part_position: i32,
    pub axis: Arc<TimeAxis>,
    pub default_bpm: f64,

    pub singer: Option<SingerRef>,
    pub renderer: Arc<dyn Renderer>,
    pub resampler: Option<String>,
    pub wavtool: Option<String>,
    pub modp_supported: bool,

    pub notes: Vec<NoteSource>,
    pub curves: Vec<CurveSource>,
    /// The supported curve descriptors in document order.
    pub curve_descriptors: Vec<UExpressionDescriptor>,
    pub xsy_available: bool,
    pub resolution: i32,

    pub phonemes: Vec<PhonemeSource>,
    /// Half-open `[start, end)` index ranges into `phonemes`.
    pub phrase_groups: Vec<(usize, usize)>,

    /// The track's expression graph; `None` when it has none or it can't run.
    pub expression_graph: Option<ExpressionGraphProgram>,
    /// What graph nodes read; set together with `expression_graph`.
    pub graph_inputs: Option<GraphInputs>,
    /// The track's expressions in flag order.
    pub flag_expressions: Vec<UExpressionDescriptor>,
    /// The per-phoneme expressions the graph can drive, by abbreviation.
    pub drivable_phoneme_expressions: IndexMap<String, UExpressionDescriptor>,
}

impl PhraseSource {
    /// Copies the part's phrase-build inputs and groups the phonemes into phrases. `None` when
    /// there is nothing to render, or no renderer (the sine fallback is off and the singer is
    /// missing).
    pub fn from_part(
        project: &UProject,
        track: &UTrack,
        part: &UVoicePart,
        generation: i64,
        renderer: Option<Arc<dyn Renderer>>,
    ) -> Option<PhraseSource> {
        let renderer = renderer?;
        let phonemes: Vec<&UPhoneme> = part.phonemes.iter().filter(|p| !p.error).collect();
        let sine = renderer.is_sine();
        let is_empty = if sine { part.notes.is_empty() } else { phonemes.is_empty() };
        if is_empty {
            return None;
        }
        let groups = if sine { Vec::new() } else { group_phonemes(project, track, &*renderer, &phonemes) };
        Some(Self::new(project, track, part, generation, renderer, &phonemes, groups))
    }

    fn new(
        project: &UProject,
        track: &UTrack,
        part: &UVoicePart,
        generation: i64,
        renderer: Arc<dyn Renderer>,
        phonemes: &[&UPhoneme],
        groups: Vec<(usize, usize)>,
    ) -> Self {
        let axis = Arc::new(project.time_axis.clone());
        let modp_supported =
            track.try_get_exp_descriptor(&project.expressions, abbr::MODP).is_some_and(|d| renderer.supports_expression(d));
        let xsy_available = part.curves.iter().any(|c| c.abbr == abbr::XSY);
        let notes: Vec<NoteSource> =
            part.notes.iter().enumerate().map(|(i, note)| NoteSource::new(i, note, &axis, part.position)).collect();
        let curves = part
            .curves
            .iter()
            .map(|c| CurveSource::new(c, track.try_get_exp_descriptor(&project.expressions, &c.abbr)))
            .collect();
        let curve_descriptors = project
            .expressions
            .values()
            .filter(|d| d.kind == UExpressionType::Curve && renderer.supports_expression(d))
            .cloned()
            .collect();
        let settings = &track.renderer_settings;
        let expression_graph = openutau_expression_graph::for_track(project, track);
        let flag_expressions: Vec<UExpressionDescriptor> = track.exp_table.descriptors_in_flag_order().cloned().collect();
        let graph_expressions: Option<Vec<UExpressionDescriptor>> = expression_graph.as_ref().map(|_| {
            flag_expressions
                .iter()
                .filter(|d| matches!(d.kind, UExpressionType::Numerical | UExpressionType::Options))
                .cloned()
                .collect()
        });
        let capabilities = GraphCapabilities(&*renderer);
        let drivable_phoneme_expressions = graph_expressions
            .iter()
            .flatten()
            .filter(|d| can_drive_phoneme_expression(d, Some(&capabilities)))
            .map(|d| (d.abbr.clone(), d.clone()))
            .collect();

        let sine = renderer.is_sine();
        let (phoneme_sources, phrase_groups) = if sine {
            sine_phonemes(&notes, &axis, part.position)
        } else {
            let ctx = PhonemeContext {
                project,
                track,
                part,
                axis: &axis,
                track_resampler: settings.resampler.as_deref(),
                xsy_available,
                graph_expressions: graph_expressions.as_deref(),
            };
            (phonemes.iter().map(|p| PhonemeSource::new(p, &ctx)).collect::<Vec<_>>(), groups)
        };

        let graph_inputs = expression_graph.as_ref().map(|_| {
            let phoneme_notes = phoneme_sources.iter().map(|p| p.note_index.map_or(-1, |i| i as i32)).collect();
            let inputs = GraphInputs::from_part(project, track, part).with_phrases(phoneme_notes, phrase_groups.clone());
            if sine {
                return inputs;
            }
            // Options expressions are indices, not values; the graph neither reads nor drives them.
            let numerical = graph_expressions.iter().flatten().filter(|d| d.kind == UExpressionType::Numerical);
            let values = numerical
                .map(|d| {
                    let per_phoneme = phoneme_sources.iter().map(|p| p.values.as_ref().map_or(0.0, |v| v[&d.abbr])).collect();
                    (d.abbr.clone(), per_phoneme)
                })
                .collect();
            let ticks = phoneme_sources.iter().map(|p| p.position).collect();
            inputs.with_phonemes(PhonemeAnchors::new(ticks, values))
        });

        Self {
            part_id: part.id,
            generation,
            part_position: part.position,
            default_bpm: project.tempos.first().map_or(120.0, |t| t.bpm),
            singer: track.singer_ref.clone(),
            resampler: settings.resampler.clone(),
            wavtool: settings.wavtool.clone(),
            renderer,
            modp_supported,
            notes,
            curves,
            curve_descriptors,
            xsy_available,
            resolution: project.resolution(),
            phonemes: phoneme_sources,
            phrase_groups,
            axis,
            expression_graph,
            graph_inputs,
            flag_expressions,
            drivable_phoneme_expressions,
        }
    }

    /// The phonemes with the graph's per-phoneme outputs applied. The graph runs once over the
    /// whole part, reading each phoneme's value at its own position, so no value is resampled.
    fn driven_phonemes(&self) -> Option<Vec<PhonemeSource>> {
        let (graph, inputs) = (self.expression_graph.as_ref()?, self.graph_inputs.as_ref()?);
        if !graph.has_phoneme_outputs() {
            return None;
        }
        let outputs: Vec<(String, Vec<f32>)> = graph
            .evaluate_phonemes(&GraphContext::new(inputs))
            .into_iter()
            .filter(|(abbr, _)| self.drivable_phoneme_expressions.contains_key(abbr))
            .collect();
        if outputs.is_empty() {
            return None;
        }
        let driven = self.phonemes.iter().enumerate().map(|(i, phoneme)| {
            let values = outputs
                .iter()
                .map(|(abbr, values)| {
                    // Kept within the range the value could be set in.
                    let descriptor = &self.drivable_phoneme_expressions[abbr];
                    (abbr.clone(), values[i].clamp(descriptor.min, descriptor.max))
                })
                .collect();
            phoneme.with_driven(values, &self.flag_expressions)
        });
        Some(driven.collect())
    }

    /// The musical notes of a phrase, including extension notes but not pitch-context neighbors.
    pub(crate) fn phrase_notes(&self, start: usize, end: usize) -> Vec<usize> {
        let first = self.phonemes[start].note_index.expect("phrase phonemes have notes");
        let mut last = self.phonemes[end - 1].note_index.expect("phrase phonemes have notes");
        while let Some(next) = self.notes[last].next.filter(|&n| self.notes[n].extends.is_some()) {
            last = next;
        }
        let mut result = vec![first];
        while *result.last().unwrap() != last {
            let next = self.notes[*result.last().unwrap()].next.expect("notes up to the last are linked");
            result.push(next);
        }
        let tail = last;
        let mut next = self.notes[tail].next;
        while let Some(n) = next.filter(|&n| self.notes[n].extends == Some(tail)) {
            result.push(n);
            next = self.notes[n].next;
        }
        result
    }

    pub fn build_phrases(&self) -> Vec<Arc<RenderPhrase>> {
        let driven = self.driven_phonemes();
        let phonemes = driven.as_deref().unwrap_or(&self.phonemes);
        self.phrase_groups.iter().map(|&(start, end)| Arc::new(RenderPhrase::build(self, phonemes, start, end))).collect()
    }
}

fn group_phonemes(project: &UProject, track: &UTrack, renderer: &dyn Renderer, phonemes: &[&UPhoneme]) -> Vec<(usize, usize)> {
    let max_merge_ms = preferences::get().merge_phrases_sec * 1000.0;
    let mut groups = Vec::new();
    let mut start = 0;
    for i in 1..phonemes.len() {
        if phonemes[i - 1].end() == phonemes[i].position {
            continue;
        }
        // A gap starts a new phrase unless the renderer's padded audio would overlap; the cap
        // stops a run of short gaps from chaining into one huge render unit.
        let merge = renderer.should_merge_phrases(project, track, phonemes[i - 1], phonemes[i])
            && (max_merge_ms <= 0.0 || phonemes[i].end_ms - phonemes[start].position_ms <= max_merge_ms as f64);
        if !merge {
            groups.push((start, i));
            start = i;
        }
    }
    groups.push((start, phonemes.len()));
    groups
}

fn is_slur(lyric: &str) -> bool {
    lyric.starts_with("+~") || lyric.starts_with("+*")
}

fn sine_phonemes(notes: &[NoteSource], axis: &TimeAxis, part_position: i32) -> (Vec<PhonemeSource>, Vec<(usize, usize)>) {
    let mut phonemes = Vec::new();
    let mut groups = Vec::new();
    let mut group_start = 0;
    for note in notes.iter().filter(|n| !n.overlap_error) {
        let continues_phrase = note.extends.is_some() && is_slur(&note.lyric);
        if !continues_phrase && phonemes.len() > group_start {
            groups.push((group_start, phonemes.len()));
            group_start = phonemes.len();
        }
        phonemes.push(PhonemeSource::for_note(note, axis, part_position, "sine"));
    }
    if phonemes.len() > group_start {
        groups.push((group_start, phonemes.len()));
    }
    (phonemes, groups)
}
