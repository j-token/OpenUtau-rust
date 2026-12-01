//! `Format/MusicXML.cs`: partwise MusicXML scores. Only the elements the original reads are parsed.

use std::collections::HashMap;
use std::path::Path;

use anyhow::{anyhow, bail, Context, Result};
use openutau_core::format::ustx::add_default_expressions;
use openutau_core::ustx::{UNote, UPart, UProject, UTempo, UTimeSignature, UTrack, UVoicePart};
use openutau_core::util::music_math;
use roxmltree::Node;

#[derive(Clone, Copy, PartialEq, Eq)]
enum StartStop {
    Start,
    Stop,
    Continue,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Syllabic {
    Single,
    Begin,
    End,
    Middle,
}

fn children<'a, 'input>(node: Node<'a, 'input>, name: &'static str) -> impl Iterator<Item = Node<'a, 'input>> {
    node.children().filter(move |c| c.is_element() && c.tag_name().name() == name)
}

fn child<'a, 'input>(node: Node<'a, 'input>, name: &'static str) -> Option<Node<'a, 'input>> {
    children(node, name).next()
}

fn child_text<'a>(node: Node<'a, '_>, name: &'static str) -> Option<&'a str> {
    child(node, name).map(|c| c.text().unwrap_or(""))
}

/// `xs:decimal` as `XmlConvert` reads it.
fn decimal(text: &str) -> Result<f64> {
    text.trim().parse::<f64>().map_err(|_| anyhow!("Invalid decimal \"{text}\""))
}

fn combine(has_start: bool, has_stop: bool) -> Option<StartStop> {
    match (has_start, has_stop) {
        (true, true) => Some(StartStop::Continue),
        (true, false) => Some(StartStop::Start),
        (false, true) => Some(StartStop::Stop),
        (false, false) => None,
    }
}

fn note_tie_status(note: Node) -> Option<StartStop> {
    let types: Vec<&str> = children(note, "tie").filter_map(|t| t.attribute("type")).collect();
    combine(types.contains(&"start"), types.contains(&"stop"))
}

fn note_slur_status(note: Node) -> Option<StartStop> {
    let (mut has_start, mut has_stop) = (false, false);
    for slur in children(note, "notations").flat_map(|n| children(n, "slur")) {
        match slur.attribute("type") {
            Some("start") => has_start = true,
            Some("stop") => has_stop = true,
            Some("continue") => {
                has_start = true;
                has_stop = true;
            }
            _ => {}
        }
    }
    combine(has_start, has_stop)
}

fn syllabic_status(lyric: Node) -> Syllabic {
    match child_text(lyric, "syllabic").map(str::trim) {
        Some("begin") => Syllabic::Begin,
        Some("end") => Syllabic::End,
        Some("middle") => Syllabic::Middle,
        _ => Syllabic::Single,
    }
}

fn divisions_of(attributes: Node) -> Result<Option<i32>> {
    let Some(text) = child_text(attributes, "divisions") else {
        return Ok(None);
    };
    let divisions = decimal(text)?;
    Ok((divisions > 0.0).then_some(divisions as i32))
}

/// The divisions in effect at the start of a part: the first measures may be empty or lack
/// attributes, so the first attributes giving divisions count; otherwise one per quarter note.
fn initial_divisions(part: Node) -> Result<i32> {
    for attributes in children(part, "measure").flat_map(|m| children(m, "attributes")) {
        if let Some(divisions) = divisions_of(attributes)? {
            return Ok(divisions);
        }
    }
    Ok(1)
}

/// A `<sound>` may carry only other attributes, such as dynamics; without a positive tempo it sets none.
fn measure_bpm(measure: Node) -> Result<Option<f64>> {
    for sound in children(measure, "direction").filter_map(|d| child(d, "sound")) {
        if let Some(tempo) = sound.attribute("tempo") {
            let tempo = decimal(tempo)?;
            if tempo > 0.0 {
                return Ok(Some(tempo));
            }
        }
    }
    Ok(None)
}

/// Decodes like `XmlReader`: a byte order mark, then the declared encoding, then UTF-8.
fn decode_xml(bytes: &[u8]) -> String {
    if let Some((encoding, _)) = encoding_rs::Encoding::for_bom(bytes) {
        return openutau_classic::text::decode(bytes, encoding);
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
    let declared = head.find("encoding=").and_then(|i| {
        let rest = &head[i + "encoding=".len()..];
        let quote = rest.chars().next()?;
        let rest = &rest[1..];
        rest.find(quote).map(|end| rest[..end].to_string())
    });
    let encoding = declared.and_then(|label| encoding_rs::Encoding::for_label(label.as_bytes())).unwrap_or(encoding_rs::UTF_8);
    openutau_classic::text::decode(bytes, encoding)
}

pub fn load_project(file: &Path) -> Result<UProject> {
    let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
    load_from_str(&decode_xml(&bytes))
}

pub fn load_from_str(xml: &str) -> Result<UProject> {
    let options = roxmltree::ParsingOptions { allow_dtd: true, ..Default::default() };
    let document = roxmltree::Document::parse_with_options(xml, options)?;
    let score = document.root_element();
    if score.tag_name().name() != "score-partwise" {
        bail!("Not a partwise MusicXML score");
    }

    let mut project = UProject::default();
    add_default_expressions(&mut project);
    project.tracks.clear();
    project.parts.clear();
    project.tempos.clear();
    project.time_signatures.clear();

    for part_node in children(score, "part") {
        let mut track = UTrack::new_for(&project.tracks);
        track.track_no = project.tracks.len();
        let mut part = UVoicePart { track_no: track.track_no, ..Default::default() };
        project.tracks.push(track);
        let notes = read_part_notes(&mut project, part_node)?;
        for note in notes {
            part.insert_note(note);
        }
        part.duration = part.min_dur_tick(&project.time_axis);
        project.parts.push(UPart::Voice(part));
    }
    if project.tempos.is_empty() {
        project.tempos.push(UTempo::new(0, 120.0));
    }
    if project.tempos[0].position > 0 {
        project.tempos[0].position = 0;
    }
    crate::after_load(&mut project);
    crate::validate(&mut project);
    Ok(project)
}

/// Notes of one part in the order they are created; tempos and time signatures go to the project.
fn read_part_notes(project: &mut UProject, part_node: Node) -> Result<Vec<UNote>> {
    let resolution = project.resolution();
    let mut divisions = initial_divisions(part_node)?;
    let mut prev_pos_tick = 0;
    let mut curr_pos_tick = 0;
    let mut notes: Vec<UNote> = Vec::new();
    let mut tied_notes: HashMap<i32, usize> = HashMap::new();
    let mut incomplete_lyric_note: Option<usize> = None;

    for measure in children(part_node, "measure") {
        if let Some(bpm) = measure_bpm(measure)? {
            project.tempos.push(UTempo::new(curr_pos_tick, bpm));
            log::info!("Measure {} BPM: {bpm}", measure.attribute("number").unwrap_or("0"));
        }
        for time in children(measure, "attributes").flat_map(|a| children(a, "time")) {
            let (Some(beats), Some(beat_type)) = (child_text(time, "beats"), child_text(time, "beat-type")) else {
                continue;
            };
            let beat_per_bar = beats.trim().parse().with_context(|| format!("Invalid beats {beats}"))?;
            let beat_unit = beat_type.trim().parse().with_context(|| format!("Invalid beat-type {beat_type}"))?;
            // The original stores the tick position as the bar position.
            project.time_signatures.push(UTimeSignature::new(curr_pos_tick, beat_per_bar, beat_unit));
        }

        for element in measure.children().filter(Node::is_element) {
            let ticks_of = |node: Node| -> Result<i32> {
                let duration = child_text(node, "duration").map(decimal).transpose()?.unwrap_or(0.0);
                Ok(duration as i32 * resolution / divisions)
            };
            match element.tag_name().name() {
                "note" => {
                    let dur_tick = ticks_of(element)?;
                    let pos_tick = if child(element, "chord").is_none() { curr_pos_tick } else { prev_pos_tick };
                    if child(element, "rest").is_none() {
                        let context = NoteContext { pos_tick, dur_tick };
                        read_note(project, element, context, &mut notes, &mut tied_notes, &mut incomplete_lyric_note)?;
                    }
                    prev_pos_tick = pos_tick;
                    curr_pos_tick = pos_tick + dur_tick;
                }
                "backup" => {
                    curr_pos_tick -= ticks_of(element)?;
                    prev_pos_tick = curr_pos_tick;
                }
                "forward" => {
                    curr_pos_tick += ticks_of(element)?;
                    prev_pos_tick = curr_pos_tick;
                }
                "attributes" => {
                    // Divisions may change in the middle of a part, even mid-measure.
                    if let Some(new_divisions) = divisions_of(element)? {
                        divisions = new_divisions;
                    }
                }
                _ => {}
            }
        }
    }
    Ok(notes)
}

struct NoteContext {
    pos_tick: i32,
    dur_tick: i32,
}

fn read_note(
    project: &UProject,
    element: Node,
    context: NoteContext,
    notes: &mut Vec<UNote>,
    tied_notes: &mut HashMap<i32, usize>,
    incomplete_lyric_note: &mut Option<usize>,
) -> Result<()> {
    let pitch = child(element, "pitch").ok_or_else(|| anyhow!("Note without pitch"))?;
    let step = child_text(pitch, "step").ok_or_else(|| anyhow!("Pitch without step"))?.trim();
    let octave: i32 = child_text(pitch, "octave").ok_or_else(|| anyhow!("Pitch without octave"))?.trim().parse()?;
    let alter = child_text(pitch, "alter").map(decimal).transpose()?.unwrap_or(0.0);
    let tone = music_math::name_to_tone(&format!("{step}{octave}")) + alter as i32;
    let tie_status = note_tie_status(element);
    let slur_status = note_slur_status(element);
    let first_lyric = child(element, "lyric");
    let syllabic = first_lyric.map(syllabic_status).unwrap_or(Syllabic::Single);

    let mut new_note = |notes: &mut Vec<UNote>| -> Result<usize> {
        let mut note = project.create_note_at(tone, context.pos_tick, context.dur_tick);
        if let Some(lyric) = first_lyric {
            let text = child(lyric, "text").ok_or_else(|| anyhow!("Lyric without text"))?.text().unwrap_or("").to_string();
            let continues_word = matches!(syllabic, Syllabic::Middle | Syllabic::End);
            match *incomplete_lyric_note {
                // Following syllables of a word join the first note's lyric; their notes extend it.
                Some(word_note) if continues_word => {
                    notes[word_note].lyric.push_str(&text);
                    note.lyric = "+".into();
                }
                _ => {
                    note.lyric = text;
                    *incomplete_lyric_note = Some(notes.len());
                }
            }
            if matches!(syllabic, Syllabic::Single | Syllabic::End) {
                *incomplete_lyric_note = None;
            }
        } else if matches!(slur_status, Some(StartStop::Continue | StartStop::Stop)) {
            // A slur extends the current syllable, which OpenUtau writes as +~.
            note.lyric = "+~".into();
        }
        notes.push(note);
        Ok(notes.len() - 1)
    };

    match tie_status {
        Some(StartStop::Start) => {
            let index = new_note(notes)?;
            tied_notes.insert(tone, index);
        }
        Some(StartStop::Continue) => match tied_notes.get(&tone) {
            Some(&index) => notes[index].duration += context.dur_tick,
            None => {
                let index = new_note(notes)?;
                tied_notes.insert(tone, index);
            }
        },
        Some(StartStop::Stop) => match tied_notes.remove(&tone) {
            Some(index) => notes[index].duration += context.dur_tick,
            None => {
                new_note(notes)?;
            }
        },
        None => {
            new_note(notes)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn load(name: &str) -> UProject {
        load_project(&crate::test_file(&format!("Files/MusicXML/{name}"))).unwrap()
    }

    fn first_part(project: &UProject) -> &UVoicePart {
        project.parts[0].as_voice().unwrap()
    }

    fn assert_legato(part: &UVoicePart) {
        for pair in part.notes.windows(2) {
            assert_eq!(pair[0].duration, pair[1].position - pair[0].position);
        }
    }

    fn load_from_measures(measures: &str) -> UProject {
        let xml = format!(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<score-partwise version="4.0">
  <part-list><score-part id="P1"><part-name>Voice</part-name></score-part></part-list>
  <part id="P1">{measures}</part>
</score-partwise>"#
        );
        load_from_str(&xml).unwrap()
    }

    #[test]
    fn pitches() {
        let project = load("01a-Pitches-Pitches.musicxml");
        let part = first_part(&project);
        let tones_orig = [
            43, 45, 47, 48, 50, 52, 53, 55, 57, 59, 60, 62, 64, 65, 67, 69, 71, 72, 74, 76, 77, 79, 81, 83, 84, 86, 88, 89, 91, 93, 95, 96,
        ];
        let mut tones: Vec<i32> = tones_orig.to_vec();
        tones.extend(tones_orig.iter().map(|t| t + 1));
        tones.extend(tones_orig.iter().map(|t| t - 1));
        tones.extend([64, 65, 67, 69, 71, 72, 74, 76, 74, 70, 73, 73, 73, 73]);

        assert_eq!(part.position, 0);
        assert_legato(part);
        assert_eq!(part.notes[0].position, 0);
        for (note, tone) in part.notes.iter().zip(&tones) {
            assert_eq!(note.duration, 480);
            assert_eq!(note.tone, *tone);
        }
    }

    #[test]
    fn rests() {
        assert!(first_part(&load("02a-Rests-Durations.musicxml")).notes.is_empty());
        assert!(first_part(&load("02b-Rests-PitchedRests.musicxml")).notes.is_empty());
    }

    #[test]
    fn multimeasure_time_signature_rests() {
        let project = load("02d-Rests-Multimeasure-TimeSignatures.musicxml");
        let part = first_part(&project);

        assert_eq!(part.notes.len(), 1);
        assert_eq!(part.notes[0].position, (2 * 4 + 3 * 3 + 2 * 2 + 2 * 4) * 480);
        assert_eq!(part.notes[0].duration, 4 * 480);
    }

    #[test]
    fn rhythm_durations() {
        let project = load("03aa-Rhythm-Durations.musicxml");
        let part = first_part(&project);
        let base = [128, 64, 32, 16, 8, 4, 2, 1, 1];
        let lengths: Vec<i32> =
            base.iter().map(|l| l * 30).chain(base.iter().map(|l| l * 45)).chain(base.iter().skip(2).map(|l| l * 105)).collect();

        assert_eq!(part.notes[0].position, 0);
        assert_legato(part);
        for (note, length) in part.notes.iter().zip(&lengths) {
            assert_eq!(note.tone, 72);
            assert_eq!(note.duration, *length);
        }
    }

    #[test]
    fn rhythm_division_change() {
        let project = load("03c-Rhythm-DivisionChange.musicxml");
        let part = first_part(&project);

        assert_eq!(part.notes[0].position, 0);
        assert_legato(part);
        assert_eq!(part.notes.iter().map(|n| n.duration).collect::<Vec<_>>(), vec![480, 480, 480, 480, 960, 960]);
        assert!(part.notes.iter().all(|n| n.tone == 72));
    }

    #[test]
    fn rhythm_backup() {
        let project = load("03b-Rhythm-Backup.musicxml");
        let mut notes: Vec<&UNote> = first_part(&project).notes.iter().collect();
        notes.sort_by_key(|n| (n.position, n.tone));

        assert_eq!(notes.len(), 4);
        assert_eq!(notes.iter().map(|n| n.position).collect::<Vec<_>>(), vec![0, 480, 480, 960]);
        assert!(notes.iter().all(|n| n.duration == 480));
        assert_eq!(notes.iter().map(|n| n.tone).collect::<Vec<_>>(), vec![60, 57, 60, 57]);
    }

    #[test]
    fn tie() {
        let project = load("33b-Spanners-Tie.musicxml");
        let part = first_part(&project);

        assert_eq!(part.notes.len(), 1);
        assert_eq!(part.notes[0].position, 0);
        assert_eq!(part.notes[0].duration, 480 * 8);
    }

    #[test]
    fn chords() {
        let project = load("21c-Chords-ThreeNotesDuration.musicxml");
        let part = first_part(&project);
        let positions = [0, 0, 0, 720, 720, 960, 960, 960, 1440, 1440, 1440, 1920, 1920, 1920, 2400, 2400, 2400, 2880, 2880, 2880];
        let durations = [720, 720, 720, 240, 240, 480, 480, 480, 480, 480, 480, 480, 480, 480, 480, 480, 480, 960, 960, 960];

        assert_eq!(part.notes.iter().map(|n| n.position).collect::<Vec<_>>(), positions);
        assert_eq!(part.notes.iter().map(|n| n.duration).collect::<Vec<_>>(), durations);
    }

    #[test]
    fn sound_without_tempo_does_not_set_tempo() {
        let project = load("sound-dynamics-without-tempo.musicxml");

        assert_eq!(project.tempos, vec![UTempo::new(0, 100.0), UTempo::new(480 * 4 * 2, 80.0)]);
    }

    #[test]
    fn lyrics() {
        let project = load("61a-Lyrics.musicxml");
        let notes = &first_part(&project).notes;

        assert_eq!(notes[0].position, 0);
        assert_legato(first_part(&project));
        for note in &notes[..notes.len() - 1] {
            assert_eq!((note.tone, note.duration), (69, 480));
        }
        assert_eq!((notes.last().unwrap().tone, notes.last().unwrap().duration), (69, 960));
        let lyric = |i: usize| notes[i].lyric.as_str();
        assert_eq!([lyric(0), lyric(1), lyric(2), lyric(3), lyric(5), lyric(7), lyric(9)], ["Tralali", "+", "+", "Ja!", "Trara!", "+", "Bah!"]);
    }

    #[test]
    fn empty_measures() {
        for measures in [r#"<measure number="1"></measure>"#, r#"<measure number="1"/>"#, r#"<measure number="1"/><measure number="2"/>"#] {
            assert!(first_part(&load_from_measures(measures)).notes.is_empty());
        }
    }

    #[test]
    fn empty_first_measure() {
        let project = load_from_measures(
            r#"<measure number="1"/><measure number="2"><attributes><divisions>2</divisions></attributes>
  <note><pitch><step>C</step><octave>4</octave></pitch><duration>2</duration></note></measure>"#,
        );

        assert_eq!(first_part(&project).notes[0].duration, 480);
    }

    #[test]
    fn measure_without_attributes() {
        let project = load_from_measures(
            r#"<measure number="1"><note><pitch><step>C</step><octave>4</octave></pitch><duration>1</duration></note></measure>"#,
        );
        let notes = &first_part(&project).notes;

        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0].tone, 60);
        assert_eq!(notes[0].duration, 480);
    }

    #[test]
    fn divisions_inherited() {
        let project = load_from_measures(
            r#"<measure number="1"><attributes><divisions>4</divisions></attributes>
  <note><pitch><step>C</step><octave>4</octave></pitch><duration>4</duration></note></measure>
<measure number="2"><note><pitch><step>D</step><octave>4</octave></pitch><duration>4</duration></note></measure>"#,
        );
        let notes = &first_part(&project).notes;

        assert_eq!(notes.len(), 2);
        assert!(notes.iter().all(|n| n.duration == 480));
    }
}
