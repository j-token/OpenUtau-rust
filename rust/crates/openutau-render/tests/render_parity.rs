//! End-to-end parity with the C# render of `fixtures/teto_parity.ustx`: the Japanese presamp
//! phonemizer and the CLASSIC renderer with the built-in worldline resampler, exported the way
//! WAV export does. Opt-in because it needs the Kasane Teto OU voicebank on disk:
//!
//! ```text
//! OPENUTAU_TEST_SINGERS=C:\Users\me\ou-singers\Teto cargo test --offline -p openutau-render --test render_parity -- --ignored --nocapture
//! ```
//!
//! The outputs go to `OPENUTAU_PARITY_OUT` (default: a folder under the cargo target tmp dir).
//! With `OPENUTAU_PARITY_ORACLE` pointing at the C# oracle's output folder, the test also requires
//! identical phonemes and near-identical audio, and prints the comparison.
//!
//! The mix is bit-identical to a C# render made with one render thread. With more, the C#
//! output varies from run to run: the native WORLD keeps its `randn` state in globals, which
//! parallel resampler calls share, while each Rust call owns its state.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use openutau_audio::audio::DummyAudioOutput;
use openutau_audio::format::open_file;
use openutau_classic::{ClassicSinger, VoicebankLoader};
use openutau_core::api;
use openutau_core::format::ustx;
use openutau_core::ustx::{SingerRef, UPart, UProject};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::{DocManager, PhonemizerPaths};
use openutau_render::classic::ResamplerItem;
use openutau_render::playback::PlaybackManager;
use openutau_render::renderer::NoRenderEvents;

const SAMPLE_RATE: f64 = 44100.0;
const CHANNELS: usize = 2;

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/teto_parity.ustx")
}

fn output_dir() -> PathBuf {
    std::env::var_os("OPENUTAU_PARITY_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("render_parity"))
}

fn installed_singers(root: &Path) -> Vec<SingerRef> {
    VoicebankLoader::new(root).search_all().into_iter().map(|voicebank| ClassicSinger::new(voicebank) as SingerRef).collect()
}

/// `Formats.ReadProject` and `UTrack.AfterLoad` with the singers found under the test root.
fn read_project(path: &Path, singers: &[SingerRef]) -> UProject {
    let mut project = ustx::load(path).unwrap();
    openutau_formats::after_load(&mut project);
    for track in &mut project.tracks {
        let id = track.singer.clone().unwrap_or_default();
        let singer = singers.iter().find(|singer| singer.id() == id).unwrap_or_else(|| panic!("singer {id} is not installed"));
        track.set_singer(Some(singer.clone()));
        let factory = track.phonemizer.as_deref().and_then(api::find_factory).expect("the phonemizer is built in");
        track.phonemizer_id = factory.id.clone();
        track.phonemizer_tag = factory.tag.clone();
    }
    project
}

fn phonemize(project: UProject) -> UProject {
    let mut doc = DocManager::new();
    let path_manager = PathManager::inst();
    let paths = PhonemizerPaths { dictionaries_path: path_manager.dictionaries_path(), plugin_dir: path_manager.plugins_path() };
    doc.start_phonemizer_runner(paths, None);
    doc.load_project(project);
    doc.wait_phonemizer();
    doc.project().clone()
}

fn phonemes_table(project: &UProject) -> String {
    let mut text = String::from("part\tnote\tlyric\tphoneme\tposition\talias\tset\tpreutter\toverlap\terror\n");
    for (part_index, part) in project.parts.iter().filter_map(UPart::as_voice).enumerate() {
        for phoneme in &part.phonemes {
            let note = phoneme.parent.map(|i| &part.notes[i]);
            let oto = phoneme.oto.as_deref();
            writeln!(
                text,
                "{part_index}\t{}\t{}\t{}\t{}\t{}\t{}\t{:.6}\t{:.6}\t{}",
                phoneme.parent.map_or(-1, |i| i as i64),
                note.map_or("", |n| n.lyric.as_str()),
                phoneme.phoneme,
                phoneme.position,
                oto.map_or("", |o| o.alias.as_str()),
                oto.map_or("", |o| o.set.as_str()),
                phoneme.preutter,
                phoneme.overlap,
                u8::from(phoneme.error),
            )
            .unwrap();
        }
    }
    text
}

fn curve_text(curve: &Option<Vec<f32>>) -> String {
    curve.as_ref().map_or("-".into(), |c| c.iter().map(f32::to_string).collect::<Vec<_>>().join(","))
}

/// The resampler calls of every phone, for tracing an audio difference to its input.
fn resampler_items_table(project: &UProject) -> String {
    let mut text = String::new();
    for part in project.parts.iter().filter_map(UPart::as_voice) {
        let track = &project.tracks[part.track_no];
        for phrase in openutau_render::phrases_from_part(project, track, part) {
            for phone in &phrase.phones {
                let item = ResamplerItem::new(&phrase, phone).unwrap();
                let pitches: Vec<String> = item.pitches.iter().map(i32::to_string).collect();
                writeln!(
                    text,
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{:?}\t{}\t{}\t{}\t{}\t{}\t{:016x}",
                    phone.phoneme,
                    item.input_file,
                    item.tone,
                    item.flags_string(),
                    item.velocity,
                    item.volume,
                    item.modulation,
                    item.offset,
                    item.dur_required,
                    item.consonant,
                    item.cutoff,
                    item.skip_over,
                    item.tempo,
                    pitches.join(","),
                    curve_text(&item.tension),
                    curve_text(&item.breathiness),
                    curve_text(&item.voicing),
                    curve_text(&item.gender),
                    item.hash,
                )
                .unwrap();
            }
        }
    }
    text
}

/// The `[start, end)` sample ranges of every phrase, with its leading and tail, in the stereo mix.
fn phrase_ranges(project: &UProject) -> Vec<(String, usize, usize)> {
    let mut ranges = Vec::new();
    for part in project.parts.iter().filter_map(UPart::as_voice) {
        let track = &project.tracks[part.track_no];
        for phrase in openutau_render::phrases_from_part(project, track, part) {
            let phonemes: Vec<&str> = phrase.phones.iter().map(|p| p.phoneme.as_str()).collect();
            let start_ms = phrase.layout.start_ms;
            let end_ms = start_ms + phrase.layout.estimated_ms;
            let to_sample = |ms: f64| (ms * SAMPLE_RATE / 1000.0) as usize * CHANNELS;
            ranges.push((phonemes.join(" "), to_sample(start_ms), to_sample(end_ms)));
        }
    }
    ranges
}

struct Difference {
    samples: usize,
    peak: f64,
    rms: f64,
    correlation: f64,
}

fn difference(expected: &[f32], actual: &[f32]) -> Difference {
    let samples = expected.len().min(actual.len());
    let (mut peak, mut squared_error, mut cross, mut expected_energy, mut actual_energy) = (0f64, 0f64, 0f64, 0f64, 0f64);
    for (&e, &a) in expected[..samples].iter().zip(&actual[..samples]) {
        let (e, a) = (e as f64, a as f64);
        peak = peak.max((e - a).abs());
        squared_error += (e - a) * (e - a);
        cross += e * a;
        expected_energy += e * e;
        actual_energy += a * a;
    }
    let rms = (squared_error / samples.max(1) as f64).sqrt();
    let correlation = cross / (expected_energy * actual_energy).sqrt();
    Difference { samples, peak, rms, correlation }
}

fn report(label: &str, expected: &[f32], actual: &[f32]) -> Difference {
    let diff = difference(expected, actual);
    let expected_peak = expected.iter().fold(0f32, |m, s| m.max(s.abs()));
    println!(
        "{label}: samples {} (C# {}, Rust {}), C# peak {expected_peak:.6}, peak diff {:.6e}, rms diff {:.6e}, correlation {:.9}",
        diff.samples,
        expected.len(),
        actual.len(),
        diff.peak,
        diff.rms,
        diff.correlation
    );
    diff
}

#[test]
#[ignore = "needs the Kasane Teto OU voicebank under OPENUTAU_TEST_SINGERS"]
fn teto_project_phonemizes_and_renders_like_the_csharp_oracle() {
    let Some(root) = std::env::var_os("OPENUTAU_TEST_SINGERS").map(PathBuf::from).filter(|root| root.is_dir()) else {
        eprintln!("skipped: OPENUTAU_TEST_SINGERS is not a folder");
        return;
    };
    // .NET hands out voicebank paths with `\` even when the root was given with `/`, and the paths
    // are part of the resampler cache keys.
    let root = std::path::absolute(root).unwrap();
    let output = output_dir();
    std::fs::create_dir_all(&output).unwrap();
    std::fs::create_dir_all(&PathManager::inst().cache_path).unwrap();
    PathManager::inst().clear_cache();
    openutau_phonemizers::register_builtin_phonemizers();

    let project = phonemize(read_project(&fixture(), &installed_singers(&root)));
    let phonemes = phonemes_table(&project);
    std::fs::write(output.join("phonemes.tsv"), &phonemes).unwrap();
    std::fs::write(output.join("items.tsv"), resampler_items_table(&project)).unwrap();
    let wav_path = output.join("mix.wav");
    let playback = PlaybackManager::new(Box::new(DummyAudioOutput::default()), Arc::new(NoRenderEvents));
    playback.export_mixdown(Arc::new(project.clone()), &wav_path).unwrap();
    println!("wrote {}", output.display());

    let Some(oracle) = std::env::var_os("OPENUTAU_PARITY_ORACLE").map(PathBuf::from) else {
        return;
    };
    let expected_phonemes = std::fs::read_to_string(oracle.join("phonemes.tsv")).unwrap();
    assert_eq!(phonemes, expected_phonemes);
    let expected = open_file(&oracle.join("mix.wav")).unwrap().read_samples().unwrap();
    let actual = open_file(&wav_path).unwrap().read_samples().unwrap();
    for (phonemes, start, end) in phrase_ranges(&project) {
        let end = end.min(expected.len()).min(actual.len());
        report(&format!("phrase [{phonemes}]"), &expected[start..end], &actual[start..end]);
    }
    let overall = report("overall", &expected, &actual);
    println!("bit-identical: {}", expected == actual);
    assert_eq!(expected.len(), actual.len());
    assert!(overall.correlation > 0.9999, "the mixes differ: correlation {}", overall.correlation);
}
