//! `EnunuClient`: one request and reply over a ZeroMQ REQ socket.
//!
//! The server is a pyzmq REP socket. The REQ side of ZMTP 3.0 with the NULL mechanism is small
//! enough to speak directly over TCP: greeting, READY, an empty delimiter frame, then the message.

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;

const RECONNECT_INTERVAL: Duration = Duration::from_millis(100);
const FLAG_MORE: u8 = 0x01;
const FLAG_LONG: u8 = 0x02;
const FLAG_COMMAND: u8 = 0x04;

fn greeting() -> [u8; 64] {
    let mut greeting = [0u8; 64];
    greeting[0] = 0xff;
    greeting[9] = 0x7f;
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
    let mut frame = vec![FLAG_COMMAND, body.len() as u8];
    frame.extend_from_slice(&body);
    frame
}

fn message_frame(body: &[u8], more: bool) -> Vec<u8> {
    let more = if more { FLAG_MORE } else { 0 };
    let mut frame = Vec::with_capacity(body.len() + 9);
    if body.len() > 255 {
        frame.push(more | FLAG_LONG);
        frame.extend_from_slice(&(body.len() as u64).to_be_bytes());
    } else {
        frame.push(more);
        frame.push(body.len() as u8);
    }
    frame.extend_from_slice(body);
    frame
}

struct Frame {
    flags: u8,
    body: Vec<u8>,
}

fn read_frame(stream: &mut TcpStream) -> io::Result<Frame> {
    let mut flags = [0u8; 1];
    stream.read_exact(&mut flags)?;
    let flags = flags[0];
    let size = if flags & FLAG_LONG != 0 {
        let mut size = [0u8; 8];
        stream.read_exact(&mut size)?;
        u64::from_be_bytes(size) as usize
    } else {
        let mut size = [0u8; 1];
        stream.read_exact(&mut size)?;
        size[0] as usize
    };
    let mut body = vec![0u8; size];
    stream.read_exact(&mut body)?;
    Ok(Frame { flags, body })
}

/// Reads frames until the last one of a message, skipping commands (heartbeats).
fn read_message(stream: &mut TcpStream) -> io::Result<Vec<Vec<u8>>> {
    let mut parts = Vec::new();
    loop {
        let frame = read_frame(stream)?;
        if frame.flags & FLAG_COMMAND != 0 {
            continue;
        }
        let more = frame.flags & FLAG_MORE != 0;
        parts.push(frame.body);
        if !more {
            return Ok(parts);
        }
    }
}

fn remaining(deadline: Instant) -> io::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "timed out"))
}

/// A REQ socket keeps reconnecting until the server is up, so a refused connection is retried
/// until the deadline.
fn connect(addresses: &[SocketAddr], deadline: Instant) -> io::Result<TcpStream> {
    loop {
        for address in addresses {
            if let Ok(stream) = TcpStream::connect_timeout(address, remaining(deadline)?) {
                return Ok(stream);
            }
        }
        std::thread::sleep(RECONNECT_INTERVAL.min(remaining(deadline)?));
    }
}

fn exchange(host: &str, port: &str, request: &[u8], deadline: Instant) -> io::Result<Vec<u8>> {
    let addresses: Vec<SocketAddr> = format!("{host}:{port}").to_socket_addrs()?.collect();
    let mut stream = connect(&addresses, deadline)?;
    stream.set_nodelay(true)?;
    stream.set_read_timeout(Some(remaining(deadline)?))?;
    stream.write_all(&greeting())?;
    let mut peer_greeting = [0u8; 64];
    stream.read_exact(&mut peer_greeting)?;
    if peer_greeting[0] != 0xff || peer_greeting[9] != 0x7f || peer_greeting[10] < 3 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "not a ZMTP 3 peer"));
    }
    stream.write_all(&ready_command())?;
    let ready = read_frame(&mut stream)?;
    if ready.flags & FLAG_COMMAND == 0 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "expected READY"));
    }

    let mut message = message_frame(&[], true);
    message.extend_from_slice(&message_frame(request, false));
    stream.write_all(&message)?;
    stream.set_read_timeout(Some(remaining(deadline)?))?;
    let mut parts = read_message(&mut stream)?;
    let delimiter_position = parts.iter().position(|part| part.is_empty()).map_or(0, |p| p + 1);
    let reply = parts.drain(delimiter_position..).next().unwrap_or_default();
    Ok(reply)
}

/// acoustic_f0 carries the whole f0 array; keep the log readable.
fn abbreviate(request: &str) -> String {
    let length = request.encode_utf16().count();
    if length <= 1000 {
        return request.to_string();
    }
    let head: Vec<u16> = request.encode_utf16().take(1000).collect();
    format!("{}... ({length} chars)", String::from_utf16_lossy(&head))
}

#[derive(Clone)]
pub struct EnunuClient {
    host: String,
}

static CLIENT: once_cell::sync::Lazy<EnunuClient> = once_cell::sync::Lazy::new(|| EnunuClient { host: "localhost".into() });

impl EnunuClient {
    pub fn inst() -> &'static EnunuClient {
        &CLIENT
    }

    #[cfg(test)]
    pub(crate) fn with_host(host: &str) -> EnunuClient {
        EnunuClient { host: host.into() }
    }

    /// Sends a JSON request and returns the raw reply, or `None` when the server does not reply
    /// within `seconds`.
    pub fn send(&self, request: &str, port: &str, seconds: u64) -> Option<String> {
        log::info!("EnunuProcess sending {}", abbreviate(request));
        let deadline = Instant::now() + Duration::from_secs(seconds);
        let message = match exchange(&self.host, port, request.as_bytes(), deadline) {
            Ok(reply) => Some(String::from_utf8_lossy(&reply).into_owned()),
            Err(e) => {
                log::debug!("EnunuProcess got no reply: {e}");
                None
            }
        };
        log::info!("EnunuProcess received {}", message.as_deref().unwrap_or(""));
        message
    }

    /// For the Korean phonemizer, whose timing server listens on 15555. A default response when the
    /// server does not respond.
    pub fn send_request<T: DeserializeOwned + Default>(&self, args: &[&str]) -> anyhow::Result<T> {
        let request = serde_json::to_string(args)?;
        match self.send(&request, "15555", 300) {
            Some(message) if !message.is_empty() => Ok(serde_json::from_str(&message)?),
            _ => Ok(T::default()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    use super::*;

    fn rep_ready() -> Vec<u8> {
        let mut body = vec![5];
        body.extend_from_slice(b"READY");
        body.push(11);
        body.extend_from_slice(b"Socket-Type");
        body.extend_from_slice(&3u32.to_be_bytes());
        body.extend_from_slice(b"REP");
        let mut frame = vec![FLAG_COMMAND, body.len() as u8];
        frame.extend_from_slice(&body);
        frame
    }

    /// A REP peer on a free local port that answers each request with `reply(request)` and
    /// returns the requests it saw.
    pub(crate) fn mock_server(count: usize, reply: impl Fn(&str) -> String + Send + 'static) -> (String, JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port().to_string();
        let handle = std::thread::spawn(move || {
            let mut requests = Vec::new();
            for _ in 0..count {
                let (mut stream, _) = listener.accept().unwrap();
                let mut peer_greeting = [0u8; 64];
                stream.read_exact(&mut peer_greeting).unwrap();
                let mut our_greeting = greeting();
                our_greeting[32] = 1;
                stream.write_all(&our_greeting).unwrap();
                read_frame(&mut stream).unwrap();
                stream.write_all(&rep_ready()).unwrap();
                let parts = read_message(&mut stream).unwrap();
                assert_eq!(parts[0], b"", "REQ sends an empty delimiter first");
                let request = String::from_utf8(parts[1].clone()).unwrap();
                let mut response = message_frame(&[], true);
                response.extend_from_slice(&message_frame(reply(&request).as_bytes(), false));
                stream.write_all(&response).unwrap();
                requests.push(request);
            }
            requests
        });
        (port, handle)
    }

    #[test]
    fn request_and_reply_go_through_a_rep_socket() {
        let (port, server) = mock_server(1, |request| format!("{{\"echo\": {request}}}"));

        let reply = EnunuClient::with_host("127.0.0.1").send("[\"ver_check\"]", &port, 5);

        assert_eq!(reply.as_deref(), Some("{\"echo\": [\"ver_check\"]}"));
        assert_eq!(server.join().unwrap(), vec!["[\"ver_check\"]"]);
    }

    #[test]
    fn long_messages_use_eight_byte_sizes() {
        let long_reply = "x".repeat(1000);
        let expected = long_reply.clone();
        let (port, server) = mock_server(1, move |_| long_reply.clone());
        let request = format!("[{}]", "0,".repeat(400) + "0");

        let reply = EnunuClient::with_host("127.0.0.1").send(&request, &port, 5);

        assert_eq!(reply.as_deref(), Some(expected.as_str()));
        assert_eq!(server.join().unwrap(), vec![request]);
    }

    #[test]
    fn no_server_means_no_reply_after_the_timeout() {
        let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port().to_string();
        let started = Instant::now();

        let reply = EnunuClient::with_host("127.0.0.1").send("[\"ver_check\"]", &port, 1);

        assert!(reply.is_none());
        assert!(started.elapsed() >= Duration::from_millis(900));
    }

    #[test]
    fn long_requests_are_abbreviated_in_the_log() {
        let request = "a".repeat(1200);

        assert_eq!(abbreviate(&request), format!("{}... (1200 chars)", "a".repeat(1000)));
        assert_eq!(abbreviate("short"), "short");
    }
}
