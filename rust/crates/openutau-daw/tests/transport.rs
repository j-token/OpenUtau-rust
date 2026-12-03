//! Port of `DawTransportTest.cs`: framing, correlation, timeouts and heartbeat over a real
//! loopback socket (§3, §5, §8). Both ends are the shipping transport.

use std::net::{Ipv4Addr, TcpListener};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use openutau_daw::audio;
use openutau_daw::messages::{
    kind, DawEmptyPayload, DawTrackInfo, GetAudioRequest, InitRequest, InitResponse, UpdateTracksNotification,
    UpdateUstxNotification,
};
use openutau_daw::transport::{system_clock, Clock, DawDisconnectReason, DawTransport, DawTransportOptions};
use openutau_daw::{DawError, DawResult};

const WAIT: Duration = Duration::from_secs(5);

/// `openutau` dials, `plugin` listens. Only OpenUtau watches its peer's pings (§3), so the
/// plugin gets its own options: a tightened threshold on both ends would have the plugin close
/// the socket first.
fn pair_with(
    options: DawTransportOptions,
    clock: Clock,
    plugin_options: DawTransportOptions,
) -> (DawTransport, DawTransport) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let openutau = DawTransport::connect(port, options, clock.clone()).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    let plugin = DawTransport::adopt(accepted, plugin_options, clock).unwrap();
    (openutau, plugin)
}

fn pair() -> (DawTransport, DawTransport) {
    pair_with(DawTransportOptions::default(), system_clock(), DawTransportOptions::default())
}

fn watch_disconnect(transport: &DawTransport) -> Receiver<DawDisconnectReason> {
    let (sender, receiver) = mpsc::channel();
    let sender = Mutex::new(sender);
    transport.set_disconnected_handler(Some(Arc::new(move |reason, _detail: &str| {
        let _ = sender.lock().unwrap().send(reason);
    })));
    receiver
}

/// A handler that never answers: the §8 wedged peer.
fn never_answer(transport: &DawTransport) {
    transport.set_request_handler(Some(Arc::new(|_| {
        std::thread::sleep(Duration::from_secs(120));
        Ok(())
    })));
}

fn byte_ramp(length: usize) -> Vec<u8> {
    (0..length).map(|i| (i % 256) as u8).collect()
}

fn serve_audio(transport: &DawTransport, pcm: Vec<u8>) {
    transport.set_request_handler(Some(Arc::new(move |request| {
        let hash = request.read_payload::<GetAudioRequest>()?.hash;
        request.respond_with_audio(&hash, &pcm)
    })));
}

#[test]
fn request_is_correlated_with_its_response() {
    let (openutau, plugin) = pair();
    plugin.set_request_handler(Some(Arc::new(|request| {
        request.respond(&DawResult::ok_with(&InitResponse { api_version: "1.0".into() }))
    })));

    let response: InitResponse =
        openutau.send_request_as(kind::INIT, &InitRequest { ustx: "name: test".into() }, None).unwrap();

    assert_eq!(response.api_version, "1.0");
}

#[test]
fn concurrent_requests_answered_out_of_order_do_not_cross_over() {
    let (openutau, plugin) = pair();
    plugin.set_request_handler(Some(Arc::new(|request| {
        let payload: UpdateUstxNotification = request.read_payload()?;
        std::thread::sleep(Duration::from_millis(if payload.ustx == "slow" { 120 } else { 10 }));
        request.respond(&DawResult::ok_with(&payload))
    })));

    let send = |text: &'static str| {
        let openutau = openutau.clone();
        std::thread::spawn(move || {
            let reply: UpdateUstxNotification = openutau
                .send_request_as(kind::UPDATE_USTX, &UpdateUstxNotification { ustx: text.into() }, None)
                .unwrap();
            reply.ustx
        })
    };
    let slow = send("slow");
    let fast = send("fast");

    assert_eq!(slow.join().unwrap(), "slow");
    assert_eq!(fast.join().unwrap(), "fast");
}

#[test]
fn notification_arrives_with_its_payload() {
    let (openutau, plugin) = pair();
    let (sender, seen) = mpsc::channel();
    let sender = Mutex::new(sender);
    plugin.set_notification_handler(Some(Arc::new(move |kind: &str, payload| {
        let tracks: UpdateTracksNotification = serde_json::from_value(payload.unwrap().clone()).unwrap();
        let _ = sender.lock().unwrap().send(format!("{kind}:{}", tracks.tracks.len()));
    })));

    let track = DawTrackInfo {
        name: "Track1".into(),
        volume: 0.0,
        pan: 0.0,
        muted: false,
        singer: None,
        engine: None,
    };
    openutau.send_notification(kind::UPDATE_TRACKS, &UpdateTracksNotification { tracks: vec![track] }).unwrap();

    assert_eq!(seen.recv_timeout(WAIT).unwrap(), "updateTracks:1");
}

#[test]
fn unknown_notification_is_survived() {
    let (openutau, plugin) = pair();
    plugin.set_request_handler(Some(Arc::new(|request| request.respond(&DawResult::ok()))));

    openutau.send_notification("somethingFromTheFuture", &DawEmptyPayload {}).unwrap();
    let result = openutau.send_request(kind::INIT, &DawEmptyPayload {}, None).unwrap();

    assert!(result.success);
    assert!(openutau.is_connected());
}

#[test]
fn audio_frame_with_newline_bytes_arrives_whole() {
    let (openutau, plugin) = pair();
    let pcm = byte_ramp(4096);
    let hash = audio::format_hash(audio::hash(&pcm));
    serve_audio(&plugin, pcm.clone());

    let received = openutau.get_audio(&hash, None).unwrap();

    assert_eq!(received, pcm);
}

#[test]
fn control_line_right_after_a_frame_is_not_lost() {
    let (openutau, plugin) = pair();
    let pcm = byte_ramp(8192);
    let hash = audio::format_hash(audio::hash(&pcm));
    let (sender, pinged) = mpsc::channel();
    let sender = Mutex::new(sender);
    openutau.set_notification_handler(Some(Arc::new(move |kind: &str, _| {
        let _ = sender.lock().unwrap().send(kind.to_string());
    })));
    let replying_plugin = plugin.clone();
    let frame = pcm.clone();
    plugin.set_request_handler(Some(Arc::new(move |request| {
        let hash = request.read_payload::<GetAudioRequest>()?.hash;
        request.respond_with_audio(&hash, &frame)?;
        replying_plugin.send_notification(kind::PING, &DawEmptyPayload {})
    })));

    assert_eq!(openutau.get_audio(&hash, None).unwrap(), pcm);
    assert_eq!(pinged.recv_timeout(WAIT).unwrap(), "ping");
}

#[test]
fn request_timeout_is_reported_and_stops_the_transport() {
    let (openutau, plugin) = pair();
    never_answer(&plugin);
    let ended = watch_disconnect(&openutau);

    let error = openutau.send_request(kind::INIT, &DawEmptyPayload {}, Some(Duration::from_millis(150))).unwrap_err();

    assert!(matches!(error, DawError::Timeout(_)), "{error:?}");
    assert_eq!(ended.recv_timeout(WAIT).unwrap(), DawDisconnectReason::RequestTimeout);
    assert!(!openutau.is_connected());
}

#[test]
fn audio_frame_whose_payload_does_not_match_its_hash_is_a_protocol_error() {
    let (openutau, plugin) = pair();
    let pcm = byte_ramp(1024);
    let ended = watch_disconnect(&openutau);
    let wrong_hash = audio::format_hash(audio::hash(&pcm) ^ 0x5a5a5a5a);
    serve_audio(&plugin, pcm);

    let error = openutau.get_audio(&wrong_hash, Some(WAIT)).unwrap_err();

    assert!(matches!(error, DawError::Protocol(_)), "{error:?}");
    assert_eq!(ended.recv_timeout(WAIT).unwrap(), DawDisconnectReason::ProtocolError);
}

#[test]
fn request_without_a_handler_is_refused_at_once() {
    let (openutau, plugin) = pair();
    plugin.set_request_handler(None);

    let result = openutau.send_request(kind::INIT, &DawEmptyPayload {}, Some(Duration::from_secs(30))).unwrap();

    assert!(!result.success);
    assert_eq!(result.error.as_deref(), Some("Unsupported request kind: init"));
}

#[test]
fn handler_that_returns_without_answering_gets_a_failed_envelope() {
    let (openutau, plugin) = pair();
    plugin.set_request_handler(Some(Arc::new(|_| Ok(()))));

    let result = openutau.send_request("mystery", &DawEmptyPayload {}, None).unwrap();

    assert!(!result.success);
    assert_eq!(result.error.as_deref(), Some("Request 'mystery' produced no response."));
}

#[test]
fn refused_audio_pull_fails_without_waiting_for_the_timeout() {
    let (openutau, plugin) = pair();
    plugin.set_request_handler(Some(Arc::new(|request| request.respond(&DawResult::fail("no such hash")))));

    let error = openutau.get_audio("42", Some(WAIT)).unwrap_err();

    assert_eq!(error.to_string(), "Peer refused getAudio for 42: no such hash");
}

#[test]
fn bare_close_ends_the_connection() {
    let (openutau, plugin) = pair();
    let ended = watch_disconnect(&openutau);

    plugin.close();

    assert_eq!(ended.recv_timeout(WAIT).unwrap(), DawDisconnectReason::PluginClosed);
    assert!(!openutau.is_connected());
}

fn manual_clock(start: SystemTime) -> (Arc<Mutex<SystemTime>>, Clock) {
    let now = Arc::new(Mutex::new(start));
    let read = now.clone();
    (now, Arc::new(move || *read.lock().unwrap()))
}

fn fast_heartbeat() -> DawTransportOptions {
    DawTransportOptions {
        heartbeat_poll_interval: Duration::from_millis(20),
        heartbeat_dead_threshold: Duration::from_millis(100),
        ..DawTransportOptions::default()
    }
}

#[test]
fn silent_peer_is_declared_dead_after_the_heartbeat_threshold() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let (now, clock) = manual_clock(t0);
    let (openutau, _plugin) = pair_with(fast_heartbeat(), clock, DawTransportOptions::default());
    let ended = watch_disconnect(&openutau);

    *now.lock().unwrap() = t0 + Duration::from_secs(30);

    assert_eq!(ended.recv_timeout(WAIT).unwrap(), DawDisconnectReason::HeartbeatTimeout);
}

#[test]
fn pings_keep_the_connection_alive() {
    let t0 = SystemTime::UNIX_EPOCH + Duration::from_secs(1_767_225_600);
    let (now, clock) = manual_clock(t0);
    let (openutau, plugin) = pair_with(fast_heartbeat(), clock, DawTransportOptions::default());

    for tick in 1..=6u64 {
        *now.lock().unwrap() = t0 + Duration::from_millis(80 * tick);
        plugin.send_notification(kind::PING, &DawEmptyPayload {}).unwrap();
        std::thread::sleep(Duration::from_millis(30));
    }

    assert!(openutau.is_connected());
}

#[test]
fn dead_connection_fails_every_outstanding_wait() {
    let (openutau, plugin) = pair();
    never_answer(&plugin);
    let waiting = openutau.clone();
    let pending = std::thread::spawn(move || {
        waiting.send_request(kind::INIT, &DawEmptyPayload {}, Some(Duration::from_secs(30)))
    });
    std::thread::sleep(Duration::from_millis(100));

    plugin.dispose();

    assert!(pending.join().unwrap().is_err());
    assert!(!openutau.is_connected());
}

#[test]
fn answering_a_request_twice_is_refused() {
    let (openutau, plugin) = pair();
    let (sender, second) = mpsc::channel();
    let sender = Mutex::new(sender);
    plugin.set_request_handler(Some(Arc::new(move |request| {
        request.respond(&DawResult::ok())?;
        let again = request.respond(&DawResult::ok());
        let _ = sender.lock().unwrap().send(matches!(again, Err(DawError::InvalidOperation(_))));
        Ok(())
    })));

    openutau.send_request(kind::INIT, &DawEmptyPayload {}, None).unwrap();

    assert!(second.recv_timeout(WAIT).unwrap());
}
