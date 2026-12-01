//! Test harness mirroring `OpenUtau.Test/Plugins/PhonemizerTestBase.cs`, with test voicebanks loaded
//! by the real `ClassicSinger`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use openutau_classic::{voicebank_loader, ClassicSinger, Oto, OtoSet, Voicebank};
use openutau_core::api::{Note, PhonemeAttributes, Phonemizer, PhonemizerContext};
use openutau_core::ustx::{abbr, ExpressionTable, Singer, SingerRef, UExpressionDescriptor};
use openutau_core::util::music_math;

pub fn test_files_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../OpenUtau.Test/Files")
}

pub struct TestSinger;

impl TestSinger {
    /// `PhonemizerTestBase.RunPhonemizeTest`'s singer: `OpenUtau.Test/Files/<name>` loaded as in tests.
    pub fn load(name: &str) -> SingerRef {
        voicebank_loader::set_is_test(true);
        let base_path = test_files_dir();
        let voicebank = Voicebank::new(base_path.join(name).join("character.txt"), base_path);
        let singer = ClassicSinger::new(voicebank);
        singer.ensure_loaded();
        singer
    }

    /// A fresh voicebank under the temp dir whose oto.ini has one entry per alias.
    pub fn temp(name: &str, aliases: &[&str]) -> SingerRef {
        voicebank_loader::set_is_test(true);
        let base_path = std::env::temp_dir().join("openutau-phonemizers-tests");
        let dir = base_path.join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("character.txt"), format!("name={name}\r\n")).unwrap();
        let oto: String = aliases.iter().enumerate().map(|(i, alias)| format!("{i}.wav={alias},0,0,0,0,0\r\n")).collect();
        std::fs::write(dir.join("oto.ini"), oto).unwrap();
        let singer = ClassicSinger::new(Voicebank::new(dir.join("character.txt"), base_path));
        singer.ensure_loaded();
        singer
    }

    /// `PhonemizerTest.GetDummySinger`: a never loaded singer whose voicebank has one "a" oto.
    pub fn dummy() -> SingerRef {
        let oto = Oto { alias: "a".into(), wav: "a.wav".into(), phonetic: "a".into(), ..Default::default() };
        let voicebank = Voicebank {
            base_path: PathBuf::from("null"),
            file: PathBuf::from("null"),
            name: "Dummy".into(),
            oto_sets: vec![OtoSet { file: PathBuf::from("null"), name: String::new(), otos: vec![oto] }],
            ..Default::default()
        };
        ClassicSinger::new(voicebank)
    }
}

/// One note's phoneme attributes in a multi-phoneme test: `(shift, alt, color)`; alt 0 means none.
pub type PhonemeParams = (i32, i32, &'static str);

pub struct NoteParams {
    pub lyric: &'static str,
    pub hint: Option<&'static str>,
    pub tone: &'static str,
    pub phonemes: Vec<PhonemeParams>,
}

fn group_notes(notes: Vec<Note>) -> Vec<Vec<Note>> {
    let mut groups: Vec<Vec<Note>> = Vec::new();
    for note in notes {
        match groups.last_mut() {
            Some(group) if note.lyric.starts_with('+') => group.push(note),
            _ => groups.push(vec![note]),
        }
    }
    groups
}

pub fn single_phoneme_notes(lyrics: &[&str], tones: &[&str], colors: &[&str]) -> Vec<Vec<Note>> {
    assert_eq!(lyrics.len(), tones.len());
    assert_eq!(lyrics.len(), colors.len());
    let notes = (0..lyrics.len())
        .map(|i| Note {
            lyric: lyrics[i].to_string(),
            phonetic_hint: None,
            tone: music_math::name_to_tone(tones[i]),
            position: 240 + 240 * i as i32,
            duration: 240,
            phoneme_attributes: vec![PhonemeAttributes {
                index: 0,
                consonant_stretch_ratio: Some(1.0),
                voice_color: Some(colors[i].to_string()),
                ..Default::default()
            }],
        })
        .collect();
    group_notes(notes)
}

pub fn multi_phoneme_notes(inputs: &[NoteParams]) -> Vec<Vec<Note>> {
    let notes = inputs
        .iter()
        .enumerate()
        .map(|(i, input)| Note {
            lyric: input.lyric.to_string(),
            phonetic_hint: input.hint.map(String::from),
            tone: music_math::name_to_tone(input.tone),
            position: 240 + 240 * i as i32,
            duration: 240,
            phoneme_attributes: input
                .phonemes
                .iter()
                .enumerate()
                .map(|(j, (shift, alt, color))| PhonemeAttributes {
                    index: j as i32,
                    consonant_stretch_ratio: Some(1.0),
                    tone_shift: Some(*shift),
                    alternate: (*alt != 0).then_some(*alt),
                    voice_color: Some(color.to_string()),
                })
                .collect(),
        })
        .collect();
    group_notes(notes)
}

pub fn same_phoneme_params(count: usize, shift: i32, alt: i32, color: &'static str) -> Vec<PhonemeParams> {
    vec![(shift, alt, color); count]
}

/// A context like the test project's: 120 BPM, default expressions and the singer's colors as CLR options.
pub fn test_context(singer: &SingerRef) -> PhonemizerContext {
    let mut colors: Vec<String> = singer.subbanks().iter().map(|s| s.color.clone()).collect();
    colors.sort();
    colors.dedup();
    let options: Vec<&str> = colors.iter().map(String::as_str).collect();
    let exp_table = ExpressionTable {
        voice_color: Some(UExpressionDescriptor::options("voice color", abbr::CLR, false, &options)),
        ..Default::default()
    };
    PhonemizerContext { exp_table: Arc::new(exp_table), ..Default::default() }
}

pub fn run_groups(phonemizer: &mut dyn Phonemizer, singer_name: &str, groups: &[Vec<Note>]) -> Vec<String> {
    run_groups_on(phonemizer, TestSinger::load(singer_name), groups)
}

pub fn run_groups_on(phonemizer: &mut dyn Phonemizer, singer: SingerRef, groups: &[Vec<Note>]) -> Vec<String> {
    let ctx = test_context(&singer);
    phonemizer.set_singer(Some(singer)).unwrap();
    phonemizer.set_up(groups, &ctx).unwrap();
    let mut aliases = Vec::new();
    for i in 0..groups.len() {
        let prev = (i > 0).then(|| &groups[i - 1][0]);
        let next = groups.get(i + 1).map(|g| &g[0]);
        let prevs: &[Note] = if i > 0 { &groups[i - 1] } else { &[] };
        let result = phonemizer.process(&groups[i], prev, next, prev, next, prevs, &ctx).unwrap();
        aliases.extend(result.phonemes.into_iter().map(|p| p.phoneme));
    }
    aliases
}

pub fn run_phonemize_test(
    phonemizer: &mut dyn Phonemizer,
    singer_name: &str,
    lyrics: &[&str],
    tones: &[&str],
    colors: &[&str],
    expected: &[&str],
) {
    let groups = single_phoneme_notes(lyrics, tones, colors);
    assert_eq!(run_groups(phonemizer, singer_name, &groups), expected, "lyrics {lyrics:?}");
}

pub fn same_alts_tones_colors_test(
    phonemizer: &mut dyn Phonemizer,
    singer_name: &str,
    lyrics: &[&str],
    expected: &[&str],
    tone: &str,
    color: &str,
) {
    let tones = vec![tone; lyrics.len()];
    let colors = vec![color; lyrics.len()];
    run_phonemize_test(phonemizer, singer_name, lyrics, &tones, &colors, expected);
}
