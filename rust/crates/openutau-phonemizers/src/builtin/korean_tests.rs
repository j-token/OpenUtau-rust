//! Korean phonemizer tests. Expected values were produced by running the C# phonemizers and
//! `KoreanPhonemizerUtil` against the same inputs (singer otos with preutter 60 and overlap 10,
//! notes of 480 ticks at 120 BPM).

use std::path::PathBuf;

use openutau_classic::{voicebank_loader, ClassicSinger, Voicebank};
use openutau_core::api::{Note, Phonemizer, PhonemizerContext};
use openutau_core::ustx::{MissingSinger, Singer, SingerRef};

use super::{builtin_factories, register_builtin_phonemizers};
use crate::base::korean::{is_hangeul, romanize_notes, separate, try_parse_korean_romaji, variate};
use crate::test_support::TestSinger;
use crate::wanakana;

const KOCV_TEMPLATE: &[u8] = include_bytes!("../../../../../OpenUtau.Plugin.Builtin/Data/kocv.template.yaml");

const ROMAJA_ALIASES: &[&str] = &[
    "- ga", "ga", "-ga", "a n", "an", "aN", "a N", "na", "a d", "da", "a -", "a R", "ga3", "gang", "a ng", "ang", "ng",
    "ng -", "ng R", "ng m", "mu", "mul", "u l", "ul", "l -", "l R", "n", "N", "an -", "nyeo", "nyeong", "yeo ng",
    "eo ng", "eong", "eo R", "R", "ha", "ha k", "a K", "ak", "k -", "K g", "K", "gyo", "kkyo", "yo", "o -", "o R",
    "- a", "a a", "a s", "sa", "- i", "i", "i -", "i R", "dal", "al", "a l", "gi", "- jo", "jo", "o d", "do", "eu",
    "- eu", "eui", "- eui", "ui", "a sy", "tha", "a th", "th", "va", "- va", "an a", "- an", "na a", "a na", "a da",
    "a gu", "- gang", "a k", "- ha", "a ha", "a gyo", "- da", "- na", "a ma", "eu R", "a ja", "ja", "a jo", "- ma",
    "ma", "a ya", "ya", "yo -", "a yo", "- nyeong", "ng a", "a ul", "a mu", "u R", "- mu", "ang -", "ul -", "dak",
    "a k", "ki", "- dal", "a gi", "al -", "l i",
];

const KANA_ALIASES: &[&str] = &[
    "- か", "か", "a な", "な", "a た", "た", "a R", "R", "n か", "a ん", "ん", "* ん", "- な", "a k", "a か", "* か",
    "o き", "きょ", "く", "a く", "- が", "が", "a ま", "む", "u る", "る", "- あ", "a あ", "あ", "ki", "a ほ", "ほ",
    "- だ", "だ", "a ら", "ら", "a m", "u む", "- ま", "ま", "a s", "さ", "a さ", "n R", "a n", "- ぎょ", "a ぎょ",
    "o R", "ぎょ", "- や", "や", "a や", "a よ", "よ", "o よ", "- ちょ", "ちょ", "o ちょ",
];

type Case = (&'static [&'static str], &'static [&'static str]);

fn temp_dir(name: &str) -> PathBuf {
    std::env::temp_dir().join("openutau-phonemizers-korean-tests").join(name)
}

fn temp_singer(name: &str, aliases: &[&str]) -> SingerRef {
    voicebank_loader::set_is_test(true);
    let base_path = temp_dir("singers");
    let dir = base_path.join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("character.txt"), format!("name={name}\r\n")).unwrap();
    std::fs::write(dir.join("character.yaml"), "text_file_encoding: utf-8\n").unwrap();
    let oto: String = aliases.iter().enumerate().map(|(i, alias)| format!("{i}.wav={alias},0,0,0,60,10\r\n")).collect();
    std::fs::write(dir.join("oto.ini"), oto).unwrap();
    let singer = ClassicSinger::new(Voicebank::new(dir.join("character.txt"), base_path));
    singer.ensure_loaded();
    singer
}

fn plugin_dir_with_kocv_template(name: &str) -> PathBuf {
    let dir = temp_dir("plugins").join(name);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("kocv.yaml"), KOCV_TEMPLATE).unwrap();
    dir
}

/// `"lyric|hint"` notes of 480 ticks starting at tick 480, as in the C# harness.
fn song_notes(specs: &[&str]) -> Vec<Vec<Note>> {
    specs
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let (lyric, hint) = match spec.split_once('|') {
                Some((lyric, hint)) => (lyric, Some(hint.to_string())),
                None => (*spec, None),
            };
            vec![Note {
                lyric: lyric.into(),
                phonetic_hint: hint,
                tone: 60,
                position: 480 * (i as i32 + 1),
                duration: 480,
                ..Default::default()
            }]
        })
        .collect()
}

/// Processes the groups last to first like the C# harness, so lyric rewrites made while
/// processing a note reach its predecessors the same way.
fn run_song(phonemizer: &mut dyn Phonemizer, singer: &SingerRef, ctx: &PhonemizerContext, specs: &[&str]) -> Vec<String> {
    let groups = song_notes(specs);
    phonemizer.set_singer(Some(singer.clone())).unwrap();
    phonemizer.set_up(&groups, ctx).unwrap();
    let firsts: Vec<Note> = groups.iter().map(|g| g[0].clone()).collect();
    let mut rendered = vec![String::new(); groups.len()];
    for i in (0..groups.len()).rev() {
        let prev = i.checked_sub(1).map(|p| &groups[p][0]);
        let next = groups.get(i + 1).map(|g| &g[0]);
        rendered[i] = match phonemizer.process(&groups[i], prev, next, prev, next, &firsts[..i], ctx) {
            Ok(result) => {
                result.phonemes.iter().map(|p| format!("{}@{}", p.phoneme, p.position)).collect::<Vec<_>>().join(" ")
            }
            Err(_) => "error".into(),
        };
    }
    rendered
}

fn assert_cases(class: &str, aliases: &[&str], cases: &[Case]) {
    let factory = builtin_factories().into_iter().find(|f| f.id == format!("OpenUtau.Plugin.Builtin.{class}")).unwrap();
    let singer = temp_singer(class, aliases);
    let ctx = PhonemizerContext { plugin_dir: plugin_dir_with_kocv_template(class), ..Default::default() };
    for (specs, expected) in cases {
        let mut phonemizer = factory.create();

        let actual = run_song(phonemizer.as_mut(), &singer, &ctx, specs);

        assert_eq!(actual, *expected, "{class} {specs:?}");
    }
}

#[test]
fn korean_phonemizers_process_with_unloaded_and_dummy_singers() {
    let ctx = PhonemizerContext::default();
    let notes = [Note { lyric: "a".into(), duration: 480, position: 240, tone: 60, ..Default::default() }];
    let korean_factories = builtin_factories().into_iter().filter(|f| f.language == "KO");
    for factory in korean_factories {
        let mut phonemizer = factory.create();

        phonemizer.set_singer(Some(MissingSinger::create("Unloaded"))).unwrap();
        phonemizer.set_singer(None).unwrap();
        phonemizer.set_singer(Some(TestSinger::dummy())).unwrap();
        let result = phonemizer.process(&notes, None, None, None, None, &[], &ctx);

        assert!(result.is_ok(), "{}: {:?}", factory.id, result.err());
    }
}

#[test]
fn korean_factories_use_csharp_attributes() {
    register_builtin_phonemizers();

    let korean: Vec<(String, String, String, String)> = builtin_factories()
        .into_iter()
        .filter(|f| f.language == "KO")
        .map(|f| (f.id, f.name, f.tag, f.author))
        .collect();

    let expected = [
        ("OpenUtau.Plugin.Builtin.KoreanCBNNPhonemizer", "Korean CBNN Phonemizer", "KO CBNN", "EX3"),
        ("OpenUtau.Plugin.Builtin.KoreanCVPhonemizer", "Korean CV Phonemizer", "KO CV", "EX3"),
        ("OpenUtau.Plugin.Builtin.KoreanCVCPhonemizer", "KoreanCVCPhonemizer", "KO CVC", "NANA"),
        ("OpenUtau.Plugin.Builtin.KoreanCVVCPhonemizer", "Korean CVVC Phonemizer", "KO CVVC", "RYUUSEI & EX3"),
        ("OpenUtau.Plugin.Builtin.KoreanCVCCVPhonemizer", "Korean CVCCV Phonemizer", "KO CVCCV", "RYUUSEI"),
        ("OpenUtau.Plugin.Builtin.KoreanVCVPhonemizer", "Korean VCV Phonemizer", "KO VCV", "ldc"),
        ("OpenUtau.Plugin.Builtin.KOtoJAPhonemizer", "KO to JA Phonemizer", "KO to JA", "Lotte V"),
    ];
    let expected: Vec<(String, String, String, String)> =
        expected.iter().map(|(a, b, c, d)| (a.to_string(), b.to_string(), c.to_string(), d.to_string())).collect();
    assert_eq!(korean, expected);
}

#[test]
fn separate_splits_syllable_into_initial_medial_final() {
    let cases = [
        ("가", ["ㄱ", "ㅏ", " "]),
        ("각", ["ㄱ", "ㅏ", "ㄱ"]),
        ("닭", ["ㄷ", "ㅏ", "ㄺ"]),
        ("힣", ["ㅎ", "ㅣ", "ㅎ"]),
        ("값", ["ㄱ", "ㅏ", "ㅄ"]),
        ("의", ["ㅇ", "ㅢ", " "]),
    ];
    for (syllable, expected) in cases {
        assert_eq!(separate(syllable).unwrap(), expected, "{syllable}");
    }
}

#[test]
fn is_hangeul_excludes_last_syllable_and_jamo() {
    let cases =
        [("가", true), ("a", false), ("힣", false), ("힟", true), ("ㄱ", false), ("가나", true), ("R", false)];
    for (lyric, expected) in cases {
        assert_eq!(is_hangeul(Some(lyric)).unwrap(), expected, "{lyric}");
    }
}

#[test]
fn try_parse_korean_romaji_returns_hangeul_syllable() {
    let cases = [
        ("an", Some("안")),
        ("nyeong", Some("녕")),
        ("gwa", Some("과")),
        ("eui", Some("의")),
        ("ui", Some("의")),
        ("kka", Some("까")),
        ("ttong", Some("똥")),
        ("a", Some("아")),
        ("xyz", None),
        ("R", None),
        ("ga", Some("가")),
        ("geu", Some("그")),
        ("yae", Some("얘")),
        ("wae", Some("왜")),
        ("chim", Some("침")),
        ("ssal", Some("쌀")),
        ("jjang", Some("짱")),
        ("hak", Some("학")),
        ("oe", Some("외")),
    ];
    for (romaji, expected) in cases {
        assert_eq!(try_parse_korean_romaji(Some(romaji)).as_deref(), expected, "{romaji}");
    }
}

#[test]
fn variate_applies_standard_pronunciation_rules() {
    let cases = [
        (None, "국", Some("물"), "null,null,null/ㄱ,ㅜ,ㅇ/ㅁ,ㅜ,ㄹ"),
        (Some("국"), "물", None, "ㄱ,ㅜ,ㅇ/ㅁ,ㅜ,ㄹ/null,null,null"),
        (None, "신", Some("라"), "null,null,null/ㅅ,ㅣ,ㄹ/ㄹ,ㅏ, "),
        (Some("신"), "라", None, "ㅅ,ㅣ,ㄹ/ㄹ,ㅏ, /null,null,null"),
        (None, "칼", Some("날"), "null,null,null/ㅋ,ㅏ,ㄹ/ㄹ,ㅏ,ㄹ"),
        (None, "좋", Some("다"), "null,null,null/ㅈ,ㅗ, /ㅌ,ㅏ, "),
        (None, "놓", Some("고"), "null,null,null/ㄴ,ㅗ, /ㅋ,ㅗ, "),
        (None, "많", Some("다"), "null,null,null/ㅁ,ㅏ,ㄴ/ㅌ,ㅏ, "),
        (None, "닭", Some("이"), "null,null,null/ㄷ,ㅏ,ㄹ/ㄱ,ㅣ, "),
        (None, "값", Some("이"), "null,null,null/ㄱ,ㅏ,ㅂ/ㅆ,ㅣ, "),
        (None, "맛", Some("있"), "null,null,null/ㅁ,ㅏ, /ㅅ,ㅣ,ㅆ"),
        (Some("맛"), "있", Some("다"), "ㅁ,ㅏ, /ㅅ,ㅣ,ㄷ/ㄸ,ㅏ, "),
        (None, "밥", Some("먹"), "null,null,null/ㅂ,ㅏ,ㅁ/ㅁ,ㅓ,ㄱ"),
        (None, "꽃", Some("잎"), "null,null,null/ㄲ,ㅗ, /ㅊ,ㅣ,ㅍ"),
        (None, "읽", Some("다"), "null,null,null/ㅇ,ㅣ,ㄱ/ㄸ,ㅏ, "),
        (None, "앉", Some("아"), "null,null,null/ㅇ,ㅏ,ㄴ/ㅈ,ㅏ, "),
        (None, "넓", Some("다"), "null,null,null/ㄴ,ㅓ,ㄹ/ㄸ,ㅏ, "),
        (None, "핥", Some("다"), "null,null,null/ㅎ,ㅏ,ㄹ/ㄸ,ㅏ, "),
        (None, "옳", Some("지"), "null,null,null/ㅇ,ㅗ,ㄹ/ㅊ,ㅣ, "),
        (None, "없", Some("어"), "null,null,null/ㅇ,ㅓ,ㅂ/ㅆ,ㅓ, "),
        (Some("해"), "돋", Some("이"), "ㅎ,ㅐ, /ㄷ,ㅗ, /ㄷ,ㅣ, "),
        (None, "같", Some("이"), "null,null,null/ㄱ,ㅏ, /ㅌ,ㅣ, "),
        (None, "낳", Some("는"), "null,null,null/ㄴ,ㅏ,ㅎ/ㄴ,ㅡ,ㄴ"),
        (None, "앉", Some("고"), "null,null,null/ㅇ,ㅏ,ㄷ/ㄲ,ㅗ, "),
        (None, "닭", Some("고"), "null,null,null/ㄷ,ㅏ,ㄱ/ㄲ,ㅗ, "),
        (None, "음", Some("악"), "null,null,null/ㅇ,ㅡ, /ㅁ,ㅏ,ㄱ"),
        (Some("음"), "악", None, "ㅇ,ㅡ, /ㅁ,ㅏ,ㄱ/null,null,null"),
        (None, "안", Some("녕"), "null,null,null/ㅇ,ㅏ,ㄴ/ㄴ,ㅕ,ㅇ"),
        (Some("안"), "녕", None, "ㅇ,ㅏ,ㄴ/ㄴ,ㅕ,ㅇ/null,null,null"),
        (None, "가", None, "null,null,null/ㄱ,ㅏ, /null,null,null"),
        (None, "닭", None, "null,null,null/ㄷ,ㅏ,ㄱ/null,null,null"),
        (None, "앉", None, "null,null,null/ㅇ,ㅏ,ㄷ/null,null,null"),
        (None, "흙", None, "null,null,null/ㅎ,ㅡ,ㄱ/null,null,null"),
        (None, "삶", None, "null,null,null/ㅅ,ㅏ,ㅁ/null,null,null"),
        (None, "읊", None, "null,null,null/ㅇ,ㅡ,ㅂ/null,null,null"),
        (Some("a"), "국", Some("물"), "null,null,null/ㄱ,ㅜ,ㅇ/ㅁ,ㅜ,ㄹ"),
        (Some("국"), "물", Some("R"), "ㄱ,ㅜ,ㅇ/ㅁ,ㅜ,ㄹ/null,null,null"),
        (Some("!국"), "물", None, "null,null,null/ㅁ,ㅜ,ㄹ/null,null,null"),
        (None, "!국", Some("물"), "null,null,null/ㄱ,ㅜ,ㄱ/null,null,null"),
        (Some("국"), "!물", Some("이"), "null,null,null/ㅁ,ㅜ,ㄹ/null,null,null"),
        (Some("국."), "물", None, "ㄱ,ㅜ,ㅇ/ㅁ,ㅜ,ㄹ/null,null,null"),
        (None, "국.", Some("이"), "null,null,null/ㄱ,ㅜ, /ㄱ,ㅣ, "),
        (Some("밥"), "물.", Some("이"), "ㅁ,ㅜ,ㄹ/ㅁ,ㅜ, /ㄹ,ㅣ, "),
        (None, "국", Some("!물"), "null,null,null/ㄱ,ㅜ,ㄱ/null,null,null"),
        (Some("값"), "이", Some("다"), "ㄱ,ㅏ,ㅂ/ㅆ,ㅣ, /ㄷ,ㅏ, "),
        (Some("흙"), "이", Some("다"), "ㅎ,ㅡ,ㄹ/ㄱ,ㅣ, /ㄷ,ㅏ, "),
        (Some("닭"), "을", Some("먹"), "ㄷ,ㅏ,ㄹ/ㄱ,ㅡ,ㄹ/ㅁ,ㅓ,ㄱ"),
        (Some("굳"), "이", None, "ㄱ,ㅜ, /ㄷ,ㅣ, /null,null,null"),
        (Some("밭"), "이", None, "ㅂ,ㅏ, /ㅌ,ㅣ, /null,null,null"),
        (Some("앞"), "일", None, "ㅇ,ㅏ, /ㅍ,ㅣ,ㄹ/null,null,null"),
        (None, "백", Some("로"), "null,null,null/ㅂ,ㅐ,ㅇ/ㄹ,ㅗ, "),
        (None, "입", Some("력"), "null,null,null/ㅇ,ㅣ,ㅁ/ㄹ,ㅕ,ㄱ"),
        (None, "난", Some("로"), "null,null,null/ㄴ,ㅏ,ㄹ/ㄹ,ㅗ, "),
        (None, "설", Some("날"), "null,null,null/ㅅ,ㅓ,ㄹ/ㄹ,ㅏ,ㄹ"),
        (None, "목", Some("련"), "null,null,null/ㅁ,ㅗ,ㅇ/ㄹ,ㅕ,ㄴ"),
        (None, "a", Some("b"), "error"),
        (Some("가"), "a", None, "error"),
        (None, "", None, "error"),
        (None, "!", None, "error"),
        (None, "가", Some("a"), "null,null,null/ㄱ,ㅏ, /null,null,null"),
        (Some("a"), "b", Some("가"), "error"),
        (None, "힣", None, "null,null,null/ㅎ,ㅣ,ㅎ/null,null,null"),
        (None, "가", Some("힣"), "null,null,null/ㄱ,ㅏ, /null,null,null"),
        (Some("않"), "는", None, "ㅇ,ㅏ,ㄶ/ㄴ,ㅡ,ㄴ/null,null,null"),
        (None, "싫", Some("어"), "null,null,null/ㅅ,ㅣ, /ㄹ,ㅓ, "),
    ];
    for (prev, current, next, expected) in cases {
        let actual = match variate(prev, current, next) {
            Ok(syllables) => syllables.map(|s| s.join(",")).join("/"),
            Err(_) => "error".into(),
        };

        assert_eq!(actual, expected, "{prev:?} {current} {next:?}");
    }
}

#[test]
fn romanize_notes_rewrites_contiguous_hangeul_by_pronunciation() {
    let cases: [Case; 5] = [
        (&["국", "물", "이"], &["궁", "무", "리"]),
        (&["신", "라", "면", "a"], &["실", "라", "면", "a"]),
        (&["값", "이", "R", "닭"], &["갑", "씨", "R", "닥"]),
        (&["a", "음", "악"], &["a", "으", "막"]),
        (&["좋", "다", "!좋", "다"], &["조", "타", "좋", "다"]),
    ];
    for (lyrics, expected) in cases {
        let groups = song_notes(lyrics);

        assert_eq!(romanize_notes(&groups).unwrap(), expected, "{lyrics:?}");
    }
}

#[test]
fn romanize_notes_leaves_notes_separated_by_rest() {
    let groups = vec![
        vec![Note { lyric: "국".into(), position: 0, duration: 480, ..Default::default() }],
        vec![Note { lyric: "물".into(), position: 960, duration: 480, ..Default::default() }],
    ];

    assert_eq!(romanize_notes(&groups).unwrap(), ["국", "물"]);
}

#[test]
fn wanakana_to_hiragana_matches_wanakana_net() {
    let cases = [
        ("ulo", "うぉ"),
        ("teli", "てぃ"),
        ("file", "ふぃぇ"),
        ("vu", "ゔ"),
        ("wo", "を"),
        ("nn", "んん"),
        ("kka", "っか"),
        ("k", "k"),
        ("a か", "あ か"),
        ("- か", "ー か"),
        ("kwa", "くぁ"),
        ("kwi", "kwい"),
        ("ヴ", "ゔ"),
        ("カka", "かか"),
        ("hwa", "hわ"),
        ("nwa", "んわ"),
    ];
    for (input, expected) in cases {
        assert_eq!(wanakana::to_hiragana(input), expected, "{input}");
    }
}

#[test]
fn korean_cbnn_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- ga@0 a n@360", "na@0 a d@360", "da@0 a -@420"]),
        (&["강", "물"], &["ga3@0 ang@360 ng -@320", "mu@0 ul@420"]),
        (&["안", "녕", "R"], &["- a@0 an@420", "nyeo@0 eong@420", "ng R@0"]),
        (&["학", "교"], &["- ha@0 ak@384", "ggy@0 o -@420"]),
        (&["ga", "na"], &["- ga@0 a n@360", "na@0 a -@420"]),
        (&["가|ga, a -"], &["ga@0 a -@420"]),
        (&["가|a a, xx, a R"], &["a a@0 xx@160 a R@420"]),
        (&["가", "a", "나"], &["- ga@0", "@0", "- na@0 a -@420"]),
        (&["!좋", "다."], &["- jo@0 ot@420", "- da@0 a -@420"]),
        (&["의", "사"], &["- i@0", "sa@0 a -@420"]),
        (&["닭", "이"], &["- da@0 al@360 l -@320", "gi@0 i -@420"]),
        (&["앉", "아", "요"], &["- a@0 an@360 n -@320", "ja@0", "yo@0 o -@420"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "- ga@0 a -@420"]),
        (&["가", ""], &["- ga@0", "@0"]),
        (&["tha", "가"], &["tha@0", "- ga@0 a -@420"]),
        (&["theong", "아"], &["theong@0", "@0 a -@420"]),
        (&["가", "va"], &["- ga@0", "va@0"]),
        (&["말", "라"], &["- ma@0 al@420", "r@0 a -@420"]),
        (&["할", "래"], &["- ha@0 al@420", "r@0 e -@420"]),
        (&["가", "R"], &["- ga@0", "a R@0"]),
        (&["아", "아"], &["@0", "a a@0 a -@420"]),
        (&["강", "아"], &["ga3@0 ang@420", "@0 a -@420"]),
        (&["ga", "R"], &["- ga@0", "error"]),
        (&["꽃", "잎"], &["gg@0", "chi@0 ip@420"]),
        (&["힣"], &["힣@0"]),
        (&["가", "a"], &["- ga@0", "@0 a -@420"]),
        (&["다", "무"], &["- da@0", "mu@0 u -@420"]),
        (&["다", "문"], &["- da@0", "mu@0 un@420"]),
        (&["다", "무", "R"], &["- da@0", "mu@0", "u R@0"]),
    ];
    assert_cases("KoreanCBNNPhonemizer", ROMAJA_ALIASES, cases);
}

#[test]
fn korean_cv_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- ga@0", "na@0", "da@0"]),
        (&["강", "물"], &["- ga@0 a ng@240", "mu@0 u l@420"]),
        (&["안", "녕", "R"], &["- a@0 aN@240", "nyeo@0 eo ng@420", "ng R@0"]),
        (&["학", "교"], &["- ha@0 a k@320", "ggyo@0"]),
        (&["ga", "na"], &["- ga@0", "na@0"]),
        (&["가|ga, a -"], &["ga@0 a -@420"]),
        (&["가|a a, xx, a R"], &["a a@0 xx@160 a R@420"]),
        (&["가", "a", "나"], &["- ga@0", "- a@0", "- na@0"]),
        (&["!좋", "다."], &["- jo@0 o t@420", "- da@0"]),
        (&["의", "사"], &["- eui@0", "sa@0"]),
        (&["닭", "이"], &["- da@0 a l@240", "gi@0"]),
        (&["앉", "아", "요"], &["- a@0 aN@240", "ja@0", "yo@0"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "- ga@0"]),
        (&["가", ""], &["- ga@0", "@0"]),
        (&["tha", "가"], &["tha@0", "- ga@0"]),
        (&["theong", "아"], &["theong@0", "- a@0"]),
        (&["가", "va"], &["- ga@0", "va@0"]),
        (&["말", "라"], &["- ma@0 a l@240", "ra@0"]),
        (&["할", "래"], &["- ha@0 a l@240", "re@0"]),
        (&["가", "R"], &["- ga@0", "a R@0"]),
        (&["아", "아"], &["- a@0", "a@0"]),
        (&["강", "아"], &["- ga@0 a ng@240", "a@0"]),
        (&["ga", "R"], &["- ga@0", "error"]),
        (&["꽃", "잎"], &["ggo@0", "chi@0 i p@420"]),
        (&["힣"], &["힣@0"]),
        (&["가", "a"], &["- ga@0", "- a@0"]),
        (&["다", "무"], &["- da@0", "mu@0"]),
        (&["다", "문"], &["- da@0", "mu@0 u n@420"]),
        (&["다", "무", "R"], &["- da@0", "mu@0", "u R@0"]),
    ];
    assert_cases("KoreanCVPhonemizer", ROMAJA_ALIASES, cases);
}

#[test]
fn korean_cvvc_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- ga@0 a n@360", "na@0 a d@360", "da@0 a R@420"]),
        (&["강", "물"], &["- ga@0 a ng@360 ng m@320", "mu@0 u l@420"]),
        (&["안", "녕", "R"], &["a@0 a n@384", "nyeo@0 eo ng@420", "ng R@0"]),
        (&["학", "교"], &["ha@0 a K@384", "kkyo@0 o R@420"]),
        (&["ga", "na"], &["- ga@0 a n@360", "na@0 a R@420"]),
        (&["가|ga, a -"], &["ga@0 a -@420"]),
        (&["가|a a, xx, a R"], &["a a@0 xx@160 a R@420"]),
        (&["가", "a", "나"], &["- ga@0", "- a@0", "- na@0 a R@420"]),
        (&["!좋", "다."], &["- jo@0 o t@420", "- da@0 a R@420"]),
        (&["의", "사"], &["- eui@0", "sa@0 a R@420"]),
        (&["닭", "이"], &["da@0 a l@384", "gi@0 i R@420"]),
        (&["앉", "아", "요"], &["a@0 a n@384", "ja@0", "a yo@0 o R@420"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "- ga@0 a R@420"]),
        (&["가", ""], &["- ga@0", "@0"]),
        (&["tha", "가"], &["tha@0", "ga@0 a R@420"]),
        (&["theong", "아"], &["theo@0 eo ng@420", "a@0 a R@420"]),
        (&["가", "va"], &["- ga@0", "va@0 a R@420"]),
        (&["말", "라"], &["ma@0 a l@384", "la@0 a R@420"]),
        (&["할", "래"], &["ha@0 a l@384", "le@0 e R@420"]),
        (&["가", "R"], &["- ga@0", "a R@0"]),
        (&["아", "아"], &["- a@0", "a a@0 a R@420"]),
        (&["강", "아"], &["- ga@0 a ng@420", "ng a@0 a R@420"]),
        (&["ga", "R"], &["- ga@0", "error"]),
        (&["꽃", "잎"], &["kko@0", "chi@0 i p@420"]),
        (&["힣"], &["힣@0"]),
        (&["가", "a"], &["- ga@0", "- a@0 a R@420"]),
        (&["다", "무"], &["- da@0", "mu@0 u R@420"]),
        (&["다", "문"], &["- da@0", "mu@0 u n@420"]),
        (&["다", "무", "R"], &["- da@0", "mu@0", "u R@0"]),
    ];
    assert_cases("KoreanCVVCPhonemizer", ROMAJA_ALIASES, cases);
}

#[test]
fn korean_cvc_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- ga@0 a n@420", "na@0 a d@420", "da@0"]),
        (&["강", "물"], &["- ga@0 ang@320", "mu@0 ul@320"]),
        (&["안", "녕", "R"], &["- a@0 an@320", "nyeo@0 eong@320", "ng R@0"]),
        (&["학", "교"], &["- ha@0 ak@240", "R@0"]),
        (&["ga", "na"], &["- ga@0 a n@422", "na@0"]),
        (&["가|ga, a -"], &["ga@0 a -@420"]),
        (&["가|a a, xx, a R"], &["a a@0 xx@160 a R@420"]),
        (&["가", "a", "나"], &["- ga@0", "R@0", "na@0"]),
        (&["!좋", "다."], &["- jo@0", "R@0"]),
        (&["의", "사"], &["- eui@0", "sa@0"]),
        (&["닭", "이"], &["- da@0 al@320", "gi@0"]),
        (&["앉", "아", "요"], &["- a@0 an@320", "ja@0", "a yo@0"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "ga@0"]),
        (&["가", ""], &["error", "error"]),
        (&["tha", "가"], &["tha@0", "ga@0"]),
        (&["theong", "아"], &["theong@0", "아@0"]),
        (&["가", "va"], &["- ga@0", "R@0"]),
        (&["말", "라"], &["- ma@0 al@320", "R@0"]),
        (&["할", "래"], &["- ha@0 al@320", "R@0"]),
        (&["가", "R"], &["- ga@0", "a R@0"]),
        (&["아", "아"], &["- a@0", "a a@0"]),
        (&["강", "아"], &["- ga@0 ang@320", "R@0"]),
        (&["ga", "R"], &["- ga@0", "a R@0"]),
        (&["꽃", "잎"], &["꼬@0", "R@0"]),
        (&["힣"], &["힣@0"]),
        (&["가", "a"], &["- ga@0", "R@0"]),
        (&["다", "무"], &["- da@0", "mu@0"]),
        (&["다", "문"], &["- da@0", "R@0"]),
        (&["다", "무", "R"], &["- da@0", "mu@0", "u R@0"]),
    ];
    assert_cases("KoreanCVCPhonemizer", ROMAJA_ALIASES, cases);
}

#[test]
fn korean_cvccv_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- ga@0", "a na@0", "a da@0 a -@420"]),
        (&["강", "물"], &["- ga@0 a ng@360", "ng mu@0 u l@420"]),
        (&["안", "녕", "R"], &["- a@0 a n@360", "n nyeo@0 eo ng@420", "R@0"]),
        (&["학", "교"], &["- ha@0 a k@360", "ggyo@0 o -@420"]),
        (&["ga", "na"], &["- ga@0", "a na@0 a -@420"]),
        (&["가|ga, a -"], &["ga@0 a -@420"]),
        (&["가|a a, xx, a R"], &["a a@0 xx@160 a R@420"]),
        (&["가", "a", "나"], &["- ga@0", "- a@0 a -@420", "- na@0 a -@420"]),
        (&["!좋", "다."], &["- jo@0 o t@360", "- da@0 a -@420"]),
        (&["의", "사"], &["- eui@0", "i sa@0 a -@420"]),
        (&["닭", "이"], &["- da@0 a l@360", "l gi@0 i -@420"]),
        (&["앉", "아", "요"], &["- a@0 a n@360", "n ja@0", "a yo@0 o -@420"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "- ga@0 a -@420"]),
        (&["가", ""], &["error", "error"]),
        (&["tha", "가"], &["tha@0", "- ga@0 a -@420"]),
        (&["theong", "아"], &["theong@0", "- a@0 a -@420"]),
        (&["가", "va"], &["- ga@0 a -@420", "va@0"]),
        (&["말", "라"], &["- ma@0 a l@360", "l la@0 a -@420"]),
        (&["할", "래"], &["- ha@0 a l@360", "l le@0 e -@420"]),
        (&["가", "R"], &["- ga@0 a -@420", "R@0"]),
        (&["아", "아"], &["- a@0", "a a@0 a -@420"]),
        (&["강", "아"], &["- ga@0 a ng@360", "ng a@0 a -@420"]),
        (&["ga", "R"], &["- ga@0 a -@420", "R@0"]),
        (&["꽃", "잎"], &["- ggo@0 o t@380", "chi@0 i P@420"]),
        (&["힣"], &["error"]),
        (&["가", "a"], &["- ga@0", "- a@0 a -@420"]),
        (&["다", "무"], &["- da@0", "a mu@0 u -@420"]),
        (&["다", "문"], &["- da@0", "a mu@0 u n@420"]),
        (&["다", "무", "R"], &["- da@0", "a mu@0 u -@420", "R@0"]),
    ];
    assert_cases("KoreanCVCCVPhonemizer", ROMAJA_ALIASES, cases);
}

#[test]
fn korean_vcv_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- ga@0", "a na@0", "a da@0"]),
        (&["강", "물"], &["- ga@0 a ng@300", "NG mu@0 u l@360"]),
        (&["안", "녕", "R"], &["- a@0 a n@300", "N nyeo@0 eo ng@300", "ng R@0"]),
        (&["학", "교"], &["- ha@0 a k@300", "- kkyo@0"]),
        (&["ga", "na"], &["- ga@0", "a na@0"]),
        (&["가|ga, a -"], &["- ga,@0 ga, -@360"]),
        (&["가|a a, xx, a R"], &["- a@0 a R@360"]),
        (&["가", "a", "나"], &["- ga@0", "a a@0", "a na@0"]),
        (&["!좋", "다."], &["- jo@0 o T@300", "- da@0"]),
        (&["의", "사"], &["- eui@0", "i sa@0"]),
        (&["닭", "이"], &["- da@0 a l@300", "L gi@0"]),
        (&["앉", "아", "요"], &["- a@0 a n@300", "N ja@0", "a yo@0"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "- ga@0"]),
        (&["가", ""], &["- ga@0", "error"]),
        (&["tha", "가"], &["tha@0", "a ga@0"]),
        (&["theong", "아"], &["theong@0", "아@0"]),
        (&["가", "va"], &["- ga@0", "va@0"]),
        (&["말", "라"], &["- ma@0 a l@300", "L ra@0"]),
        (&["할", "래"], &["- ha@0 a l@300", "L re@0"]),
        (&["가", "R"], &["- ga@0", "a R@0"]),
        (&["아", "아"], &["- a@0", "a a@0"]),
        (&["강", "아"], &["- ga@0 a ng@300", "ng a@0"]),
        (&["ga", "R"], &["- ga@0", "a R@0"]),
        (&["꽃", "잎"], &["- kko@0", "o chi@0 i P@360"]),
        (&["힣"], &["- hi@0 i T@360"]),
        (&["가", "a"], &["- ga@0", "a a@0"]),
        (&["다", "무"], &["- da@0", "a mu@0"]),
        (&["다", "문"], &["- da@0", "a mu@0 u N@360"]),
        (&["다", "무", "R"], &["- da@0", "a mu@0", "u R@0"]),
    ];
    assert_cases("KoreanVCVPhonemizer", ROMAJA_ALIASES, cases);
}

#[test]
fn ko_to_ja_phonemizer_matches_csharp() {
    let cases: &[Case] = &[
        (&["가", "나", "다"], &["- が@0", "a な@0", "だ@0"]),
        (&["강", "물"], &["- が@0 a ん@300", "む@0 u る@360"]),
        (&["안", "녕", "R"], &["- あ@0 a ん@300", "にょ@0 * ん@300", "n R@0"]),
        (&["학", "교"], &["は@0 a k@300", "きょ@0"]),
        (&["ga", "na"], &["- が@0", "a な@0"]),
        (&["가|ga, a -"], &["が、@0 ー@360"]),
        (&["가|a a, xx, a R"], &["- あ@0 a R@360"]),
        (&["가", "a", "나"], &["- が@0", "a あ@0", "a な@0"]),
        (&["!좋", "다."], &["じょ@0 と@300", "だ@0"]),
        (&["의", "사"], &["い@0", "さ@0"]),
        (&["닭", "이"], &["- だ@0 る@300", "ぎ@0"]),
        (&["앉", "아", "요"], &["- あ@0 a ん@300", "じゃ@0", "a よ@0"]),
        (&["R"], &["R@0"]),
        (&["-", "가"], &["-@0", "- が@0"]),
        (&["가", ""], &["- が@0", "error"]),
        (&["tha", "가"], &["tha@0", "가@0"]),
        (&["theong", "아"], &["theong@0", "아@0"]),
        (&["가", "va"], &["- が@0", "va@0"]),
        (&["말", "라"], &["- ま@0 る@300", "ら@0"]),
        (&["할", "래"], &["は@0 る@300", "れ@0"]),
        (&["가", "R"], &["- が@0", "a R@0"]),
        (&["아", "아"], &["- あ@0", "a あ@0"]),
        (&["강", "아"], &["- が@0 a ん@300", "あ@0"]),
        (&["ga", "R"], &["- が@0", "a R@0"]),
        (&["꽃", "잎"], &["こ@0", "ち@0 ぷ@360"]),
        (&["힣"], &["ひ@0 と@360"]),
        (&["가", "a"], &["- が@0", "a あ@0"]),
        (&["다", "무"], &["- だ@0", "a m@-58 む@0"]),
        (&["다", "문"], &["- だ@0", "a m@-58 む@0 * ん@360"]),
        (&["다", "무", "R"], &["- だ@0", "a m@-58 む@0", "u R@0"]),
    ];
    assert_cases("KOtoJAPhonemizer", KANA_ALIASES, cases);
}
