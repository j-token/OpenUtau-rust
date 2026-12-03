//! `Integrations/VLabelerClient`: opens a singer, and an oto in it, in vLabeler.
//!
//! vLabeler listens on a ZeroMQ REP socket. The original talks to it with NetMQ; this speaks the
//! few ZMTP 3.0 frames a REQ socket needs (greeting, NULL handshake, one request and its reply)
//! over a plain TCP stream.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use openutau_core::ustx::{SingerRef, UOto};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use serde_json::json;

const ADDRESS: ([u8; 4], u16) = ([127, 0, 0, 1], 32342);
const REPLY_TIMEOUT: Duration = Duration::from_millis(1000);
const START_ATTEMPTS: usize = 50;

/// `GotoOto`: starts vLabeler when it doesn't answer, then asks it to open the singer's newest
/// project (or a new one) at `oto`.
pub fn goto_oto(singer: &SingerRef, oto: Option<&UOto>) -> Result<()> {
    if !try_start()? {
        bail!("Failed to start vLabeler");
    }
    let request = open_or_create_request(singer, oto)?;
    if request_reply(&request.to_string()).is_err() {
        log::warn!("Failed to OpenOrCreate with vLabeler");
    }
    Ok(())
}

fn try_start() -> Result<bool> {
    if heartbeat() {
        return Ok(true);
    }
    let path = preferences::get().v_labeler_path.clone();
    if !Path::new(&path).exists() {
        bail!("Cannot find file {path}.");
    }
    std::process::Command::new(&path).spawn().with_context(|| format!("Failed to start {path}"))?;
    log::info!("Starting vLabeler.");
    for _ in 0..START_ATTEMPTS {
        if heartbeat() {
            log::info!("vLabeler started.");
            return Ok(true);
        }
        // NetMQ waits out the reply timeout even while nothing listens; a refused connection
        // here returns at once.
        std::thread::sleep(REPLY_TIMEOUT);
    }
    log::warn!("Unable to start vLabeler.");
    Ok(false)
}

fn heartbeat() -> bool {
    request_reply(&json!({ "type": "Heartbeat", "sentAt": epoch_ms() }).to_string()).is_ok()
}

fn open_or_create_request(singer: &SingerRef, oto: Option<&UOto>) -> Result<serde_json::Value> {
    let location = singer.location();
    let newest_project = std::fs::read_dir(&location)?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|ext| ext == "lbp"))
        .max_by_key(|path| path.metadata().and_then(|m| m.modified()).ok());
    let project_name = newest_project.and_then(|path| path.file_name().map(|name| name.to_string_lossy().into_owned()));
    let cache_directory = PathManager::inst().cache_path.join(format!("vlabeler-{:08x}", xxhash_rust::xxh32::xxh32(singer.id().as_bytes(), 0)));
    let goto_entry = oto.map(|oto| json!({ "parentFolderName": oto.set.replace('\\', "/"), "entryName": oto.alias }));
    Ok(json!({
        "type": "OpenOrCreate",
        "projectFile": Path::new(&location).join(project_name.as_deref().unwrap_or("_vlabeler.lbp")),
        "gotoEntryByName": goto_entry,
        "newProjectArgs": {
            "labelerName": "utau-singer.default",
            "sampleDirectory": null,
            "cacheDirectory": cache_directory,
            "labelerParams": { "useRootDirectory": { "type": "boolean", "value": true } },
            "pluginName": null,
            "pluginParams": null,
            "inputFile": null,
            "encoding": singer.text_file_encoding().encoding().name().to_lowercase(),
            "autoExport": true,
        },
        "sentAt": epoch_ms(),
    }))
}

/// `DateTime.Now - 1970-01-01 UTC`: the original subtracts a UTC epoch from local time, so the
/// value is off by the UTC offset. vLabeler only logs it.
fn epoch_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_millis() as i64)
}

/// One REQ round trip: connects, sends `request` and waits [`REPLY_TIMEOUT`] for the reply.
fn request_reply(request: &str) -> Result<String> {
    let address = SocketAddr::from(ADDRESS);
    let mut stream = TcpStream::connect_timeout(&address, REPLY_TIMEOUT)?;
    stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
    stream.set_write_timeout(Some(REPLY_TIMEOUT))?;
    handshake(&mut stream)?;
    write_frame(&mut stream, FLAG_MORE, &[])?;
    write_frame(&mut stream, 0, request.as_bytes())?;
    loop {
        let (flags, body) = read_frame(&mut stream)?;
        if flags & FLAG_COMMAND != 0 || body.is_empty() {
            continue;
        }
        return Ok(String::from_utf8_lossy(&body).into_owned());
    }
}

const FLAG_MORE: u8 = 0x01;
const FLAG_LONG: u8 = 0x02;
const FLAG_COMMAND: u8 = 0x04;

fn greeting() -> [u8; 64] {
    let mut greeting = [0u8; 64];
    greeting[0] = 0xFF;
    greeting[9] = 0x7F;
    greeting[10] = 3;
    greeting[12..16].copy_from_slice(b"NULL");
    greeting
}

fn ready_command() -> Vec<u8> {
    let mut body = vec![5];
    body.extend_from_slice(b"READY");
    body.push(11);
    body.extend_from_slice(b"Socket-Type");
    body.extend_from_slice(&3u32.to_be_bytes());
    body.extend_from_slice(b"REQ");
    body
}

/// Greetings both ways, then READY both ways. The peer's READY is read and not checked.
fn handshake(stream: &mut TcpStream) -> Result<()> {
    stream.write_all(&greeting())?;
    let mut peer = [0u8; 64];
    stream.read_exact(&mut peer)?;
    if peer[0] != 0xFF || peer[9] & 0x01 != 0x01 || peer[10] < 3 {
        bail!("Not a ZMTP 3 peer");
    }
    write_frame(stream, FLAG_COMMAND, &ready_command())?;
    let (flags, _) = read_frame(stream)?;
    if flags & FLAG_COMMAND == 0 {
        bail!("Expected the peer's READY");
    }
    Ok(())
}

fn write_frame(stream: &mut impl Write, flags: u8, body: &[u8]) -> Result<()> {
    let mut frame = Vec::with_capacity(body.len() + 9);
    if body.len() > u8::MAX as usize {
        frame.push(flags | FLAG_LONG);
        frame.extend_from_slice(&(body.len() as u64).to_be_bytes());
    } else {
        frame.push(flags);
        frame.push(body.len() as u8);
    }
    frame.extend_from_slice(body);
    stream.write_all(&frame)?;
    Ok(())
}

fn read_frame(stream: &mut impl Read) -> Result<(u8, Vec<u8>)> {
    let mut flags = [0u8; 1];
    stream.read_exact(&mut flags)?;
    let length = if flags[0] & FLAG_LONG != 0 {
        let mut length = [0u8; 8];
        stream.read_exact(&mut length)?;
        u64::from_be_bytes(length)
    } else {
        let mut length = [0u8; 1];
        stream.read_exact(&mut length)?;
        length[0] as u64
    };
    let mut body = vec![0u8; usize::try_from(length)?];
    stream.read_exact(&mut body)?;
    Ok((flags[0], body))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_frame_carries_an_eight_byte_length() {
        let body = vec![b'x'; 300];
        let mut frame = Vec::new();

        write_frame(&mut frame, 0, &body).unwrap();

        assert_eq!(&frame[..9], &[FLAG_LONG, 0, 0, 0, 0, 0, 0, 1, 44]);
        assert_eq!(read_frame(&mut frame.as_slice()).unwrap(), (FLAG_LONG, body));
    }

    #[test]
    fn a_request_reaches_a_rep_peer_and_its_reply_comes_back() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut greeting_in = [0u8; 64];
            stream.read_exact(&mut greeting_in).unwrap();
            stream.write_all(&greeting()).unwrap();
            read_frame(&mut stream).unwrap();
            write_frame(&mut stream, FLAG_COMMAND, &ready_command()).unwrap();
            let delimiter = read_frame(&mut stream).unwrap();
            let (_, request) = read_frame(&mut stream).unwrap();
            write_frame(&mut stream, FLAG_MORE, &[]).unwrap();
            write_frame(&mut stream, 0, b"pong").unwrap();
            (delimiter, request)
        });
        let mut stream = TcpStream::connect(address).unwrap();

        handshake(&mut stream).unwrap();
        write_frame(&mut stream, FLAG_MORE, &[]).unwrap();
        write_frame(&mut stream, 0, b"ping").unwrap();
        let (_, reply_delimiter) = read_frame(&mut stream).unwrap();
        let (_, reply) = read_frame(&mut stream).unwrap();

        let (delimiter, request) = peer.join().unwrap();
        assert_eq!(delimiter, (FLAG_MORE, Vec::new()));
        assert_eq!(request, b"ping");
        assert!(reply_delimiter.is_empty());
        assert_eq!(reply, b"pong");
    }
}
