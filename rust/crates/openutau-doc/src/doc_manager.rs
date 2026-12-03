//! Port of `DocManager.cs`: owns the project on the UI thread, runs commands in undo groups,
//! validates, and publishes commands and notifications to subscribers.

use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};

use openutau_core::format::ustx;
use openutau_core::ustx::{CurveSelection, UNote, UPart, UProject, ValidateOptions};

use crate::command::{UCommand, UCommandGroup};
use crate::notification::{Notification, Warning};
use crate::phonemizer_runner::{PhonemizerHooks, PhonemizerPaths, PhonemizerRunner, RunnerEvent, Waker};

/// What subscribers receive, as `ICmdSubscriber.OnNext` does.
pub enum DocEvent<'a> {
    Command { command: &'a dyn UCommand, is_undo: bool },
    Notification(&'a Notification),
}

pub type SubscriberId = u64;
type Subscriber = Box<dyn FnMut(&DocEvent, &UProject)>;

#[derive(Default)]
struct Subscribers {
    next_id: SubscriberId,
    list: Vec<(SubscriberId, Subscriber)>,
}

impl Subscribers {
    fn publish(&mut self, event: &DocEvent, project: &UProject) {
        for (_, subscriber) in &mut self.list {
            subscriber(event, project);
        }
    }
}

/// Validation that covers both: a step is skipped only if both skip it.
fn merge_options(a: &ValidateOptions, b: &ValidateOptions) -> ValidateOptions {
    ValidateOptions {
        skip_timing: a.skip_timing && b.skip_timing,
        part: if a.part == b.part { a.part } else { None },
        skip_phonemizer: a.skip_phonemizer && b.skip_phonemizer,
        skip_phoneme: a.skip_phoneme && b.skip_phoneme,
    }
}

/// The commands of a group in order of first appearance, with repeats counted,
/// e.g. "Move 1 notes x85, Change 1 notes duration x3".
fn describe_commands(commands: &[Box<dyn UCommand>]) -> String {
    let mut counts: HashMap<String, usize> = HashMap::new();
    let mut order = Vec::new();
    for command in commands {
        let name = command.description();
        let count = counts.entry(name.clone()).or_insert(0);
        if *count == 0 {
            order.push(name);
        }
        *count += 1;
    }
    order
        .iter()
        .map(|name| match counts[name] {
            1 => name.clone(),
            n => format!("{name} x{n}"),
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Posts notifications to the document from any thread; `DocManager::pump` delivers them.
#[derive(Clone)]
pub struct DocSender {
    sender: Sender<Notification>,
    waker: Option<Waker>,
}

impl DocSender {
    pub fn post(&self, notification: Notification) {
        if self.sender.send(notification).is_ok() {
            if let Some(waker) = &self.waker {
                waker();
            }
        }
    }
}

pub struct DocManager {
    project: UProject,
    undo_queue: VecDeque<UCommandGroup>,
    redo_queue: VecDeque<UCommandGroup>,
    undo_group: Option<UCommandGroup>,
    next_group_id: u64,
    /// Validation owed by the commands since the last frame, merged into one.
    pending_validate: Option<ValidateOptions>,
    saved_point: Option<u64>,
    autosaved_point: Option<u64>,
    /// Set after recovering a backup, so it is not taken as saved.
    pub recovered: bool,
    /// When set, command validation waits for `flush_validation`, which the UI calls once per frame.
    pub validate_per_frame: bool,
    pub undo_limit: usize,
    pub play_pos_tick: i32,
    pub range_start_tick: i32,
    pub range_end_tick: i32,
    warnings: Vec<Warning>,
    revision: u64,
    pub parts_clipboard: Option<Vec<UPart>>,
    pub notes_clipboard: Option<Vec<UNote>>,
    pub curves_clipboard: Option<CurveSelection>,
    /// Where untitled projects are autosaved (`PathManager.BackupsPath`).
    pub backups_dir: PathBuf,
    /// Whether a singer id is still installed, for `SingersRefreshed`/`OtoChanged`.
    pub is_singer_installed: Box<dyn Fn(&str) -> bool>,
    runner: Option<PhonemizerRunner>,
    subscribers: Subscribers,
    posted: Receiver<Notification>,
    poster: Sender<Notification>,
    waker: Option<Waker>,
}

impl Default for DocManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DocManager {
    /// A document manager without a phonemizer runner; see `start_phonemizer_runner`.
    pub fn new() -> Self {
        let (poster, posted) = mpsc::channel();
        DocManager {
            project: UProject::default(),
            undo_queue: VecDeque::new(),
            redo_queue: VecDeque::new(),
            undo_group: None,
            next_group_id: 1,
            pending_validate: None,
            saved_point: None,
            autosaved_point: None,
            recovered: false,
            validate_per_frame: false,
            undo_limit: 100,
            play_pos_tick: 0,
            range_start_tick: 0,
            range_end_tick: 0,
            warnings: Vec::new(),
            revision: 0,
            parts_clipboard: None,
            notes_clipboard: None,
            curves_clipboard: None,
            backups_dir: PathBuf::from("Backups"),
            is_singer_installed: Box::new(|_| true),
            runner: None,
            subscribers: Subscribers::default(),
            posted,
            poster,
            waker: None,
        }
    }

    /// Starts the background phonemizer thread. `waker` is called from other threads whenever
    /// `pump` has something to do.
    pub fn start_phonemizer_runner(&mut self, paths: PhonemizerPaths, waker: Option<Waker>) {
        self.waker = waker.clone();
        self.runner = Some(PhonemizerRunner::new(paths, waker));
    }

    pub fn phonemizer_runner(&self) -> Option<&PhonemizerRunner> {
        self.runner.as_ref()
    }

    pub fn sender(&self) -> DocSender {
        DocSender { sender: self.poster.clone(), waker: self.waker.clone() }
    }

    pub fn project(&self) -> &UProject {
        &self.project
    }

    /// Direct access for edits that bypass undo, like the original's direct field writes
    /// (track volume, mute, solo). Validate afterwards if derived data depends on them.
    pub fn project_mut(&mut self) -> &mut UProject {
        &mut self.project
    }

    /// Monotonic revision of the document, bumped by every committed change.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn warnings(&self) -> &[Warning] {
        &self.warnings
    }

    pub fn has_open_undo_group(&self) -> bool {
        self.undo_group.is_some()
    }

    pub fn subscribe(&mut self, subscriber: impl FnMut(&DocEvent, &UProject) + 'static) -> SubscriberId {
        self.subscribers.next_id += 1;
        let id = self.subscribers.next_id;
        self.subscribers.list.push((id, Box::new(subscriber)));
        id
    }

    pub fn unsubscribe(&mut self, id: SubscriberId) {
        self.subscribers.list.retain(|(i, _)| *i != id);
    }

    pub fn changes_saved(&self) -> bool {
        let project_saved = self.project.saved || (self.project.tracks.len() <= 1 && self.project.parts.is_empty());
        let at_saved_point = match self.undo_queue.back() {
            Some(last) => self.saved_point == Some(last.id),
            None => self.saved_point.is_none(),
        };
        project_saved && at_saved_point && !self.recovered
    }

    fn validate_with_runner(&mut self, options: &ValidateOptions) {
        let mut hooks = PhonemizerHooks(self.runner.as_ref());
        self.project.validate(options, &mut hooks);
    }

    /// A full validate covers anything pending.
    fn validate_and_refresh(&mut self) {
        self.pending_validate = None;
        self.validate_with_runner(&ValidateOptions::default());
    }

    fn queue_validate(&mut self, options: ValidateOptions) {
        if !self.validate_per_frame {
            self.validate_with_runner(&options);
            return;
        }
        self.pending_validate = Some(match &self.pending_validate {
            Some(pending) => merge_options(pending, &options),
            None => options,
        });
    }

    /// Runs the validation owed by queued commands, if any.
    pub fn flush_validation(&mut self) {
        if let Some(options) = self.pending_validate.take() {
            self.validate_with_runner(&options);
        }
    }

    pub fn start_undo_group(&mut self, name_key: Option<&str>, defer_validate: bool) {
        if self.undo_group.is_some() {
            log::error!("undoGroup already started");
            self.end_undo_group();
        }
        self.undo_group = Some(UCommandGroup::new(self.next_group_id, name_key.map(String::from), defer_validate));
        self.next_group_id += 1;
    }

    pub fn end_undo_group(&mut self) {
        let Some(mut group) = self.undo_group.take() else {
            log::error!("No active undoGroup to end.");
            return;
        };
        self.flush_validation();
        let committed = !group.commands.is_empty();
        if committed {
            self.revision += 1;
            self.redo_queue.clear();
        }
        if group.defer_validate {
            self.validate_and_refresh();
        }
        if committed {
            log::info!("Undo group {:?}: {}", group.name_key, describe_commands(&group.commands));
        }
        group.merge(&mut self.project);
        if committed {
            self.undo_queue.push_back(group);
        }
        while self.undo_queue.len() > self.undo_limit {
            self.undo_queue.pop_front();
        }
        self.notify(Notification::pre_render());
    }

    /// Executes a command in the open undo group. Without one the command is dropped, as in the original.
    pub fn execute(&mut self, mut command: Box<dyn UCommand>) {
        let Some(group) = self.undo_group.as_mut() else {
            log::error!("No active UndoGroup {}", command.description());
            return;
        };
        command.execute(&mut self.project);
        if !command.silent() {
            log::debug!("ExecuteCmd {}", command.description());
        }
        let defer = group.defer_validate;
        let options = command.validate_options();
        group.commands.push(command);
        let command = group.commands.last().unwrap();
        self.subscribers.publish(&DocEvent::Command { command: command.as_ref(), is_undo: false }, &self.project);
        if !defer {
            self.queue_validate(options);
        }
    }

    /// Applies commands without recording undo. Still notifies subscribers.
    pub fn apply_transient(
        &mut self,
        commands: Vec<Box<dyn UCommand>>,
        validate_options: Option<ValidateOptions>,
        pre_render: bool,
    ) {
        self.revision += 1;
        for mut command in commands {
            command.execute(&mut self.project);
            self.subscribers.publish(&DocEvent::Command { command: command.as_ref(), is_undo: false }, &self.project);
        }
        if let Some(options) = validate_options {
            self.validate_with_runner(&options);
            if pre_render {
                self.notify(Notification::pre_render());
            }
        }
    }

    fn unexecute_group(&mut self, commands: &mut [Box<dyn UCommand>]) {
        for i in (0..commands.len()).rev() {
            commands[i].unexecute(&mut self.project);
            if i == 0 {
                self.validate_and_refresh();
            }
            self.subscribers.publish(&DocEvent::Command { command: commands[i].as_ref(), is_undo: true }, &self.project);
        }
    }

    /// Undoes the commands of the open undo group and keeps the group open, empty.
    pub fn roll_back_undo_group(&mut self) {
        let Some(mut group) = self.undo_group.take() else {
            log::error!("No active undoGroup to rollback.");
            return;
        };
        self.revision += 1;
        self.unexecute_group(&mut group.commands);
        group.commands.clear();
        self.undo_group = Some(group);
        self.notify(Notification::pre_render());
    }

    pub fn undo(&mut self) {
        self.flush_validation();
        let Some(mut group) = self.undo_queue.pop_back() else {
            return;
        };
        self.revision += 1;
        self.unexecute_group(&mut group.commands);
        self.redo_queue.push_back(group);
        self.notify(Notification::pre_render());
    }

    pub fn redo(&mut self) {
        self.flush_validation();
        let Some(mut group) = self.redo_queue.pop_back() else {
            return;
        };
        self.revision += 1;
        let count = group.commands.len();
        for i in 0..count {
            group.commands[i].execute(&mut self.project);
            if i == count - 1 {
                self.validate_and_refresh();
            }
            self.subscribers.publish(&DocEvent::Command { command: group.commands[i].as_ref(), is_undo: false }, &self.project);
        }
        self.undo_queue.push_back(group);
        self.notify(Notification::pre_render());
    }

    /// Whether undo is possible, and the name key of the group it would undo.
    pub fn undo_state(&self) -> (bool, Option<&str>) {
        match self.undo_queue.back() {
            Some(group) => (true, group.name_key.as_deref()),
            None => (false, None),
        }
    }

    pub fn redo_state(&self) -> (bool, Option<&str>) {
        match self.redo_queue.back() {
            Some(group) => (true, group.name_key.as_deref()),
            None => (false, None),
        }
    }

    /// Replaces the project (`LoadProjectNotification`), clearing history, and requests phonemization.
    pub fn load_project(&mut self, project: UProject) {
        self.undo_queue.clear();
        self.redo_queue.clear();
        self.undo_group = None;
        self.pending_validate = None;
        self.saved_point = None;
        self.autosaved_point = None;
        self.project = project;
        self.play_pos_tick = 0;
        self.range_start_tick = 0;
        self.range_end_tick = 0;
        if let Some(runner) = &self.runner {
            runner.reset_override_phonemizers();
        }
        self.revision += 1;
        self.validate_with_runner(&ValidateOptions::default());
        self.publish_notification(&Notification::LoadProject);
    }

    /// A new empty project, as the main window's "New" without a default template.
    pub fn new_project(&mut self) {
        self.load_project(ustx::create());
        // The original loads `Ustx.Create()` without validating it, so its track has no
        // runtime renderer until the first validation.
        for track in &mut self.project.tracks {
            track.render_settings_validated = false;
        }
        self.recovered = false;
    }

    /// Loads a project read from an autosave or backup file, pointing it back at the original file
    /// when that still exists (`Formats.RecoveryProject`), and marks the document as recovered.
    pub fn recover_project(&mut self, mut project: UProject) {
        let original = project.file_path.replace("-autosave.ustx", ".ustx").replace("-backup.ustx", ".ustx");
        if Path::new(&original).exists() {
            project.file_path = original;
        } else {
            project.file_path = String::new();
            project.saved = false;
        }
        self.load_project(project);
        self.recovered = true;
    }

    /// Saves to `path`, or to the project's own path when empty, then publishes `SaveProject`.
    pub fn save_project(&mut self, path: &str) -> anyhow::Result<()> {
        if let Some(last) = self.undo_queue.back() {
            self.saved_point = Some(last.id);
        }
        let target = if path.is_empty() { self.project.file_path.clone() } else { path.to_string() };
        ustx::save(Path::new(&target), &mut self.project)?;
        self.recovered = false;
        self.publish_notification(&Notification::SaveProject { path: path.to_string() });
        Ok(())
    }

    /// The directory and file stem of the backup files of the current project.
    fn backup_base(&self) -> std::io::Result<(PathBuf, String)> {
        if self.project.file_path.is_empty() {
            std::fs::create_dir_all(&self.backups_dir)?;
            return Ok((self.backups_dir.clone(), "Untitled".into()));
        }
        let path = Path::new(&self.project.file_path);
        let dir = path.parent().map(Path::to_path_buf).unwrap_or_default();
        let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        Ok((dir, stem))
    }

    /// Path of the autosave file, `<name>-autosave.ustx` beside the project or in the backups folder.
    pub fn autosave_path(&self) -> Option<PathBuf> {
        let (dir, stem) = self.backup_base().ok()?;
        Some(dir.join(format!("{stem}-autosave.ustx")))
    }

    /// Writes the autosave copy if anything changed since the last one.
    /// Returns a translation key for the progress bar, or an empty string.
    pub fn auto_save(&mut self) -> String {
        let last = self.undo_queue.back().map(|g| g.id);
        if last == self.autosaved_point {
            log::info!("Autosave skipped.");
            return String::new();
        }
        let (dir, stem) = match self.backup_base() {
            Ok(base) => base,
            Err(e) => {
                log::error!("Autosave failed. {e}");
                return String::new();
            }
        };
        if stem.ends_with("-autosave") {
            log::info!("Editing autosave file, not autosaving.");
            return "errors.failed.autosave.isautosavefile".into();
        }
        let backup = dir.join(format!("{stem}-autosave.ustx"));
        match ustx::auto_save(&backup, &mut self.project) {
            Ok(()) => {
                log::info!("Autosaved {}.", backup.display());
                self.autosaved_point = last;
            }
            Err(e) => log::error!("Autosave failed. {e:?}"),
        }
        String::new()
    }

    /// Writes `<name>-backup.ustx`; for the app's panic hook.
    pub fn crash_save(&mut self) {
        let result = self.backup_base().map_err(anyhow::Error::from).and_then(|(dir, stem)| {
            let backup = dir.join(format!("{stem}-backup.ustx"));
            log::info!("Saving backup {}.", backup.display());
            ustx::auto_save(&backup, &mut self.project)
        });
        if let Err(e) = result {
            log::error!("Save backup failed. {e:?}");
        }
    }

    fn publish_notification(&mut self, notification: &Notification) {
        self.subscribers.publish(&DocEvent::Notification(notification), &self.project);
        if !notification.silent() {
            log::info!("Publish notification {notification}");
        }
    }

    /// Handles a notification's effect on the document, then publishes it.
    pub fn notify(&mut self, notification: Notification) {
        match &notification {
            Notification::SaveProject { path } => {
                if let Err(e) = self.save_project(&path.clone()) {
                    self.publish_notification(&Notification::error_with("Failed to save project", e));
                }
                return;
            }
            Notification::Phonemized { .. } => self.revision += 1,
            Notification::SetPlayPosTick { play_pos_tick, .. } => self.play_pos_tick = *play_pos_tick,
            Notification::SetRangeSelection { start_tick, end_tick } => {
                self.range_start_tick = *start_tick;
                self.range_end_tick = *end_tick;
            }
            Notification::Warning(warning) => {
                self.warnings.retain(|w| w.key != warning.key);
                self.warnings.push(warning.clone());
            }
            Notification::ClearWarnings { key } => self.warnings.retain(|w| key.as_ref().is_some_and(|k| *k != w.key)),
            Notification::PackagesChanged => {
                if let Some(runner) = &self.runner {
                    runner.reset_override_phonemizers();
                }
                self.validate_and_refresh();
            }
            Notification::ValidateProject => self.validate_and_refresh(),
            Notification::SingersRefreshed { .. } | Notification::OtoChanged { .. } => {
                for track in &mut self.project.tracks {
                    track.on_singer_refreshed(|id| (self.is_singer_installed)(id));
                }
                self.validate_and_refresh();
            }
            _ => {}
        }
        self.publish_notification(&notification);
        if matches!(notification, Notification::OtoChanged { .. }) {
            self.notify(Notification::pre_render());
        }
    }

    /// Applies phonemizer results and notifications posted from other threads.
    /// Returns whether anything was processed. Call it from the UI thread when woken.
    pub fn pump(&mut self) -> bool {
        let mut processed = false;
        while let Some(event) = self.runner.as_ref().and_then(PhonemizerRunner::try_recv) {
            processed = true;
            match event {
                RunnerEvent::Response(response) => self.apply_phonemizer_response(response),
                RunnerEvent::Progress { progress, info } => self.notify(Notification::ProgressBar { progress, info }),
            }
        }
        while let Ok(notification) = self.posted.try_recv() {
            processed = true;
            self.notify(notification);
        }
        processed
    }

    fn apply_phonemizer_response(&mut self, response: openutau_core::ustx::PhonemizerResponse) {
        let part_id = response.part_id;
        let table = crate::commands::part_exp_table(&self.project, part_id);
        let part = self.project.part_mut(part_id).and_then(UPart::as_voice_mut);
        if let (Some(part), Some(table)) = (part, table) {
            if let Err(message) = part.apply_phonemizer_response(response, &table) {
                self.notify(Notification::error(message));
            }
        }
        let options = ValidateOptions { skip_timing: true, part: Some(part_id), skip_phonemizer: true, ..Default::default() };
        self.validate_with_runner(&options);
        self.notify(Notification::Phonemized { part_id });
    }

    /// Blocks until the runner has processed every request, then applies the results.
    /// For command line use and tests.
    pub fn wait_phonemizer(&mut self) {
        if let Some(runner) = &self.runner {
            runner.wait_finish();
        }
        self.pump();
    }
}
