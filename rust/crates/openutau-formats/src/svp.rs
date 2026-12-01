//! `Format/SVP.cs`: Synthesizer V Studio projects (`.svp`, SV1 and SV2 layouts).

use std::path::Path;

use anyhow::{anyhow, Context, Result};
use indexmap::{IndexMap, IndexSet};
use openutau_core::format::ustx::add_default_expressions;
use openutau_core::ustx::{
    abbr, MissingSinger, PitchPoint, PitchPointShape, UCurve, UExpressionDescriptor, UPart, UProject, UTempo, UTimeSignature, UTrack,
    UVoicePart, UWavePart,
};
use serde::Deserialize;
use serde_json::Value;

use crate::ImportEnv;

const BLICKS_PER_QUARTER: f64 = 705_600_000.0;
const SAMPLE_STEP: usize = 5;

#[derive(Deserialize, Default)]
#[serde(default)]
struct SvpProject {
    time: Option<SvpTime>,
    library: Option<Vec<SvpGroup>>,
    groups: Option<Vec<SvpGroup>>,
    tracks: Option<Vec<SvpTrack>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SvpTime {
    meter: Option<Vec<SvpMeter>>,
    tempo: Option<Vec<SvpTempo>>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SvpMeter {
    index: i32,
    numerator: i32,
    denominator: i32,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SvpTempo {
    position: i64,
    bpm: f64,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct SvpGroup {
    uuid: Option<String>,
    name: Option<String>,
    notes: Option<Vec<SvpNote>>,
    parameters: Option<SvpParameters>,
    #[serde(rename = "vocalModes")]
    vocal_modes: Option<IndexMap<String, Value>>,
    #[serde(rename = "pitchControls")]
    pitch_controls: Option<Vec<SvpPitchControl>>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct SvpPitchControl {
    pos: i64,
    pitch: f64,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct SvpDatabase {
    name: Option<String>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct SvpParameters {
    pitch_delta: Option<SvpCurve>,
    loudness: Option<SvpCurve>,
    tension: Option<SvpCurve>,
    breathiness: Option<SvpCurve>,
    gender: Option<SvpCurve>,
    voicing: Option<SvpCurve>,
    tone_shift: Option<SvpCurve>,
    mouth_opening: Option<SvpCurve>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct SvpCurve {
    points: Option<Vec<f64>>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct SvpTrack {
    name: Option<String>,
    parameters: Option<SvpParameters>,
    main_group: Option<SvpGroup>,
    main_ref: Option<SvpRef>,
    groups: Option<Vec<Option<SvpRef>>>,
    #[serde(rename = "mainGroupSV2")]
    main_group_sv2: Option<SvpRef>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct SvpRef {
    #[serde(rename = "groupID")]
    group_id: Option<String>,
    blick_offset: i64,
    blick_absolute_begin: i64,
    pitch_offset: i32,
    system_pitch_delta: Option<SvpCurve>,
    database: Option<SvpDatabase>,
    is_instrumental: bool,
    audio: Option<SvpAudio>,
    voice: Option<SvpVoice>,
}

/// Singing parameters, shared by a reference's voice and a note's attributes.
#[derive(Deserialize, Default, Clone)]
#[serde(default)]
#[allow(non_snake_case)]
struct SvpVoice {
    #[serde(rename = "vocalModeParams")]
    vocal_mode_params: Option<IndexMap<String, Value>>,
    tF0Offset: Option<f64>,
    tF0Left: Option<f64>,
    tF0Right: Option<f64>,
    dF0Left: Option<f64>,
    dF0Right: Option<f64>,
    dF0Vbr: Option<f64>,
    fF0Vbr: Option<f64>,
    tF0VbrStart: Option<f64>,
    tension: Option<f64>,
    breathiness: Option<f64>,
    gender: Option<f64>,
    voicing: Option<f64>,
    toneShift: Option<f64>,
    mouthOpening: Option<f64>,
    paramTension: Option<f64>,
    paramBreathiness: Option<f64>,
    paramGender: Option<f64>,
    paramVoicing: Option<f64>,
    paramToneShift: Option<f64>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct SvpAudio {
    filename: Option<String>,
    duration: f64,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default, rename_all = "camelCase")]
struct SvpNote {
    musical_type: Option<String>,
    onset: i64,
    duration: i64,
    lyrics: Option<String>,
    phonemes: Option<String>,
    pitch: i32,
    instant_mode: Option<bool>,
    attributes: Option<SvpVoice>,
    system_attributes: Option<SvpVoice>,
}

type Points = Vec<(f64, f64)>;

/// `SVP.Load` and `SVP2.Load`.
pub fn load(file: &Path, is_sv2: bool, env: &dyn ImportEnv) -> Result<UProject> {
    let kind = if is_sv2 { "SV2" } else { "SVP" };
    let parse = || -> Result<UProject> {
        let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
        let text = openutau_classic::text::decode(&bytes, encoding_rs::UTF_8);
        let svp: SvpProject = serde_json::from_str(text.trim_end_matches('\0'))?;
        convert(svp, file, is_sv2, env)
    };
    parse().map_err(|e| anyhow!("Error loading {kind} file: {e}"))
}

fn vocal_mode_param(value: &Value) -> f64 {
    match value {
        Value::Object(map) => map.get("timbre").and_then(Value::as_f64).unwrap_or(0.0),
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

fn round_to_int(value: f64) -> i32 {
    value.round_ties_even() as i32
}

fn convert(svp: SvpProject, file: &Path, is_sv2: bool, env: &dyn ImportEnv) -> Result<UProject> {
    let mut project = UProject::default();
    add_default_expressions(&mut project);
    project.register_expression(D::curve("tension (curve)", abbr::TENC, -100.0, 100.0, 0.0));
    project.register_expression(D::curve("breathiness (curve)", abbr::BREC, -100.0, 100.0, 0.0));
    project.register_expression(D::curve("gender (curve)", abbr::GENC, -100.0, 100.0, 0.0));
    project.register_expression(D::curve("voicing (curve)", abbr::VOIC, -100.0, 100.0, 0.0));
    project.register_expression(D::curve("tone shift (curve)", abbr::SHFC, -100.0, 100.0, 0.0));
    if is_sv2 {
        project.register_expression(D::curve("mouth opening (curve)", "opec", -100.0, 100.0, 0.0));
    }

    let blicks_per_tick = BLICKS_PER_QUARTER / project.resolution() as f64;
    let time = svp.time.unwrap_or_default();
    project.time_signatures = match time.meter {
        Some(meter) => {
            let mut signatures: Vec<UTimeSignature> =
                meter.iter().map(|m| UTimeSignature::new(m.index.max(0), m.numerator.max(1), m.denominator.max(1))).collect();
            signatures.sort_by_key(|s| s.bar_position);
            signatures
        }
        None => vec![UTimeSignature::new(0, 4, 4)],
    };
    project.tempos = match time.tempo {
        Some(tempos) => {
            let mut tempos: Vec<UTempo> =
                tempos.iter().map(|t| UTempo::new(round_to_int(t.position as f64 / blicks_per_tick).max(0), t.bpm.max(10.0))).collect();
            tempos.sort_by_key(|t| t.position);
            tempos
        }
        None => vec![UTempo::new(0, 120.0)],
    };
    if !project.tempos.iter().any(|t| t.position == 0) {
        let bpm = project.tempos.first().map(|t| t.bpm).unwrap_or(120.0);
        project.tempos.insert(0, UTempo::new(0, bpm));
    }
    project.build_time_axis();

    let mut library_groups: IndexMap<String, SvpGroup> = IndexMap::new();
    for group in svp.library.iter().flatten().chain(svp.groups.iter().flatten()) {
        if let Some(uuid) = group.uuid.as_ref().filter(|u| !u.is_empty()) {
            library_groups.insert(uuid.clone(), group.clone());
        }
    }

    for svp_track in svp.tracks.unwrap_or_default() {
        let mut converter = TrackConverter {
            project: &mut project,
            svp_track: &svp_track,
            library_groups: &library_groups,
            blicks_per_tick,
            is_sv2,
            track_no: 0,
            singer_name: String::new(),
            has_content: false,
            has_notes: false,
        };
        converter.track_no = converter.project.tracks.len();
        let mut references: Vec<&SvpRef> = Vec::new();
        references.extend(svp_track.main_ref.as_ref());
        if is_sv2 {
            references.extend(svp_track.main_group_sv2.as_ref());
        }
        references.extend(svp_track.groups.iter().flatten().flatten());
        for reference in references {
            converter.convert_reference(reference, file, env)?;
        }

        let TrackConverter { track_no, singer_name, has_content, has_notes, .. } = converter;
        if has_content {
            let mut track = UTrack::new_for(&project.tracks);
            track.track_no = track_no;
            track.track_name = svp_track.name.clone().unwrap_or_else(|| "Unnamed Track".into());
            let fallback = if has_notes { "" } else { "Instrumental" };
            let name = if singer_name.trim().is_empty() { fallback } else { singer_name.as_str() };
            track.set_singer(Some(MissingSinger::create(name)));
            project.tracks.push(track);
        }
    }
    if project.tracks.is_empty() {
        let mut track = UTrack::new_for(&project.tracks);
        track.set_singer(Some(MissingSinger::create("Unknown")));
        project.tracks.push(track);
    }
    crate::validate(&mut project);
    Ok(project)
}

struct TrackConverter<'a> {
    project: &'a mut UProject,
    svp_track: &'a SvpTrack,
    library_groups: &'a IndexMap<String, SvpGroup>,
    blicks_per_tick: f64,
    is_sv2: bool,
    track_no: usize,
    singer_name: String,
    has_content: bool,
    has_notes: bool,
}

/// Curve points of one parameter from a group and from its track.
#[derive(Default)]
struct CurvePair {
    group: Points,
    track: Points,
}

impl TrackConverter<'_> {
    fn convert_reference(&mut self, reference: &SvpRef, svp_file: &Path, env: &dyn ImportEnv) -> Result<()> {
        if reference.is_instrumental {
            self.add_wave_part(reference, svp_file, env);
            return Ok(());
        }
        if self.singer_name.trim().is_empty() {
            if let Some(name) = reference.database.as_ref().and_then(|d| d.name.as_ref()).filter(|n| !n.trim().is_empty()) {
                self.singer_name = name.clone();
            }
        }
        let group_id = reference.group_id.as_deref().unwrap_or("");
        let main_group = self.svp_track.main_group.as_ref();
        let group = match self.library_groups.get(group_id).filter(|_| !group_id.is_empty()) {
            Some(group) => group,
            None => match main_group {
                Some(main) if group_id.is_empty() || Some(group_id) == main.uuid.as_deref() => main,
                _ => return Ok(()),
            },
        };
        self.add_voice_part(reference, group);
        Ok(())
    }

    fn add_wave_part(&mut self, reference: &SvpRef, svp_file: &Path, env: &dyn ImportEnv) {
        let Some(audio) = reference.audio.as_ref() else {
            return;
        };
        let Some(filename) = audio.filename.as_ref().filter(|f| !f.trim().is_empty()) else {
            return;
        };
        let mut audio_file = Path::new(&filename.replace('\\', "/")).to_path_buf();
        if !audio_file.has_root() {
            let dir = svp_file.parent().map(Path::to_path_buf).unwrap_or_default();
            audio_file = dir.join(audio_file);
        }
        let audio_file = crate::full_path(&audio_file).to_string_lossy().into_owned();
        // An absent or unreadable file still becomes a part, so the track keeps its place and shows as
        // missing; the SVP records the audio length, so the part keeps its length too.
        let start_blick = if reference.blick_absolute_begin > 0 { reference.blick_absolute_begin } else { reference.blick_offset };
        let mut wave = UWavePart {
            position: round_to_int(start_blick as f64 / self.blicks_per_tick).max(0),
            file_duration_ms: audio.duration * 1000.0,
            track_no: self.track_no,
            ..Default::default()
        };
        wave.set_file_path(&audio_file);
        match env.probe_wave(&audio_file) {
            Ok(Some((duration_ms, channels))) => {
                wave.file_duration_ms = duration_ms;
                wave.channels = channels;
            }
            Ok(None) => {}
            Err(e) => {
                log::error!("Failed to load wave part {audio_file}: {e}");
                wave.missing = true;
                if wave.file_duration_ms == 0.0 {
                    wave.file_duration_ms = 10000.0;
                }
            }
        }
        wave.update_duration(&self.project.time_axis);
        self.project.parts.push(UPart::Wave(wave));
        self.has_content = true;
    }

    fn add_voice_part(&mut self, reference: &SvpRef, group: &SvpGroup) {
        let bpt = self.blicks_per_tick;
        let is_sv2 = self.is_sv2;
        let start_blick = reference.blick_offset;
        let part_pos_tick = round_to_int(start_blick as f64 / bpt).max(0);
        let name = group.name.clone().or_else(|| self.svp_track.name.clone()).unwrap_or_else(|| "Part".into());
        let mut part = UVoicePart { name, position: part_pos_tick, track_no: self.track_no, ..Default::default() };

        let mut ai_pitch: Points = Vec::new();
        let mut ai_absolute_pitch: Points = Vec::new();
        let mut ou_effective_pitch: Points = Vec::new();
        let mut manual_note_ranges: Vec<(i32, i32)> = Vec::new();
        let mut group_modes: IndexMap<String, Points> = IndexMap::new();
        let track_modes: IndexMap<String, Points> = IndexMap::new();
        let mut base_modes: IndexMap<String, f64> = IndexMap::new();
        let mut phoneme_queue: std::collections::VecDeque<String> = Default::default();
        let mut max_note_end = 0;
        let pitch_offset = reference.pitch_offset;
        let time_axis = self.project.time_axis.clone();

        for svp_note in group.notes.iter().flatten() {
            if let Some(kind) = svp_note.musical_type.as_deref().filter(|t| !t.is_empty()) {
                if kind != "singing" && kind != "rap" {
                    continue;
                }
            }
            let tick_on = round_to_int(svp_note.onset as f64 / bpt).max(0);
            let tick_off = round_to_int((svp_note.onset + svp_note.duration) as f64 / bpt);
            if tick_off <= tick_on {
                continue;
            }
            max_note_end = max_note_end.max(tick_off);
            let tone = svp_note.pitch + pitch_offset;
            let mut note = self.project.create_note_at(tone, tick_on, tick_off - tick_on);
            note.lyric = svp_note.lyrics.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| "a".into());
            if svp_note.instant_mode == Some(false) {
                manual_note_ranges.push((tick_on, tick_off));
            }
            if note.lyric == "-" {
                note.lyric = "+~".into();
            } else if let Some(rest) = note.lyric.strip_prefix('.') {
                note.lyric = format!("[{rest}]");
            }

            if let Some(phonemes) = svp_note.phonemes.as_ref().filter(|p| !p.trim().is_empty()) {
                phoneme_queue.clear();
                phoneme_queue.extend(phonemes.split('+').map(str::trim).filter(|s| !s.is_empty()).map(String::from));
            } else if note.lyric != "+" && note.lyric != "+~" {
                phoneme_queue.clear();
            }
            if let Some(syllable) = phoneme_queue.pop_front() {
                note.lyric = if note.lyric.starts_with('[') && note.lyric.ends_with(']') {
                    format!("[{syllable}]")
                } else {
                    format!("{} [{syllable}]", note.lyric)
                };
            }

            note.pitch.data.clear();
            note.vibrato.set_length(0.0);
            let attrs = svp_note.attributes.as_ref().or(svp_note.system_attributes.as_ref());
            let voice = reference.voice.as_ref();
            let param = |get: fn(&SvpVoice) -> Option<f64>| attrs.and_then(get).or_else(|| voice.and_then(get));

            let vibrato_depth = param(|v| v.dF0Vbr);
            if let Some(depth) = vibrato_depth.filter(|d| *d > 0.0) {
                note.vibrato.set_depth((depth * 100.0) as f32);
                note.vibrato.set_period((1000.0 / param(|v| v.fF0Vbr).unwrap_or(5.5)) as f32);
                let note_ms = time_axis.tick_pos_to_ms_pos((part_pos_tick + tick_off) as f64)
                    - time_axis.tick_pos_to_ms_pos((part_pos_tick + tick_on) as f64);
                let note_sec = (note_ms / 1000.0).max(0.001);
                let vibrato_start = param(|v| v.tF0VbrStart).unwrap_or(0.25);
                note.vibrato.set_length(((note_sec - vibrato_start) / note_sec * 100.0).clamp(0.0, 100.0) as f32);
            }

            let ms_offset = (param(|v| v.tF0Offset).unwrap_or(0.0) * 1000.0) as f32;
            let ms_left = (param(|v| v.tF0Left).unwrap_or(0.04) * 1000.0) as f32;
            let ms_right = (param(|v| v.tF0Right).unwrap_or(0.04) * 1000.0) as f32;
            let y_left = (param(|v| v.dF0Left).unwrap_or(0.0) * 10.0) as f32;
            let y_right = (param(|v| v.dF0Right).unwrap_or(0.0) * 10.0) as f32;
            note.pitch.add_point(PitchPoint::new(-ms_left + ms_offset, y_left, PitchPointShape::Io));
            note.pitch.add_point(PitchPoint::new(ms_right + ms_offset, y_right, PitchPointShape::Io));

            if is_sv2 {
                let onset_ms = time_axis.tick_pos_to_ms_pos((part_pos_tick + tick_on) as f64);
                let before = time_axis.ms_pos_to_tick_pos(onset_ms - 10.0).max(0) as f64;
                let after = time_axis.ms_pos_to_tick_pos(onset_ms + 40.0) as f64;
                let previous_pitch = ou_effective_pitch.last().map(|p| p.1).unwrap_or(tone as f64);
                ou_effective_pitch.push((before - part_pos_tick as f64, previous_pitch));
                ou_effective_pitch.push((after - part_pos_tick as f64, tone as f64));
                ou_effective_pitch.push((tick_off as f64, tone as f64));
            }

            for (mode, value) in attrs.and_then(|a| a.vocal_mode_params.as_ref()).into_iter().flatten() {
                let static_value = vocal_mode_param(value);
                let points = group_modes.entry(mode.clone()).or_default();
                points.push((tick_on as f64, static_value));
                points.push((tick_off as f64, static_value));
            }
            part.insert_note(note);
        }

        if is_sv2 {
            for control in group.pitch_controls.iter().flatten() {
                ai_absolute_pitch.push((control.pos as f64 / bpt, control.pitch));
            }
        }
        if max_note_end <= 0 {
            max_note_end = self.project.resolution();
        }
        let end_blick = start_blick + (max_note_end as f64 * bpt) as i64;
        part.duration = max_note_end;

        let group_parameters = group.parameters.clone().unwrap_or_default();
        let track_parameters = self.svp_track.parameters.clone().unwrap_or_default();
        let read = |get: fn(&SvpParameters) -> &Option<SvpCurve>, multiplier: f32| CurvePair {
            group: flat_curve(get(&group_parameters).as_ref(), 0, bpt, multiplier, i64::MIN, i64::MAX),
            track: flat_curve(get(&track_parameters).as_ref(), -start_blick, bpt, multiplier, start_blick, end_blick),
        };
        let pitch = read(|p| &p.pitch_delta, 1.0);
        let dynamics = read(|p| &p.loudness, 10.0);
        let tension = read(|p| &p.tension, 100.0);
        let breathiness = read(|p| &p.breathiness, 100.0);
        let gender = read(|p| &p.gender, 100.0);
        let voicing = read(|p| &p.voicing, 100.0);
        let tone_shift = read(|p| &p.tone_shift, 100.0);
        let opening = if is_sv2 { read(|p| &p.mouth_opening, 100.0) } else { CurvePair::default() };

        for (mode, value) in group.vocal_modes.iter().flatten() {
            let points = group_modes.entry(mode.clone()).or_default();
            match value {
                Value::Object(_) => {
                    if let Ok(curve) = serde_json::from_value::<SvpCurve>(value.clone()) {
                        points.extend(flat_curve(Some(&curve), 0, bpt, 1.0, i64::MIN, i64::MAX));
                    }
                }
                Value::Number(n) => {
                    let v = n.as_f64().unwrap_or(0.0);
                    points.push((0.0, v));
                    points.push((part.duration as f64, v));
                }
                _ => {}
            }
        }
        if let Some(curve) = &reference.system_pitch_delta {
            ai_pitch = flat_curve(Some(curve), 0, bpt, 1.0, i64::MIN, i64::MAX);
        }

        let voice = reference.voice.clone().unwrap_or_default();
        let base_tension = voice.tension.or(voice.paramTension).unwrap_or(0.0);
        let base_breathiness = voice.breathiness.or(voice.paramBreathiness).unwrap_or(0.0);
        let base_gender = voice.gender.or(voice.paramGender).unwrap_or(0.0);
        let base_voicing = voice.voicing.or(voice.paramVoicing).unwrap_or(0.0);
        let base_tone_shift = voice.toneShift.or(voice.paramToneShift).unwrap_or(0.0);
        let base_opening = if is_sv2 { voice.mouthOpening.unwrap_or(0.0) } else { 0.0 };
        for (mode, value) in voice.vocal_mode_params.iter().flatten() {
            base_modes.insert(mode.clone(), vocal_mode_param(value));
        }

        let project = &mut *self.project;
        let ai = AiPitch { relative: ai_pitch, absolute: ai_absolute_pitch, effective: ou_effective_pitch, manual_note_ranges };
        finalize_merged_pitch(project, &mut part, abbr::PITD, &pitch, &ai);
        combine_and_finalize(project, &mut part, abbr::DYN, &dynamics, 0.0, 10.0);
        combine_and_finalize(project, &mut part, abbr::TENC, &tension, base_tension, 100.0);
        combine_and_finalize(project, &mut part, abbr::BREC, &breathiness, base_breathiness, 100.0);
        combine_and_finalize(project, &mut part, abbr::GENC, &gender, base_gender, 100.0);
        combine_and_finalize(project, &mut part, abbr::VOIC, &voicing, base_voicing, 100.0);
        combine_and_finalize(project, &mut part, abbr::SHFC, &tone_shift, base_tone_shift, 100.0);
        if is_sv2 {
            combine_and_finalize(project, &mut part, "opec", &opening, base_opening, 100.0);
        }

        let mode_names: IndexSet<String> = group_modes.keys().chain(track_modes.keys()).chain(base_modes.keys()).cloned().collect();
        for mode in mode_names {
            let mode_abbr = mode.to_lowercase();
            if !project.expressions.contains_key(&mode_abbr) {
                project.register_expression(D::curve(&mode, &mode_abbr, -200.0, 200.0, 0.0));
            }
            let points = CurvePair {
                group: group_modes.get(&mode).cloned().unwrap_or_default(),
                track: track_modes.get(&mode).cloned().unwrap_or_default(),
            };
            let base = base_modes.get(&mode).copied().unwrap_or(0.0);
            combine_and_finalize(project, &mut part, &mode_abbr, &points, base, 1.0);
        }

        if !part.notes.is_empty() {
            project.parts.push(UPart::Voice(part));
            self.has_content = true;
            self.has_notes = true;
        }
    }
}

use UExpressionDescriptor as D;

/// Pairs of `[blick, value]` from a flat list, as ticks relative to the part.
fn flat_curve(curve: Option<&SvpCurve>, offset_blicks: i64, blicks_per_tick: f64, multiplier: f32, min_blick: i64, max_blick: i64) -> Points {
    let Some(points) = curve.and_then(|c| c.points.as_ref()).filter(|p| p.len() >= 2) else {
        return Vec::new();
    };
    points
        .as_chunks::<2>()
        .0
        .iter()
        .filter_map(|pair| {
            let blick = pair[0].round_ties_even() as i64;
            if blick < min_blick || blick > max_blick {
                return None;
            }
            Some(((blick + offset_blicks) as f64 / blicks_per_tick, pair[1] * multiplier as f64))
        })
        .collect()
}

fn sorted(points: &Points) -> Points {
    let mut sorted = points.clone();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    sorted
}

fn sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

/// Slope at a point between segments of slopes `a` and `b`, kept monotone like Fritsch-Carlson.
fn limited_slope(a: f64, b: f64) -> f64 {
    let average = (a + b) * 0.5;
    let direction = if a * b > 0.0 { sign(average) } else { 0.0 };
    direction * average.abs().min((3.0 * a.abs()).min(3.0 * b.abs()))
}

/// Monotone cubic Hermite interpolation over sorted points; `cursor` advances across calls with increasing x.
fn get_y(pts: &Points, target_x: f64, cursor: &mut usize) -> f64 {
    let Some(segment) = segment_at(pts, target_x, cursor) else {
        return edge_value(pts, target_x);
    };
    let i = segment;
    let ((x0, y0), (x1, y1)) = (pts[i], pts[i + 1]);
    let dx = x1 - x0;
    if dx <= 0.0 {
        return y1;
    }
    let secant = (y1 - y0) / dx;
    let m0 = if i == 0 {
        secant
    } else {
        let previous = if x0 > pts[i - 1].0 { (y0 - pts[i - 1].1) / (x0 - pts[i - 1].0) } else { 0.0 };
        limited_slope(previous, secant)
    };
    let m1 = if i + 2 >= pts.len() {
        secant
    } else {
        let next = if pts[i + 2].0 > x1 { (pts[i + 2].1 - y1) / (pts[i + 2].0 - x1) } else { 0.0 };
        limited_slope(secant, next)
    };
    let t = (target_x - x0) / dx;
    let (t2, t3) = (t * t, t * t * t);
    (2.0 * t3 - 3.0 * t2 + 1.0) * y0 + (t3 - 2.0 * t2 + t) * dx * m0 + (-2.0 * t3 + 3.0 * t2) * y1 + (t3 - t2) * dx * m1
}

fn get_y_linear(pts: &Points, target_x: f64, cursor: &mut usize) -> f64 {
    let Some(i) = segment_at(pts, target_x, cursor) else {
        return edge_value(pts, target_x);
    };
    let ((x0, y0), (x1, y1)) = (pts[i], pts[i + 1]);
    let dx = x1 - x0;
    if dx <= 0.0 {
        return y1;
    }
    y0 + (target_x - x0) / dx * (y1 - y0)
}

fn edge_value(pts: &Points, target_x: f64) -> f64 {
    match (pts.first(), pts.last()) {
        (Some(first), _) if pts.len() == 1 || target_x <= first.0 => first.1,
        (_, Some(last)) => last.1,
        _ => 0.0,
    }
}

/// The segment index containing `target_x`, or `None` when it lies outside the points.
fn segment_at(pts: &Points, target_x: f64, cursor: &mut usize) -> Option<usize> {
    if pts.len() < 2 || target_x <= pts[0].0 || target_x >= pts[pts.len() - 1].0 {
        return None;
    }
    while *cursor < pts.len() - 2 && pts[*cursor + 1].0 <= target_x {
        *cursor += 1;
    }
    Some(*cursor)
}

fn curve_index(project: &UProject, part: &mut UVoicePart, abbr: &str) -> Option<usize> {
    if let Some(index) = part.curves.iter().position(|c| c.abbr == abbr) {
        return Some(index);
    }
    project.expressions.get(abbr)?;
    part.curves.push(UCurve::new(abbr));
    Some(part.curves.len() - 1)
}

fn curve_range(project: &UProject, abbr: &str) -> (i32, i32) {
    project.expressions.get(abbr).map(|d| (d.min as i32, d.max as i32)).unwrap_or((-1200, 1200))
}

fn append_sample(curve: &mut UCurve, x: i32, y: i32) {
    if curve.xs.last().is_none_or(|&last| x > last) {
        curve.xs.push(x);
        curve.ys.push(y);
    }
}

fn combine_and_finalize(project: &UProject, part: &mut UVoicePart, abbr: &str, points: &CurvePair, base: f64, multiplier: f32) {
    if points.group.is_empty() && points.track.is_empty() && base.abs() < 1e-6 {
        return;
    }
    let Some(index) = curve_index(project, part, abbr) else {
        return;
    };
    let (group, track) = (sorted(&points.group), sorted(&points.track));
    let (min, max) = curve_range(project, abbr);
    let end_tick = project.resolution().max(part.duration);
    let (mut group_cursor, mut track_cursor) = (0, 0);
    for x in (0..=end_tick).step_by(SAMPLE_STEP) {
        let y_group = if group.is_empty() { 0.0 } else { get_y(&group, x as f64, &mut group_cursor) };
        let y_track = if track.is_empty() { 0.0 } else { get_y(&track, x as f64, &mut track_cursor) };
        let value = round_to_int(y_group + y_track + base * multiplier as f64).clamp(min, max);
        append_sample(&mut part.curves[index], x, value);
    }
}

struct AiPitch {
    relative: Points,
    absolute: Points,
    effective: Points,
    manual_note_ranges: Vec<(i32, i32)>,
}

fn finalize_merged_pitch(project: &UProject, part: &mut UVoicePart, abbr: &str, points: &CurvePair, ai: &AiPitch) {
    if points.group.is_empty() && points.track.is_empty() && ai.relative.is_empty() && ai.absolute.is_empty() {
        return;
    }
    let Some(index) = curve_index(project, part, abbr) else {
        return;
    };
    let (group, track) = (sorted(&points.group), sorted(&points.track));
    let (relative, absolute, effective) = (sorted(&ai.relative), sorted(&ai.absolute), sorted(&ai.effective));
    let (min, max) = curve_range(project, abbr);
    let end_tick = project.resolution().max(part.duration);
    let mut cursors = [0usize; 5];
    for x in (0..=end_tick).step_by(SAMPLE_STEP) {
        let xf = x as f64;
        let y_group = if group.is_empty() { 0.0 } else { get_y(&group, xf, &mut cursors[0]) };
        let y_track = if track.is_empty() { 0.0 } else { get_y(&track, xf, &mut cursors[1]) };
        let y_ai = if !absolute.is_empty() {
            let macro_pitch = if effective.is_empty() { 60.0 } else { get_y_linear(&effective, xf, &mut cursors[4]) };
            (get_y(&absolute, xf, &mut cursors[3]) - macro_pitch) * 100.0
        } else if !relative.is_empty() {
            let is_manual = ai.manual_note_ranges.iter().any(|&(start, end)| x >= start && x <= end);
            if is_manual {
                0.0
            } else {
                get_y(&relative, xf, &mut cursors[2])
            }
        } else {
            0.0
        };
        let value = round_to_int(y_group + y_track + y_ai).clamp(min, max);
        append_sample(&mut part.curves[index], x, value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DefaultImportEnv;

    fn load_wave_part(name: &str) -> UWavePart {
        let project = load(&crate::test_file(&format!("Files/Svp/{name}")), false, &DefaultImportEnv).unwrap();
        let waves: Vec<&UWavePart> = project.parts.iter().filter_map(UPart::as_wave).collect();
        assert_eq!(waves.len(), 1);
        waves[0].clone()
    }

    #[test]
    fn audio_track_loads() {
        let part = load_wave_part("instrumental.svp");

        assert!(!part.display_name().contains("[Missing]"));
        assert!(part.file_duration_ms > 0.0);
        assert!(part.duration > 0);
    }

    #[test]
    fn missing_audio_keeps_declared_duration() {
        let part = load_wave_part("missing-audio.svp");

        assert!(part.display_name().contains("[Missing]"));
        assert!((part.file_duration_ms - 50.0).abs() < 1e-3);
        assert!(part.duration > 0);
    }

    #[test]
    fn notes_lyrics_and_curves_are_imported() {
        let json = r#"{
          "version": 153,
          "time": { "meter": [{ "index": 0, "numerator": 3, "denominator": 4 }], "tempo": [{ "position": 0, "bpm": 100.0 }] },
          "library": [],
          "tracks": [{
            "name": "Vocal",
            "mainRef": { "groupID": "main", "blickOffset": 0, "pitchOffset": 2, "database": { "name": "Solaria" }, "isInstrumental": false },
            "mainGroup": {
              "uuid": "main", "name": "Main",
              "notes": [
                { "onset": 0, "duration": 705600000, "lyrics": "la", "phonemes": "", "pitch": 60 },
                { "onset": 705600000, "duration": 705600000, "lyrics": "-", "phonemes": "", "pitch": 62 },
                { "onset": 1411200000, "duration": 705600000, "lyrics": ".k a", "phonemes": "", "pitch": 64 }
              ],
              "parameters": { "loudness": { "mode": "cubic", "points": [0, 1.0, 1411200000, 1.0] } }
            }
          }]
        }"#;
        let path = std::env::temp_dir().join(format!("openutau-formats-{}.svp", std::process::id()));
        std::fs::write(&path, json).unwrap();

        let result = load(&path, false, &DefaultImportEnv);
        std::fs::remove_file(&path).unwrap();
        let project = result.unwrap();

        assert_eq!(project.time_signatures, vec![UTimeSignature::new(0, 3, 4)]);
        assert_eq!(project.tempos, vec![UTempo::new(0, 100.0)]);
        assert_eq!(project.tracks.len(), 2);
        assert_eq!(project.tracks[1].track_name, "Vocal");
        assert_eq!(project.tracks[1].singer_ref.as_ref().unwrap().name(), "Solaria");
        let part = project.parts[0].as_voice().unwrap();
        assert_eq!(part.track_no, 1);
        let notes: Vec<(i32, i32, i32, &str)> = part.notes.iter().map(|n| (n.position, n.duration, n.tone, n.lyric.as_str())).collect();
        assert_eq!(notes, vec![(0, 480, 62, "la"), (480, 480, 64, "+~"), (960, 480, 66, "[k a]")]);
        assert_eq!(part.notes[0].pitch.data, vec![PitchPoint::new(-40.0, 0.0, PitchPointShape::Io), PitchPoint::new(40.0, 0.0, PitchPointShape::Io)]);
        let dynamics = part.curve(abbr::DYN).unwrap();
        assert_eq!(dynamics.xs.len(), 1440 / 5 + 1);
        assert!(dynamics.ys.iter().all(|&y| y == 10));
    }

    #[test]
    fn monotone_interpolation_flattens_at_a_plateau() {
        let points = vec![(0.0, 0.0), (10.0, 10.0), (20.0, 10.0)];
        let mut cursor = 0;

        assert_eq!(get_y(&points, -5.0, &mut cursor), 0.0);
        assert_eq!(get_y(&points, 5.0, &mut cursor), 6.25);
        assert_eq!(get_y(&points, 15.0, &mut cursor), 10.0);
        assert_eq!(get_y(&points, 25.0, &mut cursor), 10.0);
    }
}
