use std::any::Any;
use std::sync::Arc;

use openutau_core::api::{self, Note, Phonemizer, PhonemizerContext, PhonemizerFactory, PhonemizerResult};
use openutau_core::format::ustx;
use openutau_core::ustx::{
    abbr, PartId, Singer, SingerRef, UCurve, UExpressionDescriptor, UNote, UOto, UPart, UProject, USingerType, UTrack,
    UVoicePart,
};

use crate::commands::*;
use crate::{DocEvent, DocManager, Notification, UCommand};

fn project_with_part(position: i32, duration: i32) -> (UProject, PartId) {
    let mut project = ustx::create();
    let part = UVoicePart { track_no: 0, position, duration, ..Default::default() };
    let id = part.id;
    project.parts.push(UPart::Voice(part));
    (project, id)
}

fn voice(project: &UProject, part_id: PartId) -> &UVoicePart {
    project.part(part_id).unwrap().as_voice().unwrap()
}

fn note(position: i32, duration: i32, lyric: &str) -> UNote {
    UNote { position, duration, tone: 60, lyric: lyric.into(), ..Default::default() }
}

mod curve_commands_in_part {
    use super::*;

    fn in_part(curve: &UCurve, part: &UVoicePart) -> bool {
        curve.xs.iter().all(|&x| (-5..=part.duration + 5).contains(&x))
    }

    #[test]
    fn curve_line_outside_the_part_is_dropped() {
        let (mut project, part_id) = project_with_part(1920, 1920);

        SetCurveCommand::new(&project, part_id, abbr::DYN, -480, 10, -960, 10, true).execute(&mut project);
        SetCurveCommand::new(&project, part_id, abbr::DYN, 2400, 10, 2880, 10, true).execute(&mut project);

        let curve = voice(&project, part_id).curve(abbr::DYN);
        assert!(curve.is_none_or(|c| c.xs.is_empty()));
    }

    #[test]
    fn curve_line_is_cut_at_the_part_edges() {
        let (mut project, part_id) = project_with_part(1920, 1920);

        SetCurveCommand::new(&project, part_id, abbr::DYN, 480, -20, -480, 20, true).execute(&mut project);

        let part = voice(&project, part_id);
        let curve = part.curve(abbr::DYN).unwrap();
        assert!(in_part(curve, part));
        assert_eq!(curve.sample(0, 0), 0);
        assert_eq!(curve.sample(480, 0), -20);

        SetCurveCommand::new(&project, part_id, abbr::DYN, 1920 + 480, 10, 1920 - 480, 10, true).execute(&mut project);

        let part = voice(&project, part_id);
        let curve = part.curve(abbr::DYN).unwrap();
        assert!(in_part(curve, part));
        assert_eq!(curve.sample(1920, 0), 10);
    }

    #[test]
    fn other_writers_keep_writing_anywhere() {
        let (mut project, part_id) = project_with_part(1920, 1920);

        SetCurveCommand::new(&project, part_id, abbr::DYN, -480, 10, -960, 10, false).execute(&mut project);
        MaskedCurveCommand::set(&project, part_id, abbr::PITO, -960, 6000.0, -480, 6000.0, false).execute(&mut project);

        let part = voice(&project, part_id);
        assert!(part.curve(abbr::DYN).unwrap().xs.iter().any(|&x| x < 0));
        assert!(part.masked_curve(abbr::PITO).unwrap().try_sample(-720.0).is_some());
    }

    #[test]
    fn masked_curve_edits_stay_in_the_part() {
        let (mut project, part_id) = project_with_part(1920, 1920);

        MaskedCurveCommand::set(&project, part_id, abbr::PITO, -960, 6000.0, -480, 6000.0, true).execute(&mut project);
        assert!(voice(&project, part_id).masked_curve(abbr::PITO).is_none());

        MaskedCurveCommand::set(&project, part_id, abbr::PITO, -480, 6000.0, 480, 6000.0, true).execute(&mut project);
        let curve = voice(&project, part_id).masked_curve(abbr::PITO).unwrap();
        assert_eq!(curve.try_sample(-240.0), None);
        assert_eq!(curve.try_sample(240.0), Some(6000.0));

        MaskedCurveCommand::set_values(&project, part_id, abbr::PITO, [(-120, 5000.0), (1920 + 120, 5000.0)], true)
            .execute(&mut project);
        let curve = voice(&project, part_id).masked_curve(abbr::PITO).unwrap();
        assert_eq!(curve.try_sample(-120.0), None);
        assert_eq!(curve.try_sample(2040.0), None);
    }
}

#[test]
fn masked_curve_commands_are_undoable() {
    let (mut project, part_id) = project_with_part(0, 1920);
    let mut set = MaskedCurveCommand::set(&project, part_id, "pito", 0, 6000.0, 10, 6000.0, false);
    set.execute(&mut project);
    assert_eq!(voice(&project, part_id).masked_curves[0].runs[0].ys.len(), 3);

    let mut clear = MaskedCurveCommand::clear(&project, part_id, "pito", 0, 10);
    clear.execute(&mut project);
    assert!(voice(&project, part_id).masked_curves.is_empty());

    clear.unexecute(&mut project);
    assert_eq!(voice(&project, part_id).masked_curves[0].runs[0].ys.len(), 3);

    set.unexecute(&mut project);
    assert!(voice(&project, part_id).masked_curves.is_empty());
}

mod pitch_write_equivalence {
    use super::*;

    fn pitd_project() -> UProject {
        let mut project = UProject::default();
        project.register_expression(UExpressionDescriptor::curve("pitch deviation", abbr::PITD, -1200.0, 1200.0, 0.0));
        project
    }

    fn pitch_like_points() -> Vec<(i32, i32, i32, i32)> {
        let mut seed: u32 = 1234;
        let mut next_y = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            (seed >> 16) as i32 % 800 - 400
        };
        let mut points = Vec::new();
        for phrase in (0..3).rev() {
            let start = phrase * 2000;
            let mut last = None;
            for x in (start..start + 1000).step_by(5) {
                let y = next_y();
                let (last_x, last_y) = last.unwrap_or((x, y));
                points.push((x, y, last_x, last_y));
                last = Some((x, y));
            }
        }
        points
    }

    #[test]
    fn merged_write_matches_one_command_per_point() {
        let mut project = pitd_project();
        let per_point = UVoicePart::default();
        let merged = UVoicePart::default();
        let (per_point_id, merged_id) = (per_point.id, merged.id);
        project.parts.push(UPart::Voice(per_point));
        project.parts.push(UPart::Voice(merged));
        let points = pitch_like_points();

        for &(x, y, last_x, last_y) in &points {
            SetCurveCommand::new(&project, per_point_id, abbr::PITD, x, y, last_x, last_y, false).execute(&mut project);
        }
        let mut edited = UCurve::new(abbr::PITD);
        for &(x, y, last_x, last_y) in &points {
            edited.set(x, y, last_x, last_y, 0);
        }
        MergedSetCurveCommand::new(merged_id, abbr::PITD, None, Some((edited.xs, edited.ys)), false).execute(&mut project);

        let expected = voice(&project, per_point_id).curve(abbr::PITD).unwrap();
        let actual = voice(&project, merged_id).curve(abbr::PITD).unwrap();
        assert_eq!(expected.xs, actual.xs);
        assert_eq!(expected.ys, actual.ys);
    }

    #[test]
    fn merged_write_keeps_points_outside_the_edited_ranges() {
        let mut project = pitd_project();
        let mut part = UVoicePart::default();
        let part_id = part.id;
        let mut curve = UCurve::new(abbr::PITD);
        curve.set(100, 50, 100, 50, 0);
        curve.set(5000, -50, 5000, -50, 0);
        part.curves.push(curve.clone());
        project.parts.push(UPart::Voice(part));

        let mut edited = curve.clone();
        edited.set(3000, 200, 3000, 200, 0);
        MergedSetCurveCommand::new(part_id, abbr::PITD, Some((curve.xs, curve.ys)), Some((edited.xs, edited.ys)), false)
            .execute(&mut project);

        let result = voice(&project, part_id).curve(abbr::PITD).unwrap();
        assert_eq!(result.sample(100, 0), 50);
        assert_eq!(result.sample(3000, 0), 200);
        assert_eq!(result.sample(5000, 0), -50);
    }
}

fn doc_with_part() -> (DocManager, PartId) {
    let (project, part_id) = project_with_part(0, 1920);
    let mut doc = DocManager::new();
    doc.load_project(project);
    (doc, part_id)
}

fn add_note(doc: &mut DocManager, part_id: PartId, note: UNote) {
    let command = AddNoteCommand::new(doc.project(), part_id, vec![note]);
    doc.execute(Box::new(command));
}

#[test]
fn undo_and_redo_restore_added_and_moved_notes() {
    let (mut doc, part_id) = doc_with_part();
    let first = note(0, 480, "a");
    let second = note(480, 480, "b");
    let first_id = first.id;
    doc.start_undo_group(Some("add"), false);
    add_note(&mut doc, part_id, first);
    add_note(&mut doc, part_id, second);
    doc.end_undo_group();
    doc.start_undo_group(Some("move"), false);
    let command = MoveNoteCommand::new(doc.project(), part_id, vec![first_id], 960, 2);
    doc.execute(Box::new(command));
    doc.end_undo_group();

    let lyrics = |doc: &DocManager| voice(doc.project(), part_id).notes.iter().map(|n| n.lyric.clone()).collect::<Vec<_>>();
    assert_eq!(lyrics(&doc), ["b", "a"]);

    doc.undo();
    assert_eq!(lyrics(&doc), ["a", "b"]);
    assert_eq!(voice(doc.project(), part_id).notes[0].tone, 60);
    assert_eq!(doc.undo_state(), (true, Some("add")));

    doc.undo();
    assert!(voice(doc.project(), part_id).notes.is_empty());

    doc.redo();
    doc.redo();
    assert_eq!(lyrics(&doc), ["b", "a"]);
    assert_eq!(voice(doc.project(), part_id).notes[1].tone, 62);
    assert_eq!(doc.redo_state(), (false, None));
}

#[test]
fn adding_a_note_past_the_end_grows_the_part_and_undo_shrinks_it() {
    let (mut doc, part_id) = doc_with_part();

    doc.start_undo_group(None, false);
    add_note(&mut doc, part_id, note(1920, 480, "a"));
    doc.end_undo_group();

    assert!(voice(doc.project(), part_id).duration > 1920);
    doc.undo();
    assert_eq!(voice(doc.project(), part_id).duration, 1920);
}

#[test]
fn command_without_undo_group_is_dropped() {
    let (mut doc, part_id) = doc_with_part();

    add_note(&mut doc, part_id, note(0, 480, "a"));

    assert!(voice(doc.project(), part_id).notes.is_empty());
}

#[test]
fn changes_saved_follows_the_saved_point() {
    let (mut doc, part_id) = doc_with_part();
    doc.project_mut().saved = true;
    assert!(doc.changes_saved());

    doc.start_undo_group(None, false);
    add_note(&mut doc, part_id, note(0, 480, "a"));
    doc.end_undo_group();
    assert!(!doc.changes_saved());

    doc.recovered = true;
    doc.undo();
    assert!(!doc.changes_saved());
    doc.recovered = false;
    assert!(doc.changes_saved());
}

#[test]
fn subscribers_receive_commands_undos_and_notifications() {
    let (mut doc, part_id) = doc_with_part();
    let log = Arc::new(std::sync::Mutex::new(Vec::new()));
    let sink = log.clone();
    doc.subscribe(move |event, _| {
        let entry = match event {
            DocEvent::Command { command, is_undo } => format!("{}{}", if *is_undo { "undo " } else { "" }, command.description()),
            DocEvent::Notification(n) => n.to_string(),
        };
        sink.lock().unwrap().push(entry);
    });

    doc.start_undo_group(None, false);
    add_note(&mut doc, part_id, note(0, 480, "a"));
    doc.end_undo_group();
    doc.undo();

    assert_eq!(
        *log.lock().unwrap(),
        ["Add note", "Pre-render notification.", "undo Add note", "Pre-render notification."]
    );
}

#[test]
fn set_curve_commands_merge_into_one_when_the_group_ends() {
    let (mut doc, part_id) = doc_with_part();

    doc.start_undo_group(None, false);
    for x in (0..100).step_by(5) {
        let command = SetCurveCommand::new(doc.project(), part_id, abbr::DYN, x + 5, 10, x, 10, false);
        doc.execute(Box::new(command));
    }
    doc.end_undo_group();
    let drawn = voice(doc.project(), part_id).curve(abbr::DYN).unwrap().xs.clone();
    doc.undo();
    assert!(voice(doc.project(), part_id).curve(abbr::DYN).unwrap().xs.is_empty());
    doc.redo();

    assert_eq!(voice(doc.project(), part_id).curve(abbr::DYN).unwrap().xs, drawn);
    assert!(drawn.len() < 20);
}

#[test]
fn removing_a_track_moves_parts_and_undo_puts_them_back() {
    let mut project = ustx::create();
    project.tracks.push(UTrack::named("Track2"));
    project.tracks.push(UTrack::named("Track3"));
    let parts: Vec<UVoicePart> = (0..3).map(|i| UVoicePart { track_no: i, duration: 1920, ..Default::default() }).collect();
    let ids: Vec<PartId> = parts.iter().map(|p| p.id).collect();
    project.parts.extend(parts.into_iter().map(UPart::Voice));
    let mut doc = DocManager::new();
    doc.load_project(project);
    let track_of = |doc: &DocManager, id| doc.project().part(id).map(UPart::track_no);

    doc.start_undo_group(None, false);
    let command = RemoveTrackCommand::new(doc.project(), 1);
    doc.execute(Box::new(command));
    doc.end_undo_group();

    assert_eq!(doc.project().tracks.len(), 2);
    assert_eq!(track_of(&doc, ids[1]), None);
    assert_eq!(track_of(&doc, ids[2]), Some(1));

    doc.undo();
    assert_eq!(doc.project().tracks[1].track_name, "Track2");
    assert_eq!((track_of(&doc, ids[0]), track_of(&doc, ids[1]), track_of(&doc, ids[2])), (Some(0), Some(1), Some(2)));
}

#[test]
fn per_frame_validation_waits_for_flush() {
    let (mut doc, part_id) = doc_with_part();
    doc.validate_per_frame = true;

    doc.start_undo_group(None, false);
    add_note(&mut doc, part_id, note(0, 480, "a"));
    add_note(&mut doc, part_id, note(240, 480, "b"));
    assert!(!voice(doc.project(), part_id).notes[1].overlap_error);
    doc.end_undo_group();

    assert!(voice(doc.project(), part_id).notes[1].overlap_error);
}

#[test]
fn set_note_expression_sets_every_phoneme_and_undoes() {
    let (mut doc, part_id) = doc_with_part();
    let mut n = note(0, 480, "a");
    n.phoneme_indexes = vec![0, 1];
    let note_id = n.id;
    voice_part_mut(doc.project_mut(), part_id).unwrap().insert_note(n);

    doc.start_undo_group(None, false);
    let command = SetNoteExpressionCommand::new(doc.project(), part_id, note_id, abbr::VEL, vec![Some(150.0)]);
    doc.execute(Box::new(command));
    doc.end_undo_group();

    assert_eq!(voice(doc.project(), part_id).notes[0].phoneme_expressions[0].value, 150.0);
    doc.undo();
    assert!(voice(doc.project(), part_id).notes[0].phoneme_expressions.is_empty());
}

#[test]
fn warnings_replace_by_key_and_clear() {
    let mut doc = DocManager::new();
    let warning = |key: &str, title: &str| {
        Notification::Warning(crate::Warning { key: key.into(), title_key: title.into(), detail_key: None, args: Vec::new() })
    };

    doc.notify(warning("a", "first"));
    doc.notify(warning("a", "second"));
    doc.notify(warning("b", "third"));
    assert_eq!(doc.warnings().iter().map(|w| w.title_key.as_str()).collect::<Vec<_>>(), ["second", "third"]);

    doc.notify(Notification::ClearWarnings { key: Some("a".into()) });
    assert_eq!(doc.warnings().len(), 1);
    doc.notify(Notification::ClearWarnings { key: None });
    assert!(doc.warnings().is_empty());
}

#[test]
fn autosave_path_uses_the_project_file_name() {
    let mut doc = DocManager::new();
    doc.project_mut().file_path = std::env::temp_dir().join("song.ustx").to_string_lossy().into_owned();

    let path = doc.autosave_path().unwrap();

    assert_eq!(path.file_name().unwrap(), "song-autosave.ustx");
}

#[test]
fn autosave_refuses_to_overwrite_an_autosave_file() {
    let (mut doc, part_id) = doc_with_part();
    doc.project_mut().file_path = std::env::temp_dir().join("song-autosave.ustx").to_string_lossy().into_owned();
    doc.start_undo_group(None, false);
    add_note(&mut doc, part_id, note(0, 480, "a"));
    doc.end_undo_group();

    assert_eq!(doc.auto_save(), "errors.failed.autosave.isautosavefile");
}

mod phonemizer_runner {
    use super::*;

    struct TestSinger;

    impl Singer for TestSinger {
        fn id(&self) -> String {
            "test".into()
        }
        fn name(&self) -> String {
            "test".into()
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
            Some(Arc::new(UOto::dummy(phoneme)))
        }
        fn as_any(&self) -> &dyn Any {
            self
        }
    }

    /// Splits each note into a consonant 60 ticks before it and its lyric.
    struct SplitPhonemizer;

    impl Phonemizer for SplitPhonemizer {
        fn set_singer(&mut self, _singer: Option<SingerRef>) -> anyhow::Result<()> {
            Ok(())
        }
        fn process(
            &mut self,
            notes: &[Note],
            _prev: Option<&Note>,
            _next: Option<&Note>,
            _prev_neighbour: Option<&Note>,
            _next_neighbour: Option<&Note>,
            _prevs: &[Note],
            _ctx: &PhonemizerContext,
        ) -> anyhow::Result<PhonemizerResult> {
            let lyric = &notes[0].lyric;
            if lyric == "fail" {
                anyhow::bail!("cannot phonemize");
            }
            Ok(PhonemizerResult { phonemes: vec![api::Phoneme::new("k", -60), api::Phoneme::new(lyric.clone(), 0)] })
        }
    }

    const FACTORY_ID: &str = "OpenUtau.Test.SplitPhonemizer";

    fn doc_with_singer(lyrics: &[&str]) -> (DocManager, PartId) {
        api::register_factories([PhonemizerFactory::new(FACTORY_ID, "Split", "TEST", "", "", || Box::new(SplitPhonemizer))]);
        let (mut project, part_id) = project_with_part(480, 1920);
        project.tracks[0].set_singer(Some(Arc::new(TestSinger)));
        project.tracks[0].phonemizer_id = FACTORY_ID.into();
        let part = project.part_mut(part_id).unwrap().as_voice_mut().unwrap();
        for (i, lyric) in lyrics.iter().enumerate() {
            part.insert_note(note(480 * i as i32 + 120, 480, lyric));
        }
        let mut doc = DocManager::new();
        doc.start_phonemizer_runner(Default::default(), None);
        doc.load_project(project);
        (doc, part_id)
    }

    #[test]
    fn phonemes_arrive_after_pump() {
        let (mut doc, part_id) = doc_with_singer(&["la", "+", "li"]);

        doc.wait_phonemizer();

        let part = voice(doc.project(), part_id);
        let phonemes: Vec<(&str, i32)> = part.phonemes.iter().map(|p| (p.raw_phoneme.as_str(), p.raw_position)).collect();
        assert_eq!(phonemes, [("k", 60), ("la", 120), ("k", 1020), ("li", 1080)]);
        assert!(part.phonemes_up_to_date());
        assert_eq!(part.notes[0].phoneme_indexes, [0, 1]);
    }

    #[test]
    fn a_failing_note_gets_an_error_phoneme() {
        let (mut doc, part_id) = doc_with_singer(&["fail", "la"]);

        doc.wait_phonemizer();

        let part = voice(doc.project(), part_id);
        assert_eq!(part.phonemes[0].raw_phoneme, "error");
        assert!(part.phonemes[0].error);
        assert_eq!(part.phonemes[2].raw_phoneme, "la");
    }

    #[test]
    fn editing_requests_new_phonemes() {
        let (mut doc, part_id) = doc_with_singer(&["la"]);
        doc.wait_phonemizer();
        let note_id = voice(doc.project(), part_id).notes[0].id;

        doc.start_undo_group(None, false);
        let command = ChangeNoteLyricCommand::single(doc.project(), part_id, note_id, "lo");
        doc.execute(Box::new(command));
        doc.end_undo_group();
        doc.wait_phonemizer();

        assert_eq!(voice(doc.project(), part_id).phonemes[1].raw_phoneme, "lo");
    }

    #[test]
    fn phonetic_hint_and_attributes_reach_the_phonemizer() {
        let track = UTrack::default();
        let mut source = note(120, 480, " read [r iy d] ");
        source.phoneme_expressions.push(openutau_core::ustx::UExpression { index: Some(0), abbr: abbr::VEL.into(), value: 200.0 });

        let converted = crate::phonemizer_runner::to_phonemizer_note(&source, &track, 480);

        assert_eq!(converted.lyric, "read");
        assert_eq!(converted.phonetic_hint.as_deref(), Some("r iy d"));
        assert_eq!(converted.position, 600);
        assert_eq!(converted.phoneme_attributes[0].consonant_stretch_ratio, Some(0.5));
    }
}
