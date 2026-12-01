//! Port of `Api/PhonemizerRunner.cs` and the request building of `UVoicePart.Validate`.
//!
//! The owner (UI) thread builds a request from a snapshot of a part during validation and pushes it;
//! a background thread runs the phonemizers and sends back `RunnerEvent`s, which
//! `DocManager::pump` applies on the owner thread.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use openutau_core::api::{self, Note, Phonemizer, PhonemeAttributes, PhonemizerContext, PhonemizerFactory};
use openutau_core::ustx::{
    abbr, PartId, PhonemizerPhoneme, PhonemizerResponse, SingerRef, UNote, UPart, UProject, UTrack, ValidateHooks,
};
use openutau_core::util::now_file_time_utc;

/// Splits a lyric into the text and the phonetic hint inside `[...]`, matching the original's
/// greedy `\[(.*)\]`: from the first `[` to the last `]` after it.
pub fn split_phonetic_hint(lyric: &str) -> (String, Option<String>) {
    let Some(open) = lyric.find('[') else {
        return (lyric.to_string(), None);
    };
    let Some(close) = lyric[open + 1..].rfind(']').map(|i| i + open + 1) else {
        return (lyric.to_string(), None);
    };
    let hint = lyric[open + 1..close].to_string();
    (format!("{}{}", &lyric[..open], &lyric[close + 1..]), Some(hint))
}

/// `UNote.ToPhonemizerNote`: the phonemizer's view of a note, positioned in project ticks.
pub fn to_phonemizer_note(note: &UNote, track: &UTrack, part_position: i32) -> Note {
    let (lyric, hint) = split_phonetic_hint(&note.lyric);
    let mut attributes: Vec<PhonemeAttributes> = Vec::new();
    for exp in &note.phoneme_expressions {
        if ![abbr::VEL, abbr::ALT, abbr::CLR, abbr::SHFT].contains(&exp.abbr.as_str()) {
            continue;
        }
        let Some(index) = exp.index else {
            continue;
        };
        let pos = match attributes.iter().position(|a| a.index == index) {
            Some(pos) => pos,
            None => {
                attributes.push(PhonemeAttributes::default());
                attributes.len() - 1
            }
        };
        let attr = &mut attributes[pos];
        attr.index = index;
        match exp.abbr.as_str() {
            abbr::VEL => attr.consonant_stretch_ratio = Some(2f64.powf(1.0 - exp.value as f64 / 100.0)),
            abbr::ALT if exp.value != 0.0 => attr.alternate = Some(exp.value as i32),
            abbr::CLR => {
                if let Some(exp_descriptor) = &track.voice_color_exp {
                    let option = usize::try_from(exp.value as i32).ok().and_then(|i| exp_descriptor.option_list().get(i));
                    if let Some(option) = option {
                        attr.voice_color = Some(option.clone());
                    }
                }
            }
            abbr::SHFT => attr.tone_shift = Some(exp.value as i32),
            _ => {}
        }
    }
    Note {
        lyric: lyric.trim().to_string(),
        phonetic_hint: hint.map(|h| h.trim().to_string()),
        tone: note.tone,
        position: part_position + note.position,
        duration: note.duration,
        phoneme_attributes: attributes,
    }
}

/// A phonemizer a request uses. Slot 0 is the track's; the others serve notes' phonemizer overrides.
#[derive(Clone)]
pub struct PhonemizerSlot {
    pub name: String,
    pub factory: PhonemizerFactory,
}

pub struct PhonemizerRequest {
    pub part_id: PartId,
    pub track_no: usize,
    pub timestamp: i64,
    pub singer: Option<SingerRef>,
    pub note_indexes: Vec<usize>,
    pub notes: Vec<Vec<Note>>,
    pub phonemizers: Vec<PhonemizerSlot>,
    pub note_phonemizer_indices: Vec<usize>,
    pub context: PhonemizerContext,
}

/// Paths phonemizers read, copied into every request's context.
#[derive(Clone, Debug, Default)]
pub struct PhonemizerPaths {
    pub dictionaries_path: PathBuf,
    pub plugin_dir: PathBuf,
}

fn track_factory(track: &UTrack) -> PhonemizerFactory {
    api::find_factory(&track.phonemizer_id).unwrap_or_else(api::default_phonemizer_factory)
}

/// Builds the request `UVoicePart.Validate` pushes: note groups of a leading note and its extender notes,
/// skipping notes with overlap errors, and the phonemizer of each group.
pub fn build_request(project: &UProject, part_index: usize, paths: &PhonemizerPaths) -> Option<PhonemizerRequest> {
    let UPart::Voice(part) = project.parts.get(part_index)? else {
        return None;
    };
    let track = project.tracks.get(part.track_no)?;
    let track_factory = track_factory(track);
    let mut phonemizers = vec![PhonemizerSlot { name: track_factory.name.clone(), factory: track_factory }];
    let mut all_factories: Option<Vec<PhonemizerFactory>> = None;
    let mut note_indexes = Vec::new();
    let mut notes = Vec::new();
    let mut note_phonemizer_indices = Vec::new();

    for (i, note) in part.notes.iter().enumerate() {
        if note.overlap_error || note.extends.is_some() {
            continue;
        }
        let mut group = vec![to_phonemizer_note(note, track, part.position)];
        let mut next = note.next;
        while let Some(j) = next.filter(|&j| part.notes[j].extends == Some(i)) {
            group.push(to_phonemizer_note(&part.notes[j], track, part.position));
            next = part.notes[j].next;
        }
        notes.push(group);
        note_indexes.push(i);

        let override_name = note.phonemizer_override.as_deref().filter(|n| !n.is_empty());
        let slot = match override_name {
            None => 0,
            Some(name) => match phonemizers.iter().position(|s| s.name == name) {
                Some(slot) => slot,
                None => {
                    let factories = all_factories.get_or_insert_with(api::all_factories);
                    match factories.iter().find(|f| f.name == name) {
                        Some(factory) => {
                            phonemizers.push(PhonemizerSlot { name: name.to_string(), factory: factory.clone() });
                            phonemizers.len() - 1
                        }
                        None => 0,
                    }
                }
            },
        };
        note_phonemizer_indices.push(slot);
    }

    Some(PhonemizerRequest {
        part_id: part.id,
        track_no: part.track_no,
        timestamp: now_file_time_utc(),
        singer: track.singer_ref.clone(),
        note_indexes,
        notes,
        phonemizers,
        note_phonemizer_indices,
        context: PhonemizerContext {
            time_axis: project.time_axis.clone(),
            exp_table: track.exp_table.clone(),
            dictionaries_path: paths.dictionaries_path.clone(),
            plugin_dir: paths.plugin_dir.clone(),
        },
    })
}

/// What the runner thread sends back to the owner thread.
pub enum RunnerEvent {
    Response(PhonemizerResponse),
    Progress { progress: f64, info: String },
}

enum WorkerMessage {
    Request(Box<PhonemizerRequest>),
    ResetOverridePhonemizers,
    Shutdown,
}

/// Called from the runner thread after it sent events, so the UI can schedule a `pump`.
pub type Waker = Arc<dyn Fn() + Send + Sync>;

/// Phonemizer instances, owned by the runner thread.
#[derive(Default)]
struct WorkerState {
    /// By track number: the factory id the instance was made from, and the instance.
    track_phonemizers: HashMap<usize, (String, Box<dyn Phonemizer>)>,
    /// The phonemizers made for notes' phonemizer overrides, per part and phonemizer name.
    override_phonemizers: HashMap<(PartId, String), Box<dyn Phonemizer>>,
}

pub struct PhonemizerRunner {
    sender: Sender<WorkerMessage>,
    events: Receiver<RunnerEvent>,
    pending: Arc<(Mutex<usize>, Condvar)>,
    paths: PhonemizerPaths,
    thread: Option<JoinHandle<()>>,
}

impl PhonemizerRunner {
    pub fn new(paths: PhonemizerPaths, waker: Option<Waker>) -> Self {
        let (sender, receiver) = mpsc::channel();
        let (event_sender, events) = mpsc::channel();
        let pending = Arc::new((Mutex::new(0usize), Condvar::new()));
        let worker_pending = pending.clone();
        let thread = std::thread::Builder::new()
            .name("phonemizer".into())
            .spawn(move || phonemizer_loop(receiver, event_sender, worker_pending, waker))
            .expect("failed to start the phonemizer thread");
        PhonemizerRunner { sender, events, pending, paths, thread: Some(thread) }
    }

    pub fn paths(&self) -> &PhonemizerPaths {
        &self.paths
    }

    pub fn push(&self, request: PhonemizerRequest) {
        *self.pending.0.lock().unwrap() += 1;
        if self.sender.send(WorkerMessage::Request(Box::new(request))).is_err() {
            *self.pending.0.lock().unwrap() -= 1;
        }
    }

    /// Drops the phonemizers made for note overrides, so the next requests make new ones.
    pub fn reset_override_phonemizers(&self) {
        let _ = self.sender.send(WorkerMessage::ResetOverridePhonemizers);
    }

    pub fn try_recv(&self) -> Option<RunnerEvent> {
        self.events.try_recv().ok()
    }

    /// Blocks until every pushed request was processed. For command line use and tests.
    pub fn wait_finish(&self) {
        let (count, idle) = &*self.pending;
        let mut count = count.lock().unwrap();
        while *count > 0 {
            count = idle.wait(count).unwrap();
        }
    }
}

impl Drop for PhonemizerRunner {
    fn drop(&mut self) {
        let _ = self.sender.send(WorkerMessage::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// `ValidateHooks` pushing phonemizer requests to the runner; without a runner nothing is requested.
pub struct PhonemizerHooks<'a>(pub Option<&'a PhonemizerRunner>);

impl ValidateHooks for PhonemizerHooks<'_> {
    fn request_phonemize(&mut self, project: &UProject, part_index: usize) -> Option<i64> {
        let runner = self.0?;
        let request = build_request(project, part_index, runner.paths())?;
        let timestamp = request.timestamp;
        runner.push(request);
        Some(timestamp)
    }
}

fn phonemizer_loop(
    receiver: Receiver<WorkerMessage>,
    events: Sender<RunnerEvent>,
    pending: Arc<(Mutex<usize>, Condvar)>,
    waker: Option<Waker>,
) {
    let mut state = WorkerState::default();
    let emit = |event: RunnerEvent| {
        if events.send(event).is_ok() {
            if let Some(waker) = &waker {
                waker();
            }
        }
    };
    while let Ok(first) = receiver.recv() {
        let mut requests = Vec::new();
        for message in std::iter::once(first).chain(receiver.try_iter()) {
            match message {
                WorkerMessage::Request(request) => requests.push(request),
                WorkerMessage::ResetOverridePhonemizers => state.override_phonemizers.clear(),
                WorkerMessage::Shutdown => return,
            }
        }
        let count = requests.len();
        let mut parts = HashSet::new();
        for request in requests.into_iter().rev() {
            if parts.insert(request.part_id) {
                let response = phonemize(*request, &mut state, &emit);
                emit(RunnerEvent::Response(response));
            }
        }
        let (pending_count, idle) = &*pending;
        let mut pending_count = pending_count.lock().unwrap();
        *pending_count = pending_count.saturating_sub(count);
        if *pending_count == 0 {
            idle.notify_all();
        }
    }
}

/// Calls `set_singer`, showing "Initializing ..." only if it takes noticeably long,
/// so the common no-op call does not flicker the progress bar.
fn set_singer_with_progress(
    phonemizer: &mut dyn Phonemizer,
    name: &str,
    singer: Option<SingerRef>,
    emit: &(dyn Fn(RunnerEvent) + Sync),
) -> anyhow::Result<()> {
    const SHOW_AFTER: Duration = Duration::from_millis(300);
    std::thread::scope(|scope| {
        let (done, wait_done) = mpsc::channel::<()>();
        scope.spawn(move || {
            if wait_done.recv_timeout(SHOW_AFTER) == Err(RecvTimeoutError::Timeout) {
                emit(RunnerEvent::Progress { progress: 0.0, info: format!("Initializing {name}...") });
                let _ = wait_done.recv();
                emit(RunnerEvent::Progress { progress: 0.0, info: String::new() });
            }
        });
        let result = phonemizer.set_singer(singer);
        drop(done);
        result
    })
}

fn to_response_phoneme(phoneme: api::Phoneme) -> PhonemizerPhoneme {
    PhonemizerPhoneme {
        index: phoneme.index,
        phoneme: phoneme.phoneme,
        position: phoneme.position,
        error: phoneme.error,
        expressions: phoneme.expressions.into_iter().map(|e| (e.abbr, e.value)).collect(),
    }
}

struct Instance {
    phonemizer: Box<dyn Phonemizer>,
    setup_error: Option<String>,
}

fn take_instances(request: &PhonemizerRequest, state: &mut WorkerState) -> Vec<Instance> {
    request
        .phonemizers
        .iter()
        .enumerate()
        .map(|(slot, s)| {
            let existing = if slot == 0 {
                state.track_phonemizers.remove(&request.track_no).filter(|(id, _)| *id == s.factory.id).map(|(_, p)| p)
            } else {
                state.override_phonemizers.remove(&(request.part_id, s.name.clone()))
            };
            Instance { phonemizer: existing.unwrap_or_else(|| s.factory.create()), setup_error: None }
        })
        .collect()
}

fn return_instances(request: &PhonemizerRequest, state: &mut WorkerState, instances: Vec<Instance>) {
    for (slot, instance) in instances.into_iter().enumerate() {
        let s = &request.phonemizers[slot];
        if slot == 0 {
            state.track_phonemizers.insert(request.track_no, (s.factory.id.clone(), instance.phonemizer));
        } else {
            state.override_phonemizers.insert((request.part_id, s.name.clone()), instance.phonemizer);
        }
    }
}

fn phonemize(mut request: PhonemizerRequest, state: &mut WorkerState, emit: &(dyn Fn(RunnerEvent) + Sync)) -> PhonemizerResponse {
    let empty = |request: &PhonemizerRequest| PhonemizerResponse {
        part_id: request.part_id,
        timestamp: request.timestamp,
        note_indexes: request.note_indexes.clone(),
        phonemes: Vec::new(),
    };
    let Some(singer) = request.singer.clone() else {
        return empty(&request);
    };
    if request.phonemizers.is_empty() {
        return empty(&request);
    }
    // The pass competes with these CPU models for cores, and the phonemes produced here
    // invalidate it anyway.
    let _pre_render_hold = openutau_core::util::pre_render_hold::hold_pre_render();

    let mut instances = take_instances(&request, state);
    for (slot, instance) in instances.iter_mut().enumerate() {
        let name = &request.phonemizers[slot].name;
        if let Err(e) = set_singer_with_progress(instance.phonemizer.as_mut(), name, Some(singer.clone()), emit) {
            log::error!("phonemizer failed to set singer. {e:?}");
            instance.setup_error = Some(e.to_string());
            continue;
        }
        if let Err(e) = instance.phonemizer.set_up(&request.notes, &request.context) {
            log::error!("phonemizer failed to setup. {e:?}");
            instance.setup_error = Some(e.to_string());
        }
    }

    let notes = &mut request.notes;
    let mut result: Vec<Vec<PhonemizerPhoneme>> = Vec::with_capacity(notes.len());
    for i in (0..notes.len()).rev() {
        let instance = &mut instances[request.note_phonemizer_indices[i]];
        if let Some(error) = &instance.setup_error {
            result.push(vec![PhonemizerPhoneme {
                phoneme: "error".into(),
                position: notes[i][0].position,
                error: Some(error.clone()),
                ..Default::default()
            }]);
            continue;
        }
        let next = notes.get(i + 1).map(|group| group[0].clone());
        if let (Some(next_phonemes), true) = (result.last(), next.is_some()) {
            if let Some(first) = next_phonemes.first() {
                let last = notes[i].last_mut().unwrap();
                last.duration += 0.min(first.position - last.end());
            }
        }
        let prev_is_neighbour = i > 0 && notes[i - 1].last().unwrap().end() >= notes[i][0].position;
        let next_is_neighbour = next.as_ref().is_some_and(|next| notes[i].last().unwrap().end() >= next.position);
        let prev = (i > 0).then(|| &notes[i - 1][0]);
        let prevs: &[Note] = if prev_is_neighbour { &notes[i - 1] } else { &[] };
        let processed = instance.phonemizer.process(
            &notes[i],
            prev,
            next.as_ref(),
            if prev_is_neighbour { prev } else { None },
            if next_is_neighbour { next.as_ref() } else { None },
            prevs,
            &request.context,
        );
        let mut phonemes = match processed {
            Ok(result) => result.phonemes,
            Err(e) => {
                log::error!("phonemizer error {} {e:?}", notes[i][0].lyric);
                vec![api::Phoneme { phoneme: "error".into(), error: Some(e.to_string()), ..Default::default() }]
            }
        };
        if instance.phonemizer.legacy_mapping() {
            for phoneme in &mut phonemes {
                if let Some(oto) = singer.try_get_mapped_oto(&phoneme.phoneme, notes[i][0].tone, None) {
                    phoneme.phoneme = oto.alias.clone();
                }
            }
        }
        let offset = notes[i][0].position;
        result.push(
            phonemes
                .into_iter()
                .map(|mut p| {
                    p.position += offset;
                    to_response_phoneme(p)
                })
                .collect(),
        );
    }
    result.reverse();

    for instance in &mut instances {
        instance.phonemizer.clean_up();
    }
    return_instances(&request, state, instances);

    PhonemizerResponse {
        part_id: request.part_id,
        timestamp: request.timestamp,
        note_indexes: request.note_indexes,
        phonemes: result,
    }
}
