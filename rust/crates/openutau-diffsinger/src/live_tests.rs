//! `MergeAdjacentPhrasesLiveTest`, against a real DiffSinger voicebank. Opt-in because it needs one
//! on disk:
//!
//! ```text
//! OPENUTAU_TEST_SINGERS=F:\Singers cargo test --offline -p openutau-diffsinger -- --ignored
//! ```

use std::path::Path;
use std::sync::Arc;

use openutau_classic::VoicebankLoader;
use openutau_core::ustx::{SingerRef, UExpressionDescriptor, UNote, UPhoneme, UProject, USingerType, UVoicePart};
use openutau_core::util::preferences;
use openutau_render::{PhraseSource, Renderer};

use crate::{DiffSingerRenderer, DiffSingerSinger};

fn first_diffsinger_singer(root: &Path) -> Option<SingerRef> {
    VoicebankLoader::new(root)
        .search_all()
        .into_iter()
        .find(|voicebank| voicebank.singer_type == USingerType::DiffSinger)
        .map(DiffSingerSinger::create)
}

/// Two notes on one DiffSinger track, `gap_ms` apart.
fn two_note_part(singer: &SingerRef, gap_ms: f64) -> (UProject, UVoicePart) {
    let mut project = UProject::default();
    let mut engine = UExpressionDescriptor::numerical("engine", "eng", 0.0, 100.0, 0.0);
    engine.options = Some(vec![String::new()]);
    project.register_expression(engine);
    for (name, abbr, default) in [
        ("volume", "vol", 100.0),
        ("velocity", "vel", 100.0),
        ("modulation", "mod", 0.0),
        ("direct", "dir", 0.0),
        ("shift", "shft", 0.0),
        ("attack", "atk", 100.0),
        ("decay", "dec", 100.0),
    ] {
        project.register_expression(UExpressionDescriptor::numerical(name, abbr, 0.0, 100.0, default));
    }
    let expressions = project.expressions.clone();
    let track = &mut project.tracks[0];
    track.singer_ref = Some(singer.clone());
    track.rebuild_exp_table(&expressions);

    let ms_per_tick = project.time_axis.tick_pos_to_ms_pos(480.0) / 480.0;
    let gap_ticks = (gap_ms / ms_per_tick).round_ties_even() as i32;
    let mut part = UVoicePart { track_no: 0, position: 0, ..UVoicePart::default() };
    for (index, (position, tone)) in [(0, 60), (480 + gap_ticks, 62)].into_iter().enumerate() {
        let mut note = UNote {
            position,
            duration: 480,
            extended_duration: 480,
            tone,
            lyric: "a".into(),
            prev: index.checked_sub(1),
            next: (index == 0).then_some(1),
            ..UNote::default()
        };
        note.position_ms = project.time_axis.tick_pos_to_ms_pos(position as f64);
        note.end_ms = project.time_axis.tick_pos_to_ms_pos((position + 480) as f64);
        part.notes.push(note);
    }
    let phoneme_name = singer.otos().first().map(|oto| oto.alias.clone()).unwrap_or_else(|| "a".into());
    for index in 0..2 {
        let mut phoneme = UPhoneme::default();
        phoneme.raw_position = part.notes[index].position;
        phoneme.raw_phoneme = phoneme_name.clone();
        phoneme.parent = Some(index);
        part.phonemes.push(phoneme);
    }
    part.validate_phonemes(&project.time_axis, &project.tracks[0]);
    for phoneme in &part.phonemes {
        assert!(!phoneme.error, "Phoneme errored: {:?}", phoneme.error_message);
    }
    (project, part)
}

fn count_phrases((project, part): &(UProject, UVoicePart), renderer: &Arc<dyn Renderer>, merge: bool) -> usize {
    preferences::get_mut().diff_singer_merge_nearby_phrases = merge;
    let source = PhraseSource::from_part(project, &project.tracks[0], part, 1, Some(renderer.clone()));
    source.expect("the part has phonemes").build_phrases().len()
}

#[test]
#[ignore = "needs a DiffSinger voicebank under OPENUTAU_TEST_SINGERS"]
fn the_merge_toggle_flips_grouping_only_inside_the_padding() {
    let Some(root) = std::env::var_os("OPENUTAU_TEST_SINGERS").filter(|root| Path::new(root).is_dir()) else {
        eprintln!("Set OPENUTAU_TEST_SINGERS to a directory containing a DiffSinger voicebank to run this live test.");
        return;
    };
    let singer = first_diffsinger_singer(Path::new(&root)).expect("no DiffSinger voicebank under OPENUTAU_TEST_SINGERS");
    singer.ensure_loaded();
    assert!(singer.loaded(), "{} failed to load: {}", singer.id(), singer.errors().join("; "));
    let renderer: Arc<dyn Renderer> = Arc::new(DiffSingerRenderer::new());
    let (head_ms, tail_ms) = renderer.phrase_padding(Some(&singer), &[]);
    assert!(head_ms + tail_ms > 0.0);
    let previous_merge = preferences::get().diff_singer_merge_nearby_phrases;

    let inside = two_note_part(&singer, (head_ms + tail_ms) / 2.0);
    let outside = two_note_part(&singer, (head_ms + tail_ms) * 2.0);
    let counts = [
        count_phrases(&inside, &renderer, false),
        count_phrases(&inside, &renderer, true),
        count_phrases(&outside, &renderer, false),
        count_phrases(&outside, &renderer, true),
    ];
    preferences::get_mut().diff_singer_merge_nearby_phrases = previous_merge;

    assert_eq!(counts, [2, 1, 2, 2]);
}
