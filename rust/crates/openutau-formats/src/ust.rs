//! `Classic/Ust.cs`: UTAU sequence files.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{anyhow, bail, Context, Result};
use encoding_rs::{Encoding, SHIFT_JIS};
use openutau_core::format::ustx::add_default_expressions;
use openutau_classic::flags::{parse_flags, UstFlag};
use openutau_classic::ini::{read_blocks, IniBlock, IniLine};
use openutau_classic::plugin::PluginUstCodec;
use openutau_classic::text::{decode, encode_with_preamble as encode, encoding_for_name, format_double as format_f64, lines, parse_int, NEW_LINE};
use openutau_core::ustx::{abbr, MissingSinger, NoteId, UExpression, UNote, UPart, UProject, UTempo, UTrack, UVoicePart};

use crate::formats::{detect_project_format, ProjectFormat};
use crate::ust_note::{parse_ust_float, UstNote};

const UST_HEADER_PATTERN: &str = r"\[#\w+\]";
use crate::ImportEnv;

/// State shared by the files of one import. The original keeps it in static fields, so `Tool2`
/// leaked into later imports; here it lives for one `load` call.
#[derive(Default)]
pub struct UstLoadState {
    pub undefined_flags: Vec<String>,
    tool2: String,
}

/// `Ust.Load(string[])`: loads one or more UST files, each becoming a track of a merged project.
pub fn load(files: &[PathBuf], env: &dyn ImportEnv) -> Result<UProject> {
    for file in files {
        if detect_project_format(file)? != ProjectFormat::Ust {
            bail!("Multiple files must be all Ust files");
        }
    }
    let mut state = UstLoadState::default();
    let mut projects = Vec::new();
    for file in files {
        let bytes = std::fs::read(file).with_context(|| format!("Failed to open {}", file.display()))?;
        let encoding = detect_encoding(&bytes)?;
        let text = decode(&bytes, encoding);
        projects.push(load_text(&text, &file.to_string_lossy(), env, &mut state)?);
    }
    let mut projects = projects.into_iter();
    let mut project = projects.next().ok_or_else(|| anyhow!("No files to load"))?;
    project.name = "Merged Project".into();
    for mut other in projects {
        let mut track = other.tracks.swap_remove(0);
        let mut part = other.parts.swap_remove(0);
        track.track_no = project.tracks.len();
        part.set_track_no(track.track_no);
        project.tracks.push(track);
        project.parts.push(part);
    }
    crate::after_load(&mut project);
    crate::validate(&mut project);
    if !state.undefined_flags.is_empty() {
        let mut distinct = Vec::new();
        for flag in state.undefined_flags {
            if !distinct.contains(&flag) {
                distinct.push(flag);
            }
        }
        env.report_undefined_flags(&distinct);
    }
    Ok(project)
}

/// `Ust.DetectEncoding`: a `Charset=` line in the first ten lines, otherwise Shift-JIS.
pub fn detect_encoding(bytes: &[u8]) -> Result<&'static Encoding> {
    let text = decode(bytes, SHIFT_JIS);
    for line in lines(&text).into_iter().take(10) {
        if let Some(name) = line.trim().strip_prefix("Charset=") {
            return encoding_for_name(name).ok_or_else(|| anyhow!("Unknown encoding {name}"));
        }
    }
    Ok(SHIFT_JIS)
}

/// `Ust.Load(StreamReader, string)`: one file, before `AfterLoad`.
pub fn load_text(text: &str, file: &str, env: &dyn ImportEnv, state: &mut UstLoadState) -> Result<UProject> {
    let mut project = UProject { file_path: file.to_string(), saved: false, ..UProject::default() };
    add_default_expressions(&mut project);
    project.tracks.clear();
    let track = UTrack::new_for(&project.tracks);
    project.tracks.push(track);
    let name = Path::new(file).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut part = UVoicePart { track_no: 0, position: 0, name, ..Default::default() };

    let blocks = read_blocks(text, file, UST_HEADER_PATTERN, true)?;
    parse_part(&mut project, &mut part, &blocks, env, state)?;
    part.duration = part.notes.last().map(|n| n.end()).unwrap_or(project.resolution());
    project.parts.push(UPart::Voice(part));
    Ok(project)
}

fn parse_part(project: &mut UProject, part: &mut UVoicePart, blocks: &[IniBlock], env: &dyn ImportEnv, state: &mut UstLoadState) -> Result<()> {
    let mut last_note_pos = 0;
    let mut last_note_end = 0;
    if let Some(settings) = blocks.iter().find(|b| b.header == "[#SETTING]") {
        parse_setting(project, &settings.lines, env, state)?;
    }
    // Some USTs carry Tempo=500000 or no tempo; the first note tempo then replaces it.
    let mut should_fix_tempo = project.tempos[0].bpm <= 0.0 || project.tempos[0].bpm > 1000.0;
    for block in blocks {
        let header = block.header.as_str();
        match header {
            "[#VERSION]" | "[#SETTING]" | "[#TRACKEND]" => continue,
            _ => {}
        }
        let index_text = header.chars().skip(2).take(header.chars().count().saturating_sub(3)).collect::<String>();
        if parse_int(&index_text).is_none() {
            bail!("Unexpected header\n{header}");
        }
        let mut note = project.create_note();
        let note_tempo = parse_note(project, &mut note, last_note_pos, last_note_end, &block.lines, state)
            .with_context(|| format!("Failed to parse block\n{header}"))?;
        last_note_pos = note.position;
        last_note_end = note.end();
        let position = note.position;
        if note.lyric.to_lowercase() != "r" {
            part.insert_note(note);
        }
        if let Some(tempo) = note_tempo {
            if should_fix_tempo {
                project.tempos[0].bpm = tempo as f64;
                should_fix_tempo = false;
            } else {
                project.tempos.push(UTempo::new(position, tempo as f64));
            }
        }
    }
    snap_pitch_points(part);
    Ok(())
}

fn snap_pitch_points(part: &mut UVoicePart) {
    let mut last_end: Option<i32> = None;
    for note in &mut part.notes {
        if last_end.is_none_or(|end| note.position > end) {
            note.pitch.snap_first = false;
        }
        last_end = Some(note.end());
    }
}

fn parse_setting(project: &mut UProject, lines: &[IniLine], env: &dyn ImportEnv, state: &mut UstLoadState) -> Result<()> {
    for ini_line in lines {
        let Some((param, value)) = ini_line.line.split_once('=') else {
            bail!("Line does not match format <param>=<value>.\n{ini_line}");
        };
        match param.trim() {
            "Tempo" => {
                if let Some(tempo) = parse_ust_float(value) {
                    project.tempos[0].bpm = tempo as f64;
                }
            }
            "ProjectName" => project.name = value.trim().to_string(),
            "VoiceDir" => {
                let singer_path = value.trim();
                let singer = env.find_singer(singer_path).unwrap_or_else(|| {
                    let stripped = singer_path.replace("%DATA%", "").replace("%VOICE%", "");
                    // UST paths are Windows paths, so both separators end a directory name on every platform.
                    let file_name = stripped.rsplit(['/', '\\']).next().unwrap_or("");
                    MissingSinger::create(file_name)
                });
                project.tracks[0].set_singer(Some(singer));
            }
            "Tool2" => state.tool2 = value.trim().to_string(),
            "Flags" => {
                for flag in parse_flags(value.trim()) {
                    let descriptor = project.expressions.values().find(|e| e.flag() == flag.key).cloned();
                    match descriptor {
                        None => state.undefined_flags.push(flag.key),
                        Some(mut descriptor) => {
                            descriptor.set_custom_default_value(flag.value as f32);
                            project.tracks[0].track_expressions.push(descriptor);
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

fn parse_note(
    project: &UProject,
    note: &mut UNote,
    last_note_pos: i32,
    last_note_end: i32,
    lines: &[IniLine],
    state: &mut UstLoadState,
) -> Result<Option<f32>> {
    let mut ust_note = UstNote {
        lyric: note.lyric.clone(),
        position: note.position,
        duration: note.duration,
        note_num: note.tone,
        pitch: Some(note.pitch.clone()),
        ..Default::default()
    };
    let note_tempo = ust_note.parse(last_note_pos, last_note_end, lines)?;
    note.lyric = match ust_note.lyric.strip_prefix('!') {
        Some(rest) => format!("[{rest}]"),
        None => ust_note.lyric.clone(),
    };
    note.position = ust_note.position;
    note.duration = ust_note.duration;
    note.tone = ust_note.note_num;
    if let Some(velocity) = ust_note.velocity {
        set_expression(project, note, abbr::VEL, velocity as f32);
    }
    if let Some(intensity) = ust_note.intensity {
        set_expression(project, note, abbr::VOL, intensity as f32);
    }
    if let Some(modulation) = ust_note.modulation {
        set_expression(project, note, abbr::MOD, modulation as f32);
    }
    if let Some(flags) = &ust_note.flags {
        set_flags(project, note, flags, state);
    }
    if let Some(pitch) = ust_note.pitch {
        note.pitch = pitch;
    }
    if let Some(vibrato) = ust_note.vibrato {
        note.vibrato = vibrato;
    }
    Ok(note_tempo)
}

fn set_flags(project: &UProject, note: &mut UNote, flags: &str, state: &mut UstLoadState) {
    for UstFlag { key, value } in parse_flags(flags) {
        if key == "t" {
            let tool2 = state.tool2.as_str();
            let tunes_in_cents = ["resampler", "doppeltler", "f2resamp", "moresampler"].iter().any(|p| tool2.starts_with(p));
            // fresamp11-14, model4, TIPS, tn_fnds and bkh01 read the t flag in tens of cents.
            note.tuning = if tunes_in_cents { value } else { value * 10 };
            return;
        }
        let found = project.expressions.values().find(|e| e.flag() == key).map(|e| e.abbr.clone());
        match found {
            None => state.undefined_flags.push(key),
            Some(abbr) => set_expression(project, note, &abbr, value as f32),
        }
    }
}

/// `UNote.SetExpression` for a note without phonemes yet: only index 0 is set.
fn set_expression(project: &UProject, note: &mut UNote, abbr: &str, value: f32) {
    let track = &project.tracks[0];
    let Some(descriptor) = track.try_get_exp_descriptor(&project.expressions, abbr) else {
        return;
    };
    if descriptor.custom_default_value() == value {
        return;
    }
    note.phoneme_expressions.retain(|e| e.abbr != abbr);
    note.phoneme_expressions.push(UExpression::new(descriptor, Some(0), value));
}

/// `Ust.SavePart`. `cache_dir` is `PathManager.CachePath`.
pub fn save_part(project: &UProject, part: &UVoicePart, file_path: &Path, cache_dir: &str) -> Result<()> {
    let track = &project.tracks[part.track_no];
    let ust_notes = notes_to_ust_notes(project, track, part);
    let mut out = String::new();
    write_header(project, part, &mut out, cache_dir);
    for (i, ust_note) in ust_notes.iter().enumerate() {
        push_line(&mut out, &format!("[#{i:04}]"));
        ust_note.write(&mut out, false);
    }
    push_line(&mut out, "[#TRACKEND]");
    std::fs::write(file_path, encode(&out, SHIFT_JIS)).with_context(|| format!("Failed to write {}", file_path.display()))
}

/// The "export UST" menu commands: one file per voice part, named by `PathManager.GetPartSavePath`.
/// Returns the written paths.
pub fn export_parts(project: &UProject, export_path: &Path, cache_dir: &str) -> Result<Vec<PathBuf>> {
    let mut written = Vec::new();
    for (i, part) in project.parts.iter().enumerate() {
        let UPart::Voice(voice) = part else {
            continue;
        };
        let save_path = part_save_path(project, export_path, &voice.name, i)?;
        save_part(project, voice, &save_path, cache_dir)?;
        written.push(save_path);
    }
    Ok(written)
}

/// `PathManager.GetPartSavePath`: creates the directory and returns `<dir>/<file>_<part>.ust`.
pub fn part_save_path(project: &UProject, export_path: &Path, part_name: &str, part_no: usize) -> Result<PathBuf> {
    let dir = export_path.parent().map(Path::to_path_buf).unwrap_or_default();
    std::fs::create_dir_all(&dir).with_context(|| format!("Failed to create {}", dir.display()))?;
    let file_name = export_path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let mut name = sanitize_file_name(part_name);
    let same_name_count = project.parts.iter().filter_map(UPart::as_voice).filter(|p| p.name == part_name).count();
    if same_name_count > 1 {
        name.push_str(&format!("_{part_no:02}"));
    }
    Ok(dir.join(format!("{file_name}_{name}.ust")))
}

/// The `invalid` regex of `PathManager`: `[\x00-\x1f<>:"/\\|?*]|^(CON|PRN|AUX|NUL|COM[0-9]|LPT[0-9]|CLOCK\$)(\.|$)|[\.]$`,
/// case-insensitive, each match replaced by `_`.
fn sanitize_file_name(name: &str) -> String {
    let upper = name.to_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL", "CLOCK$"]
        .iter()
        .map(|s| s.to_string())
        .chain(["COM", "LPT"].iter().flat_map(|p| (0..10).map(move |d| format!("{p}{d}"))))
        .find(|r| upper.starts_with(r.as_str()) && matches!(upper[r.len()..].chars().next(), None | Some('.')));
    let mut out = String::new();
    let mut rest = name;
    if let Some(reserved) = reserved {
        out.push('_');
        let consumed = reserved.len() + usize::from(name.len() > reserved.len());
        rest = &name[consumed..];
    }
    let chars: Vec<char> = rest.chars().collect();
    for (i, c) in chars.iter().enumerate() {
        let is_last_dot = i + 1 == chars.len() && *c == '.';
        if (*c as u32) < 0x20 || "<>:\"/\\|?*".contains(*c) || is_last_dot {
            out.push('_');
        } else {
            out.push(*c);
        }
    }
    out
}

fn notes_to_ust_notes(project: &UProject, track: &UTrack, part: &UVoicePart) -> Vec<UstNote> {
    let mut ust_notes = Vec::new();
    let mut position = 0;
    for (index, note) in part.notes.iter().enumerate() {
        if note.position < position {
            continue;
        }
        if note.position > position {
            ust_notes.push(UstNote::rest(position, note.position - position));
        }
        ust_notes.push(UstNote::from_note(track, part, note, Some(index)));
        position = note.end();
    }

    let mut tempo_index = 1;
    let mut i = 0;
    while i < ust_notes.len() && tempo_index < project.tempos.len() {
        let pos = ust_notes[i].position + part.position;
        let end = ust_notes[i].position + ust_notes[i].duration + part.position;
        let tempo = project.tempos[tempo_index];
        if pos <= tempo.position && tempo.position < end {
            if pos == tempo.position || ust_notes[i].lyric.to_lowercase() != "r" {
                // A sung note is not split even when the tempo changes in its middle.
                ust_notes[i].tempo = Some(tempo.bpm);
            } else {
                ust_notes[i].duration = tempo.position - pos;
                let mut inserted = ust_notes[i].clone();
                inserted.position = tempo.position - part.position;
                inserted.duration = end - tempo.position;
                inserted.tempo = Some(tempo.bpm);
                ust_notes.insert(i + 1, inserted);
            }
            tempo_index += 1;
        }
        i += 1;
    }
    ust_notes
}

fn push_line(out: &mut String, line: &str) {
    out.push_str(line);
    out.push_str(NEW_LINE);
}

fn write_header(project: &UProject, part: &UVoicePart, out: &mut String, cache_dir: &str) {
    push_line(out, "[#SETTING]");
    push_line(out, &format!("Tempo={}", format_f64(project.time_axis.get_bpm_at_tick(part.position))));
    push_line(out, "Tracks=1");
    if project.saved {
        push_line(out, &format!("Project={}", project.file_path.replace(".ustx", ".ust")));
    }
    if let Some(singer) = &project.tracks[part.track_no].singer_ref {
        push_line(out, &format!("VoiceDir={}", singer.location()));
    }
    push_line(out, &format!("CacheDir={cache_dir}"));
    push_line(out, "Mode2=True");
}

fn spacer(position: i32, duration: i32) -> UNote {
    UNote { position, duration, lyric: "R".into(), tone: 60, ..Default::default() }
}

/// `Ust.WritePlugin`: writes notes `first..=last` of the part for a UTAU plugin and returns the
/// sequence of notes written, including rest spacers, for `parse_plugin`.
pub fn write_plugin(
    project: &UProject,
    part: &UVoicePart,
    first: usize,
    last: usize,
    file_path: &Path,
    encoding: &'static Encoding,
    cache_dir: &str,
) -> Result<Vec<UNote>> {
    let first_note = &part.notes[first];
    let last_note = &part.notes[last];
    // The original sizes the spacers from the new note (position 0) instead of the neighbour,
    // so the PREV spacer spans from 0 and the NEXT spacer length is negative.
    let prev: Option<(UNote, Option<usize>)> = match first.checked_sub(1) {
        None => (first_note.position > 0).then(|| (spacer(0, first_note.position), None)),
        Some(p) if first_note.position > part.notes[p].end() => Some((spacer(0, first_note.position), None)),
        Some(p) => Some((part.notes[p].clone(), Some(p))),
    };
    let next: Option<(UNote, Option<usize>)> = match part.notes.get(last + 1) {
        Some(n) if n.position > last_note.end() => Some((spacer(0, -last_note.end()), None)),
        Some(n) => Some((n.clone(), Some(last + 1))),
        None => None,
    };

    let track = &project.tracks[part.track_no];
    let mut out = String::new();
    write_header(project, part, &mut out, cache_dir);
    let mut position = 0;
    if let Some((note, index)) = &prev {
        push_line(&mut out, "[#PREV]");
        UstNote::from_note(track, part, note, *index).write(&mut out, false);
        position = note.end();
    }
    let mut sequence = Vec::new();
    for index in first..=last {
        let note = &part.notes[index];
        if note.position < position {
            continue;
        }
        if note.position > position {
            push_line(&mut out, &format!("[#{:04}]", sequence.len()));
            let rest = spacer(position, note.position - position);
            UstNote::from_note(track, part, &rest, None).write(&mut out, false);
            sequence.push(rest);
        }
        push_line(&mut out, &format!("[#{:04}]", sequence.len()));
        UstNote::from_note(track, part, note, Some(index)).write(&mut out, true);
        position = note.end();
        sequence.push(note.clone());
    }
    if let Some((note, index)) = &next {
        push_line(&mut out, "[#NEXT]");
        UstNote::from_note(track, part, note, *index).write(&mut out, false);
    }
    std::fs::write(file_path, encode(&out, encoding)).with_context(|| format!("Failed to write {}", file_path.display()))?;
    Ok(sequence)
}

/// `Ust.ParsePlugin`: reads the plugin's output and returns the ids of part notes to remove and
/// the notes to add.
pub fn parse_plugin(
    project: &UProject,
    part: &UVoicePart,
    first_position: i32,
    mut sequence: Vec<UNote>,
    diff_file: &Path,
    encoding: &'static Encoding,
) -> Result<(Vec<NoteId>, Vec<UNote>)> {
    let bytes = std::fs::read(diff_file).with_context(|| format!("Failed to open {}", diff_file.display()))?;
    let text = decode(&bytes, encoding);
    let blocks = read_blocks(&text, &diff_file.to_string_lossy(), UST_HEADER_PATTERN, true)?;
    let mut state = UstLoadState::default();
    let mut to_remove: Vec<NoteId> = Vec::new();
    let mut added_ids: Vec<NoteId> = Vec::new();
    let mut index = 0;
    for block in &blocks {
        match block.header.as_str() {
            "[#VERSION]" | "[#SETTING]" | "[#TRACKEND]" | "[#PREV]" | "[#NEXT]" => {}
            "[#INSERT]" => {
                if index <= sequence.len() {
                    let mut note = project.create_note();
                    parse_note(project, &mut note, 0, 0, &block.lines, &mut state)?;
                    added_ids.push(note.id);
                    sequence.insert(index, note);
                    index += 1;
                }
            }
            "[#DELETE]" => {
                if index < sequence.len() {
                    to_remove.push(sequence.remove(index).id);
                }
            }
            _ => {
                if index < sequence.len() {
                    to_remove.push(sequence[index].id);
                    let mut note = sequence[index].duplicate();
                    parse_note(project, &mut note, 0, 0, &block.lines, &mut state)?;
                    added_ids.push(note.id);
                    sequence[index] = note;
                    index += 1;
                }
            }
        }
    }
    let mut position = first_position;
    for note in &mut sequence {
        note.position = position;
        position += note.duration;
    }
    let rests: HashSet<i32> = part.notes.iter().filter(|n| n.lyric.to_lowercase() == "r").map(|n| n.position).collect();
    let to_add = sequence
        .into_iter()
        .filter(|n| added_ids.contains(&n.id))
        .filter(|n| n.duration > 0)
        .filter(|n| n.lyric.to_lowercase() != "r" || rests.contains(&n.position))
        .collect();
    to_remove.retain(|id| part.note_index(*id).is_some());
    Ok((to_remove, to_add))
}

/// The UST side of `openutau_classic::plugin::PluginRunner`. `cache_dir` is `PathManager.CachePath`,
/// written as the `CacheDir` setting.
pub struct UstPluginCodec {
    pub cache_dir: String,
}

fn plugin_encoding(name: &str) -> Result<&'static Encoding> {
    encoding_for_name(name).ok_or_else(|| anyhow!("Unknown encoding {name}"))
}

fn index_of(part: &UVoicePart, id: NoteId) -> Result<usize> {
    part.note_index(id).ok_or_else(|| anyhow!("Note {id} is not in part {}", part.name))
}

impl PluginUstCodec for UstPluginCodec {
    type Sequence = Vec<UNote>;

    fn write_plugin(&self, project: &UProject, part: &UVoicePart, first: NoteId, last: NoteId, file: &Path, encoding: &str) -> Result<Vec<UNote>> {
        write_plugin(project, part, index_of(part, first)?, index_of(part, last)?, file, plugin_encoding(encoding)?, &self.cache_dir)
    }

    fn parse_plugin(
        &self,
        project: &UProject,
        part: &UVoicePart,
        first: NoteId,
        _last: NoteId,
        sequence: Vec<UNote>,
        file: &Path,
        encoding: &str,
    ) -> Result<(Vec<UNote>, Vec<UNote>)> {
        let first_position = part.notes[index_of(part, first)?].position;
        let (remove_ids, to_add) = parse_plugin(project, part, first_position, sequence, file, plugin_encoding(encoding)?)?;
        let to_remove = remove_ids.into_iter().filter_map(|id| part.note_index(id)).map(|i| part.notes[i].clone()).collect();
        Ok((to_remove, to_add))
    }
}

/// `Ust.WriteForSetParam`: one note per oto, for the setParam editor. `saved_project_file` is
/// the project's path when it is saved.
pub fn write_for_set_param(saved_project_file: Option<&str>, file_path: &Path, oto_files_and_aliases: &[(String, String)], cache_dir: &str) -> Result<()> {
    let mut out = String::new();
    push_line(&mut out, "[#SETTING]");
    push_line(&mut out, "Tempo=120");
    push_line(&mut out, "Tracks=1");
    if let Some(project_file) = saved_project_file {
        push_line(&mut out, &format!("Project={}", project_file.replace(".ustx", ".ust")));
    }
    let voice_dir = oto_files_and_aliases
        .first()
        .and_then(|(file, _)| Path::new(file).parent())
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    push_line(&mut out, &format!("VoiceDir={voice_dir}"));
    push_line(&mut out, &format!("CacheDir={cache_dir}"));
    push_line(&mut out, "Mode2=True");
    for (i, (_, alias)) in oto_files_and_aliases.iter().enumerate() {
        push_line(&mut out, &format!("[#{i:04}]"));
        push_line(&mut out, "Length=480");
        push_line(&mut out, &format!("Lyric={alias}"));
        push_line(&mut out, "NoteNum=60");
    }
    std::fs::write(file_path, encode(&out, SHIFT_JIS)).with_context(|| format!("Failed to write {}", file_path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::DefaultImportEnv;
    use openutau_core::ustx::{PitchPoint, PitchPointShape, UPitch};

    fn load_str(text: &str) -> UProject {
        let mut state = UstLoadState::default();
        let mut project = load_text(text, "test.ust", &DefaultImportEnv, &mut state).unwrap();
        crate::after_load(&mut project);
        crate::validate(&mut project);
        project
    }

    fn point(x: f32, y: f32) -> PitchPoint {
        PitchPoint::new(x, y, PitchPointShape::Io)
    }

    #[test]
    fn equal_signs_in_lyrics_are_kept() {
        let ust = "\n[#SETTING]\nTempo=128.00\nTool1=\n[#0000]\nLength=15\nLyric=A==B[C=D],EFG\nNoteNum=60\nPreUtterance=\nVBR=80,200,20,20,20,0,-50,0\nPBW=292,183\nPBS=-222;-19\nPBY=-20.7,\n";

        let project = load_str(ust);

        assert_eq!(project.parts.len(), 1);
        let part = project.parts[0].as_voice().unwrap();
        assert_eq!(part.notes.len(), 1);
        let note = &part.notes[0];
        assert_eq!(note.lyric, "A==B[C=D],EFG");
        assert_eq!(note.tone, 60);
        assert_eq!(note.pitch, UPitch { data: vec![point(-222.0, -19.0), point(70.0, -20.7), point(253.0, 0.0)], snap_first: false });
        let v = note.vibrato;
        assert_eq!(
            (v.length(), v.period(), v.depth(), v.fade_in(), v.fade_out(), v.shift(), v.drift(), v.vol_link()),
            (80.0, 200.0, 20.0, 20.0, 20.0, 0.0, -50.0, 0.0)
        );
    }

    #[test]
    fn dummy_ust_reads_settings_and_skips_rests() {
        let bytes = std::fs::read(crate::test_file("Usts/_dummy.ust")).unwrap();
        let text = decode(&bytes, detect_encoding(&bytes).unwrap());
        let mut state = UstLoadState::default();

        let project = load_text(&text, "_dummy.ust", &DefaultImportEnv, &mut state).unwrap();

        assert_eq!(project.name, "Main");
        assert_eq!(project.tempos[0].bpm, 84.0);
        assert_eq!(project.parts[0].as_voice().unwrap().notes.len(), 0);
        assert_eq!(project.parts[0].as_voice().unwrap().duration, 480);
        assert_eq!(state.undefined_flags, vec!["Y".to_string(), "F".to_string()]);
        let track = &project.tracks[0];
        assert_eq!(track.track_expressions.len(), 1);
        assert_eq!(track.track_expressions[0].abbr, abbr::LPF);
        let voice_dir = text.lines().find_map(|l| l.strip_prefix("VoiceDir=%VOICE%")).unwrap();
        assert_eq!(track.singer_ref.as_ref().unwrap().name(), voice_dir);
        assert!(!track.singer_ref.as_ref().unwrap().found());
    }

    #[test]
    fn note_tempo_fixes_an_invalid_project_tempo() {
        let ust = "[#SETTING]\nTempo=500000\n[#0000]\nLength=480\nLyric=a\nNoteNum=60\nTempo=150\n[#0001]\nLength=480\nLyric=i\nNoteNum=62\nTempo=90\n";

        let project = load_str(ust);

        assert_eq!(project.tempos, vec![UTempo::new(0, 150.0), UTempo::new(480, 90.0)]);
    }

    #[test]
    fn flags_become_expressions_and_tuning() {
        let ust = "[#SETTING]\nTool2=resampler.exe\n[#0000]\nLength=480\nLyric=a\nNoteNum=60\nVelocity=150\nFlags=g-20t5B10\n";

        let project = load_str(ust);

        let note = &project.parts[0].as_voice().unwrap().notes[0];
        assert_eq!(note.tuning, 5);
        let values: Vec<(&str, f32)> = note.phoneme_expressions.iter().map(|e| (e.abbr.as_str(), e.value)).collect();
        assert_eq!(values, vec![(abbr::VEL, 150.0), (abbr::GEN, -20.0)]);
    }

    #[test]
    fn ust_2_notes_are_placed_by_delta() {
        let ust = "[#SETTING]\n[#0000]\nLength=480\nLyric=a\nNoteNum=60\n[#0001]\nDelta=960\nDuration=240\nLength=480\nLyric=i\nNoteNum=60\n";

        let project = load_str(ust);

        let notes = &project.parts[0].as_voice().unwrap().notes;
        assert_eq!((notes[1].position, notes[1].duration), (960, 240));
    }

    #[test]
    fn saved_part_loads_back_with_rests_and_tempos() {
        let mut project = load_str(
            "[#SETTING]\nTempo=120\n[#0000]\nLength=480\nLyric=a\nNoteNum=60\n[#0001]\nLength=480\nLyric=R\nNoteNum=60\nTempo=100\n[#0002]\nLength=240\nLyric=ka\nNoteNum=64\nPBS=-30;5\nPBW=60\nPBY=0\nPBM=s\n",
        );
        project.saved = false;
        let path = std::env::temp_dir().join(format!("openutau-formats-{}.ust", std::process::id()));

        save_part(&project, project.parts[0].as_voice().unwrap(), &path, "cache").unwrap();
        let bytes = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let text = decode(&bytes, SHIFT_JIS);
        let reloaded = load_str(&text);

        let notes = &reloaded.parts[0].as_voice().unwrap().notes;
        assert_eq!(notes.len(), 2);
        assert_eq!((notes[1].position, notes[1].duration, notes[1].tone), (960, 240, 64));
        assert_eq!(notes[1].pitch.data, vec![PitchPoint::new(-30.0, 5.0, PitchPointShape::L), point(30.0, 0.0)]);
        assert_eq!(reloaded.tempos, vec![UTempo::new(0, 120.0), UTempo::new(480, 100.0)]);
        assert!(text.contains(&format!("[#0001]{NEW_LINE}Length=480{NEW_LINE}Lyric=R{NEW_LINE}")));
    }

    #[test]
    fn plugin_output_replaces_inserts_and_deletes_notes() {
        let project = UProject::default();
        let mut part = UVoicePart::default();
        let make = |lyric: &str, duration: i32, pitch: Vec<PitchPoint>| UNote {
            lyric: lyric.into(),
            duration,
            pitch: UPitch { data: pitch, snap_first: true },
            ..Default::default()
        };
        let before = make("a", 100, vec![]);
        let first = make("ka", 200, vec![point(-50.0, 0.0), point(0.0, 10.0), point(93.75, -12.2), point(194.7, 0.0)]);
        let second = make("r", 300, vec![]);
        let third = make("ta", 400, vec![point(-100.0, 0.0), point(130.0, 0.0)]);
        let last = make("na", 500, vec![]);
        let after = make("ha", 600, vec![]);
        let sequence = vec![first.clone(), second.clone(), third.clone(), last.clone()];
        for note in [before, first, second, third, last, after] {
            part.insert_note(note);
        }
        let diff = "[#0000]\nLength=480\nLyric=A\nPBY=10,-10,0\n[#0001]\nLength=480\nLyric=R\n[#0002]\nLyric=zo\nPBS=-50\nPBW=100\nPBY=0\n[#0003]\nLength=\n[#INSERT]\nLength=240\nLyric=me\n";
        let path = std::env::temp_dir().join(format!("openutau-formats-plugin-{}.ust", std::process::id()));
        std::fs::write(&path, encode(diff, SHIFT_JIS)).unwrap();

        let result = parse_plugin(&project, &part, 0, sequence, &path, SHIFT_JIS);
        std::fs::remove_file(&path).unwrap();
        let (to_remove, to_add) = result.unwrap();

        assert_eq!(to_remove.len(), 4);
        assert_eq!(to_add.len(), 3);
        assert_eq!((to_add[0].duration, to_add[0].lyric.as_str()), (480, "A"));
        assert_eq!(
            to_add[0].pitch,
            UPitch { data: vec![point(-50.0, 0.0), point(0.0, 10.0), point(93.75, -10.0), point(194.7, 0.0)], snap_first: true }
        );
        assert_eq!((to_add[1].duration, to_add[1].lyric.as_str()), (400, "zo"));
        assert_eq!(to_add[1].pitch, UPitch { data: vec![point(-50.0, 0.0), point(50.0, 0.0)], snap_first: true });
        assert_eq!((to_add[2].duration, to_add[2].lyric.as_str()), (240, "me"));
    }

    /// `PluginRunnerTest.BasicUProject`: notes a, ka, r, ta, na, ha with expressions on the phoneme of r.
    /// Returns the ids of ka and na, the first and last notes given to the plugin.
    fn plugin_test_project() -> (UProject, UVoicePart, NoteId, NoteId) {
        let mut project = UProject::default();
        add_default_expressions(&mut project);
        let expressions = project.expressions.clone();
        project.tracks[0].rebuild_exp_table(&expressions);
        let mut part = UVoicePart::default();
        let mut ids = Vec::new();
        for (lyric, position, duration) in [("a", 0, 10), ("ka", 10, 20), ("r", 30, 30), ("ta", 60, 40), ("na", 100, 50), ("ha", 150, 60)] {
            let note = UNote { lyric: lyric.into(), position, duration, ..Default::default() };
            ids.push(note.id);
            part.insert_note(note);
        }
        let mut phoneme = openutau_core::ustx::UPhoneme::default();
        phoneme.parent = Some(2);
        let table = &project.tracks[0].exp_table;
        for (abbr, value) in [(abbr::GEN, 30.0), (abbr::VEL, 40.0), (abbr::VOL, 50.0), (abbr::MOD, 60.0)] {
            phoneme.set_expression(table, &mut part.notes[2], abbr, Some(value));
        }
        part.phonemes.push(phoneme);
        (project, part, ids[1], ids[4])
    }

    struct StubPlugin<F: Fn(&str) -> Option<String>>(F);

    impl<F: Fn(&str) -> Option<String>> openutau_classic::plugin::PluginRun for StubPlugin<F> {
        fn encoding(&self) -> &str {
            "shift_jis"
        }

        fn run(&self, temp_file: &Path) -> Result<()> {
            let text = decode(&std::fs::read(temp_file)?, SHIFT_JIS);
            if let Some(response) = (self.0)(&text) {
                std::fs::write(temp_file, encode(&response, SHIFT_JIS))?;
            }
            Ok(())
        }
    }

    fn run_plugin(response: impl Fn(&str) -> Option<String>) -> Result<Option<(Vec<UNote>, Vec<UNote>)>> {
        use openutau_classic::plugin::{PluginErrorEvent, PluginRunner, ReplaceNoteEvent};
        use std::cell::RefCell;

        let (project, part, first, last) = plugin_test_project();
        let cache = std::env::temp_dir().join(format!("openutau-formats-runner-{}-{}", std::process::id(), first));
        std::fs::create_dir_all(&cache).unwrap();
        let replaced = RefCell::new(None);
        let error = RefCell::new(None);
        PluginRunner::new(
            &cache,
            UstPluginCodec { cache_dir: "cache".into() },
            |e: ReplaceNoteEvent| *replaced.borrow_mut() = Some((e.to_remove, e.to_add)),
            |e: PluginErrorEvent| *error.borrow_mut() = Some(e.error),
        )
        .execute(&project, &part, Some(first), Some(last), &StubPlugin(response));
        std::fs::remove_dir_all(&cache).unwrap();
        match error.into_inner() {
            Some(e) => Err(e),
            None => Ok(replaced.into_inner()),
        }
    }

    fn lines_of(text: &str) -> String {
        text.lines().map(|l| format!("{l}{NEW_LINE}")).collect()
    }

    fn expression_value(note: &UNote, abbr: &str) -> Option<f32> {
        note.phoneme_expressions.iter().find(|e| e.abbr == abbr).map(|e| e.value)
    }

    /// The C# test leaves `Prev` unset, so it expects a rest spacer as `[#PREV]`; here the note
    /// before `first` is found by index and written instead.
    #[test]
    fn plugin_runner_writes_ust_and_ignores_unchanged_output() {
        let expected = lines_of(
            "[#SETTING]\nTempo=120\nTracks=1\nCacheDir=cache\nMode2=True\n\
             [#PREV]\nLength=10\nLyric=a\nNoteNum=0\nPreUtterance=\n\
             [#0000]\nLength=20\nLyric=ka\nNoteNum=0\nPreUtterance=\n\
             [#0001]\nLength=30\nLyric=r\nNoteNum=0\nPreUtterance=\nVelocity=40\nIntensity=50\nModulation=60\nFlags=g30B0H0P86\n\
             [#0002]\nLength=40\nLyric=ta\nNoteNum=0\nPreUtterance=\n\
             [#0003]\nLength=50\nLyric=na\nNoteNum=0\nPreUtterance=\n\
             [#NEXT]\nLength=60\nLyric=ha\nNoteNum=0\nPreUtterance=\n",
        );
        let written = std::cell::RefCell::new(String::new());

        let result = run_plugin(|text| {
            *written.borrow_mut() = text.to_string();
            None
        });

        assert!(result.unwrap().is_none());
        assert_eq!(written.into_inner(), expected);
    }

    #[test]
    fn plugin_runner_applies_changed_lengths_lyrics_deletes_and_inserts() {
        let response = lines_of("[#0000]\nLength=480\nLyric=A\n[#0001]\nLength=480\nLyric=R\n[#0002]\nLyric=zo\n[#0003]\nLength=\n[#INSERT]\nLength=240\nLyric=me\n");

        let (to_remove, to_add) = run_plugin(|_| Some(response.clone())).unwrap().unwrap();

        assert_eq!(to_remove.len(), 4);
        assert_eq!(to_add.len(), 3);
        assert_eq!((to_add[0].duration, to_add[0].lyric.as_str()), (480, "A"));
        assert_eq!((to_add[1].duration, to_add[1].lyric.as_str()), (40, "zo"));
        assert_eq!((to_add[2].duration, to_add[2].lyric.as_str()), (240, "me"));
    }

    #[test]
    fn plugin_runner_applies_edited_flags() {
        let response = lines_of("[#0000]\n[#0001]\nFlags=g10\n[#0002]\nFlags=g-10B20\n[#0003]\nFlags=B30L2\n");

        let (to_remove, to_add) = run_plugin(|_| Some(response.clone())).unwrap().unwrap();

        assert_eq!(to_remove.len(), 4);
        assert_eq!(to_add.len(), 4);
        assert_eq!(expression_value(&to_add[1], abbr::GEN), Some(10.0));
        assert_eq!(expression_value(&to_add[2], abbr::GEN), Some(-10.0));
        assert_eq!(expression_value(&to_add[2], abbr::BRE), Some(20.0));
        assert_eq!(expression_value(&to_add[3], abbr::BRE), Some(30.0));
    }

    /// `ExecuteErrorTest` passes in C# only because its `Assert.Fail` inside the replace callback is
    /// caught by `PluginRunner` and routed to `OnError`; the parse itself yields empty lists.
    #[test]
    fn plugin_runner_empty_output_changes_no_notes() {
        let (to_remove, to_add) = run_plugin(|_| Some(String::new())).unwrap().unwrap();

        assert!(to_remove.is_empty());
        assert!(to_add.is_empty());
    }

    #[test]
    fn reserved_and_invalid_file_name_characters_are_replaced() {
        assert_eq!(sanitize_file_name("a/b:c."), "a_b_c_");
        assert_eq!(sanitize_file_name("con.txt"), "_txt");
        assert_eq!(sanitize_file_name("console"), "console");
    }
}
