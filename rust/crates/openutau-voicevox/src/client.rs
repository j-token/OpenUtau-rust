//! `VoicevoxClient`: HTTP requests to the VOICEVOX engine.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use parking_lot::Mutex;

/// Gives up quickly when the engine is not running.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);
/// Synthesis of a long phrase can take a while, so the whole request gets more time.
const REQUEST_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// After a connection failure, requests fail immediately for this long instead of connecting again.
const COOLDOWN: Duration = Duration::from_secs(10);

/// `VoicevoxException`.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct VoicevoxError {
    pub message: String,
    #[source]
    pub source: Option<anyhow::Error>,
}

impl VoicevoxError {
    pub fn new(message: impl Into<String>) -> Self {
        Self { message: message.into(), source: None }
    }

    pub fn with_source(message: impl Into<String>, source: anyhow::Error) -> Self {
        Self { message: message.into(), source: Some(source) }
    }
}

/// `VoicevoxURL`.
#[derive(Clone, Debug)]
pub struct VoicevoxUrl {
    pub method: String,
    pub protocol: String,
    pub host: String,
    pub path: String,
    /// Kept in insertion order, as the C# dictionary enumerates it.
    pub query: Vec<(String, String)>,
    pub body: String,
    pub accept: String,
}

impl Default for VoicevoxUrl {
    fn default() -> Self {
        Self {
            method: String::new(),
            protocol: "http://".into(),
            host: "127.0.0.1:50021".into(),
            path: String::new(),
            query: Vec::new(),
            body: String::new(),
            accept: "application/json".into(),
        }
    }
}

impl VoicevoxUrl {
    pub fn new(method: &str, path: &str) -> Self {
        Self { method: method.into(), path: path.into(), ..Default::default() }
    }

    pub fn query(mut self, key: &str, value: impl Into<String>) -> Self {
        self.query.push((key.into(), value.into()));
        self
    }

    pub fn body(mut self, body: String) -> Self {
        self.body = body;
        self
    }

    /// `RequestURL`: the query is appended unescaped, and "?" stays even when it is empty.
    pub fn request_url(&self) -> String {
        format!("{}{}{}", self.protocol, self.host, self.path_and_query())
    }

    fn path_and_query(&self) -> String {
        let query: Vec<String> = self.query.iter().map(|(key, value)| format!("{key}={value}")).collect();
        format!("{}?{}", self.path, query.join("&"))
    }
}

/// A response body as text, wrapped as `{ "json":...}` unless it is a JSON object, and as bytes.
pub type VoicevoxResponse = (String, Vec<u8>);

pub struct VoicevoxClient {
    last_connect_failure: Mutex<Option<Instant>>,
}

static INST: Lazy<VoicevoxClient> = Lazy::new(VoicevoxClient::new);

impl VoicevoxClient {
    pub fn new() -> Self {
        Self { last_connect_failure: Mutex::new(None) }
    }

    pub fn inst() -> &'static VoicevoxClient {
        &INST
    }

    pub fn is_in_cooldown(&self) -> bool {
        self.last_connect_failure.lock().is_some_and(|failed_at| failed_at.elapsed() < COOLDOWN)
    }

    pub fn send_request(&self, url: &VoicevoxUrl) -> Result<VoicevoxResponse, VoicevoxError> {
        if self.is_in_cooldown() {
            return Err(VoicevoxError::new("VOICEVOX engine is not reachable."));
        }
        log::info!("VoicevoxProcess sending {} {}", url.method.to_uppercase(), url.request_url());
        match exchange(url) {
            Ok((status, bytes)) => {
                log::info!("VoicevoxProcess received");
                let mut text = String::from_utf8_lossy(&bytes).into_owned();
                if !text.starts_with('{') || !text.ends_with('}') {
                    text = format!("{{ \"json\":{text}}}");
                }
                log::info!("VoicevoxResponse StatusCode :{status}");
                Ok((text, bytes))
            }
            Err(ExchangeError::Transport(e)) => {
                *self.last_connect_failure.lock() = Some(Instant::now());
                log::error!("Could not connect to the VOICEVOX engine: {e}");
                Err(VoicevoxError::with_source("Could not connect to the VOICEVOX engine.", e))
            }
            Err(ExchangeError::Other(e)) => {
                log::error!("{e:#}");
                Err(VoicevoxError::with_source("VOICEVOX request failed.", e))
            }
        }
    }
}

impl Default for VoicevoxClient {
    fn default() -> Self {
        Self::new()
    }
}

/// `Transport` covers what `HttpClient` reports as `HttpRequestException` or a timeout, which
/// starts the cooldown.
enum ExchangeError {
    Transport(anyhow::Error),
    Other(anyhow::Error),
}

fn exchange(url: &VoicevoxUrl) -> Result<(u16, Vec<u8>), ExchangeError> {
    if url.protocol != "http://" {
        return Err(ExchangeError::Other(anyhow::anyhow!("Unsupported protocol {}", url.protocol)));
    }
    let addresses: Vec<_> = url
        .host
        .to_socket_addrs()
        .map_err(|e| ExchangeError::Transport(e.into()))?
        .collect();
    let deadline = Instant::now() + REQUEST_TIMEOUT;
    let stream = connect(&addresses).map_err(ExchangeError::Transport)?;
    send_and_receive(stream, url, deadline).map_err(ExchangeError::Transport)
}

fn connect(addresses: &[std::net::SocketAddr]) -> anyhow::Result<TcpStream> {
    let mut last_error = None;
    for address in addresses {
        match TcpStream::connect_timeout(address, CONNECT_TIMEOUT) {
            Ok(stream) => return Ok(stream),
            Err(e) => last_error = Some(e),
        }
    }
    Err(last_error.map_or_else(|| anyhow::anyhow!("No address to connect to"), Into::into))
}

fn remaining(deadline: Instant) -> anyhow::Result<Duration> {
    deadline
        .checked_duration_since(Instant::now())
        .filter(|d| !d.is_zero())
        .ok_or_else(|| anyhow::anyhow!("The request timed out"))
}

fn send_and_receive(stream: TcpStream, url: &VoicevoxUrl, deadline: Instant) -> anyhow::Result<(u16, Vec<u8>)> {
    stream.set_write_timeout(Some(remaining(deadline)?))?;
    let request = format!(
        "{} {} HTTP/1.1\r\nHost: {}\r\naccept: {}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        url.method.to_uppercase(),
        url.path_and_query(),
        url.host,
        url.accept,
        url.body.len()
    );
    (&stream).write_all(request.as_bytes())?;
    (&stream).write_all(url.body.as_bytes())?;

    let mut reader = BufReader::new(&stream);
    let read_line = |reader: &mut BufReader<&TcpStream>| -> anyhow::Result<String> {
        stream.set_read_timeout(Some(remaining(deadline)?))?;
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            anyhow::bail!("The connection closed before the response ended");
        }
        Ok(line.trim_end_matches(['\r', '\n']).to_string())
    };
    let status_line = read_line(&mut reader)?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| anyhow::anyhow!("Invalid status line \"{status_line}\""))?;
    let mut content_length = None;
    let mut chunked = false;
    loop {
        let line = read_line(&mut reader)?;
        if line.is_empty() {
            break;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim();
        if name.eq_ignore_ascii_case("content-length") {
            content_length = Some(value.parse::<usize>()?);
        } else if name.eq_ignore_ascii_case("transfer-encoding") && value.eq_ignore_ascii_case("chunked") {
            chunked = true;
        }
    }

    stream.set_read_timeout(Some(remaining(deadline)?))?;
    let body = if chunked {
        let mut body = Vec::new();
        loop {
            let size_line = read_line(&mut reader)?;
            let size_text = size_line.split(';').next().unwrap_or("").trim();
            let size = usize::from_str_radix(size_text, 16)?;
            if size == 0 {
                while !read_line(&mut reader)?.is_empty() {}
                break;
            }
            let start = body.len();
            body.resize(start + size, 0);
            reader.read_exact(&mut body[start..])?;
            read_line(&mut reader)?;
        }
        body
    } else if let Some(length) = content_length {
        let mut body = vec![0; length];
        reader.read_exact(&mut body)?;
        body
    } else {
        let mut body = Vec::new();
        reader.read_to_end(&mut body)?;
        body
    };
    Ok((status, body))
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::thread::JoinHandle;

    use super::*;

    /// A one-request HTTP server; returns the received request line, headers and body.
    pub(crate) fn mock_server(response: Vec<u8>) -> (String, JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let host = listener.local_addr().unwrap().to_string();
        let handle = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(&stream);
            let mut head = String::new();
            let mut content_length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = value.trim().parse().unwrap();
                }
                if line == "\r\n" {
                    break;
                }
                head.push_str(&line);
            }
            let mut body = vec![0; content_length];
            reader.read_exact(&mut body).unwrap();
            (&stream).write_all(&response).unwrap();
            head + &String::from_utf8(body).unwrap()
        });
        (host, handle)
    }

    fn http_response(body: &str) -> Vec<u8> {
        format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len()).into_bytes()
    }

    #[test]
    fn request_url_appends_query_in_order_and_keeps_empty_question_mark() {
        let url = VoicevoxUrl::new("POST", "/initialize_speaker").query("speaker", "3").query("skip_reinit", "False");

        assert_eq!(url.request_url(), "http://127.0.0.1:50021/initialize_speaker?speaker=3&skip_reinit=False");
        assert_eq!(VoicevoxUrl::new("GET", "/singers").request_url(), "http://127.0.0.1:50021/singers?");
    }

    #[test]
    fn json_object_response_is_returned_as_is() {
        let (host, server) = mock_server(http_response("{\"detail\":\"x\"}"));
        let url = VoicevoxUrl { host, ..VoicevoxUrl::new("GET", "/engine_manifest") };

        let (text, bytes) = VoicevoxClient::new().send_request(&url).unwrap();

        assert_eq!(text, "{\"detail\":\"x\"}");
        assert_eq!(bytes, b"{\"detail\":\"x\"}");
        let request = server.join().unwrap();
        assert!(request.starts_with("GET /engine_manifest? HTTP/1.1\r\n"), "{request}");
        assert!(request.contains("accept: application/json\r\n"));
    }

    #[test]
    fn non_object_response_is_wrapped_in_json_field() {
        let (host, server) = mock_server(http_response("[1.5,2]"));
        let url = VoicevoxUrl { host, ..VoicevoxUrl::new("POST", "/sing_frame_f0").query("speaker", "6000").body("{\"a\":1}".into()) };

        let (text, _) = VoicevoxClient::new().send_request(&url).unwrap();

        assert_eq!(text, "{ \"json\":[1.5,2]}");
        let request = server.join().unwrap();
        assert!(request.starts_with("POST /sing_frame_f0?speaker=6000 HTTP/1.1\r\n"));
        assert!(request.ends_with("{\"a\":1}"));
    }

    #[test]
    fn chunked_response_body_is_joined() {
        let response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n4\r\ntrue\r\n0\r\n\r\n".to_vec();
        let (host, _server) = mock_server(response);
        let url = VoicevoxUrl { host, ..VoicevoxUrl::new("GET", "/is_initialized_speaker") };

        let (text, _) = VoicevoxClient::new().send_request(&url).unwrap();

        assert_eq!(text, "{ \"json\":true}");
    }

    #[test]
    fn refused_connection_fails_then_cools_down() {
        let host = {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            listener.local_addr().unwrap().to_string()
        };
        let client = VoicevoxClient::new();
        let url = VoicevoxUrl { host, ..VoicevoxUrl::new("GET", "/singers") };

        let first = client.send_request(&url).unwrap_err();
        let second = client.send_request(&url).unwrap_err();

        assert_eq!(first.message, "Could not connect to the VOICEVOX engine.");
        assert_eq!(second.message, "VOICEVOX engine is not reachable.");
    }
}
