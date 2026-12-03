use std::sync::Arc;

use serde::{Deserialize, Serialize};

use super::{abbr, ExpressionTable, UExpressionDescriptor, UExpressionType, UNote, UOto};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UPhonemeOverride {
    pub index: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phoneme: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub offset: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preutter_delta: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub overlap_delta: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub attack_time_delta: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub release_time_delta: Option<f32>,
}

impl UPhonemeOverride {
    pub fn is_empty(&self) -> bool {
        self.phoneme.as_deref().is_none_or(|p| p.trim().is_empty())
            && self.offset.is_none()
            && self.preutter_delta.is_none()
            && self.overlap_delta.is_none()
            && self.attack_time_delta.is_none()
            && self.release_time_delta.is_none()
    }
}

/// Five-point volume envelope; x in ms relative to the phoneme position, y in percent.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct UEnvelope {
    pub data: [(f32, f32); 5],
}

impl Default for UEnvelope {
    fn default() -> Self {
        UEnvelope { data: [(0.0, 0.0), (0.0, 100.0), (0.0, 100.0), (0.0, 100.0), (0.0, 0.0)] }
    }
}

/// A phoneme produced by a phonemizer, with timing resolved against the voicebank.
#[derive(Clone, Debug)]
pub struct UPhoneme {
    pub raw_position: i32,
    pub raw_phoneme: String,
    pub index: i32,

    pub position: i32,
    pub phoneme: String,
    pub phoneme_mapped: String,
    pub envelope: UEnvelope,
    pub oto: Option<Arc<UOto>>,
    pub preutter: f64,
    pub overlap: f64,
    pub auto_preutter: f64,
    pub auto_overlap: f64,
    pub max_oto_preutter: f64,
    /// The preutter reaching back to the start of the sample file.
    pub max_file_preutter: f64,
    pub adjacent: bool,
    pub overlapped: bool,
    pub tail_intrude: f64,
    pub tail_overlap: f64,
    pub preutter_delta: Option<f64>,
    pub overlap_delta: Option<f64>,
    pub attack_time_delta: Option<f64>,
    pub release_time_delta: Option<f64>,
    pub crossfade: bool,

    /// Index of the owning note in the part's note list.
    pub parent: Option<usize>,
    pub duration: i32,
    pub position_ms: f64,
    pub end_ms: f64,
    pub prev: Option<usize>,
    pub next: Option<usize>,
    pub error: bool,
    pub error_message: Option<String>,
    pub(crate) duration_error: bool,
}

impl Default for UPhoneme {
    fn default() -> Self {
        UPhoneme {
            raw_position: 0,
            raw_phoneme: "a".into(),
            index: 0,
            position: 0,
            phoneme: String::new(),
            phoneme_mapped: String::new(),
            envelope: UEnvelope::default(),
            oto: None,
            preutter: 0.0,
            overlap: 0.0,
            auto_preutter: 0.0,
            auto_overlap: 0.0,
            max_oto_preutter: 0.0,
            max_file_preutter: 0.0,
            adjacent: false,
            overlapped: false,
            tail_intrude: 0.0,
            tail_overlap: 0.0,
            preutter_delta: None,
            overlap_delta: None,
            attack_time_delta: None,
            release_time_delta: None,
            crossfade: true,
            parent: None,
            duration: 0,
            position_ms: 0.0,
            end_ms: 0.0,
            prev: None,
            next: None,
            error: false,
            error_message: None,
            duration_error: false,
        }
    }
}

impl UPhoneme {
    pub fn end(&self) -> i32 {
        self.position + self.duration
    }

    pub fn duration_ms(&self) -> f64 {
        self.end_ms - self.position_ms
    }

    pub fn fade_in(&self) -> f64 {
        if !self.crossfade || !self.overlapped {
            5.0
        } else {
            self.overlap
        }
    }

    /// `next` is the following phoneme, if any.
    pub fn fade_out(&self, next: Option<&UPhoneme>) -> f64 {
        match next {
            Some(n) if n.crossfade && n.overlapped => self.tail_overlap,
            _ => 35.0,
        }
    }

    /// Value of an expression for this phoneme, and whether the note sets it explicitly.
    /// `note` must be the leading note (the one extended notes extend).
    pub fn get_expression(&self, table: &ExpressionTable, note: &UNote, abbr: &str) -> (f32, bool) {
        if let Some(exp) = note.phoneme_expressions.iter().find(|e| e.abbr == abbr && e.index == Some(self.index)) {
            if table.get(abbr).is_some() {
                return (exp.value, true);
            }
        }
        if let Some(exp) = note.phonemizer_expressions.iter().find(|e| e.abbr == abbr && e.index == Some(self.index)) {
            return (exp.value, false);
        }
        (table.get(abbr).map(|d| d.custom_default_value()).unwrap_or(0.0), false)
    }

    /// Sets or removes (`None`) an expression on the leading note.
    pub fn set_expression(&self, table: &ExpressionTable, note: &mut UNote, abbr: &str, value: Option<f32>) {
        let Some(descriptor) = table.get(abbr) else {
            return;
        };
        let index = self.index;
        match value {
            None => {
                let indexes = note.phoneme_indexes.clone();
                note.phoneme_expressions.retain(|e| {
                    let matches = e.abbr == abbr && e.index == Some(index);
                    let stale = e.index.is_some_and(|i| !indexes.contains(&i));
                    !(matches || stale)
                });
            }
            Some(value) => {
                if let Some(exp) = note.phoneme_expressions.iter_mut().find(|e| e.abbr == abbr && e.index == Some(index)) {
                    exp.value = descriptor.clamp_value(value);
                } else {
                    note.phoneme_expressions.push(super::UExpression::new(descriptor, Some(index), value));
                }
            }
        }
    }

    pub fn resampler_flags(&self, table: &ExpressionTable, note: &UNote) -> Vec<(String, Option<i32>, String)> {
        build_resampler_flags(table.descriptors_in_flag_order(), |abbr| self.get_expression(table, note, abbr).0)
    }

    pub fn voice_color(&self, table: &ExpressionTable, note: &UNote) -> Option<String> {
        self.option_value(table, note, abbr::CLR, table.voice_color.as_ref())
    }

    pub fn voice_color2(&self, table: &ExpressionTable, note: &UNote) -> Option<String> {
        self.option_value(table, note, abbr::CLRY, table.voice_color2.as_ref())
    }

    fn option_value(
        &self,
        table: &ExpressionTable,
        note: &UNote,
        abbr: &str,
        descriptor: Option<&UExpressionDescriptor>,
    ) -> Option<String> {
        let descriptor = descriptor?;
        let index = self.get_expression(table, note, abbr).0 as i32;
        descriptor.option_list().get(usize::try_from(index).ok()?).cloned()
    }
}

/// Resampler flags `(flag, value, abbr)` of the given expressions.
pub fn build_resampler_flags<'a>(
    expressions: impl IntoIterator<Item = &'a UExpressionDescriptor>,
    get_value: impl Fn(&str) -> f32,
) -> Vec<(String, Option<i32>, String)> {
    let mut flags = Vec::new();
    for descriptor in expressions {
        match descriptor.kind {
            UExpressionType::Numerical if !descriptor.flag().is_empty() => {
                let value = get_value(&descriptor.abbr) as i32;
                if descriptor.skip_output_if_default && value == descriptor.default_value as i32 {
                    continue;
                }
                flags.push((descriptor.flag().to_string(), Some(value), descriptor.abbr.clone()));
            }
            UExpressionType::Options if descriptor.is_flag => {
                let value = get_value(&descriptor.abbr) as i32;
                if let Some(option) = descriptor.option_list().get(value.max(0) as usize) {
                    flags.push((option.clone(), None, descriptor.abbr.clone()));
                }
            }
            _ => {}
        }
    }
    flags
}
