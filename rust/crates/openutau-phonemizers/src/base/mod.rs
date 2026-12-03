//! Shared phonemizer bases from `OpenUtau.Plugin.Builtin` and `OpenUtau.Core`.
//!
//! C# inheritance is modelled as a trait whose default methods are the base class's virtual methods,
//! implemented by the concrete phonemizer that embeds the base state and exposes it through
//! `base()`/`base_mut()`. A thin wrapper struct implements `api::Phonemizer`. A C# override that calls
//! `base.Method()` calls the matching `default_*` free function instead.

pub mod chinese;
pub mod korean;
pub mod machine_learning;
pub mod phoneme_based;
pub mod syllable_based;

use std::sync::Arc;

use openutau_core::api::{Note, PhonemeAttributes, PhonemizerContext};
use openutau_core::ustx::{SingerRef, UOto};

/// `note.phonemeAttributes?.FirstOrDefault(attr => attr.index == index) ?? default`.
pub fn attr_at(note: &Note, index: i32) -> PhonemeAttributes {
    note.phoneme_attributes.iter().find(|a| a.index == index).cloned().unwrap_or_default()
}

/// `note.phonemeAttributes?.FirstOrDefault() ?? default`.
pub fn first_attr(note: &Note) -> PhonemeAttributes {
    note.phoneme_attributes.first().cloned().unwrap_or_default()
}

/// C# string concatenation of an `int?`: empty for null.
pub fn alt_suffix(alt: Option<i32>) -> String {
    alt.map(|a| a.to_string()).unwrap_or_default()
}

/// `singer.TryGetMappedOto(alias, tone, color, out oto)`.
pub fn mapped_oto(singer: &SingerRef, alias: &str, tone: i32, color: &str) -> Option<Arc<UOto>> {
    singer.try_get_mapped_oto(alias, tone, Some(color))
}

/// Voice color, tone shift and alternate of a phoneme, with the track defaults filled in.
pub struct ResolvedAttributes {
    pub color: String,
    pub shift: i32,
    pub alt: Option<i32>,
}

pub fn resolve_attributes(attr: &PhonemeAttributes, ctx: &PhonemizerContext) -> ResolvedAttributes {
    ResolvedAttributes {
        color: attr.voice_color.clone().unwrap_or_else(|| ctx.parent_voice_color()),
        shift: attr.tone_shift.unwrap_or_else(|| ctx.parent_tone_shift()),
        alt: attr.alternate.or_else(|| ctx.parent_alternate()),
    }
}

/// The `checkOtoUntilHit` helper shared by the Japanese phonemizers: tries `test + alt`, then `test`,
/// for every candidate, and prefers the first hit whose voice color matches.
pub fn check_oto_until_hit<S: AsRef<str>>(
    singer: &SingerRef,
    tests: &[S],
    note: &Note,
    attr: &PhonemeAttributes,
    ctx: &PhonemizerContext,
) -> Option<Arc<UOto>> {
    let resolved = resolve_attributes(attr, ctx);
    let otos = candidate_otos(singer, tests, note.tone + resolved.shift, &resolved.color, resolved.alt);
    otos.iter().find(|o| o.is_color_match(&resolved.color)).or(otos.first()).cloned()
}

pub fn candidate_otos<S: AsRef<str>>(
    singer: &SingerRef,
    tests: &[S],
    tone: i32,
    color: &str,
    alt: Option<i32>,
) -> Vec<Arc<UOto>> {
    let alt = alt_suffix(alt);
    tests
        .iter()
        .filter_map(|test| {
            let test = test.as_ref();
            mapped_oto(singer, &format!("{test}{alt}"), tone, color).or_else(|| mapped_oto(singer, test, tone, color))
        })
        .collect()
}

pub fn is_loaded(singer: &Option<SingerRef>) -> bool {
    singer.as_ref().is_some_and(|s| s.loaded())
}
