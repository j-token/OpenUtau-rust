//! The document layer around openutau-doc's `DocManager`: loading projects the way
//! `Formats.LoadProject` and `UProject.AfterLoad` do, and the track mix command.

use std::path::{Path, PathBuf};

use openutau_classic::singer_manager::SingerManager;
use openutau_core::api;
use openutau_core::ustx::{MissingSinger, SingerRef, UPart, UProject, UTrack, UWavePart, ValidateOptions};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::commands::{AddPartCommand, AddTrackCommand};
use openutau_doc::{DocManager, PhonemizerPaths, UCommand, Waker};
use openutau_formats::{formats, ImportEnv};

struct AppImportEnv;

impl ImportEnv for AppImportEnv {
    fn find_singer(&self, id: &str) -> Option<SingerRef> {
        SingerManager::inst().get_singer(id)
    }
}

/// Registers the phonemizers this build ships and searches installed singers. The project given
/// on the command line is read before the document manager exists, and needs both.
pub fn register_phonemizers_and_singers() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        openutau_phonemizers::register_builtin_phonemizers();
        openutau_ml::register_all();
        openutau_js::register_all();
        openutau_diffsinger::register_all();
        openutau_vogen::register_all();
        openutau_enunu::register_all();
        // Replaces the builtin SimpleVoicevoxENtoJA factory under the same id, so it comes after
        // the builtin phonemizers.
        openutau_voicevox::register_all();
        SingerManager::inst().initialize();
        // Without it a CLASSIC track keeps no resampler or wavtool and renders silence.
        openutau_core::ustx::set_render_settings_validator(openutau_render::renderers::validate_render_settings);
    });
}

/// Registers phonemizers and singers and starts the phonemizer runner, which calls `waker`
/// whenever `DocManager::pump` has results to apply.
pub fn new_doc_manager(waker: Waker) -> DocManager {
    register_phonemizers_and_singers();
    let mut doc = DocManager::new();
    let path_manager = PathManager::inst();
    let paths = PhonemizerPaths {
        dictionaries_path: path_manager.dictionaries_path(),
        plugin_dir: path_manager.plugins_path(),
    };
    doc.start_phonemizer_runner(paths, Some(waker));
    doc
}

/// `Formats.ReadProject` followed by `UProject.AfterLoad`; any supported format is accepted.
pub fn read_project(files: &[PathBuf]) -> anyhow::Result<UProject> {
    register_phonemizers_and_singers();
    let Some(mut project) = formats::read_project(files, &AppImportEnv)? else {
        anyhow::bail!("Nothing to load");
    };
    openutau_formats::after_load(&mut project);
    attach_singers_and_phonemizers(&mut project.tracks);
    crate::wave::load_wave_parts(&mut project);
    Ok(project)
}

/// `Formats.ReadProjects`: each file read on its own, for importing its tracks.
pub fn read_projects(paths: &[PathBuf]) -> anyhow::Result<Vec<UProject>> {
    register_phonemizers_and_singers();
    formats::read_projects(paths, &AppImportEnv)
}

/// `Formats.ImportTracks`. The original edits the project in place and sends a load
/// notification, so the import cannot be undone and clears the undo history.
pub fn import_tracks(doc: &mut DocManager, loaded_projects: Vec<UProject>, import_tempo: bool) {
    if loaded_projects.is_empty() {
        return;
    }
    let saved = doc.project().saved;
    let mut project = std::mem::replace(doc.project_mut(), openutau_core::format::ustx::create());
    let initial_tracks = project.tracks.len();
    let initial_parts = project.parts.len();
    formats::import_tracks(&mut project, loaded_projects, import_tempo);
    attach_singers_and_phonemizers(&mut project.tracks[initial_tracks..]);
    let time_axis = project.time_axis.clone();
    for wave in project.parts[initial_parts..].iter_mut().filter_map(UPart::as_wave_mut) {
        if let Err(e) = crate::wave::load_wave_part(wave, &time_axis) {
            log::warn!("Failed to load {}: {e}", wave.file_path);
        }
    }
    project.saved = saved;
    doc.load_project(project);
}

/// `MainWindowViewModel.ImportAudio`: the audio on a new track at the start of the project.
pub fn import_audio(doc: &mut DocManager, path: &Path) -> anyhow::Result<()> {
    let mut part = UWavePart::default();
    part.set_file_path(&path.to_string_lossy());
    if let Err(e) = crate::wave::load_wave_part(&mut part, &doc.project().time_axis.clone()) {
        log::error!("Failed to load wave part {}: {e:#}", path.display());
    }
    let track_no = doc.project().tracks.len();
    part.track_no = track_no;
    let mut track = UTrack::new_for(&doc.project().tracks);
    track.track_no = track_no;
    doc.start_undo_group(Some("command.import.audio"), false);
    doc.execute(Box::new(AddTrackCommand::new(track)));
    doc.execute(Box::new(AddPartCommand::new(UPart::Wave(part))));
    doc.end_undo_group();
    Ok(())
}

/// The singer and phonemizer half of `UTrack.AfterLoad`. A phonemizer this build does not
/// have falls back to the default one, as an unknown phonemizer type does in the original.
fn attach_singers_and_phonemizers(tracks: &mut [UTrack]) {
    for track in tracks {
        if track.singer_ref.is_none() {
            if let Some(id) = track.singer.as_deref().filter(|id| !id.is_empty()) {
                let singer = SingerManager::inst().get_singer(id).unwrap_or_else(|| MissingSinger::create(id));
                track.set_singer(Some(singer));
            }
        }
        let factory = track
            .phonemizer
            .as_deref()
            .and_then(api::find_factory)
            .unwrap_or_else(api::default_phonemizer_factory);
        track.phonemizer_id = factory.id.clone();
        track.phonemizer_tag = factory.tag.clone();
    }
}

pub fn has_range_selection(doc: &DocManager) -> bool {
    doc.range_end_tick > doc.range_start_tick
}

/// `MainWindowViewModel.ProjectSaved`.
pub fn project_saved(doc: &DocManager) -> bool {
    !doc.project().file_path.is_empty() && doc.project().saved
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct MixState {
    mute: bool,
    solo: bool,
}

/// Mute and solo of every track. The original writes these fields directly; here they go
/// through the undo history like other track edits.
pub struct TrackMixCommand {
    old: Vec<MixState>,
    new: Vec<MixState>,
    description: &'static str,
}

impl TrackMixCommand {
    fn edit(project: &UProject, description: &'static str, change: impl FnOnce(&mut [MixState])) -> Self {
        let old = mix_states(project);
        let mut new = old.clone();
        change(&mut new);
        TrackMixCommand { old, new, description }
    }

    /// `TrackHeaderViewModel.ToggleMute`.
    pub fn toggle_mute(project: &UProject, track_no: usize) -> Self {
        Self::edit(project, "Toggle track mute", |states| {
            if let Some(state) = states.get_mut(track_no) {
                state.mute = !state.mute;
            }
        })
    }

    /// `MuteOnly`: every other track unmuted, then this one toggled from unmuted.
    pub fn mute_only(project: &UProject, track_no: usize) -> Self {
        Self::edit(project, "Mute only", |states| {
            for (i, state) in states.iter_mut().enumerate() {
                state.mute = i == track_no;
            }
        })
    }

    /// `MuteAllOthers`: every track muted, then this one toggled back.
    pub fn mute_all_others(project: &UProject, track_no: usize) -> Self {
        Self::edit(project, "Mute all others", |states| {
            for (i, state) in states.iter_mut().enumerate() {
                state.mute = i != track_no;
            }
        })
    }

    /// `UnmuteAll`.
    pub fn unmute_all(project: &UProject) -> Self {
        Self::edit(project, "Unmute all", |states| states.iter_mut().for_each(|s| s.mute = false))
    }

    /// `TracksSoloEvent(trackNo, !solo, additionally: false)`: soloing a track unsolos the others.
    pub fn toggle_solo(project: &UProject, track_no: usize) -> Self {
        let solo = !project.tracks.get(track_no).is_some_and(|t| t.solo);
        Self::solo(project, Some(track_no), solo, false)
    }

    /// `SoloAdditionally`: the other solo tracks stay soloed.
    pub fn solo_additionally(project: &UProject, track_no: usize) -> Self {
        let solo = !project.tracks.get(track_no).is_some_and(|t| t.solo);
        Self::solo(project, Some(track_no), solo, true)
    }

    /// `UnsoloAll`: `TracksSoloEvent(-1, false, false)`.
    pub fn unsolo_all(project: &UProject) -> Self {
        Self::solo(project, None, false, false)
    }

    /// The `TracksSoloEvent` handler of `TrackHeaderCanvas`; `None` is track -1, every track.
    fn solo(project: &UProject, track_no: Option<usize>, solo: bool, additionally: bool) -> Self {
        Self::edit(project, "Toggle track solo", |states| {
            for (i, state) in states.iter_mut().enumerate() {
                let is_target = track_no == Some(i);
                if solo {
                    if is_target {
                        state.solo = true;
                    } else if !additionally {
                        state.solo = false;
                    }
                } else if is_target || track_no.is_none() {
                    state.solo = false;
                }
            }
        })
    }

    fn apply(project: &mut UProject, states: &[MixState]) {
        for (track, state) in project.tracks.iter_mut().zip(states) {
            track.mute = state.mute;
            track.solo = state.solo;
        }
        let solo_track_exists = project.tracks.iter().any(|t| t.solo);
        for track in &mut project.tracks {
            track.muted = !track.solo && (track.mute || solo_track_exists);
        }
    }
}

fn mix_states(project: &UProject) -> Vec<MixState> {
    project.tracks.iter().map(|t| MixState { mute: t.mute, solo: t.solo }).collect()
}

impl UCommand for TrackMixCommand {
    fn execute(&mut self, project: &mut UProject) {
        Self::apply(project, &self.new);
    }
    fn unexecute(&mut self, project: &mut UProject) {
        Self::apply(project, &self.old);
    }
    fn validate_options(&self) -> ValidateOptions {
        ValidateOptions { skip_timing: true, skip_phonemizer: true, ..Default::default() }
    }
    fn description(&self) -> String {
        self.description.into()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::format::ustx;
    use openutau_core::ustx::UTrack;

    fn project_with_tracks(count: usize) -> UProject {
        let mut project = ustx::create();
        project.tracks = (0..count).map(|i| UTrack::named(&format!("Track{}", i + 1))).collect();
        project
    }

    #[test]
    fn soloing_a_track_unsolos_the_others_and_mutes_them() {
        let mut project = project_with_tracks(3);
        project.tracks[2].solo = true;

        TrackMixCommand::toggle_solo(&project, 0).execute(&mut project);

        let solos: Vec<bool> = project.tracks.iter().map(|t| t.solo).collect();
        let muted: Vec<bool> = project.tracks.iter().map(|t| t.muted).collect();
        assert_eq!(solos, [true, false, false]);
        assert_eq!(muted, [false, true, true]);
    }

    #[test]
    fn undoing_a_mute_restores_the_previous_state() {
        let mut project = project_with_tracks(2);
        let mut command = TrackMixCommand::toggle_mute(&project, 1);

        command.execute(&mut project);
        assert!(project.tracks[1].mute && project.tracks[1].muted);
        command.unexecute(&mut project);

        assert!(!project.tracks[1].mute && !project.tracks[1].muted);
    }

    #[test]
    fn muting_only_one_track_unmutes_the_others() {
        let mut project = project_with_tracks(3);
        project.tracks[2].mute = true;

        TrackMixCommand::mute_only(&project, 0).execute(&mut project);

        let mutes: Vec<bool> = project.tracks.iter().map(|t| t.mute).collect();
        assert_eq!(mutes, [true, false, false]);
    }

    #[test]
    fn muting_all_others_leaves_the_track_audible() {
        let mut project = project_with_tracks(3);

        TrackMixCommand::mute_all_others(&project, 1).execute(&mut project);

        let mutes: Vec<bool> = project.tracks.iter().map(|t| t.mute).collect();
        assert_eq!(mutes, [true, false, true]);
    }

    #[test]
    fn an_additional_solo_keeps_the_other_solo_tracks() {
        let mut project = project_with_tracks(3);
        project.tracks[2].solo = true;

        TrackMixCommand::solo_additionally(&project, 0).execute(&mut project);

        let solos: Vec<bool> = project.tracks.iter().map(|t| t.solo).collect();
        assert_eq!(solos, [true, false, true]);
    }

    #[test]
    fn unsoloing_all_clears_every_solo() {
        let mut project = project_with_tracks(2);
        project.tracks[0].solo = true;
        project.tracks[1].solo = true;

        TrackMixCommand::unsolo_all(&project).execute(&mut project);

        assert!(project.tracks.iter().all(|t| !t.solo && !t.muted));
    }

    #[test]
    fn unsoloing_the_only_solo_track_unmutes_everything() {
        let mut project = project_with_tracks(2);
        TrackMixCommand::toggle_solo(&project, 0).execute(&mut project);

        TrackMixCommand::toggle_solo(&project, 0).execute(&mut project);

        assert!(project.tracks.iter().all(|t| !t.solo && !t.muted));
    }
}
