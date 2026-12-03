//! Tests of the phonemizers that sing other languages on Japanese banks. The C# `EnToJaTest` inputs
//! and the extra cases were run through the C# phonemizers; the expectations are their output, as
//! `alias@position`.

use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};

use openutau_core::api::{Note, Phonemizer, PhonemizerContext};

use super::en_to_ja::{en_to_ja_phonemizer, fil_to_ja_phonemizer};
use super::es_to_ja::es_to_ja_phonemizer;
use super::simple_voicevox_en_to_ja::simple_voicevox_en_to_ja_phonemizer;
use crate::test_support::{
    multi_phoneme_notes, same_phoneme_params, single_phoneme_notes, test_context, NoteParams, TestSinger,
};

/// A fresh plugin folder per run, so the YAML template is written and read like on a first launch.
struct PluginDir(PathBuf);

impl PluginDir {
    fn new() -> Self {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let id = COUNTER.fetch_add(1, Ordering::Relaxed);
        PluginDir(std::env::temp_dir().join(format!("openutau-ph-to-ja-{}-{id}", std::process::id())))
    }
}

impl Drop for PluginDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(phonemizer: &mut dyn Phonemizer, singer_name: &str, groups: &[Vec<Note>]) -> Vec<String> {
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
        phonemes.extend(result.phonemes.into_iter().map(|p| format!("{}@{}", p.phoneme, p.position)));
    }
    phonemes
}

type Case<'a> = (&'a str, &'a str, &'a [&'a str]);

fn assert_cases(create: fn() -> Box<dyn Phonemizer>, cases: &[Case]) {
    for (singer, lyrics, expected) in cases {
        let lyrics: Vec<&str> = lyrics.split(' ').collect();
        let tones = vec!["C4"; lyrics.len()];
        let colors = vec![""; lyrics.len()];
        let groups = single_phoneme_notes(&lyrics, &tones, &colors);

        let actual = run(create().as_mut(), singer, &groups);

        assert_eq!(actual, *expected, "{singer} {lyrics:?}");
    }
}

fn en() -> Box<dyn Phonemizer> {
    Box::new(en_to_ja_phonemizer())
}

fn fil() -> Box<dyn Phonemizer> {
    Box::new(fil_to_ja_phonemizer())
}

fn es() -> Box<dyn Phonemizer> {
    Box::new(es_to_ja_phonemizer())
}

fn voicevox() -> Box<dyn Phonemizer> {
    Box::new(simple_voicevox_en_to_ja_phonemizer())
}

fn hint_note(lyric: &'static str, hint: &'static str) -> NoteParams {
    NoteParams { lyric, hint: Some(hint), tone: "C4", phonemes: same_phoneme_params(4, 0, 0, "") }
}

#[test]
fn en_to_ja_basic_words() {
    assert_cases(
        en,
        &[
            ("ja_cvvc", "test words", &["て_C4@0", "e s_C4@-50", "s_C4@-50", "t_C4@-50", "うぉ_C4@0", "o d_C4@190", "z_C4@190"]),
            ("ja_vcv", "test words", &["- てA3@0", "e すA3@-154", "u とA3@-77", "o うぉA3@0", "o どA3@113", "o ずA3@190"]),
            ("ja_cv", "test words", &["て@0", "す@0", "と@0", "を@0", "ど@190", "ず@190"]),
        ],
    );
}

#[test]
fn en_to_ja_multipitch() {
    let cases: [(&str, [&str; 2], &[&str]); 2] = [
        ("ja_cvvc", ["C3", "C4"], &["て_A3@0", "e s_A3@-50", "s_A3@-50", "t_A3@-50", "うぉ_C4@0", "o d_C4@190", "z_C4@190"]),
        ("ja_vcv", ["C4", "C5"], &["- てA3@0", "e すA3@-154", "u とA3@-77", "o うぉC5@0", "o どC5@113", "o ずC5@190"]),
    ];
    for (singer, tones, expected) in cases {
        let groups = single_phoneme_notes(&["test", "words"], &tones, &["", ""]);

        assert_eq!(run(en().as_mut(), singer, &groups), expected, "{singer}");
    }
}

#[test]
fn en_to_ja_voice_color() {
    let cases: [(&str, &'static str, &[&str]); 2] = [
        ("ja_cvvc", "強", &["ご_強B3@0", "o w_C4@183", "w_C4@190"]),
        ("ja_vcv", "Clear", &["- ごCA3@0", "o うA3@190"]),
    ];
    for (singer, color, expected) in cases {
        let note = NoteParams { lyric: "go", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, color), (0, 0, "")] };
        let groups = multi_phoneme_notes(&[note]);

        assert_eq!(run(en().as_mut(), singer, &groups), expected, "{singer}");
    }
}

#[test]
fn en_to_ja_syllable_extension() {
    assert_cases(
        en,
        &[
            ("ja_cvvc", "testing +* + +", &["て_C4@0", "e s_C4@415", "s_C4@415", "て_C4@480", "e n_C4@833", "n ん_C4@910"]),
            ("ja_vcv", "testing +* + +", &["- てA3@0", "e すA3@403", "u てA3@480", "e んA3@670", "n RA3@910"]),
            ("ja_cv", "testing +* + +", &["て@0", "す@480", "て@480", "ん@910"]),
        ],
    );
}

#[test]
fn en_to_ja_special_clusters() {
    assert_cases(
        en,
        &[
            (
                "ja_cvvc",
                "all you cute soon",
                &[
                    "- お_C4@0", "o ry_C4@-40", "りゅ_C4@0", "u ky_C4@-104", "きゅ_C4@0", "u ts_C4@-125", "つ_C4@0",
                    "u n_C4@113", "n ん_C4@190",
                ],
            ),
            ("ja_vcv", "all you cute soon", &["- おA3@0", "o りゅA3@0", "u きゅA3@0", "u つA3@0", "u んA3@49", "n RA3@207"]),
            ("ja_cv", "all you cute soon", &["お@0", "りゅ@0", "きゅ@0", "つ@0", "ん@190"]),
            ("ja_cvvc", "all you", &["- お_C4@0", "o ry_C4@-40", "りゅ_C4@0"]),
        ],
    );
}

#[test]
fn en_to_ja_clusters_and_alternates() {
    assert_cases(
        en,
        &[
            ("ja_cvvc", "a star", &["- あ_C4@0", "a s_C4@-50", "s_C4@-50", "た_C4@0", "a r_C4@190", "r_C4@190"]),
            ("ja_vcv", "a star", &["- あA3@0", "a すA3@-77", "u たA3@0", "a うA3@190"]),
            ("ja_cv", "a star", &["あ@0", "す@0", "た@0", "う@190"]),
            ("ja_cvvc", "vu", &["ヴ_C4@0"]),
            ("ja_vcv", "vu", &["- ヴA3@0", "u RA3@190"]),
            ("ja_cv", "vu", &["ふ@0"]),
            ("ja_cvvc", "tea", &["てぃ_C4@0"]),
            ("ja_vcv", "tea", &["- てぃA3@0", "i RA3@190"]),
            ("ja_cv", "tea", &["て@0", "い@0"]),
            ("ja_cvvc", "a the", &["- あ_C4@0", "a d_C4@-40", "だ_C4@0"]),
            ("ja_cvvc", "a thin", &["- あ_C4@0", "a s_C4@-87", "せ_C4@0", "e n_C4@113", "n ん_C4@190"]),
            ("ja_cvvc", "a zha", &["- あ_C4@0", "a sh_C4@-98", "しゃ_C4@0"]),
            ("ja_cvvc", "a ra", &["- あ_C4@0", "a r_C4@-27", "ら_C4@0"]),
            ("ja_cvvc", "a la", &["- あ_C4@0", "a r_C4@-27", "ら_C4@0"]),
        ],
    );
}

#[test]
fn en_to_ja_endings() {
    assert_cases(
        en,
        &[
            ("ja_cvvc", "a", &["- あ_C4@0"]),
            ("ja_vcv", "a", &["- あA3@0", "a RA3@190"]),
            ("ja_cv", "a", &["あ@0"]),
            ("ja_cvvc", "an", &["- え_C4@0", "e あ_C4@113", "a ん_C4@190"]),
            ("ja_vcv", "an", &["- えA3@0", "e あA3@49", "a んA3@89", "n RA3@214"]),
            ("ja_cv", "an", &["え@0", "あ@190", "ん@190"]),
            ("ja_cvvc", "barn", &["ば_C4@0", "a r_C4@187", "n_C4@190"]),
            ("ja_vcv", "barn", &["- ばA3@0", "a うA3@49", "u んA3@89", "n RA3@214"]),
            ("ja_cv", "barn", &["ば@0", "う@190", "ん@190"]),
            ("ja_cvvc", "up", &["- あ_C4@0", "a p_C4@178", "p_C4@190"]),
            ("ja_vcv", "up", &["- あA3@0", "a ぷA3@190"]),
            ("ja_cv", "up", &["あ@0", "ぷ@190"]),
            ("ja_cvvc", "of", &["- あ_C4@0", "a v_C4@190", "v_C4@190"]),
            ("ja_vcv", "of", &["- あA3@0", "a ヴA3@190"]),
            ("ja_cv", "of", &["あ@0", "ふ@190"]),
            ("ja_cvvc", "and", &["- え_C4@0", "e あ_C4@98", "a ん_C4@175", "d_C4@190"]),
            ("ja_vcv", "and", &["- えA3@0", "e あA3@49", "a んA3@121", "n どA3@193"]),
            ("ja_cv", "and", &["え@0", "あ@190", "ん@190", "ど@190"]),
            ("ja_cvvc", "its", &["- え_C4@0", "e ts_C4@167", "ts_C4@190"]),
            ("ja_vcv", "its", &["- えA3@0", "e つA3@190"]),
            ("ja_cv", "its", &["え@0", "つ@190"]),
            ("ja_vcv", "its its", &["- えA3@0", "e つぇA3@0", "e つA3@190"]),
            ("ja_vcv", "itch itch", &["- えA3@0", "e ちぇA3@0", "e ちゅA3@190"]),
            ("ja_vcv", "age age", &["- えA3@0", "e いA3@-77", "i じぇA3@0", "e いA3@113", "i じゅA3@190"]),
        ],
    );
}

#[test]
fn en_to_ja_longer_words() {
    assert_cases(
        en,
        &[
            (
                "ja_cvvc",
                "strength twelfth",
                &[
                    "s_C4@-65", "ch_C4@-45", "れ_C4@0", "e n_C4@-190", "n k_C4@-83", "k_C4@-81", "す_C4@-23", "t_C4@-23",
                    "うぇ_C4@0", "e r_C4@190", "f_C4@190", "s_C4@190",
                ],
            ),
            (
                "ja_vcv",
                "strength twelfth",
                &[
                    "- すA3@-154", "u ちゅA3@-77", "u れA3@0", "e んA3@-192", "n くA3@-144", "u すA3@-96", "u とA3@-48",
                    "o うぇA3@0", "e うA3@49", "u ふA3@121", "u すA3@193",
                ],
            ),
            (
                "ja_cv",
                "strength twelfth",
                &["す@0", "ちゅ@0", "れ@0", "ん@0", "く@0", "す@0", "と@0", "う@0", "え@0", "う@190", "ふ@190", "す@190"],
            ),
            ("ja_cvvc", "hello world R", &["ほ_C4@0", "o r_C4@83", "ろ_C4@120", "o w_C4@-50", "うぉ_C4@0", "o r_C4@-15", "d_C4@0"]),
            ("ja_vcv", "hello world R", &["- ほA3@0", "o ろA3@120", "o うぉA3@0", "o うA3@-77", "u どA3@0"]),
            ("ja_cvvc", "dream tree", &["j_C4@-26", "り_C4@0", "i m_C4@-156", "m_C4@-156", "ちゅ_C4@-26", "り_C4@0"]),
            ("ja_vcv", "dream tree", &["- じゅA3@-77", "u りA3@0", "i むA3@-154", "u ちゅA3@-77", "u りA3@0", "i RA3@190"]),
            (
                "ja_cvvc",
                "yes we can",
                &["いぇ_C4@0", "e s_C4@-51", "s_C4@-51", "うぃ_C4@0", "i k_C4@-59", "け_C4@0", "e あ_C4@113", "a ん_C4@190"],
            ),
            ("ja_vcv", "yes we can", &["- いぇA3@0", "e すA3@-77", "u うぃA3@0", "i けA3@0", "e あA3@49", "a んA3@89", "n RA3@214"]),
            (
                "ja_cvvc",
                "nothing sing",
                &["な_C4@0", "a s_C4@33", "せ_C4@120", "e n_C4@-95", "n s_C4@-25", "せ_C4@0", "e n_C4@113", "n ん_C4@190"],
            ),
            ("ja_vcv", "nothing sing", &["- なA3@0", "a せA3@120", "e んA3@-77", "n せA3@0", "e んA3@49", "n RA3@207"]),
            ("ja_cvvc", "box lux", &["ば_C4@0", "a k_C4@-162", "k_C4@-157", "す_C4@-27", "ら_C4@0", "a k_C4@190", "s_C4@190"]),
            ("ja_vcv", "box lux", &["- ばA3@0", "a くA3@-154", "u すA3@-77", "u らA3@0", "a くA3@113", "u すA3@190"]),
        ],
    );
}

#[test]
fn en_to_ja_hints() {
    let cases: [(NoteParams, &[&str]); 4] = [
        (hint_note("live", ""), &["ら@0", "い@190", "ふ@190"]),
        (hint_note("live", "l e v"), &["れ@0", "ふ@190"]),
        (hint_note("asdfjkl", "l e v"), &["れ@0", "ふ@190"]),
        (hint_note("", "l e v"), &["れ@0", "ふ@190"]),
    ];
    for (note, expected) in cases {
        let lyric = note.lyric;
        let groups = multi_phoneme_notes(&[note]);

        assert_eq!(run(en().as_mut(), "ja_cv", &groups), expected, "{lyric}");
    }
}

#[test]
fn fil_to_ja_words() {
    assert_cases(
        fil,
        &[
            ("ja_cvvc", "mahal kita", &["ま_C4@0", "a h_C4@80", "は_C4@120", "a r_C4@-84", "r_C4@-84", "き_C4@0", "i t_C4@70", "た_C4@120"]),
            ("ja_vcv", "mahal kita", &["- まA3@0", "a はA3@120", "a うA3@-77", "u きA3@0", "i たA3@120", "a RA3@200"]),
            ("ja_cv", "mahal kita", &["ま@0", "は@120", "う@0", "き@0", "た@120"]),
            (
                "ja_vcv",
                "ng mga bata",
                &["- なA3@0", "a んA3@-77", "n まA3@0", "a んA3@43", "n なA3@120", "a ばA3@0", "a たA3@120", "a RA3@200"],
            ),
            (
                "ja_cvvc",
                "ng mga bata",
                &["な_C4@0", "a n_C4@-191", "n m_C4@-38", "ま_C4@0", "a n_C4@58", "な_C4@120", "a b_C4@-52", "ば_C4@0", "a t_C4@70", "た_C4@120"],
            ),
            ("ja_vcv", "'aso salamat'", &["a そA3@120", "o さA3@0", "a らA3@75", "a まA3@150", "a とA3@168", "o RA3@232"]),
            (
                "ja_cvvc",
                "tsinelas dyan",
                &["つぃ_C4@0", "i n_C4@38", "ね_C4@75", "e r_C4@123", "ら_C4@150", "a s_C4@-69", "s_C4@-69", "じゃ_C4@0", "a n_C4@113", "n ん_C4@190"],
            ),
            ("ja_vcv", "tsinelas dyan", &["- つぃA3@0", "i んA3@15", "n ねA3@75", "e らA3@150", "a すA3@-72", "u じゃA3@0", "a んA3@49", "n RA3@207"]),
        ],
    );
}

#[test]
fn es_to_ja_words() {
    assert_cases(
        es,
        &[
            ("ja_cvvc", "hola mundo", &["- お_C4@0", "o r_C4@93", "ら_C4@120", "a m_C4@-55", "む_C4@0", "u n_C4@65", "ど_C4@120"]),
            ("ja_vcv", "hola mundo", &["- おA3@0", "o らA3@120", "a むA3@0", "u んA3@61", "n どA3@120", "o RA3@200"]),
            ("ja_cv", "hola mundo", &["お@0", "ら@120", "む@0", "ん@120", "ど@120"]),
            ("ja_vcv", "cuando fuego", &["- くぁA3@0", "a んA3@61", "n どA3@120", "o ふA3@-59", "u うぇA3@0", "e ごA3@120", "o RA3@200"]),
            ("ja_cvvc", "cuando fuego", &["く_C4@-36", "わ_C4@0", "a n_C4@65", "ど_C4@120", "o f_C4@-52", "うぇ_C4@0", "e g_C4@58", "ご_C4@120"]),
            ("ja_vcv", "tren luz", &["- とA3@-59", "o れA3@0", "e んA3@-59", "n るA3@0", "u すA3@190"]),
            ("ja_cvvc", "tren luz", &["と_C4@-45", "れ_C4@0", "e n_C4@-49", "る_C4@0", "u s_C4@190"]),
            ("ja_cv", "tren luz", &["と@0", "れ@0", "ん@0", "る@0", "す@190"]),
            ("ja_vcv", "noche llama", &["- のA3@0", "o ちぇA3@120", "e じゃA3@0", "a まA3@120", "a RA3@200"]),
            ("ja_cvvc", "noche llama", &["の_C4@0", "o ch_C4@24", "ちぇ_C4@120", "e j_C4@-69", "じゃ_C4@0", "a m_C4@60", "ま_C4@120"]),
            ("ja_vcv", "corazón", &["- こA3@0", "o らA3@75", "a そA3@150", "o んA3@168", "n RA3@232"]),
            ("ja_cvvc", "corazón", &["こ_C4@0", "o r_C4@48", "ら_C4@75", "a s_C4@91", "そ_C4@150", "o n_C4@210"]),
            (
                "ja_vcv",
                "tiempo diez",
                &["- てぃA3@-59", "i いぇA3@0", "e んA3@61", "n ぽA3@120", "o でぃA3@-59", "i いぇA3@0", "e すA3@190"],
            ),
            ("ja_cvvc", "tiempo diez", &["てぇ_C4@0", "e m_C4@55", "ぽ_C4@120", "o d_C4@-95", "でぃ_C4@-54", "いぇ_C4@0", "e s_C4@190"]),
            ("ja_vcv", "a R", &["- あA3@0", "a RA3@0"]),
        ],
    );
}

#[test]
fn es_to_ja_trilled_r() {
    assert_cases(
        es,
        &[
            (
                "ja_cvvc",
                "perro guitarra",
                &[
                    "ぺ_C4@0", "e r_C4@24", "ろ_C4@56", "ろ_C4@88", "ろ_C4@120", "o g_C4@-89", "ぎ_C4@0", "i t_C4@25",
                    "た_C4@75", "a r_C4@90", "ら_C4@110", "ら_C4@130", "ら_C4@150",
                ],
            ),
            (
                "ja_vcv",
                "perro guitarra",
                &[
                    "- ぺA3@0", "e ろA3@24", "o ろA3@72", "o ろA3@120", "o ぎA3@0", "i たA3@75", "a らA3@90", "a らA3@120",
                    "a らA3@150", "a RA3@210",
                ],
            ),
            ("ja_cv", "perro guitarra", &["ぺ@0", "ろ@120", "ろ@120", "ろ@120", "ぎ@0", "た@75", "ら@150", "ら@150", "ら@150"]),
        ],
    );
}

#[test]
fn simple_voicevox_en_to_ja_words() {
    assert_cases(
        voicevox,
        &[
            ("ja_cv", "test words", &["て@0", "す@-177", "と@-118", "う@-59", "お@0", "ど@131", "ず@190"]),
            ("ja_vcv", "test words", &["う@-59", "お@0"]),
            ("ja_cvvc", "test words", &["て_C4@0", "す_C4@-118", "と_C4@-59", "うぉ_C4@0", "ど_C4@131", "ず_C4@190"]),
            ("ja_cv", "all you cute soon", &["お@0", "りゅ@0", "きゅ@0", "つ@0", "ん@190"]),
            ("ja_cv", "strength", &["す@-177", "と@-118", "う@-59", "え@0", "ん@72", "く@131", "す@190"]),
            ("ja_cv", "the tea", &["だ@0", "て@-59", "い@0"]),
            ("ja_cv", "why boy now", &["わ@0", "い@-59", "ぼ@0", "い@-59", "な@0", "う@190"]),
            ("ja_cv", "of", &["あ@0", "ふ@190"]),
            ("ja_vcv", "of", &["ふ@190"]),
        ],
    );
}

#[test]
fn to_ja_factories_match_csharp_attributes() {
    let expected = [
        ("OpenUtau.Plugin.Builtin.ENtoJAPhonemizer", "English to Japanese Phonemizer", "EN to JA", "TUBS, Cadlaxa", "EN"),
        ("OpenUtau.Plugin.Builtin.FILtoJAPhonemizer", "Filipino to Japanese Phonemizer", "FIL to JA", "Cadlaxa", "FIL"),
        ("OpenUtau.Plugin.Builtin.EStoJAPhonemizer", "Spanish to Japanese Phonemizer", "ES to JA", "Lotte V", "ES"),
        (
            "OpenUtau.Core.Voicevox.SimpleVoicevoxENtoJAPhonemizer",
            "Simple Voicevox ENtoJA Phonemizer",
            "S-VOICEVOX EN to JA",
            "TUBS & ROKU10SHI",
            "EN",
        ),
    ];
    let factories = super::builtin_factories();

    for (id, name, tag, author, language) in expected {
        let factory = factories.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("{id} missing"));
        let actual = (factory.name.as_str(), factory.tag.as_str(), factory.author.as_str(), factory.language.as_str());
        assert_eq!(actual, (name, tag, author, language));
    }
}

#[test]
fn simple_voicevox_en_to_ja_pauses() {
    assert_cases(voicevox, &[("ja_cv", "a R", &["あ@0"]), ("ja_cv", "pau", &[])]);
}
