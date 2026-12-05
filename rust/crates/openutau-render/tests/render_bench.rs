//! Stage timings of a 200-note Teto project: voicebank scan, ustx load, phonemizer, a cold render
//! (empty resampler cache), a warm render and ustx save. Opt-in, like `render_parity`:
//!
//! ```text
//! OPENUTAU_TEST_SINGERS=C:\Users\me\ou-singers\Teto cargo test --release --offline -p openutau-render --test render_bench -- --ignored --nocapture
//! ```
//!
//! The cold render's mix goes to `OPENUTAU_BENCH_OUT/mix.wav` for comparing builds.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Instant;

use openutau_audio::audio::DummyAudioOutput;
use openutau_classic::{ClassicSinger, VoicebankLoader};
use openutau_core::api;
use openutau_core::format::ustx;
use openutau_core::ustx::{SingerRef, UProject};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::{DocManager, PhonemizerPaths};
use openutau_render::playback::PlaybackManager;
use openutau_render::renderer::NoRenderEvents;

const REPEATS: usize = 20;
const PART_TICKS: usize = 9600;
const LYRICS: [&str; 20] =
    ["あ", "か", "さ", "た", "な", "は", "ま", "や", "ら", "わ", "い", "き", "し", "ち", "に", "ひ", "み", "り", "う", "く"];

/// The parity fixture's notes repeated `REPEATS` times, with the lyrics rotated so the copies use
/// different samples and each copy transposed, so no two notes share a resampler cache file.
fn long_project_text() -> String {
    let fixture = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/teto_parity.ustx")).unwrap().replace("\r\n", "\n");
    let (head, rest) = fixture.split_once("  notes:\n").unwrap();
    let (notes, tail) = rest.split_once("  curves:").unwrap();
    let mut text = head.replace("- duration: 9600", &format!("- duration: {}", PART_TICKS * REPEATS));
    text.push_str("  notes:\n");
    let mut lyric_index = 0;
    for repeat in 0..REPEATS {
        for line in notes.lines() {
            if let Some(position) = line.strip_prefix("  - position: ") {
                let position: usize = position.parse().unwrap();
                text.push_str(&format!("  - position: {}\n", position + repeat * PART_TICKS));
            } else if let Some(tone) = line.strip_prefix("    tone: ") {
                let tone: usize = tone.parse().unwrap();
                text.push_str(&format!("    tone: {}\n", tone + repeat % 12));
            } else if line.starts_with("    lyric: ") {
                text.push_str(&format!("    lyric: {}\n", LYRICS[lyric_index % LYRICS.len()]));
                lyric_index += 1;
            } else {
                text.push_str(line);
                text.push('\n');
            }
        }
    }
    text.push_str("  curves:");
    text.push_str(tail);
    text
}

fn timed<T>(label: &str, f: impl FnOnce() -> T) -> T {
    let start = Instant::now();
    let value = f();
    println!("{label:<20} {:>10.1} ms", start.elapsed().as_secs_f64() * 1000.0);
    value
}

#[test]
#[ignore = "needs the Kasane Teto OU voicebank under OPENUTAU_TEST_SINGERS"]
fn long_teto_project_stage_timings() {
    let Some(root) = std::env::var_os("OPENUTAU_TEST_SINGERS").map(PathBuf::from).filter(|root| root.is_dir()) else {
        eprintln!("skipped: OPENUTAU_TEST_SINGERS is not a folder");
        return;
    };
    let root = std::path::absolute(root).unwrap();
    if let Some(threads) = std::env::var("OPENUTAU_BENCH_THREADS").ok().and_then(|t| t.parse().ok()) {
        openutau_core::util::preferences::get_mut().num_render_threads = threads;
    }
    let output = std::env::var_os("OPENUTAU_BENCH_OUT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_TARGET_TMPDIR")).join("render_bench"));
    std::fs::create_dir_all(&output).unwrap();
    std::fs::create_dir_all(&PathManager::inst().cache_path).unwrap();
    PathManager::inst().clear_cache();
    openutau_phonemizers::register_builtin_phonemizers();
    let project_path = output.join("long.ustx");
    std::fs::write(&project_path, long_project_text()).unwrap();

    let singers: Vec<SingerRef> = timed("voicebank scan", || {
        VoicebankLoader::new(&root).search_all().into_iter().map(|voicebank| ClassicSinger::new(voicebank) as SingerRef).collect()
    });
    let mut project = timed("ustx load", || ustx::load(&project_path).unwrap());
    openutau_formats::after_load(&mut project);
    for track in &mut project.tracks {
        let id = track.singer.clone().unwrap_or_default();
        let singer = singers.iter().find(|singer| singer.id() == id).unwrap();
        track.set_singer(Some(singer.clone()));
        let factory = track.phonemizer.as_deref().and_then(api::find_factory).unwrap();
        track.phonemizer_id = factory.id.clone();
        track.phonemizer_tag = factory.tag.clone();
    }
    let project: UProject = timed("phonemize", || {
        let mut doc = DocManager::new();
        let path_manager = PathManager::inst();
        let paths = PhonemizerPaths { dictionaries_path: path_manager.dictionaries_path(), plugin_dir: path_manager.plugins_path() };
        doc.start_phonemizer_runner(paths, None);
        doc.load_project(project);
        doc.wait_phonemizer();
        doc.project().clone()
    });

    let project = Arc::new(project);
    let playback = PlaybackManager::new(Box::new(DummyAudioOutput::default()), Arc::new(NoRenderEvents));
    timed("render cold", || playback.export_mixdown(project.clone(), &output.join("mix.wav")).unwrap());
    timed("render warm", || playback.export_mixdown(project.clone(), &output.join("mix_warm.wav")).unwrap());
    let mut saved = (*project).clone();
    timed("ustx save", || ustx::save(&output.join("saved.ustx"), &mut saved).unwrap());
}
