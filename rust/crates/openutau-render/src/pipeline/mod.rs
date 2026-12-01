//! Snapshot and phrase-build inputs (C# `Pipeline/*`).

pub mod identities;
pub mod source;

pub use identities::{DocRevision, ImpactKind, ImpactSet};
pub use source::{CurveSource, NoteSource, PhonemeSource, PhraseSource, VibratoSource};
