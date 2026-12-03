//! The part and track edits of `TracksViewModel` and `TrackHeaderViewModel`.

use openutau_core::api;
use openutau_core::ustx::part::next_part_id;
use openutau_core::ustx::{
    MissingSinger, PartId, SingerRef, UCurve, UExpressionDescriptor, UPart, UProject, URenderSettings, UTrack, UVoicePart,
};
use openutau_core::util::preferences;
use openutau_doc::commands::{
    AddPartCommand, AddTrackCommand, MovePartCommand, MoveTrackCommand, PartFadeCommand, RemovePartCommand,
    RemoveTrackCommand, ResizeVoicePartCommand, ResizeWavePartCommand, TrackChangePhonemizerCommand,
    TrackChangeRenderSettingCommand, TrackChangeSingerCommand,
};
use openutau_doc::{DocManager, Notification};
use openutau_render::renderers;

use crate::state::{Point, TracksViewModel};

/// `part.Clone()`: a copy that is a new part.
fn duplicate_part(part: &UPart) -> UPart {
    let mut copy = part.clone_part();
    match &mut copy {
        UPart::Voice(p) => p.id = next_part_id(),
        UPart::Wave(p) => p.id = next_part_id(),
    }
    copy
}

/// `SelectPhonemizerCommand`: a different phonemizer becomes the track's, the singer's preferred
/// one and the most recent of up to 8.
pub fn select_phonemizer(doc: &mut DocManager, track_no: usize, factory: &api::PhonemizerFactory) {
    let Some(track) = doc.project().tracks.get(track_no) else {
        return;
    };
    if track.phonemizer_id == factory.id {
        return;
    }
    let singer_id = track.singer_ref.as_ref().map(|s| s.id()).filter(|id| !id.is_empty());
    doc.start_undo_group(Some("command.track.setting"), false);
    let command = TrackChangePhonemizerCommand::new(doc.project(), track_no, factory);
    doc.execute(Box::new(command));
    doc.end_undo_group();

    let mut prefs = preferences::get_mut();
    if let Some(singer_id) = singer_id {
        prefs.singer_phonemizers.insert(singer_id, factory.id.clone());
    }
    remember_recent(&mut prefs.recent_phonemizers, &factory.id, 8);
    drop(prefs);
    preferences::save();
}

/// `SelectRendererCommand`, run even for the renderer the track has.
pub fn select_renderer(doc: &mut DocManager, track_no: usize, index: usize) {
    let Some(singer) = doc.project().tracks.get(track_no).and_then(|t| t.singer_ref.clone()) else {
        return;
    };
    let Some(name) = renderers::supported_renderers(singer.singer_type()).get(index) else {
        return;
    };
    let settings = URenderSettings { renderer: Some(name.to_string()), ..Default::default() };
    doc.start_undo_group(Some("command.track.setting"), false);
    let command = TrackChangeRenderSettingCommand::new(doc.project(), track_no, settings);
    doc.execute(Box::new(command));
    doc.end_undo_group();
}

/// `SelectSingerCommand` with `ApplySingerToTrack`: the singer, the phonemizer the singer was
/// last used with or its default, and the default renderer when the current one cannot render
/// it. `None` takes the singer off the track. Returns whether the track changed.
pub fn select_singer(doc: &mut DocManager, track_no: usize, singer: Option<SingerRef>) -> bool {
    let Some(track) = doc.project().tracks.get(track_no) else {
        return false;
    };
    let unchanged = match (&singer, &track.singer_ref) {
        (Some(new), Some(old)) => new.id() == old.id() && new.found() == old.found(),
        (None, None) => true,
        _ => false,
    };
    if unchanged {
        return false;
    }
    let renderer = renderers::renderer_for(track);
    doc.start_undo_group(Some("command.track.singer"), false);
    match &singer {
        Some(selected) => {
            let command = TrackChangeSingerCommand::new(doc.project(), track_no, Some(selected.clone()));
            doc.execute(Box::new(command));
            let preferred = preferences::get().singer_phonemizers.get(&selected.id()).cloned();
            let changed = !selected.id().is_empty() && preferred.is_some_and(|id| try_change_phonemizer(doc, track_no, &id));
            if !changed && !selected.default_phonemizer().is_empty() {
                try_change_phonemizer(doc, track_no, &selected.default_phonemizer());
            }
            let renderer_fits = renderer.is_some_and(|r| !r.is_sine() && r.singer_type() == selected.singer_type());
            if !selected.found() || !renderer_fits {
                let settings = if selected.found() {
                    URenderSettings { renderer: renderers::default_renderer(selected.singer_type()), ..Default::default() }
                } else {
                    URenderSettings::default()
                };
                doc.execute(Box::new(TrackChangeRenderSettingCommand::new(doc.project(), track_no, settings)));
            }
        }
        None => {
            let command = TrackChangeSingerCommand::new(doc.project(), track_no, Some(MissingSinger::create("")));
            doc.execute(Box::new(command));
            doc.execute(Box::new(TrackChangeRenderSettingCommand::new(doc.project(), track_no, URenderSettings::default())));
        }
    }
    doc.notify(Notification::VoiceColorRemapping { track_no: track_no as i32, validate: true });
    doc.end_undo_group();

    if let Some(selected) = singer.filter(|s| s.found() && !s.id().is_empty()) {
        remember_recent(&mut preferences::get_mut().recent_singers, &selected.id(), 16);
    }
    preferences::save();
    true
}

fn try_change_phonemizer(doc: &mut DocManager, track_no: usize, id: &str) -> bool {
    let Some(factory) = api::find_factory(id) else {
        return false;
    };
    let command = TrackChangePhonemizerCommand::new(doc.project(), track_no, &factory);
    doc.execute(Box::new(command));
    true
}

/// `IsFavourite`'s setter.
pub fn set_favourite(singer_id: &str, favourite: bool) {
    let mut prefs = preferences::get_mut();
    if !favourite {
        prefs.favorite_singers.retain(|id| id != singer_id);
    } else if !prefs.favorite_singers.iter().any(|id| id == singer_id) {
        prefs.favorite_singers.push(singer_id.to_string());
    }
    drop(prefs);
    preferences::save();
}

fn remember_recent(list: &mut Vec<String>, id: &str, max: usize) {
    list.retain(|item| item != id);
    list.insert(0, id.to_string());
    list.truncate(max);
}

/// `new UTrack(project) { TrackNo = project.tracks.Count }`.
pub fn add_track(doc: &mut DocManager) {
    let mut track = UTrack::new_for(&doc.project().tracks);
    track.track_no = doc.project().tracks.len();
    doc.start_undo_group(Some("command.track.add"), false);
    doc.execute(Box::new(AddTrackCommand::new(track)));
    doc.end_undo_group();
}

pub fn remove_track(doc: &mut DocManager, track_no: usize) {
    doc.start_undo_group(Some("command.track.delete"), false);
    let command = RemoveTrackCommand::new(doc.project(), track_no);
    doc.execute(Box::new(command));
    doc.end_undo_group();
}

/// Nothing happens to the first track moved up or the last moved down.
pub fn move_track(doc: &mut DocManager, track_no: usize, up: bool) {
    let last = doc.project().tracks.len().saturating_sub(1);
    if (up && track_no == 0) || (!up && track_no >= last) {
        return;
    }
    doc.start_undo_group(Some("command.track.order"), false);
    doc.execute(Box::new(MoveTrackCommand::new(track_no, up)));
    doc.end_undo_group();
}

/// `Duplicate` with its parts, or `DuplicateSettings` without.
pub fn duplicate_track(doc: &mut DocManager, track_no: usize, with_parts: bool) {
    let Some(source) = doc.project().tracks.get(track_no) else {
        return;
    };
    let copy = UTrack {
        track_no: track_no + 1,
        singer: source.singer.clone(),
        singer_ref: source.singer_ref.clone(),
        phonemizer: source.phonemizer.clone(),
        phonemizer_id: source.phonemizer_id.clone(),
        renderer_settings: source.renderer_settings.clone(),
        mute: source.mute,
        muted: source.muted,
        solo: false,
        volume: source.volume,
        pan: source.pan,
        track_color: source.track_color.clone(),
        track_expressions: source.track_expressions.clone(),
        ..UTrack::named(&format!("{}_copy", source.track_name))
    };
    let parts: Vec<UPart> = if with_parts {
        doc.project().parts.iter().filter(|p| p.track_no() == track_no).map(duplicate_part).collect()
    } else {
        Vec::new()
    };
    doc.start_undo_group(Some("command.track.duplicate"), false);
    doc.execute(Box::new(AddTrackCommand::new(copy)));
    for mut part in parts {
        part.set_track_no(track_no + 1);
        doc.execute(Box::new(AddPartCommand::new(part)));
    }
    doc.end_undo_group();
}

fn remove_parts(doc: &mut DocManager, ids: &[PartId]) {
    doc.start_undo_group(Some("command.part.delete"), false);
    for &id in ids {
        doc.execute(Box::new(RemovePartCommand::new(id)));
    }
    doc.end_undo_group();
}

/// `DeleteSelectedParts`.
pub fn delete_selected_parts(doc: &mut DocManager, vm: &mut TracksViewModel) {
    if vm.selected_parts.is_empty() {
        return;
    }
    let ids = vm.selected_parts.clone();
    remove_parts(doc, &ids);
    vm.deselect_parts();
}

fn selected_copies(project: &UProject, vm: &TracksViewModel) -> Vec<UPart> {
    vm.selected_parts.iter().filter_map(|&id| project.part(id)).map(duplicate_part).collect()
}

/// `CopyParts`: the clipboard keeps what it had when nothing is selected.
pub fn copy_parts(doc: &DocManager, vm: &TracksViewModel, clipboard: &mut Vec<UPart>) {
    if !vm.selected_parts.is_empty() {
        *clipboard = selected_copies(doc.project(), vm);
    }
}

/// `CutParts`.
pub fn cut_parts(doc: &mut DocManager, vm: &mut TracksViewModel, clipboard: &mut Vec<UPart>) {
    if vm.selected_parts.is_empty() {
        return;
    }
    *clipboard = selected_copies(doc.project(), vm);
    let ids = std::mem::take(&mut vm.selected_parts);
    remove_parts(doc, &ids);
}

/// `PasteParts`: the copies go on new tracks below the last track that has parts, one per
/// source track, in source track order; tracks are added as needed. The pasted parts are selected.
pub fn paste_parts(doc: &mut DocManager, vm: &mut TracksViewModel, clipboard: &[UPart]) {
    if clipboard.is_empty() {
        return;
    }
    let mut parts: Vec<UPart> = clipboard.iter().map(duplicate_part).collect();
    parts.sort_by_key(UPart::track_no);
    let project = doc.project();
    let mut new_track_no = project.parts.iter().map(|p| p.track_no() as i64).max().unwrap_or(-1);
    let mut old_track_no = -1;
    for part in &mut parts {
        if part.track_no() as i64 > old_track_no {
            old_track_no = part.track_no() as i64;
            new_track_no += 1;
        }
        part.set_track_no(new_track_no as usize);
    }
    doc.start_undo_group(Some("command.part.paste"), false);
    while doc.project().tracks.len() as i64 <= new_track_no {
        let mut track = UTrack::new_for(&doc.project().tracks);
        track.track_no = doc.project().tracks.len();
        doc.execute(Box::new(AddTrackCommand::new(track)));
    }
    let ids: Vec<PartId> = parts.iter().map(UPart::id).collect();
    for part in parts {
        doc.execute(Box::new(AddPartCommand::new(part)));
    }
    doc.end_undo_group();
    vm.deselect_parts();
    vm.selected_parts.extend(ids);
}

/// `MaybeAddPart`: a four-bar voice part at the snapped tick under `point`, on an existing track.
pub fn maybe_add_part(doc: &mut DocManager, vm: &TracksViewModel, point: Point) -> Option<PartId> {
    let project = doc.project();
    let track_no = usize::try_from(vm.point_to_track_no(point)).ok().filter(|&t| t < project.tracks.len())?;
    let (left, _) = vm.point_to_line_tick(project, point);
    let (bar, beat, remaining_ticks) = project.time_axis.tick_pos_to_bar_beat(left);
    let duration = project.time_axis.bar_beat_to_tick_pos(bar + 4, beat) + remaining_ticks - left;
    let part = UVoicePart { position: left, track_no, duration, ..UVoicePart::default() };
    let id = part.id;
    doc.start_undo_group(Some("command.part.add"), false);
    doc.execute(Box::new(AddPartCommand::new(UPart::Voice(part))));
    doc.end_undo_group();
    Some(id)
}

#[derive(Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    Merged,
    /// `dialogs.merge.multitracks`: the selection spans more than one track.
    SelectionOnSeveralTracks,
    /// Fewer than two parts, or a wave part among them.
    Nothing,
}

/// `MainWindow.MergePart`: the selected voice parts become one part named after `part_id`,
/// folding them in selection order.
pub fn merge_selected_parts(doc: &mut DocManager, vm: &mut TracksViewModel, part_id: PartId) -> MergeOutcome {
    let project = doc.project();
    let Some(clicked) = project.part(part_id) else {
        return MergeOutcome::Nothing;
    };
    let (name, track_no) = (clicked.name().to_string(), clicked.track_no());
    let selected: Vec<&UPart> = vm.selected_parts.iter().filter_map(|&id| project.part(id)).collect();
    if selected.iter().any(|p| p.track_no() != track_no) {
        return MergeOutcome::SelectionOnSeveralTracks;
    }
    if selected.len() <= 1 {
        return MergeOutcome::Nothing;
    }
    let Some(voice_parts) = selected.iter().map(|p| p.as_voice()).collect::<Option<Vec<&UVoicePart>>>() else {
        return MergeOutcome::Nothing;
    };
    let merged = voice_parts[1..]
        .iter()
        .fold(voice_parts[0].clone(), |merging, &next_up| merge_two_parts(&merging, next_up, &name, track_no));
    let selected_ids = vm.selected_parts.clone();
    doc.start_undo_group(Some("command.part.edit"), false);
    for &id in selected_ids.iter().rev() {
        doc.execute(Box::new(RemovePartCommand::new(id)));
    }
    doc.execute(Box::new(AddPartCommand::new(UPart::Voice(merged))));
    doc.end_undo_group();
    vm.deselect_parts();
    MergeOutcome::Merged
}

fn merge_two_parts(merging: &UVoicePart, next_up: &UVoicePart, name: &str, track_no: usize) -> UVoicePart {
    let (left, right) = if merging.position < next_up.position { (merging, next_up) } else { (next_up, merging) };
    let delta = right.position - left.position;
    let mut notes: Vec<_> = left.notes.iter().map(|n| n.duplicate()).collect();
    notes.extend(right.notes.iter().map(|n| {
        let mut shifted = n.duplicate();
        shifted.position += delta;
        shifted
    }));
    let shifted_curves: Vec<_> = right
        .curves
        .iter()
        .map(|c| {
            let mut shifted = c.clone();
            shifted.xs.iter_mut().for_each(|x| *x += delta);
            shifted
        })
        .collect();
    let mut part = UVoicePart {
        name: name.to_string(),
        comment: format!("{}{}", merging.comment, next_up.comment),
        track_no,
        position: left.position,
        duration: left.end().max(right.end()) - left.position,
        notes,
        curves: openutau_core::ustx::UCurve::merge_curves([left.curves.as_slice(), shifted_curves.as_slice()]),
        ..UVoicePart::default()
    };
    part.sort_notes();
    part
}

/// Notes of a voice part that cross `tick`, which `SplitPart` asks about before moving the cut.
pub fn notes_in_the_way(part: &UVoicePart, tick: i32) -> bool {
    let relative = tick - part.position;
    part.notes.iter().any(|n| n.position < relative && n.end() > relative)
}

/// `MainWindow.SplitPart` at the playhead: the part becomes "-1" before and "-2" from the cut.
/// With `past_notes`, the cut first moves after every note that crosses it.
pub fn split_part(doc: &mut DocManager, part_id: PartId, tick: i32, past_notes: bool) {
    let Some(part) = doc.project().part(part_id).and_then(UPart::as_voice) else {
        return;
    };
    if part.position >= tick || part.end() <= tick {
        return;
    }
    let mut tick = tick;
    while past_notes && notes_in_the_way(part, tick) {
        let relative = tick - part.position;
        let crossing_end = part.notes.iter().filter(|n| n.position < relative && n.end() > relative).map(|n| n.end()).max();
        tick = part.position + crossing_end.unwrap_or(relative);
    }
    let relative = tick - part.position;
    let side = |after: bool| {
        let notes = part
            .notes
            .iter()
            .filter(|n| (n.position >= relative) == after)
            .map(|n| {
                let mut copy = n.duplicate();
                if after {
                    copy.position -= relative;
                }
                copy
            })
            .collect();
        let curves = part
            .curves
            .iter()
            .map(|c| {
                let mut copy = c.clone();
                let points: Vec<(i32, i32)> = c
                    .xs
                    .iter()
                    .zip(&c.ys)
                    .filter(|(&x, _)| (x >= relative) == after)
                    .map(|(&x, &y)| (if after { x - relative } else { x }, y))
                    .collect();
                copy.xs = points.iter().map(|p| p.0).collect();
                copy.ys = points.iter().map(|p| p.1).collect();
                copy
            })
            .collect();
        (notes, curves)
    };
    let (notes_before, curves_before) = side(false);
    let (notes_after, curves_after) = side(true);
    let first = UVoicePart {
        name: format!("{}-1", part.name),
        comment: part.comment.clone(),
        track_no: part.track_no,
        position: part.position,
        duration: relative,
        notes: notes_before,
        curves: curves_before,
        ..UVoicePart::default()
    };
    let second = UVoicePart {
        name: format!("{}-2", part.name),
        comment: part.comment.clone(),
        track_no: part.track_no,
        position: tick,
        duration: part.end() - tick,
        notes: notes_after,
        curves: curves_after,
        ..UVoicePart::default()
    };
    doc.start_undo_group(None, false);
    doc.execute(Box::new(RemovePartCommand::new(part_id)));
    doc.execute(Box::new(AddPartCommand::new(UPart::Voice(first))));
    doc.execute(Box::new(AddPartCommand::new(UPart::Voice(second))));
    doc.end_undo_group();
}

/// `MainWindow.ReplaceAudio`: a new wave part from `path` in the old part's place.
pub fn replace_audio(doc: &mut DocManager, part_id: PartId, path: &std::path::Path) -> anyhow::Result<()> {
    let Some(old) = doc.project().part(part_id) else {
        return Ok(());
    };
    let mut part = openutau_core::ustx::UWavePart { track_no: old.track_no(), position: old.position(), ..Default::default() };
    part.set_file_path(&path.to_string_lossy());
    let time_axis = doc.project().time_axis.clone();
    if let Err(e) = crate::wave::load_wave_part(&mut part, &time_axis) {
        log::error!("Failed to load wave part {}: {e:#}", path.display());
    }
    let Some(command) = openutau_doc::commands::ReplacePartCommand::new(doc.project(), part_id, UPart::Wave(part)) else {
        return Ok(());
    };
    doc.start_undo_group(Some("command.import.audio"), false);
    doc.execute(Box::new(command));
    doc.end_undo_group();
    Ok(())
}

/// The moved parts: the selection, or the part alone when nothing is selected.
fn edited_parts(vm: &TracksViewModel, part_id: PartId) -> Vec<PartId> {
    if vm.selected_parts.is_empty() {
        vec![part_id]
    } else {
        vm.selected_parts.clone()
    }
}

/// `PartMoveEditState.Update`. `x_offset` is where the part was grabbed, from its start.
/// Voice parts snap to the grid; wave parts move by ticks.
pub fn move_parts(doc: &mut DocManager, vm: &TracksViewModel, part_id: PartId, start: Point, point: Point, x_offset: f64) {
    if (point.x - start.x).abs() + (point.y - start.y).abs() < 4.0 {
        return;
    }
    let project = doc.project();
    let Some(part) = project.part(part_id) else {
        return;
    };
    let ids = edited_parts(vm, part_id);
    let moved: Vec<&UPart> = ids.iter().filter_map(|&id| project.part(id)).collect();
    let min_track = moved.iter().map(|p| p.track_no()).min().unwrap_or(0) as i32;
    let max_track = moved.iter().map(|p| p.track_no()).max().unwrap_or(0) as i32;
    let delta_track = (vm.point_to_track_no(point) - part.track_no() as i32)
        .clamp(-min_track, project.tracks.len() as i32 - 1 - max_track);

    let grabbed_start = Point::new(point.x - x_offset, point.y);
    let new_position = if part.as_voice().is_some() {
        vm.point_to_line_tick(project, grabbed_start).0
    } else {
        vm.point_to_tick(grabbed_start)
    };
    let min_position = moved.iter().map(|p| p.position()).min().unwrap_or(0);
    let delta_tick = (new_position - part.position()).max(-min_position);
    if delta_track == 0 && delta_tick == 0 {
        return;
    }
    let commands: Vec<MovePartCommand> = moved
        .iter()
        .map(|p| MovePartCommand::new(project, p.id(), p.position() + delta_tick, (p.track_no() as i32 + delta_track) as usize))
        .collect();
    for command in commands {
        doc.execute(Box::new(command));
    }
}

/// The parts a resize applies to: the selected parts of the grabbed part's kind, or the
/// grabbed part alone. A part outside the selection clears it, as `PartResizeEditState` does.
pub fn begin_resize(doc: &DocManager, vm: &mut TracksViewModel, part_id: PartId) -> Vec<PartId> {
    if !vm.selected_parts.contains(&part_id) {
        vm.deselect_parts();
    }
    let project = doc.project();
    let is_voice = project.part(part_id).is_some_and(|p| p.as_voice().is_some());
    let same_kind: Vec<PartId> = vm
        .selected_parts
        .iter()
        .filter(|&&id| project.part(id).is_some_and(|p| p.as_voice().is_some() == is_voice))
        .copied()
        .collect();
    if same_kind.is_empty() {
        vec![part_id]
    } else {
        same_kind
    }
}

/// `PartResizeEditState.Update`: from the start with `from_start`, else from the end.
pub fn resize_parts(doc: &mut DocManager, vm: &TracksViewModel, part_id: PartId, parts: &[PartId], from_start: bool, point: Point) {
    let project = doc.project();
    let Some(part) = project.part(part_id) else {
        return;
    };
    let resized: Vec<&UPart> = parts.iter().filter_map(|&id| project.part(id)).collect();
    let resolution = project.resolution();
    let max_reduction = || {
        resized
            .iter()
            .map(|p| {
                if from_start {
                    p.max_posi_tick(&project.time_axis, resolution) - p.position()
                } else {
                    p.duration() - p.min_dur_tick(&project.time_axis, resolution)
                }
            })
            .min()
            .unwrap_or(0)
    };
    let is_voice = part.as_voice().is_some();
    let mut delta = if is_voice {
        let (left, right) = vm.point_to_line_tick(project, point);
        if from_start { part.position() - left } else { right - part.end() }
    } else {
        let tick = vm.point_to_tick(point);
        if from_start { part.position() - tick } else { tick - part.end() }
    };
    if delta < 0 {
        delta = delta.max(-max_reduction());
    } else if delta > 0 && !is_voice {
        let max_extension = resized
            .iter()
            .filter_map(|p| p.as_wave())
            .map(|p| if from_start { p.skip.min(p.position) } else { p.trim })
            .min()
            .unwrap_or(0);
        delta = delta.min(max_extension);
    }
    if delta == 0 {
        return;
    }
    let ids: Vec<PartId> = resized.iter().map(|p| p.id()).collect();
    for id in ids {
        if is_voice {
            doc.execute(Box::new(ResizeVoicePartCommand::new(id, delta, from_start)));
        } else {
            doc.execute(Box::new(ResizeWavePartCommand::new(id, delta, from_start)));
        }
    }
}

/// `PartFadeInState` and `PartFadeOutState`: the fade stops 120 ticks short of the other one.
pub fn fade_part(doc: &mut DocManager, vm: &TracksViewModel, part_id: PartId, fade_out: bool, point: Point) {
    let project = doc.project();
    let Some(part) = project.part(part_id).and_then(UPart::as_wave) else {
        return;
    };
    let pointer_tick = vm.point_to_tick(point);
    let fade_tick = if fade_out {
        (part.end() - pointer_tick).max(0).min(part.duration - part.fadein - 120)
    } else {
        (pointer_tick - part.position).max(0).min(part.duration - part.fadeout - 120)
    };
    let command = PartFadeCommand::new(project, part_id, fade_out, fade_tick);
    doc.execute(Box::new(command));
}

fn track_voice_parts(project: &UProject, track_no: usize) -> impl Iterator<Item = &UVoicePart> {
    project.parts.iter().filter_map(UPart::as_voice).filter(move |p| p.track_no == track_no)
}

/// The names of the vocal modes `RemapImportedVocalModesAsync` offers: the expressions of the
/// track's part curves that look imported, each name once regardless of case.
pub fn imported_vocal_modes(project: &UProject, track_no: usize) -> Vec<String> {
    let Some(track) = project.tracks.get(track_no) else {
        return Vec::new();
    };
    let renderer = renderers::renderer_for(track);
    let supports = |descriptor: &UExpressionDescriptor| renderer.as_ref().is_some_and(|r| r.supports_expression(descriptor));
    let mut modes: Vec<String> = Vec::new();
    for curve in track_voice_parts(project, track_no).flat_map(|p| &p.curves) {
        if !track.is_imported_vocal_mode_curve(curve, supports) {
            continue;
        }
        let Some(name) = track.exp_table.get(&curve.abbr).map(|d| d.name.clone()) else {
            continue;
        };
        if !name.trim().is_empty() && !modes.iter().any(|m| m.to_lowercase() == name.to_lowercase()) {
            modes.push(name);
        }
    }
    modes
}

/// The apply step of `RemapImportedVocalModesAsync`. `mappings` pairs the index into `""`
/// followed by `modes` with the chosen subbank index into `colors`; each mode mapped to a color
/// is copied onto the curve `cl(k+1)` of subbank `k`, in parts that do not have one yet. Like
/// the original this edits the project in place, outside the undo history.
pub fn copy_vocal_modes_to_voice_colors(
    project: &mut UProject,
    track_no: usize,
    modes: &[String],
    colors: &[String],
    mappings: &[(usize, usize)],
) {
    for &(old_index, selected_index) in mappings.iter().filter(|(old, selected)| *old > 0 && *selected > 0) {
        let Some(source_name) = modes.get(old_index - 1) else {
            continue;
        };
        let source_abbr = project.expressions.values().find(|d| d.name.to_lowercase() == source_name.to_lowercase()).map(|d| d.abbr.clone());
        let Some(source_abbr) = source_abbr else {
            continue;
        };
        let target_abbr = format!("cl{:02}", selected_index + 1);
        if !project.expressions.contains_key(&target_abbr) {
            let color = colors.get(selected_index).map_or("", String::as_str);
            project.register_expression(UExpressionDescriptor::curve(&format!("voice color {color}"), &target_abbr, 0.0, 100.0, 0.0));
        }
        for part in project.parts.iter_mut().filter_map(UPart::as_voice_mut).filter(|p| p.track_no == track_no) {
            if part.curves.iter().any(|c| c.abbr == target_abbr) {
                continue;
            }
            let Some(source) = part.curves.iter().find(|c| c.abbr == source_abbr) else {
                continue;
            };
            let ys = source.ys.iter().map(|&y| (if y <= 1 { y * 100 } else { y }).clamp(0, 100)).collect();
            let copy = UCurve { xs: source.xs.clone(), ys, ..UCurve::new(&target_abbr) };
            part.curves.push(copy);
        }
    }
    let UProject { tracks, expressions, .. } = project;
    for track in tracks {
        track.rebuild_exp_table(expressions);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::format::ustx;

    fn doc_with(track_names: &[&str], part_tracks: &[usize]) -> DocManager {
        let mut project = ustx::create();
        project.tracks = track_names.iter().map(|name| UTrack::named(name)).collect();
        for (i, track) in project.tracks.iter_mut().enumerate() {
            track.track_no = i;
        }
        for &track_no in part_tracks {
            project.parts.push(UPart::Voice(UVoicePart { track_no, duration: 480, ..UVoicePart::default() }));
        }
        let mut doc = DocManager::new();
        doc.load_project(project);
        doc
    }

    fn track_names(doc: &DocManager) -> Vec<String> {
        doc.project().tracks.iter().map(|t| t.track_name.clone()).collect()
    }

    #[test]
    fn a_new_track_is_named_after_the_highest_track_number() {
        let mut doc = doc_with(&["Track1", "Track5"], &[]);

        add_track(&mut doc);

        assert_eq!(track_names(&doc), ["Track1", "Track5", "Track6"]);
    }

    #[test]
    fn a_vocal_mode_mapped_to_a_color_is_copied_onto_its_voice_color_curve_in_percent() {
        let mut project = ustx::create();
        project.tracks = vec![UTrack::named("A")];
        project.register_expression(UExpressionDescriptor::curve("Soft", "soft", 0.0, 1.0, 0.0));
        let source = UCurve { xs: vec![0, 480], ys: vec![1, 0], ..UCurve::new("soft") };
        project.parts.push(UPart::Voice(UVoicePart { track_no: 0, curves: vec![source], ..UVoicePart::default() }));
        let modes = vec!["Soft".to_string()];
        let colors = vec!["".to_string(), "soft".to_string()];

        copy_vocal_modes_to_voice_colors(&mut project, 0, &modes, &colors, &[(0, 0), (1, 1)]);

        let part = project.parts[0].as_voice().unwrap();
        let copy = part.curves.iter().find(|c| c.abbr == "cl02").unwrap();
        assert_eq!((copy.xs.clone(), copy.ys.clone()), (vec![0, 480], vec![100, 0]));
        assert_eq!(project.expressions["cl02"].name, "voice color soft");
    }

    #[test]
    fn the_first_track_does_not_move_up() {
        let mut doc = doc_with(&["A", "B"], &[]);

        move_track(&mut doc, 0, true);
        move_track(&mut doc, 0, false);

        assert_eq!(track_names(&doc), ["B", "A"]);
    }

    #[test]
    fn a_duplicate_goes_below_with_copies_of_the_parts() {
        let mut doc = doc_with(&["A", "B"], &[0]);
        let original = doc.project().parts[0].id();

        duplicate_track(&mut doc, 0, true);

        assert_eq!(track_names(&doc), ["A", "A_copy", "B"]);
        let copy = doc.project().parts.iter().find(|p| p.track_no() == 1).expect("the part was copied");
        assert_ne!(copy.id(), original);
    }

    #[test]
    fn duplicated_settings_leave_the_parts_behind() {
        let mut doc = doc_with(&["A"], &[0]);

        duplicate_track(&mut doc, 0, false);

        assert_eq!(doc.project().parts.len(), 1);
    }

    #[test]
    fn pasted_parts_go_on_new_tracks_below_the_last_part_and_are_selected() {
        let mut doc = doc_with(&["A", "B"], &[0, 1]);
        let mut vm = TracksViewModel::new(&doc);
        vm.select_all_parts(doc.project());
        let mut clipboard = Vec::new();
        copy_parts(&doc, &vm, &mut clipboard);

        paste_parts(&mut doc, &mut vm, &clipboard);

        let pasted: Vec<usize> = vm.selected_parts.iter().map(|&id| doc.project().part(id).unwrap().track_no()).collect();
        assert_eq!(pasted, [2, 3]);
        assert_eq!(doc.project().tracks.len(), 4);
    }

    fn view_of(doc: &DocManager) -> TracksViewModel {
        let mut vm = TracksViewModel::new(doc);
        vm.set_bounds(doc, crate::state::Size { width: 1000.0, height: 600.0 });
        vm
    }

    fn inside_track(vm: &TracksViewModel, tick: i32, track_no: i32) -> Point {
        let top_left = vm.tick_track_to_point(tick, track_no);
        Point::new(top_left.x, top_left.y + 1.0)
    }

    #[test]
    fn a_click_on_an_empty_track_adds_a_four_bar_part() {
        let mut doc = doc_with(&["A", "B"], &[]);
        let vm = view_of(&doc);

        let id = maybe_add_part(&mut doc, &vm, inside_track(&vm, 0, 1)).expect("a part was added");

        let part = doc.project().part(id).unwrap();
        assert_eq!((part.position(), part.track_no(), part.duration()), (0, 1, 7680));
    }

    #[test]
    fn a_click_below_the_last_track_adds_nothing() {
        let mut doc = doc_with(&["A"], &[]);
        let vm = view_of(&doc);

        assert_eq!(maybe_add_part(&mut doc, &vm, inside_track(&vm, 0, 3)), None);
    }

    #[test]
    fn moving_a_part_snaps_it_and_keeps_it_on_the_tracks() {
        let mut doc = doc_with(&["A", "B"], &[0]);
        let mut vm = view_of(&doc);
        let id = doc.project().parts[0].id();
        vm.select_part(id);
        let start = inside_track(&vm, 0, 0);

        doc.start_undo_group(Some("command.part.move"), false);
        move_parts(&mut doc, &vm, id, start, inside_track(&vm, 1920, 5), 0.0);
        doc.end_undo_group();

        let part = doc.project().part(id).unwrap();
        assert_eq!((part.position(), part.track_no()), (1920, 1));
    }

    #[test]
    fn cut_parts_are_removed_and_kept_on_the_clipboard() {
        let mut doc = doc_with(&["A"], &[0]);
        let mut vm = TracksViewModel::new(&doc);
        vm.select_all_parts(doc.project());
        let mut clipboard = Vec::new();

        cut_parts(&mut doc, &mut vm, &mut clipboard);

        assert!(doc.project().parts.is_empty());
        assert_eq!(clipboard.len(), 1);
        assert!(vm.selected_parts.is_empty());
    }
}
