//! The application side of playback: C# `PlaybackManager` with its document subscription, the
//! transport commands of `PlaybackViewModel`, the play position timer and auto scroll of
//! `MainWindow` and `TracksViewModel`, audio export, and the progress bar of
//! `MainWindowViewModel`.

use std::cell::RefCell;
use std::collections::HashSet;
use std::fs::OpenOptions;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui::Corners;
use openutau_audio::audio::{AudioOutput, AudioOutputDevice, CpalAudioOutput, DummyAudioOutput, PlaybackState as OutputState};
use openutau_audio::format::{open_file as open_sound_file, write_wav16_from_provider, WaveFile};
use openutau_audio::sample_provider::SampleProvider;
use openutau_audio::signal_chain::{
    metronome_gain, DelayedTone, ExportAdapter, FaderControl, LiveMixFx, MasterAdapter, MasterStatus, MetronomeEngine, MixPlanner,
    PcmPlacement, PlaybackMix, SignalSource, SineGenerator,
};
use openutau_core::ustx::{PartId, UMixFx, UProject};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::pre_render_hold::{set_pre_render_gate, PreRenderGate};
use openutau_core::util::preferences;
use openutau_doc::commands::{
    BpmCommand, MovePartCommand, TempoChangeCommand, TimeSigChangeCommand, TimeSignatureCommand, TrackChangeSingerCommand,
};
use openutau_doc::{DocEvent, DocManager, DocSender, Notification, UCommand};
use openutau_render::engine::{decibel_to_volume, RenderEngine};
use openutau_render::{real_curve, CancellationToken, RealCurveUpdate, RenderEvents, RenderFailure};
use parking_lot::Mutex;

use crate::render_status::PhraseBlocks;
use crate::state::{clamp, PlaybackState, TracksViewModel};
use crate::theme::{font_size, line_height, Theme};
use crate::views::paint::{DrawList, Layer, Rect};

/// The interval of the main window's `DispatcherTimer` that calls `UpdatePlayPos`.
pub const UPDATE_INTERVAL: Duration = Duration::from_millis(15);

/// The original's pre-render pass reads the live project 200 ms after it was requested, by when
/// the phonemizer has usually answered the edit. Here the pass gets a snapshot, so the snapshot
/// is taken after the same delay.
const PRE_RENDER_DELAY: Duration = Duration::from_millis(200);

const SAMPLE_RATE: f64 = 44100.0;
const STATUS_ROWS_HEIGHT: f32 = 24.0;
const PROGRESS_BAR_HEIGHT: f32 = 4.0;
const WAITING_FONT_SIZE: f32 = 15.0;

/// A `MessageCustomizableException` the main window shows with `MessageBox.ShowError`. The
/// document notification has no room for the translatable message, so these travel beside it.
#[derive(Clone, Debug, PartialEq)]
pub struct ErrorDialog {
    pub message: String,
    /// `<translate:key>` markers in an English message; the dialog shows `message` when a key
    /// has no translation.
    pub translatable_message: String,
    pub detail: String,
    /// `NoResamplerException` or `NoWavtoolException`: the "no resampler" dialog instead.
    pub missing_tool: bool,
}

impl ErrorDialog {
    /// `MessageBox.ShowError`'s `Translate`.
    pub fn text(&self, try_get: impl Fn(&str) -> Option<&'static str>) -> String {
        if self.translatable_message.trim().is_empty() {
            return self.message.clone();
        }
        let mut text = self.translatable_message.clone();
        let mut rest = self.translatable_message.as_str();
        while let Some(start) = rest.find("<translate:") {
            let after = &rest[start + "<translate:".len()..];
            let Some(end) = after.find('>') else {
                break;
            };
            let key = &after[..end];
            let Some(translated) = try_get(key) else {
                return self.message.clone();
            };
            text = text.replace(&format!("<translate:{key}>"), translated);
            rest = &after[end + 1..];
        }
        text
    }

    /// The expander of `ShowError`: the error, its full text and the version.
    pub fn details(&self, version: &str) -> String {
        format!("{}\n\n{}\n\n\n{version}\n", self.detail.lines().next().unwrap_or(""), self.detail)
    }
}

/// `RealCurvesUpdatedNotification` and `RealCurveCoverageNotification`, which the original's
/// document applies to the part.
enum RealCurveEvent {
    Updated(PartId, Vec<RealCurveUpdate>),
    Coverage(PartId, Vec<(i32, i32)>),
}

/// Forwards what the render pipeline reports to the document as the original's notifications.
struct DocRenderEvents {
    sender: DocSender,
    waveform_revision: AtomicU64,
    error_dialogs: Mutex<Vec<ErrorDialog>>,
    real_curve_events: Mutex<Vec<RealCurveEvent>>,
}

impl DocRenderEvents {
    fn new(sender: DocSender) -> Self {
        DocRenderEvents {
            sender,
            waveform_revision: AtomicU64::new(0),
            error_dialogs: Mutex::new(Vec::new()),
            real_curve_events: Mutex::new(Vec::new()),
        }
    }

    fn progress_text(&self, info: String) {
        self.sender.post(Notification::ProgressBar { progress: 0.0, info });
    }

    /// `ErrorMessageNotification(MessageCustomizableException)`.
    fn error(&self, message: String, translatable_message: String, detail: String) {
        self.post_error(ErrorDialog { message, translatable_message, detail, missing_tool: false });
    }

    fn post_error(&self, dialog: ErrorDialog) {
        self.sender.post(Notification::ErrorMessage { message: dialog.message.clone(), error: Some(dialog.detail.clone()) });
        self.error_dialogs.lock().push(dialog);
    }
}

impl RenderEvents for DocRenderEvents {
    fn progress(&self, progress: f64, info: &str) {
        self.sender.post(Notification::ProgressBar { progress, info: info.to_string() });
    }

    fn rebuild_phrase_blocks(&self, part_id: PartId) {
        self.sender.post(Notification::RebuildPhraseBlocks { part_id });
    }

    fn phrase_render_state(&self, part_id: PartId, start_tick: i32, end_tick: i32, rendered: bool) {
        self.sender.post(Notification::PhraseRenderState { part_id, start_tick, end_tick, rendered });
    }

    fn part_rendered(&self, part_id: PartId) {
        self.sender.post(Notification::PartRendered { part_id });
    }

    fn real_curves_updated(&self, part_id: PartId, updates: &[RealCurveUpdate]) {
        self.real_curve_events.lock().push(RealCurveEvent::Updated(part_id, updates.to_vec()));
    }

    fn real_curve_coverage(&self, part_id: PartId, ranges: &[(i32, i32)]) {
        self.real_curve_events.lock().push(RealCurveEvent::Coverage(part_id, ranges.to_vec()));
    }

    fn waveform_ready(&self) {
        self.waveform_revision.fetch_add(1, Ordering::Relaxed);
    }

    fn error(&self, failure: &RenderFailure) {
        self.post_error(ErrorDialog {
            message: failure.message.clone(),
            translatable_message: failure.translatable_message.clone(),
            detail: failure.detail.clone(),
            missing_tool: failure.missing_tool,
        });
    }

    fn toast(&self, window_type: &str, message: &str, translation_key: &str, detail: &str) {
        let mut toast = Notification::toast(window_type, message, translation_key);
        if let Notification::Toast { error, .. } = &mut toast {
            *error = (!detail.is_empty()).then(|| detail.to_string());
        }
        self.sender.post(toast);
    }
}

impl PreRenderGate for PlaybackManager {
    fn hold(&self) {
        self.hold_pre_render();
    }

    fn release(&self) {
        self.release_pre_render();
    }
}

/// What a started playback reads back: `masterMix` and `playbackMix` of the original.
struct Session {
    master: Arc<MasterStatus>,
    master_exhausted: Arc<AtomicBool>,
    faders: Vec<(usize, Arc<FaderControl>)>,
    live_fx: Vec<(usize, Arc<LiveMixFx>)>,
}

struct Transport {
    start_ms: f64,
    starting_to_play: bool,
    playing_master: bool,
    loop_playback: bool,
    /// The range captured when playback started. Its end stops playback even without looping.
    playback_range_start_tick: i32,
    playback_range_end_tick: i32,
    /// Where the current playback ends, -1 when unbounded.
    playback_end_tick: i32,
    loop_project_on_playback_end: bool,
    session: Option<Session>,
    /// Bumped by stop and pause, so a render that finishes afterwards does not start playing.
    generation: u64,
    pre_render_focus_part: Option<PartId>,
    pre_render_focus_tick: i32,
    pre_render_deferred: bool,
    pre_render_due: Option<Instant>,
    /// `HoldPreRender` tokens not yet released.
    pre_render_holders: u32,
    /// Whether a playback or pre-render pass ever ran: the original's `renderCancellation` is
    /// null until then, and a hold has no pass to cancel and replace.
    render_lane_started: bool,
}

impl Default for Transport {
    fn default() -> Self {
        Transport {
            start_ms: 0.0,
            starting_to_play: false,
            playing_master: false,
            loop_playback: false,
            playback_range_start_tick: 0,
            playback_range_end_tick: -1,
            playback_end_tick: -1,
            loop_project_on_playback_end: false,
            session: None,
            generation: 0,
            pre_render_focus_part: None,
            pre_render_focus_tick: -1,
            pre_render_deferred: false,
            pre_render_due: None,
            pre_render_holders: 0,
            render_lane_started: false,
        }
    }
}

/// C# `PlaybackManager`. Locks are always taken in the order transport, output.
pub struct PlaybackManager {
    output: Mutex<Box<dyn AudioOutput + Send>>,
    planner: Arc<MixPlanner>,
    metronome: MetronomeEngine,
    events: Arc<DocRenderEvents>,
    /// Playback and pre-render share one lane: a newer pass takes over from the older one.
    render_cancellation: Mutex<CancellationToken>,
    /// Exports share one: a new export, or loading a project, cancels the running one.
    export_cancellation: Mutex<CancellationToken>,
    transport: Mutex<Transport>,
}

fn log_error(context: &str, result: anyhow::Result<()>) {
    if let Err(e) = result {
        log::error!("{context}: {e:#}");
    }
}

/// The system default device when `UseSystemDefaultAudioDevice`, otherwise the playback device of
/// the preferences or the first that opens; a silent output when no device opens (the original
/// keeps its dummy output then).
fn open_output() -> Box<dyn AudioOutput + Send> {
    let (use_system_default, device, device_number) = {
        let prefs = preferences::get();
        (prefs.use_system_default_audio_device, prefs.playback_device.clone(), prefs.playback_device_number)
    };
    match CpalAudioOutput::new(use_system_default, Some(&device), device_number) {
        Ok(output) => {
            remember_selected_device(&output);
            Box::new(output)
        }
        Err(e) => {
            log::error!("Failed to init audio output: {e:#}");
            Box::new(DummyAudioOutput::default())
        }
    }
}

/// The end of `SelectDevice`: the opened device becomes the playback device preference when it
/// is another one. The system default device is not listed, so it is never stored.
fn remember_selected_device(output: &dyn AudioOutput) {
    let device_number = output.device_number();
    let Some(device) = output.get_output_devices().into_iter().find(|d| d.device_number == device_number) else {
        return;
    };
    if preferences::get().playback_device == device.id {
        return;
    }
    {
        let mut prefs = preferences::get_mut();
        prefs.playback_device = device.id;
        prefs.playback_device_number = device_number;
    }
    preferences::save();
}

/// NAudio's `SignalGenerator(44100, 1)` taken for one second: a full-scale 440 Hz sine, mono.
#[derive(Default)]
struct TestTone {
    position: usize,
}

impl TestTone {
    const FREQUENCY: f64 = 440.0;
    const LENGTH: usize = SAMPLE_RATE as usize;
}

impl SampleProvider for TestTone {
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE as u32
    }

    fn channels(&self) -> usize {
        1
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        let count = buffer.len().min(Self::LENGTH - self.position);
        let step = 2.0 * std::f64::consts::PI * Self::FREQUENCY / SAMPLE_RATE;
        for (i, sample) in buffer[..count].iter_mut().enumerate() {
            *sample = ((self.position + i) as f64 * step).sin() as f32;
        }
        self.position += count;
        count
    }
}

/// `PlayMetronomeClick`'s mix: 120 ms of the high tone, and of the low one 300 ms later. The mix
/// reads fully, so the output keeps playing silence afterwards.
struct MetronomePreview {
    tones: [DelayedTone; 2],
    scratch: Vec<f32>,
}

impl MetronomePreview {
    fn new(gain: f32, high_frequency: f64, low_frequency: f64) -> Self {
        let frames_of = |ms: f64| (ms / 1000.0 * SAMPLE_RATE) as usize;
        let tone = |frequency: f64, delay_ms: f64| DelayedTone::new(SineGenerator::new(frequency, gain, 5, 80), frames_of(delay_ms), frames_of(120.0));
        MetronomePreview { tones: [tone(high_frequency, 0.0), tone(low_frequency, 300.0)], scratch: Vec::new() }
    }
}

impl SampleProvider for MetronomePreview {
    fn sample_rate(&self) -> u32 {
        SAMPLE_RATE as u32
    }

    fn channels(&self) -> usize {
        2
    }

    fn read(&mut self, buffer: &mut [f32]) -> usize {
        buffer.fill(0.0);
        self.scratch.resize(buffer.len(), 0.0);
        for tone in &mut self.tones {
            let count = tone.read(&mut self.scratch);
            for (out, sample) in buffer.iter_mut().zip(&self.scratch[..count]) {
                *out += sample;
            }
        }
        buffer.len()
    }
}

/// `PlaybackManager.toneGenerator`: the piano keys' tones, mixed by the editing mix.
static TONE_GENERATOR: std::sync::LazyLock<openutau_audio::signal_chain::SharedToneGenerator> =
    std::sync::LazyLock::new(Default::default);

fn end_tick_option(end_tick: i32) -> Option<i32> {
    (end_tick != -1).then_some(end_tick)
}

impl PlaybackManager {
    pub fn new(sender: DocSender) -> Arc<Self> {
        Self::with_output(open_output(), sender)
    }

    fn with_output(output: Box<dyn AudioOutput + Send>, sender: DocSender) -> Arc<Self> {
        let cache_path = &openutau_core::util::path_manager::PathManager::inst().cache_path;
        if let Err(error) = std::fs::create_dir_all(cache_path) {
            log::error!("Failed to create {}: {error}", cache_path.display());
        }
        let prefs = preferences::get();
        let metronome = MetronomeEngine::new(
            metronome_gain(prefs.metronome_volume),
            f64::from(prefs.metronome_high_frequency),
            f64::from(prefs.metronome_low_frequency),
        );
        metronome.set_enabled(prefs.metronome, None, -1);
        Arc::new(PlaybackManager {
            output: Mutex::new(output),
            planner: Arc::new(MixPlanner::new()),
            metronome,
            events: Arc::new(DocRenderEvents::new(sender)),
            render_cancellation: Mutex::new(CancellationToken::new()),
            export_cancellation: Mutex::new(CancellationToken::new()),
            transport: Mutex::new(Transport::default()),
        })
    }

    /// `PlayingMaster`.
    pub fn is_playing(&self) -> bool {
        self.transport.lock().playing_master
    }

    fn output_active(&self) -> bool {
        self.output.lock().playback_state() == OutputState::Playing
    }

    fn starting_to_play(&self) -> bool {
        self.transport.lock().starting_to_play
    }

    fn start_tick(&self, project: &UProject) -> i32 {
        project.time_axis.ms_pos_to_tick_pos(self.transport.lock().start_ms)
    }

    pub fn loop_playback(&self) -> bool {
        self.transport.lock().loop_playback
    }

    pub fn set_loop_playback(&self, value: bool) {
        self.transport.lock().loop_playback = value;
    }

    pub fn metronome(&self) -> bool {
        self.metronome.enabled()
    }

    pub fn set_metronome(&self, value: bool, project: &UProject, play_pos_tick: i32) {
        if self.metronome.enabled() == value {
            return;
        }
        preferences::get_mut().metronome = value;
        preferences::save();
        let playing = self.is_playing();
        let time_axis = playing.then(|| Arc::new(project.time_axis.clone()));
        self.metronome.set_enabled(value, time_axis, if playing { play_pos_tick } else { -1 });
    }

    /// `AudioOutput.GetOutputDevices`: empty when the system default device is used.
    pub fn output_devices(&self) -> Vec<AudioOutputDevice> {
        self.output.lock().get_output_devices()
    }

    /// `AudioOutput.DeviceNumber`, the entry of [`Self::output_devices`] in use.
    pub fn device_number(&self) -> i32 {
        self.output.lock().device_number()
    }

    /// `AudioOutput.SelectDevice` of the Windows (NAudio) output: ignored while the system default
    /// device is used, otherwise the preference is saved before the device is opened.
    pub fn select_device(&self, device: &AudioOutputDevice) -> anyhow::Result<()> {
        if preferences::get().use_system_default_audio_device {
            return Ok(());
        }
        {
            let mut prefs = preferences::get_mut();
            prefs.playback_device = device.id.clone();
            prefs.playback_device_number = device.device_number;
        }
        preferences::save();
        self.output.lock().select_device(&device.id, device.device_number)
    }

    /// `PlayTestSound`.
    pub fn play_test_sound(&self) {
        self.play_preview(Box::new(TestTone::default()));
    }

    /// `PlayMetronomeClick`, with the metronome preferences as they are now.
    pub fn play_metronome_click(&self) {
        let preview = {
            let prefs = preferences::get();
            MetronomePreview::new(
                metronome_gain(prefs.metronome_volume),
                f64::from(prefs.metronome_high_frequency),
                f64::from(prefs.metronome_low_frequency),
            )
        };
        self.play_preview(Box::new(preview));
    }

    /// `PlayFile`: plays a sound file in place of the master mix. A file that does not open is
    /// logged, and whatever played is still stopped.
    pub fn play_file(&self, path: &Path) {
        let source = open_sound_file(path).and_then(WaveFile::into_provider);
        let mut transport = self.transport.lock();
        transport.session = None;
        transport.playing_master = false;
        let mut output = self.output.lock();
        if output.playback_state() == OutputState::Playing {
            log_error("Failed to stop playback", output.stop());
        }
        match source {
            Ok(source) => {
                output.init(Box::new(source));
                log_error("Failed to start playback", output.play());
            }
            Err(e) => log::error!("Failed to load sample {}: {e:#}", path.display()),
        }
    }

    /// Drops the master mix and plays `source` in its place.
    fn play_preview(&self, source: Box<dyn SampleProvider>) {
        let mut transport = self.transport.lock();
        transport.session = None;
        transport.playing_master = false;
        let mut output = self.output.lock();
        log_error("Failed to stop playback", output.stop());
        output.init(source);
        log_error("Failed to start playback", output.play());
    }

    /// `-1` arguments mean the play position, the range selection or the project end, and all tracks.
    pub fn play_or_pause(self: &Arc<Self>, doc: &DocManager, tick: i32, end_tick: i32, track_no: i32) {
        if self.is_playing() {
            self.pause_playback();
            return;
        }
        let (range_start, range_end) = (doc.range_start_tick, doc.range_end_tick);
        let play_pos = doc.play_pos_tick;
        if end_tick == -1 && range_end > range_start {
            {
                let mut transport = self.transport.lock();
                transport.playback_range_start_tick = range_start;
                transport.playback_range_end_tick = range_end;
                transport.loop_project_on_playback_end = false;
            }
            let play_pos_in_range = play_pos >= range_start && play_pos < range_end;
            let start = match tick {
                -1 if play_pos_in_range => play_pos,
                -1 => range_start,
                tick => tick,
            };
            self.play(doc.project(), play_pos, start, range_end, track_no);
        } else {
            {
                let mut transport = self.transport.lock();
                transport.playback_range_end_tick = -1;
                // Explicit bounds are one-shot previews; they must not loop the project.
                transport.loop_project_on_playback_end = end_tick == -1;
            }
            let start = if tick == -1 { play_pos } else { tick };
            self.play(doc.project(), play_pos, start, end_tick, track_no);
        }
    }

    fn play(self: &Arc<Self>, project: &UProject, play_pos_tick: i32, tick: i32, end_tick: i32, track_no: i32) {
        {
            let mut transport = self.transport.lock();
            transport.playback_end_tick = if end_tick == -1 { project.end_tick() } else { end_tick };
            let mut output = self.output.lock();
            // A pause before the session started has nothing to resume.
            if output.playback_state() == OutputState::Paused && transport.session.is_some() {
                transport.playing_master = true;
                self.metronome.start_playback(Arc::new(project.time_axis.clone()), play_pos_tick);
                log_error("Failed to resume playback", output.play());
                return;
            }
            log_error("Failed to stop playback", output.stop());
            transport.starting_to_play = true;
            transport.playing_master = true;
        }
        self.render(Arc::new(project.clone()), tick, end_tick, track_no);
    }

    /// Renders on a background thread, as the original's `Task.Run`, and starts playing there.
    fn render(self: &Arc<Self>, project: Arc<UProject>, tick: i32, end_tick: i32, track_no: i32) {
        let generation = self.transport.lock().generation;
        let manager = self.clone();
        std::thread::Builder::new()
            .name("playback-start".into())
            .spawn(move || manager.render_and_start(project, tick, end_tick, track_no, generation))
            .expect("spawn playback start");
    }

    fn render_and_start(self: &Arc<Self>, project: Arc<UProject>, tick: i32, end_tick: i32, track_no: i32, generation: u64) {
        self.events.waveform_ready();
        let stopper = Arc::downgrade(self);
        let mut engine = RenderEngine::new(project.clone(), self.events.clone())
            .with_range(tick, end_tick_option(end_tick))
            .on_failure(Arc::new(move || {
                if let Some(manager) = stopper.upgrade() {
                    manager.stop_playback();
                }
            }));
        if let Ok(track_no) = usize::try_from(track_no) {
            engine = engine.with_track(track_no);
        }
        self.transport.lock().render_lane_started = true;
        let mixdown = engine.render_mixdown(&mut self.render_cancellation.lock(), false, true, self.planner.clone());

        let playback_mix = PlaybackMix::new(Box::new(mixdown.mix), Box::new(self.metronome.clone()));
        let master_exhausted = playback_mix.master_exhausted();
        let mut adapter = MasterAdapter::new(Box::new(playback_mix), f64::INFINITY);
        // Loop playback must not stall the clock on a pending phrase.
        adapter.hold_when_unready = !self.loop_playback();
        let start_ms = project.time_axis.tick_pos_to_ms_pos(tick as f64);
        adapter.set_position((start_ms * SAMPLE_RATE / 1000.0) as i32 * 2);
        let session = Session { master: adapter.status(), master_exhausted, faders: mixdown.faders, live_fx: mixdown.live_fx };
        self.start_playback(&project, start_ms, adapter, session, generation);
        self.events.waveform_ready();
    }

    fn start_playback(&self, project: &UProject, start_ms: f64, adapter: MasterAdapter, session: Session, generation: u64) {
        let mut transport = self.transport.lock();
        if transport.generation != generation {
            return;
        }
        transport.start_ms = start_ms;
        transport.session = Some(session);
        let start_tick = project.time_axis.ms_pos_to_tick_pos(start_ms);
        self.metronome.start_playback(Arc::new(project.time_axis.clone()), start_tick);
        log::info!("StartPlayback at {start_ms} ms");
        let mut output = self.output.lock();
        log_error("Failed to stop playback", output.stop());
        output.init(Box::new(adapter));
        log_error("Failed to start playback", output.play());
        // Cleared only once playing; until then `update_play_pos` would take the stopped output
        // for the end of this playback.
        transport.starting_to_play = false;
    }

    pub fn stop_playback(&self) {
        let mut transport = self.transport.lock();
        log_error("Failed to stop playback", self.output.lock().stop());
        transport.starting_to_play = false;
        transport.session = None;
        transport.playing_master = false;
        self.metronome.stop();
        transport.playback_range_end_tick = -1;
        transport.playback_end_tick = -1;
        transport.loop_project_on_playback_end = false;
        transport.generation += 1;
        Self::run_deferred_pre_render(&mut transport);
    }

    pub fn pause_playback(&self) {
        let mut transport = self.transport.lock();
        log_error("Failed to pause playback", self.output.lock().pause());
        transport.starting_to_play = false;
        transport.playing_master = false;
        self.metronome.stop();
        transport.playback_range_end_tick = -1;
        transport.loop_project_on_playback_end = false;
        transport.generation += 1;
    }

    /// `UpdatePlayPos`: the notification to execute, if any.
    pub fn update_play_pos(self: &Arc<Self>, doc: &DocManager) -> Option<Notification> {
        let stop_requested = self.output.lock().take_stop_request();
        if stop_requested {
            self.stop_playback();
            return None;
        }
        let has_playback_range = {
            let transport = self.transport.lock();
            let mut output = self.output.lock();
            let state = output.playback_state();
            match &transport.session {
                Some(session) if state == OutputState::Playing && transport.playing_master => {
                    // Integer divisions as in the original: bytes of 16-bit stereo to frames.
                    let frames = output.get_position() / 4 - i64::from(session.master.waited() / 2);
                    let ms = frames as f64 * 1000.0 / SAMPLE_RATE;
                    let tick = doc.project().time_axis.ms_pos_to_tick_pos(transport.start_ms + ms);
                    let range_end = transport.playback_range_end_tick;
                    let end = transport.playback_end_tick;
                    if range_end > 0 && tick >= range_end {
                        true
                    } else if range_end <= 0 && end > 0 && tick >= end && session.master_exhausted.load(Ordering::Relaxed) {
                        false
                    } else {
                        let waiting_rendering = session.master.is_waiting();
                        return Some(Notification::SetPlayPosTick { play_pos_tick: tick, waiting_rendering, pause: false });
                    }
                }
                _ if state == OutputState::Stopped && transport.playing_master && !transport.starting_to_play => {
                    transport.playback_range_end_tick > 0
                }
                _ => return None,
            }
        };
        self.handle_playback_boundary(doc, has_playback_range)
    }

    fn handle_playback_boundary(self: &Arc<Self>, doc: &DocManager, has_playback_range: bool) -> Option<Notification> {
        let (loop_playback, range_start, range_end, loop_project) = {
            let transport = self.transport.lock();
            (
                transport.loop_playback,
                transport.playback_range_start_tick,
                transport.playback_range_end_tick,
                transport.loop_project_on_playback_end,
            )
        };
        if loop_playback {
            if has_playback_range {
                self.play(doc.project(), doc.play_pos_tick, range_start, range_end, -1);
                return None;
            }
            if loop_project && doc.project().end_tick() > 0 {
                self.play(doc.project(), doc.play_pos_tick, 0, -1, -1);
                return None;
            }
        }
        self.stop_playback();
        has_playback_range.then_some(Notification::SetPlayPosTick { play_pos_tick: range_end, waiting_rendering: false, pause: false })
    }

    fn set_track_volume(&self, track_no: usize, volume: f64) {
        if let Some(session) = &self.transport.lock().session {
            if let Some((_, fader)) = session.faders.iter().find(|(no, _)| *no == track_no) {
                fader.set_scale(decibel_to_volume(volume));
            }
        }
    }

    fn set_track_pan(&self, track_no: usize, pan: f64) {
        if let Some(session) = &self.transport.lock().session {
            if let Some((_, fader)) = session.faders.iter().find(|(no, _)| *no == track_no) {
                fader.set_pan(pan as f32);
            }
        }
    }

    fn set_track_mix_fx(&self, track_no: usize, fx: Option<UMixFx>) {
        if let Some(session) = &self.transport.lock().session {
            if let Some((_, live)) = session.live_fx.iter().find(|(no, _)| *no == track_no) {
                live.set(fx);
            }
        }
    }

    fn update_metronome_schedule(&self, project: &UProject, play_pos_tick: i32) {
        if self.is_playing() && self.metronome.enabled() {
            self.metronome.update_schedule(Arc::new(project.time_axis.clone()), play_pos_tick);
        }
    }

    fn on_project_loaded(&self) {
        self.stop_playback();
        self.render_cancellation.lock().cancel();
        self.export_cancellation.lock().cancel();
        // Part ids of the new project can repeat the old ones.
        self.events.real_curve_events.lock().clear();
        self.planner.clear();
        self.events.waveform_ready();
        let mut transport = self.transport.lock();
        transport.pre_render_focus_part = None;
        transport.pre_render_focus_tick = -1;
    }

    fn set_pre_render_focus(&self, part: Option<PartId>, tick: Option<i32>) {
        let mut transport = self.transport.lock();
        if part.is_some() {
            transport.pre_render_focus_part = part;
        }
        if let Some(tick) = tick {
            transport.pre_render_focus_tick = tick;
        }
    }

    /// `SchedulePreRender` installs the new pass's token at once, which cancels the pass in flight;
    /// only its start waits [`PRE_RENDER_DELAY`]. A paused session keeps its pass.
    fn request_pre_render(&self) {
        if !preferences::get().pre_render {
            return;
        }
        let mut transport = self.transport.lock();
        if transport.pre_render_holders > 0 {
            transport.pre_render_deferred = true;
            return;
        }
        let paused_session = !transport.playing_master && transport.session.is_some();
        if !paused_session {
            self.render_cancellation.lock().cancel();
        }
        transport.pre_render_due = Some(Instant::now() + PRE_RENDER_DELAY);
    }

    /// `HoldPreRender`: cancels the pass in flight, which is owed a replacement on release. A
    /// paused session keeps its own pass.
    fn hold_pre_render(&self) {
        let mut transport = self.transport.lock();
        transport.pre_render_holders += 1;
        if !transport.playing_master && transport.session.is_none() && transport.render_lane_started {
            transport.pre_render_deferred = true;
            self.render_cancellation.lock().cancel();
        }
    }

    fn release_pre_render(&self) {
        let mut transport = self.transport.lock();
        transport.pre_render_holders = transport.pre_render_holders.saturating_sub(1);
        Self::run_deferred_pre_render(&mut transport);
    }

    /// Starts the pass a hold or a paused playback left owed, once nothing protects it.
    fn run_deferred_pre_render(transport: &mut Transport) {
        if transport.pre_render_holders > 0 || !transport.pre_render_deferred || transport.session.is_some() {
            return;
        }
        transport.pre_render_deferred = false;
        if preferences::get().pre_render {
            transport.pre_render_due = Some(Instant::now() + PRE_RENDER_DELAY);
        }
    }

    fn take_due_pre_render(&self, now: Instant) -> bool {
        let mut transport = self.transport.lock();
        match transport.pre_render_due {
            Some(due) if due <= now => {
                transport.pre_render_due = None;
                true
            }
            _ => false,
        }
    }

    /// `SchedulePreRender`.
    fn schedule_pre_render(&self, project: &UProject, play_pos_tick: i32) {
        let snapshot = Arc::new(project.clone());
        let mut transport = self.transport.lock();
        // A paused session is still filling slots whose hashes a new pass would not match.
        if transport.pre_render_holders > 0 || (!transport.playing_master && transport.session.is_some()) {
            transport.pre_render_deferred = true;
            return;
        }
        log::info!("SchedulePreRender");
        transport.render_lane_started = true;
        // While playing, this pass takes over from the playback pass, so it renders from the playhead.
        let (focus_part, focus_tick) = if transport.playing_master {
            (None, play_pos_tick)
        } else {
            (transport.pre_render_focus_part, transport.pre_render_focus_tick)
        };
        let engine = RenderEngine::new(snapshot, self.events.clone()).with_focus(focus_part, (focus_tick >= 0).then_some(focus_tick));
        // The delay already passed before the snapshot was taken.
        engine.pre_render_project_after(&mut self.render_cancellation.lock(), self.planner.clone(), Duration::ZERO);
    }

    /// `OnMenuClearCache`'s background task with `PathManager.ClearCache`.
    fn clear_cache(self: &Arc<Self>, clearing_text: String, cleared_text: String) {
        let manager = self.clone();
        std::thread::Builder::new()
            .name("clear-cache".into())
            .spawn(move || {
                manager.events.progress_text(clearing_text);
                PathManager::inst().clear_cache();
                manager.stop_playback();
                manager.planner.clear();
                manager.events.waveform_ready();
                manager.events.progress_text(cleared_text);
            })
            .expect("spawn clear cache");
    }

    /// `RenderMixdown`: the whole mix as a 16-bit stereo wav, on a background thread.
    pub fn export_mixdown(self: &Arc<Self>, project: Arc<UProject>, path: PathBuf, start_tick: i32, end_tick: i32) {
        let manager = self.clone();
        std::thread::Builder::new()
            .name("export-mixdown".into())
            .spawn(move || {
                if let Err(failure) = manager.write_mixdown(project, &path, start_tick, end_tick) {
                    manager.report_export_failure(failure);
                }
            })
            .expect("spawn export");
    }

    /// `RenderToFiles`: each unmuted track as a 16-bit mono wav named after `path`.
    pub fn export_tracks(self: &Arc<Self>, project: Arc<UProject>, path: PathBuf, start_tick: i32, end_tick: i32) {
        let manager = self.clone();
        std::thread::Builder::new()
            .name("export-tracks".into())
            .spawn(move || {
                if let Err(failure) = manager.write_tracks(project, &path, start_tick, end_tick) {
                    manager.report_export_failure(failure);
                }
            })
            .expect("spawn export");
    }

    /// Cancels the running export and installs a token for the next one, as `ref exportCancellation`
    /// does. The lock is released before rendering, so loading a project can cancel it.
    fn renew_export_cancellation(&self) -> CancellationToken {
        let mut cancellation = self.export_cancellation.lock();
        cancellation.cancel();
        *cancellation = CancellationToken::new();
        cancellation.clone()
    }

    fn write_mixdown(&self, project: Arc<UProject>, path: &Path, start_tick: i32, end_tick: i32) -> Result<(), ExportFailure> {
        let (start_ms, end_ms) = export_range_ms(&project, start_tick, end_tick);
        let engine = RenderEngine::new(project, self.events.clone()).with_range(start_tick, end_tick_option(end_tick));
        // A throwaway planner: the export must not clobber a live playback session.
        let planner = Arc::new(MixPlanner::new());
        let mixdown = engine.render_mixdown_with_token(self.renew_export_cancellation(), true, true, planner);
        self.events.progress_text(format!("Exporting to {}.", path.display()));

        let io_failure = |error: anyhow::Error| ExportFailure::Io { file: path.to_path_buf(), error };
        check_file_writable(path).map_err(|e| io_failure(e.into()))?;
        let mut adapter = ExportAdapter::new(Box::new(mixdown.mix), start_ms, end_ms);
        write_wav16_from_provider(path, &mut adapter).map_err(io_failure)?;
        if adapter.failed() {
            let error = anyhow::anyhow!("Some phrases failed to render; {} is incomplete.", path.display());
            return Err(ExportFailure::Render { file: Some(path.to_path_buf()), error });
        }
        self.events.progress_text(format!("Exported to {}.", path.display()));
        Ok(())
    }

    fn write_tracks(&self, project: Arc<UProject>, path: &Path, start_tick: i32, end_tick: i32) -> Result<(), ExportFailure> {
        let (start_ms, end_ms) = export_range_ms(&project, start_tick, end_tick);
        let engine = RenderEngine::new(project.clone(), self.events.clone()).with_range(start_tick, end_tick_option(end_tick));
        let planner = MixPlanner::new();
        let track_mixes = engine
            .render_tracks_with_token(self.renew_export_cancellation(), &planner)
            .map_err(|error| ExportFailure::Render { file: None, error })?;
        for (track_no, mix) in track_mixes.into_iter().enumerate() {
            let (Some(mix), Some(track)) = (mix, project.tracks.get(track_no)) else {
                continue;
            };
            if track.muted {
                continue;
            }
            let same_name = project.tracks.iter().filter(|t| t.track_name == track.track_name).count();
            let file = PathManager::inst().get_export_path(path, &track.track_name, track_no as i32, same_name);
            self.events.progress_text(format!("Exporting to {}.", file.display()));

            let io_failure = |error: anyhow::Error| ExportFailure::Io { file: file.clone(), error };
            check_file_writable(&file).map_err(|e| io_failure(e.into()))?;
            let source: Box<dyn SignalSource> = Box::new(mix);
            let mut mono = LeftChannel { inner: ExportAdapter::new(source, start_ms, end_ms), scratch: Vec::new() };
            write_wav16_from_provider(&file, &mut mono).map_err(io_failure)?;
            if mono.inner.failed() {
                let error = anyhow::anyhow!("All sources must be ready when exporting.");
                return Err(ExportFailure::Render { file: None, error });
            }
            self.events.progress_text(format!("Exported to {}.", file.display()));
        }
        Ok(())
    }

    fn report_export_failure(&self, failure: ExportFailure) {
        match failure {
            ExportFailure::Io { file, error } => {
                log::error!("Failed to export {}: {error:#}", file.display());
                let translatable = format!("<translate:errors.failed.export>: {}", file.display());
                self.events.error(format!("Failed to export {}.", file.display()), translatable, format!("{error:#}"));
                self.events.progress_text(format!("Failed to export {}.", file.display()));
            }
            ExportFailure::Render { file, error } => {
                log::error!("Failed to render: {error:#}");
                let translatable = match file {
                    Some(file) => format!("<translate:errors.failed.render>: {}", file.display()),
                    None => "<translate:errors.failed.render>".to_string(),
                };
                self.events.error("Failed to render.".to_string(), translatable, format!("{error:#}"));
                self.events.progress_text("Failed to render.".to_string());
            }
        }
    }
}

enum ExportFailure {
    Io { file: PathBuf, error: anyhow::Error },
    Render { file: Option<PathBuf>, error: anyhow::Error },
}

fn export_range_ms(project: &UProject, start_tick: i32, end_tick: i32) -> (f64, f64) {
    if end_tick == -1 {
        return (0.0, f64::INFINITY);
    }
    let axis = &project.time_axis;
    (axis.tick_pos_to_ms_pos(start_tick as f64), axis.tick_pos_to_ms_pos(end_tick as f64))
}

/// `CheckFileWritable`: an existing file that another program holds open fails here, before rendering is wasted.
fn check_file_writable(path: &Path) -> std::io::Result<()> {
    if path.exists() {
        OpenOptions::new().read(true).write(true).open(path)?;
    }
    Ok(())
}

/// `ToMono(1, 0)`: the left channel of a stereo provider.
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
        let frames = self.inner.read(&mut self.scratch) / 2;
        for (sample, frame) in buffer.iter_mut().zip(self.scratch.chunks_exact(2)).take(frames) {
            *sample = frame[0];
        }
        frames
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayPosChange {
    pub tick: i32,
    pub waiting_rendering: bool,
    pub pause: bool,
}

/// `MainWindowViewModel.Progress` and `ProgressText`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct StatusBar {
    pub progress: f64,
    pub text: String,
}

/// What the document subscription leaves for the UI thread, which cannot be re-entered from a
/// subscriber.
#[derive(Default)]
struct Inbox {
    followups: Vec<Notification>,
    play_pos: Option<PlayPosChange>,
    play_pos_tick: i32,
    status: StatusBar,
    status_changed: bool,
    phrase_blocks: PhraseBlocks,
    phrase_blocks_changed: bool,
    /// `VoiceColorRemappingNotification`s for the main window, as `(track_no, validate)`.
    voice_color_remappings: Vec<(i32, bool)>,
}

/// The playback side of the main window. It subscribes to the document as the original's
/// `PlaybackManager` and view models do; the owner calls [`Playback::tick`] every
/// [`UPDATE_INTERVAL`] and [`Playback::sync`] after executing document notifications.
pub struct Playback {
    manager: Arc<PlaybackManager>,
    inbox: Rc<RefCell<Inbox>>,
    waveform_revision_seen: u64,
    real_curve_revision: u64,
    was_playing: bool,
}

fn is_time_axis_command(command: &dyn UCommand) -> bool {
    command.is::<BpmCommand>()
        || command.is::<TimeSignatureCommand>()
        || command.is::<TempoChangeCommand>()
        || command.is::<TimeSigChangeCommand>()
}

fn apply_real_curves(doc: &mut DocManager, part_id: PartId, updates: &[RealCurveUpdate]) -> bool {
    let project = doc.project();
    let Some(part) = project.part(part_id).and_then(|p| p.as_voice()) else {
        return false;
    };
    let Some(track) = project.tracks.get(part.track_no) else {
        return false;
    };
    let phrase_hashes: HashSet<u64> = openutau_render::phrases_from_part(project, track, part).iter().map(|p| p.hash).collect();
    let UProject { parts, tracks, expressions, .. } = doc.project_mut();
    let Some(part) = parts.iter_mut().find(|p| p.id() == part_id).and_then(|p| p.as_voice_mut()) else {
        return false;
    };
    real_curve::apply(expressions, &tracks[part.track_no], part, updates, &phrase_hashes)
}

/// `MainWindow.OnNext`: a singer change marks the track's phrases unrendered, and so does moving
/// a voice part.
fn update_phrase_blocks_on_command(inbox: &mut Inbox, command: &dyn UCommand, project: &UProject) {
    inbox.phrase_blocks.retain_parts(project);
    let changed = if let Some(change_singer) = command.downcast_ref::<TrackChangeSingerCommand>() {
        inbox.phrase_blocks.set_track(project, change_singer.track_no, false)
    } else if let Some(move_part) = command.downcast_ref::<MovePartCommand>() {
        let is_voice_part = project.part(move_part.part_id).is_some_and(|p| p.as_voice().is_some());
        is_voice_part && inbox.phrase_blocks.set_part(project, move_part.part_id, false)
    } else {
        false
    };
    inbox.phrase_blocks_changed |= changed;
}

fn on_doc_event(manager: &PlaybackManager, inbox: &mut Inbox, event: &DocEvent, project: &UProject) {
    let notification = match event {
        DocEvent::Command { command, .. } => {
            if is_time_axis_command(*command) {
                manager.update_metronome_schedule(project, inbox.play_pos_tick);
            }
            update_phrase_blocks_on_command(inbox, *command, project);
            return;
        }
        DocEvent::Notification(notification) => notification,
    };
    match notification {
        Notification::SeekPlayPosTick { play_pos_tick, pause } => {
            manager.stop_playback();
            inbox.followups.push(Notification::SetPlayPosTick { play_pos_tick: *play_pos_tick, waiting_rendering: false, pause: *pause });
        }
        Notification::VolumeChange { track_no, volume } => manager.set_track_volume(*track_no, *volume),
        Notification::PanChange { track_no, pan } => manager.set_track_pan(*track_no, *pan),
        Notification::RebuildPhraseBlocks { part_id } => {
            inbox.phrase_blocks_changed |= inbox.phrase_blocks.rebuild(project, *part_id);
        }
        Notification::PhraseRenderState { part_id, start_tick, end_tick, rendered } => {
            inbox.phrase_blocks_changed |= inbox.phrase_blocks.update_range(*part_id, *start_tick, *end_tick, *rendered);
        }
        Notification::LoadProject => {
            inbox.phrase_blocks.clear();
            inbox.phrase_blocks_changed = true;
            manager.on_project_loaded();
            inbox.followups.push(Notification::SetPlayPosTick { play_pos_tick: 0, waiting_rendering: false, pause: false });
            manager.request_pre_render();
        }
        Notification::LoadPart { part_id, tick } => manager.set_pre_render_focus(Some(*part_id), Some(*tick)),
        Notification::FocusNote { part_id, note_id } => {
            let part = project.part(*part_id).and_then(|p| p.as_voice());
            let note_tick = part.and_then(|p| p.notes.iter().find(|n| n.id == *note_id).map(|n| p.position + n.position));
            manager.set_pre_render_focus(part.map(|p| p.id), note_tick);
        }
        Notification::SetPlayPosTick { play_pos_tick, waiting_rendering, pause } => {
            manager.set_pre_render_focus(None, Some(*play_pos_tick));
            inbox.play_pos_tick = *play_pos_tick;
            inbox.play_pos = Some(PlayPosChange { tick: *play_pos_tick, waiting_rendering: *waiting_rendering, pause: *pause });
        }
        Notification::PreRender { part_id, focus_tick } => {
            let voice_part = part_id.filter(|id| project.part(*id).is_some_and(|p| p.as_voice().is_some()));
            manager.set_pre_render_focus(voice_part, (*focus_tick >= 0).then_some(*focus_tick));
            manager.request_pre_render();
        }
        Notification::ProgressBar { progress, info } => {
            inbox.status = StatusBar { progress: *progress, text: info.clone() };
            inbox.status_changed = true;
        }
        Notification::ErrorMessage { message, error } => {
            log::error!("{message} {}", error.as_deref().unwrap_or(""));
        }
        Notification::VoiceColorRemapping { track_no, validate } => inbox.voice_color_remappings.push((*track_no, *validate)),
        _ => {}
    }
}

impl Playback {
    /// Opens the audio output and subscribes to `doc`. Attach before the first project is loaded,
    /// so its load reaches the subscription.
    pub fn attach(doc: &mut DocManager) -> Self {
        let manager = PlaybackManager::new(doc.sender());
        let gate: Arc<dyn PreRenderGate> = manager.clone();
        set_pre_render_gate(Arc::downgrade(&gate));
        Self::attach_manager(doc, manager)
    }

    fn attach_manager(doc: &mut DocManager, manager: Arc<PlaybackManager>) -> Self {
        let inbox = Rc::new(RefCell::new(Inbox::default()));
        let (subscriber_manager, subscriber_inbox) = (manager.clone(), inbox.clone());
        doc.subscribe(move |event, project| on_doc_event(&subscriber_manager, &mut subscriber_inbox.borrow_mut(), event, project));
        Playback { manager, inbox, waveform_revision_seen: 0, real_curve_revision: 0, was_playing: false }
    }

    /// Executes the notifications the subscription owes and returns the last play position set
    /// since the previous call, for the tracks view to follow.
    pub fn sync(&mut self, doc: &mut DocManager) -> Option<PlayPosChange> {
        loop {
            let followups = std::mem::take(&mut self.inbox.borrow_mut().followups);
            if followups.is_empty() {
                break;
            }
            for notification in followups {
                doc.notify(notification);
            }
        }
        self.inbox.borrow_mut().play_pos.take()
    }

    /// The timer tick: `UpdatePlayPos` and the debounced pre-render. Returns whether the window
    /// needs a repaint.
    pub fn tick(&mut self, doc: &mut DocManager) -> bool {
        if let Some(notification) = self.manager.update_play_pos(doc) {
            doc.notify(notification);
        }
        if self.manager.take_due_pre_render(Instant::now()) {
            self.manager.schedule_pre_render(doc.project(), doc.play_pos_tick);
        }
        let real_curves_changed = self.apply_real_curve_events(doc);
        let is_playing = self.manager.is_playing();
        let playing_changed = std::mem::replace(&mut self.was_playing, is_playing) != is_playing;
        let revision = self.waveform_revision();
        let waveform_changed = std::mem::replace(&mut self.waveform_revision_seen, revision) != revision;
        let mut inbox = self.inbox.borrow_mut();
        let status_changed = std::mem::take(&mut inbox.status_changed);
        let phrase_blocks_changed = std::mem::take(&mut inbox.phrase_blocks_changed);
        playing_changed || waveform_changed || status_changed || phrase_blocks_changed || real_curves_changed
    }

    /// `RealCurveUpdater.Apply` and `TrimToCoverage`, as the original's document does on the
    /// notifications. Updates of phrases that changed since they rendered are dropped.
    fn apply_real_curve_events(&mut self, doc: &mut DocManager) -> bool {
        let events = std::mem::take(&mut *self.manager.events.real_curve_events.lock());
        let mut changed = false;
        for event in events {
            changed |= match event {
                RealCurveEvent::Updated(part_id, updates) => apply_real_curves(doc, part_id, &updates),
                RealCurveEvent::Coverage(part_id, ranges) => {
                    let part = doc.project_mut().part_mut(part_id).and_then(|p| p.as_voice_mut());
                    part.is_some_and(|part| real_curve::trim_to_coverage(part, &ranges))
                }
            };
        }
        if changed {
            self.real_curve_revision += 1;
        }
        changed
    }

    /// Bumped whenever rendered real curves changed a part; the piano roll repaints its curves
    /// when it changes (`RealCurveRefreshEvent`).
    pub fn real_curve_revision(&self) -> u64 {
        self.real_curve_revision
    }

    /// Render and export failures to show as error dialogs, oldest first.
    pub fn take_error_dialogs(&self) -> Vec<ErrorDialog> {
        std::mem::take(&mut *self.manager.events.error_dialogs.lock())
    }

    /// The voice color remapping requests sent since the last call, oldest first.
    pub fn take_voice_color_remappings(&self) -> Vec<(i32, bool)> {
        std::mem::take(&mut self.inbox.borrow_mut().voice_color_remappings)
    }

    /// The render status of each voice part's phrases, for the tracks view.
    pub fn phrase_blocks(&self) -> std::cell::Ref<'_, PhraseBlocks> {
        std::cell::Ref::map(self.inbox.borrow(), |inbox| &inbox.phrase_blocks)
    }

    /// Tools > Clear Cache: the files go on a background thread, the render status of every part
    /// at once (`PartsCanvas.SetAllRenderPhrases(false)`).
    pub fn clear_cache(&mut self, doc: &DocManager, clearing_text: String, cleared_text: String) {
        self.manager.clear_cache(clearing_text, cleared_text);
        let mut inbox = self.inbox.borrow_mut();
        inbox.phrase_blocks_changed |= inbox.phrase_blocks.set_all(doc.project(), false);
    }

    pub fn status(&self) -> StatusBar {
        self.inbox.borrow().status.clone()
    }

    /// The state the playback panel and tracks canvas draw (`IsPlaying`, `LoopPlayback`, `Metronome`).
    pub fn view_state(&self) -> PlaybackState {
        PlaybackState {
            is_playing: self.manager.is_playing(),
            loop_playback: self.manager.loop_playback(),
            metronome: self.manager.metronome(),
        }
    }

    pub fn is_playing(&self) -> bool {
        self.manager.is_playing()
    }

    /// `PlaybackViewModel.PlayOrPause`, for Space and the play button.
    pub fn play_or_pause(&mut self, doc: &mut DocManager) {
        self.play_or_pause_range(doc, -1, -1, -1);
    }

    /// `PlayOrPause(tick, endTick, trackNo)`; -1 for the defaults. For previews of selected notes.
    pub fn play_or_pause_range(&mut self, doc: &mut DocManager, tick: i32, end_tick: i32, track_no: i32) {
        self.manager.play_or_pause(doc, tick, end_tick, track_no);
        let lock_start_time = preferences::get().lock_start_time != 0;
        if !self.manager.output_active() && !self.manager.starting_to_play() && lock_start_time {
            let start_tick = self.manager.start_tick(doc.project());
            doc.notify(Notification::SeekPlayPosTick { play_pos_tick: start_tick, pause: true });
        }
    }

    pub fn pause(&mut self) {
        self.manager.pause_playback();
    }

    pub fn seek_start(&mut self, doc: &mut DocManager) {
        self.pause();
        doc.notify(Notification::SeekPlayPosTick { play_pos_tick: 0, pause: false });
    }

    pub fn seek_end(&mut self, doc: &mut DocManager) {
        self.pause();
        let end_tick = doc.project().end_tick();
        doc.notify(Notification::SeekPlayPosTick { play_pos_tick: end_tick, pause: false });
    }

    /// `PlaybackViewModel.MovePlayPos`: stops playback and moves the playhead.
    pub fn move_play_pos(&mut self, doc: &mut DocManager, tick: i32) {
        if doc.play_pos_tick != tick {
            doc.notify(Notification::SeekPlayPosTick { play_pos_tick: tick.max(0), pause: false });
        }
    }

    pub fn toggle_loop_playback(&mut self) {
        self.manager.set_loop_playback(!self.manager.loop_playback());
    }

    pub fn toggle_metronome(&mut self, doc: &DocManager) {
        self.manager.set_metronome(!self.manager.metronome(), doc.project(), doc.play_pos_tick);
    }

    pub fn stop_playback(&self) {
        self.manager.stop_playback();
    }

    /// The Mix-FX dialog's live preview: the playing mix of `track_no` follows `fx` until
    /// playback restarts from the project's own settings.
    pub fn set_track_mix_fx(&self, track_no: usize, fx: Option<UMixFx>) {
        self.manager.set_track_mix_fx(track_no, fx);
    }

    pub fn output_devices(&self) -> Vec<AudioOutputDevice> {
        self.manager.output_devices()
    }

    pub fn device_number(&self) -> i32 {
        self.manager.device_number()
    }

    pub fn select_device(&self, device: &AudioOutputDevice) -> anyhow::Result<()> {
        self.manager.select_device(device)
    }

    pub fn play_test_sound(&self) {
        self.manager.play_test_sound();
    }

    pub fn play_metronome_click(&self) {
        self.manager.play_metronome_click();
    }

    /// `PlayTone`: starts the tone, and the editing mix when nothing plays.
    pub fn play_tone(&self, freq: f64) {
        TONE_GENERATOR.0.lock().start_tone(freq);
        if !self.manager.output_active() {
            let editing_mix = MasterAdapter::new(Box::new(TONE_GENERATOR.clone()), f64::INFINITY);
            self.manager.play_preview(Box::new(editing_mix));
        }
    }

    /// `EndTone`.
    pub fn end_tone(&self, freq: f64) {
        TONE_GENERATOR.0.lock().end_tone(freq);
    }

    pub fn play_file(&self, path: &Path) {
        self.manager.play_file(path);
    }

    /// Export > Mixdown; `end_tick` -1 exports the whole project.
    pub fn export_mixdown(&self, doc: &DocManager, path: PathBuf, start_tick: i32, end_tick: i32) {
        self.manager.export_mixdown(Arc::new(doc.project().clone()), path, start_tick, end_tick);
    }

    /// Export > WAV: one file per unmuted track; `end_tick` -1 exports the whole project.
    pub fn export_tracks(&self, doc: &DocManager, path: PathBuf, start_tick: i32, end_tick: i32) {
        self.manager.export_tracks(Arc::new(doc.project().clone()), path, start_tick, end_tick);
    }

    /// Where rendered phrases are published; the DAW bridge serves their audio from it.
    pub fn planner(&self) -> Arc<MixPlanner> {
        self.manager.planner.clone()
    }

    /// Bumped whenever rendered audio was published; a waveform view repaints when it changes.
    pub fn waveform_revision(&self) -> u64 {
        self.manager.events.waveform_revision.load(Ordering::Relaxed)
    }

    /// The rendered audio of one phrase (`RenderPhrase.hash`), or of a wave part under hash 0.
    pub fn phrase_pcm(&self, part: PartId, phrase_hash: u64) -> Option<PcmPlacement> {
        self.manager.planner.try_get_phrase_pcm(part, phrase_hash)
    }

    /// The rendered audio of a part for a waveform: one placement per phrase `(hash, start_ms,
    /// end_ms)` that has rendered, `None` when none has.
    pub fn part_placements(&self, part: PartId, is_wave_part: bool, phrases: &[(u64, f64, f64)]) -> Option<Vec<PcmPlacement>> {
        self.manager.planner.try_get_part_placements(part, is_wave_part, phrases)
    }
}

/// `TracksViewModel.AutoScroll` with `PlaybackAutoScroll` (0 off, 1 stationary cursor, 2 page)
/// and `PlayPosMarkerMargin`: the tick offset that keeps the playhead in view.
pub fn auto_scroll_tick_offset(vm: &TracksViewModel, project: &UProject, auto_scroll: i32, marker_margin: f64) -> Option<f64> {
    if auto_scroll == 0 {
        return None;
    }
    let width = vm.bounds.width;
    let ticks_per_pixel = if width != 0.0 { vm.viewport_ticks() / width } else { 0.0 };
    let x = vm.play_pos_x;
    let delta_pixels = if auto_scroll == 2 {
        let left_margin = (1.0 - marker_margin) * width;
        if x > width {
            width - left_margin
        } else if x < 0.0 {
            x - left_margin
        } else {
            0.0
        }
    } else {
        let right_margin = marker_margin * width;
        if x > right_margin {
            x - right_margin
        } else if x < 0.0 {
            x
        } else {
            0.0
        }
    };
    Some(clamp(vm.tick_offset + delta_pixels * ticks_per_pixel, 0.0, vm.h_scroll_bar_max(project)))
}

/// Rows 5 and 6 of MainWindow.axaml: the progress text (`Margin="4,4,4,0"`, 20 px high) and the
/// 4 px progress bar in `AccentBrush1` on a transparent track.
pub fn paint_status_bar(list: &mut DrawList, window_width: f32, window_height: f32, status: &StatusBar, theme: &Theme) {
    let rows_top = window_height - STATUS_ROWS_HEIGHT;
    let mut text = Layer::clipped(Rect::new(4.0, rows_top + 4.0, (window_width - 8.0).max(0.0), 20.0));
    text.text(4.0, rows_top + 4.0, status.text.clone(), font_size::UI, theme.foreground);
    list.layers.push(text);

    let mut bar = Layer::default();
    let progress = (status.progress.clamp(0.0, 100.0) / 100.0) as f32;
    let indicator = Rect::new(0.0, window_height - PROGRESS_BAR_HEIGHT, window_width * progress, PROGRESS_BAR_HEIGHT);
    bar.rounded(indicator, theme.accent1, Corners::all(PROGRESS_BAR_HEIGHT / 2.0));
    list.layers.push(bar);
}

/// The `progress.waitingrendering` box centered on the tracks while playback holds for a phrase.
pub fn paint_waiting_rendering(list: &mut DrawList, tracks: Rect, text: &str, text_width: f32, theme: &Theme) {
    let width = text_width + 20.0;
    let height = line_height(WAITING_FONT_SIZE) + 10.0;
    let x = (tracks.x + (tracks.w - width) / 2.0).round();
    let y = (tracks.y + (tracks.h - height) / 2.0).round();
    let mut layer = Layer::clipped(tracks);
    layer.rect(Rect::new(x, y, width, height), theme.background_semi);
    layer.text(x + 10.0, y + 5.0, text.to_string(), WAITING_FONT_SIZE, theme.foreground);
    list.layers.push(layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::format::ustx;
    use openutau_core::ustx::{UPart, UVoicePart};

    /// Plays nothing; the test moves the played position.
    #[derive(Default)]
    struct FakeOutput {
        state: Arc<Mutex<(OutputStateCell, i64)>>,
        stop_request: Arc<AtomicBool>,
    }

    #[derive(Clone, Copy)]
    struct OutputStateCell(OutputState);

    impl Default for OutputStateCell {
        fn default() -> Self {
            OutputStateCell(OutputState::Stopped)
        }
    }

    impl AudioOutput for FakeOutput {
        fn playback_state(&self) -> OutputState {
            self.state.lock().0 .0
        }
        fn device_number(&self) -> i32 {
            0
        }
        fn select_device(&mut self, _: &str, _: i32) -> anyhow::Result<()> {
            Ok(())
        }
        fn init(&mut self, _: Box<dyn SampleProvider>) {
            self.state.lock().0 = OutputStateCell(OutputState::Stopped);
        }
        fn pause(&mut self) -> anyhow::Result<()> {
            self.state.lock().0 = OutputStateCell(OutputState::Paused);
            Ok(())
        }
        fn play(&mut self) -> anyhow::Result<()> {
            self.state.lock().0 = OutputStateCell(OutputState::Playing);
            Ok(())
        }
        fn stop(&mut self) -> anyhow::Result<()> {
            self.state.lock().0 = OutputStateCell(OutputState::Stopped);
            Ok(())
        }
        fn get_position(&mut self) -> i64 {
            self.state.lock().1
        }
        fn get_output_devices(&self) -> Vec<openutau_audio::audio::AudioOutputDevice> {
            Vec::new()
        }
        fn volume(&self) -> f32 {
            1.0
        }
        fn set_volume(&mut self, _: f32) {}
        fn take_stop_request(&mut self) -> bool {
            self.stop_request.swap(false, Ordering::Relaxed)
        }
    }

    fn project_with_part(duration: i32) -> UProject {
        let mut project = ustx::create();
        let part = UVoicePart { duration, ..UVoicePart::default() };
        project.parts.push(UPart::Voice(part));
        project
    }

    fn playback_with_fake_output(doc: &mut DocManager) -> (Playback, Arc<Mutex<(OutputStateCell, i64)>>) {
        let output = FakeOutput::default();
        let state = output.state.clone();
        let manager = PlaybackManager::with_output(Box::new(output), doc.sender());
        (Playback::attach_manager(doc, manager), state)
    }

    fn wait_until_started(playback: &Playback) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while playback.manager.starting_to_play() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    /// 44.1 kHz stereo 16-bit bytes of `ms` milliseconds.
    fn output_position(ms: f64) -> i64 {
        (ms / 1000.0 * 44100.0) as i64 * 4
    }

    fn export_failure() -> ErrorDialog {
        ErrorDialog {
            message: "Failed to render.".into(),
            translatable_message: "<translate:errors.failed.render>: C:\\out.wav".into(),
            detail: "boom".into(),
            missing_tool: false,
        }
    }

    #[test]
    fn a_hold_cancels_the_running_pass_and_owes_one_on_release() {
        let mut doc = DocManager::new();
        let (playback, _) = playback_with_fake_output(&mut doc);
        let manager = &playback.manager;
        manager.transport.lock().render_lane_started = true;
        let pass = manager.render_cancellation.lock().clone();

        manager.hold_pre_render();
        manager.request_pre_render();

        assert!(pass.is_cancelled());
        assert_eq!(manager.transport.lock().pre_render_due, None);

        manager.release_pre_render();

        assert!(manager.transport.lock().pre_render_due.is_some());
        assert!(!manager.transport.lock().pre_render_deferred);
    }

    #[test]
    fn a_hold_before_any_pass_owes_nothing() {
        let mut doc = DocManager::new();
        let (playback, _) = playback_with_fake_output(&mut doc);
        let manager = &playback.manager;

        manager.hold_pre_render();
        manager.release_pre_render();

        assert_eq!(manager.transport.lock().pre_render_due, None);
    }

    #[test]
    fn the_test_sound_is_one_second_of_full_scale_440_hz_mono() {
        let mut tone = TestTone::default();
        let mut buffer = vec![0f32; 50000];

        let read = tone.read(&mut buffer);

        assert_eq!((tone.channels(), read), (1, 44100));
        assert_eq!(buffer[0], 0.0);
        assert!((buffer[25] - 1.0).abs() < 1e-3, "quarter period of 440 Hz is at 25.06 samples");
        assert_eq!(tone.read(&mut buffer), 0);
    }

    #[test]
    fn the_metronome_preview_plays_the_low_click_300_ms_after_the_high_one_and_reads_fully() {
        let mut preview = MetronomePreview::new(1.0, 2200.0, 1320.0);
        let mut buffer = vec![0f32; 2 * 22050];

        let read = preview.read(&mut buffer);

        let peak = |from_ms: usize, to_ms: usize| buffer[from_ms * 88..to_ms * 88].iter().fold(0f32, |m, s| m.max(s.abs()));
        assert_eq!(read, buffer.len());
        assert!(peak(10, 110) > 0.5);
        assert_eq!(peak(121, 299), 0.0);
        assert!(peak(310, 410) > 0.5);
        assert_eq!(peak(421, 500), 0.0);
    }

    #[test]
    fn a_preview_takes_the_output_from_the_master_mix() {
        let mut doc = DocManager::new();
        let (playback, state) = playback_with_fake_output(&mut doc);
        playback.manager.transport.lock().playing_master = true;

        playback.play_metronome_click();

        assert!(!playback.manager.is_playing());
        assert_eq!(state.lock().0 .0, OutputState::Playing);
    }

    #[test]
    fn a_default_device_change_stops_the_master_playback() {
        let mut doc = DocManager::new();
        let output = FakeOutput::default();
        let (state, stop_request) = (output.state.clone(), output.stop_request.clone());
        let manager = PlaybackManager::with_output(Box::new(output), doc.sender());
        let playback = Playback::attach_manager(&mut doc, manager);
        playback.manager.transport.lock().playing_master = true;
        state.lock().0 = OutputStateCell(OutputState::Playing);

        stop_request.store(true, Ordering::Relaxed);
        let notification = playback.manager.update_play_pos(&doc);

        assert!(notification.is_none());
        assert!(!playback.manager.transport.lock().playing_master);
        assert_eq!(state.lock().0 .0, OutputState::Stopped);
    }

    #[test]
    fn a_sound_file_plays_in_place_of_the_master_mix() {
        let mut doc = DocManager::new();
        let (playback, state) = playback_with_fake_output(&mut doc);
        playback.manager.transport.lock().playing_master = true;
        let path = std::env::temp_dir().join(format!("openutau-play-file-{}.wav", std::process::id()));
        openutau_audio::format::write_wav16(&path, &[0.0; 441], 44100, 1).unwrap();

        playback.play_file(&path);

        std::fs::remove_file(&path).unwrap();
        assert!(!playback.manager.transport.lock().playing_master);
        assert_eq!(state.lock().0 .0, OutputState::Playing);
    }

    #[test]
    fn a_sound_file_that_does_not_open_only_stops_what_plays() {
        let mut doc = DocManager::new();
        let (playback, state) = playback_with_fake_output(&mut doc);
        state.lock().0 = OutputStateCell(OutputState::Playing);

        playback.play_file(Path::new("missing-sample.wav"));

        assert_eq!(state.lock().0 .0, OutputState::Stopped);
    }

    #[test]
    fn the_pass_waits_for_the_last_of_two_holds() {
        let mut doc = DocManager::new();
        let (playback, _) = playback_with_fake_output(&mut doc);
        let manager = &playback.manager;
        manager.transport.lock().render_lane_started = true;

        manager.hold_pre_render();
        manager.hold_pre_render();
        manager.release_pre_render();

        assert_eq!(manager.transport.lock().pre_render_due, None);

        manager.release_pre_render();

        assert!(manager.transport.lock().pre_render_due.is_some());
    }

    #[test]
    fn an_error_dialog_translates_its_markers() {
        let text = export_failure().text(|key| (key == "errors.failed.render").then_some("렌더링에 실패했어요"));

        assert_eq!(text, "렌더링에 실패했어요: C:\\out.wav");
    }

    #[test]
    fn an_error_dialog_without_a_translation_shows_the_message() {
        let text = export_failure().text(|_| None);

        assert_eq!(text, "Failed to render.");
    }

    #[test]
    fn seeking_stops_playback_and_moves_the_playhead() {
        let mut doc = DocManager::new();
        let (mut playback, _) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920));
        playback.sync(&mut doc);
        playback.play_or_pause(&mut doc);
        wait_until_started(&playback);

        playback.move_play_pos(&mut doc, 960);
        let change = playback.sync(&mut doc);

        assert!(!playback.is_playing());
        assert_eq!(doc.play_pos_tick, 960);
        assert_eq!(change, Some(PlayPosChange { tick: 960, waiting_rendering: false, pause: false }));
    }

    #[test]
    fn moving_the_playhead_before_zero_seeks_to_zero() {
        let mut doc = DocManager::new();
        let (mut playback, _) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920));
        playback.sync(&mut doc);
        doc.notify(Notification::SetPlayPosTick { play_pos_tick: 480, waiting_rendering: false, pause: false });

        playback.move_play_pos(&mut doc, -100);
        playback.sync(&mut doc);

        assert_eq!(doc.play_pos_tick, 0);
    }

    #[test]
    fn the_playhead_follows_the_output_position() {
        let mut doc = DocManager::new();
        let (mut playback, output) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920 * 4));
        playback.sync(&mut doc);
        playback.play_or_pause(&mut doc);
        wait_until_started(&playback);
        output.lock().1 = output_position(500.0);

        playback.tick(&mut doc);
        let change = playback.sync(&mut doc);

        assert!(playback.is_playing());
        assert_eq!(change.map(|c| c.tick), Some(480));
    }

    #[test]
    fn pausing_keeps_the_playhead_and_play_resumes_the_session() {
        let mut doc = DocManager::new();
        let (mut playback, output) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920 * 4));
        playback.sync(&mut doc);
        playback.play_or_pause(&mut doc);
        wait_until_started(&playback);

        playback.play_or_pause(&mut doc);
        assert!(!playback.is_playing());
        assert_eq!(output.lock().0 .0, OutputState::Paused);
        playback.play_or_pause(&mut doc);

        assert!(playback.is_playing());
        assert!(!playback.manager.starting_to_play());
        assert_eq!(output.lock().0 .0, OutputState::Playing);
    }

    #[test]
    fn a_range_selection_stops_playback_at_its_end() {
        let mut doc = DocManager::new();
        let (mut playback, output) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920 * 4));
        playback.sync(&mut doc);
        doc.notify(Notification::SetRangeSelection { start_tick: 480, end_tick: 960 });
        playback.play_or_pause(&mut doc);
        wait_until_started(&playback);
        output.lock().1 = output_position(500.0);

        playback.tick(&mut doc);
        playback.sync(&mut doc);

        assert!(!playback.is_playing());
        assert_eq!(doc.play_pos_tick, 960);
    }

    #[test]
    fn loop_playback_restarts_the_range_at_its_end() {
        let mut doc = DocManager::new();
        let (mut playback, output) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920 * 4));
        playback.sync(&mut doc);
        playback.toggle_loop_playback();
        doc.notify(Notification::SetRangeSelection { start_tick: 480, end_tick: 960 });
        playback.play_or_pause(&mut doc);
        wait_until_started(&playback);
        output.lock().1 = output_position(500.0);

        playback.tick(&mut doc);
        wait_until_started(&playback);

        assert!(playback.is_playing());
        assert_eq!(playback.manager.start_tick(doc.project()), 480);
    }

    #[test]
    fn a_stopped_output_ends_playback() {
        let mut doc = DocManager::new();
        let (mut playback, output) = playback_with_fake_output(&mut doc);
        doc.load_project(project_with_part(1920));
        playback.sync(&mut doc);
        playback.play_or_pause(&mut doc);
        wait_until_started(&playback);
        playback.tick(&mut doc);
        output.lock().0 = OutputStateCell(OutputState::Stopped);

        let repaint = playback.tick(&mut doc);

        assert!(repaint);
        assert!(!playback.is_playing());
    }

    #[test]
    fn progress_notifications_update_the_status_bar() {
        let mut doc = DocManager::new();
        let (mut playback, _) = playback_with_fake_output(&mut doc);

        doc.notify(Notification::ProgressBar { progress: 50.0, info: "Track 1".into() });

        assert!(playback.tick(&mut doc));
        assert_eq!(playback.status(), StatusBar { progress: 50.0, text: "Track 1".into() });
    }

    fn view_model(width: f64, tick_offset: f64, play_pos_x: f64) -> TracksViewModel {
        let doc = DocManager::new();
        let mut vm = TracksViewModel::new(&doc);
        vm.bounds = crate::state::Size { width, height: 400.0 };
        vm.tick_offset = tick_offset;
        vm.play_pos_x = play_pos_x;
        vm
    }

    #[test]
    fn page_scroll_turns_the_page_when_the_playhead_leaves_the_view() {
        let project = ustx::create();
        let vm = view_model(1000.0, 0.0, 1010.0);

        let offset = auto_scroll_tick_offset(&vm, &project, 2, 0.9);

        assert_eq!(offset, Some(900.0 / vm.tick_width));
    }

    #[test]
    fn stationary_scroll_keeps_the_playhead_at_the_margin() {
        let project = ustx::create();
        let vm = view_model(1000.0, 0.0, 950.0);

        let offset = auto_scroll_tick_offset(&vm, &project, 1, 0.9);

        assert_eq!(offset, Some(50.0 / vm.tick_width));
    }

    #[test]
    fn auto_scroll_off_leaves_the_view() {
        let project = ustx::create();
        let vm = view_model(1000.0, 0.0, 2000.0);

        assert_eq!(auto_scroll_tick_offset(&vm, &project, 0, 0.9), None);
    }
}
