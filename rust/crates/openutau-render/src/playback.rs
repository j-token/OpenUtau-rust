//! Playback and export (C# `PlaybackManager.cs`).

use std::path::Path;
use std::sync::Arc;

use openutau_audio::audio::{AudioOutput, PlaybackState};
use openutau_audio::format::write_wav16_from_provider;
use openutau_audio::sample_provider::SampleProvider;
use openutau_audio::signal_chain::{
    metronome_gain, DelayedTone, ExportAdapter, FaderControl, LiveMixFx, MasterAdapter, MasterStatus, MetronomeEngine, MixPlanner,
    PlaybackMix, SignalSource, SineGenerator,
};
use openutau_core::ustx::{PartId, UMixFx, UProject};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use parking_lot::Mutex;

use crate::engine::{decibel_to_volume, RenderEngine};
use crate::renderer::{CancellationToken, RenderEvents};

/// Converts a mono provider's interleaved stereo input to its left channel, for per-track
/// export (`ToMono(1, 0)`).
struct LeftChannel<P: SampleProvider> {
    inner: P,
    scratch: Vec<f32>,
}

impl<P: SampleProvider> SampleProvider for LeftChannel<P> {
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    fn channels(&self) -> usize {
        1
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        self.scratch.resize(buffer.len() * 2, 0.0);
        let read = self.inner.read(&mut self.scratch);
        let frames = read / 2;
        for (i, sample) in buffer.iter_mut().take(frames).enumerate() {
            *sample = self.scratch[i * 2];
        }
        frames
    }
}

#[derive(Default)]
struct Session {
    project: Option<Arc<UProject>>,
    start_ms: f64,
    playing: bool,
    master_status: Option<Arc<MasterStatus>>,
    faders: Vec<(usize, Arc<FaderControl>)>,
    live_fx: Vec<(usize, Arc<LiveMixFx>)>,
}

/// Owns the audio output, the live mix planner and the render passes behind playback.
pub struct PlaybackManager {
    output: Mutex<Box<dyn AudioOutput + Send>>,
    planner: Arc<MixPlanner>,
    events: Arc<dyn RenderEvents>,
    metronome: MetronomeEngine,
    render_cancellation: Mutex<CancellationToken>,
    pre_render_cancellation: Mutex<CancellationToken>,
    session: Arc<Mutex<Session>>,
}

impl PlaybackManager {
    pub fn new(output: Box<dyn AudioOutput + Send>, events: Arc<dyn RenderEvents>) -> Arc<Self> {
        let prefs = preferences::get();
        let metronome = MetronomeEngine::new(
            metronome_gain(prefs.metronome_volume),
            f64::from(prefs.metronome_high_frequency),
            f64::from(prefs.metronome_low_frequency),
        );
        Arc::new(Self {
            output: Mutex::new(output),
            planner: Arc::new(MixPlanner::new()),
            events,
            metronome,
            render_cancellation: Mutex::new(CancellationToken::new()),
            pre_render_cancellation: Mutex::new(CancellationToken::new()),
            session: Arc::default(),
        })
    }

    /// The live planner: pre-render fills it, playback sessions read it.
    pub fn planner(&self) -> &Arc<MixPlanner> {
        &self.planner
    }

    pub fn metronome(&self) -> &MetronomeEngine {
        &self.metronome
    }

    pub fn is_playing(&self) -> bool {
        self.session.lock().playing
    }

    /// Starts playback at `tick`, rendering into the session as it plays. Phrases already in the
    /// planner's cache play at once; the transport holds at a phrase that is not ready yet.
    pub fn play(self: &Arc<Self>, project: Arc<UProject>, tick: i32, end_tick: Option<i32>, track_no: Option<usize>) -> anyhow::Result<()> {
        self.stop_playback();
        let stopper = Arc::downgrade(self);
        let mut engine = RenderEngine::new(project.clone(), self.events.clone()).with_range(tick, end_tick).on_failure(Arc::new(move || {
            if let Some(manager) = stopper.upgrade() {
                manager.stop_playback();
            }
        }));
        if let Some(track_no) = track_no {
            engine = engine.with_track(track_no);
        }
        let mixdown = engine.render_mixdown(&mut self.render_cancellation.lock(), false, true, self.planner.clone());

        let start_ms = project.time_axis.tick_pos_to_ms_pos(tick as f64);
        let end_ms = end_tick.map_or(f64::INFINITY, |t| project.time_axis.tick_pos_to_ms_pos(t as f64));
        let time_axis = Arc::new(project.time_axis.clone());
        self.metronome.start_playback(time_axis, tick);
        let mix = PlaybackMix::new(Box::new(mixdown.mix), Box::new(self.metronome.clone()));
        let mut master = MasterAdapter::new(Box::new(mix), end_ms);
        master.set_position((start_ms * 44100.0 / 1000.0) as i32 * 2);
        {
            let mut session = self.session.lock();
            *session = Session {
                project: Some(project),
                start_ms,
                playing: true,
                master_status: Some(master.status()),
                faders: mixdown.faders,
                live_fx: mixdown.live_fx,
            };
        }
        let mut output = self.output.lock();
        output.init(Box::new(master));
        output.play()
    }

    pub fn pause_playback(&self) -> anyhow::Result<()> {
        self.output.lock().pause()
    }

    pub fn stop_playback(&self) {
        let mut output = self.output.lock();
        if output.playback_state() != PlaybackState::Stopped {
            if let Err(e) = output.stop() {
                log::error!("Failed to stop playback: {e}");
            }
        }
        self.render_cancellation.lock().cancel();
        self.metronome.stop();
        self.session.lock().playing = false;
    }

    /// The playhead tick, and whether the transport is holding for a phrase still rendering.
    /// The UI calls this on its own timer and forwards it to `RenderEvents::set_play_pos_tick`.
    pub fn play_position(&self) -> Option<(i32, bool)> {
        let session = self.session.lock();
        let (project, status) = (session.project.as_ref()?, session.master_status.as_ref()?);
        if !session.playing {
            return None;
        }
        let position = self.output.lock().get_position() as f64;
        let played_ms = (position / 4.0 - status.waited() as f64 / 2.0) * 1000.0 / 44100.0;
        let tick = project.time_axis.ms_pos_to_tick_pos(session.start_ms + played_ms);
        Some((tick, status.is_waiting()))
    }

    pub fn set_track_volume(&self, track_no: usize, db: f64, muted: bool) {
        if let Some((_, fader)) = self.session.lock().faders.iter().find(|f| f.0 == track_no) {
            fader.set_scale(decibel_to_volume(if muted { -24.0 } else { db }));
        }
    }

    pub fn set_track_pan(&self, track_no: usize, pan: f64) {
        if let Some((_, fader)) = self.session.lock().faders.iter().find(|f| f.0 == track_no) {
            fader.set_pan(pan as f32);
        }
    }

    /// Track Polish edits are heard while playing.
    pub fn set_track_mix_fx(&self, track_no: usize, fx: Option<UMixFx>) {
        if let Some((_, live)) = self.session.lock().live_fx.iter().find(|f| f.0 == track_no) {
            live.set(fx);
        }
    }

    /// Debounced background render of the whole project into the live planner.
    pub fn schedule_pre_render(self: &Arc<Self>, project: Arc<UProject>, focus_part: Option<PartId>, focus_tick: Option<i32>) {
        if !preferences::get().pre_render {
            return;
        }
        let stopper = Arc::downgrade(self);
        let engine = RenderEngine::new(project, self.events.clone()).with_focus(focus_part, focus_tick).on_failure(Arc::new(move || {
            if let Some(manager) = stopper.upgrade().filter(|m| m.is_playing()) {
                manager.stop_playback();
            }
        }));
        engine.pre_render_project(&mut self.pre_render_cancellation.lock(), self.planner.clone());
    }

    /// Drops every cached phrase, for project load.
    pub fn clear_cache(&self) {
        self.pre_render_cancellation.lock().cancel();
        self.planner.clear();
    }

    /// Renders the whole mix with each track's Mix-FX into a 16-bit stereo wav.
    pub fn export_mixdown(&self, project: Arc<UProject>, path: &Path) -> anyhow::Result<()> {
        let planner = Arc::new(MixPlanner::new());
        let mut cancellation = CancellationToken::new();
        let mixdown = RenderEngine::new(project, self.events.clone()).render_mixdown(&mut cancellation, true, true, planner);
        let mut adapter = ExportAdapter::new(Box::new(mixdown.mix), 0.0, f64::INFINITY);
        write_wav16_from_provider(path, &mut adapter)?;
        if adapter.failed() {
            anyhow::bail!("Some phrases failed to render; {} is incomplete.", path.display());
        }
        self.events.toast("Main", &format!("Exported to {}", path.display()), "progress.exported", "");
        Ok(())
    }

    /// Renders each unmuted track into its own 16-bit mono wav next to `path`.
    pub fn export_tracks(&self, project: Arc<UProject>, path: &Path) -> anyhow::Result<()> {
        let planner = MixPlanner::new();
        let mut cancellation = CancellationToken::new();
        let mixes = RenderEngine::new(project.clone(), self.events.clone()).render_tracks(&mut cancellation, &planner)?;
        for (track_no, mix) in mixes.into_iter().enumerate() {
            let (Some(mix), Some(track)) = (mix, project.tracks.get(track_no)) else {
                continue;
            };
            if track.muted {
                continue;
            }
            let same_name = project.tracks.iter().filter(|t| t.track_name == track.track_name).count();
            let file = PathManager::inst().get_export_path(path, &track.track_name, track_no as i32, same_name);
            let source: Box<dyn SignalSource> = Box::new(mix);
            let mut mono = LeftChannel { inner: ExportAdapter::new(source, 0.0, f64::INFINITY), scratch: Vec::new() };
            write_wav16_from_provider(&file, &mut mono)?;
            self.events.toast("Main", &format!("Exported to {}", file.display()), "progress.exported", "");
        }
        Ok(())
    }

    /// One second of a 440 Hz tone through the output, to test the device.
    pub fn play_test_sound(&self) -> anyhow::Result<()> {
        self.stop_playback();
        let tone = DelayedTone::new(SineGenerator::new(440.0, 0.5, 10, 10), 0, 44100);
        let mut output = self.output.lock();
        output.init(Box::new(tone));
        output.play()
    }
}
