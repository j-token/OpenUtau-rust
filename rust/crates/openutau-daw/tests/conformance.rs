//! Port of `DawConformanceTest.cs`: a plugin-side server drives
//! `init → updateTracks → updateProjectInfo → updatePartLayout → getAudio → playbackStarted`
//! against the shipping `DawManager`, over loopback, through the real discovery directory.

mod support;

use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use openutau_audio::signal_chain::{MixPlanner, SlotSpec};
use openutau_core::ustx::{MissingSinger, UPart, UProject, UTrack, UVoicePart};
use openutau_daw::audio;
use openutau_daw::manager::{DawConnectionState, DawManager, DawManagerOptions, DawSyncKind};
use openutau_daw::messages::{kind, serialize_ustx, BpmNotification, DawEmptyPayload, PlayheadNotification};
use openutau_daw::DawError;
use openutau_doc::{DocEvent, Notification, UCommand};
use support::{wait_until, DocThread, TestPlugin, WAIT};

const RAMP_MS: f64 = 2000.0;

/// A ladder short enough that reconnection is observed rather than waited out.
fn fast_backoff() -> Vec<Duration> {
    vec![Duration::from_millis(20); 3]
}

/// An edit that is not a notification, i.e. something that changed the document.
struct FakeEdit;

impl UCommand for FakeEdit {
    fn execute(&mut self, _project: &mut UProject) {}
    fn unexecute(&mut self, _project: &mut UProject) {}
    fn description(&self) -> String {
        "fake edit".into()
    }
}

/// Two tracks and two rendered parts. The defaults are 4/4 at 120 bpm with 480 ticks per beat,
/// so 480 ticks is exactly 500 ms.
fn build_project() -> UProject {
    let mut project = openutau_core::format::ustx::create();
    // An unsaved project is refused (the USTX serializer needs a path for relative paths).
    project.file_path = std::env::temp_dir().join("conformance-test.ustx").to_string_lossy().into_owned();
    let mut lead = UTrack::named("Lead");
    lead.track_no = 0;
    lead.volume = -3.0;
    lead.pan = -20.0;
    lead.singer_ref = Some(MissingSinger::create("Test Singer"));
    lead.renderer_settings.renderer = Some("DIFFSINGER".into());
    let mut harmony = UTrack::named("Harmony");
    harmony.track_no = 1;
    harmony.pan = 15.0;
    harmony.mute = true;
    harmony.muted = true;
    harmony.singer_ref = Some(MissingSinger::create(""));
    project.tracks = vec![lead, harmony];
    let lead_part = UVoicePart { name: "Lead A".into(), track_no: 0, position: 0, duration: 480, ..Default::default() };
    let harmony_part =
        UVoicePart { name: "Harmony A".into(), track_no: 1, position: 480, duration: 960, ..Default::default() };
    project.parts = vec![UPart::Voice(lead_part), UPart::Voice(harmony_part)];
    project.build_time_axis();
    project
}

/// Each part has one phrase whose hash is the part id, rendered as a 2 s stereo ramp of the
/// absolute sample index, so a pulled window describes itself.
fn rendered_planner(project: &UProject) -> Arc<MixPlanner> {
    let planner = Arc::new(MixPlanner::new());
    let voice_parts: Vec<&UVoicePart> = project.parts.iter().filter_map(UPart::as_voice).collect();
    let specs: Vec<SlotSpec> =
        voice_parts.iter().map(|p| SlotSpec::new(p.id, p.track_no as i32, p.id, 0.0, RAMP_MS, 2)).collect();
    planner.begin_session(&specs);
    for part in voice_parts {
        let ramp: Vec<f32> = (0..176_400).map(|i| i as f32).collect();
        planner.register_pcm(part.id, part.id, 0.0, RAMP_MS, 2, ramp);
    }
    planner
}

struct Fixture {
    _directory: tempfile::TempDir,
    plugin: TestPlugin,
    doc: Arc<DocThread>,
    planner: Arc<MixPlanner>,
    project: UProject,
}

impl Fixture {
    fn new() -> Fixture {
        Fixture::with_project(build_project())
    }

    fn with_project(project: UProject) -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let plugin = TestPlugin::start("ConformancePlugin", &directory.path().join("PluginServers"), None);
        let planner = rendered_planner(&project);
        let doc = DocThread::start(project.clone());
        Fixture { _directory: directory, plugin, doc, planner, project }
    }

    /// The timer pump off and the clock frozen, so every sync is either pumped by hand or
    /// triggered by the protocol itself.
    fn manager(&self, backoff: Option<Vec<Duration>>) -> Arc<DawManager> {
        let frozen = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600);
        let mut options = DawManagerOptions {
            clock: Arc::new(move || frozen),
            use_timer_pump: false,
            placements: Arc::new(|_project, part| Some(vec![(part.id, 0.0, RAMP_MS)])),
            ..DawManagerOptions::default()
        };
        if let Some(backoff) = backoff {
            options.reconnect_backoff = backoff;
        }
        DawManager::new(self.doc.clone(), self.planner.clone(), options)
    }

    fn current_ustx(&self) -> String {
        let mut project = self.doc.run(|doc| doc.project().clone());
        serialize_ustx(&mut project).unwrap()
    }

    fn edit(&self) {
        self.doc.run(|doc| doc.apply_transient(vec![Box::new(FakeEdit)], None, false));
    }
}

#[test]
fn full_flow_runs_from_discovery_to_the_playback_flush() {
    let fixture = Fixture::new();
    let plugin = &fixture.plugin;
    let advertised = plugin.advertisement();
    assert!(advertised.is_compatible);
    let openutau = fixture.manager(None);

    openutau.connect(&advertised).unwrap();

    assert_eq!(openutau.state(), DawConnectionState::Connected);
    assert_eq!(openutau.server_name(), "ConformancePlugin");
    assert_eq!(plugin.received(), ["init", "updateTracks", "updateProjectInfo", "updatePartLayout"]);
    let state = plugin.state.lock().unwrap();
    assert_eq!(state.ustx, fixture.current_ustx());
    assert!(state.ustx.contains("ustx_version"));
    let tracks: Vec<_> = state
        .tracks
        .iter()
        .map(|t| (t.name.as_str(), t.volume, t.pan, t.muted, t.singer.as_deref(), t.engine.as_deref()))
        .collect();
    assert_eq!(
        tracks,
        [
            ("Lead", -3.0, -20.0, false, Some("Test Singer"), Some("DIFFSINGER")),
            ("Harmony", 0.0, 15.0, true, Some(""), Some("")),
        ]
    );
    // Tick-to-ms conversion lands within float noise of the exact window, as the C# test's
    // three-decimal comparison allows.
    let to_3_decimals = |ms: f64| (ms * 1000.0).round() / 1000.0;
    let windows: Vec<_> =
        state.layout.iter().map(|p| (p.track_no, to_3_decimals(p.start_ms), to_3_decimals(p.end_ms))).collect();
    assert_eq!(windows, [(0, 0.0, 500.0), (1, 500.0, 1500.0)]);
    assert_ne!(state.layout[0].audio_hash, state.layout[1].audio_hash);
    let layout = state.layout.clone();
    drop(state);

    plugin.pull_layout_audio();

    let parts: Vec<&UVoicePart> = fixture.project.parts.iter().filter_map(UPart::as_voice).collect();
    for (advertised, part) in layout.iter().zip(parts) {
        let expected = openutau.extract_part(&fixture.project, part).unwrap();
        let pulled = audio::from_pcm_bytes(&plugin.state.lock().unwrap().pulled[&advertised.audio_hash]).unwrap();
        assert_eq!(pulled, expected);
    }

    fixture.edit();
    openutau.pump_once();

    assert!(openutau.scheduler().has_pending());
    assert_eq!(plugin.count(kind::UPDATE_USTX), 0);

    plugin.transport().send_notification(kind::PLAYBACK_STARTED, &DawEmptyPayload {}).unwrap();
    plugin.wait_for_count(kind::UPDATE_USTX, 1);
    plugin.wait_for_count(kind::UPDATE_PART_LAYOUT, 2);

    assert_eq!(plugin.state.lock().unwrap().ustx, fixture.current_ustx());

    plugin.transport().send_notification(kind::PING, &DawEmptyPayload {}).unwrap();
    openutau.sync(DawSyncKind::Ustx).unwrap();
    plugin.wait_for_count(kind::UPDATE_USTX, 2);

    assert!(openutau.is_connected());

    openutau.disconnect_all();

    assert_eq!(openutau.state(), DawConnectionState::Disconnected);
    assert!(!openutau.is_connected());
}

#[test]
fn incompatible_advertisement_is_refused_without_dialing() {
    let fixture = Fixture::new();
    let future = TestPlugin::start("FuturePlugin", &fixture.plugin.discovery_path.parent().unwrap(), Some("2.0"));
    let openutau = fixture.manager(None);

    let error = openutau.connect(&future.advertisement()).unwrap_err();

    assert!(matches!(error, DawError::Protocol(_)), "{error:?}");
    assert_eq!(openutau.state(), DawConnectionState::Disconnected);
    assert!(future.received().is_empty());
}

#[test]
fn incompatible_init_answer_drops_the_connection() {
    let fixture = Fixture::new();
    fixture.plugin.set_api_version("2.0");
    let openutau = fixture.manager(None);

    let error = openutau.connect(&fixture.plugin.advertisement()).unwrap_err();

    assert!(matches!(error, DawError::Protocol(_)), "{error:?}");
    assert_eq!(fixture.plugin.received(), ["init"]);
    assert_eq!(openutau.state(), DawConnectionState::Disconnected);
    assert!(!openutau.is_connected());
}

#[test]
fn unsaved_project_is_refused_with_a_translatable_message() {
    let mut project = build_project();
    project.file_path.clear();
    let fixture = Fixture::with_project(project);
    let openutau = fixture.manager(None);

    let error = openutau.connect(&fixture.plugin.advertisement()).unwrap_err();

    assert!(
        matches!(&error, DawError::Customizable { translation_key, .. } if translation_key == "<translate:dawintegration.unsavedproject>"),
        "{error:?}"
    );
    assert_eq!(openutau.state(), DawConnectionState::Disconnected);
}

#[test]
fn plugin_on_minor_1_gets_tracks_without_the_v12_fields() {
    let fixture = Fixture::new();
    fixture.plugin.set_api_version("1.1");
    let openutau = fixture.manager(None);

    openutau.connect(&fixture.plugin.advertisement()).unwrap();

    let state = fixture.plugin.state.lock().unwrap();
    assert_eq!(state.tracks.len(), 2);
    assert_eq!((state.tracks[0].singer.as_deref(), state.tracks[0].engine.as_deref()), (None, None));
}

#[test]
fn dropped_connection_is_recovered_on_the_backoff_ladder() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(Some(fast_backoff()));
    openutau.connect(&fixture.plugin.advertisement()).unwrap();

    fixture.plugin.drop_connection();

    fixture.plugin.wait_for_connections(2);
    fixture.plugin.wait_for_count(kind::INIT, 2);
    fixture.plugin.wait_for_count(kind::UPDATE_PART_LAYOUT, 2);
    wait_until("connected again", || openutau.state() == DawConnectionState::Connected);
    assert!(openutau.is_connected());
}

#[test]
fn exhausted_backoff_gives_up_and_reports() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(Some(fast_backoff()));
    let (sender, lost) = std::sync::mpsc::channel();
    let sender = Mutex::new(sender);
    openutau.on_connection_lost(move |reason| {
        let _ = sender.lock().unwrap().send(reason.to_string());
    });
    openutau.connect(&fixture.plugin.advertisement()).unwrap();

    fixture.plugin.stop_listening();
    fixture.plugin.drop_connection();

    let reason = lost.recv_timeout(WAIT).unwrap();
    assert!(reason.starts_with("ConformancePlugin: StreamClosed: "), "{reason}");
    assert_eq!(openutau.state(), DawConnectionState::Disconnected);
    assert!(!openutau.is_connected());
    assert!(openutau.connections().is_empty());
}

#[test]
fn local_disconnect_does_not_reconnect() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(Some(fast_backoff()));
    openutau.connect(&fixture.plugin.advertisement()).unwrap();

    openutau.disconnect(fixture.plugin.port);
    std::thread::sleep(Duration::from_millis(250));

    assert_eq!(openutau.state(), DawConnectionState::Disconnected);
    assert_eq!(fixture.plugin.count(kind::INIT), 1);
}

#[test]
fn connection_list_names_the_plugin_and_its_state() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(None);

    openutau.connect(&fixture.plugin.advertisement()).unwrap();

    let connections = openutau.connections();
    assert_eq!(connections.len(), 1);
    assert_eq!(connections[0].port, fixture.plugin.port);
    assert_eq!(connections[0].name, "ConformancePlugin");
    assert_eq!(connections[0].state, DawConnectionState::Connected);
}

fn record_notifications(doc: &DocThread) -> Arc<Mutex<Vec<String>>> {
    let seen: Arc<Mutex<Vec<String>>> = Arc::default();
    let sink = seen.clone();
    doc.run(move |doc| {
        doc.subscribe(move |event, _| {
            if let DocEvent::Notification(notification) = event {
                match notification {
                    Notification::SeekPlayPosTick { play_pos_tick, pause } => {
                        sink.lock().unwrap().push(format!("seek {play_pos_tick} {pause}"));
                    }
                    Notification::ErrorMessage { message, error } => {
                        sink.lock().unwrap().push(format!("error {message} | {}", error.as_deref().unwrap_or("")));
                    }
                    _ => {}
                }
            }
        });
    });
    seen
}

#[test]
fn daw_playhead_seeks_the_document_and_small_moves_are_ignored() {
    let fixture = Fixture::new();
    let seen = record_notifications(&fixture.doc);
    let openutau = fixture.manager(None);
    openutau.connect(&fixture.plugin.advertisement()).unwrap();
    let transport = fixture.plugin.transport();

    transport.send_notification(kind::PLAYHEAD, &PlayheadNotification { position_ms: 1000.0, playing: true }).unwrap();
    wait_until("a seek", || !seen.lock().unwrap().is_empty());
    fixture.doc.run(|doc| doc.play_pos_tick = 960);
    transport.send_notification(kind::PLAYHEAD, &PlayheadNotification { position_ms: 1002.0, playing: true }).unwrap();
    transport.send_notification(kind::PLAYHEAD, &PlayheadNotification { position_ms: -50.0, playing: false }).unwrap();
    wait_until("a second seek", || seen.lock().unwrap().len() >= 2);

    assert_eq!(*seen.lock().unwrap(), ["seek 960 false", "seek 0 false"]);
}

#[test]
fn bpm_mismatch_is_reported_once_per_distinct_pair() {
    let fixture = Fixture::new();
    let seen = record_notifications(&fixture.doc);
    let openutau = fixture.manager(None);
    openutau.connect(&fixture.plugin.advertisement()).unwrap();
    let transport = fixture.plugin.transport();

    transport.send_notification(kind::BPM, &BpmNotification { bpm: 120.3 }).unwrap();
    transport.send_notification(kind::BPM, &BpmNotification { bpm: 137.5 }).unwrap();
    transport.send_notification(kind::BPM, &BpmNotification { bpm: 137.5 }).unwrap();
    transport.send_notification(kind::BPM, &BpmNotification { bpm: 90.0 }).unwrap();
    wait_until("two warnings", || seen.lock().unwrap().len() >= 2);
    fixture.doc.run(|_| ());

    assert_eq!(
        *seen.lock().unwrap(),
        [
            "error The DAW project's tempo (137.5 BPM) does not match this project's tempo (120 BPM). \
             Align them, or the DAW timeline and OpenUtau's will only agree in seconds, not in bars. \
             | <translate:dawintegration.bpmmismatch> (DAW: 137.5 / OpenUtau: 120)",
            "error The DAW project's tempo (90 BPM) does not match this project's tempo (120 BPM). \
             Align them, or the DAW timeline and OpenUtau's will only agree in seconds, not in bars. \
             | <translate:dawintegration.bpmmismatch> (DAW: 90 / OpenUtau: 120)",
        ]
    );
}

#[test]
fn volume_change_marks_only_the_tracks_stream_dirty() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(None);
    openutau.connect(&fixture.plugin.advertisement()).unwrap();
    let frozen = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600);

    openutau.on_doc_event(&DocEvent::Notification(&Notification::VolumeChange { track_no: 0, volume: -6.0 }));

    assert_eq!(openutau.scheduler().try_take(frozen + Duration::from_secs(60)), [DawSyncKind::Tracks]);
}

#[test]
fn track_command_marks_tracks_ustx_and_layout_dirty() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(None);
    openutau.connect(&fixture.plugin.advertisement()).unwrap();
    let frozen = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let command = openutau_doc::commands::SetTrackNoCommand::new(0, 0);

    openutau.on_doc_event(&DocEvent::Command { command: &command, is_undo: false });

    assert_eq!(
        openutau.scheduler().try_take(frozen + Duration::from_secs(60)),
        [DawSyncKind::Ustx, DawSyncKind::Tracks, DawSyncKind::PartLayout]
    );
}

#[test]
fn edits_while_disconnected_arm_nothing() {
    let fixture = Fixture::new();
    let openutau = fixture.manager(None);

    fixture.edit();

    assert!(!openutau.scheduler().has_pending());
}
