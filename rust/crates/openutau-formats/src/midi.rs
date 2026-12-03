//! `Format/MidiWriter.cs`: MIDI import and export.

use std::collections::{HashMap, VecDeque};
use std::path::Path;

use anyhow::{bail, Context, Result};
use encoding_rs::Encoding;
use midly::num::{u15, u24, u28, u4, u7};
use midly::{Format, Header, MetaMessage, MidiMessage, Smf, Timing, TrackEvent, TrackEventKind};
use openutau_core::format::ustx::add_default_expressions;
use openutau_core::ustx::{UPart, UProject, UTempo, UTimeSignature, UTrack, UVoicePart};
use openutau_core::util::note_presets;

const DEFAULT_TEMPO_US: u32 = 500_000;

/// Text events are decoded with one encoding guessed from all of them, as `EncodingDetector` does.
fn detect_text_encoding(smf: &Smf) -> &'static Encoding {
    let mut bytes = Vec::new();
    for event in smf.tracks.iter().flatten() {
        if let TrackEventKind::Meta(meta) = event.kind {
            if let Some(text) = meta_text(&meta) {
                bytes.extend_from_slice(text);
            }
        }
    }
    if std::str::from_utf8(&bytes).is_ok() {
        return encoding_rs::UTF_8;
    }
    let mut detector = chardetng::EncodingDetector::new();
    detector.feed(&bytes, true);
    detector.guess(None, true)
}

fn meta_text<'a>(meta: &MetaMessage<'a>) -> Option<&'a [u8]> {
    match *meta {
        MetaMessage::Text(t)
        | MetaMessage::Copyright(t)
        | MetaMessage::TrackName(t)
        | MetaMessage::InstrumentName(t)
        | MetaMessage::Lyric(t)
        | MetaMessage::Marker(t)
        | MetaMessage::CuePoint(t)
        | MetaMessage::ProgramName(t)
        | MetaMessage::DeviceName(t) => Some(t),
        _ => None,
    }
}

struct MidiFile<'a> {
    smf: Smf<'a>,
    ppq: i64,
    encoding: &'static Encoding,
}

fn parse(bytes: &[u8]) -> Result<MidiFile<'_>> {
    let smf = Smf::parse(bytes)?;
    let Timing::Metrical(ppq) = smf.header.timing else {
        bail!("Only MIDI files timed in ticks per quarter note are supported");
    };
    let encoding = detect_text_encoding(&smf);
    Ok(MidiFile { ppq: ppq.as_int() as i64, smf, encoding })
}

fn absolute_events<'a, 'b>(track: &'b [TrackEvent<'a>]) -> impl Iterator<Item = (i64, &'b TrackEvent<'a>)> {
    track.iter().scan(0i64, |time, event| {
        *time += event.delta.as_int() as i64;
        Some((*time, event))
    })
}

/// A value line of the tempo map: setting the value already in effect changes nothing,
/// and setting at the time of an existing change replaces it.
fn set_value<T: PartialEq + Copy>(changes: &mut Vec<(i64, T)>, default: T, time: i64, value: T) {
    let current = changes.iter().rev().find(|c| c.0 <= time).map(|c| c.1).unwrap_or(default);
    if current == value {
        return;
    }
    match changes.iter_mut().find(|c| c.0 == time) {
        Some(change) => change.1 = value,
        None => {
            let index = changes.partition_point(|c| c.0 <= time);
            changes.insert(index, (time, value));
        }
    }
}

/// `(time, µs per quarter note)`.
type TempoChanges = Vec<(i64, u32)>;
/// `(time, (numerator, denominator))`.
type TimeSignatureChanges = Vec<(i64, (i32, i32))>;

/// Tempo and time signature changes merged from every track.
fn tempo_map(smf: &Smf) -> (TempoChanges, TimeSignatureChanges) {
    let mut events: Vec<(i64, MetaMessage)> = Vec::new();
    for track in &smf.tracks {
        for (time, event) in absolute_events(track) {
            if let TrackEventKind::Meta(meta @ (MetaMessage::Tempo(_) | MetaMessage::TimeSignature(..))) = event.kind {
                events.push((time, meta));
            }
        }
    }
    events.sort_by_key(|e| e.0);
    let mut tempos = Vec::new();
    let mut time_signatures = Vec::new();
    for (time, meta) in events {
        match meta {
            MetaMessage::Tempo(us) => set_value(&mut tempos, DEFAULT_TEMPO_US, time, us.as_int()),
            MetaMessage::TimeSignature(numerator, denominator_power, _, _) => {
                let denominator = 1i32.checked_shl(denominator_power as u32).unwrap_or(i32::MAX);
                set_value(&mut time_signatures, (4, 4), time, (numerator as i32, denominator));
            }
            _ => {}
        }
    }
    (tempos, time_signatures)
}

pub fn parse_tempos(changes: &[(i64, u32)], ppq: i64) -> Vec<UTempo> {
    let mut tempos = Vec::new();
    let Some(first) = changes.first() else {
        return vec![UTempo::new(0, 120.0)];
    };
    if first.0 > 0 {
        tempos.push(UTempo::new(0, 120.0));
    }
    for &(time, us) in changes {
        tempos.push(UTempo::new((time * 480 / ppq) as i32, 60.0 / us as f64 * 1_000_000.0));
    }
    tempos
}

pub fn parse_time_signatures(changes: &[(i64, (i32, i32))], ppq: i64) -> Vec<UTimeSignature> {
    let mut last = UTimeSignature::new(0, 4, 4);
    let Some(first) = changes.first() else {
        return vec![last];
    };
    let mut signatures = Vec::new();
    if first.0 > 0 {
        signatures.push(last);
    }
    let mut last_time = 0;
    for &(time, (numerator, denominator)) in changes {
        let quarters = (time as i32) / ppq as i32;
        last = UTimeSignature::new(last.bar_position + (quarters - last_time) * last.beat_unit / 4 / last.beat_per_bar, numerator, denominator);
        signatures.push(last);
        last_time = quarters;
    }
    signatures
}

struct MidiNote {
    start: i64,
    length: i64,
    key: i32,
}

/// `TrackChunk.GetNotes`: Note On matched with the earliest open Note On of the same channel and key.
fn track_notes(track: &[TrackEvent]) -> Vec<MidiNote> {
    let mut open: HashMap<(u8, u8), VecDeque<(i64, usize)>> = HashMap::new();
    let mut notes: Vec<(usize, MidiNote)> = Vec::new();
    for (order, (time, event)) in absolute_events(track).enumerate() {
        let TrackEventKind::Midi { channel, message } = event.kind else {
            continue;
        };
        let (key, is_on) = match message {
            MidiMessage::NoteOn { key, vel } => (key.as_int(), vel.as_int() > 0),
            MidiMessage::NoteOff { key, .. } => (key.as_int(), false),
            _ => continue,
        };
        let slot = (channel.as_int(), key);
        if is_on {
            open.entry(slot).or_default().push_back((time, order));
        } else if let Some((start, start_order)) = open.get_mut(&slot).and_then(VecDeque::pop_front) {
            notes.push((start_order, MidiNote { start, length: time - start, key: key as i32 }));
        }
    }
    notes.sort_by_key(|(order, note)| (note.start, *order));
    notes.into_iter().map(|(_, note)| note).collect()
}

fn parse_parts(midi: &MidiFile, project: &UProject) -> Vec<UVoicePart> {
    let presets = note_presets::current();
    let resolution = project.resolution() as i64;
    let mut parts = Vec::new();
    for track in &midi.smf.tracks {
        let notes = track_notes(track);
        if notes.is_empty() {
            continue;
        }
        let mut lyrics: HashMap<i64, String> = HashMap::new();
        let mut track_name = None;
        for (time, event) in absolute_events(track) {
            match event.kind {
                TrackEventKind::Meta(MetaMessage::Lyric(text)) => {
                    lyrics.entry(time).or_insert_with(|| midi.encoding.decode_without_bom_handling(text).0.into_owned());
                }
                TrackEventKind::Meta(MetaMessage::TrackName(text)) if track_name.is_none() => {
                    track_name = Some(midi.encoding.decode_without_bom_handling(text).0.into_owned());
                }
                _ => {}
            }
        }
        let mut part = UVoicePart::default();
        if let Some(name) = track_name {
            part.name = name;
        }
        for midi_note in notes {
            let mut note = project.create_note_at(
                midi_note.key,
                (midi_note.start * resolution / midi.ppq) as i32,
                (midi_note.length * resolution / midi.ppq) as i32,
            );
            let mut lyric = lyrics.get(&midi_note.start).cloned().unwrap_or_else(|| presets.default_lyric.clone());
            if lyric == "-" {
                lyric = "+~".into();
            }
            note.lyric = lyric;
            if presets.auto_vibrato_toggle && note.duration >= presets.auto_vibrato_note_duration {
                note.vibrato.set_length(presets.default_vibrato.vibrato_length);
            }
            part.insert_note(note);
        }
        parts.push(part);
    }
    parts
}

/// `MidiWriter.LoadProject`: a new project with one track per MIDI track that has notes.
pub fn load_project(file: &Path) -> Result<UProject> {
    let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
    let midi = parse(&bytes)?;
    let mut project = UProject::default();
    add_default_expressions(&mut project);
    project.file_path = file.to_string_lossy().into_owned();
    let (tempo_changes, time_signature_changes) = tempo_map(&midi.smf);
    project.time_signatures = parse_time_signatures(&time_signature_changes, midi.ppq);
    project.tempos = parse_tempos(&tempo_changes, midi.ppq);
    project.tracks.clear();
    for mut part in parse_parts(&midi, &project) {
        let mut track = UTrack::new_for(&project.tracks);
        track.track_no = project.tracks.len();
        part.track_no = track.track_no;
        if part.name != "New Part" {
            track.track_name = part.name.clone();
        }
        track.rebuild_exp_table(&project.expressions);
        part.after_load(&track.exp_table, &project.time_axis);
        project.tracks.push(track);
        project.parts.push(UPart::Voice(part));
    }
    crate::validate(&mut project);
    Ok(project)
}

/// `MidiWriter.Load`: the voice parts of a MIDI file, for importing into an existing project.
pub fn load_parts(file: &Path, project: &UProject) -> Result<Vec<UVoicePart>> {
    let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
    let midi = parse(&bytes)?;
    Ok(parse_parts(&midi, project))
}

/// `MidiWriter.Save`: a tempo track, then one track per project track with lyrics and notes.
pub fn save(file: &Path, project: &UProject) -> Result<()> {
    let resolution = project.resolution();
    let mut tempo_track: Vec<(i64, TrackEventKind)> = Vec::new();
    let mut time_signatures = Vec::new();
    let mut last = UTimeSignature::new(0, 4, 4);
    let mut last_time = 0;
    for signature in &project.time_signatures {
        let time = last_time + (signature.bar_position - last.bar_position) * last.beat_per_bar * 4 / last.beat_unit * resolution;
        set_value(&mut time_signatures, (4, 4), time as i64, (signature.beat_per_bar, signature.beat_unit));
        last = *signature;
        last_time = time;
    }
    let mut tempos = Vec::new();
    for tempo in &project.tempos {
        let us = (60_000_000.0 / tempo.bpm).round_ties_even() as u32;
        set_value(&mut tempos, DEFAULT_TEMPO_US, tempo.position as i64, us);
    }
    for (time, (numerator, denominator)) in time_signatures {
        let power = (denominator.max(1) as u32).trailing_zeros() as u8;
        tempo_track.push((time, TrackEventKind::Meta(MetaMessage::TimeSignature(numerator as u8, power, 24, 8))));
    }
    for (time, us) in tempos {
        tempo_track.push((time, TrackEventKind::Meta(MetaMessage::Tempo(u24::new(us.min(0xFF_FFFF))))));
    }

    let lyric_bytes: Vec<Vec<Vec<u8>>> = project
        .parts
        .iter()
        .map(|part| match part {
            UPart::Voice(voice) => voice
                .notes
                .iter()
                .map(|note| {
                    let lyric = if note.lyric == "+~" || note.lyric == "+*" { "-" } else { note.lyric.as_str() };
                    lyric.as_bytes().to_vec()
                })
                .collect(),
            UPart::Wave(_) => Vec::new(),
        })
        .collect();
    let mut tracks: Vec<Vec<(i64, TrackEventKind)>> =
        project.tracks.iter().map(|t| vec![(0, TrackEventKind::Meta(MetaMessage::TrackName(t.track_name.as_bytes())))]).collect();
    for (part, lyrics) in project.parts.iter().zip(&lyric_bytes) {
        let UPart::Voice(voice) = part else {
            continue;
        };
        let Some(events) = tracks.get_mut(voice.track_no) else {
            continue;
        };
        let offset = voice.position as i64;
        for (note, lyric) in voice.notes.iter().zip(lyrics) {
            if !(0..=127).contains(&note.tone) {
                continue;
            }
            let key = u7::new(note.tone as u8);
            let vel = u7::new(45);
            let channel = u4::new(0);
            let start = note.position as i64 + offset;
            events.push((start, TrackEventKind::Meta(MetaMessage::Lyric(lyric))));
            events.push((start, TrackEventKind::Midi { channel, message: MidiMessage::NoteOn { key, vel } }));
            events.push((start + note.duration as i64, TrackEventKind::Midi { channel, message: MidiMessage::NoteOff { key, vel } }));
        }
    }

    let mut smf = Smf::new(Header::new(Format::Parallel, Timing::Metrical(u15::new(resolution as u16))));
    for events in std::iter::once(tempo_track).chain(tracks) {
        smf.tracks.push(to_track(events));
    }
    smf.save(file).with_context(|| format!("Failed to write {}", file.display()))
}

fn to_track(mut events: Vec<(i64, TrackEventKind)>) -> Vec<TrackEvent> {
    events.sort_by_key(|e| e.0);
    let mut track = Vec::with_capacity(events.len() + 1);
    let mut previous = 0;
    for (time, kind) in events {
        let time = time.max(previous);
        track.push(TrackEvent { delta: u28::new((time - previous) as u32), kind });
        previous = time;
    }
    track.push(TrackEvent { delta: u28::new(0), kind: TrackEventKind::Meta(MetaMessage::EndOfTrack) });
    track
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::format::ustx;
    use openutau_core::ustx::UNote;

    #[test]
    fn tempos_from_changes_start_at_zero() {
        assert_eq!(parse_tempos(&[], 480), vec![UTempo::new(0, 120.0)]);
        assert_eq!(parse_tempos(&[(960, 600_000)], 960), vec![UTempo::new(0, 120.0), UTempo::new(480, 100.0)]);
    }

    #[test]
    fn time_signatures_are_placed_in_bars() {
        let signatures = parse_time_signatures(&[(0, (3, 4)), (4 * 3 * 480, (6, 8))], 480);

        assert_eq!(signatures, vec![UTimeSignature::new(0, 3, 4), UTimeSignature::new(4, 6, 8)]);
    }

    #[test]
    fn saved_midi_loads_back() {
        let mut project = ustx::create();
        project.tempos = vec![UTempo::new(0, 120.0), UTempo::new(960, 150.0)];
        project.time_signatures = vec![UTimeSignature::new(0, 3, 4)];
        let mut part = UVoicePart { position: 480, ..Default::default() };
        part.insert_note(project.create_note_at(60, 0, 480));
        part.insert_note(UNote { lyric: "あ".into(), ..project.create_note_at(64, 480, 240) });
        part.insert_note(UNote { lyric: "+~".into(), ..project.create_note_at(65, 720, 240) });
        project.parts.push(UPart::Voice(part));
        project.tracks[0].track_name = "Vocal".into();
        let path = std::env::temp_dir().join(format!("openutau-formats-{}.mid", std::process::id()));

        save(&path, &project).unwrap();
        let result = load_project(&path);
        std::fs::remove_file(&path).unwrap();
        let loaded = result.unwrap();

        assert_eq!(loaded.tempos, vec![UTempo::new(0, 120.0), UTempo::new(960, 150.0)]);
        assert_eq!(loaded.time_signatures, vec![UTimeSignature::new(0, 3, 4)]);
        assert_eq!(loaded.tracks[0].track_name, "Vocal");
        let notes = &loaded.parts[0].as_voice().unwrap().notes;
        let summary: Vec<(i32, i32, i32, &str)> = notes.iter().map(|n| (n.position, n.duration, n.tone, n.lyric.as_str())).collect();
        assert_eq!(summary, vec![(480, 480, 60, "a"), (960, 240, 64, "あ"), (1200, 240, 65, "+~")]);
    }
}
