//! The parts of `OpenUtau.Core.Voicevox.VoicevoxUtils` that phonemizers use.

/// `VoicevoxUtils.phoneme_List.paus`: the pause lyrics, all of which become `R`.
pub(crate) fn pause_symbol(lyric: &str) -> Option<&'static str> {
    matches!(lyric, "R" | "pau" | "AP" | "SP").then_some("R")
}
