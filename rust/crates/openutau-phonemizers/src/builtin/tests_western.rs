//! Ports of the `OpenUtau.Test/Plugins` tests of the European, English and English-to-Japanese
//! phonemizers, plus smoke tests for the ones without C# tests.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use openutau_core::api::{Note, Phoneme, Phonemizer, PhonemizerContext};
use openutau_core::ustx::MissingSinger;

use super::arpasing_plus::ArpasingPlusPhonemizer;
use super::english_cpv::english_cpv_phonemizer;
use super::english_vccv::EnglishVccvPhonemizer;
use super::french::FrenchCmuSphinx;
use super::german::{german_vccv_phonemizer, GermanDiphone};
use super::{french, french_cvvc, italian, polish, portuguese, russian, spanish, spanish_vccv};
use crate::base::phoneme_based::PhonemeBasedPhonemizer;
use crate::test_support::{multi_phoneme_notes, same_phoneme_params, single_phoneme_notes, test_context, NoteParams, TestSinger};

/// A fresh plugin folder per run: like the C# tests, YAML-based phonemizers write and read their template there.
struct PluginDir(PathBuf);

impl PluginDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        PluginDir(std::env::temp_dir().join(format!("openutau-ph-western-{}-{id}", std::process::id())))
    }
}

impl Drop for PluginDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run_phonemes(phonemizer: &mut dyn Phonemizer, singer_name: &str, groups: &[Vec<Note>]) -> Vec<Phoneme> {
    let plugin_dir = PluginDir::new();
    let singer = TestSinger::load(singer_name);
    let ctx = PhonemizerContext { plugin_dir: plugin_dir.0.clone(), ..test_context(&singer) };
    phonemizer.set_singer(Some(singer)).unwrap();
    phonemizer.set_up(groups, &ctx).unwrap();
    let mut phonemes = Vec::new();
    for i in 0..groups.len() {
        let prev = (i > 0).then(|| &groups[i - 1][0]);
        let next = groups.get(i + 1).map(|g| &g[0]);
        let prevs: &[Note] = if i > 0 { &groups[i - 1] } else { &[] };
        let result = phonemizer.process(&groups[i], prev, next, prev, next, prevs, &ctx).unwrap();
        phonemes.extend(result.phonemes);
    }
    phonemes
}

fn run(phonemizer: &mut dyn Phonemizer, singer_name: &str, groups: &[Vec<Note>]) -> Vec<String> {
    run_phonemes(phonemizer, singer_name, groups).into_iter().map(|p| p.phoneme).collect()
}

fn assert_lyrics(phonemizer: &mut dyn Phonemizer, singer: &str, lyrics: &[&str], tones: &[&str], expected: &[&str]) {
    let colors = vec![""; lyrics.len()];
    let groups = single_phoneme_notes(lyrics, tones, &colors);
    assert_eq!(run(phonemizer, singer, &groups), expected, "lyrics {lyrics:?}");
}

fn assert_notes(phonemizer: &mut dyn Phonemizer, singer: &str, inputs: &[NoteParams], expected: &[&str]) {
    let groups = multi_phoneme_notes(inputs);
    let lyrics: Vec<&str> = inputs.iter().map(|i| i.lyric).collect();
    assert_eq!(run(phonemizer, singer, &groups), expected, "lyrics {lyrics:?}");
}

fn hint_note(lyric: &'static str, hint: &'static str, tone: &'static str) -> NoteParams {
    NoteParams { lyric, hint: Some(hint), tone, phonemes: same_phoneme_params(4, 0, 0, "") }
}

fn shifted_note(lyric: &'static str, tone: &'static str, shifts: &[i32]) -> NoteParams {
    NoteParams { lyric, hint: Some(""), tone, phonemes: shifts.iter().map(|&shift| (shift, 0, "")).collect() }
}

fn german_diphone() -> PhonemeBasedPhonemizer<GermanDiphone> {
    PhonemeBasedPhonemizer::new(GermanDiphone)
}

#[test]
fn de_diphone_phonemize() {
    let cases: [(&[&str], &[&str], &[&str]); 3] = [
        (
            &["guten", "Tag"],
            &["C4", "C4"],
            &["- g_C4", "g uw_C4", "uw t_C4", "t ax_C4", "ax n_C4", "n t", "t aa_C4", "aa k_C4", "k -_C4"],
        ),
        (
            &["guten", "+", "Tag"],
            &["F3", "F4", "C4"],
            &["- g_F3", "g uw_F3", "uw t_F4", "t ax_F4", "ax n_F4", "n t", "t aa_C4", "aa k_C4", "k -_C4"],
        ),
        (
            &["Mond", "+", "+", "+", "Licht", "+"],
            &["F4", "C4", "F4", "F4", "C4", "F4"],
            &["- m_F4", "m ooh_F4", "ooh n_F4", "n t", "t l", "l ih_C4", "ih cc_F4", "cc t", "t -_F4"],
        ),
    ];
    for (lyrics, tones, expected) in cases {
        assert_lyrics(&mut german_diphone(), "de_diphone", lyrics, tones, expected);
    }
}

#[test]
fn de_diphone_tone_shift() {
    let inputs = [shifted_note("hi", "C4", &[0, 12, 0])];

    assert_notes(&mut german_diphone(), "de_diphone", &inputs, &["- hh_C4", "hh ay_F4", "ay -_C4"]);
}

#[test]
fn de_diphone_hints() {
    let expected = ["- ts_C4", "ts uw_C4", "uw k_C4", "k -_C4"];
    for (lyric, hint) in [("Zug", ""), ("asdfjkl", "ts uw k"), ("", "ts uw k")] {
        assert_notes(&mut german_diphone(), "de_diphone", &[hint_note(lyric, hint, "C4")], &expected);
    }
}

#[test]
fn de_vccv_phonemize() {
    let cases: [(&[&str], &[&str], &[&str]); 3] = [
        (&["guten", "Tag"], &["A2", "A2"], &["- guA2", "u tA2", "t@A2", "@n", "ntA2", "taA2", "akA2"]),
        (&["guten", "+", "Tag"], &["D3", "G3", "D3"], &["- guD3", "u tD3", "t@G3", "@nG3", "ntG3", "taD3", "akD3"]),
        (
            &["Mond", "+", "+", "+", "Licht", "+"],
            &["G3", "D3", "G3", "G3", "D3", "G3"],
            &["- moG3", "onG3", "nt -G3", "t lG3", "lID3", "ICD3", "Ct -G3"],
        ),
    ];
    for (lyrics, tones, expected) in cases {
        assert_lyrics(&mut german_vccv_phonemizer(), "de_vccv", lyrics, tones, expected);
    }
}

#[test]
fn de_vccv_tone_shift() {
    let inputs = [shifted_note("hi", "A2", &[0, 12])];

    assert_notes(&mut german_vccv_phonemizer(), "de_vccv", &inputs, &["- haA2", "aIG3"]);
}

#[test]
fn de_vccv_hints() {
    for (lyric, hint) in [("Zug", ""), ("asdfjkl", "ts u k"), ("", "ts u k")] {
        assert_notes(&mut german_vccv_phonemizer(), "de_vccv", &[hint_note(lyric, hint, "C4")], &["- tsuG3", "ukG3"]);
    }
}

fn en_vccv() -> EnglishVccvPhonemizer {
    EnglishVccvPhonemizer::default()
}

#[test]
fn en_vccv_phonemize() {
    let expected = ["-te", "es-", "st", "w3", "3d-", "dz-"];

    assert_lyrics(&mut en_vccv(), "en_vccv", &["test", "words"], &["C4", "C4"], &expected);
}

#[test]
fn en_vccv_tone_shift() {
    let inputs = [shifted_note("hi", "C4", &[0, 12])];

    assert_notes(&mut en_vccv(), "en_vccv", &inputs, &["-hI", "I-_H"]);
}

#[test]
fn en_vccv_hints() {
    let cases: [(&str, &str, &[&str]); 4] = [
        ("read", "", &["-re", "ed-"]),
        ("read", "r E d", &["-rE", "Ed-"]),
        ("asdfjkl", "r E d", &["-rE", "Ed-"]),
        ("", "r E d", &["-rE", "Ed-"]),
    ];
    for (lyric, hint, expected) in cases {
        assert_notes(&mut en_vccv(), "en_vccv", &[hint_note(lyric, hint, "C4")], expected);
    }
}

fn convel_vels(lyrics: &[&str], durations: &[i32]) -> Vec<f32> {
    let mut position = 240;
    let groups: Vec<Vec<Note>> = lyrics
        .iter()
        .zip(durations)
        .map(|(lyric, &duration)| {
            let note = Note { lyric: lyric.to_string(), tone: 60, position, duration, ..Default::default() };
            position += duration;
            vec![note]
        })
        .collect();
    run_phonemes(&mut en_vccv(), "en_vccv", &groups)
        .iter()
        .map(|p| p.expressions.iter().find(|e| e.abbr == "vel").map_or(-1.0, |e| e.value))
        .collect()
}

#[test]
fn en_vccv_convel_coda_inherits_the_previous_note_vel() {
    let vels = convel_vels(&["sea", "bird"], &[240, 960]);

    assert!(vels.iter().all(|&v| v >= 0.0), "{vels:?}");
    assert_eq!(&vels[..3], &[150.0, 150.0, 50.0]);
}

#[test]
fn en_vccv_convel_note_vel_scales_with_duration() {
    for (duration, expected) in [(240, 150.0), (480, 100.0), (960, 50.0)] {
        let vels = convel_vels(&["a"], &[duration]);

        assert!(vels.iter().all(|&v| v == expected), "{duration}: {vels:?}");
    }
}

fn assert_cpv(singer: &str, lyrics: &[&str], expected: &[&str]) {
    let tones = vec!["C4"; lyrics.len()];
    assert_lyrics(&mut english_cpv_phonemizer(), singer, lyrics, &tones, expected);
}

#[test]
fn en_cpv_basic() {
    assert_cpv("en_CpV_full", &["test", "words"], &["- t", "eh", "s", "tt", "w", "er", "dd", "z", "z -"]);
    assert_cpv("en_CpV_noVC", &["test", "words"], &["- t", "eh", "s", "t", "w", "er", "d", "z"]);
    assert_cpv("en_CpV_5vowel", &["test", "words"], &["t", "e", "s", "t", "u", "o", "r", "d"]);
}

#[test]
fn en_cpv_diphthongs() {
    assert_cpv("en_CpV_full", &["my", "go"], &["- m", "ay", "ay-", "g", "ow", "ow -"]);
    assert_cpv("en_CpV_noVC", &["my", "go"], &["m", "ay", "y", "g", "ow", "w"]);
    assert_cpv("en_CpV_5vowel", &["my", "go"], &["m", "a", "g", "o", "u"]);
}

#[test]
fn en_cpv_vv() {
    assert_cpv("en_CpV_full", &["players", "+"], &["- p", "l", "ey", "ey-", "er", "z", "z -"]);
    assert_cpv("en_CpV_noVC", &["players", "+"], &["- p", "l", "ey", "y", "er", "z"]);
    assert_cpv("en_CpV_5vowel", &["players", "+"], &["p", "l", "e", "o", "z"]);
}

#[test]
fn en_cpv_clusters() {
    let full = ["- s", "tt", "r", "iy", "tt", "s", "m", "ar", "ar-", "kk", "s", "s -"];
    assert_cpv("en_CpV_full", &["streets", "marx"], &full);
    assert_cpv("en_CpV_noVC", &["streets", "marx"], &["- s", "t", "r", "iy", "t", "s", "m", "aa", "r", "k", "s"]);
    assert_cpv("en_CpV_5vowel", &["streets", "marx"], &["s", "t", "r", "i", "t", "s", "m", "a", "r", "k", "s"]);
}

#[test]
fn en_cpv_hints() {
    let cases: [(&str, &str, &[&str]); 3] = [
        ("star", "", &["- s", "tt", "ar", "ar -"]),
        ("asdfjkl", "s t aa r", &["- s", "tt", "aa", "aa r", "r -"]),
        ("", "s t ar", &["- s", "tt", "ar", "ar -"]),
    ];
    for (lyric, hint, expected) in cases {
        let note = NoteParams {
            lyric,
            hint: Some(hint),
            tone: "C4",
            phonemes: same_phoneme_params(expected.len(), 0, 0, ""),
        };
        assert_notes(&mut english_cpv_phonemizer(), "en_CpV_full", &[note], expected);
    }
}

fn arpa_plus() -> ArpasingPlusPhonemizer {
    ArpasingPlusPhonemizer::arpasing_plus_without_part_notes()
}

#[test]
fn en_arpa_plus_phonemize() {
    let expected = ["- g_C3", "g uh_C3", "uh d_C3", "d m_C3", "m ao1_C3", "ao r6_C3", "r n_C3", "n ih_C3", "ih ng10_C3", "ng -5_C3"];
    for tone in ["A#3", "C3"] {
        assert_lyrics(&mut arpa_plus(), "en_arpa-plus", &["good", "morning"], &[tone, tone], &expected);
    }
}

#[test]
fn en_arpa_plus_color() {
    let note = NoteParams { lyric: "hi", hint: Some(""), tone: "A#3", phonemes: vec![(0, 0, ""), (0, 0, "Whisper"), (0, 0, "")] };

    assert_notes(&mut arpa_plus(), "en_arpa-plus", &[note], &["- hh_C3", "hh ay_W", "ay -_C3"]);
}

#[test]
fn en_arpa_plus_syllables() {
    let cases: [(&str, &str, &[&str]); 10] = [
        ("read", "", &["- r_C3", "r eh2_C3", "eh d_C3", "d -7_C3"]),
        ("read", "r iy d", &["- r3_C3", "r iy7_C3", "iy d_C3", "d -_C3"]),
        ("asdfjkl", "r iy d", &["- r3_C3", "r iy7_C3", "iy d_C3", "d -_C3"]),
        ("", "r iy d", &["- r3_C3", "r iy7_C3", "iy d_C3", "d -_C3"]),
        ("more", "m ao r", &["- m_C3", "m ao1_C3", "ao r6_C3", "r -5_C3"]),
        ("'a", "q ax hh", &["- q_C3", "q ax_C3", "ax hh_C3", "hh -_C3"]),
        ("trusting", "", &["- tr_C3", "tr ah2_C3", "ah st_C3", "st ih_C3", "ih ng8_C3", "ng -4_C3"]),
        ("drive", "", &["- dr3_C3", "dr ay2_C3", "ay v1_C3", "v -1_C3"]),
        ("kroidroi", "", &["- kr3_C3", "kr oy_C3", "iy dr_C3", "dr oy_C3", "oy -_C3"]),
        ("whhat", "", &["- hh_C3", "f w_C3", "w ah1_C3", "ah t1_C3", "t -4_C3"]),
    ];
    for (lyric, hint, expected) in cases {
        assert_notes(&mut arpa_plus(), "en_arpa-plus", &[hint_note(lyric, hint, "C3")], expected);
    }
}

fn western_constructors() -> Vec<(&'static str, Box<dyn Fn() -> Box<dyn Phonemizer>>)> {
    vec![
        ("PolishCVC", Box::new(|| Box::new(polish::polish_cvc_phonemizer()))),
        ("RussianCVC", Box::new(|| Box::new(russian::russian_cvc_phonemizer()))),
        ("RussianVCCV", Box::new(|| Box::new(russian::russian_vccv_phonemizer()))),
        ("BrazilianPortugueseCVC", Box::new(|| Box::new(portuguese::brazilian_portuguese_cvc_phonemizer()))),
        ("ItalianCVVC", Box::new(|| Box::new(italian::ItalianCvvcPhonemizer::default()))),
        ("ItalianSyllableBased", Box::new(|| Box::new(italian::italian_syllable_based_phonemizer()))),
        ("SpanishMakkusan", Box::new(|| Box::new(spanish::spanish_makkusan_phonemizer()))),
        ("SpanishSyllableBased", Box::new(|| Box::new(spanish::spanish_syllable_based_phonemizer()))),
        ("SpanishVCCV", Box::new(|| Box::new(spanish_vccv::spanish_vccv_phonemizer()))),
        ("FrenchCMUSphinx", Box::new(|| Box::new(PhonemeBasedPhonemizer::new(FrenchCmuSphinx)))),
        ("FrenchCVVC", Box::new(|| Box::new(french_cvvc::french_cvvc_phonemizer()))),
        ("FrenchVCCV", Box::new(|| Box::new(french::french_vccv_phonemizer()))),
        ("GermanDiphone", Box::new(|| Box::new(german_diphone()))),
        ("GermanVCCV", Box::new(|| Box::new(german_vccv_phonemizer()))),
        ("EnglishVCCV", Box::new(|| Box::new(en_vccv()))),
        ("EnglishCpV", Box::new(|| Box::new(english_cpv_phonemizer()))),
        ("ArpasingPlus", Box::new(|| Box::new(ArpasingPlusPhonemizer::arpasing_plus()))),
        ("Filipino", Box::new(|| Box::new(ArpasingPlusPhonemizer::filipino()))),
    ]
}

#[test]
fn smoke_western_phonemizers_tolerate_missing_singers_and_phonemize_a_dummy_note() {
    let ctx = PhonemizerContext::default();
    let notes = [Note { lyric: "a".into(), duration: 480, position: 240, tone: 60, ..Default::default() }];
    for (name, create) in western_constructors() {
        let mut phonemizer = create();

        phonemizer.set_singer(Some(MissingSinger::create("Unloaded"))).unwrap();
        phonemizer.set_singer(None).unwrap();
        phonemizer.set_singer(Some(TestSinger::dummy())).unwrap();
        let result = phonemizer.process(&notes, None, None, None, None, &[], &ctx);

        assert!(result.is_ok(), "{name}: {:?}", result.err());
    }
}

#[test]
fn smoke_western_phonemizers_phonemize_words_with_an_unrelated_voicebank() {
    let lyrics = ["strand", "+", "a", "test", "kloster", "-"];
    let tones = vec!["C4"; lyrics.len()];
    let colors = vec![""; lyrics.len()];
    let groups = single_phoneme_notes(&lyrics, &tones, &colors);
    for (name, create) in western_constructors() {
        let mut phonemizer = create();

        let aliases = run(phonemizer.as_mut(), "en_vccv", &groups);

        assert!(!aliases.is_empty(), "{name}");
    }
}

#[test]
fn western_factories_use_csharp_type_names_and_attributes() {
    let factories = super::builtin_factories();
    let find = |id: &str| factories.iter().find(|f| f.id == format!("OpenUtau.Plugin.Builtin.{id}")).unwrap();

    let german = find("GermanVCCVPhonemizer");
    let sphinx = find("FrenchCMUSphinxPhonemizer");

    assert_eq!((german.name.as_str(), german.tag.as_str(), german.author.as_str(), german.language.as_str()), (
        "German VCCV Phonemizer",
        "DE VCCV",
        "Lotte V",
        "DE"
    ));
    assert_eq!((sphinx.tag.as_str(), sphinx.author.as_str()), ("FR SPHINX", ""));
}
