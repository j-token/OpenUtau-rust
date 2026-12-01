//! Ported `OpenUtau.Plugin.Builtin` phonemizers. Factory ids are the C# full type names, so projects
//! and preferences written by OpenUtau keep resolving to the same phonemizer.

pub mod arpasing_plus;
pub mod cantonese;
pub mod chinese;
pub mod chinese_cvv_plus;
pub mod chinese_vcv;
pub mod en_to_ja;
pub mod en_xsampa;
pub mod english;
pub mod english_cpv;
pub mod english_vccv;
pub mod es_to_ja;
pub mod japanese;
pub mod french;
pub mod french_cvvc;
pub mod german;
pub mod italian;
pub mod ko_to_ja;
pub mod korean_cbnn;
pub mod korean_cv;
pub mod korean_cvc;
pub mod korean_cvccv;
pub mod korean_cvvc;
pub mod korean_vcv;
pub mod polish;
pub mod portuguese;
#[cfg(debug_assertions)]
pub mod presamp_sample;
pub mod russian;
pub mod simple_voicevox_en_to_ja;
pub mod spanish;
pub mod spanish_vccv;
mod syllable_helpers;
pub mod thai_turkish;
mod vietnamese;
pub mod vietnamese_cvvc;
pub mod vietnamese_vcv;
pub mod vietnamese_vina;
mod voicevox_utils;
#[cfg(test)]
mod korean_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_western;
#[cfg(test)]
mod to_ja_tests;

use openutau_core::api::{default_phonemizer_factory, register_factories, PhonemizerFactory};

use crate::base::phoneme_based::PhonemeBasedPhonemizer;

const NAMESPACE: &str = "OpenUtau.Plugin.Builtin";

fn factory(
    class: &str,
    name: &str,
    tag: &str,
    author: &str,
    language: &str,
    create: impl Fn() -> Box<dyn openutau_core::api::Phonemizer> + Send + Sync + 'static,
) -> PhonemizerFactory {
    PhonemizerFactory::new(&format!("{NAMESPACE}.{class}"), name, tag, author, language, create)
}

pub fn builtin_factories() -> Vec<PhonemizerFactory> {
    vec![
        factory("JapaneseVCVPhonemizer", "Japanese VCV Phonemizer (legacy)", "JA VCV", "", "JA", || {
            Box::new(japanese::JapaneseVcvPhonemizer::default())
        }),
        factory("JapaneseCVVCPhonemizer", "Japanese CVVC Phonemizer (legacy)", "JA CVVC", "TUBS", "JA", || {
            Box::new(japanese::JapaneseCvvcPhonemizer::default())
        }),
        factory("JapanesePresampPhonemizer", "Japanese presamp Phonemizer", "JA VCV & CVVC", "Maiko", "JA", || {
            Box::new(japanese::JapanesePresampPhonemizer::default())
        }),
        factory("ArpasingPhonemizer", "English Arpasing Phonemizer", "EN ARPA", "", "EN", || {
            Box::new(PhonemeBasedPhonemizer::new(english::Arpasing))
        }),
        factory("ArpasingPlusPhonemizer", "Arpasing+ Phonemizer", "EN ARPA+", "Cadlaxa", "EN", || {
            Box::new(arpasing_plus::ArpasingPlusPhonemizer::arpasing_plus())
        }),
        factory("FilipinoPhonemizer", "Filipino Phonemizer", "FIL VCV & CVVC", "Cadlaxa", "FIL", || {
            Box::new(arpasing_plus::ArpasingPlusPhonemizer::filipino())
        }),
        factory("EnXSampaPhonemizer", "English X-SAMPA phonemizer", "EN X-SAMPA", "Lotte V", "EN", || {
            Box::new(en_xsampa::en_xsampa_phonemizer())
        }),
        factory("ChineseCVVMonophonePhonemizer", "Chinese CVV (十月式整音扩张) Phonemizer", "ZH CVV", "", "ZH", || {
            Box::new(chinese::chinese_cvv_phonemizer())
        }),
        factory("ChineseCVVCPhonemizer", "Chinese CVVC Phonemizer", "ZH CVVC", "", "ZH", || {
            Box::new(chinese::ChineseCvvcPhonemizer::default())
        }),
        factory("ChineseCVVPlusPhonemizer", "Chinese CVV Plus Phonemizer", "ZH CVV+", "2xxbin", "ZH", || {
            Box::new(chinese_cvv_plus::chinese_cvv_plus_phonemizer())
        }),
        factory("ChineseVCVPhonemizer", "Chinese VCV Phonemizer", "ZH VCV", "樗儿", "ZH", || {
            Box::new(chinese_vcv::chinese_vcv_phonemizer())
        }),
        factory("CantoneseCVVCPhonemizer", "Cantonese CVVC Phonemizer", "ZH-YUE CVVC", "Lotte V", "ZH-YUE", || {
            Box::new(cantonese::cantonese_cvvc_phonemizer())
        }),
        factory("CantoneseSyoPhonemizer", "Cantonese Syo-Style Phonemizer", "ZH-YUE SYO", "Lotte V", "ZH-YUE", || {
            Box::new(cantonese::cantonese_syo_phonemizer())
        }),
        factory("PolishCVCPhonemizer", "Polish CVC Phonemizer", "PL CVC", "Heiden.BZR", "PL", || {
            Box::new(polish::polish_cvc_phonemizer())
        }),
        factory("RussianCVCPhonemizer", "Russian CVC Phonemizer", "RU CVC", "Heiden.BZR", "RU", || {
            Box::new(russian::russian_cvc_phonemizer())
        }),
        factory("RussianVCCVPhonemizer", "Russian VCCV Phonemizer", "RU VCCV", "Heiden.BZR", "RU", || {
            Box::new(russian::russian_vccv_phonemizer())
        }),
        factory("BrazilianPortugueseCVCPhonemizer", "Brazilian Portuguese CVC Phonemizer", "PT-BR CVC", "HAI-D", "PT", || {
            Box::new(portuguese::brazilian_portuguese_cvc_phonemizer())
        }),
        factory("ItalianCVVCPhonemizer", "Italian CVVC Phonemizer", "IT CVVC", "DJ-001", "IT", || {
            Box::new(italian::ItalianCvvcPhonemizer::default())
        }),
        factory("ItalianSyllableBasedPhonemizer", "Italian Syllable-Based Phonemizer", "IT SYL", "Lotte V", "IT", || {
            Box::new(italian::italian_syllable_based_phonemizer())
        }),
        factory("SpanishMakkusanPhonemizer", "Spanish Makkusan Phonemizer", "ES MAKKU", "Lotte V", "ES", || {
            Box::new(spanish::spanish_makkusan_phonemizer())
        }),
        factory("SpanishSyllableBasedPhonemizer", "Spanish Syllable-Based Phonemizer", "ES SYL", "Lotte V", "ES", || {
            Box::new(spanish::spanish_syllable_based_phonemizer())
        }),
        factory("SpanishVCCVPhonemizer", "Spanish VCCV Phonemizer", "ES VCCV", "Lotte V", "ES", || {
            Box::new(spanish_vccv::spanish_vccv_phonemizer())
        }),
        factory("FrenchCMUSphinxPhonemizer", "French CMUSphinx Phonemizer", "FR SPHINX", "", "FR", || {
            Box::new(PhonemeBasedPhonemizer::new(french::FrenchCmuSphinx))
        }),
        factory("FrenchCVVCPhonemizer", "French CVVC Phonemizer", "FR CVVC", "Mim", "FR", || {
            Box::new(french_cvvc::french_cvvc_phonemizer())
        }),
        factory("FrenchVCCVPhonemizer", "French VCCV m2RUg Phonemizer", "FR VCCV", "Mim", "FR", || {
            Box::new(french::french_vccv_phonemizer())
        }),
        factory("GermanDiphonePhonemizer", "German Diphone Phonemizer", "DE DIPHONE", "Lotte V", "DE", || {
            Box::new(PhonemeBasedPhonemizer::new(german::GermanDiphone))
        }),
        factory("GermanVCCVPhonemizer", "German VCCV Phonemizer", "DE VCCV", "Lotte V", "DE", || {
            Box::new(german::german_vccv_phonemizer())
        }),
        factory("EnglishVCCVPhonemizer", "English VCCV Phonemizer", "EN VCCV", "cubialpha & Mim", "EN", || {
            Box::new(english_vccv::EnglishVccvPhonemizer::default())
        }),
        factory("EnglishCpVPhonemizer", "English C+V Phonemizer", "EN C+V", "Cadlaxa", "EN", || {
            Box::new(english_cpv::english_cpv_phonemizer())
        }),
        factory("KoreanCBNNPhonemizer", "Korean CBNN Phonemizer", "KO CBNN", "EX3", "KO", || {
            Box::new(korean_cbnn::KoreanCbnnPhonemizer::default())
        }),
        factory("KoreanCVPhonemizer", "Korean CV Phonemizer", "KO CV", "EX3", "KO", || {
            Box::new(korean_cv::KoreanCvPhonemizer::default())
        }),
        factory("KoreanCVCPhonemizer", "KoreanCVCPhonemizer", "KO CVC", "NANA", "KO", || {
            Box::new(korean_cvc::KoreanCvcPhonemizer::default())
        }),
        factory("KoreanCVVCPhonemizer", "Korean CVVC Phonemizer", "KO CVVC", "RYUUSEI & EX3", "KO", || {
            Box::new(korean_cvvc::KoreanCvvcPhonemizer::default())
        }),
        factory("KoreanCVCCVPhonemizer", "Korean CVCCV Phonemizer", "KO CVCCV", "RYUUSEI", "KO", || {
            Box::new(korean_cvccv::KoreanCvccvPhonemizer::default())
        }),
        factory("KoreanVCVPhonemizer", "Korean VCV Phonemizer", "KO VCV", "ldc", "KO", || {
            Box::new(korean_vcv::KoreanVcvPhonemizer::default())
        }),
        factory("KOtoJAPhonemizer", "KO to JA Phonemizer", "KO to JA", "Lotte V", "KO", || {
            Box::new(ko_to_ja::KoToJaPhonemizer::default())
        }),
        factory("ENtoJAPhonemizer", "English to Japanese Phonemizer", "EN to JA", "TUBS, Cadlaxa", "EN", || {
            Box::new(en_to_ja::en_to_ja_phonemizer())
        }),
        factory("FILtoJAPhonemizer", "Filipino to Japanese Phonemizer", "FIL to JA", "Cadlaxa", "FIL", || {
            Box::new(en_to_ja::fil_to_ja_phonemizer())
        }),
        factory("EStoJAPhonemizer", "Spanish to Japanese Phonemizer", "ES to JA", "Lotte V", "ES", || {
            Box::new(es_to_ja::es_to_ja_phonemizer())
        }),
        PhonemizerFactory::new(
            "OpenUtau.Core.Voicevox.SimpleVoicevoxENtoJAPhonemizer",
            "Simple Voicevox ENtoJA Phonemizer",
            "S-VOICEVOX EN to JA",
            "TUBS & ROKU10SHI",
            "EN",
            || Box::new(simple_voicevox_en_to_ja::simple_voicevox_en_to_ja_phonemizer()),
        ),
        factory("ThaiVCCVPhonemizer", "Thai VCCV Phonemizer", "TH VCCV", "PRINTmov", "TH", || {
            Box::new(thai_turkish::ThaiVccvPhonemizer::default())
        }),
        factory("TurkishCVVCPhonemizer", "Turkish CVVC Phonemizer", "TR CVVC", "ise", "TR", || {
            Box::new(thai_turkish::TurkishCvvcPhonemizer::default())
        }),
        factory("VietnameseCVVCPhonemizer", "Vietnamese CVVC Phonemizer", "VIE CVVC", "Jani Tran", "VI", || {
            Box::new(vietnamese_cvvc::VietnameseCvvcPhonemizer::default())
        }),
        factory("VietnameseVCVPhonemizer", "Vietnamese VCV Phonemizer", "VIE VCV", "Jani Tran", "VI", || {
            Box::new(vietnamese_vcv::VietnameseVcvPhonemizer::default())
        }),
        factory("VietnameseVINAPhonemizer", "Vietnamese VINA Phonemizer", "VIE VINA", "Jani Tran - Hoang Phuc", "VI", || {
            Box::new(vietnamese_vina::VietnameseVinaPhonemizer::default())
        }),
        #[cfg(debug_assertions)]
        factory("PresampSamplePhonemizer", "Presamp Sample Phonemizer", "ZH CVVC", "", "ZH", || {
            Box::new(presamp_sample::PresampSamplePhonemizer::default())
        }),
    ]
}

/// Registers the default phonemizer and every ported built-in phonemizer.
pub fn register_builtin_phonemizers() {
    register_factories(std::iter::once(default_phonemizer_factory()).chain(builtin_factories()));
}
