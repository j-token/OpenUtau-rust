use openutau_core::ustx::{PartId, UPart, UProject, ValidateOptions};

use super::voice_part_mut;
use crate::command::UCommand;

fn part_command_options() -> ValidateOptions {
    ValidateOptions { skip_timing: true, ..Default::default() }
}

fn take_part(project: &mut UProject, part_id: PartId) -> Option<UPart> {
    let index = project.part_index(part_id)?;
    Some(project.parts.remove(index))
}

pub struct AddPartCommand {
    pub part_id: PartId,
    detached: Option<UPart>,
}

impl AddPartCommand {
    pub fn new(part: UPart) -> Self {
        AddPartCommand { part_id: part.id(), detached: Some(part) }
    }
}

impl UCommand for AddPartCommand {
    fn execute(&mut self, project: &mut UProject) {
        if let Some(part) = self.detached.take() {
            project.parts.push(part);
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.detached = take_part(project, self.part_id);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Add part".into()
    }
}

/// Undo appends the part at the end of the part list, as `List.Add` does in the original.
pub struct RemovePartCommand {
    pub part_id: PartId,
    detached: Option<UPart>,
}

impl RemovePartCommand {
    pub fn new(part_id: PartId) -> Self {
        RemovePartCommand { part_id, detached: None }
    }
}

impl UCommand for RemovePartCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.detached = take_part(project, self.part_id);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if let Some(part) = self.detached.take() {
            project.parts.push(part);
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Remove parts".into()
    }
}

pub struct MovePartCommand {
    pub part_id: PartId,
    pub new_pos: i32,
    pub old_pos: i32,
    pub new_track_no: usize,
    pub old_track_no: usize,
}

impl MovePartCommand {
    pub fn new(project: &UProject, part_id: PartId, position: i32, track_no: usize) -> Self {
        let part = project.part(part_id);
        MovePartCommand {
            part_id,
            new_pos: position,
            old_pos: part.map_or(position, UPart::position),
            new_track_no: track_no,
            old_track_no: part.map_or(track_no, UPart::track_no),
        }
    }

    fn apply(&self, project: &mut UProject, position: i32, track_no: usize) {
        if let Some(part) = project.part_mut(self.part_id) {
            part.set_position(position);
            part.set_track_no(track_no);
        }
    }
}

impl UCommand for MovePartCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.new_pos, self.new_track_no);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, self.old_pos, self.old_track_no);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Move parts".into()
    }
}

pub struct ResizeVoicePartCommand {
    pub part_id: PartId,
    pub delta_dur: i32,
    pub from_start: bool,
}

impl ResizeVoicePartCommand {
    pub fn new(part_id: PartId, delta_dur: i32, from_start: bool) -> Self {
        ResizeVoicePartCommand { part_id, delta_dur, from_start }
    }

    fn apply(&self, project: &mut UProject, delta: i32) {
        let Some(part) = voice_part_mut(project, self.part_id) else {
            return;
        };
        part.duration += delta;
        if !self.from_start {
            return;
        }
        part.position -= delta;
        for note in &mut part.notes {
            note.position += delta;
        }
        for curve in &mut part.curves {
            for x in &mut curve.xs {
                *x += delta;
            }
        }
    }
}

impl UCommand for ResizeVoicePartCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.delta_dur);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, -self.delta_dur);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change parts duration".into()
    }
}

pub struct ResizeWavePartCommand {
    pub part_id: PartId,
    pub delta_dur: i32,
    pub from_start: bool,
}

impl ResizeWavePartCommand {
    pub fn new(part_id: PartId, delta_dur: i32, from_start: bool) -> Self {
        ResizeWavePartCommand { part_id, delta_dur, from_start }
    }

    fn apply(&self, project: &mut UProject, delta: i32) {
        let Some(part) = project.part_mut(self.part_id).and_then(UPart::as_wave_mut) else {
            return;
        };
        if self.from_start {
            part.position -= delta;
            part.skip -= delta;
        } else {
            part.trim -= delta;
        }
    }
}

impl UCommand for ResizeWavePartCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.delta_dur);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, -self.delta_dur);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Change parts duration".into()
    }
}

/// `PartFadeInCommand` (`fade_out == false`) and `PartFadeOutCommand`.
pub struct PartFadeCommand {
    pub part_id: PartId,
    pub fade_out: bool,
    fade_tick: i32,
    old_fade: i32,
}

impl PartFadeCommand {
    pub fn new(project: &UProject, part_id: PartId, fade_out: bool, fade_tick: i32) -> Self {
        let old_fade = project
            .part(part_id)
            .and_then(UPart::as_wave)
            .map_or(0, |p| if fade_out { p.fadeout } else { p.fadein });
        PartFadeCommand { part_id, fade_out, fade_tick, old_fade }
    }

    fn apply(&self, project: &mut UProject, value: i32) {
        if let Some(part) = project.part_mut(self.part_id).and_then(UPart::as_wave_mut) {
            if self.fade_out {
                part.fadeout = value;
            } else {
                part.fadein = value;
            }
        }
    }
}

impl UCommand for PartFadeCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.apply(project, self.fade_tick);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.apply(project, self.old_fade);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        if self.fade_out { "Fade out part" } else { "Fade in part" }.into()
    }
}

pub struct RenamePartCommand {
    pub part_id: PartId,
    new_name: String,
    old_name: String,
}

impl RenamePartCommand {
    pub fn new(project: &UProject, part_id: PartId, name: impl Into<String>) -> Self {
        let old_name = project.part(part_id).map(|p| p.name().to_string()).unwrap_or_default();
        RenamePartCommand { part_id, new_name: name.into(), old_name }
    }
}

impl UCommand for RenamePartCommand {
    fn execute(&mut self, project: &mut UProject) {
        if let Some(part) = project.part_mut(self.part_id) {
            part.set_name(self.new_name.clone());
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if let Some(part) = project.part_mut(self.part_id) {
            part.set_name(self.old_name.clone());
        }
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.part_id)
    }
    fn description(&self) -> String {
        "Rename part".into()
    }
}

/// Swaps the part at the old part's index with `new_part`; the replaced part is kept for undo.
pub struct ReplacePartCommand {
    pub index: usize,
    pub old_part_id: PartId,
    pub new_part_id: PartId,
    detached: Option<UPart>,
}

impl ReplacePartCommand {
    /// Returns `None` when `part_id` is not in the project.
    pub fn new(project: &UProject, part_id: PartId, new_part: UPart) -> Option<Self> {
        let index = project.part_index(part_id)?;
        Some(ReplacePartCommand { index, old_part_id: part_id, new_part_id: new_part.id(), detached: Some(new_part) })
    }

    fn swap(&mut self, project: &mut UProject) {
        if let (Some(part), Some(slot)) = (self.detached.as_mut(), project.parts.get_mut(self.index)) {
            std::mem::swap(part, slot);
        }
    }
}

impl UCommand for ReplacePartCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.swap(project);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        self.swap(project);
    }
    fn validate_options(&self) -> ValidateOptions {
        part_command_options()
    }
    fn part_id(&self) -> Option<PartId> {
        Some(self.new_part_id)
    }
    fn description(&self) -> String {
        "Replace part".into()
    }
}
