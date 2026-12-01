use std::collections::HashMap;

use openutau_core::api;
use openutau_core::ustx::{PartId, SingerRef, UPart, UProject, URenderSettings, UTrack, ValidateOptions};

use crate::command::UCommand;

/// Stands for the original's track number -1 of parts and tracks out of the project.
const DETACHED_TRACK_NO: usize = usize::MAX;

fn track_command_options() -> ValidateOptions {
    ValidateOptions { skip_timing: true, ..Default::default() }
}

/// Renumbers tracks to their index and moves parts along with their track (`TrackCommand.UpdateTrackNo`).
pub fn update_track_no(project: &mut UProject) {
    let mut remap = HashMap::new();
    for (i, track) in project.tracks.iter_mut().enumerate() {
        if track.track_no != i {
            remap.insert(track.track_no, i);
            track.track_no = i;
        }
    }
    for part in &mut project.parts {
        if let Some(&track_no) = remap.get(&part.track_no()) {
            part.set_track_no(track_no);
        }
    }
}

fn insert_track(project: &mut UProject, track: UTrack) {
    if track.track_no < project.tracks.len() {
        let index = track.track_no;
        project.tracks.insert(index, track);
    } else {
        project.tracks.push(track);
    }
}

pub struct AddTrackCommand {
    /// The index the track is inserted at; `track.track_no` of the original.
    pub track_no: usize,
    detached: Option<UTrack>,
    inserted_at: usize,
}

impl AddTrackCommand {
    pub fn new(track: UTrack) -> Self {
        AddTrackCommand { track_no: track.track_no, inserted_at: track.track_no, detached: Some(track) }
    }
}

impl UCommand for AddTrackCommand {
    fn execute(&mut self, project: &mut UProject) {
        let Some(track) = self.detached.take() else {
            return;
        };
        self.inserted_at = track.track_no.min(project.tracks.len());
        insert_track(project, track);
        update_track_no(project);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if self.inserted_at < project.tracks.len() {
            self.detached = Some(project.tracks.remove(self.inserted_at));
        }
        update_track_no(project);
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Add track".into()
    }
}

pub struct RemoveTrackCommand {
    pub track_no: usize,
    pub removed_part_ids: Vec<PartId>,
    detached_track: Option<UTrack>,
    detached_parts: Vec<UPart>,
}

impl RemoveTrackCommand {
    pub fn new(project: &UProject, track_no: usize) -> Self {
        let removed_part_ids = project.parts.iter().filter(|p| p.track_no() == track_no).map(UPart::id).collect();
        RemoveTrackCommand { track_no, removed_part_ids, detached_track: None, detached_parts: Vec::new() }
    }
}

impl UCommand for RemoveTrackCommand {
    fn execute(&mut self, project: &mut UProject) {
        if self.track_no < project.tracks.len() {
            self.detached_track = Some(project.tracks.remove(self.track_no));
        }
        for &id in &self.removed_part_ids {
            if let Some(index) = project.part_index(id) {
                let mut part = project.parts.remove(index);
                part.set_track_no(DETACHED_TRACK_NO);
                self.detached_parts.push(part);
            }
        }
        update_track_no(project);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let Some(track) = self.detached_track.take() else {
            return;
        };
        let index = track.track_no.min(project.tracks.len());
        insert_track(project, track);
        project.parts.append(&mut self.detached_parts);
        project.tracks[index].track_no = DETACHED_TRACK_NO;
        update_track_no(project);
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Remove track".into()
    }
}

pub struct MoveTrackCommand {
    /// The first of the two swapped tracks.
    pub index: usize,
}

impl MoveTrackCommand {
    pub fn new(track_no: usize, up: bool) -> Self {
        MoveTrackCommand { index: if up { track_no - 1 } else { track_no } }
    }

    fn swap(&self, project: &mut UProject) {
        if self.index + 1 < project.tracks.len() {
            project.tracks.swap(self.index, self.index + 1);
        }
        update_track_no(project);
    }
}

impl UCommand for MoveTrackCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.swap(project);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.swap(project);
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Move track".into()
    }
}

pub struct SetTrackNoCommand {
    pub old_index: usize,
    pub new_index: usize,
}

impl SetTrackNoCommand {
    pub fn new(track_no: usize, index: usize) -> Self {
        SetTrackNoCommand { old_index: track_no, new_index: index }
    }

    fn relocate(project: &mut UProject, from: usize, to: usize) {
        if from < project.tracks.len() {
            let track = project.tracks.remove(from);
            project.tracks.insert(to.min(project.tracks.len()), track);
        }
        update_track_no(project);
    }
}

impl UCommand for SetTrackNoCommand {
    fn execute(&mut self, project: &mut UProject) {
        Self::relocate(project, self.old_index, self.new_index);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        Self::relocate(project, self.new_index, self.old_index);
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Set track number".into()
    }
}

/// `RenameTrackCommand` (`color == false`) and `ChangeTrackColorCommand`.
pub struct TrackTextCommand {
    pub track_no: usize,
    pub color: bool,
    new_value: String,
    old_value: String,
}

impl TrackTextCommand {
    pub fn rename(project: &UProject, track_no: usize, name: impl Into<String>) -> Self {
        let old_value = project.tracks.get(track_no).map(|t| t.track_name.clone()).unwrap_or_default();
        TrackTextCommand { track_no, color: false, new_value: name.into(), old_value }
    }

    pub fn change_color(project: &UProject, track_no: usize, color_name: impl Into<String>) -> Self {
        let old_value = project.tracks.get(track_no).map(|t| t.track_color.clone()).unwrap_or_default();
        TrackTextCommand { track_no, color: true, new_value: color_name.into(), old_value }
    }

    fn apply(&self, project: &mut UProject, value: &str) {
        if let Some(track) = project.tracks.get_mut(self.track_no) {
            let target = if self.color { &mut track.track_color } else { &mut track.track_name };
            *target = value.to_string();
        }
    }
}

impl UCommand for TrackTextCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, &self.new_value.clone());
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, &self.old_value.clone());
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        if self.color { "Change track color" } else { "Rename track" }.into()
    }
}

pub struct TrackChangeSingerCommand {
    pub track_no: usize,
    new_singer: Option<SingerRef>,
    old_singer: Option<SingerRef>,
}

impl TrackChangeSingerCommand {
    pub fn new(project: &UProject, track_no: usize, singer: Option<SingerRef>) -> Self {
        let old_singer = project.tracks.get(track_no).and_then(|t| t.singer_ref.clone());
        TrackChangeSingerCommand { track_no, new_singer: singer, old_singer }
    }
}

impl UCommand for TrackChangeSingerCommand {
    fn execute(&mut self, project: &mut UProject) {
        if let Some(track) = project.tracks.get_mut(self.track_no) {
            track.set_singer(self.new_singer.clone());
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if let Some(track) = project.tracks.get_mut(self.track_no) {
            track.set_singer(self.old_singer.clone());
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Change singer".into()
    }
}

/// Switches the track's phonemizer factory. The phonemizer runner makes a new instance
/// when it sees a different factory id for the track.
pub struct TrackChangePhonemizerCommand {
    pub track_no: usize,
    new_id: String,
    new_tag: String,
    old_id: String,
    old_tag: String,
}

impl TrackChangePhonemizerCommand {
    pub fn new(project: &UProject, track_no: usize, factory: &api::PhonemizerFactory) -> Self {
        let track = project.tracks.get(track_no);
        TrackChangePhonemizerCommand {
            track_no,
            new_id: factory.id.clone(),
            new_tag: factory.tag.clone(),
            old_id: track.map(|t| t.phonemizer_id.clone()).unwrap_or_default(),
            old_tag: track.map(|t| t.phonemizer_tag.clone()).unwrap_or_default(),
        }
    }

    fn apply(&self, project: &mut UProject, id: &str, tag: &str) {
        if let Some(track) = project.tracks.get_mut(self.track_no) {
            track.phonemizer_id = id.to_string();
            track.phonemizer_tag = tag.to_string();
        }
    }
}

impl UCommand for TrackChangePhonemizerCommand {
    fn execute(&mut self, project: &mut UProject) {
        let (id, tag) = (self.new_id.clone(), self.new_tag.clone());
        self.apply(project, &id, &tag);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        let (id, tag) = (self.old_id.clone(), self.old_tag.clone());
        self.apply(project, &id, &tag);
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Change phonemizer".into()
    }
}

/// Runs `URenderSettings.Validate` after each change. Without a registered validator only the
/// part that needs no renderer registry runs: a track without a found singer has no renderer,
/// resampler or wavtool.
pub struct TrackChangeRenderSettingCommand {
    pub track_no: usize,
    new_settings: URenderSettings,
    old_settings: URenderSettings,
}

impl TrackChangeRenderSettingCommand {
    pub fn new(project: &UProject, track_no: usize, settings: URenderSettings) -> Self {
        let old_settings = project.tracks.get(track_no).map(|t| t.renderer_settings.clone()).unwrap_or_default();
        TrackChangeRenderSettingCommand { track_no, new_settings: settings, old_settings }
    }

    fn apply(&self, project: &mut UProject, settings: &URenderSettings) {
        if let Some(track) = project.tracks.get_mut(self.track_no) {
            track.renderer_settings = settings.clone();
            if !track.singer_found() {
                track.renderer_settings = URenderSettings::default();
            }
            openutau_core::ustx::validate_render_settings(track);
        }
    }
}

impl UCommand for TrackChangeRenderSettingCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, &self.new_settings.clone());
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, &self.old_settings.clone());
    }
    fn validate_options(&self) -> ValidateOptions {
        track_command_options()
    }
    fn description(&self) -> String {
        "Change render setting".into()
    }
}
