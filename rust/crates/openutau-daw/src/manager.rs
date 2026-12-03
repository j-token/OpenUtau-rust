//! Port of `DawManager.cs`: the debounce scheduler, the audio cache and the manager that drives
//! every plugin connection (API.md §7, §9).

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{mpsc, Arc, Weak};
use std::time::{Duration, SystemTime};

use openutau_audio::signal_chain::MixPlanner;
use openutau_core::ustx::{PartId, UPart, UProject, UVoicePart};
use openutau_doc::commands::{
    AddTrackCommand, MoveTrackCommand, RemoveTrackCommand, SetTrackNoCommand, TrackChangePhonemizerCommand,
    TrackChangeRenderSettingCommand, TrackChangeSingerCommand, TrackTextCommand,
};
use openutau_doc::{DocEvent, DocManager, Notification, SubscriberId, UCommand};
use parking_lot::Mutex;
use serde_json::Value;

use crate::audio::{self, PhrasePlacement};
use crate::json;
use crate::messages::{
    kind, serialize_ustx, BpmNotification, DawApiVersion, DawError, DawPartLayout, DawResult, DawTrackInfo,
    GetAudioRequest, InitRequest, InitResponse, PlayheadNotification, UpdatePartLayoutRequest,
    UpdatePartLayoutResponse, UpdateProjectInfoNotification, UpdateTracksNotification, UpdateUstxNotification,
};
use crate::server_finder::DawServer;
use crate::transport::{system_clock, Clock, DawDisconnectReason, DawInboundRequest, DawTransport, DawTransportOptions};

/// What a pending sync covers, in the order §7 requires them sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum DawSyncKind {
    Ustx = 0,
    Tracks = 1,
    PartLayout = 2,
    ProjectInfo = 3,
}

const ALL_SYNC_KINDS: [DawSyncKind; 4] =
    [DawSyncKind::Ustx, DawSyncKind::Tracks, DawSyncKind::PartLayout, DawSyncKind::ProjectInfo];

/// Trailing-edge debounce for the sync streams: 1 s for USTX, tracks and project info, 5 s for
/// the part layout and its audio. Time is passed in, so tests never sleep.
pub struct DawSyncScheduler {
    fast: Duration,
    slow: Duration,
    due: Mutex<HashMap<DawSyncKind, SystemTime>>,
}

impl DawSyncScheduler {
    pub const DEFAULT_FAST_DEBOUNCE: Duration = Duration::from_secs(1);
    pub const DEFAULT_SLOW_DEBOUNCE: Duration = Duration::from_secs(5);

    pub fn new(fast_debounce: Option<Duration>, slow_debounce: Option<Duration>) -> Self {
        DawSyncScheduler {
            fast: fast_debounce.unwrap_or(Self::DEFAULT_FAST_DEBOUNCE),
            slow: slow_debounce.unwrap_or(Self::DEFAULT_SLOW_DEBOUNCE),
            due: Mutex::default(),
        }
    }

    pub fn debounce_for(&self, kind: DawSyncKind) -> Duration {
        if kind == DawSyncKind::PartLayout {
            self.slow
        } else {
            self.fast
        }
    }

    pub fn has_pending(&self) -> bool {
        !self.due.lock().is_empty()
    }

    /// Marks a stream dirty, pushing its due time a full debounce past `now`.
    pub fn touch(&self, kind: DawSyncKind, now: SystemTime) {
        self.due.lock().insert(kind, now + self.debounce_for(kind));
    }

    /// Makes every pending stream due now: the `playbackStarted` flush.
    pub fn flush_pending(&self, now: SystemTime) {
        for due in self.due.lock().values_mut() {
            *due = now;
        }
    }

    pub fn make_due(&self, kind: DawSyncKind, now: SystemTime) {
        self.due.lock().insert(kind, now);
    }

    /// Every stream dirty and due: the post-(re)connect full sync.
    pub fn request_full_sync(&self, now: SystemTime) {
        let mut due = self.due.lock();
        for kind in ALL_SYNC_KINDS {
            due.insert(kind, now);
        }
    }

    pub fn clear(&self) {
        self.due.lock().clear();
    }

    /// Takes the streams whose debounce has elapsed, in send order.
    pub fn try_take(&self, now: SystemTime) -> Vec<DawSyncKind> {
        let mut due = self.due.lock();
        let mut ready: Vec<DawSyncKind> = due.iter().filter(|(_, at)| **at <= now).map(|(kind, _)| *kind).collect();
        ready.sort();
        for kind in &ready {
            due.remove(kind);
        }
        ready
    }
}

impl Default for DawSyncScheduler {
    fn default() -> Self {
        DawSyncScheduler::new(None, None)
    }
}

/// Bounded hash → PCM store. `updatePartLayout` advertises hashes the plugin pulls later, so the
/// bytes outlive the message that named them. A miss is recoverable: the manager re-extracts the
/// audio from the part that owns the hash.
pub struct DawAudioCache {
    capacity_bytes: u64,
    state: Mutex<CacheState>,
}

#[derive(Default)]
struct CacheState {
    entries: HashMap<String, CacheEntry>,
    stamp: u64,
    size_bytes: u64,
}

struct CacheEntry {
    pcm: Arc<Vec<u8>>,
    stamp: u64,
}

impl DawAudioCache {
    /// A three-minute stereo part is roughly 63 MB of float32.
    pub const DEFAULT_CAPACITY_BYTES: u64 = 256 * 1024 * 1024;

    pub fn new(capacity_bytes: u64) -> Self {
        DawAudioCache { capacity_bytes: capacity_bytes.max(1), state: Mutex::default() }
    }

    pub fn size_bytes(&self) -> u64 {
        self.state.lock().size_bytes
    }

    pub fn count(&self) -> usize {
        self.state.lock().entries.len()
    }

    pub fn put(&self, hash: &str, pcm: Arc<Vec<u8>>) {
        let mut state = self.state.lock();
        state.stamp += 1;
        let entry = CacheEntry { stamp: state.stamp, pcm };
        state.size_bytes += entry.pcm.len() as u64;
        if let Some(previous) = state.entries.insert(hash.to_string(), entry) {
            state.size_bytes -= previous.pcm.len() as u64;
        }
        // Keeps one entry whatever its size, so an oversized part can still be served.
        while state.size_bytes > self.capacity_bytes && state.entries.len() > 1 {
            let oldest = state.entries.iter().min_by_key(|(_, e)| e.stamp).map(|(h, _)| h.clone()).expect("not empty");
            let removed = state.entries.remove(&oldest).expect("present");
            state.size_bytes -= removed.pcm.len() as u64;
        }
    }

    pub fn try_get(&self, hash: &str) -> Option<Arc<Vec<u8>>> {
        let mut state = self.state.lock();
        state.stamp += 1;
        let stamp = state.stamp;
        let entry = state.entries.get_mut(hash)?;
        entry.stamp = stamp;
        Some(entry.pcm.clone())
    }

    /// Drops every hash the current layout no longer advertises.
    pub fn retain(&self, keep: &HashSet<String>) {
        let mut state = self.state.lock();
        let dropped: Vec<String> = state.entries.keys().filter(|h| !keep.contains(*h)).cloned().collect();
        for hash in dropped {
            let removed = state.entries.remove(&hash).expect("present");
            state.size_bytes -= removed.pcm.len() as u64;
        }
    }

    pub fn clear(&self) {
        let mut state = self.state.lock();
        state.entries.clear();
        state.size_bytes = 0;
    }
}

impl Default for DawAudioCache {
    fn default() -> Self {
        DawAudioCache::new(Self::DEFAULT_CAPACITY_BYTES)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DawConnectionState {
    Disconnected,
    Connecting,
    Connected,
    Reconnecting,
}

/// One plugin connection as the connection list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct DawConnectionInfo {
    pub port: i32,
    pub name: String,
    pub state: DawConnectionState,
}

pub type DocJob = Box<dyn FnOnce(&mut DocManager) + Send>;

/// Runs work on the thread that owns the `DocManager` (`DocManager.MainScheduler`). Every read
/// of the project, every subscription change and every document notification goes through it.
///
/// The manager waits for most jobs, so its blocking methods (`connect`, `disconnect`,
/// `pump_once`, `sync`) must not be called on the document thread itself.
pub trait DocumentThread: Send + Sync {
    fn post(&self, job: DocJob);
}

/// The phrases of a voice part as `(hash, start ms, end ms)`; `None` when the part cannot be
/// rendered. The default builds them the way the render engine does, so the hashes match the
/// ones the engine registers in the mix planner.
pub type PlacementProvider = Arc<dyn Fn(&UProject, &UVoicePart) -> Option<Vec<PhrasePlacement>> + Send + Sync>;

pub fn render_phrase_placements() -> PlacementProvider {
    Arc::new(|project, part| {
        let track = project.tracks.get(part.track_no)?;
        let phrases = openutau_render::phrases_from_part(project, track, part);
        Some(phrases.iter().map(|p| (p.hash, p.layout.start_ms, p.layout.end_ms)).collect())
    })
}

pub struct DawManagerOptions {
    pub scheduler: DawSyncScheduler,
    pub audio_cache: DawAudioCache,
    /// §3.1: 500 ms, 1 s, 2 s, then give up and tell the user.
    pub reconnect_backoff: Vec<Duration>,
    pub transport_options: DawTransportOptions,
    /// Injectable so debounce tests never sleep.
    pub clock: Clock,
    /// False in tests, which drive `pump_once` by hand.
    pub use_timer_pump: bool,
    pub placements: PlacementProvider,
}

impl Default for DawManagerOptions {
    fn default() -> Self {
        DawManagerOptions {
            scheduler: DawSyncScheduler::default(),
            audio_cache: DawAudioCache::default(),
            reconnect_backoff: DawManager::DEFAULT_RECONNECT_BACKOFF.to_vec(),
            transport_options: DawTransportOptions::default(),
            clock: system_clock(),
            use_timer_pump: true,
            placements: render_phrase_placements(),
        }
    }
}

pub type HandlerId = u64;

struct EventHandlers<T: ?Sized> {
    next_id: AtomicU64,
    list: Mutex<Vec<(HandlerId, Arc<dyn Fn(&T) + Send + Sync>)>>,
}

impl<T: ?Sized> Default for EventHandlers<T> {
    fn default() -> Self {
        EventHandlers { next_id: AtomicU64::new(1), list: Mutex::default() }
    }
}

impl<T: ?Sized> EventHandlers<T> {
    fn add(&self, handler: Arc<dyn Fn(&T) + Send + Sync>) -> HandlerId {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        self.list.lock().push((id, handler));
        id
    }

    fn remove(&self, id: HandlerId) {
        self.list.lock().retain(|(i, _)| *i != id);
    }

    fn emit(&self, value: &T) {
        let handlers: Vec<_> = self.list.lock().iter().map(|(_, h)| h.clone()).collect();
        for handler in handlers {
            handler(value);
        }
    }
}

struct Connection {
    server: DawServer,
    closing_locally: AtomicBool,
    inner: Mutex<ConnectionInner>,
}

struct ConnectionInner {
    transport: Option<DawTransport>,
    reconnecting: bool,
    /// The init answer's minor (§4.2). Starts at this build's own, so a connection that has not
    /// finished its handshake is treated as fully capable.
    negotiated_minor: i32,
}

impl Connection {
    fn live_transport(&self) -> Option<DawTransport> {
        self.inner.lock().transport.clone().filter(DawTransport::is_connected)
    }

    fn state(&self) -> DawConnectionState {
        let inner = self.inner.lock();
        if inner.transport.as_ref().is_some_and(DawTransport::is_connected) {
            DawConnectionState::Connected
        } else if inner.reconnecting {
            DawConnectionState::Reconnecting
        } else {
            DawConnectionState::Connecting
        }
    }
}

struct ManagerState {
    connections: Vec<Arc<Connection>>,
    /// Advertised hash → the part that produced it, so a cache miss can be re-extracted.
    hash_owners: HashMap<String, PartId>,
    subscribed: bool,
    subscriber: Option<SubscriberId>,
    state: DawConnectionState,
}

/// Drives every plugin connection: the document subscription that marks streams dirty, the
/// debounced sync pump broadcast to all connections, audio serving and per-connection
/// reconnect backoff.
///
/// Each plugin instance in the DAW binds one OpenUtau track, so several connections are
/// expected at once. Project state (scheduler, audio cache, hash owners) is shared; connection
/// state (transport, reconnect ladder) is per connection.
pub struct DawManager {
    document: Arc<dyn DocumentThread>,
    planner: Arc<MixPlanner>,
    placements: PlacementProvider,
    scheduler: DawSyncScheduler,
    audio_cache: DawAudioCache,
    reconnect_backoff: Vec<Duration>,
    transport_options: DawTransportOptions,
    clock: Clock,
    use_timer_pump: bool,
    sync_gate: Mutex<()>,
    state: Mutex<ManagerState>,
    disposed: AtomicBool,
    pump_generation: AtomicU64,
    /// (last DAW bpm, last warned project bpm) of the tempo guard.
    bpm_warning: Mutex<(f64, f64)>,
    state_changed: EventHandlers<DawConnectionState>,
    connections_changed: EventHandlers<()>,
    connection_lost: EventHandlers<str>,
    weak_self: Weak<DawManager>,
}

fn is_track_command(command: &dyn UCommand) -> bool {
    command.is::<AddTrackCommand>()
        || command.is::<RemoveTrackCommand>()
        || command.is::<MoveTrackCommand>()
        || command.is::<SetTrackNoCommand>()
        || command.is::<TrackTextCommand>()
        || command.is::<TrackChangeSingerCommand>()
        || command.is::<TrackChangePhonemizerCommand>()
        || command.is::<TrackChangeRenderSettingCommand>()
}

/// .NET's `0.##` format.
fn format_bpm(value: f64) -> String {
    let fixed = format!("{value:.2}");
    let trimmed = fixed.trim_end_matches('0').trim_end_matches('.');
    if trimmed == "-0" {
        "0".into()
    } else {
        trimmed.into()
    }
}

impl DawManager {
    pub const DEFAULT_RECONNECT_BACKOFF: [Duration; 3] =
        [Duration::from_millis(500), Duration::from_secs(1), Duration::from_secs(2)];

    /// §3.1: the init handshake gets 5 s, not the ordinary 10 s request budget.
    pub const INIT_TIMEOUT: Duration = Duration::from_secs(5);

    /// Well under the 1 s fast debounce, so the pump never dominates latency.
    pub const DEFAULT_PUMP_INTERVAL: Duration = Duration::from_millis(200);

    /// Playhead moves smaller than this are not forwarded, so a parked DAW transport does not
    /// re-seek OpenUtau on every notification.
    pub const PLAYHEAD_EPSILON_TICKS: i32 = 5;

    pub fn new(document: Arc<dyn DocumentThread>, planner: Arc<MixPlanner>, options: DawManagerOptions) -> Arc<Self> {
        Arc::new_cyclic(|weak_self| DawManager {
            document,
            planner,
            placements: options.placements,
            scheduler: options.scheduler,
            audio_cache: options.audio_cache,
            reconnect_backoff: options.reconnect_backoff,
            transport_options: options.transport_options,
            clock: options.clock,
            use_timer_pump: options.use_timer_pump,
            sync_gate: Mutex::new(()),
            state: Mutex::new(ManagerState {
                connections: Vec::new(),
                hash_owners: HashMap::new(),
                subscribed: false,
                subscriber: None,
                state: DawConnectionState::Disconnected,
            }),
            disposed: AtomicBool::new(false),
            pump_generation: AtomicU64::new(0),
            bpm_warning: Mutex::new((f64::NAN, f64::NAN)),
            state_changed: EventHandlers::default(),
            connections_changed: EventHandlers::default(),
            connection_lost: EventHandlers::default(),
            weak_self: weak_self.clone(),
        })
    }

    pub fn state(&self) -> DawConnectionState {
        self.state.lock().state
    }

    pub fn is_connected(&self) -> bool {
        !self.live_connections().is_empty()
    }

    /// The first connected plugin's name, or empty.
    pub fn server_name(&self) -> String {
        self.live_connections().first().map(|(c, _)| c.server.name()).unwrap_or_default()
    }

    pub fn scheduler(&self) -> &DawSyncScheduler {
        &self.scheduler
    }

    pub fn audio_cache(&self) -> &DawAudioCache {
        &self.audio_cache
    }

    /// The connections held, in connect order, for the UI list.
    pub fn connections(&self) -> Vec<DawConnectionInfo> {
        let connections = self.state.lock().connections.clone();
        connections
            .iter()
            .map(|c| DawConnectionInfo { port: c.server.port(), name: c.server.name(), state: c.state() })
            .collect()
    }

    /// Raised from transport and reconnect threads; the UI must marshal to its own thread.
    pub fn on_state_changed(&self, handler: impl Fn(&DawConnectionState) + Send + Sync + 'static) -> HandlerId {
        self.state_changed.add(Arc::new(handler))
    }

    /// Raised whenever a connection is added, dropped or changes state.
    pub fn on_connections_changed(&self, handler: impl Fn(&()) + Send + Sync + 'static) -> HandlerId {
        self.connections_changed.add(Arc::new(handler))
    }

    /// Raised when reconnection is exhausted; the UI turns it into a visible error.
    pub fn on_connection_lost(&self, handler: impl Fn(&str) + Send + Sync + 'static) -> HandlerId {
        self.connection_lost.add(Arc::new(handler))
    }

    pub fn remove_handler(&self, id: HandlerId) {
        self.state_changed.remove(id);
        self.connections_changed.remove(id);
        self.connection_lost.remove(id);
    }

    fn live_connections(&self) -> Vec<(Arc<Connection>, DawTransport)> {
        let connections = self.state.lock().connections.clone();
        connections.into_iter().filter_map(|c| c.live_transport().map(|t| (c, t))).collect()
    }

    fn now(&self) -> SystemTime {
        (self.clock)()
    }

    fn on_document_thread<R: Send + 'static>(
        &self,
        work: impl FnOnce(&mut DocManager) -> R + Send + 'static,
    ) -> Result<R, DawError> {
        let (sender, receiver) = mpsc::channel();
        self.document.post(Box::new(move |doc| {
            let _ = sender.send(work(doc));
        }));
        receiver.recv().map_err(|_| DawError::Other("The document thread is not running.".into()))
    }

    /// Connects to a discovered plugin, runs the init handshake and starts syncing. Connecting
    /// a port that is already connected replaces that connection.
    pub fn connect(&self, target: &DawServer) -> Result<(), DawError> {
        if !target.is_compatible {
            return Err(DawError::Protocol(format!(
                "Plugin '{}' speaks api '{}', this build speaks {}.",
                target.name(),
                target.info.api_version,
                DawApiVersion::CURRENT_STRING
            )));
        }
        let replaced = self.state.lock().connections.iter().find(|c| c.server.port() == target.port()).cloned();
        if let Some(replaced) = replaced {
            self.close_connection(&replaced, false);
        }
        let connection = Arc::new(Connection {
            server: target.clone(),
            closing_locally: AtomicBool::new(false),
            inner: Mutex::new(ConnectionInner {
                transport: None,
                reconnecting: false,
                negotiated_minor: DawApiVersion::CURRENT.minor,
            }),
        });
        self.state.lock().connections.push(connection.clone());
        self.recompute_state();
        if let Err(e) = self.open_connection(&connection) {
            self.state.lock().connections.retain(|c| !Arc::ptr_eq(c, &connection));
            self.recompute_state();
            // A post-init failure may already have subscribed and started the pump.
            self.stop_pump_if_idle();
            self.unsubscribe_if_idle();
            return Err(e);
        }
        Ok(())
    }

    /// Transport, init handshake, then the streams §9 still owes the plugin (init already
    /// carried the USTX baseline).
    fn open_connection(&self, connection: &Arc<Connection>) -> Result<(), DawError> {
        let port = u16::try_from(connection.server.port())
            .map_err(|_| DawError::InvalidOperation(format!("Port {} is not a TCP port.", connection.server.port())))?;
        let opened = DawTransport::connect(port, self.transport_options.clone(), self.clock.clone())?;

        let manager = self.weak_self.clone();
        let target = Arc::downgrade(connection);
        opened.set_notification_handler(Some(Arc::new(move |kind: &str, payload: Option<&Value>| {
            if let Some(manager) = manager.upgrade() {
                manager.on_plugin_notification(kind, payload);
            }
        })));
        let manager = self.weak_self.clone();
        opened.set_disconnected_handler(Some(Arc::new(move |reason, detail: &str| {
            if let (Some(manager), Some(connection)) = (manager.upgrade(), target.upgrade()) {
                manager.on_transport_disconnected(&connection, reason, detail);
            }
        })));
        let manager = self.weak_self.clone();
        opened.set_request_handler(Some(Arc::new(move |request: &DawInboundRequest| match manager.upgrade() {
            Some(manager) => manager.serve_request(request),
            None => request.respond(&DawResult::fail("OpenUtau is shutting down.")),
        })));
        connection.inner.lock().transport = Some(opened.clone());

        let handshake = self.run_handshake(connection, &opened);
        if handshake.is_err() {
            // A failed open must not leave a wired transport behind: a later drop would start
            // a second reconnect ladder while the caller is still unwinding this one.
            opened.set_disconnected_handler(None);
            {
                let mut inner = connection.inner.lock();
                if inner.transport.as_ref().is_some_and(|t| t.same_connection(&opened)) {
                    inner.transport = None;
                }
            }
            opened.dispose();
        }
        handshake
    }

    fn run_handshake(&self, connection: &Arc<Connection>, opened: &DawTransport) -> Result<(), DawError> {
        let ustx = self.serialize_project()?;
        let response: InitResponse = opened.send_request_as(kind::INIT, &InitRequest { ustx }, Some(Self::INIT_TIMEOUT))?;
        let version = DawApiVersion::try_parse(&response.api_version)
            .filter(|v| v.is_compatible_with(DawApiVersion::CURRENT))
            .ok_or_else(|| {
                DawError::Protocol(format!(
                    "Plugin answered init with api '{}', which this build cannot speak.",
                    response.api_version
                ))
            })?;
        connection.inner.lock().negotiated_minor = version.minor;
        self.subscribe()?;
        self.recompute_state();
        self.start_pump();
        // These go to this connection alone: the others already hold the same state.
        self.sync_connection(connection, DawSyncKind::Tracks)?;
        self.sync_connection(connection, DawSyncKind::ProjectInfo)?;
        self.sync_connection(connection, DawSyncKind::PartLayout)
    }

    fn serialize_project(&self) -> Result<String, DawError> {
        self.on_document_thread(|doc| serialize_ustx(doc.project_mut()))?
    }

    fn subscribe(&self) -> Result<(), DawError> {
        {
            let mut state = self.state.lock();
            // A reconnect can finish after dispose; it must not re-register for the process lifetime.
            if state.subscribed || self.disposed.load(Ordering::SeqCst) {
                return Ok(());
            }
            state.subscribed = true;
        }
        let manager = self.weak_self.clone();
        let id = self.on_document_thread(move |doc| {
            doc.subscribe(move |event, _project| {
                if let Some(manager) = manager.upgrade() {
                    manager.on_doc_event(event);
                }
            })
        })?;
        let still_wanted = {
            let mut state = self.state.lock();
            if state.subscribed {
                state.subscriber = Some(id);
            }
            state.subscribed
        };
        if !still_wanted {
            self.document.post(Box::new(move |doc| doc.unsubscribe(id)));
        }
        Ok(())
    }

    fn unsubscribe_if_idle(&self) {
        let id = {
            let mut state = self.state.lock();
            if !state.subscribed || !state.connections.is_empty() {
                return;
            }
            state.subscribed = false;
            state.subscriber.take()
        };
        if let Some(id) = id {
            self.document.post(Box::new(move |doc| doc.unsubscribe(id)));
        }
    }

    fn recompute_state(&self) {
        let (next, changed) = {
            let mut state = self.state.lock();
            let states: Vec<DawConnectionState> = state.connections.iter().map(|c| c.state()).collect();
            let next = if states.contains(&DawConnectionState::Connected) {
                DawConnectionState::Connected
            } else if states.contains(&DawConnectionState::Reconnecting) {
                DawConnectionState::Reconnecting
            } else if !states.is_empty() {
                DawConnectionState::Connecting
            } else {
                DawConnectionState::Disconnected
            };
            let changed = state.state != next;
            state.state = next;
            (next, changed)
        };
        if changed {
            self.state_changed.emit(&next);
        }
        self.connections_changed.emit(&());
    }

    fn start_pump(&self) {
        if !self.use_timer_pump {
            return;
        }
        let generation = self.pump_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let manager = self.weak_self.clone();
        let spawned = std::thread::Builder::new().name("daw-pump".into()).spawn(move || loop {
            std::thread::sleep(Self::DEFAULT_PUMP_INTERVAL);
            let Some(manager) = manager.upgrade() else {
                return;
            };
            if manager.pump_generation.load(Ordering::SeqCst) != generation {
                return;
            }
            manager.pump_once();
        });
        if let Err(e) = spawned {
            log::error!("DAW: could not start the sync pump: {e}");
        }
    }

    fn stop_pump_if_idle(&self) {
        if self.state.lock().connections.is_empty() {
            self.pump_generation.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// The document command stream. Runs on the document thread for every edit, so it only
    /// marks streams dirty; the pump does the work.
    pub fn on_doc_event(&self, event: &DocEvent) {
        if !self.is_connected() {
            return;
        }
        let now = self.now();
        match event {
            DocEvent::Notification(notification) => match notification {
                Notification::VolumeChange { .. } | Notification::PanChange { .. } | Notification::SoloTrack { .. } => {
                    self.scheduler.touch(DawSyncKind::Tracks, now);
                }
                Notification::PartRendered { .. } => self.scheduler.touch(DawSyncKind::PartLayout, now),
                Notification::LoadProject => {
                    // A different project: nothing any plugin holds is valid any more.
                    self.audio_cache.clear();
                    self.state.lock().hash_owners.clear();
                    self.scheduler.request_full_sync(now);
                }
                // Saving for the first time makes an unsaved project syncable, and the file
                // name is what the plugins' info windows show.
                Notification::SaveProject { .. } => self.scheduler.touch(DawSyncKind::ProjectInfo, now),
                // Transient UI state: play position, selection, progress.
                _ => {}
            },
            DocEvent::Command { command, .. } if is_track_command(*command) => {
                // Adding, removing or reordering tracks moves parts between track numbers too.
                self.scheduler.touch(DawSyncKind::Tracks, now);
                self.scheduler.touch(DawSyncKind::Ustx, now);
                self.scheduler.touch(DawSyncKind::PartLayout, now);
            }
            DocEvent::Command { .. } => {
                // A real edit. The audio follows once the renderer reports back.
                self.scheduler.touch(DawSyncKind::Ustx, now);
                self.scheduler.touch(DawSyncKind::PartLayout, now);
            }
        }
    }

    /// Sends whatever the debounce has made due, in §7 order, to every live connection. The
    /// gate keeps a slow layout sync from overlapping the next tick.
    pub fn pump_once(&self) {
        if !self.is_connected() || !self.scheduler.has_pending() {
            return;
        }
        let Some(_gate) = self.sync_gate.try_lock() else {
            return;
        };
        for kind in self.scheduler.try_take(self.now()) {
            if !self.is_connected() {
                break;
            }
            if let Err(e) = self.sync(kind) {
                // A refused envelope or a serialization fault leaves the stream coherent, so
                // the connections survive and the stream is retried on the next edit.
                log::error!("DAW: sync failed. {e}");
                break;
            }
        }
    }

    /// Sends one stream to every live connection. Shared payloads are built once; a failure on
    /// one connection drops only that connection (§12).
    pub fn sync(&self, kind: DawSyncKind) -> Result<(), DawError> {
        let live = self.live_connections();
        if live.is_empty() {
            return Ok(());
        }
        match kind {
            DawSyncKind::Ustx => {
                let payload = json::to_string(&UpdateUstxNotification { ustx: self.serialize_project()? });
                self.broadcast(&live, |_, t| t.send_notification_json(kind::UPDATE_USTX, &payload));
            }
            DawSyncKind::Tracks => {
                // §10: the v1.2 fields are omitted when any target negotiated a lower minor.
                let lowest_minor =
                    live.iter().map(|(c, _)| c.inner.lock().negotiated_minor).fold(DawApiVersion::CURRENT.minor, i32::min);
                let payload = json::to_string(&self.build_tracks(lowest_minor)?);
                self.broadcast(&live, |_, t| t.send_notification_json(kind::UPDATE_TRACKS, &payload));
            }
            DawSyncKind::ProjectInfo => {
                let payload = json::to_string(&self.build_project_info()?);
                self.broadcast(&live, |_, t| t.send_notification_json(kind::UPDATE_PROJECT_INFO, &payload));
            }
            DawSyncKind::PartLayout => {
                let parts = self.build_part_layout()?;
                let payload = json::to_string(&UpdatePartLayoutRequest { parts });
                let part_count = payload.len();
                self.broadcast(&live, |connection, t| {
                    let response: UpdatePartLayoutResponse =
                        t.send_request_json(kind::UPDATE_PART_LAYOUT, &payload, None)?.unwrap_data()?;
                    log_missing_audios(connection, &response, part_count);
                    Ok(())
                });
            }
        }
        Ok(())
    }

    fn broadcast(
        &self,
        targets: &[(Arc<Connection>, DawTransport)],
        send: impl Fn(&Connection, &DawTransport) -> Result<(), DawError>,
    ) {
        for (connection, transport) in targets {
            if !transport.is_connected() {
                continue;
            }
            if let Err(e) = send(connection, transport) {
                // Any fault, not only timeouts: one broken connection must not leave the
                // others stale until the next edit re-arms the stream.
                log::warn!("DAW: sync to '{}' failed; dropping it. {e}", connection.server.name());
                transport.close();
            }
        }
    }

    fn sync_connection(&self, connection: &Arc<Connection>, kind: DawSyncKind) -> Result<(), DawError> {
        let Some(live) = connection.live_transport() else {
            return Ok(());
        };
        match kind {
            DawSyncKind::Ustx => {
                live.send_notification(kind::UPDATE_USTX, &UpdateUstxNotification { ustx: self.serialize_project()? })
            }
            DawSyncKind::Tracks => {
                let minor = connection.inner.lock().negotiated_minor;
                live.send_notification(kind::UPDATE_TRACKS, &self.build_tracks(minor)?)
            }
            DawSyncKind::ProjectInfo => live.send_notification(kind::UPDATE_PROJECT_INFO, &self.build_project_info()?),
            DawSyncKind::PartLayout => {
                let parts = self.build_part_layout()?;
                let part_count = parts.len();
                let response: UpdatePartLayoutResponse =
                    live.send_request_as(kind::UPDATE_PART_LAYOUT, &UpdatePartLayoutRequest { parts }, None)?;
                log_missing_audios(connection, &response, part_count);
                Ok(())
            }
        }
    }

    fn build_tracks(&self, minor: i32) -> Result<UpdateTracksNotification, DawError> {
        let emit_v12_fields = minor >= 2;
        self.on_document_thread(move |doc| UpdateTracksNotification {
            tracks: doc
                .project()
                .tracks
                .iter()
                .map(|track| DawTrackInfo {
                    name: track.track_name.clone(),
                    volume: track.volume,
                    pan: track.pan,
                    // Kept on the wire for compatibility; the audio is pre-fader and the DAW
                    // owns gain, pan, mute and solo.
                    muted: track.muted,
                    singer: emit_v12_fields.then(|| track.singer_ref.as_ref().map(|s| s.name()).unwrap_or_default()),
                    engine: emit_v12_fields.then(|| track.renderer_settings.renderer.clone().unwrap_or_default()),
                })
                .collect(),
        })
    }

    fn build_project_info(&self) -> Result<UpdateProjectInfoNotification, DawError> {
        self.on_document_thread(|doc| {
            let file_path = &doc.project().file_path;
            let saved = !file_path.is_empty();
            let name = if saved {
                std::path::Path::new(file_path).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
            } else {
                String::new()
            };
            UpdateProjectInfoNotification { name, saved }
        })
    }

    /// A copy of the project, taken on the document thread, so hashing tens of megabytes of
    /// part audio happens off it.
    fn snapshot_project(&self) -> Result<Arc<UProject>, DawError> {
        self.on_document_thread(|doc| Arc::new(doc.project().clone()))
    }

    /// The rendered, trimmed audio of one voice part of `project`, or `None` while unrendered.
    pub fn extract_part(&self, project: &UProject, part: &UVoicePart) -> Option<Vec<f32>> {
        let placements = (self.placements)(project, part)?;
        let start_ms = project.time_axis.tick_pos_to_ms_pos(part.position as f64);
        let end_ms = project.time_axis.tick_pos_to_ms_pos(part.end() as f64);
        audio::try_extract_part(part.id, start_ms, end_ms, &self.planner, &placements)
    }

    fn hash_part(&self, project: &UProject, part: &UVoicePart) -> Option<(String, Arc<Vec<u8>>)> {
        let pcm = audio::to_pcm_bytes(&self.extract_part(project, part)?);
        Some((audio::format_hash(audio::hash(&pcm)), Arc::new(pcm)))
    }

    /// Extracts, hashes and caches every rendered part once per sync, never once per
    /// connection, and replaces the shared hash owner map.
    ///
    /// Unfinished parts are left out rather than advertised with a placeholder hash; the
    /// `PartRendered` notification marks the stream dirty again so they appear later.
    fn build_part_layout(&self) -> Result<Vec<DawPartLayout>, DawError> {
        let project = self.snapshot_project()?;
        let mut layout = Vec::new();
        let mut owners = HashMap::new();
        for part in project.parts.iter().filter_map(UPart::as_voice) {
            let Some((hash, pcm)) = self.hash_part(&project, part) else {
                continue;
            };
            owners.insert(hash.clone(), part.id);
            self.audio_cache.put(&hash, pcm);
            layout.push(DawPartLayout {
                track_no: part.track_no as i32,
                start_ms: project.time_axis.tick_pos_to_ms_pos(part.position as f64),
                end_ms: project.time_axis.tick_pos_to_ms_pos(part.end() as f64),
                audio_hash: hash,
            });
        }
        let keep: HashSet<String> = owners.keys().cloned().collect();
        self.state.lock().hash_owners = owners;
        self.audio_cache.retain(&keep);
        Ok(layout)
    }

    /// Only `getAudio` is inbound in v1 (§6.2), and it is answered with a frame.
    fn serve_request(&self, request: &DawInboundRequest) -> Result<(), DawError> {
        if request.kind != kind::GET_AUDIO {
            return request.respond(&DawResult::fail(format!("Unsupported request '{}'.", request.kind)));
        }
        let hash = match request.read_payload::<GetAudioRequest>() {
            Ok(payload) => payload.hash,
            Err(e) => return request.respond(&DawResult::fail(e.to_string())),
        };
        let Some(pcm) = self.try_resolve_audio(&hash) else {
            return request.respond(&DawResult::fail(format!("No audio for hash {hash}.")));
        };
        if pcm.len() > audio::MAX_FRAME_BYTES {
            // The peer would refuse the header and stop the transport; refuse here instead.
            return request.respond(&DawResult::fail(format!(
                "Audio for hash {hash} is {} bytes, above the {}-byte data-plane bound.",
                pcm.len(),
                audio::MAX_FRAME_BYTES
            )));
        }
        request.respond_with_audio(&hash, &pcm)
    }

    /// The cache first, then a re-extraction from the part that produced the hash. Re-extracted
    /// bytes must still hash to the requested value: if not, the part was re-rendered and the
    /// next layout sync will correct the plugin.
    fn try_resolve_audio(&self, hash: &str) -> Option<Arc<Vec<u8>>> {
        if let Some(pcm) = self.audio_cache.try_get(hash) {
            return Some(pcm);
        }
        let owner = *self.state.lock().hash_owners.get(hash)?;
        let project = self.snapshot_project().ok()?;
        let part = project.part(owner).and_then(UPart::as_voice)?;
        let (actual, pcm) = self.hash_part(&project, part)?;
        if actual != hash {
            return None;
        }
        self.audio_cache.put(hash, pcm.clone());
        Some(pcm)
    }

    fn on_plugin_notification(&self, kind: &str, payload: Option<&Value>) {
        match kind {
            // Liveness only; the transport already refreshed its heartbeat clock.
            kind::PING => {}
            kind::PLAYBACK_STARTED => {
                // §7: the DAW is about to play, so everything pending goes out now. Not on this
                // thread: it is the read loop that has to receive the layout response.
                self.scheduler.flush_pending(self.now());
                let manager = self.weak_self.clone();
                let spawned = std::thread::Builder::new().name("daw-flush".into()).spawn(move || {
                    if let Some(manager) = manager.upgrade() {
                        manager.pump_once();
                    }
                });
                if let Err(e) = spawned {
                    log::error!("DAW: playbackStarted flush failed. {e}");
                }
            }
            kind::PLAYHEAD => match payload.map(|p| PlayheadNotification::deserialize_value(p)) {
                Some(Ok(note)) => self.handle_playhead(note),
                Some(Err(e)) => log::error!("DAW: handler for notification:{kind} failed. {e}"),
                None => {}
            },
            kind::BPM => match payload.map(|p| BpmNotification::deserialize_value(p)) {
                Some(Ok(note)) => self.handle_bpm(note.bpm),
                Some(Err(e)) => log::error!("DAW: handler for notification:{kind} failed. {e}"),
                None => {}
            },
            _ => log::info!("DAW: ignoring unknown notification '{kind}'."),
        }
    }

    /// v1.1 one-way playhead sync: the DAW's position overwrites OpenUtau's. OpenUtau never
    /// reports its own position back.
    fn handle_playhead(&self, note: PlayheadNotification) {
        self.document.post(Box::new(move |doc| {
            let tick = doc.project().time_axis.ms_pos_to_tick_pos(note.position_ms).max(0);
            if (tick - doc.play_pos_tick).abs() < Self::PLAYHEAD_EPSILON_TICKS {
                return;
            }
            doc.notify(Notification::SeekPlayPosTick { play_pos_tick: tick, pause: false });
        }));
    }

    /// v1.1 tempo guard: without tempo-map sync, a DAW tempo that does not match the project's
    /// first tempo is reported once per distinct mismatch instead of silently misaligning bars.
    fn handle_bpm(&self, daw_bpm: f64) {
        let manager = self.weak_self.clone();
        self.document.post(Box::new(move |doc| {
            let Some(manager) = manager.upgrade() else {
                return;
            };
            let project_bpm = doc.project().tempos.first().map_or(120.0, |t| t.bpm);
            if (daw_bpm - project_bpm).abs() < 0.5 {
                return;
            }
            {
                let mut warned = manager.bpm_warning.lock();
                if *warned == (daw_bpm, project_bpm) {
                    return;
                }
                *warned = (daw_bpm, project_bpm);
            }
            let (daw, ours) = (format_bpm(daw_bpm), format_bpm(project_bpm));
            doc.notify(Notification::ErrorMessage {
                message: format!(
                    "The DAW project's tempo ({daw} BPM) does not match this project's tempo ({ours} BPM). \
                     Align them, or the DAW timeline and OpenUtau's will only agree in seconds, not in bars."
                ),
                error: Some(format!("<translate:dawintegration.bpmmismatch> (DAW: {daw} / OpenUtau: {ours})")),
            });
        }));
    }

    /// A close we asked for stays closed; anything else climbs the backoff ladder for that
    /// connection alone.
    fn on_transport_disconnected(&self, connection: &Arc<Connection>, reason: DawDisconnectReason, detail: &str) {
        if connection.closing_locally.load(Ordering::SeqCst) {
            return;
        }
        {
            let mut inner = connection.inner.lock();
            inner.transport = None;
            inner.reconnecting = true;
        }
        self.recompute_state();
        let manager = self.weak_self.clone();
        let connection = connection.clone();
        let detail = detail.to_string();
        let spawned = std::thread::Builder::new().name("daw-reconnect".into()).spawn(move || {
            if let Some(manager) = manager.upgrade() {
                manager.reconnect(&connection, reason, &detail);
            }
        });
        if let Err(e) = spawned {
            log::error!("DAW: reconnect failed to start. {e}");
        }
    }

    /// Retries the same port on the ladder. A plugin that really exited never answers, so the
    /// ladder ends and the user is told once.
    fn reconnect(&self, connection: &Arc<Connection>, reason: DawDisconnectReason, detail: &str) {
        for (attempt, delay) in self.reconnect_backoff.iter().enumerate() {
            std::thread::sleep(*delay);
            let cancelled = connection.closing_locally.load(Ordering::SeqCst)
                || !self.state.lock().connections.iter().any(|c| Arc::ptr_eq(c, connection));
            if cancelled || self.disposed.load(Ordering::SeqCst) {
                return;
            }
            match self.open_connection(connection) {
                Ok(()) => {
                    connection.inner.lock().reconnecting = false;
                    self.recompute_state();
                    log::info!("DAW: reconnected to '{}' on attempt {}.", connection.server.name(), attempt + 1);
                    return;
                }
                Err(e) => log::warn!(
                    "DAW: reconnect attempt {} of {} failed. {e}",
                    attempt + 1,
                    self.reconnect_backoff.len()
                ),
            }
        }
        self.state.lock().connections.retain(|c| !Arc::ptr_eq(c, connection));
        self.recompute_state();
        self.stop_pump_if_idle();
        self.unsubscribe_if_idle();
        self.connection_lost.emit(&format!("{}: {reason:?}: {detail}", connection.server.name()));
    }

    /// User-initiated teardown of every connection: flush what is pending so the DAW keeps the
    /// final state, then send the bare `close` (§9).
    pub fn disconnect_all(&self) {
        let connections = self.state.lock().connections.clone();
        for connection in connections {
            self.close_connection(&connection, true);
        }
    }

    /// User-initiated teardown of the connection on one port, if any.
    pub fn disconnect(&self, port: i32) {
        let connection = self.state.lock().connections.iter().find(|c| c.server.port() == port).cloned();
        if let Some(connection) = connection {
            self.close_connection(&connection, true);
        }
    }

    fn close_connection(&self, connection: &Arc<Connection>, final_sync: bool) {
        connection.closing_locally.store(true, Ordering::SeqCst);
        let live = connection.inner.lock().transport.clone();
        if final_sync && live.as_ref().is_some_and(DawTransport::is_connected) {
            // Drains the due entries, so the next pump tick does not replay them.
            self.scheduler.flush_pending(self.now());
            for kind in self.scheduler.try_take(self.now()) {
                if let Err(e) = self.sync(kind) {
                    log::warn!("DAW: the final sync before closing failed. {e}");
                    break;
                }
            }
        }
        if let Some(live) = live {
            live.close();
            live.dispose();
        }
        connection.inner.lock().transport = None;
        self.state.lock().connections.retain(|c| !Arc::ptr_eq(c, connection));
        self.recompute_state();
        self.stop_pump_if_idle();
        self.unsubscribe_if_idle();
    }

    /// Drops every connection without a final sync and without waiting on the document thread,
    /// which may be the one shutting down.
    pub fn dispose(&self) {
        if self.disposed.swap(true, Ordering::SeqCst) {
            return;
        }
        let (connections, subscriber) = {
            let mut state = self.state.lock();
            state.hash_owners.clear();
            state.subscribed = false;
            state.state = DawConnectionState::Disconnected;
            (std::mem::take(&mut state.connections), state.subscriber.take())
        };
        self.pump_generation.fetch_add(1, Ordering::SeqCst);
        for connection in connections {
            connection.closing_locally.store(true, Ordering::SeqCst);
            let transport = connection.inner.lock().transport.take();
            if let Some(transport) = transport {
                transport.dispose();
            }
        }
        if let Some(id) = subscriber {
            self.document.post(Box::new(move |doc| doc.unsubscribe(id)));
        }
        self.scheduler.clear();
        self.audio_cache.clear();
    }
}

impl Drop for DawManager {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn log_missing_audios(connection: &Connection, response: &UpdatePartLayoutResponse, part_count: usize) {
    if !response.missing_audios.is_empty() {
        // The plugin pulls each one itself with getAudio (§6.2); they are kept warm here.
        log::info!(
            "DAW: plugin '{}' is missing {} of {part_count} part audios.",
            connection.server.name(),
            response.missing_audios.len()
        );
    }
}

trait DeserializeValue: Sized {
    fn deserialize_value(value: &Value) -> Result<Self, serde_json::Error>;
}

impl<T: serde::de::DeserializeOwned> DeserializeValue for T {
    fn deserialize_value(value: &Value) -> Result<Self, serde_json::Error> {
        T::deserialize(value)
    }
}
