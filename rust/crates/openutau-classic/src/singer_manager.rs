use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use openutau_core::ustx::{localized_name, SingerRef, UProject, USingerType};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;
use parking_lot::{Mutex, RwLock};

use crate::classic_singer::{ClassicSinger, ReloadScheduler};
use crate::voicebank::Voicebank;
use crate::voicebank_loader::VoicebankLoader;

/// Builds the singer for a voicebank found by the classic loader (C# `ClassicSingerLoader.AdjustSingerType`).
/// ENUNU, DiffSinger and VOICEVOX crates register one for their singer type.
pub type VoicebankSingerFactory = Arc<dyn Fn(Voicebank) -> SingerRef + Send + Sync>;

/// Finds singers that are not character.txt voicebanks, e.g. Vogen packages.
pub trait SingerLoader: Send + Sync {
    fn find_all_singers(&self, singers_paths: &[PathBuf]) -> Vec<SingerRef>;
}

#[derive(Clone, Debug, PartialEq)]
pub enum SingerManagerEvent {
    Reloading(String),
    /// The UI should treat this like the C# `OtoChangedNotification(external: true)`.
    Reloaded(String),
    /// Singers sharing an id: only the first is used.
    DuplicateSingers { id: String, used_location: String, ignored_locations: Vec<String> },
}

pub type SingerManagerListener = Arc<dyn Fn(SingerManagerEvent) + Send + Sync>;

#[derive(Default)]
struct Registry {
    factories: HashMap<USingerType, VoicebankSingerFactory>,
    loaders: Vec<Arc<dyn SingerLoader>>,
    listener: Option<SingerManagerListener>,
}

pub struct SingerManager {
    singers: RwLock<HashMap<String, SingerRef>>,
    singer_groups: RwLock<HashMap<USingerType, Vec<SingerRef>>>,
    registry: RwLock<Registry>,
    reload_queue: Mutex<Vec<SingerRef>>,
    reload_generation: Arc<AtomicU64>,
    singers_used: Mutex<Vec<SingerRef>>,
}

static INSTANCE: Lazy<SingerManager> = Lazy::new(SingerManager::new);

const RELOAD_DEBOUNCE: Duration = Duration::from_millis(200);
const RELOAD_RETRIES: usize = 5;

impl SingerManager {
    fn new() -> SingerManager {
        SingerManager {
            singers: RwLock::new(HashMap::new()),
            singer_groups: RwLock::new(HashMap::new()),
            registry: RwLock::new(Registry::default()),
            reload_queue: Mutex::new(Vec::new()),
            reload_generation: Arc::new(AtomicU64::new(0)),
            singers_used: Mutex::new(Vec::new()),
        }
    }

    pub fn inst() -> &'static SingerManager {
        &INSTANCE
    }

    pub fn register_voicebank_factory(&self, singer_type: USingerType, factory: VoicebankSingerFactory) {
        self.registry.write().factories.insert(singer_type, factory);
    }

    pub fn register_loader(&self, loader: Arc<dyn SingerLoader>) {
        self.registry.write().loaders.push(loader);
    }

    pub fn set_listener(&self, listener: Option<SingerManagerListener>) {
        self.registry.write().listener = listener;
    }

    fn notify(&self, event: SingerManagerEvent) {
        let listener = self.registry.read().listener.clone();
        if let Some(listener) = listener {
            listener(event);
        }
    }

    pub fn initialize(&'static self) {
        self.search_all_singers();
    }

    pub fn singers(&self) -> HashMap<String, SingerRef> {
        self.singers.read().clone()
    }

    pub fn singer_groups(&self) -> HashMap<USingerType, Vec<SingerRef>> {
        self.singer_groups.read().clone()
    }

    pub fn search_all_singers(&'static self) {
        log::info!("Searching singers.");
        let path_manager = PathManager::inst();
        let _ = std::fs::create_dir_all(path_manager.singers_path());
        let started = Instant::now();
        let singers_paths = path_manager.singers_paths();
        let mut found = self.find_classic_singers(&singers_paths);
        let loaders = self.registry.read().loaders.clone();
        for loader in loaders {
            found.extend(loader.find_all_singers(&singers_paths));
        }

        let mut singers: Vec<SingerRef> = Vec::new();
        let mut by_id: HashMap<String, SingerRef> = HashMap::new();
        for singer in &found {
            let id = singer.id();
            if !by_id.contains_key(&id) {
                by_id.insert(id, singer.clone());
                singers.push(singer.clone());
            }
        }
        let language = preferences::get().sorting_order.clone().unwrap_or_default();
        let mut groups: HashMap<USingerType, Vec<SingerRef>> = HashMap::new();
        for singer in &singers {
            groups.entry(singer.singer_type()).or_default().push(singer.clone());
        }
        // Ordinal order: the culture-aware collation of the C# `LocalizedOrderBy` is not available.
        for group in groups.values_mut() {
            group.sort_by_cached_key(|s| localized_name(s.as_ref(), &language));
        }
        let old_singers: Vec<SingerRef> = self.singers.read().values().cloned().collect();
        *self.singers.write() = by_id;
        *self.singer_groups.write() = groups;
        for old in old_singers {
            if let Some(classic) = old.as_any().downcast_ref::<ClassicSinger>() {
                classic.set_reload_scheduler(None);
            }
        }
        log::info!("Search all singers: {:?}", started.elapsed());

        let mut duplicates: Vec<(String, Vec<&SingerRef>)> = Vec::new();
        for singer in &found {
            let id = singer.id();
            match duplicates.iter_mut().find(|(i, _)| *i == id) {
                Some((_, list)) => list.push(singer),
                None => duplicates.push((id, vec![singer])),
            }
        }
        for (id, list) in duplicates.into_iter().filter(|(_, l)| l.len() > 1) {
            self.notify(SingerManagerEvent::DuplicateSingers {
                id,
                used_location: list[0].location(),
                ignored_locations: list[1..].iter().map(|s| s.location()).collect(),
            });
        }
    }

    /// C# `ClassicSingerLoader.FindAllSingers`. Types without a registered factory load as classic singers.
    fn find_classic_singers(&'static self, singers_paths: &[PathBuf]) -> Vec<SingerRef> {
        let factories = self.registry.read().factories.clone();
        let scheduler: ReloadScheduler = Arc::new(|singer| SingerManager::inst().schedule_reload(singer));
        let mut singers = Vec::new();
        for path in singers_paths {
            for voicebank in VoicebankLoader::new(path).search_all() {
                let singer = match factories.get(&voicebank.singer_type) {
                    Some(factory) => factory(voicebank),
                    None => {
                        let classic = ClassicSinger::new(voicebank);
                        classic.set_reload_scheduler(Some(scheduler.clone()));
                        classic as SingerRef
                    }
                };
                singers.push(singer);
            }
        }
        singers
    }

    pub fn get_singer(&self, name: &str) -> Option<SingerRef> {
        log::info!("Attach singer to track: {name}");
        let name = name.replace("%VOICE%", "");
        self.singers.read().get(&name).cloned()
    }

    /// Reloads `singer` 200 ms after the last scheduled reload, batching bursts of file events.
    pub fn schedule_reload(&'static self, singer: SingerRef) {
        self.reload_queue.lock().push(singer);
        let generation = self.reload_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let current = self.reload_generation.clone();
        std::thread::spawn(move || {
            std::thread::sleep(RELOAD_DEBOUNCE);
            if current.load(Ordering::SeqCst) == generation {
                SingerManager::inst().refresh();
            }
        });
    }

    fn refresh(&self) {
        let queued: Vec<SingerRef> = std::mem::take(&mut *self.reload_queue.lock());
        let mut seen = HashSet::new();
        for singer in queued {
            let id = singer.id();
            if !seen.insert(id.clone()) {
                continue;
            }
            log::info!("Reloading {id}");
            self.notify(SingerManagerEvent::Reloading(id.clone()));
            for attempt in 1..=RELOAD_RETRIES {
                let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| singer.reload()));
                if result.is_ok() {
                    break;
                }
                if attempt == RELOAD_RETRIES {
                    log::error!("Failed to reload {id}");
                } else {
                    log::error!("Retrying reload {id}");
                    std::thread::sleep(RELOAD_DEBOUNCE);
                }
            }
            log::info!("Reloaded {id}");
            self.notify(SingerManagerEvent::Reloaded(id));
        }
    }

    /// Frees the memory of singers no track uses any more. Call from the UI thread.
    pub fn release_singers_not_in_use(&self, project: &UProject) {
        let mut in_use: Vec<SingerRef> = Vec::new();
        for track in &project.tracks {
            if let Some(singer) = track.singer_ref.as_ref().filter(|s| s.found()) {
                if !in_use.iter().any(|s| s.id() == singer.id()) {
                    in_use.push(singer.clone());
                }
            }
        }
        let mut used = self.singers_used.lock();
        for singer in used.iter() {
            if !in_use.iter().any(|s| s.id() == singer.id()) {
                singer.free_memory();
            }
        }
        *used = in_use;
    }
}
