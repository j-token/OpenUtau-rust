//! `MergeVoicebankDialog` and `MergeVoicebankViewModel`: copies another classic voicebank into
//! the selected one as new folders, subbanks and voice colors, in four steps whose grids rename
//! what would clash.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use futures::StreamExt;
use gpui::{
    canvas, div, prelude::*, px, App, Bounds, ClickEvent, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, SharedString, UTF16Selection, Window,
};
use openutau_classic::voicebank_loader::{parse_oto_set_file, write_oto_set};
use openutau_classic::{ClassicSinger, SingerManager, Subbank, VoicebankConfig};
use openutau_core::ustx::{SingerRef, USingerType};
use openutau_doc::Notification;

use super::data_grid;
use super::drop_down::{self, DropDown};
use super::singers::Notify;
use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{button, combo_box, label, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (600.0, 400.0);
const MARGIN: f32 = 10.0;
const COMBO_WIDTH: f32 = 240.0;
/// The first page's rows: `60,1*,40`; the others' are `40,2*,1*,40`.
const SELECT_PROMPT_ROW: f32 = 60.0;
const PROMPT_ROW: f32 = 40.0;
const BUTTON_ROW: f32 = 40.0;
const SUPPORTED_AUDIO_TYPES: [&str; 7] = [".wav", ".flac", ".ogg", ".mp3", ".aiff", ".aif", ".aifc"];
const DEFAULT_TONE_RANGE: &str = "C1-B7";

/// `ConvertItem`: a name and what it becomes in the merged voicebank.
#[derive(Clone, Debug, PartialEq)]
pub struct ConvertItem {
    pub name: String,
    pub new_name: String,
}

impl ConvertItem {
    fn new(name: &str, new_name: String) -> Self {
        ConvertItem { name: name.to_string(), new_name }
    }
}

/// `autoSuffix`: `name`, or `name_1`, `name_2`… when it is taken.
fn auto_suffix(name: &str, existing: &[String]) -> String {
    if !existing.iter().any(|e| e == name) {
        return name.to_string();
    }
    let mut i = 1;
    while existing.contains(&format!("{name}_{i}")) {
        i += 1;
    }
    format!("{name}_{i}")
}

fn same_name(a: &str, b: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        a == b
    } else {
        a.to_lowercase() == b.to_lowercase()
    }
}

/// `CheckForDuplicates`: each new name given to more than one item, as its first item spells it.
fn duplicates(items: &[ConvertItem], case_sensitive: bool) -> Vec<String> {
    let mut groups: Vec<(&str, usize)> = Vec::new();
    for item in items {
        match groups.iter_mut().find(|(key, _)| same_name(key, &item.new_name, case_sensitive)) {
            Some(group) => group.1 += 1,
            None => groups.push((&item.new_name, 1)),
        }
    }
    groups.into_iter().filter(|(_, count)| *count > 1).map(|(key, _)| key.to_string()).collect()
}

/// `CheckForConflicts`: the new names already in the voicebank.
fn conflicts(items: &[ConvertItem], existing: &[String], case_sensitive: bool) -> Vec<String> {
    items
        .iter()
        .filter(|item| existing.iter().any(|e| same_name(e, &item.new_name, case_sensitive)))
        .map(|item| item.new_name.clone())
        .collect()
}

fn name_errors(kind: &str, duplicates: Vec<String>, conflicts: Vec<String>) -> String {
    let mut errors = String::new();
    if !duplicates.is_empty() {
        errors += &format!("Duplicate {kind} names: {}\n", duplicates.join(", "));
    }
    if !conflicts.is_empty() {
        errors += &format!("{} names already existed: {}\n", capitalized(kind), conflicts.join(", "));
    }
    errors
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// `resolveSubbankName`: a name without a comma is a suffix.
fn resolve_subbank_name(name: &str) -> String {
    if name.contains(',') {
        name.to_string()
    } else {
        format!(",{name}")
    }
}

fn subbank_key(subbank: &Subbank) -> String {
    format!("{},{}", subbank.prefix, subbank.suffix)
}

/// `ClassicSinger.Subbanks`: the voicebank's subbanks, the longest prefix and suffix first.
fn sorted_subbanks(singer: &SingerRef) -> Vec<Subbank> {
    singer.ensure_loaded();
    let Some(classic) = singer.as_any().downcast_ref::<ClassicSinger>() else {
        return Vec::new();
    };
    let mut subbanks = classic.with_voicebank(|v| v.subbanks.clone());
    subbanks.sort_by_key(|s| std::cmp::Reverse(s.prefix.encode_utf16().count() + s.suffix.encode_utf16().count()));
    subbanks
}

fn distinct_colors(subbanks: &[Subbank]) -> Vec<String> {
    let mut colors: Vec<String> = Vec::new();
    for subbank in subbanks {
        if !colors.contains(&subbank.color) {
            colors.push(subbank.color.clone());
        }
    }
    colors
}

/// The entries of `dir`, in the name order Windows lists them.
fn sorted_entries(dir: &Path) -> Vec<PathBuf> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir).map(|read| read.flatten().map(|e| e.path()).collect()).unwrap_or_default();
    entries.sort_by_key(|p| p.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default());
    entries
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// Every oto.ini in `dir` and its subfolders.
fn find_otos(dir: &Path, found: &mut Vec<PathBuf>) {
    for entry in sorted_entries(dir) {
        if entry.is_dir() {
            find_otos(&entry, found);
        } else if file_name(&entry) == "oto.ini" {
            found.push(entry);
        }
    }
}

fn contains_oto(dir: &Path) -> bool {
    let mut found = Vec::new();
    find_otos(dir, &mut found);
    !found.is_empty()
}

/// Everything `Merge` needs, owned, to run off the UI thread.
struct MergePlan {
    this_location: PathBuf,
    this_encoding: &'static encoding_rs::Encoding,
    this_subbanks: Vec<Subbank>,
    other_location: PathBuf,
    other_encoding: &'static encoding_rs::Encoding,
    other_use_filename_as_alias: Option<bool>,
    other_subbanks: Vec<Subbank>,
    folders: Vec<ConvertItem>,
    subbanks: Vec<ConvertItem>,
    voice_colors: Vec<ConvertItem>,
}

impl MergePlan {
    /// `ConvertSubBank`.
    fn convert_subbank(&self, old: &Subbank) -> Subbank {
        let new_name = self.subbanks.iter().find(|r| r.name == subbank_key(old)).map(|r| r.new_name.clone()).unwrap_or_default();
        let color = self.voice_colors.iter().find(|r| r.name == old.color).map(|r| r.new_name.clone()).unwrap_or_default();
        let (prefix, suffix) = match new_name.split(',').collect::<Vec<_>>().as_slice() {
            [single] => (String::new(), single.to_string()),
            parts => (parts[0].to_string(), parts[parts.len() - 1].to_string()),
        };
        Subbank { color, prefix, suffix, tone_ranges: old.tone_ranges.clone() }
    }

    /// `ConvertOto`: copies an oto.ini with the aliases of each old subbank moved to its new one.
    fn convert_oto(&self, from: &Path, to: &Path, old: &[Subbank], new: &[Subbank]) -> anyhow::Result<()> {
        if !from.is_file() {
            log::error!("File {} does not exist", from.display());
            return Ok(());
        }
        let mut oto_set = parse_oto_set_file(from, self.other_encoding, self.other_use_filename_as_alias)?;
        for oto in &mut oto_set.otos {
            if !oto.is_valid {
                if !oto.error.is_empty() {
                    log::error!("{}", oto.error);
                }
                continue;
            }
            let renamed = old.iter().zip(new).find_map(|(old, new)| {
                let middle = oto.alias.strip_prefix(old.prefix.as_str())?.strip_suffix(old.suffix.as_str())?;
                Some(format!("{}{middle}{}", new.prefix, new.suffix))
            });
            if let Some(alias) = renamed {
                oto.alias = alias;
            }
        }
        std::fs::write(to, write_oto_set(&oto_set, self.this_encoding))?;
        Ok(())
    }

    /// `Merge`, reporting each file as it goes.
    fn run(&self, progress: &dyn Fn(f64, String)) -> anyhow::Result<()> {
        let old_subbanks = &self.other_subbanks;
        let new_subbanks: Vec<Subbank> = old_subbanks.iter().map(|s| self.convert_subbank(s)).collect();
        let mut otos_to_convert: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut files_to_copy: Vec<(PathBuf, PathBuf)> = Vec::new();
        let mut add_folder = |from_dir: &Path, to_dir: &Path| -> anyhow::Result<()> {
            if !from_dir.join("oto.ini").is_file() {
                return Ok(());
            }
            std::fs::create_dir_all(to_dir)?;
            otos_to_convert.push((from_dir.join("oto.ini"), to_dir.join("oto.ini")));
            for file in sorted_entries(from_dir).into_iter().filter(|f| f.is_file()) {
                let extension = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
                if SUPPORTED_AUDIO_TYPES.contains(&extension.as_str()) {
                    files_to_copy.push((file.clone(), to_dir.join(file_name(&file))));
                }
            }
            Ok(())
        };
        for folder in &self.folders {
            let target = self.this_location.join(&folder.new_name);
            std::fs::create_dir_all(&target)?;
            if folder.name == "." {
                add_folder(&self.other_location, &target)?;
                continue;
            }
            let current = self.other_location.join(&folder.name);
            let mut otos = Vec::new();
            find_otos(&current, &mut otos);
            for dir in otos.iter().filter_map(|oto| oto.parent()) {
                let relative = dir.strip_prefix(&current).unwrap_or(Path::new(""));
                add_folder(dir, &target.join(relative))?;
            }
        }
        let total = (otos_to_convert.len() + files_to_copy.len()) as f64;
        let mut done = 0.0;
        for (from, to) in &otos_to_convert {
            progress(done * 100.0 / total, format!("{} <= {}", to.display(), from.display()));
            done += 1.0;
            self.convert_oto(from, to, &old_subbanks, &new_subbanks)?;
        }
        for (from, to) in &files_to_copy {
            progress(done * 100.0 / total, format!("{} <= {}", to.display(), from.display()));
            done += 1.0;
            std::fs::copy(from, to)?;
        }
        self.save_config(new_subbanks)
    }

    fn save_config(&self, new_subbanks: Vec<Subbank>) -> anyhow::Result<()> {
        let yaml_file = self.this_location.join("character.yaml");
        let loaded = if yaml_file.is_file() {
            VoicebankConfig::load(&yaml_file).unwrap_or_else(|e| {
                log::error!("Voicebank merger: failed to load character.yaml from {}: {e:#}", yaml_file.display());
                None
            })
        } else {
            None
        };
        let mut config = loaded.unwrap_or_default();
        let mut subbanks: Vec<Subbank> = self.this_subbanks.iter().cloned().chain(new_subbanks).collect();
        for subbank in &mut subbanks {
            if subbank.tone_ranges.as_ref().is_none_or(|ranges| ranges.is_empty()) {
                subbank.tone_ranges = Some(vec![DEFAULT_TONE_RANGE.to_string()]);
            }
        }
        config.subbanks = Some(subbanks);
        config.save(&yaml_file)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Page {
    Folders,
    Subbanks,
    VoiceColors,
}

struct Editing {
    row: usize,
    text_box: TextBox,
}

pub struct MergeVoicebankDialog {
    look: Look,
    focus: FocusHandle,
    this_singer: SingerRef,
    voicebanks: Vec<SingerRef>,
    other: Option<usize>,
    step: usize,
    existing_dirs: Vec<String>,
    existing_subbanks: Vec<String>,
    existing_voice_colors: Vec<String>,
    folders: Vec<ConvertItem>,
    subbanks: Vec<ConvertItem>,
    voice_colors: Vec<ConvertItem>,
    errors: [String; 3],
    selected: Option<usize>,
    /// The grid column of the current cell: 0 the original name, 1 the new one.
    current_column: usize,
    editing: Option<Editing>,
    combo_open: bool,
    combo_probe: BoundsCell,
    notify: Notify,
}

/// `OnMerge` of the singers dialog, for a classic singer.
pub fn open(owner: &Window, cx: &mut App, look: Look, singer: SingerRef, notify: Notify) {
    let this_id = singer.id();
    let voicebanks: Vec<SingerRef> = SingerManager::inst()
        .singer_groups()
        .remove(&USingerType::Classic)
        .unwrap_or_default()
        .into_iter()
        .filter(|s| s.id() != this_id)
        .collect();
    let options = DialogOptions { title: look.get("mergevoicebank.title"), size: SIZE, resizable: true, placement: Placement::CenterScreen };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        MergeVoicebankDialog {
            look,
            focus,
            this_singer: singer,
            voicebanks,
            other: None,
            step: 0,
            existing_dirs: Vec::new(),
            existing_subbanks: Vec::new(),
            existing_voice_colors: Vec::new(),
            folders: Vec::new(),
            subbanks: Vec::new(),
            voice_colors: Vec::new(),
            errors: Default::default(),
            selected: None,
            current_column: 0,
            editing: None,
            combo_open: false,
            combo_probe: BoundsCell::default(),
            notify,
        }
    });
}

impl MergeVoicebankDialog {
    fn other_singer(&self) -> Option<SingerRef> {
        self.other.and_then(|i| self.voicebanks.get(i)).cloned()
    }

    /// `Next`: fills the next page's grid.
    fn next(&mut self) {
        let Some(other) = self.other_singer() else {
            return;
        };
        self.commit_edit();
        self.step += 1;
        self.selected = None;
        self.current_column = 0;
        match self.step {
            1 => {
                let this_location = PathBuf::from(self.this_singer.location());
                let other_location = PathBuf::from(other.location());
                self.existing_dirs = sorted_entries(&this_location).iter().map(|p| file_name(p)).collect();
                self.folders.clear();
                if other_location.join("oto.ini").is_file() {
                    self.folders.push(ConvertItem::new(".", auto_suffix(&file_name(&other_location), &self.existing_dirs)));
                }
                for dir in sorted_entries(&other_location).into_iter().filter(|d| d.is_dir() && contains_oto(d)) {
                    let name = file_name(&dir);
                    self.folders.push(ConvertItem::new(&name, auto_suffix(&name, &self.existing_dirs)));
                }
            }
            2 => {
                self.existing_subbanks = sorted_subbanks(&self.this_singer).iter().map(subbank_key).collect();
                self.subbanks = sorted_subbanks(&other)
                    .iter()
                    .map(subbank_key)
                    .map(|key| ConvertItem::new(&key, auto_suffix(&key, &self.existing_subbanks)))
                    .collect();
            }
            3 => {
                self.existing_voice_colors = distinct_colors(&sorted_subbanks(&self.this_singer));
                self.voice_colors = distinct_colors(&sorted_subbanks(&other))
                    .iter()
                    .map(|color| ConvertItem::new(color, auto_suffix(color, &self.existing_voice_colors)))
                    .collect();
            }
            _ => {}
        }
    }

    fn page(&self) -> Option<Page> {
        match self.step {
            1 => Some(Page::Folders),
            2 => Some(Page::Subbanks),
            3 => Some(Page::VoiceColors),
            _ => None,
        }
    }

    fn items(&self, page: Page) -> &Vec<ConvertItem> {
        match page {
            Page::Folders => &self.folders,
            Page::Subbanks => &self.subbanks,
            Page::VoiceColors => &self.voice_colors,
        }
    }

    fn items_mut(&mut self, page: Page) -> &mut Vec<ConvertItem> {
        match page {
            Page::Folders => &mut self.folders,
            Page::Subbanks => &mut self.subbanks,
            Page::VoiceColors => &mut self.voice_colors,
        }
    }

    /// `CheckFolderNames`, `CheckSubbankNames` and `CheckVoiceColorNames`.
    fn check_names(&mut self, page: Page) {
        self.errors[page as usize] = match page {
            Page::Folders => name_errors("folder", duplicates(&self.folders, false), conflicts(&self.folders, &self.existing_dirs, false)),
            Page::Subbanks => {
                let resolved: Vec<ConvertItem> =
                    self.subbanks.iter().map(|r| ConvertItem::new(&r.name, resolve_subbank_name(&r.new_name))).collect();
                name_errors("subbank", duplicates(&resolved, true), conflicts(&resolved, &self.existing_subbanks, true))
            }
            Page::VoiceColors => {
                name_errors("voice color", duplicates(&self.voice_colors, true), conflicts(&self.voice_colors, &self.existing_voice_colors, true))
            }
        };
    }

    fn begin_edit(&mut self, row: usize, x: Option<f32>, window: &Window) {
        let Some(page) = self.page() else {
            return;
        };
        let Some(item) = self.items(page).get(row) else {
            return;
        };
        let mut text_box = TextBox::new(&item.new_name);
        text_box.focused = true;
        match x {
            Some(x) => text_box.click(x, window, &self.look),
            None => text_box.select_all(),
        }
        self.editing = Some(Editing { row, text_box });
    }

    /// Ends an edit and runs the page's check, as `CellEditEnded` does.
    fn commit_edit(&mut self) {
        let (Some(editing), Some(page)) = (self.editing.take(), self.page()) else {
            return;
        };
        if let Some(item) = self.items_mut(page).get_mut(editing.row) {
            item.new_name = editing.text_box.text;
        }
        self.check_names(page);
    }

    fn click_cell(&mut self, row: usize, column: usize, x: f32, window: &Window) {
        let was_current = self.selected == Some(row) && self.current_column == column;
        if self.editing.as_ref().is_some_and(|e| e.row == row) && column == 1 {
            if let Some(editing) = &mut self.editing {
                editing.text_box.click(x, window, &self.look);
            }
            return;
        }
        self.commit_edit();
        self.selected = Some(row);
        self.current_column = column;
        if was_current && column == 1 {
            self.begin_edit(row, Some(x), window);
        }
    }

    /// `MergeClicked`: merges in the background and closes at once.
    fn merge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.commit_edit();
        let Some(other) = self.other_singer() else {
            super::close(window);
            return;
        };
        let encoding_of = |singer: &SingerRef| {
            singer
                .as_any()
                .downcast_ref::<ClassicSinger>()
                .map(|c| c.with_voicebank(|v| (v.text_file_encoding, v.use_filename_as_alias)))
                .unwrap_or((encoding_rs::SHIFT_JIS, None))
        };
        let (this_encoding, _) = encoding_of(&self.this_singer);
        let (other_encoding, other_use_filename_as_alias) = encoding_of(&other);
        log::info!("Merging voicebank {} to {}", other.name(), self.this_singer.name());
        let plan = MergePlan {
            this_location: PathBuf::from(self.this_singer.location()),
            this_encoding,
            this_subbanks: sorted_subbanks(&self.this_singer),
            other_location: PathBuf::from(other.location()),
            other_encoding,
            other_use_filename_as_alias,
            other_subbanks: sorted_subbanks(&other),
            folders: self.folders.clone(),
            subbanks: self.subbanks.clone(),
            voice_colors: self.voice_colors.clone(),
        };
        let failed = self.look.get("mergevoicebank.error");
        let notify = self.notify.clone();
        let (progress_sender, mut progress) = futures::channel::mpsc::unbounded::<(f64, String)>();
        let work = cx.background_spawn(async move {
            plan.run(&move |value, info| {
                let _ = progress_sender.unbounded_send((value, info));
            })
        });
        cx.spawn(async move |_, cx| {
            while let Some((value, info)) = progress.next().await {
                let notify = notify.clone();
                let _ = cx.update(|cx| notify(Notification::ProgressBar { progress: value, info }, cx));
            }
            let result = work.await;
            let _ = cx.update(|cx| {
                if let Err(e) = result {
                    log::error!("Failed to merge singer: {e:#}");
                    notify(Notification::error_with(failed, format!("{e:#}")), cx);
                }
                notify(Notification::ProgressBar { progress: 0.0, info: String::new() }, cx);
                notify(Notification::SingersChanged, cx);
            });
        })
        .detach();
        super::close(window);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if let Some(editing) = &mut self.editing {
            match key {
                "enter" => {
                    let row = editing.row;
                    self.commit_edit();
                    let rows = self.page().map_or(0, |page| self.items(page).len());
                    self.selected = Some((row + 1).min(rows.saturating_sub(1)));
                }
                "escape" => self.editing = None,
                _ => {
                    if editing.text_box.key(event, cx) == TextBoxKey::Ignored {
                        return;
                    }
                }
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        if self.combo_open {
            // The open list of a ComboBox moves its selection with the arrow keys.
            let last = self.voicebanks.len().saturating_sub(1);
            match key {
                "down" | "up" if self.voicebanks.is_empty() => return,
                "down" => self.other = Some(self.other.map_or(0, |i| (i + 1).min(last))),
                "up" => self.other = Some(self.other.map_or(0, |i| i.saturating_sub(1))),
                "enter" | "escape" => self.combo_open = false,
                _ => return,
            }
            cx.stop_propagation();
            cx.notify();
            return;
        }
        match key {
            "f2" if self.current_column == 1 => {
                if let Some(row) = self.selected {
                    self.begin_edit(row, None, window);
                    cx.notify();
                }
            }
            "escape" => super::close(window),
            _ => {}
        }
    }

    fn prompt(&self, key: &'static str, row_height: f32) -> impl IntoElement {
        let theme = self.look.theme;
        let text = self.look.get(key);
        let available = row_height - 2.0 * MARGIN;
        // Measured on the original: the lines of one TextBlock keep the primary font's pitch even
        // when a fallback font draws them, as the Hangul ones are.
        let pitch = crate::theme::line_height(FONT_SIZE).round();
        let mut lines = div().m(px(MARGIN)).h(px(available)).flex().flex_col().overflow_hidden();
        let mut used = 0.0;
        for (index, line) in text.lines().enumerate() {
            // A TextBlock's layout keeps only the lines that fit its height, but always the first.
            if index > 0 && used + pitch > available {
                break;
            }
            used += pitch;
            lines = lines.child(div().flex_none().h(px(pitch)).child(label(line.to_string(), FONT_SIZE, theme.foreground)));
        }
        lines
    }

    fn button_row(&self, key: &'static str, on_click: ClickHandler) -> impl IntoElement {
        div()
            .flex_none()
            .h(px(BUTTON_ROW))
            .p(px(MARGIN))
            .flex()
            .justify_end()
            .child(button("next", self.look.get(key), true, &self.look, on_click))
    }

    fn render_select_page(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let text = self.other_singer().map(|s| s.name()).unwrap_or_default();
        let on_combo: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.combo_open = !this.combo_open;
            cx.notify();
        }));
        let next: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.next();
            cx.notify();
        }));
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().h(px(SELECT_PROMPT_ROW)).child(self.prompt("mergevoicebank.selectsinger", SELECT_PROMPT_ROW)))
            .child(
                div()
                    .flex_1()
                    .p(px(MARGIN))
                    .child(combo_box("singer", &text, true, &self.look, self.combo_probe.clone(), on_combo).w(px(COMBO_WIDTH))),
            )
            .child(self.button_row("mergevoicebank.next", next))
    }

    fn render_grid(&self, page: Page, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let headers: [&str; 2] = match page {
            Page::Folders => ["Original Name", "New Name"],
            Page::Subbanks => ["Original subbank", "New subbank"],
            Page::VoiceColors => ["Original name", "New name"],
        };
        let items = self.items(page);
        let rows: Vec<Vec<String>> = items.iter().map(|item| vec![item.name.clone(), item.new_name.clone()]).collect();
        let widths = data_grid::auto_widths(window, &look, &headers, &rows);
        let hover = data_grid::hover_background(&look);
        let selected_background = data_grid::selected_background(&look, false);
        let selected_hover = data_grid::selected_background(&look, true);
        let header = div()
            .flex_none()
            .bg(theme.palette.background_pointer_over)
            .child(data_grid::header_row(&headers, &widths, &look));
        let mut body = div().id("merge-rows").flex_1().min_h_0().overflow_y_scroll().flex().flex_col();
        for (index, item) in items.iter().enumerate() {
            let is_selected = self.selected == Some(index);
            let mut row = div().id(("row", index)).flex_none().h(px(CONTROL_HEIGHT)).flex();
            row = if is_selected { row.bg(selected_background).hover(move |s| s.bg(selected_hover)) } else { row.hover(move |s| s.bg(hover)) };
            for (column, width) in widths.iter().enumerate() {
                let text = if column == 0 { item.name.clone() } else { item.new_name.clone() };
                let mut cell = div()
                    .id(("cell", index * 2 + column))
                    .relative()
                    .flex_none()
                    .w(px(*width))
                    .h_full()
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                            let left = this.cell_left(column, window);
                            this.click_cell(index, column, f32::from(event.position.x) - left, window);
                            cx.notify();
                        }),
                    );
                let editing = self.editing.as_ref().filter(|e| e.row == index && column == 1);
                cell = match editing {
                    Some(editing) => cell.child(editing.text_box.render(window, &look).w_full()).child(self.input_handler(cx)),
                    None => cell.child(data_grid::cell(text, *width, CONTROL_HEIGHT, &look)),
                };
                if is_selected && self.current_column == column && editing.is_none() {
                    cell = cell.child(data_grid::current_cell_border(&look));
                }
                row = row.child(cell);
            }
            body = body.child(row);
        }
        div()
            .flex_1()
            .min_h_0()
            .m(px(MARGIN))
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(header)
            .child(data_grid::header_separator(&look))
            .child(body)
    }

    /// The window x of the grid column's left edge, from the widths this frame drew.
    fn cell_left(&self, column: usize, window: &Window) -> f32 {
        let Some(page) = self.page() else {
            return MARGIN;
        };
        if column == 0 {
            return MARGIN;
        }
        let headers: [&str; 2] = match page {
            Page::Folders => ["Original Name", "New Name"],
            Page::Subbanks => ["Original subbank", "New subbank"],
            Page::VoiceColors => ["Original name", "New name"],
        };
        let rows: Vec<Vec<String>> = self.items(page).iter().map(|item| vec![item.name.clone(), item.new_name.clone()]).collect();
        MARGIN + data_grid::auto_widths(window, &self.look, &headers, &rows)[0]
    }

    fn input_handler(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity();
        let focus = self.focus.clone();
        canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
            .absolute()
            .size_full()
    }

    fn render_rename_page(&self, page: Page, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.look.theme;
        let (prompt_key, button_key) = match page {
            Page::Folders => ("mergevoicebank.setfolder", "mergevoicebank.next"),
            Page::Subbanks => ("mergevoicebank.setsubbank", "mergevoicebank.next"),
            Page::VoiceColors => ("mergevoicebank.setvoicecolor", "mergevoicebank.merge"),
        };
        let on_click: ClickHandler = if page == Page::VoiceColors {
            Box::new(cx.listener(|this, _: &ClickEvent, window, cx| this.merge(window, cx)))
        } else {
            Box::new(cx.listener(|this, _: &ClickEvent, _, cx| {
                this.next();
                cx.notify();
            }))
        };
        let errors = div()
            .flex_1()
            .min_h_0()
            .m(px(MARGIN))
            .overflow_hidden()
            .flex()
            .flex_col()
            .children(self.errors[page as usize].lines().map(|line| label(line.to_string(), FONT_SIZE, theme.foreground)));
        // The grid takes 2* of the height between the fixed rows, the errors 1*.
        let flexible = f32::from(window.viewport_size().height) - PROMPT_ROW - BUTTON_ROW;
        let grid_height = (flexible * 2.0 / 3.0).round();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().flex_none().h(px(PROMPT_ROW)).child(self.prompt(prompt_key, PROMPT_ROW)))
            .child(div().flex_none().h(px(grid_height)).flex().child(self.render_grid(page, window, cx)))
            .child(errors)
            .child(self.button_row(button_key, on_click))
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if !self.combo_open || self.step != 0 {
            return None;
        }
        let bounds = self.combo_probe.get()?;
        let items: Vec<SharedString> = self.voicebanks.iter().map(|s| SharedString::from(s.name())).collect();
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.combo_open = false;
                this.other = Some(index);
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.combo_open = false);
        Some(drop_down::combo_list(window, bounds, items, self.other, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl EntityInputHandler for MergeVoicebankDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.editing.as_ref()?.text_box.text_for_range_utf16(range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.editing.as_ref()?.text_box.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.editing.as_ref()?.text_box.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = &mut self.editing {
            editing.text_box.unmark_text();
            cx.notify();
        }
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(editing) = &mut self.editing {
            editing.text_box.replace_text_in_range(range, text);
            cx.notify();
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(editing) = &mut self.editing {
            editing.text_box.replace_and_mark_text_in_range(range, new_text, new_selected_range);
            cx.notify();
        }
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let look = self.look;
        Some(self.editing.as_ref()?.text_box.bounds_for_range_utf16(range, element, window, &look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for MergeVoicebankDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
        let page = match self.page() {
            Some(page) => self.render_rename_page(page, window, cx).into_any_element(),
            None => self.render_select_page(cx).into_any_element(),
        };
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.combo_open {
                        this.combo_open = false;
                        cx.notify();
                    }
                }),
            )
            .child(page)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(name: &str, new_name: &str) -> ConvertItem {
        ConvertItem::new(name, new_name.to_string())
    }

    #[test]
    fn auto_suffix_counts_up_past_taken_names() {
        let existing = vec!["strong".to_string(), "strong_1".to_string()];

        assert_eq!(auto_suffix("soft", &existing), "soft");
        assert_eq!(auto_suffix("strong", &existing), "strong_2");
    }

    #[test]
    fn folder_errors_ignore_case() {
        let items = vec![item("a", "Soft"), item("b", "soft"), item("c", "STRONG")];
        let existing = vec!["strong".to_string()];

        let errors = name_errors("folder", duplicates(&items, false), conflicts(&items, &existing, false));

        assert_eq!(errors, "Duplicate folder names: Soft\nFolder names already existed: STRONG\n");
    }

    #[test]
    fn a_subbank_name_without_a_comma_is_a_suffix() {
        assert_eq!(resolve_subbank_name("_W"), ",_W");
        assert_eq!(resolve_subbank_name("p,_W"), "p,_W");
    }

    #[test]
    fn merge_copies_folders_renames_aliases_and_adds_subbanks() {
        let root = tempfile::tempdir().unwrap();
        let this = root.path().join("this");
        let other = root.path().join("other");
        std::fs::create_dir_all(&this).unwrap();
        std::fs::create_dir_all(other.join("soft")).unwrap();
        std::fs::write(other.join("soft").join("oto.ini"), "a.wav=a_W,1,2,3,4,5\r\n").unwrap();
        std::fs::write(other.join("soft").join("a.wav"), b"RIFF").unwrap();
        let this_subbanks = vec![Subbank { color: String::new(), prefix: String::new(), suffix: String::new(), tone_ranges: None }];
        let other_subbanks = vec![Subbank { color: "Whisper".into(), prefix: String::new(), suffix: "_W".into(), tone_ranges: None }];
        let plan = MergePlan {
            this_location: this.clone(),
            this_encoding: encoding_rs::UTF_8,
            this_subbanks,
            other_location: other,
            other_encoding: encoding_rs::UTF_8,
            other_use_filename_as_alias: None,
            other_subbanks,
            folders: vec![item("soft", "soft2")],
            subbanks: vec![item(",_W", "_X")],
            voice_colors: vec![item("Whisper", "Soft")],
        };

        plan.run(&|_, _| {}).unwrap();

        let oto = std::fs::read_to_string(this.join("soft2").join("oto.ini")).unwrap();
        assert_eq!(oto, "\u{feff}a.wav=a_X,1,2,3,4,5\n");
        assert!(this.join("soft2").join("a.wav").is_file());
        let config = VoicebankConfig::load(&this.join("character.yaml")).unwrap().unwrap();
        let subbanks = config.subbanks.unwrap();
        assert_eq!(subbanks.len(), 2);
        assert_eq!((subbanks[1].suffix.as_str(), subbanks[1].color.as_str()), ("_X", "Soft"));
        assert_eq!(subbanks[1].tone_ranges.as_deref(), Some(&[DEFAULT_TONE_RANGE.to_string()][..]));
    }
}
