//! Ports of `OpenUtau.Test/Plugins/*Test.cs` for the ported phonemizers.

use openutau_core::api::{default_phonemizer_factory, Note, Phonemizer, PhonemizerContext};
use openutau_core::ustx::MissingSinger;

use super::cantonese::{cantonese_cvvc_phonemizer, cantonese_syo_phonemizer};
use super::chinese::{chinese_cvv_phonemizer, ChineseCvvcPhonemizer};
use super::chinese_vcv::chinese_vcv_phonemizer;
use super::en_xsampa::en_xsampa_phonemizer;
use super::english::Arpasing;
use super::japanese::{JapaneseCvvcPhonemizer, JapanesePresampPhonemizer, JapaneseVcvPhonemizer};
use crate::base::phoneme_based::PhonemeBasedPhonemizer;
use crate::test_support::{
    multi_phoneme_notes, run_groups, run_phonemize_test, same_alts_tones_colors_test, same_phoneme_params, NoteParams,
    TestSinger,
};

fn note(lyric: &'static str, color: &'static str, tone: &'static str, hint: &'static str) -> NoteParams {
    NoteParams { lyric, hint: Some(hint), tone, phonemes: same_phoneme_params(1, 0, 0, color) }
}

fn n(lyric: &'static str) -> NoteParams {
    note(lyric, "", "C4", "")
}

fn nc(lyric: &'static str, color: &'static str) -> NoteParams {
    note(lyric, color, "C4", "")
}

fn run_multi(phonemizer: &mut dyn Phonemizer, singer: &str, inputs: &[NoteParams], expected: &[&str]) {
    let groups = multi_phoneme_notes(inputs);
    let lyrics: Vec<&str> = inputs.iter().map(|i| i.lyric).collect();
    assert_eq!(run_groups(phonemizer, singer, &groups), expected, "lyrics {lyrics:?}");
}

#[test]
fn ja_vcv_phonemize() {
    let cases: [(&[&str], &[&str], &[&str], &[&str]); 4] = [
        (&["あ", "+", "あ", "-"], &["C4", "C4", "C4", "C4"], &["", "", "Clear", ""], &["- あA3", "a あCA3", "-"]),
        (
            &["お", "にょ", "ひょ", "みょ", "びょ", "ぴょ", "りょ"],
            &["A3", "C4", "D4", "E4", "F4", "G3", "F3"],
            &["", "Clear", "", "", "Whisper", "", ""],
            &["- おA3", "o にょCA3", "o ひょD4", "o みょD4", "o びょWD4", "o ぴょA3", "o りょA3"],
        ),
        (&["- ず", "u と", "o R"], &["A3", "C4", "D4"], &["", "", ""], &["- ずA3", "u とA3", "o RD4"]),
        (
            &["\u{304c}", "\u{304b}\u{3099}", "\u{30f4}", "\u{30a6}\u{3099}"],
            &["A3", "C4", "D4", "E4"],
            &["", "", "", ""],
            &["- がA3", "a がA3", "a ヴD4", "u ヴD4"],
        ),
    ];
    for (lyrics, tones, colors, expected) in cases {
        run_phonemize_test(&mut JapaneseVcvPhonemizer::default(), "ja_vcv", lyrics, tones, colors, expected);
    }
}

#[test]
fn ja_cvvc_phonemize() {
    let cases: [(&[&str], &[&str], &[&str], &[&str]); 3] = [
        (&["あ", "+", "あ", "-"], &["C4", "C4", "C4", "C4"], &["", "", "弱", ""], &["- あ_C4", "a あ_弱C4", "-"]),
        (
            &["ラ", "リ", "ル", "ら"],
            &["C4", "C4", "C4", "C4"],
            &["", "", "", ""],
            &["ラ_C4", "a ly_C4", "リ_C4", "i l_C4", "ル_C4", "u r_C4", "ら_C4"],
        ),
        (
            &["\u{304c}", "\u{304b}\u{3099}", "\u{30f4}", "\u{30a6}\u{3099}"],
            &["A3", "C4", "D4", "E4"],
            &["", "", "", ""],
            &["が_A3", "a g_A3", "が_C4", "a v_C4", "ヴ_C4", "u v_C4", "ヴ_F4"],
        ),
    ];
    for (lyrics, tones, colors, expected) in cases {
        run_phonemize_test(&mut JapaneseCvvcPhonemizer::default(), "ja_cvvc", lyrics, tones, colors, expected);
    }
}

#[test]
fn ja_cvvc_vc_uses_its_own_voice_color() {
    let inputs = [
        NoteParams { lyric: "あ", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, ""), (0, 0, "強")] },
        n("か"),
    ];

    run_multi(&mut JapaneseCvvcPhonemizer::default(), "ja_cvvc", &inputs, &["- あ_C4", "a k_強B3", "か_C4"]);
}

fn presamp(singer: &str, inputs: &[NoteParams], expected: &[&str]) {
    run_multi(&mut JapanesePresampPhonemizer::default(), singer, inputs, expected);
}

#[test]
fn ja_presamp_general() {
    presamp("ja_vcv_integration", &[n("あ"), n("+"), n("あ"), n("+~"), n("R")], &["- あ", "a あ", "a R"]);
    presamp(
        "ja_vcv_integration",
        &[n("\u{304c}"), n("\u{304b}\u{3099}"), n("\u{30f4}"), n("\u{30a6}\u{3099}")],
        &["- が", "a が", "a ヴ", "u ヴ"],
    );
    presamp(
        "ja_cvvc_integration",
        &[n("ri"), n("p"), n("re"), n("i"), n("s")],
        &["り", "i p", "p", "れ", "e い", "i s"],
    );
    presamp(
        "ja_vcv_integration",
        &[nc("あ", "cvvc"), note("", "cvvc", "C4", "か"), n("さ"), note("し", "vcv", "C4", "- た"), nc("な", "vcv"), n("R")],
        &["- あ_CVVC_C4", "か_CVVC_C4", "a さ", "- た_VCV_D4", "a な_VCV_D4", "a R"],
    );
    presamp(
        "ja_vcv_integration",
        &[nc("あ", "cvvc"), nc("しぁ", "cvvc"), n("さ"), nc("ぬぃ", "vcv"), nc("な", "vcv")],
        &["- あ_CVVC_C4", "しぁ", "a さ", "a ぬぃ_VCV_D4", "i な_VCV_D4"],
    );
    presamp(
        "ja_vcv_integration",
        &[
            NoteParams { lyric: "あ", hint: Some(""), tone: "G4", phonemes: vec![(-1, 0, "vcv")] },
            NoteParams { lyric: "か", hint: Some(""), tone: "G4", phonemes: vec![(-1, 0, "vcv")] },
            note("さ", "vcv", "G4", ""),
            NoteParams { lyric: "た", hint: Some(""), tone: "G4", phonemes: vec![(0, 2, "vcv")] },
            NoteParams { lyric: "ん", hint: Some(""), tone: "G4", phonemes: vec![(0, 2, "vcv")] },
        ],
        &["- あ_VCV_D4", "a か_VCV_D4", "a さ_VCV_G4", "a た_VCV_G4", "a ん2_VCV_G4"],
    );
}

#[test]
fn ja_presamp_cv() {
    presamp("ja_cv_integration", &[n("あ"), n("か"), n("さ"), n("た"), n("な")], &["あ", "か", "さ", "た", "な"]);
    presamp(
        "ja_cv_integration",
        &[n("あ"), n("か"), nc("さ", "cv"), note("た", "cv", "G4", ""), note("な", "cv", "G4", "")],
        &["あ", "か", "さ_CV_C4", "た_CV_G4", "な_CV_G4"],
    );
    presamp(
        "ja_cv_integration",
        &[n("あ"), nc("か", "cvvc"), nc("さ", "cvvc"), nc("た", "vcv"), nc("な", "cv"), nc("R", "cv")],
        &["あ", "か_CVVC_C4", "a s_CVVC_C4", "さ_CVVC_C4", "a た_VCV_D4", "な_CV_C4", "R"],
    );
    presamp(
        "ja_cv_integration",
        &[
            n("あ"),
            n("あ・"),
            nc("か", "cvvc"),
            nc("あ・", "cvvc"),
            nc("か", "cvvc"),
            nc("あ・", "vcv"),
            nc("た", "vcv"),
            nc("あ・", "vcv"),
            nc("R", "vcv"),
        ],
        &[
            "あ", "あ", "か_CVVC_C4", "a ・_CVVC_C4", "・ あ_CVVC_C4", "a k_CVVC_C4", "か_CVVC_C4", "a あ・_VCV_D4",
            "a た_VCV_D4", "a あ・_VCV_D4", "a R_VCV_D4",
        ],
    );
}

#[test]
fn ja_presamp_cvvc() {
    presamp(
        "ja_cvvc_integration",
        &[n("あ"), n("あ"), n("っ"), n("か"), n("さ"), n("a t"), n("た"), n("な")],
        &["- あ", "a あ", "a k", "か", "a s", "さ", "a t", "た", "a n", "な"],
    );
    presamp("ja_cvvc_integration", &[n("さ"), n("さ")], &["- s", "さ", "a s", "さ"]);
    presamp(
        "ja_cvvc_integration",
        &[
            n("あ"),
            NoteParams { lyric: "か", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, ""), (0, 0, "cvvc")] },
            note("さ", "cvvc", "F4", ""),
            NoteParams { lyric: "た", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, "cvvc"), (0, 0, "")] },
            nc("な", "cvvc"),
        ],
        &["- あ", "a k", "か", "a s_CVVC_C4", "さ_CVVC_F4", "a t_CVVC_F4", "た_CVVC_C4", "a n", "な_CVVC_C4"],
    );
    presamp(
        "ja_cvvc_integration",
        &[n("あ"), nc("か", "cvvc"), nc("さ", "cvvc"), nc("た", "vcv"), nc("な", "cv"), n("R")],
        &["- あ", "a k", "か_CVVC_C4", "a s_CVVC_C4", "さ_CVVC_C4", "a た_VCV_D4", "な_CV_C4", "a R"],
    );
    presamp(
        "ja_cvvc_integration",
        &[n("あ"), n("か"), n("n s"), n("さ"), n("n t"), nc("た", "cvvc"), nc("な", "cvvc"), n("i R")],
        &["- あ", "a k", "か", "n s", "さ", "n t", "た_CVVC_C4", "a n_CVVC_C4", "な_CVVC_C4", "i R"],
    );
    presamp(
        "ja_cvvc_integration",
        &[
            n("あ"),
            n("あ・"),
            n("あ"),
            n("・"),
            n("あ"),
            nc("か", "cvvc"),
            nc("あ・", "cvvc"),
            nc("か", "cvvc"),
            nc("あ・", "vcv"),
            nc("た", "vcv"),
            nc("あ・", "vcv"),
            nc("R", "vcv"),
        ],
        &[
            "- あ", "a ・", "・ あ", "a あ", "a ・", "・ あ", "a k", "か_CVVC_C4", "a ・_CVVC_C4", "・ あ_CVVC_C4",
            "a k_CVVC_C4", "か_CVVC_C4", "a あ・_VCV_D4", "a た_VCV_D4", "a あ・_VCV_D4", "a R_VCV_D4",
        ],
    );
}

#[test]
fn ja_presamp_vcv() {
    presamp(
        "ja_vcv_integration",
        &[n("あ"), n("あ"), n("っ"), n("か"), n("さ"), n("た"), n("R")],
        &["- あ", "a あ", "っ", "- か", "a さ", "a た", "a R"],
    );
    presamp(
        "ja_vcv_integration",
        &[
            n("あ"),
            NoteParams { lyric: "か", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, "vcv"), (0, 0, "cvvc")] },
            note("さ", "vcv", "F4", ""),
            NoteParams { lyric: "た", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, ""), (0, 0, "cvvc")] },
            nc("な", "vcv"),
        ],
        &["- あ", "a か_VCV_D4", "a さ_VCV_D4", "a た", "a な_VCV_D4"],
    );
    presamp(
        "ja_vcv_integration",
        &[n("あ"), nc("か", "cvvc"), n("さ"), nc("た", "vcv"), nc("な", "cv"), n("R")],
        &["- あ", "か_CVVC_C4", "a さ", "a た_VCV_D4", "な_CV_C4", "a R"],
    );
    presamp(
        "ja_vcv_integration",
        &[n("あ"), n("i か"), n("i さ"), n("i た"), n("- な"), n("u R")],
        &["- あ", "i か", "i さ", "i た", "- な", "u R"],
    );
    presamp(
        "ja_vcv_integration",
        &[n("あ"), n("あ・"), nc("か", "cvvc"), nc("あ・", "cvvc"), nc("た", "vcv"), nc("あ・", "vcv"), n("R")],
        &["- あ", "a あ・", "か_CVVC_C4", "a ・_CVVC_C4", "・ あ_CVVC_C4", "a た_VCV_D4", "a あ・_VCV_D4", "a R"],
    );
}

#[test]
fn ja_presamp_xsampa() {
    presamp(
        "ja_presamp",
        &[n("あ"), n("あ"), n("っ"), n("ひゃ"), n("さ"), n("ちゃ"), n("にゃ")],
        &["- あ_XS", "a あ_XS", "a C_XS", "ひゃ_XS", "a s_XS", "さ_XS", "a tS_XS", "ちゃ_XS", "a J_XS", "にゃ_XS"],
    );
}

fn arpasing() -> PhonemeBasedPhonemizer<Arpasing> {
    PhonemeBasedPhonemizer::new(Arpasing)
}

#[test]
fn en_arpa_phonemize() {
    run_phonemize_test(
        &mut arpasing(),
        "en_arpa",
        &["good", "morning"],
        &["C4", "C4"],
        &["", ""],
        &["- g_3", "g uh_3", "uh d_3", "d m_3", "m ao_3", "ao r_3", "r n_3", "n ih_3", "ih ng_3", "ng -_3"],
    );
    run_phonemize_test(
        &mut arpasing(),
        "en_arpa",
        &["good", "morning", "-"],
        &["A3", "F4", "C4"],
        &["", "", ""],
        &["- g_3", "g uh_3", "uh d_3", "d m_3", "m ao", "ao r", "r n", "n ih", "ih ng", "ng -_3"],
    );
}

#[test]
fn en_arpa_phoneme_colors() {
    let inputs =
        [NoteParams { lyric: "hi", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, ""), (0, 0, "Whisper"), (0, 0, "")] }];

    run_multi(&mut arpasing(), "en_arpa", &inputs, &["- hh_3", "hh ay_W", "ay -_3"]);
}

#[test]
fn en_arpa_hints() {
    let cases: [(&str, &str, &[&str]); 4] = [
        ("read", "", &["- r_3", "r eh_3", "eh d_3", "d -_3"]),
        ("read", "r iy d", &["- r_3", "r iy_3", "iy d_3", "d -_3"]),
        ("asdfjkl", "r iy d", &["- r_3", "r iy_3", "iy d_3", "d -_3"]),
        ("", "r iy d", &["- r_3", "r iy_3", "iy d_3", "d -_3"]),
    ];
    for (lyric, hint, expected) in cases {
        let inputs = [NoteParams { lyric, hint: Some(hint), tone: "C4", phonemes: same_phoneme_params(4, 0, 0, "") }];
        run_multi(&mut arpasing(), "en_arpa", &inputs, expected);
    }
}

#[test]
fn en_xsampa_basic() {
    let cases: [(&str, &[&str]); 2] = [
        ("en_delta0", &["- maI", "aI t", "tE", "E st-"]),
        ("en_delta7", &["ma", "a -", "I t", "tE", "E s", "s t-"]),
    ];
    for (singer, expected) in cases {
        same_alts_tones_colors_test(&mut en_xsampa_phonemizer(), singer, &["my", "test"], expected, "C4", "");
    }
}

#[test]
fn en_xsampa_tone_shift() {
    let inputs = [NoteParams { lyric: "hi", hint: Some(""), tone: "C4", phonemes: vec![(0, 0, ""), (12, 0, "")] }];

    run_multi(&mut en_xsampa_phonemizer(), "en_delta0", &inputs, &["- haI", "aI -_H"]);
}

#[test]
fn en_xsampa_hints() {
    let cases: [(&str, &str, &[&str]); 4] = [
        ("read", "", &["- rE", "E d-"]),
        ("read", "r i d", &["- ri", "i d-"]),
        ("asdfjkl", "r i d", &["- ri", "i d-"]),
        ("", "r i d", &["- ri", "i d-"]),
    ];
    for (lyric, hint, expected) in cases {
        let inputs = [NoteParams { lyric, hint: Some(hint), tone: "C4", phonemes: same_phoneme_params(4, 0, 0, "") }];
        run_multi(&mut en_xsampa_phonemizer(), "en_delta0", &inputs, expected);
    }
}

#[test]
fn zh_cvvc_phonemize() {
    let cases: [(&[&str], &[&str], &[&str]); 4] = [
        (&["zha", "+", "a", "R"], &["C4", "C4", "C4", "C4"], &["zhaC#4", "a aC#4", "a RC#4"]),
        (&["zha", "+", "a", "R"], &["B4", "B4", "B4", "B4"], &["- zhaA#4", "a aA#4", "a RA#4"]),
        (&["ni", "hao", "R"], &["F4", "C4", "C4"], &["- niF4", "i hF4", "haoC#4", "ao RC#4"]),
        (
            &["鸡", "ni", "tai", "美"],
            &["F4", "F4", "F4", "F4"],
            &["- jiF4", "i nyF4", "niF4", "i tF4", "taiF4", "ai mF4", "meiF4", "ei RF4"],
        ),
    ];
    for (lyrics, tones, expected) in cases {
        let colors = vec![""; lyrics.len()];
        run_phonemize_test(&mut ChineseCvvcPhonemizer::default(), "zh_cvvc", lyrics, tones, &colors, expected);
    }
}

#[test]
fn smoke_every_phonemizer_tolerates_missing_singers_and_phonemizes_a_dummy_note() {
    let constructors: Vec<Box<dyn Fn() -> Box<dyn Phonemizer>>> = vec![
        Box::new(|| default_phonemizer_factory().create()),
        Box::new(|| Box::new(arpasing())),
        Box::new(|| Box::new(JapaneseCvvcPhonemizer::default())),
        Box::new(|| Box::new(JapaneseVcvPhonemizer::default())),
        Box::new(|| Box::new(JapanesePresampPhonemizer::default())),
        Box::new(|| Box::new(chinese_cvv_phonemizer())),
        Box::new(|| Box::new(en_xsampa_phonemizer())),
        Box::new(|| Box::new(ChineseCvvcPhonemizer::default())),
        // ChineseCVVPlusPhonemizer is left out: like C#, it writes zhcvvplus.yaml into the dummy
        // singer's empty location, the working directory.
        Box::new(|| Box::new(chinese_vcv_phonemizer())),
        Box::new(|| Box::new(cantonese_cvvc_phonemizer())),
        Box::new(|| Box::new(cantonese_syo_phonemizer())),
    ];
    let ctx = PhonemizerContext::default();
    let notes = [Note { lyric: "a".into(), duration: 480, position: 240, tone: 60, ..Default::default() }];
    for create in constructors {
        let mut phonemizer = create();

        phonemizer.set_singer(Some(MissingSinger::create("Unloaded"))).unwrap();
        phonemizer.set_singer(None).unwrap();
        phonemizer.set_singer(Some(TestSinger::dummy())).unwrap();
        let result = phonemizer.process(&notes, None, None, None, None, &[], &ctx);

        assert!(result.is_ok(), "{:?}", result.err());
    }
}

#[test]
fn register_builtin_phonemizers_uses_csharp_type_names_as_ids() {
    super::register_builtin_phonemizers();

    let factory = openutau_core::api::find_factory("OpenUtau.Plugin.Builtin.JapaneseVCVPhonemizer").unwrap();

    assert_eq!(factory.name, "Japanese VCV Phonemizer (legacy)");
    assert_eq!(factory.tag, "JA VCV");
    assert_eq!(factory.language, "JA");
    assert!(openutau_core::api::find_factory(openutau_core::api::DEFAULT_PHONEMIZER_ID).is_some());
}

#[test]
fn chinese_and_cantonese_factories_match_csharp_attributes() {
    let expected = [
        ("ChineseCVVPlusPhonemizer", "Chinese CVV Plus Phonemizer", "ZH CVV+", "2xxbin", "ZH"),
        ("ChineseVCVPhonemizer", "Chinese VCV Phonemizer", "ZH VCV", "樗儿", "ZH"),
        ("CantoneseCVVCPhonemizer", "Cantonese CVVC Phonemizer", "ZH-YUE CVVC", "Lotte V", "ZH-YUE"),
        ("CantoneseSyoPhonemizer", "Cantonese Syo-Style Phonemizer", "ZH-YUE SYO", "Lotte V", "ZH-YUE"),
    ];
    let factories = super::builtin_factories();

    for (class, name, tag, author, language) in expected {
        let id = format!("OpenUtau.Plugin.Builtin.{class}");
        let factory = factories.iter().find(|f| f.id == id).unwrap_or_else(|| panic!("{id} missing"));
        assert_eq!((factory.name.as_str(), factory.tag.as_str(), factory.author.as_str(), factory.language.as_str()), (name, tag, author, language));
    }
}
