/// A pitch source a `pitch_input` node reads, in cents.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PitchSource {
    /// Notes and pitch bends, absolute: the note pitch included, vibrato not.
    PitchBend,
    /// Vibrato alone, relative to the pitch bend.
    Vibrato,
    /// The classic MOD+ contribution alone.
    ModPlus,
    /// Each note's tone and tuning as a step, without bends or vibrato.
    Notes,
}

impl PitchSource {
    pub fn parse(text: Option<&str>) -> Option<PitchSource> {
        match text {
            None | Some("") | Some("pitch_bend") => Some(PitchSource::PitchBend),
            Some("vibrato") => Some(PitchSource::Vibrato),
            Some("mod_plus") => Some(PitchSource::ModPlus),
            Some("notes") => Some(PitchSource::Notes),
            Some(_) => None,
        }
    }
}

/// A phrase's pitch sources on its 5-tick grid. Pitch is computed per phrase, so it can only be read on the
/// phrase grid, by curve and pitch outputs.
#[derive(Clone, Debug, Default)]
pub struct PhrasePitch {
    start: i32,
    interval: i32,
    pitch_bend: Vec<f32>,
    vibrato: Vec<f32>,
    mod_plus: Vec<f32>,
    notes: Vec<f32>,
}

impl PhrasePitch {
    /// `notes` is each note's tone and tuning as a step, without bends or vibrato.
    pub fn new(
        start: i32,
        interval: i32,
        pitch_bend: Vec<f32>,
        vibrato: Vec<f32>,
        mod_plus: Vec<f32>,
        notes: Vec<f32>,
    ) -> Self {
        PhrasePitch { start, interval, pitch_bend, vibrato, mod_plus, notes }
    }

    /// A source at a part-relative tick; exact on the grid, linear between, held beyond the phrase.
    pub fn sample(&self, source: PitchSource, tick: i32) -> f32 {
        let values = match source {
            PitchSource::PitchBend => &self.pitch_bend,
            PitchSource::Vibrato => &self.vibrato,
            PitchSource::ModPlus => &self.mod_plus,
            PitchSource::Notes => &self.notes,
        };
        let Some(&last) = values.last() else {
            return 0.0;
        };
        let offset = tick - self.start;
        if offset <= 0 {
            return values[0];
        }
        let i = offset / self.interval;
        if i as usize >= values.len() - 1 {
            return last;
        }
        let rest = offset - i * self.interval;
        let i = i as usize;
        if rest == 0 {
            values[i]
        } else {
            values[i] + (values[i + 1] - values[i]) * rest as f32 / self.interval as f32
        }
    }
}
