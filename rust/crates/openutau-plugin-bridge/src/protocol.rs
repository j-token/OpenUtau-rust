//! Wire types of the host protocol. Field names match `dotnet/OpenUtau.PluginHost/Protocol.cs`.

use openutau_core::api::{Note, Phoneme, PhonemeAttributes, PhonemeExpression, PhonemizerContext};
use openutau_core::ustx::{ExpressionTable, SingerRef, UExpressionDescriptor, UExpressionType};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Deserialize)]
pub struct FactoryInfo {
    pub id: String,
    pub name: String,
    pub tag: String,
    pub author: Option<String>,
    pub language: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateResult {
    pub legacy_mapping: bool,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SingerDescriptor {
    pub id: String,
    pub location: String,
    pub base_path: String,
    pub singer_type: String,
}

impl SingerDescriptor {
    pub fn of(singer: &SingerRef) -> Self {
        SingerDescriptor {
            id: singer.id(),
            location: singer.location(),
            base_path: singer.base_path(),
            singer_type: singer.singer_type().name().to_string(),
        }
    }
}

#[derive(Serialize)]
struct TempoWire {
    position: i32,
    bpm: f64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct TimeSignatureWire {
    bar_position: i32,
    beat_per_bar: i32,
    beat_unit: i32,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Timing {
    tempos: Vec<TempoWire>,
    time_signatures: Vec<TimeSignatureWire>,
}

impl Timing {
    /// Recovers the project's tempos and time signatures from the axis. Tempo segments start at
    /// every time signature change too, so their positions find all time signatures.
    pub fn of(ctx: &PhonemizerContext) -> Self {
        let tempos = ctx.time_axis.tempos_between_ticks(0, i32::MAX);
        let mut time_signatures: Vec<TimeSignatureWire> = Vec::new();
        for tempo in &tempos {
            let sig = ctx.time_axis.time_signature_at_tick(tempo.position);
            if time_signatures.last().is_some_and(|last| last.bar_position == sig.bar_position) {
                continue;
            }
            time_signatures.push(TimeSignatureWire {
                bar_position: sig.bar_position,
                beat_per_bar: sig.beat_per_bar,
                beat_unit: sig.beat_unit,
            });
        }
        Timing {
            tempos: tempos.iter().map(|t| TempoWire { position: t.position, bpm: t.bpm }).collect(),
            time_signatures,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ExpressionDescriptorWire<'a> {
    name: &'a str,
    abbr: &'a str,
    #[serde(rename = "type")]
    kind: &'static str,
    min: f32,
    max: f32,
    default_value: f32,
    custom_default_value: Option<f32>,
    is_flag: bool,
    flag: Option<&'a str>,
    options: Option<&'a [String]>,
    skip_output_if_default: bool,
}

impl<'a> From<&'a UExpressionDescriptor> for ExpressionDescriptorWire<'a> {
    fn from(d: &'a UExpressionDescriptor) -> Self {
        ExpressionDescriptorWire {
            name: &d.name,
            abbr: &d.abbr,
            kind: match d.kind {
                UExpressionType::Numerical => "Numerical",
                UExpressionType::Options => "Options",
                UExpressionType::Curve => "Curve",
                UExpressionType::MaskedCurve => "MaskedCurve",
            },
            min: d.min,
            max: d.max,
            default_value: d.default_value,
            custom_default_value: d.custom_default_value_override,
            is_flag: d.is_flag,
            flag: d.flag.as_deref(),
            options: d.options.as_deref(),
            skip_output_if_default: d.skip_output_if_default,
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExpressionTableWire<'a> {
    project: Vec<ExpressionDescriptorWire<'a>>,
    track: Vec<ExpressionDescriptorWire<'a>>,
    voice_color: Option<ExpressionDescriptorWire<'a>>,
    voice_color2: Option<ExpressionDescriptorWire<'a>>,
}

impl<'a> From<&'a ExpressionTable> for ExpressionTableWire<'a> {
    fn from(table: &'a ExpressionTable) -> Self {
        ExpressionTableWire {
            project: table.project.values().map(Into::into).collect(),
            track: table.track.iter().map(Into::into).collect(),
            voice_color: table.voice_color.as_ref().map(Into::into),
            voice_color2: table.voice_color2.as_ref().map(Into::into),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PhonemeAttributesWire<'a> {
    index: i32,
    consonant_stretch_ratio: Option<f64>,
    tone_shift: Option<i32>,
    alternate: Option<i32>,
    voice_color: Option<&'a str>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NoteWire<'a> {
    lyric: &'a str,
    phonetic_hint: Option<&'a str>,
    tone: i32,
    position: i32,
    duration: i32,
    phoneme_attributes: Vec<PhonemeAttributesWire<'a>>,
}

impl<'a> From<&'a Note> for NoteWire<'a> {
    fn from(note: &'a Note) -> Self {
        NoteWire {
            lyric: &note.lyric,
            phonetic_hint: note.phonetic_hint.as_deref(),
            tone: note.tone,
            position: note.position,
            duration: note.duration,
            phoneme_attributes: note.phoneme_attributes.iter().map(PhonemeAttributesWire::from).collect(),
        }
    }
}

impl<'a> From<&'a PhonemeAttributes> for PhonemeAttributesWire<'a> {
    fn from(a: &'a PhonemeAttributes) -> Self {
        PhonemeAttributesWire {
            index: a.index,
            consonant_stretch_ratio: a.consonant_stretch_ratio,
            tone_shift: a.tone_shift,
            alternate: a.alternate,
            voice_color: a.voice_color.as_deref(),
        }
    }
}

pub fn notes_wire(notes: &[Note]) -> Vec<NoteWire<'_>> {
    notes.iter().map(Into::into).collect()
}

#[derive(Deserialize)]
struct PhonemeExpressionWire {
    abbr: String,
    value: f32,
}

#[derive(Deserialize)]
struct PhonemeWire {
    index: Option<i32>,
    phoneme: String,
    position: i32,
    error: Option<String>,
    #[serde(default)]
    expressions: Vec<PhonemeExpressionWire>,
}

#[derive(Deserialize)]
pub struct ProcessResultWire {
    phonemes: Vec<PhonemeWire>,
}

impl ProcessResultWire {
    pub fn into_phonemes(self) -> Vec<Phoneme> {
        self.phonemes
            .into_iter()
            .map(|p| Phoneme {
                index: p.index,
                phoneme: p.phoneme,
                position: p.position,
                error: p.error,
                expressions: p
                    .expressions
                    .into_iter()
                    .map(|e| PhonemeExpression { abbr: e.abbr, value: e.value })
                    .collect(),
            })
            .collect()
    }
}
