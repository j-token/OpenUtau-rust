use std::any::Any;
use std::borrow::Borrow;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};

use once_cell::sync::Lazy;
use openutau_core::ustx::{Singer, SingerRef, TextEncoding, UOto, USingerType, USubbank};
use parking_lot::{Mutex, MutexGuard, RwLock};

use crate::frq::FrqCache;
use crate::romaji;
use crate::text;
use crate::voicebank::Voicebank;
use crate::voicebank_loader;
use crate::watcher::FileWatcher;

/// Looks otos up by alias without storing the alias a second time as a map key.
#[derive(Clone)]
struct ByAlias(Arc<UOto>);

impl PartialEq for ByAlias {
    fn eq(&self, other: &Self) -> bool {
        self.0.alias == other.0.alias
    }
}
impl Eq for ByAlias {}
impl Hash for ByAlias {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.alias.as_str().hash(state)
    }
}
impl Borrow<str> for ByAlias {
    fn borrow(&self) -> &str {
        &self.0.alias
    }
}

/// Everything a load produces, published as one immutable snapshot so readers on other
/// threads never see a half-built oto map during a reload.
#[derive(Default)]
struct OtoData {
    subbanks: Vec<Arc<USubbank>>,
    otos: Vec<Arc<UOto>>,
    /// (oto set index, oto index) in the voicebank of each entry of `otos`, for writing back.
    sources: Vec<(u32, u32)>,
    oto_map: HashSet<ByAlias>,
    /// Indexes into `otos` of the map entries, in insertion order.
    mapped: Vec<u32>,
    errors: Vec<String>,
}

static EMPTY_DATA: Lazy<Arc<OtoData>> = Lazy::new(|| Arc::new(OtoData::default()));

/// Called with a singer whose files changed on disk, normally `SingerManager::schedule_reload`.
pub type ReloadScheduler = Arc<dyn Fn(SingerRef) + Send + Sync>;

pub struct ClassicSinger {
    self_ref: Weak<ClassicSinger>,
    voicebank: RwLock<Voicebank>,
    data: RwLock<Arc<OtoData>>,
    avatar_data: RwLock<Option<Arc<Vec<u8>>>>,
    loaded: AtomicBool,
    oto_dirty: AtomicBool,
    oto_watcher: Mutex<Option<FileWatcher>>,
    reload_scheduler: Mutex<Option<ReloadScheduler>>,
    session_lock: Mutex<()>,
    frqs: Mutex<FrqCache>,
}

impl ClassicSinger {
    pub fn new(voicebank: Voicebank) -> Arc<ClassicSinger> {
        Arc::new_cyclic(|self_ref| ClassicSinger {
            self_ref: self_ref.clone(),
            voicebank: RwLock::new(voicebank),
            data: RwLock::new(EMPTY_DATA.clone()),
            avatar_data: RwLock::new(None),
            loaded: AtomicBool::new(false),
            oto_dirty: AtomicBool::new(false),
            oto_watcher: Mutex::new(None),
            reload_scheduler: Mutex::new(None),
            session_lock: Mutex::new(()),
            frqs: Mutex::new(HashMap::new()),
        })
    }

    /// Where oto.ini changes on disk are reported. Without one, changes are only logged.
    pub fn set_reload_scheduler(&self, scheduler: Option<ReloadScheduler>) {
        *self.reload_scheduler.lock() = scheduler;
    }

    pub fn with_voicebank<R>(&self, f: impl FnOnce(&Voicebank) -> R) -> R {
        f(&self.voicebank.read())
    }

    pub fn use_filename_as_alias(&self) -> Option<bool> {
        self.voicebank.read().use_filename_as_alias
    }

    pub fn set_use_filename_as_alias(&self, value: Option<bool>) {
        self.voicebank.write().use_filename_as_alias = value;
    }

    /// Held while a session uses the singer, so `free_memory` does not run in the middle of it.
    pub fn session_lock(&self) -> MutexGuard<'_, ()> {
        self.session_lock.lock()
    }

    pub fn frqs(&self) -> MutexGuard<'_, FrqCache> {
        self.frqs.lock()
    }

    fn snapshot(&self) -> Arc<OtoData> {
        self.data.read().clone()
    }

    fn location_path(&self) -> PathBuf {
        self.voicebank.read().dir()
    }

    fn resolve(&self, relative: &Option<String>) -> String {
        match relative {
            Some(rel) => self.location_path().join(rel).to_string_lossy().into_owned(),
            None => String::new(),
        }
    }

    fn try_reload(&self) -> anyhow::Result<()> {
        self.voicebank.write().reload()?;
        self.load();
        self.loaded.store(true, Ordering::Release);
        let mut watcher = self.oto_watcher.lock();
        if watcher.is_none() {
            let weak = self.self_ref.clone();
            let scheduler = self.reload_scheduler.lock().clone();
            let location = self.location_path();
            match FileWatcher::oto(&location, move || {
                if let (Some(singer), Some(scheduler)) = (weak.upgrade(), &scheduler) {
                    scheduler(singer);
                }
            }) {
                Ok(w) => *watcher = Some(w),
                Err(e) => log::error!("Failed to watch {}: {e}", location.display()),
            }
        }
        self.oto_dirty.store(false, Ordering::Relaxed);
        Ok(())
    }

    fn load(&self) {
        self.load_avatar();
        let data = {
            let voicebank = self.voicebank.read();
            build_oto_data(&voicebank)
        };
        *self.data.write() = Arc::new(data);
    }

    fn load_avatar(&self) {
        let avatar = self.avatar();
        let data = if !avatar.is_empty() && Path::new(&avatar).is_file() {
            match std::fs::read(&avatar) {
                Ok(bytes) => Some(Arc::new(bytes)),
                Err(e) => {
                    log::error!("Failed to load avatar data. {e}");
                    None
                }
            }
        } else {
            log::error!("Avatar can't be found");
            None
        };
        *self.avatar_data.write() = data;
    }

    /// Replaces `target` with an edited copy and publishes it; the edit reaches oto.ini on `save`.
    /// Returns the new oto, or `None` if `target` is not in the current snapshot.
    pub fn update_oto(&self, target: &Arc<UOto>, edit: impl FnOnce(&mut UOto)) -> Option<Arc<UOto>> {
        let mut data = self.data.write();
        let index = data.otos.iter().position(|o| Arc::ptr_eq(o, target))?;
        let mut edited = (**target).clone();
        edit(&mut edited);
        let edited = Arc::new(edited);
        let mut otos = data.otos.clone();
        otos[index] = edited.clone();
        let mut oto_map = data.oto_map.clone();
        if oto_map.get(target.alias.as_str()).is_some_and(|o| Arc::ptr_eq(&o.0, target)) {
            oto_map.remove(target.alias.as_str());
            oto_map.insert(ByAlias(edited.clone()));
        }
        *data = Arc::new(OtoData {
            subbanks: data.subbanks.clone(),
            otos,
            sources: data.sources.clone(),
            oto_map,
            mapped: data.mapped.clone(),
            errors: data.errors.clone(),
        });
        Some(edited)
    }

    fn try_save(&self) -> anyhow::Result<()> {
        let data = self.snapshot();
        let mut voicebank = self.voicebank.write();
        for (oto, &(set, index)) in data.otos.iter().zip(&data.sources) {
            if let Some(target) = voicebank.oto_sets.get_mut(set as usize).and_then(|s| s.otos.get_mut(index as usize)) {
                target.offset = oto.offset;
                target.consonant = oto.consonant;
                target.cutoff = oto.cutoff;
                target.preutter = oto.preutter;
                target.overlap = oto.overlap;
            }
        }
        voicebank_loader::write_oto_sets(&voicebank)
    }

    fn try_get_mapped_oto_in(data: &OtoData, phoneme: &str, tone: i32) -> Option<Arc<UOto>> {
        let subbank = data.subbanks.iter().find(|s| s.color.is_empty() && s.tone_set.contains(&tone));
        if let Some(oto) = subbank.and_then(|s| lookup(data, &format!("{}{phoneme}{}", s.prefix, s.suffix))) {
            return Some(oto);
        }
        lookup(data, phoneme)
    }
}

fn lookup(data: &OtoData, alias: &str) -> Option<Arc<UOto>> {
    data.oto_map.get(alias).map(|o| o.0.clone())
}

fn build_oto_data(voicebank: &Voicebank) -> OtoData {
    let mut sorted: Vec<_> = voicebank.subbanks.iter().collect();
    sorted.sort_by_key(|s| std::cmp::Reverse(text::utf16_len(&s.prefix) + text::utf16_len(&s.suffix)));
    let subbanks: Vec<Arc<USubbank>> = sorted
        .into_iter()
        .map(|s| Arc::new(USubbank::new(&s.color, &s.prefix, &s.suffix, s.tone_ranges.as_deref().unwrap_or(&[]))))
        .collect();

    let mut groups: Vec<(String, String, Vec<Arc<USubbank>>)> = Vec::new();
    for subbank in &subbanks {
        match groups.iter_mut().find(|(p, s, _)| *p == subbank.prefix && *s == subbank.suffix) {
            Some(group) => group.2.push(subbank.clone()),
            None => groups.push((subbank.prefix.clone(), subbank.suffix.clone(), vec![subbank.clone()])),
        }
    }
    let dummy = vec![Arc::new(USubbank::new("", "", "", &[]))];

    let mut otos: Vec<UOto> = Vec::new();
    let mut sources = Vec::new();
    let mut errors = Vec::new();
    for (set_index, oto_set) in voicebank.oto_sets.iter().enumerate() {
        let location = if oto_set.file.as_os_str().is_empty() {
            PathBuf::new()
        } else {
            voicebank.base_path.join(text::dir_of(&oto_set.file))
        };
        for (oto_index, oto) in oto_set.otos.iter().enumerate() {
            if !oto.is_valid {
                if !oto.error.is_empty() {
                    errors.push(oto.error.clone());
                }
                continue;
            }
            let matched = groups.iter().find_map(|(prefix, suffix, group)| {
                let middle = oto.alias.strip_prefix(prefix.as_str())?.strip_suffix(suffix.as_str())?;
                Some((middle.to_string(), group))
            });
            let (phonetic, group) = matched.unwrap_or_else(|| (oto.phonetic.clone(), &dummy));
            let file = if oto.wav.is_empty() { String::new() } else { location.join(&oto.wav).to_string_lossy().into_owned() };
            let mut u_oto = UOto {
                alias: oto.alias.clone(),
                phonetic,
                set: oto_set.name.clone(),
                subbanks: group.clone(),
                file,
                display_file: oto.wav.clone(),
                ..Default::default()
            };
            u_oto.set_offset(oto.offset);
            u_oto.set_consonant(oto.consonant);
            u_oto.set_cutoff(oto.cutoff);
            u_oto.set_preutter(oto.preutter);
            u_oto.set_overlap(oto.overlap);
            otos.push(u_oto);
            sources.push((set_index as u32, oto_index as u32));
        }
    }

    let mut mapped = Vec::new();
    {
        let mut seen: HashSet<&str> = HashSet::new();
        for (i, oto) in otos.iter().enumerate() {
            if seen.insert(oto.alias.as_str()) {
                mapped.push(i as u32);
            }
        }
    }
    for &i in &mapped {
        let oto = &mut otos[i as usize];
        oto.search_terms.push(oto.alias.to_lowercase().replace(' ', ""));
        oto.search_terms.push(romaji::to_romaji(&oto.alias).to_lowercase().replace(' ', ""));
    }
    let otos: Vec<Arc<UOto>> = otos.into_iter().map(Arc::new).collect();
    let oto_map = mapped.iter().map(|&i| ByAlias(otos[i as usize].clone())).collect();
    OtoData { subbanks, otos, sources, oto_map, mapped, errors }
}

impl Singer for ClassicSinger {
    fn id(&self) -> String {
        self.voicebank.read().id.clone()
    }
    fn name(&self) -> String {
        self.voicebank.read().name.clone()
    }
    fn localized_names(&self) -> Option<HashMap<String, String>> {
        let voicebank = self.voicebank.read();
        (!voicebank.localized_names.is_empty()).then(|| voicebank.localized_names.clone())
    }
    fn search_terms(&self) -> Vec<String> {
        self.voicebank.read().search_terms.clone()
    }
    fn singer_type(&self) -> USingerType {
        self.voicebank.read().singer_type
    }
    fn base_path(&self) -> String {
        self.voicebank.read().base_path.to_string_lossy().into_owned()
    }
    fn author(&self) -> String {
        self.voicebank.read().author.clone()
    }
    fn voice(&self) -> String {
        self.voicebank.read().voice.clone()
    }
    fn location(&self) -> String {
        self.location_path().to_string_lossy().into_owned()
    }
    fn web(&self) -> String {
        self.voicebank.read().web.clone()
    }
    fn version(&self) -> String {
        self.voicebank.read().version.clone()
    }
    fn other_info(&self) -> String {
        self.voicebank.read().other_info.clone()
    }
    fn errors(&self) -> Vec<String> {
        self.snapshot().errors.clone()
    }
    fn avatar(&self) -> String {
        let image = self.voicebank.read().image.clone();
        self.resolve(&image)
    }
    fn avatar_data(&self) -> Option<Arc<Vec<u8>>> {
        self.avatar_data.read().clone()
    }
    fn portrait(&self) -> String {
        let portrait = self.voicebank.read().portrait.clone();
        self.resolve(&portrait)
    }
    fn portrait_opacity(&self) -> f32 {
        self.voicebank.read().portrait_opacity
    }
    fn portrait_height(&self) -> i32 {
        self.voicebank.read().portrait_height
    }
    fn sample(&self) -> String {
        let sample = self.voicebank.read().sample.clone();
        self.resolve(&sample)
    }
    fn default_phonemizer(&self) -> String {
        self.voicebank.read().default_phonemizer.clone()
    }
    fn text_file_encoding(&self) -> TextEncoding {
        text::to_text_encoding(self.voicebank.read().text_file_encoding)
    }
    fn subbanks(&self) -> Vec<Arc<USubbank>> {
        self.snapshot().subbanks.clone()
    }
    fn otos(&self) -> Vec<Arc<UOto>> {
        self.snapshot().otos.clone()
    }
    fn found(&self) -> bool {
        true
    }
    fn loaded(&self) -> bool {
        self.loaded.load(Ordering::Acquire)
    }
    fn oto_dirty(&self) -> bool {
        self.oto_dirty.load(Ordering::Relaxed)
    }
    fn set_oto_dirty(&self, dirty: bool) {
        self.oto_dirty.store(dirty, Ordering::Relaxed);
    }
    fn ensure_loaded(&self) {
        if !self.loaded() {
            self.reload();
        }
    }
    fn reload(&self) {
        if let Err(e) = self.try_reload() {
            log::error!("Failed to load {}: {e:#}", self.voicebank.read().file.display());
        }
    }
    fn save(&self) {
        let watcher = self.oto_watcher.lock();
        if let Some(w) = watcher.as_ref() {
            w.set_paused(true);
        }
        if let Err(e) = self.try_save() {
            log::error!("Failed to save otos of {}: {e:#}", self.id());
        }
        if let Some(w) = watcher.as_ref() {
            w.set_paused(false);
        }
    }
    fn try_get_oto(&self, phoneme: &str) -> Option<Arc<UOto>> {
        lookup(&self.snapshot(), phoneme)
    }
    fn try_get_mapped_oto(&self, phoneme: &str, tone: i32, color: Option<&str>) -> Option<Arc<UOto>> {
        let data = self.snapshot();
        if let Some(color) = color {
            let subbank = data.subbanks.iter().find(|s| s.color == color && s.tone_set.contains(&tone));
            if let Some(oto) = subbank.and_then(|s| lookup(&data, &format!("{}{phoneme}{}", s.prefix, s.suffix))) {
                return Some(oto);
            }
        }
        Self::try_get_mapped_oto_in(&data, phoneme, tone)
    }
    /// Phonetic suggestions first (shortest, then alphabetical) unless `is_alias`, then aliases.
    fn get_suggestions(&self, text: &str, is_alias: bool) -> Vec<(String, Arc<UOto>)> {
        let data = self.snapshot();
        let text = text.to_lowercase().replace(' ', "");
        let all = text.is_empty();
        let filtered: Vec<&Arc<UOto>> = data
            .mapped
            .iter()
            .map(|&i| &data.otos[i as usize])
            .filter(|oto| all || oto.search_terms.iter().any(|term| term.contains(&text)))
            .collect();
        let mut result: Vec<(String, Arc<UOto>)> = Vec::new();
        let mut keys: HashSet<String> = HashSet::new();
        if !is_alias {
            for oto in &filtered {
                if !oto.phonetic.is_empty() && keys.insert(oto.phonetic.clone()) {
                    result.push((oto.phonetic.clone(), (*oto).clone()));
                }
            }
            result.sort_by(|a, b| text::utf16_len(&a.0).cmp(&text::utf16_len(&b.0)).then_with(|| a.0.cmp(&b.0)));
        }
        for oto in &filtered {
            if !oto.alias.is_empty() && keys.insert(oto.alias.clone()) {
                result.push((oto.alias.clone(), (*oto).clone()));
            }
        }
        result
    }
    fn load_portrait(&self) -> Option<Vec<u8>> {
        let portrait = self.portrait();
        if portrait.is_empty() {
            return None;
        }
        std::fs::read(portrait).ok()
    }
    fn free_memory(&self) {
        log::info!("Freeing memory for singer {}", self.id());
        let _session = self.session_lock.lock();
        *self.oto_watcher.lock() = None;
        *self.data.write() = EMPTY_DATA.clone();
        self.loaded.store(false, Ordering::Release);
    }
    fn as_any(&self) -> &dyn Any {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::voicebank_loader::CHAR_TXT;

    fn test_files() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../OpenUtau.Test/Files")
    }

    fn load_singer(name: &str) -> Arc<ClassicSinger> {
        voicebank_loader::set_is_test(true);
        let base = test_files();
        let voicebank = Voicebank::new(base.join(name).join(CHAR_TXT), base);
        let singer = ClassicSinger::new(voicebank);
        singer.ensure_loaded();
        singer
    }

    #[test]
    fn lookups_never_observe_a_partial_reload() {
        let singer = load_singer("ja_cv");
        let aliases: Vec<String> = singer.otos().iter().map(|o| o.alias.clone()).collect();
        assert!(!aliases.is_empty());
        let oto_count = singer.otos().len();
        let stop = Arc::new(AtomicBool::new(false));

        let reader = {
            let singer = singer.clone();
            let stop = stop.clone();
            std::thread::spawn(move || {
                while !stop.load(Ordering::Relaxed) {
                    assert_eq!(singer.otos().len(), oto_count);
                    for alias in &aliases {
                        assert!(singer.try_get_mapped_oto(alias, 60, None).is_some(), "{alias}");
                    }
                }
            })
        };
        for _ in 0..20 {
            if reader.is_finished() {
                break;
            }
            singer.reload();
        }
        stop.store(true, Ordering::Relaxed);

        reader.join().unwrap();
    }

    #[test]
    fn tone_selects_subbank_by_suffix() {
        let singer = load_singer("de_diphone");

        let high = singer.try_get_mapped_oto("- aa", 72, None).unwrap();
        let low = singer.try_get_mapped_oto("- aa", 50, None).unwrap();

        assert_eq!(high.alias, "- aa_F4");
        assert_eq!(high.phonetic, "- aa");
        assert_eq!(low.alias, "- aa_F3");
        assert_eq!(singer.default_phonemizer(), "OpenUtau.Plugin.Builtin.GermanDiphonePhonemizer");
        assert_eq!(singer.name(), "DE Diphone Test");
    }

    #[test]
    fn suggestions_list_phonetics_before_aliases() {
        let singer = load_singer("de_diphone");

        let suggestions = singer.get_suggestions("- AA", false);
        let keys: Vec<&str> = suggestions.iter().map(|(k, _)| k.as_str()).collect();

        assert_eq!(keys[0], "- aa");
        assert!(keys.contains(&"- aa_F4"));
        assert!(keys.iter().position(|k| *k == "- aa_F4") > Some(0));
    }

    #[test]
    fn free_memory_unloads_until_next_use() {
        let singer = load_singer("ja_cv");

        singer.free_memory();
        assert!(!singer.loaded());
        assert!(singer.otos().is_empty());
        singer.ensure_loaded();

        assert!(singer.loaded());
        assert!(!singer.otos().is_empty());
    }
}
