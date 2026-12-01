use std::collections::HashMap;
use std::sync::OnceLock;

use openutau_core::ustx::masked_curve::try_sample_runs;
use openutau_core::ustx::{UCurve, UExpressionType, UMaskedRun, UProject, UTrack, UVoicePart};
use openutau_core::util::TimeAxis;

use crate::anchors::PhonemeAnchors;
use crate::pitch::PhrasePitch;

/// The part of a note nodes read, as `Pipeline.NoteSource` copies it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NoteSource {
    /// Index into the part's notes.
    pub index: i32,
    pub position: i32,
    pub duration: i32,
    pub end: i32,
    /// Indexes into the part's notes, or -1.
    pub next: i32,
    pub extends: i32,
}

/// A part curve with the default value it reads outside its points, as `Pipeline.CurveSource`.
#[derive(Clone, Debug, Default)]
pub struct CurveSource {
    pub curve: UCurve,
    pub default_y: i32,
}

impl CurveSource {
    pub fn sample(&self, tick: i32) -> i32 {
        self.curve.sample(tick, self.default_y)
    }
}

/// How the part's phonemes group into render phrases, for `phrase_notes` nodes.
#[derive(Debug, Default)]
struct PhraseLayout {
    /// Each phoneme's note index.
    phoneme_notes: Vec<i32>,
    /// Half-open phoneme index ranges.
    groups: Vec<(usize, usize)>,
    /// The notes of each group, built on first use and shared by every context of the snapshot.
    group_notes: OnceLock<Vec<Vec<i32>>>,
}

/// Everything nodes read from the part being rendered, copied off the document once per part.
#[derive(Debug)]
pub struct GraphInputs {
    pub axis: TimeAxis,
    pub part_position: i32,
    pub resolution: i32,
    pub phonemes: PhonemeAnchors,
    curves: HashMap<String, CurveSource>,
    curve_defaults: HashMap<String, i32>,
    /// In part order: `NoteSource` indexes point into it.
    notes: Vec<NoteSource>,
    notes_by_position: Vec<usize>,
    masked_curves: HashMap<String, Vec<UMaskedRun>>,
    phrases: Option<PhraseLayout>,
}

impl GraphInputs {
    /// The first curve of each abbreviation is the one read.
    pub fn new(
        axis: TimeAxis,
        part_position: i32,
        resolution: i32,
        curves: Vec<CurveSource>,
        curve_defaults: HashMap<String, i32>,
        notes: Vec<NoteSource>,
    ) -> Self {
        let mut curve_map = HashMap::new();
        for curve in curves {
            curve_map.entry(curve.curve.abbr.clone()).or_insert(curve);
        }
        let mut notes_by_position: Vec<usize> = (0..notes.len()).collect();
        notes_by_position.sort_by_key(|&i| notes[i].position);
        GraphInputs {
            axis,
            part_position,
            resolution,
            phonemes: PhonemeAnchors::default(),
            curves: curve_map,
            curve_defaults,
            notes,
            notes_by_position,
            masked_curves: HashMap::new(),
            phrases: None,
        }
    }

    /// The part's curves, notes and masked curves, as `PhraseSource` copies them. Phoneme values and
    /// phrases depend on the renderer and are added with `with_phonemes` and `with_phrases`.
    pub fn from_part(project: &UProject, track: &UTrack, part: &UVoicePart) -> Self {
        let curve_default = |abbr: &str| {
            let descriptor = track.exp_table.get(abbr).or_else(|| project.expressions.get(abbr));
            descriptor.map_or(0, |d| d.default_value as i32)
        };
        let curves = part
            .curves
            .iter()
            .map(|curve| CurveSource { curve: curve.clone(), default_y: curve_default(&curve.abbr) })
            .collect();
        let curve_defaults = project
            .expressions
            .values()
            .filter(|d| d.kind == UExpressionType::Curve)
            .map(|d| (d.abbr.clone(), d.default_value as i32))
            .collect();
        let as_index = |index: Option<usize>| index.map_or(-1, |i| i as i32);
        let notes = part
            .notes
            .iter()
            .enumerate()
            .map(|(i, note)| NoteSource {
                index: i as i32,
                position: note.position,
                duration: note.duration,
                end: note.end(),
                next: as_index(note.next),
                extends: as_index(note.extends),
            })
            .collect();
        let mut masked_curves = HashMap::new();
        for curve in &part.masked_curves {
            masked_curves.entry(curve.abbr.clone()).or_insert_with(|| curve.runs.clone());
        }
        let mut inputs =
            GraphInputs::new(project.time_axis.clone(), part.position, project.resolution(), curves, curve_defaults, notes);
        inputs.masked_curves = masked_curves;
        inputs
    }

    pub fn with_phonemes(mut self, phonemes: PhonemeAnchors) -> Self {
        self.phonemes = phonemes;
        self
    }

    pub fn with_masked_curves(mut self, masked_curves: HashMap<String, Vec<UMaskedRun>>) -> Self {
        self.masked_curves = masked_curves;
        self
    }

    /// `phoneme_notes`: each rendered phoneme's note index; `groups`: the phrases, as half-open phoneme ranges.
    pub fn with_phrases(mut self, phoneme_notes: Vec<i32>, groups: Vec<(usize, usize)>) -> Self {
        self.phrases = Some(PhraseLayout { phoneme_notes, groups, group_notes: OnceLock::new() });
        self
    }

    pub fn phrase_groups(&self) -> &[(usize, usize)] {
        self.phrases.as_ref().map_or(&[], |p| &p.groups)
    }

    /// Whether the notes of each phrase have been indexed yet; they are only built when a node needs them.
    pub fn is_phrase_index_built(&self) -> bool {
        self.phrases.as_ref().is_some_and(|p| p.group_notes.get().is_some())
    }

    fn group_notes<'s>(&'s self, layout: &'s PhraseLayout) -> &'s [Vec<i32>] {
        layout.group_notes.get_or_init(|| {
            layout.groups.iter().map(|&(start, end)| self.phrase_notes(&layout.phoneme_notes, start, end)).collect()
        })
    }

    // The musical notes of a phrase, including extension notes but not pitch-context neighbors.
    fn phrase_notes(&self, phoneme_notes: &[i32], start: usize, end: usize) -> Vec<i32> {
        let note = |i: i32| &self.notes[i as usize];
        let mut result = vec![phoneme_notes[start]];
        let mut last = phoneme_notes[end - 1];
        while note(last).next != -1 && note(note(last).next).extends != -1 {
            last = note(last).next;
        }
        while *result.last().unwrap() != last {
            result.push(note(*result.last().unwrap()).next);
        }
        let tail = *result.last().unwrap();
        let mut next = note(tail).next;
        while next != -1 && note(next).extends == tail {
            result.push(next);
            next = note(next).next;
        }
        result
    }
}

/// What nodes read while evaluating: a part's inputs, and for a phrase build its pitch and phrase.
#[derive(Clone, Copy)]
pub struct GraphContext<'a> {
    pub inputs: &'a GraphInputs,
    /// The phrase's pitch sources; `None` outside a phrase build.
    pub pitch: Option<&'a PhrasePitch>,
    active_phrase: Option<usize>,
}

impl<'a> GraphContext<'a> {
    pub fn new(inputs: &'a GraphInputs) -> Self {
        GraphContext { inputs, pitch: None, active_phrase: None }
    }

    pub fn with_pitch(mut self, pitch: &'a PhrasePitch) -> Self {
        self.pitch = Some(pitch);
        self
    }

    /// The context of the render phrase starting at phoneme `phrase_start`, which keeps its note count
    /// through the phrase's leading and trailing padding.
    pub fn for_phrase(mut self, phrase_start: usize) -> Self {
        let groups = self.inputs.phrase_groups();
        self.active_phrase = groups.binary_search_by_key(&phrase_start, |g| g.0).ok();
        self
    }

    pub fn axis(&self) -> &'a TimeAxis {
        &self.inputs.axis
    }

    pub fn part_position(&self) -> i32 {
        self.inputs.part_position
    }

    pub fn resolution(&self) -> i32 {
        self.inputs.resolution
    }

    pub fn phonemes(&self) -> &'a PhonemeAnchors {
        &self.inputs.phonemes
    }

    pub(crate) fn tick_ms(&self, tick: i32) -> f64 {
        self.inputs.axis.tick_pos_to_ms_pos((self.inputs.part_position + tick) as f64)
    }

    /// The note's index in its phrase and the phrase's note count, or (-1, 0). Per-phoneme evaluation passes
    /// the phoneme, whose owning note counts rather than its onset time (consonants can precede notes).
    pub fn phrase_note_at(&self, tick: i32, phoneme_index: Option<usize>) -> (i32, i32) {
        let Some(layout) = &self.inputs.phrases else {
            return (-1, 0);
        };
        let group_notes = self.inputs.group_notes(layout);
        let mut group = self.active_phrase;
        let mut note = self.note_at(tick).map_or(-1, |n| n.index);
        match phoneme_index.filter(|&p| p < layout.phoneme_notes.len()) {
            Some(p) => {
                note = layout.phoneme_notes[p];
                group = layout.groups.iter().position(|&(start, end)| p >= start && p < end);
            }
            None if group.is_none() && note >= 0 => {
                group = group_notes.iter().position(|notes| notes.contains(&note));
            }
            None => {}
        }
        let Some(group) = group else {
            return (-1, 0);
        };
        let notes = &group_notes[group];
        let index = notes.iter().position(|&n| n == note).map_or(-1, |i| i as i32);
        (index, notes.len() as i32)
    }

    /// A curve's value at a part-relative tick, exactly as the renderer reads it without a graph.
    pub fn sample_curve(&self, abbr: Option<&str>, tick: i32) -> f32 {
        let Some(abbr) = abbr else {
            return 0.0;
        };
        if let Some(curve) = self.inputs.curves.get(abbr) {
            return curve.sample(tick) as f32;
        }
        self.inputs.curve_defaults.get(abbr).map_or(0.0, |&y| y as f32)
    }

    /// A masked curve's value at a part-relative tick, if it has one there.
    pub fn try_sample_masked_curve(&self, abbr: Option<&str>, tick: i32) -> Option<f32> {
        let runs = self.inputs.masked_curves.get(abbr?)?;
        try_sample_runs(runs, tick as f64)
    }

    /// The note covering a part-relative tick, if any.
    pub fn note_at(&self, tick: i32) -> Option<&'a NoteSource> {
        let inputs = self.inputs;
        let order = &inputs.notes_by_position;
        let found = order.partition_point(|&i| inputs.notes[i].position <= tick).checked_sub(1)?;
        let note = &inputs.notes[order[found]];
        (tick < note.end).then_some(note)
    }
}
