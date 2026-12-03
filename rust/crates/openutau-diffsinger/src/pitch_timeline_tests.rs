//! `DiffSingerPitchTimelineTest`: the pitch predictor and the script export build their note
//! timelines only from the notes that own phone frames.

use std::any::Any;
use std::collections::HashSet;
use std::sync::Arc;

use openutau_core::ustx::{Singer, UExpressionDescriptor, UNote, UOto, UPhoneme, UProject, USingerType, UVoicePart};
use openutau_render::{PhraseSource, RenderContext, RenderPhrase, RenderResult, Renderer};

use crate::retake::build_retake_frame_mask;
use crate::utils::{self, NoteTimeline, HEAD_FRAMES, TAIL_FRAMES};

struct TestSinger {
    oto_a: Arc<UOto>,
}

impl Singer for TestSinger {
    fn id(&self) -> String {
        "pitch-timeline-test-singer".into()
    }
    fn name(&self) -> String {
        "pitch-timeline-test-singer".into()
    }
    fn singer_type(&self) -> USingerType {
        USingerType::Classic
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        true
    }
    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        (phoneme == "A").then(|| self.oto_a.clone())
    }
    fn try_get_mapped_oto(&self, _phoneme: &str, _tone: i32, _color: Option<&str>) -> Option<Arc<UOto>> {
        None
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

/// Pads phrases wide enough to merge the short gap of the failed-middle-note test, like
/// DiffSinger's head and tail padding does for nearby phrases.
struct TestRenderer;

impl Renderer for TestRenderer {
    fn name(&self) -> &str {
        "pitch-timeline-test-renderer"
    }
    fn singer_type(&self) -> USingerType {
        USingerType::DiffSinger
    }
    fn supports_expression(&self, _descriptor: &UExpressionDescriptor) -> bool {
        false
    }
    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult> {
        Ok(RenderResult {
            samples: None,
            leading_ms: phrase.leading_ms,
            position_ms: phrase.position_ms,
            estimated_length_ms: phrase.duration_ms + phrase.leading_ms,
        })
    }
    fn phrase_padding(&self, _singer: Option<&openutau_core::ustx::SingerRef>, _phonemes: &[&UPhoneme]) -> (f64, f64) {
        (100.0, 100.0)
    }
    fn render(&self, _phrase: &RenderPhrase, _context: &RenderContext) -> anyhow::Result<RenderResult> {
        unimplemented!("the timeline tests only lay out")
    }
}

/// 120 BPM: 480 ticks are 500 ms.
const FRAME_MS: f64 = 10.0;

struct Fixture {
    project: UProject,
    part: UVoicePart,
}

impl Fixture {
    fn new() -> Fixture {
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
        track.singer_ref = Some(Arc::new(TestSinger { oto_a: Arc::new(UOto::dummy("A")) }));
        track.rebuild_exp_table(&expressions);
        Fixture { project, part: UVoicePart { track_no: 0, position: 0, ..UVoicePart::default() } }
    }

    fn add_note(&mut self, position: i32, duration: i32, lyric: &str) -> usize {
        let index = self.part.notes.len();
        let note = UNote {
            position,
            duration,
            extended_duration: duration,
            tone: 60,
            lyric: lyric.into(),
            prev: index.checked_sub(1),
            ..UNote::default()
        };
        if let Some(prev) = self.part.notes.last_mut() {
            prev.next = Some(index);
        }
        self.part.notes.push(note);
        index
    }

    fn add_phoneme(&mut self, note: usize, position: i32) -> usize {
        let mut phoneme = UPhoneme::default();
        phoneme.raw_position = position;
        phoneme.raw_phoneme = "A".into();
        phoneme.parent = Some(note);
        self.part.phonemes.push(phoneme);
        self.part.phonemes.len() - 1
    }

    fn fail_phoneme(&mut self, phoneme: usize) {
        self.part.phonemes[phoneme].error_message = Some("illegal word".into());
    }

    fn phrases(&mut self) -> Vec<Arc<RenderPhrase>> {
        let axis = &self.project.time_axis;
        for note in &mut self.part.notes {
            note.position_ms = axis.tick_pos_to_ms_pos(note.position as f64);
            note.end_ms = axis.tick_pos_to_ms_pos(note.end() as f64);
        }
        self.part.validate_phonemes(axis, &self.project.tracks[0]);
        PhraseSource::from_part(&self.project, &self.project.tracks[0], &self.part, 0, Some(Arc::new(TestRenderer)))
            .map(|source| source.build_phrases())
            .unwrap_or_default()
    }

    fn single_phrase(&mut self) -> Arc<RenderPhrase> {
        let mut phrases = self.phrases();
        assert_eq!(phrases.len(), 1);
        phrases.remove(0)
    }
}

fn lyrics(phrase: &RenderPhrase) -> Vec<&str> {
    phrase.notes.iter().map(|n| n.lyric.as_str()).collect()
}

fn phone_notes(phrase: &RenderPhrase) -> Vec<Option<usize>> {
    phrase.phones.iter().map(|p| p.note_index).collect()
}

fn pitch_notes(phrase: &RenderPhrase) -> Vec<usize> {
    utils::notes_for_pitch(phrase).iter().map(|n| n.note_index).collect()
}

/// The pitch predictor's timeline at 10 ms frames, with its total frame count.
fn timeline(phrase: &RenderPhrase) -> (NoteTimeline, i32) {
    let ph_dur = utils::padded_phone_durations(phrase, FRAME_MS, HEAD_FRAMES, TAIL_FRAMES).unwrap();
    let total_frames = ph_dur.iter().sum();
    let start_ms = phrase.phones[0].position_ms - HEAD_FRAMES as f64 * FRAME_MS;
    let timeline = utils::padded_note_timeline(phrase, start_ms, FRAME_MS, total_frames, |p| p == "A").unwrap();
    (timeline, total_frames)
}

fn script_timeline(phrase: &RenderPhrase) -> (Vec<i32>, Vec<f64>, Vec<i32>) {
    utils::script_note_timeline(phrase, HEAD_FRAMES as f64 * FRAME_MS, TAIL_FRAMES as f64 * FRAME_MS).unwrap()
}

fn assert_ms_eq(actual: &[f64], expected: &[f64]) {
    assert_eq!(actual.len(), expected.len(), "{actual:?}");
    for (a, e) in actual.iter().zip(expected) {
        assert!((a - e).abs() < 1e-6, "{actual:?} != {expected:?}");
    }
}

#[test]
fn an_error_note_before_the_phrase_is_not_part_of_the_note_timeline() {
    let mut fixture = Fixture::new();
    let error_note = fixture.add_note(0, 480, "br2");
    let note1 = fixture.add_note(480, 480, "a");
    let note2 = fixture.add_note(960, 480, "a");
    let error_phoneme = fixture.add_phoneme(error_note, 0);
    fixture.fail_phoneme(error_phoneme);
    fixture.add_phoneme(note1, 480);
    fixture.add_phoneme(note2, 960);

    let phrase = fixture.single_phrase();
    let (timeline, total_frames) = timeline(&phrase);
    let (note_seq, note_dur_ms, note_slur) = script_timeline(&phrase);

    assert!(fixture.part.phonemes[error_phoneme].error);
    assert_eq!(lyrics(&phrase), ["br2", "a", "a"]);
    assert_eq!(phone_notes(&phrase), [Some(1), Some(2)]);
    assert_eq!(pitch_notes(&phrase), [1, 2]);
    assert_eq!(timeline.note_dur, [8, 50, 50, 8]);
    assert_eq!(total_frames, 116);
    assert_eq!(timeline.padded_to_real_note_index, [1, 1, 2, 2]);
    assert_eq!(timeline.note_midi, [60.0, 60.0, 60.0, 60.0]);
    assert_eq!(timeline.note_rest, [true, false, false, true]);
    assert_eq!(note_seq, [0, 60, 60, 0]);
    assert_ms_eq(&note_dur_ms, &[80.0, 500.0, 500.0, 80.0]);
    assert_eq!(note_slur, [0, 0, 0, 0]);
}

#[test]
fn a_partial_overlap_before_the_frame_origin_is_trimmed() {
    let mut fixture = Fixture::new();
    // The note starts at 0 ms but its only phone 501 ms in, so the 421 ms before the frame
    // origin are cut from the note.
    let note = fixture.add_note(0, 1920, "a");
    fixture.add_phoneme(note, 481);

    let phrase = fixture.single_phrase();
    let (timeline, total_frames) = timeline(&phrase);
    let (note_seq, note_dur_ms, note_slur) = script_timeline(&phrase);

    assert_eq!(timeline.note_dur, [0, 158, 8]);
    assert_eq!(total_frames, 166);
    assert_eq!(timeline.padded_to_real_note_index, [0, 0, 0]);
    assert_eq!(note_seq, [0, 60, 0]);
    assert_ms_eq(&note_dur_ms, &[0.0, 1578.9583333333333, 80.0]);
    assert_eq!(note_slur, [0, 0, 0]);
}

#[test]
fn a_failed_middle_note_becomes_a_gap_rest() {
    let mut fixture = Fixture::new();
    let note1 = fixture.add_note(0, 480, "a");
    let error_note = fixture.add_note(480, 120, "br2");
    let note3 = fixture.add_note(600, 480, "a");
    fixture.add_phoneme(note1, 0);
    let error_phoneme = fixture.add_phoneme(error_note, 480);
    fixture.fail_phoneme(error_phoneme);
    fixture.add_phoneme(note3, 600);

    let phrase = fixture.single_phrase();
    let (timeline, total_frames) = timeline(&phrase);
    let only_note3 = HashSet::from([2]);
    let only_note1 = HashSet::from([0]);
    let mask_for_note3 = build_retake_frame_mask(
        &timeline.note_dur,
        &timeline.padded_to_real_note_index,
        Some(&only_note3),
        total_frames as usize,
    );
    let mask_for_note1 = build_retake_frame_mask(
        &timeline.note_dur,
        &timeline.padded_to_real_note_index,
        Some(&only_note1),
        total_frames as usize,
    );

    assert_eq!(lyrics(&phrase), ["a", "br2", "a"]);
    assert_eq!(phone_notes(&phrase), [Some(0), Some(2)]);
    assert_eq!(pitch_notes(&phrase), [0, 2]);
    assert_eq!(timeline.note_dur, [8, 50, 13, 50, 8]);
    assert_eq!(timeline.padded_to_real_note_index, [0, 0, 0, 2, 2]);
    assert_eq!(timeline.note_rest, [true, false, true, false, true]);
    assert_eq!(timeline.note_midi, [60.0; 5]);
    // The gap rest follows the previous real note, so retaking note3 leaves it alone.
    assert!(mask_for_note3[..71].iter().all(|&retake| !retake));
    assert!(mask_for_note3[71..].iter().all(|&retake| retake));
    assert!(mask_for_note1[..71].iter().all(|&retake| retake));
    assert!(mask_for_note1[71..].iter().all(|&retake| !retake));
}

#[test]
fn a_failed_last_note_is_excluded() {
    let mut fixture = Fixture::new();
    let note1 = fixture.add_note(0, 480, "a");
    let error_note = fixture.add_note(480, 480, "br2");
    fixture.add_phoneme(note1, 0);
    let error_phoneme = fixture.add_phoneme(error_note, 480);
    fixture.fail_phoneme(error_phoneme);

    let phrase = fixture.single_phrase();
    let (timeline, _) = timeline(&phrase);

    assert_eq!(lyrics(&phrase), ["a", "br2"]);
    assert_eq!(pitch_notes(&phrase), [0]);
    assert_eq!(timeline.note_dur, [8, 50, 8]);
    assert_eq!(timeline.padded_to_real_note_index, [0, 0, 0]);
}

#[test]
fn a_failed_root_with_an_extension_is_excluded() {
    let mut fixture = Fixture::new();
    let error_note = fixture.add_note(0, 480, "br2");
    let extension = fixture.add_note(480, 480, "+a");
    fixture.part.notes[extension].extends = Some(error_note);
    fixture.part.notes[error_note].extended_duration = 960;
    let note3 = fixture.add_note(960, 480, "a");
    let error_phoneme = fixture.add_phoneme(error_note, 0);
    fixture.fail_phoneme(error_phoneme);
    fixture.add_phoneme(note3, 960);

    let phrase = fixture.single_phrase();

    assert_eq!(lyrics(&phrase), ["+a", "a"]);
    assert_eq!(pitch_notes(&phrase), [2]);
}

#[test]
fn an_extension_neighbour_whose_root_has_phones_in_another_phrase_is_excluded() {
    let mut fixture = Fixture::new();
    let note1 = fixture.add_note(0, 480, "a");
    let extension = fixture.add_note(480, 240, "+a");
    fixture.part.notes[extension].extends = Some(note1);
    // The first phone ends before the next one starts, so the phrases split and the second
    // carries the extension as pitch context.
    fixture.part.notes[note1].extended_duration = 240;
    let note2 = fixture.add_note(720, 480, "a");
    fixture.add_phoneme(note1, 0);
    fixture.add_phoneme(note2, 720);

    let phrases = fixture.phrases();

    assert_eq!(phrases.len(), 2);
    let note_indexes: Vec<usize> = phrases[1].notes.iter().map(|n| n.note_index).collect();
    assert_eq!(note_indexes, [1, 2]);
    assert_eq!(phone_notes(&phrases[1]), [Some(2)]);
    assert_eq!(pitch_notes(&phrases[1]), [2]);
}

#[test]
fn extension_notes_stay_in_the_note_timeline() {
    let mut fixture = Fixture::new();
    let note0 = fixture.add_note(0, 240, "a");
    let note1 = fixture.add_note(240, 240, "a");
    let extension = fixture.add_note(480, 240, "+a");
    fixture.part.notes[extension].extends = Some(note1);
    fixture.part.notes[note1].extended_duration = 480;
    let note2 = fixture.add_note(720, 240, "a");
    fixture.add_phoneme(note0, 0);
    fixture.add_phoneme(note1, 240);
    fixture.add_phoneme(note2, 720);

    let phrase = fixture.single_phrase();

    assert_eq!(pitch_notes(&phrase), [0, 1, 2, 3]);
}
