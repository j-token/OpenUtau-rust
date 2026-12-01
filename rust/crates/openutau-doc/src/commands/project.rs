use openutau_core::format::ustx::add_default_expressions;
use openutau_core::ustx::{UExpressionDescriptor, UProject, UTempo, UTimeSignature, ValidateOptions};

use crate::command::UCommand;

pub struct BpmCommand {
    pub new_bpm: f64,
    pub old_bpm: f64,
}

impl BpmCommand {
    pub fn new(project: &UProject, bpm: f64) -> Self {
        BpmCommand { new_bpm: bpm.clamp(10.0, 1000.0), old_bpm: project.tempos[0].bpm }
    }
}

impl UCommand for BpmCommand {
    fn execute(&mut self, project: &mut UProject) {
        project.tempos[0].bpm = self.new_bpm;
    }
    fn unexecute(&mut self, project: &mut UProject) {
        project.tempos[0].bpm = self.old_bpm;
    }
    fn description(&self) -> String {
        format!("Change BPM from {} to {}", self.new_bpm, self.old_bpm)
    }
}

/// Inserts one before the first later tempo like the original (validation sorts them afterwards).
fn add_tempo(project: &mut UProject, tick: i32, bpm: f64) {
    let tempo = UTempo::new(tick, bpm);
    match project.tempos.iter().position(|t| t.position > tick) {
        Some(index) => project.tempos.insert(index.saturating_sub(1), tempo),
        None => project.tempos.push(tempo),
    }
}

fn remove_tempo(project: &mut UProject, tick: i32) {
    match project.tempos.iter().position(|t| t.position == tick) {
        Some(index) => {
            project.tempos.remove(index);
        }
        None => log::error!("Cannot remove non-exist tempo change."),
    }
}

/// `AddTempoChangeCommand`, and `DelTempoChangeCommand` when `delete` is set.
pub struct TempoChangeCommand {
    pub tick: i32,
    pub bpm: f64,
    pub delete: bool,
}

impl TempoChangeCommand {
    pub fn add(tick: i32, bpm: f64) -> Self {
        TempoChangeCommand { tick, bpm, delete: false }
    }

    pub fn delete(project: &UProject, tick: i32) -> Self {
        let bpm = project.tempos.iter().find(|t| t.position == tick).map_or(0.0, |t| t.bpm);
        TempoChangeCommand { tick, bpm, delete: true }
    }
}

impl UCommand for TempoChangeCommand {
    fn execute(&mut self, project: &mut UProject) {
        if self.delete {
            remove_tempo(project, self.tick);
        } else {
            add_tempo(project, self.tick, self.bpm);
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if self.delete {
            add_tempo(project, self.tick, self.bpm);
        } else {
            remove_tempo(project, self.tick);
        }
    }
    fn description(&self) -> String {
        let verb = if self.delete { "Del" } else { "Add" };
        format!("{verb} tempo change {} at {}", self.bpm, self.tick)
    }
}

fn add_time_sig(project: &mut UProject, bar: i32, beat_per_bar: i32, beat_unit: i32) {
    let time_sig = UTimeSignature::new(bar, beat_per_bar, beat_unit);
    match project.time_signatures.iter().position(|t| t.bar_position > bar) {
        Some(index) => project.time_signatures.insert(index.saturating_sub(1), time_sig),
        None => project.time_signatures.push(time_sig),
    }
}

fn remove_time_sig(project: &mut UProject, bar: i32) {
    match project.time_signatures.iter().position(|t| t.bar_position == bar) {
        Some(index) => {
            project.time_signatures.remove(index);
        }
        None => log::error!("Cannot remove non-exist time signature change"),
    }
}

/// `AddTimeSigCommand`, and `DelTimeSigCommand` when `delete` is set.
pub struct TimeSigChangeCommand {
    pub bar: i32,
    pub beat_per_bar: i32,
    pub beat_unit: i32,
    pub delete: bool,
}

impl TimeSigChangeCommand {
    pub fn add(bar: i32, beat_per_bar: i32, beat_unit: i32) -> Self {
        TimeSigChangeCommand { bar, beat_per_bar, beat_unit, delete: false }
    }

    pub fn delete(project: &UProject, bar: i32) -> Self {
        let found = project.time_signatures.iter().find(|t| t.bar_position == bar).copied().unwrap_or_default();
        TimeSigChangeCommand { bar, beat_per_bar: found.beat_per_bar, beat_unit: found.beat_unit, delete: true }
    }
}

impl UCommand for TimeSigChangeCommand {
    fn execute(&mut self, project: &mut UProject) {
        if self.delete {
            remove_time_sig(project, self.bar);
        } else {
            add_time_sig(project, self.bar, self.beat_per_bar, self.beat_unit);
        }
    }
    fn unexecute(&mut self, project: &mut UProject) {
        if self.delete {
            add_time_sig(project, self.bar, self.beat_per_bar, self.beat_unit);
        } else {
            remove_time_sig(project, self.bar);
        }
    }
    fn description(&self) -> String {
        let verb = if self.delete { "Del" } else { "Add" };
        format!("{verb} time sig change {}/{} at bar {}", self.beat_per_bar, self.beat_unit, self.bar)
    }
}

pub struct TimeSignatureCommand {
    pub old_beat_per_bar: i32,
    pub old_beat_unit: i32,
    pub new_beat_per_bar: i32,
    pub new_beat_unit: i32,
}

impl TimeSignatureCommand {
    pub fn new(project: &UProject, beat_per_bar: i32, beat_unit: i32) -> Self {
        let first = project.time_signatures[0];
        TimeSignatureCommand {
            old_beat_per_bar: first.beat_per_bar,
            old_beat_unit: first.beat_unit,
            new_beat_per_bar: beat_per_bar,
            new_beat_unit: beat_unit,
        }
    }
}

impl UCommand for TimeSignatureCommand {
    fn execute(&mut self, project: &mut UProject) {
        project.time_signatures[0].beat_per_bar = self.new_beat_per_bar;
        project.time_signatures[0].beat_unit = self.new_beat_unit;
    }
    fn unexecute(&mut self, project: &mut UProject) {
        project.time_signatures[0].beat_per_bar = self.old_beat_per_bar;
        project.time_signatures[0].beat_unit = self.old_beat_unit;
    }
    fn description(&self) -> String {
        format!(
            "Change time signature for {}/{} to {}/{}",
            self.old_beat_per_bar, self.old_beat_unit, self.new_beat_per_bar, self.new_beat_unit
        )
    }
}

pub struct KeyCommand {
    pub old_key: i32,
    pub new_key: i32,
}

impl KeyCommand {
    pub fn new(project: &UProject, key: i32) -> Self {
        KeyCommand { old_key: project.key, new_key: key }
    }
}

impl UCommand for KeyCommand {
    fn execute(&mut self, project: &mut UProject) {
        project.key = self.new_key;
    }
    fn unexecute(&mut self, project: &mut UProject) {
        project.key = self.old_key;
    }
    fn description(&self) -> String {
        format!("Change key from {} to {}", self.old_key, self.new_key)
    }
}

/// Replaces the project's (and optionally one track's) expression descriptors.
/// Note expressions and curves of removed descriptors are kept, as the original's
/// `AfterLoad` keeps an existing descriptor it cannot resolve.
pub struct ConfigureExpressionsCommand {
    old_project_descriptors: Vec<UExpressionDescriptor>,
    new_project_descriptors: Vec<UExpressionDescriptor>,
    track: Option<(usize, Vec<UExpressionDescriptor>, Vec<UExpressionDescriptor>)>,
}

impl ConfigureExpressionsCommand {
    pub fn new(project: &UProject, descriptors: Vec<UExpressionDescriptor>) -> Self {
        ConfigureExpressionsCommand {
            old_project_descriptors: project.expressions.values().cloned().collect(),
            new_project_descriptors: descriptors,
            track: None,
        }
    }

    pub fn with_track(
        project: &UProject,
        project_descriptors: Vec<UExpressionDescriptor>,
        track_no: usize,
        track_descriptors: Vec<UExpressionDescriptor>,
    ) -> Self {
        let old_track = project.tracks.get(track_no).map(|t| t.track_expressions.clone()).unwrap_or_default();
        ConfigureExpressionsCommand {
            old_project_descriptors: project.expressions.values().cloned().collect(),
            new_project_descriptors: project_descriptors,
            track: Some((track_no, old_track, track_descriptors)),
        }
    }

    fn apply(project: &mut UProject, descriptors: &[UExpressionDescriptor]) {
        project.expressions = descriptors.iter().map(|d| (d.abbr.clone(), d.clone())).collect();
    }

    fn after_load_parts(project: &mut UProject) {
        let time_axis = project.time_axis.clone();
        for part in project.parts.iter_mut().filter_map(|p| p.as_voice_mut()) {
            part.duration = part.duration.max(part.min_dur_tick(&time_axis));
        }
    }
}

impl UCommand for ConfigureExpressionsCommand {
    fn execute(&mut self, project: &mut UProject) {
        Self::apply(project, &self.new_project_descriptors);
        add_default_expressions(project);
        if let Some((track_no, _, new)) = &self.track {
            if let Some(track) = project.tracks.get_mut(*track_no) {
                track.track_expressions = new.clone();
            }
        }
        Self::after_load_parts(project);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        Self::apply(project, &self.old_project_descriptors);
        if let Some((track_no, old, _)) = &self.track {
            if let Some(track) = project.tracks.get_mut(*track_no) {
                track.track_expressions = old.clone();
            }
        }
        Self::after_load_parts(project);
    }
    fn validate_options(&self) -> ValidateOptions {
        ValidateOptions { skip_timing: true, ..Default::default() }
    }
    fn description(&self) -> String {
        "Configure expressions".into()
    }
}
