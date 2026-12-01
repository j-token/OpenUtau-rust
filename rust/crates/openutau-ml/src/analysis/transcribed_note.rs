/// A note out of a MIDI extractor (C# `Analysis/TranscribedNote.cs`).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TranscribedNote {
    pub duration_seconds: f32,
    /// MIDI note number, fractional.
    pub score: f32,
    /// False for a rest.
    pub voiced: bool,
}

impl TranscribedNote {
    pub fn new(duration_seconds: f32, score: f32, voiced: bool) -> Self {
        Self { duration_seconds, score, voiced }
    }
}
