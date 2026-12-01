//! Port of `DawServerFinderTest.cs`: the discovery directory and version verdicts (§4), on
//! temp directories and loopback ports only.

use std::fs;
use std::net::{Ipv4Addr, TcpListener};

use openutau_daw::server_finder::{is_port_alive, DawServerFinder};
use openutau_daw::DawApiVersion;

fn listen() -> TcpListener {
    TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap()
}

fn port_of(listener: &TcpListener) -> i32 {
    listener.local_addr().unwrap().port() as i32
}

/// A port that was bound and released, so nothing answers on it any more.
fn free_port() -> i32 {
    port_of(&listen())
}

fn finder_in(dir: &tempfile::TempDir) -> DawServerFinder {
    DawServerFinder::new(dir.path().join("PluginServers"))
}

#[test]
fn default_directory_is_the_protocol_path() {
    assert_eq!(
        DawServerFinder::default_directory(),
        std::env::temp_dir().join("OpenUtau").join("PluginServers")
    );
}

#[test]
fn missing_directory_scans_empty() {
    let dir = tempfile::tempdir().unwrap();

    assert!(finder_in(&dir).scan(true).is_empty());
}

#[test]
fn live_advertisement_is_found_and_compatible() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    finder.publish("TestPlugin", port_of(&listener), "1.2").unwrap();

    let found = finder.scan(true);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].port(), port_of(&listener));
    assert_eq!(found[0].name(), "TestPlugin");
    assert!(found[0].is_compatible);
}

#[test]
fn published_file_is_the_csharp_json_with_a_byte_order_mark() {
    let dir = tempfile::tempdir().unwrap();
    let finder = finder_in(&dir);

    let path = finder.publish("OpenUtau Bridge (Track 1)", 52341, "1.2").unwrap();

    let mut expected = b"\xEF\xBB\xBF".to_vec();
    expected.extend_from_slice(br#"{"port":52341,"name":"OpenUtau Bridge (Track 1)","apiVersion":"1.2"}"#);
    assert_eq!(fs::read(path).unwrap(), expected);
}

#[test]
fn stale_advertisement_is_deleted() {
    let dir = tempfile::tempdir().unwrap();
    let finder = finder_in(&dir);
    let path = finder.publish("CrashedPlugin", free_port(), "1.2").unwrap();

    assert!(finder.scan(true).is_empty());

    assert!(!path.exists());
}

#[test]
fn stale_advertisement_is_kept_when_sweeping_is_off() {
    let dir = tempfile::tempdir().unwrap();
    let finder = finder_in(&dir);
    let path = finder.publish("CrashedPlugin", free_port(), "1.2").unwrap();

    assert!(finder.scan(false).is_empty());

    assert!(path.exists());
}

#[test]
fn torn_file_is_skipped_and_the_good_one_found() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    finder.publish("Good", port_of(&listener), "1.2").unwrap();
    fs::write(finder.directory.join("torn.json"), "{\"port\": ").unwrap();

    let found = finder.scan(true);

    assert_eq!(found.len(), 1);
    assert_eq!(found[0].name(), "Good");
}

#[test]
fn port_as_string_or_fraction_makes_the_file_unreadable() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    fs::create_dir_all(&finder.directory).unwrap();
    let port = port_of(&listener);
    fs::write(finder.directory.join("string.json"), format!(r#"{{"port":"{port}","apiVersion":"1.2"}}"#)).unwrap();
    fs::write(finder.directory.join("fraction.json"), r#"{"port":1.5,"apiVersion":"1.2"}"#).unwrap();

    assert!(finder.scan(false).is_empty());
}

#[test]
fn unusable_ports_are_skipped() {
    for port in [0, -1, 70000] {
        let dir = tempfile::tempdir().unwrap();
        let finder = finder_in(&dir);
        finder.publish("Broken", port, "1.2").unwrap();

        assert!(finder.scan(true).is_empty(), "port {port}");
    }
}

#[test]
fn incompatible_major_is_listed_but_refused() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    finder.publish("FuturePlugin", port_of(&listener), "2.0").unwrap();

    let found = finder.scan(true);

    assert_eq!(found.len(), 1);
    assert!(!found[0].is_compatible);
    assert_eq!(found[0].version.major, 2);
}

#[test]
fn newer_minor_still_connects() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    finder.publish("NewerPlugin", port_of(&listener), "1.7").unwrap();

    assert!(finder.scan(true)[0].is_compatible);
}

#[test]
fn unparseable_version_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    finder.publish("MysteryPlugin", port_of(&listener), "not-a-version").unwrap();

    assert!(!finder.scan(true)[0].is_compatible);
}

#[test]
fn missing_or_null_name_falls_back_to_the_file_name() {
    let dir = tempfile::tempdir().unwrap();
    let listener = listen();
    let finder = finder_in(&dir);
    fs::create_dir_all(&finder.directory).unwrap();
    let port = port_of(&listener);
    fs::write(finder.directory.join("AnonymousPlugin.json"), format!(r#"{{"port":{port},"apiVersion":"1.0"}}"#))
        .unwrap();

    let found = finder.scan(true);

    assert_eq!(found[0].name(), "AnonymousPlugin");

    fs::write(
        finder.directory.join("AnonymousPlugin.json"),
        format!(r#"{{"port":{port},"name":null,"apiVersion":"1.0"}}"#),
    )
    .unwrap();
    assert_eq!(finder.scan(true)[0].name(), "AnonymousPlugin");
}

#[test]
fn port_probe_tells_bound_from_free() {
    let listener = listen();

    assert!(is_port_alive(port_of(&listener) as u16));
    assert!(!is_port_alive(free_port() as u16));
}

#[test]
fn remove_deletes_the_advertisement() {
    let dir = tempfile::tempdir().unwrap();
    let finder = finder_in(&dir);
    let path = finder.publish("Departing", 1, "1.2").unwrap();

    finder.remove(&path);

    assert!(!path.exists());
}

#[test]
fn version_compatibility_depends_on_the_major_only() {
    let cases = [("1.0", 1, 0, true), ("1.4", 1, 4, true), ("2.0", 2, 0, false), ("0.9", 0, 9, false)];
    for (text, major, minor, compatible) in cases {
        let version = DawApiVersion::try_parse(text).unwrap();

        assert_eq!((version.major, version.minor), (major, minor), "{text}");
        assert_eq!(version.is_compatible_with(DawApiVersion::CURRENT), compatible, "{text}");
    }
}

#[test]
fn malformed_versions_do_not_parse() {
    let texts = [
        "", "1", "1.x", "x.0", " 1.2", "1.2 ", "+1.2", "1.-2", "1.2.3", "\u{FF11}.\u{FF12}", "99999999999.1", "1.",
        ".1",
    ];
    for text in texts {
        assert_eq!(DawApiVersion::try_parse(text), None, "{text:?}");
    }
}

#[test]
fn version_with_leading_zeros_parses_like_int_parse() {
    assert_eq!(DawApiVersion::try_parse("01.02"), Some(DawApiVersion { major: 1, minor: 2 }));
}
