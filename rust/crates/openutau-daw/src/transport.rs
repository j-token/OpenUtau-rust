//! Port of `DawTransport.cs`: one plugin connection over loopback TCP. Read loop, request
//! correlation, write mutex and heartbeat liveness (API.md §3, §5).
//!
//! Symmetric on purpose: OpenUtau and a test peer playing the plugin drive the same type, so
//! the framing exists once.

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{Ipv4Addr, Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use parking_lot::{Condvar, Mutex};
use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;

use crate::audio;
use crate::json;
use crate::messages::{kind, short_type_name, DawError, DawResult, GetAudioRequest};

/// Why a transport stopped; drives the reconnect decision (§12).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DawDisconnectReason {
    /// The peer sent a bare `close`.
    PluginClosed,
    HeartbeatTimeout,
    /// Framing violation. Never retried without a fresh handshake.
    ProtocolError,
    /// A control request outlived its budget, so the peer is wedged.
    RequestTimeout,
    /// The socket ended or faulted.
    StreamClosed,
    LocalClose,
}

/// Protocol timings; defaults are the §3.1 values, tests shorten them.
#[derive(Clone, Debug)]
pub struct DawTransportOptions {
    pub request_timeout: Duration,
    pub heartbeat_poll_interval: Duration,
    pub heartbeat_dead_threshold: Duration,
}

impl Default for DawTransportOptions {
    fn default() -> Self {
        DawTransportOptions {
            request_timeout: Duration::from_secs(10),
            heartbeat_poll_interval: Duration::from_secs(2),
            heartbeat_dead_threshold: Duration::from_secs(15),
        }
    }
}

pub type Clock = Arc<dyn Fn() -> SystemTime + Send + Sync>;

pub fn system_clock() -> Clock {
    Arc::new(SystemTime::now)
}

/// Reads both planes off one stream: LF-terminated UTF-8 control lines and exact-length binary
/// payloads, sharing one buffer so a frame partly buffered behind its header is not lost.
pub struct FrameReader<R: Read> {
    stream: R,
    buffer: Vec<u8>,
    start: usize,
    end: usize,
}

/// Guards against a peer that never sends a newline. USTX lines are legitimately multi-MB.
const MAX_LINE_BYTES: usize = 256 * 1024 * 1024;

#[derive(Debug)]
pub enum ReadError {
    Protocol(String),
    Io(io::Error),
}

impl<R: Read> FrameReader<R> {
    pub fn new(stream: R) -> Self {
        FrameReader { stream, buffer: vec![0; 16 * 1024], start: 0, end: 0 }
    }

    /// The next control line, or `None` at a clean end of stream.
    pub fn read_line(&mut self) -> Result<Option<String>, ReadError> {
        loop {
            if let Some(offset) = self.buffer[self.start..self.end].iter().position(|&b| b == b'\n') {
                let newline = self.start + offset;
                let mut line_end = newline;
                // Tolerates CRLF from hand-written or Windows-side test peers.
                if line_end > self.start && self.buffer[line_end - 1] == b'\r' {
                    line_end -= 1;
                }
                let line = String::from_utf8_lossy(&self.buffer[self.start..line_end]).into_owned();
                self.start = newline + 1;
                return Ok(Some(line));
            }
            if self.end - self.start >= MAX_LINE_BYTES {
                return Err(ReadError::Protocol(format!(
                    "Control line exceeded {MAX_LINE_BYTES} bytes without a newline."
                )));
            }
            if !self.fill()? {
                if self.end > self.start {
                    return Err(ReadError::Protocol(format!(
                        "Stream ended mid-line with {} bytes buffered.",
                        self.end - self.start
                    )));
                }
                return Ok(None);
            }
        }
    }

    /// Exactly `count` bytes of a data-plane payload.
    pub fn read_exactly(&mut self, count: usize) -> Result<Vec<u8>, ReadError> {
        let mut payload = Vec::with_capacity(count);
        while payload.len() < count {
            let available = (self.end - self.start).min(count - payload.len());
            if available > 0 {
                payload.extend_from_slice(&self.buffer[self.start..self.start + available]);
                self.start += available;
                continue;
            }
            if !self.fill()? {
                return Err(ReadError::Protocol(format!(
                    "Stream ended after {} of {count} payload bytes.",
                    payload.len()
                )));
            }
        }
        Ok(payload)
    }

    fn fill(&mut self) -> Result<bool, ReadError> {
        if self.start == self.end {
            self.start = 0;
            self.end = 0;
        } else if self.end == self.buffer.len() {
            if self.start > 0 {
                self.buffer.copy_within(self.start..self.end, 0);
                self.end -= self.start;
                self.start = 0;
            } else {
                let doubled = self.buffer.len() * 2;
                self.buffer.resize(doubled, 0);
            }
        }
        loop {
            match self.stream.read(&mut self.buffer[self.end..]) {
                Ok(0) => return Ok(false),
                Ok(read) => {
                    self.end += read;
                    return Ok(true);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(ReadError::Io(e)),
            }
        }
    }
}

enum Reply {
    Envelope(DawResult),
    Frame(Vec<u8>),
}

type ReplySender = Sender<Result<Reply, DawError>>;

pub type NotificationHandler = Arc<dyn Fn(&str, Option<&Value>) + Send + Sync>;
pub type DisconnectedHandler = Arc<dyn Fn(DawDisconnectReason, &str) + Send + Sync>;
/// Serves one inbound request on its own thread. Returning without answering, or with an
/// error, answers with a failed envelope so the peer never waits for its timeout.
pub type RequestHandler = Arc<dyn Fn(&DawInboundRequest) -> Result<(), DawError> + Send + Sync>;

#[derive(Default)]
struct Handlers {
    notification: Option<NotificationHandler>,
    disconnected: Option<DisconnectedHandler>,
    request: Option<RequestHandler>,
}

struct Inner {
    options: DawTransportOptions,
    clock: Clock,
    writer: Mutex<TcpStream>,
    /// A handle that can shut the socket down while a write holds `writer`.
    socket: TcpStream,
    pending_requests: Mutex<HashMap<String, ReplySender>>,
    pending_audio: Mutex<HashMap<String, ReplySender>>,
    last_message: Mutex<SystemTime>,
    stopped: AtomicBool,
    stop_signal: (Mutex<bool>, Condvar),
    handlers: Mutex<Handlers>,
}

#[derive(Clone)]
pub struct DawTransport {
    inner: Arc<Inner>,
}

/// An inbound `request:<uuid>:<kind>`. Exactly one respond method may be called: `getAudio`
/// answers with a data-plane frame, every other kind with an envelope.
pub struct DawInboundRequest {
    transport: DawTransport,
    pub uuid: String,
    pub kind: String,
    pub payload: Option<Value>,
    answered: AtomicBool,
}

impl DawInboundRequest {
    fn is_answered(&self) -> bool {
        self.answered.load(Ordering::SeqCst)
    }

    fn claim(&self) -> Result<(), DawError> {
        if self.answered.swap(true, Ordering::SeqCst) {
            return Err(DawError::InvalidOperation(format!(
                "Request {} ({}) was already answered.",
                self.uuid, self.kind
            )));
        }
        Ok(())
    }

    pub fn respond(&self, result: &DawResult) -> Result<(), DawError> {
        self.claim()?;
        self.transport.send_line(&format!("response:{} {}", self.uuid, json::to_string(result)))
    }

    pub fn respond_with_audio(&self, hash: &str, pcm: &[u8]) -> Result<(), DawError> {
        self.claim()?;
        self.transport.send_audio_frame(hash, pcm)
    }

    pub fn read_payload<T: DeserializeOwned>(&self) -> Result<T, DawError> {
        let Some(payload) = &self.payload else {
            return Err(DawError::Protocol(format!("Request '{}' carried no payload.", self.kind)));
        };
        T::deserialize(payload).map_err(|_| {
            DawError::Protocol(format!(
                "Request '{}' payload could not be read as {}.",
                self.kind,
                short_type_name::<T>()
            ))
        })
    }
}

fn parse_payload(kind: &str, payload: &str) -> Option<Value> {
    if payload.trim().is_empty() {
        return None;
    }
    match serde_json::from_str(payload) {
        Ok(value) => Some(value),
        Err(e) => {
            log::warn!("DAW: malformed JSON payload on '{kind}', treated as empty. {e}");
            None
        }
    }
}

impl DawTransport {
    /// Connects to a plugin listening on loopback and starts the read and heartbeat loops.
    pub fn connect(port: u16, options: DawTransportOptions, clock: Clock) -> Result<DawTransport, DawError> {
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port))?;
        DawTransport::adopt(stream, options, clock)
    }

    /// Wraps an already-accepted socket; the plugin side in tests and conformance tooling.
    pub fn adopt(stream: TcpStream, options: DawTransportOptions, clock: Clock) -> Result<DawTransport, DawError> {
        DawTransport::adopt_with(stream, options, clock, |_| {})
    }

    /// `adopt`, with `configure` run before the read loop starts. A listening side must install
    /// its handlers this way: the peer may send its first request the moment it connects.
    pub fn adopt_with(
        stream: TcpStream,
        options: DawTransportOptions,
        clock: Clock,
        configure: impl FnOnce(&DawTransport),
    ) -> Result<DawTransport, DawError> {
        stream.set_nodelay(true)?;
        let reader = stream.try_clone()?;
        let socket = stream.try_clone()?;
        let now = clock();
        let transport = DawTransport {
            inner: Arc::new(Inner {
                options,
                clock,
                writer: Mutex::new(stream),
                socket,
                pending_requests: Mutex::default(),
                pending_audio: Mutex::default(),
                last_message: Mutex::new(now),
                stopped: AtomicBool::new(false),
                stop_signal: (Mutex::new(false), Condvar::new()),
                handlers: Mutex::default(),
            }),
        };
        configure(&transport);
        let read_loop = transport.clone();
        std::thread::Builder::new().name("daw-read".into()).spawn(move || read_loop.read_loop(reader))?;
        let heartbeat = transport.clone();
        std::thread::Builder::new().name("daw-heartbeat".into()).spawn(move || heartbeat.heartbeat_loop())?;
        Ok(transport)
    }

    pub fn options(&self) -> &DawTransportOptions {
        &self.inner.options
    }

    pub fn is_connected(&self) -> bool {
        !self.inner.stopped.load(Ordering::SeqCst)
    }

    pub fn same_connection(&self, other: &DawTransport) -> bool {
        Arc::ptr_eq(&self.inner, &other.inner)
    }

    /// Every inbound notification, including kinds this version does not know (§5.1).
    pub fn set_notification_handler(&self, handler: Option<NotificationHandler>) {
        self.inner.handlers.lock().notification = handler;
    }

    /// Called once when the connection ends, whatever the cause.
    pub fn set_disconnected_handler(&self, handler: Option<DisconnectedHandler>) {
        self.inner.handlers.lock().disconnected = handler;
    }

    /// Unset means every request is refused with a failed envelope.
    pub fn set_request_handler(&self, handler: Option<RequestHandler>) {
        self.inner.handlers.lock().request = handler;
    }

    fn read_loop(&self, stream: TcpStream) {
        let mut reader = FrameReader::new(stream);
        loop {
            let outcome = match reader.read_line() {
                Ok(None) => {
                    self.stop(DawDisconnectReason::StreamClosed, "Peer closed the socket.");
                    return;
                }
                Ok(Some(line)) => {
                    *self.inner.last_message.lock() = (self.inner.clock)();
                    if audio::is_frame_header(&line) {
                        self.read_audio_frame(&line, &mut reader)
                    } else {
                        self.dispatch_control(&line)
                    }
                }
                Err(e) => Err(e),
            };
            match outcome {
                Ok(()) => {}
                // A local stop shuts the socket down, which is what ends the read here.
                Err(_) if !self.is_connected() => return,
                Err(ReadError::Protocol(message)) => {
                    self.stop(DawDisconnectReason::ProtocolError, &message);
                    return;
                }
                Err(ReadError::Io(e)) => {
                    self.stop(DawDisconnectReason::StreamClosed, &e.to_string());
                    return;
                }
            }
        }
    }

    fn read_audio_frame(&self, header: &str, reader: &mut FrameReader<TcpStream>) -> Result<(), ReadError> {
        let Some((hash, length)) = audio::try_parse_frame_header(header) else {
            return Err(ReadError::Protocol(format!("Malformed audio frame header: '{header}'.")));
        };
        // A short read here is unrecoverable: the stream position is lost.
        let payload = reader.read_exactly(length)?;
        // §5.2: a peer labelling unrelated bytes with the requested hash would otherwise be
        // served as a cache hit, so the payload is verified before any waiter completes.
        if audio::format_hash(audio::hash(&payload)) != hash {
            return Err(ReadError::Protocol(format!("Audio payload does not match its declared hash {hash}.")));
        }
        let waiter = self.inner.pending_audio.lock().remove(&hash);
        match waiter {
            Some(waiter) => {
                let _ = waiter.send(Ok(Reply::Frame(payload)));
            }
            None => log::warn!("DAW: unsolicited audio frame for hash {hash} ({} bytes), dropped.", payload.len()),
        }
        Ok(())
    }

    fn dispatch_control(&self, line: &str) -> Result<(), ReadError> {
        if line == "close" {
            self.stop(DawDisconnectReason::PluginClosed, "Peer sent close.");
            return Ok(());
        }
        let (header, payload) = line.split_once(' ').unwrap_or((line, ""));
        if let Some(uuid) = header.strip_prefix("response:") {
            return self.complete_response(uuid, payload);
        }
        if let Some(kind) = header.strip_prefix("notification:") {
            self.raise_notification(kind, payload);
        } else if header.starts_with("request:") {
            self.serve_request(header, payload);
        } else {
            // Malformed control lines are logged and survived, never fatal (§12).
            log::warn!("DAW: unrecognized control header '{header}', ignored.");
        }
        Ok(())
    }

    fn complete_response(&self, uuid: &str, payload: &str) -> Result<(), ReadError> {
        let Some(waiter) = self.inner.pending_requests.lock().remove(uuid) else {
            log::warn!("DAW: response for unknown request {uuid}, ignored.");
            return Ok(());
        };
        match DawResult::parse(payload) {
            Ok(Some(result)) => {
                let _ = waiter.send(Ok(Reply::Envelope(result)));
                Ok(())
            }
            // The reference client lets a `null` envelope escape its JSON error handling, which
            // drops the connection; matched here so both sides fail the same way.
            Ok(None) => Err(ReadError::Protocol(format!("Empty response envelope for request {uuid}."))),
            Err(_) => {
                let _ = waiter.send(Err(DawError::Protocol(format!(
                    "Malformed response envelope for request {uuid}."
                ))));
                Ok(())
            }
        }
    }

    fn raise_notification(&self, kind: &str, payload: &str) {
        let data = parse_payload(kind, payload);
        let handler = self.inner.handlers.lock().notification.clone();
        let Some(handler) = handler else {
            return;
        };
        let call = std::panic::AssertUnwindSafe(|| handler(kind, data.as_ref()));
        if std::panic::catch_unwind(call).is_err() {
            log::error!("DAW: handler for notification:{kind} panicked.");
        }
    }

    fn serve_request(&self, header: &str, payload: &str) {
        // The kind may itself contain ':', so only the first two separators count.
        let parts: Vec<&str> = header.splitn(3, ':').collect();
        if parts.len() < 3 || parts[1].is_empty() || parts[2].is_empty() {
            log::warn!("DAW: malformed request header '{header}', ignored.");
            return;
        }
        let request = DawInboundRequest {
            transport: self.clone(),
            uuid: parts[1].to_string(),
            kind: parts[2].to_string(),
            payload: parse_payload(parts[2], payload),
            answered: AtomicBool::new(false),
        };
        let handler = self.inner.handlers.lock().request.clone();
        // Handlers may block (audio extraction, a wedged test peer), and the read loop must not.
        let spawned = std::thread::Builder::new().name("daw-request".into()).spawn(move || {
            let Some(handler) = handler else {
                let refusal = DawResult::fail(format!("Unsupported request kind: {}", request.kind));
                if let Err(e) = request.respond(&refusal) {
                    log::warn!("DAW: could not refuse '{}': {e}", request.kind);
                }
                return;
            };
            let outcome = handler(&request);
            if request.is_answered() {
                if let Err(e) = outcome {
                    log::error!("DAW: serving request '{}' failed: {e}", request.kind);
                }
                return;
            }
            let failure = match outcome {
                Ok(()) => DawResult::fail(format!("Request '{}' produced no response.", request.kind)),
                Err(e) => {
                    log::error!("DAW: serving request '{}' failed: {e}", request.kind);
                    DawResult::fail(e.to_string())
                }
            };
            if let Err(e) = request.respond(&failure) {
                log::warn!("DAW: could not report failure of '{}': {e}", request.kind);
            }
        });
        if let Err(e) = spawned {
            log::error!("DAW: could not start a request thread: {e}");
        }
    }

    fn heartbeat_loop(&self) {
        let (lock, signal) = &self.inner.stop_signal;
        loop {
            {
                let mut stopped = lock.lock();
                if *stopped {
                    return;
                }
                signal.wait_for(&mut stopped, self.inner.options.heartbeat_poll_interval);
                if *stopped {
                    return;
                }
            }
            let last = *self.inner.last_message.lock();
            let silence = (self.inner.clock)().duration_since(last).unwrap_or(Duration::ZERO);
            if silence >= self.inner.options.heartbeat_dead_threshold {
                let detail = format!("No message from peer for {:.1}s.", silence.as_secs_f64());
                self.stop(DawDisconnectReason::HeartbeatTimeout, &detail);
                return;
            }
        }
    }

    /// Sends a request and waits for its envelope. A timeout means the connection is dead (§12).
    pub fn send_request<T: Serialize>(
        &self,
        kind: &str,
        payload: &T,
        timeout: Option<Duration>,
    ) -> Result<DawResult, DawError> {
        self.send_request_json(kind, &json::to_string(payload), timeout)
    }

    pub fn send_request_json(&self, kind: &str, payload_json: &str, timeout: Option<Duration>) -> Result<DawResult, DawError> {
        let uuid = uuid::Uuid::new_v4().to_string();
        let (sender, receiver) = mpsc::channel();
        self.inner.pending_requests.lock().insert(uuid.clone(), sender);
        let outcome = self
            .send_line(&format!("request:{uuid}:{kind} {payload_json}"))
            .and_then(|()| self.await_reply(&receiver, timeout, &format!("{kind} request")));
        self.inner.pending_requests.lock().remove(&uuid);
        match outcome? {
            Reply::Envelope(result) => Ok(result),
            Reply::Frame(_) => Err(DawError::Protocol(format!("{kind} request was answered with an audio frame."))),
        }
    }

    /// Sends a request and reads its `data`, failing on a refused envelope.
    pub fn send_request_as<T: DeserializeOwned, P: Serialize>(
        &self,
        kind: &str,
        payload: &P,
        timeout: Option<Duration>,
    ) -> Result<T, DawError> {
        self.send_request(kind, payload, timeout)?.unwrap_data()
    }

    pub fn send_notification<T: Serialize>(&self, kind: &str, payload: &T) -> Result<(), DawError> {
        self.send_notification_json(kind, &json::to_string(payload))
    }

    pub fn send_notification_json(&self, kind: &str, payload_json: &str) -> Result<(), DawError> {
        self.send_line(&format!("notification:{kind} {payload_json}"))
    }

    /// Pulls one audio payload by hash. The reply is a frame, correlated by hash; a failed
    /// envelope on the request's uuid also ends the wait, so a refusing peer costs no timeout.
    pub fn get_audio(&self, hash: &str, timeout: Option<Duration>) -> Result<Vec<u8>, DawError> {
        let uuid = uuid::Uuid::new_v4().to_string();
        let (sender, receiver) = mpsc::channel();
        {
            let mut pending_audio = self.inner.pending_audio.lock();
            if pending_audio.contains_key(hash) {
                return Err(DawError::InvalidOperation(format!(
                    "An audio pull for hash {hash} is already outstanding."
                )));
            }
            pending_audio.insert(hash.to_string(), sender.clone());
        }
        self.inner.pending_requests.lock().insert(uuid.clone(), sender);
        let request = GetAudioRequest { hash: hash.to_string() };
        let outcome = self
            .send_line(&format!("request:{uuid}:{} {}", kind::GET_AUDIO, json::to_string(&request)))
            .and_then(|()| self.await_reply(&receiver, timeout, "getAudio"));
        self.inner.pending_audio.lock().remove(hash);
        self.inner.pending_requests.lock().remove(&uuid);
        match outcome? {
            Reply::Frame(pcm) => Ok(pcm),
            Reply::Envelope(result) => Err(DawError::Protocol(format!(
                "Peer refused getAudio for {hash}: {}",
                result.error.as_deref().unwrap_or("(no error given)")
            ))),
        }
    }

    /// Writes a frame header and its payload under the write mutex, so no control line can
    /// interleave into the payload. Two writes rather than one buffer: copying a legal 256 MiB
    /// frame would double its peak memory.
    pub fn send_audio_frame(&self, hash: &str, pcm: &[u8]) -> Result<(), DawError> {
        if pcm.len() > audio::MAX_FRAME_BYTES {
            return Err(DawError::Protocol(format!(
                "Audio frame of {} bytes exceeds the {}-byte data-plane bound.",
                pcm.len(),
                audio::MAX_FRAME_BYTES
            )));
        }
        let header = audio::build_frame_header(hash, pcm.len());
        self.ensure_connected()?;
        let mut writer = self.inner.writer.lock();
        writer.write_all(&header)?;
        writer.write_all(pcm)?;
        writer.flush()?;
        Ok(())
    }

    /// User-initiated teardown: the bare `close`, then stop (§9).
    pub fn close(&self) {
        if self.is_connected() {
            if let Err(e) = self.send_line("close") {
                log::warn!("DAW: could not send close; tearing down anyway. {e}");
            }
        }
        self.stop(DawDisconnectReason::LocalClose, "Closed locally.");
    }

    pub fn dispose(&self) {
        self.stop(DawDisconnectReason::LocalClose, "Disposed.");
    }

    pub(crate) fn send_line(&self, line: &str) -> Result<(), DawError> {
        self.ensure_connected()?;
        let mut writer = self.inner.writer.lock();
        writer.write_all(format!("{line}\n").as_bytes())?;
        writer.flush()?;
        Ok(())
    }

    fn ensure_connected(&self) -> Result<(), DawError> {
        if self.is_connected() {
            Ok(())
        } else {
            Err(DawError::Protocol("Connection is closed.".into()))
        }
    }

    fn await_reply(
        &self,
        receiver: &mpsc::Receiver<Result<Reply, DawError>>,
        timeout: Option<Duration>,
        what: &str,
    ) -> Result<Reply, DawError> {
        let timeout = timeout.unwrap_or(self.inner.options.request_timeout);
        match receiver.recv_timeout(timeout) {
            Ok(reply) => reply,
            Err(RecvTimeoutError::Timeout) => {
                // A wedged peer can keep pinging forever without answering, so the heartbeat
                // would never notice: stop now so reconnect handling starts.
                let message = format!("{what} timed out after {:.1}s.", timeout.as_secs_f64());
                self.stop(DawDisconnectReason::RequestTimeout, &message);
                Err(DawError::Timeout(message))
            }
            Err(RecvTimeoutError::Disconnected) => {
                Err(DawError::Protocol(format!("Connection closed while waiting for {what}.")))
            }
        }
    }

    /// Ends the connection once and fails every outstanding wait, so no caller hangs.
    fn stop(&self, reason: DawDisconnectReason, detail: &str) {
        if self.inner.stopped.swap(true, Ordering::SeqCst) {
            return;
        }
        log::info!("DAW: disconnected ({reason:?}): {detail}");
        {
            let (lock, signal) = &self.inner.stop_signal;
            *lock.lock() = true;
            signal.notify_all();
        }
        let message = format!("Connection ended ({reason:?}): {detail}");
        let waiters: Vec<ReplySender> = {
            let mut requests = self.inner.pending_requests.lock();
            let mut audio = self.inner.pending_audio.lock();
            requests.drain().map(|(_, w)| w).chain(audio.drain().map(|(_, w)| w)).collect()
        };
        for waiter in waiters {
            let _ = waiter.send(Err(DawError::Protocol(message.clone())));
        }
        if let Err(e) = self.inner.socket.shutdown(Shutdown::Both) {
            log::debug!("DAW: socket shutdown: {e}");
        }
        let handler = self.inner.handlers.lock().disconnected.clone();
        if let Some(handler) = handler {
            let call = std::panic::AssertUnwindSafe(|| handler(reason, detail));
            if std::panic::catch_unwind(call).is_err() {
                log::error!("DAW: disconnected handler panicked.");
            }
        }
    }
}
