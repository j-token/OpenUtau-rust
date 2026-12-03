use serde::{Deserialize, Deserializer, Serialize};

use super::{UExpression, UPhonemeOverride};
use crate::util::{music_math, TimeAxis};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum PitchPointShape {
    /// SineInOut
    #[default]
    #[serde(rename = "io")]
    Io,
    /// Linear
    #[serde(rename = "l")]
    L,
    /// SineIn
    #[serde(rename = "i")]
    I,
    /// SineOut
    #[serde(rename = "o")]
    O,
    /// Spline
    #[serde(rename = "sp")]
    Sp,
}

#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct PitchPoint {
    /// Position relative to the beginning of the note in milliseconds.
    pub x: f32,
    /// Pitch relative to the tone of the note in 0.1 semitones.
    pub y: f32,
    pub shape: PitchPointShape,
}

impl PitchPoint {
    pub fn new(x: f32, y: f32, shape: PitchPointShape) -> Self {
        PitchPoint { x, y, shape }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UPitch {
    pub data: Vec<PitchPoint>,
    pub snap_first: bool,
}

impl Default for UPitch {
    fn default() -> Self {
        UPitch { data: Vec::new(), snap_first: true }
    }
}

impl UPitch {
    /// Inserts keeping points sorted by x, after any existing point with equal x
    /// (`List.Sort` in the original is unstable, but appends then sorts; ties keep insertion order in practice).
    pub fn add_point(&mut self, point: PitchPoint) {
        self.data.push(point);
        self.data.sort_by(|a, b| a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal));
    }

    /// Pitch offset in cents at a part-relative tick, if the note's pitch points cover it.
    pub fn sample(&self, time_axis: &TimeAxis, part_position: i32, note_position_ms: f64, tick: f64) -> Option<f64> {
        let point_tick = |p: &PitchPoint| time_axis.ms_pos_to_tick_pos(note_position_ms + p.x as f64) - part_position;
        for pair in self.data.windows(2) {
            let (p1, p2) = (&pair[0], &pair[1]);
            let t1 = point_tick(p1) as f64;
            let t2 = point_tick(p2) as f64;
            if t1 <= tick && tick <= t2 {
                return Some(music_math::interpolate_shape(t1, t2, p1.y as f64, p2.y as f64, tick, p1.shape) * 10.0);
            }
        }
        let first = self.data.first()?;
        if tick < point_tick(first) as f64 {
            return Some(first.y as f64 * 10.0);
        }
        let last = self.data.last()?;
        if tick > point_tick(last) as f64 {
            return Some(last.y as f64 * 10.0);
        }
        None
    }
}

/// Vibrato parameters. Setters clamp exactly like the original properties.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct UVibrato {
    /// Percentage of note length.
    length: f32,
    /// Period in milliseconds.
    period: f32,
    /// Depth in cents.
    depth: f32,
    /// Fade-in percentage of vibrato length.
    #[serde(rename = "in")]
    fade_in: f32,
    /// Fade-out percentage of vibrato length.
    #[serde(rename = "out")]
    fade_out: f32,
    /// Shift percentage of period length.
    shift: f32,
    drift: f32,
    vol_link: f32,
}

impl Default for UVibrato {
    fn default() -> Self {
        let preset = crate::util::note_presets::current().default_vibrato.clone();
        UVibrato {
            length: 0.0,
            period: preset.vibrato_period,
            depth: preset.vibrato_depth,
            fade_in: preset.vibrato_in,
            fade_out: preset.vibrato_out,
            shift: preset.vibrato_shift,
            drift: preset.vibrato_drift,
            vol_link: preset.vibrato_vol_link,
        }
    }
}

impl<'de> Deserialize<'de> for UVibrato {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize, Default)]
        #[serde(default)]
        struct Raw {
            length: Option<f32>,
            period: Option<f32>,
            depth: Option<f32>,
            #[serde(rename = "in")]
            fade_in: Option<f32>,
            #[serde(rename = "out")]
            fade_out: Option<f32>,
            shift: Option<f32>,
            drift: Option<f32>,
            vol_link: Option<f32>,
        }
        let raw = Raw::deserialize(deserializer)?;
        // Setters run in field order like YamlDotNet does, so in/out interplay matches.
        let mut v = UVibrato::default();
        if let Some(x) = raw.length {
            v.set_length(x);
        }
        if let Some(x) = raw.period {
            v.set_period(x);
        }
        if let Some(x) = raw.depth {
            v.set_depth(x);
        }
        if let Some(x) = raw.fade_in {
            v.set_in(x);
        }
        if let Some(x) = raw.fade_out {
            v.set_out(x);
        }
        if let Some(x) = raw.shift {
            v.set_shift(x);
        }
        if let Some(x) = raw.drift {
            v.set_drift(x);
        }
        if let Some(x) = raw.vol_link {
            v.set_vol_link(x);
        }
        Ok(v)
    }
}

impl UVibrato {
    pub fn length(&self) -> f32 {
        self.length
    }
    pub fn period(&self) -> f32 {
        self.period
    }
    pub fn depth(&self) -> f32 {
        self.depth
    }
    pub fn fade_in(&self) -> f32 {
        self.fade_in
    }
    pub fn fade_out(&self) -> f32 {
        self.fade_out
    }
    pub fn shift(&self) -> f32 {
        self.shift
    }
    pub fn drift(&self) -> f32 {
        self.drift
    }
    pub fn vol_link(&self) -> f32 {
        self.vol_link
    }

    pub fn set_length(&mut self, value: f32) {
        self.length = value.clamp(0.0, 100.0);
    }
    pub fn set_period(&mut self, value: f32) {
        self.period = value.clamp(5.0, 500.0);
    }
    pub fn set_depth(&mut self, value: f32) {
        self.depth = value.clamp(5.0, 200.0);
    }
    pub fn set_in(&mut self, value: f32) {
        self.fade_in = value.clamp(0.0, 100.0);
        self.fade_out = self.fade_out.min(100.0 - self.fade_in);
    }
    pub fn set_out(&mut self, value: f32) {
        self.fade_out = value.clamp(0.0, 100.0);
        self.fade_in = self.fade_in.min(100.0 - self.fade_out);
    }
    pub fn set_shift(&mut self, value: f32) {
        self.shift = value.clamp(0.0, 100.0);
    }
    pub fn set_drift(&mut self, value: f32) {
        self.drift = value.clamp(-100.0, 100.0);
    }
    pub fn set_vol_link(&mut self, value: f32) {
        self.vol_link = value.clamp(-100.0, 100.0);
    }

    pub fn normalized_start(&self) -> f32 {
        1.0 - self.length / 100.0
    }

    /// Returns `(tick, tone)` of a normalized position on the vibrato curve.
    pub fn evaluate(&self, n_pos: f32, n_period: f32, note: &UNote) -> (f32, f32) {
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
        (note.position as f32 + note.duration as f32 * n_pos, note.adjusted_tone() + y / 100.0)
    }

    pub fn evaluate_volume(&self, n_pos: f32, n_period: f32) -> f32 {
        let n_start = self.normalized_start();
        let n_in = self.length / 100.0 * self.fade_in / 100.0;
        let n_in_pos = n_start + n_in;
        let n_out = self.length / 100.0 * self.fade_out / 100.0;
        let n_out_pos = 1.0 - n_out;
        let mut shift = self.shift;
        let mut vol_link = self.vol_link;
        if vol_link < 0.0 {
            shift += 50.0;
            if shift > 100.0 {
                shift -= 100.0;
            }
            vol_link = -vol_link;
        }
        let t = (n_pos - n_start) / n_period + shift / 100.0;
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

    pub fn envelope_start(&self, note: &UNote) -> (f32, f32) {
        (note.position as f32 + note.duration as f32 * self.normalized_start(), note.tone as f32 - 3.0)
    }

    pub fn envelope_fade_in(&self, note: &UNote) -> (f32, f32) {
        (
            note.position as f32 + note.duration as f32 * (self.normalized_start() + self.length / 100.0 * self.fade_in / 100.0),
            note.tone as f32 - 3.0 + self.depth / 50.0,
        )
    }

    pub fn envelope_fade_out(&self, note: &UNote) -> (f32, f32) {
        (
            note.position as f32 + note.duration as f32 * (1.0 - self.length / 100.0 * self.fade_out / 100.0),
            note.tone as f32 - 3.0 + self.depth / 50.0,
        )
    }

    pub fn envelope_end(&self, note: &UNote) -> (f32, f32) {
        ((note.position + note.duration) as f32, note.tone as f32 - 3.0)
    }

    pub fn toggle(&self, note: &UNote) -> (f32, f32) {
        ((note.position + note.duration) as f32, note.tone as f32 - 1.5)
    }

    /// Returns the start and end points of one period handle.
    pub fn period_start_end(&self, time_axis: &TimeAxis, note: &UNote) -> ((f32, f32), (f32, f32)) {
        let period_tick = time_axis.ticks_between_ms_pos(note.position_ms, note.position_ms + self.period as f64) as f32;
        let shift_tick = period_tick * self.shift / 100.0;
        let x = note.position as f32 + note.duration as f32 * self.normalized_start() + shift_tick;
        let y = note.tone as f32 - 3.5;
        ((x, y), (x + period_tick, y))
    }

    pub fn tone_to_depth(&self, note: &UNote, tone: f32) -> f32 {
        (tone - (note.tone as f32 - 3.0)) * 50.0
    }
}

/// Stable identity of a note within a session. Not serialized.
pub type NoteId = u64;

pub fn next_note_id() -> NoteId {
    use std::sync::atomic::{AtomicU64, Ordering};
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn default_lyric() -> String {
    crate::util::note_presets::current().default_lyric.clone()
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct UNote {
    /// Position in ticks, relative to the beginning of the part.
    pub position: i32,
    pub duration: i32,
    pub tone: i32,
    pub lyric: String,
    pub pitch: UPitch,
    pub vibrato: UVibrato,
    pub tuning: i32,
    #[serde(rename = "phonemizer", skip_serializing_if = "Option::is_none")]
    pub phonemizer_override: Option<String>,
    pub phoneme_expressions: Vec<UExpression>,
    pub phoneme_overrides: Vec<UPhonemeOverride>,

    #[serde(skip)]
    pub id: NoteId,
    #[serde(skip)]
    pub position_ms: f64,
    #[serde(skip)]
    pub end_ms: f64,
    /// Indexes into the owning part's note list, rebuilt on validate.
    #[serde(skip)]
    pub prev: Option<usize>,
    #[serde(skip)]
    pub next: Option<usize>,
    #[serde(skip)]
    pub extends: Option<usize>,
    #[serde(skip)]
    pub extended_duration: i32,
    #[serde(skip)]
    pub error: bool,
    #[serde(skip)]
    pub overlap_error: bool,
    #[serde(skip)]
    pub phonemizer_expressions: Vec<UExpression>,
    #[serde(skip)]
    pub phoneme_indexes: Vec<i32>,
}

impl Default for UNote {
    fn default() -> Self {
        UNote {
            position: 0,
            duration: 0,
            tone: 0,
            lyric: default_lyric(),
            pitch: UPitch::default(),
            vibrato: UVibrato::default(),
            tuning: 0,
            phonemizer_override: None,
            phoneme_expressions: Vec::new(),
            phoneme_overrides: Vec::new(),
            id: next_note_id(),
            position_ms: 0.0,
            end_ms: 0.0,
            prev: None,
            next: None,
            extends: None,
            extended_duration: 0,
            error: false,
            overlap_error: false,
            phonemizer_expressions: Vec::new(),
            phoneme_indexes: Vec::new(),
        }
    }
}

impl UNote {
    pub fn end(&self) -> i32 {
        self.position + self.duration
    }

    pub fn adjusted_tone(&self) -> f32 {
        self.tone as f32 + self.tuning as f32 / 100.0
    }

    pub fn duration_ms(&self) -> f64 {
        self.end_ms - self.position_ms
    }

    pub fn extended_end(&self) -> i32 {
        self.position + self.extended_duration
    }

    pub fn left_bound(&self) -> i32 {
        self.position
    }

    pub fn right_bound(&self) -> i32 {
        self.position + self.duration
    }

    /// The phoneme override at `index`, created when missing.
    pub fn phoneme_override_mut(&mut self, index: i32) -> &mut UPhonemeOverride {
        if let Some(pos) = self.phoneme_overrides.iter().position(|o| o.index == index) {
            return &mut self.phoneme_overrides[pos];
        }
        self.phoneme_overrides.push(UPhonemeOverride { index, ..Default::default() });
        self.phoneme_overrides.last_mut().unwrap()
    }

    /// A copy with a new identity, as `UNote.Clone()` creates a distinct object.
    pub fn duplicate(&self) -> UNote {
        UNote {
            id: next_note_id(),
            prev: None,
            next: None,
            extends: None,
            error: false,
            overlap_error: false,
            phonemizer_expressions: Vec::new(),
            ..self.clone()
        }
    }

    pub fn sort_key(&self) -> (i32, NoteId) {
        (self.position, self.id)
    }
}

impl std::fmt::Display for UNote {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "\"{}\" Pos:{} Dur:{} Tone:{}", self.lyric, self.position, self.duration, self.tone)?;
        if self.error {
            write!(f, " Error")?;
        }
        Ok(())
    }
}
