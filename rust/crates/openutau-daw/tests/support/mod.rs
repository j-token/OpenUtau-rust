//! The plugin half of the protocol (`DawTestPlugin.cs`) and a document thread for the manager.
//!
//! The plugin is built on the shipping `DawTransport` on purpose: a second framing
//! implementation would only prove two copies agree with each other.

#![allow(dead_code)]

use std::collections::HashMap;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use openutau_daw::audio;
use openutau_daw::manager::{DocJob, DocumentThread};
use openutau_daw::messages::{
    kind, DawPartLayout, DawTrackInfo, InitRequest, InitResponse, UpdatePartLayoutRequest, UpdatePartLayoutResponse,
    UpdateTracksNotification, UpdateUstxNotification,
};
use openutau_daw::server_finder::{DawServer, DawServerFinder};
use openutau_daw::transport::{system_clock, DawInboundRequest, DawTransport, DawTransportOptions};
use openutau_daw::{DawApiVersion, DawResult};
use openutau_doc::DocManager;

pub const WAIT: Duration = Duration::from_secs(10);

/// Polls instead of guessing a sleep.
pub fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + WAIT;
    while Instant::now() < deadline {
        if condition() {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("timed out waiting for {what}");
}

#[derive(Default)]
pub struct PluginState {
    /// Every control message received, in arrival order.
    pub received: Vec<String>,
    /// Hash → PCM for everything pulled with `getAudio`.
    pub pulled: HashMap<String, Vec<u8>>,
    /// The `init` baseline, then whatever `updateUstx` last carried.
    pub ustx: String,
    pub layout: Vec<DawPartLayout>,
    pub tracks: Vec<DawTrackInfo>,
    pub connections: usize,
}

pub struct TestPlugin {
    pub name: String,
    pub port: i32,
    pub discovery_path: PathBuf,
    finder: DawServerFinder,
    pub state: Arc<Mutex<PluginState>>,
    api_version: Arc<Mutex<String>>,
    transport: Arc<Mutex<Option<DawTransport>>>,
    listening: Arc<AtomicBool>,
}

impl TestPlugin {
    /// Binds an ephemeral loopback port, advertises it and starts accepting.
    pub fn start(name: &str, discovery_directory: &Path, advertised_api_version: Option<&str>) -> TestPlugin {
        let api_version = advertised_api_version.unwrap_or(DawApiVersion::CURRENT_STRING).to_string();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        // Non-blocking so the accept loop can drop the listener when told to stop listening.
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port() as i32;
        let finder = DawServerFinder::new(discovery_directory);
        let discovery_path = finder.publish(name, port, &api_version).unwrap();
        let plugin = TestPlugin {
            name: name.to_string(),
            port,
            discovery_path,
            finder,
            state: Arc::default(),
            api_version: Arc::new(Mutex::new(api_version)),
            transport: Arc::default(),
            listening: Arc::new(AtomicBool::new(true)),
        };
        plugin.accept(listener);
        plugin
    }

    fn accept(&self, listener: TcpListener) {
        let state = self.state.clone();
        let api_version = self.api_version.clone();
        let current = self.transport.clone();
        let listening = self.listening.clone();
        std::thread::spawn(move || {
            while listening.load(Ordering::SeqCst) {
                let stream = match listener.accept() {
                    Ok((stream, _)) => stream,
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(5));
                        continue;
                    }
                };
                stream.set_nonblocking(false).unwrap();
                let serving = (state.clone(), api_version.clone());
                let notified = state.clone();
                let current = current.clone();
                let install_handlers = move |transport: &DawTransport| {
                    *current.lock().unwrap() = Some(transport.clone());
                    transport
                        .set_request_handler(Some(Arc::new(move |request| serve(&serving.0, &serving.1, request))));
                    transport.set_notification_handler(Some(Arc::new(move |kind: &str, payload| {
                        let mut state = notified.lock().unwrap();
                        match kind {
                            kind::UPDATE_USTX => {
                                let note: UpdateUstxNotification =
                                    serde_json::from_value(payload.unwrap().clone()).unwrap();
                                state.ustx = note.ustx;
                            }
                            kind::UPDATE_TRACKS => {
                                let note: UpdateTracksNotification =
                                    serde_json::from_value(payload.unwrap().clone()).unwrap();
                                state.tracks = note.tracks;
                            }
                            _ => {}
                        }
                        state.received.push(kind.to_string());
                    })));
                };
                DawTransport::adopt_with(stream, DawTransportOptions::default(), system_clock(), install_handlers)
                    .unwrap();
                state.lock().unwrap().connections += 1;
            }
        });
    }

    /// This plugin as OpenUtau discovers it: through a real directory scan.
    pub fn advertisement(&self) -> DawServer {
        self.finder.scan(false).into_iter().find(|s| s.port() == self.port).expect("advertised")
    }

    pub fn set_api_version(&self, version: &str) {
        *self.api_version.lock().unwrap() = version.to_string();
    }

    pub fn transport(&self) -> DawTransport {
        self.transport.lock().unwrap().clone().expect("connected")
    }

    pub fn received(&self) -> Vec<String> {
        self.state.lock().unwrap().received.clone()
    }

    pub fn count(&self, kind: &str) -> usize {
        self.state.lock().unwrap().received.iter().filter(|k| *k == kind).count()
    }

    pub fn wait_for_count(&self, kind: &str, count: usize) {
        wait_until(&format!("{count} x {kind}, saw {:?}", self.received()), || self.count(kind) >= count);
    }

    pub fn wait_for_connections(&self, count: usize) {
        wait_until(&format!("{count} connections"), || self.state.lock().unwrap().connections >= count);
    }

    /// Kills the socket without a `close`: a wedged or crashed plugin.
    pub fn drop_connection(&self) {
        if let Some(transport) = self.transport.lock().unwrap().take() {
            transport.dispose();
        }
    }

    /// Stops answering entirely, so reconnection cannot succeed.
    pub fn stop_listening(&self) {
        self.listening.store(false, Ordering::SeqCst);
        // The accept loop drops the listener within one poll.
        std::thread::sleep(Duration::from_millis(50));
    }

    /// Pulls every hash the last layout advertised and checks each frame against its hash.
    pub fn pull_layout_audio(&self) {
        let transport = self.transport();
        let mut hashes: Vec<String> = self.state.lock().unwrap().layout.iter().map(|p| p.audio_hash.clone()).collect();
        hashes.dedup();
        for hash in hashes {
            let pcm = transport.get_audio(&hash, None).unwrap();
            assert_eq!(audio::format_hash(audio::hash(&pcm)), hash);
            self.state.lock().unwrap().pulled.insert(hash, pcm);
        }
    }
}

impl Drop for TestPlugin {
    fn drop(&mut self) {
        self.drop_connection();
        self.listening.store(false, Ordering::SeqCst);
        self.finder.remove(&self.discovery_path);
    }
}

fn serve(
    state: &Mutex<PluginState>,
    api_version: &Mutex<String>,
    request: &DawInboundRequest,
) -> Result<(), openutau_daw::DawError> {
    match request.kind.as_str() {
        kind::INIT => {
            let ustx = request.read_payload::<InitRequest>()?.ustx;
            {
                let mut state = state.lock().unwrap();
                state.ustx = ustx;
                state.received.push(request.kind.clone());
            }
            let api_version = api_version.lock().unwrap().clone();
            request.respond(&DawResult::ok_with(&InitResponse { api_version }))
        }
        kind::UPDATE_PART_LAYOUT => {
            let parts = request.read_payload::<UpdatePartLayoutRequest>()?.parts;
            let missing_audios = {
                let mut state = state.lock().unwrap();
                let mut missing: Vec<String> =
                    parts.iter().map(|p| p.audio_hash.clone()).filter(|h| !state.pulled.contains_key(h)).collect();
                missing.dedup();
                state.layout = parts;
                state.received.push(request.kind.clone());
                missing
            };
            request.respond(&DawResult::ok_with(&UpdatePartLayoutResponse { missing_audios }))
        }
        _ => {
            state.lock().unwrap().received.push(request.kind.clone());
            request.respond(&DawResult::fail(format!("Unsupported request '{}'.", request.kind)))
        }
    }
}

/// Owns a `DocManager` on a dedicated thread, as the UI thread does in the application.
pub struct DocThread {
    jobs: Mutex<mpsc::Sender<DocJob>>,
}

impl DocumentThread for DocThread {
    fn post(&self, job: DocJob) {
        let _ = self.jobs.lock().unwrap().send(job);
    }
}

impl DocThread {
    pub fn start(project: openutau_core::ustx::UProject) -> Arc<DocThread> {
        let (sender, receiver) = mpsc::channel::<DocJob>();
        std::thread::spawn(move || {
            let mut doc = DocManager::new();
            *doc.project_mut() = project;
            for job in receiver {
                job(&mut doc);
            }
        });
        Arc::new(DocThread { jobs: Mutex::new(sender) })
    }

    /// Runs `work` on the document thread and waits for its answer.
    pub fn run<R: Send + 'static>(&self, work: impl FnOnce(&mut DocManager) -> R + Send + 'static) -> R {
        let (sender, receiver) = mpsc::channel();
        self.post(Box::new(move |doc| {
            let _ = sender.send(work(doc));
        }));
        receiver.recv_timeout(WAIT).expect("document thread answered")
    }
}
