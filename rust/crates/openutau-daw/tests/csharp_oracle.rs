//! Wire compatibility against bytes the C# implementation produced. `fixtures/csharp_oracle.txt`
//! is the output of `oracle/Program.cs`, a console that links the shipping `DawMessages.cs` and
//! `DawTransport.cs`; regenerate it with `dotnet run -c Release > csharp_oracle.txt` there.

use std::collections::HashMap;
use std::io::{Cursor, Read, Write};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use base64::Engine;
use openutau_daw::audio;
use openutau_daw::json;
use openutau_daw::messages::{
    kind, BpmNotification, DawEmptyPayload, DawPartLayout, DawTrackInfo, GetAudioRequest, InitRequest,
    InitResponse, PlayheadNotification, UpdatePartLayoutRequest, UpdatePartLayoutResponse,
    UpdateProjectInfoNotification, UpdateTracksNotification, UpdateUstxNotification,
};
use openutau_daw::server_finder::DawServerInfo;
use openutau_daw::transport::{system_clock, DawTransport, DawTransportOptions, FrameReader};
use openutau_daw::{DawApiVersion, DawResult};

/// The oracle's lines in file order; keys repeat where two inputs print alike.
fn oracle_lines() -> Vec<(String, String)> {
    let text = include_str!("fixtures/csharp_oracle.txt");
    text.lines()
        .map(|line| {
            let (key, value) = line.split_once('\t').expect("key<TAB>value");
            (key.to_string(), value.to_string())
        })
        .collect()
}

fn oracle() -> HashMap<String, String> {
    oracle_lines().into_iter().collect()
}

fn with_prefix(prefix: &str) -> Vec<(String, String)> {
    oracle_lines()
        .into_iter()
        .filter_map(|(key, value)| key.strip_prefix(prefix).map(|input| (input.to_string(), value)))
        .collect()
}

fn decode(value: &str) -> Vec<u8> {
    base64::engine::general_purpose::STANDARD.decode(value).unwrap()
}

fn track(name: &str, volume: f64, pan: f64, muted: bool, singer: Option<&str>, engine: Option<&str>) -> DawTrackInfo {
    DawTrackInfo {
        name: name.into(),
        volume,
        pan,
        muted,
        singer: singer.map(Into::into),
        engine: engine.map(Into::into),
    }
}

#[test]
fn message_json_matches_system_text_json_byte_for_byte() {
    let oracle = oracle();
    let tricky = "name: test\n<&>'+`\"\\/ \u{E9} \u{3042}\u{1F600}\u{2028}\u{1}\u{7F}\t\r\u{8}\u{C}";
    let layout = UpdatePartLayoutRequest {
        parts: vec![
            DawPartLayout { track_no: 0, start_ms: 1200.0, end_ms: 8400.0, audio_hash: "13507256038857166760".into() },
            DawPartLayout { track_no: 1, start_ms: 0.1, end_ms: 1234.5678, audio_hash: "1".into() },
        ],
    };
    let tracks_v12 = UpdateTracksNotification {
        tracks: vec![
            track("Lead", -3.0, -20.0, false, Some("Test Singer"), Some("DIFFSINGER")),
            track("Harmony", 0.0, 15.0, true, Some(""), Some("")),
        ],
    };
    let tracks_v11 = UpdateTracksNotification { tracks: vec![track("Lead", -3.5, 0.0, true, None, None)] };
    let server_info =
        DawServerInfo { port: 52341, name: "OpenUtau Bridge (Track 1)".into(), api_version: "1.2".into() };

    let produced = [
        ("json.init", json::to_string(&InitRequest { ustx: tricky.into() })),
        ("json.initResponse", json::to_string(&InitResponse::default())),
        ("json.updateUstx", json::to_string(&UpdateUstxNotification { ustx: "a".into() })),
        ("json.layout", json::to_string(&layout)),
        ("json.layoutEmpty", json::to_string(&UpdatePartLayoutRequest::default())),
        (
            "json.layoutResponse",
            json::to_string(&UpdatePartLayoutResponse { missing_audios: vec!["1".into(), "2".into()] }),
        ),
        ("json.getAudio", json::to_string(&GetAudioRequest { hash: "42".into() })),
        ("json.tracksV12", json::to_string(&tracks_v12)),
        ("json.tracksV11", json::to_string(&tracks_v11)),
        (
            "json.projectInfo",
            json::to_string(&UpdateProjectInfoNotification { name: "my song".into(), saved: true }),
        ),
        ("json.playhead", json::to_string(&PlayheadNotification { position_ms: 12500.0, playing: false })),
        ("json.bpm", json::to_string(&BpmNotification { bpm: 137.5 })),
        ("json.empty", json::to_string(&DawEmptyPayload {})),
        ("json.ok", json::to_string(&DawResult::ok())),
        ("json.okData", json::to_string(&DawResult::ok_with(&InitResponse { api_version: "1.2".into() }))),
        ("json.fail", json::to_string(&DawResult::fail("no such hash"))),
        ("json.serverInfo", json::to_string(&server_info)),
    ];

    for (key, rust) in produced {
        assert_eq!(rust, oracle[key], "{key}");
    }
}

#[test]
fn doubles_are_written_like_system_text_json() {
    let cases = with_prefix("double.");
    assert_eq!(cases.len(), 31);

    for (input, expected) in cases {
        let value: f64 = input.parse().unwrap();

        assert_eq!(json::to_string(&BpmNotification { bpm: value }), expected, "{input}");
    }
}

fn describe_envelope(input: &str) -> String {
    match DawResult::parse(input) {
        Err(_) => "EXC:JsonException".into(),
        Ok(None) => "NULL".into(),
        Ok(Some(result)) => format!(
            "success={} data={} error={}",
            if result.success { "True" } else { "False" },
            result.data.as_ref().map_or("<none>", |d| d.get()),
            result.error.as_deref().unwrap_or("<null>")
        ),
    }
}

#[test]
fn envelopes_parse_like_system_text_json() {
    for (input, expected) in with_prefix("envelope.") {
        assert_eq!(describe_envelope(&input), expected, "{input}");
    }
}

fn describe_number(value: f64) -> String {
    if value.is_nan() {
        "NaN".into()
    } else if value == f64::INFINITY {
        "Infinity".into()
    } else if value == f64::NEG_INFINITY {
        "-Infinity".into()
    } else {
        json::format_double(value)
    }
}

#[test]
fn playheads_parse_like_system_text_json() {
    for (input, expected) in with_prefix("playhead.") {
        let described = match serde_json::from_str::<PlayheadNotification>(&input) {
            Err(_) => "EXC:JsonException".into(),
            Ok(note) => format!("{} {}", describe_number(note.position_ms), if note.playing { "True" } else { "False" }),
        };

        assert_eq!(described, expected, "{input}");
    }
}

/// The C# record keeps a JSON `null` name as null; this port reads it as "", which every use
/// site (the name fallback and the UI) treats the same.
#[test]
fn server_infos_parse_like_system_text_json_with_null_read_as_empty() {
    let parse = |text: &str| serde_json::from_str::<DawServerInfo>(text).ok();

    assert_eq!(
        parse(r#"{"port":52341,"name":"x","apiVersion":"1.2"}"#),
        Some(DawServerInfo { port: 52341, name: "x".into(), api_version: "1.2".into() })
    );
    assert_eq!(parse(r#"{"port":"52341"}"#), None);
    assert_eq!(parse(r#"{"port":1.5}"#), None);
    assert_eq!(
        parse(r#"{"port":70000,"name":null}"#),
        Some(DawServerInfo { port: 70000, name: "".into(), api_version: "".into() })
    );
    assert_eq!(parse(r#"{"port": "#), None);
    assert_eq!(with_prefix("serverInfo.").len(), 5);
}

#[test]
fn versions_parse_like_the_csharp_try_parse() {
    for (input, expected) in with_prefix("version.") {
        let described = DawApiVersion::try_parse(&input).map_or("false".to_string(), |v| v.to_string());

        assert_eq!(described, expected, "{input:?}");
    }
}

#[test]
fn hashes_and_frame_headers_parse_like_the_csharp_helpers() {
    let hashes: Vec<_> = with_prefix("hash.").into_iter().filter(|(input, _)| !input.starts_with(char::is_alphabetic)).collect();
    assert_eq!(hashes.len(), 9);
    for (input, expected) in hashes {
        let described = audio::try_parse_hash(&input).map_or("false".to_string(), |h| h.to_string());

        assert_eq!(described, expected, "hash {input:?}");
    }
    for (input, expected) in with_prefix("header.") {
        let described =
            audio::try_parse_frame_header(&input).map_or("false".to_string(), |(hash, length)| format!("{hash} {length}"));

        assert_eq!(described, expected, "header {input:?}");
    }
}

#[test]
fn ms_indices_and_hashes_match_the_csharp_values() {
    for (input, expected) in with_prefix("ms.") {
        let ms: f64 = input.parse().unwrap();

        assert_eq!(audio::ms_to_interleaved_index(ms).to_string(), expected, "{input}");
    }
    let oracle = oracle();
    let ramp: Vec<u8> = (0..4096).map(|i| (i % 256) as u8).collect();
    assert_eq!(audio::format_hash(audio::hash(&audio::to_pcm_bytes(&[1.0, -1.0, 0.5]))), oracle["hash.pcm"]);
    assert_eq!(audio::format_hash(audio::hash(&[])), oracle["hash.empty"]);
    assert_eq!(audio::format_hash(audio::hash(&ramp)), oracle["hash.ramp4096"]);
    assert_eq!(audio::build_frame_header("13507256038857166760", 3528000), decode(&oracle["frameHeader"]));
}

const ZERO_UUID: &str = "00000000-0000-0000-0000-000000000000";

/// Reads everything up to the first line that contains `marker`.
fn read_until(stream: &mut TcpStream, received: &mut Vec<u8>, marker: &str) {
    let mut buffer = [0u8; 65536];
    while !String::from_utf8_lossy(received).contains(marker) {
        let read = stream.read(&mut buffer).unwrap();
        assert!(read > 0, "peer closed before sending {marker}");
        received.extend_from_slice(&buffer[..read]);
    }
}

#[test]
fn client_writes_the_same_bytes_as_the_csharp_client() {
    let oracle = oracle();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let transport = DawTransport::connect(port, DawTransportOptions::default(), system_clock()).unwrap();
    let (mut raw, _) = listener.accept().unwrap();

    transport.send_notification(kind::UPDATE_USTX, &UpdateUstxNotification { ustx: "name: a\n\u{3042}".into() }).unwrap();
    let tracks = UpdateTracksNotification { tracks: vec![track("T", -3.0, 10.0, false, Some("S"), Some("CLASSIC"))] };
    transport.send_notification(kind::UPDATE_TRACKS, &tracks).unwrap();
    let layout = UpdatePartLayoutRequest {
        parts: vec![DawPartLayout { track_no: 0, start_ms: 0.0, end_ms: 500.0, audio_hash: "5".into() }],
    };
    let requester = transport.clone();
    let request = std::thread::spawn(move || {
        requester.send_request(kind::UPDATE_PART_LAYOUT, &layout, Some(Duration::from_secs(5))).unwrap()
    });
    let mut received = Vec::new();
    read_until(&mut raw, &mut received, "updatePartLayout");
    let text = String::from_utf8(received.clone()).unwrap();
    let start = text.find("request:").unwrap() + "request:".len();
    let uuid = text[start..start + 36].to_string();
    let reply = format!("response:{uuid} {{\"success\":true,\"data\":{{\"missingAudios\":[\"5\"]}},\"error\":null}}\n");
    raw.write_all(reply.as_bytes()).unwrap();
    let answer = request.join().unwrap();
    transport.close();
    raw.read_to_end(&mut received).unwrap();

    let answer_text = format!("{} {}", if answer.success { "True" } else { "False" }, answer.data.unwrap().get());
    assert_eq!(answer_text, oracle["client.answer"]);
    let transcript = String::from_utf8(received).unwrap().replace(&uuid, ZERO_UUID);
    assert_eq!(transcript.into_bytes(), decode(&oracle["client.transcript"]));
}

#[test]
fn plugin_side_writes_the_same_bytes_as_the_csharp_transport() {
    let oracle = oracle();
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut raw = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
    let (accepted, _) = listener.accept().unwrap();
    let plugin = DawTransport::adopt(accepted, DawTransportOptions::default(), system_clock()).unwrap();
    let ramp: Vec<u8> = (0..4096).map(|i| (i % 256) as u8).collect();
    let ramp_hash = audio::format_hash(audio::hash(&ramp));
    let missing = ramp_hash.clone();
    plugin.set_request_handler(Some(Arc::new(move |request| match request.kind.as_str() {
        kind::GET_AUDIO => request.respond_with_audio(&request.read_payload::<GetAudioRequest>()?.hash, &ramp),
        kind::INIT => request.respond(&DawResult::ok_with(&InitResponse { api_version: "1.2".into() })),
        kind::UPDATE_PART_LAYOUT => {
            request.respond(&DawResult::ok_with(&UpdatePartLayoutResponse { missing_audios: vec![missing.clone()] }))
        }
        _ => Ok(()),
    })));
    let mut send = |line: String| {
        raw.write_all(format!("{line}\n").as_bytes()).unwrap();
        std::thread::sleep(Duration::from_millis(150));
    };

    send("request:11111111-1111-1111-1111-111111111111:init {\"ustx\":\"x\"}".into());
    send("request:22222222-2222-2222-2222-222222222222:updatePartLayout {\"parts\":[]}".into());
    send(format!("request:33333333-3333-3333-3333-333333333333:getAudio {{\"hash\":\"{ramp_hash}\"}}"));
    send("request:44444444-4444-4444-4444-444444444444:mystery {}".into());
    plugin.send_notification(kind::PING, &DawEmptyPayload {}).unwrap();
    plugin.send_notification(kind::PLAYHEAD, &PlayheadNotification { position_ms: 12500.0, playing: true }).unwrap();
    plugin.send_notification(kind::BPM, &BpmNotification { bpm: 137.5 }).unwrap();
    plugin.send_notification(kind::PLAYBACK_STARTED, &DawEmptyPayload {}).unwrap();
    std::thread::sleep(Duration::from_millis(150));
    plugin.close();
    let mut received = Vec::new();
    raw.read_to_end(&mut received).unwrap();

    assert_eq!(received, decode(&oracle["plugin.transcript"]));
}

#[test]
fn frame_reader_splits_the_csharp_plugin_transcript_into_lines_and_a_frame() {
    let mut reader = FrameReader::new(Cursor::new(decode(&oracle()["plugin.transcript"])));

    assert!(reader.read_line().unwrap().unwrap().starts_with("response:11111111-"));
    assert!(reader.read_line().unwrap().unwrap().starts_with("response:22222222-"));
    assert_eq!(reader.read_line().unwrap().unwrap(), "audio 1111936925623318180 4096");
    let frame = reader.read_exactly(4096).unwrap();
    assert_eq!(audio::hash(&frame), 1111936925623318180);
    assert_eq!(
        reader.read_line().unwrap().unwrap(),
        "response:44444444-4444-4444-4444-444444444444 \
         {\"success\":false,\"data\":null,\"error\":\"Request \\u0027mystery\\u0027 produced no response.\"}"
    );
    assert_eq!(reader.read_line().unwrap().unwrap(), "notification:ping {}");
    assert_eq!(reader.read_line().unwrap().unwrap(), "notification:playhead {\"positionMs\":12500,\"playing\":true}");
    assert_eq!(reader.read_line().unwrap().unwrap(), "notification:bpm {\"bpm\":137.5}");
    assert_eq!(reader.read_line().unwrap().unwrap(), "notification:playbackStarted {}");
    assert_eq!(reader.read_line().unwrap().unwrap(), "close");
    assert_eq!(reader.read_line().unwrap(), None);
}
