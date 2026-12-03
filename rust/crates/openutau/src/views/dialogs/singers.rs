//! `SingersDialog` and `SingersViewModel`: the installed singers, the selected one's
//! information, subbanks and otos, the oto view and the YAML tabs.
//!
//! The oto view's single-key shortcuts set the selected oto's timing at the pointer (1-5),
//! zoom and pan the view (W, S, A, D, F) and step through the otos (Q, E).

use std::collections::BTreeSet;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use gpui::{
    canvas, deferred, div, img, point, prelude::*, px, svg, App, Bounds, Context, Div, ElementInputHandler, EntityInputHandler,
    FocusHandle, KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ObjectFit, Pixels, Point,
    ScrollHandle, ScrollStrategy, ScrollWheelEvent, SharedString, StyledImage, Task, UTF16Selection,
    UniformListScrollHandle, Window,
};
use futures::channel::mpsc;
use futures::StreamExt;
use openutau_classic::error_checker::VoicebankErrorChecker;
use openutau_classic::{ClassicSinger, SingerManager, VoicebankConfig};
use openutau_core::api::phonemizer::all_factories;
use openutau_core::ustx::{localized_name, SingerRef, UOto, USingerType, USubbank};
use openutau_core::util::preferences;
use openutau_doc::Notification;

use super::message_box::{self, MessageBoxButtons, MessageBoxResult};
use super::oto_plot::{self, OtoPlot, OtoTiming, Wave};
use super::text_box::{TextBox, TextBoxKey};
use super::type_in::{self, TypeInOptions};
use super::yaml_editor::{self, YamlEditor};
use super::drop_down::{self, DropDown};
use super::frq_regen::{self, FrqMethod};
use super::widgets::{button, combo_box, label, row_label, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{data_grid, DialogOptions, Placement};
use crate::icons;
use crate::theme::UiFont;
use crate::views::menus::{popup_layout, render_popup, MenuEntry, MenuItem, PopupKind, PopupStyle};

const WIDTH: f32 = 1050.0;
const HEIGHT: f32 = 714.0;
const TOP_HEIGHT: f32 = 166.0;
const SPLITTER: f32 = 10.0;
const LEFT_MIN_WIDTH: f32 = 555.0;
const RIGHT_MIN_WIDTH: f32 = 300.0;
const AVATAR_SIZE: f32 = 100.0;
const TOP_LEFT_INSET: f32 = 120.0;
const BUTTON_SPACING: f32 = 5.0;
const LOCATION_WIDTH: f32 = 100.0;
const GEAR_BUTTON_WIDTH: f32 = 22.0;
const ALIAS_MIN_WIDTH: f32 = 160.0;
const OTO_ROW_HEIGHT: f32 = 24.0;
const PLOT_HEIGHT: f32 = 240.0;
const HINT_ROW_HEIGHT: f32 = 18.0;
const TAB_HEIGHT: f32 = 24.0;
const TAB_CONTENT_GAP: f32 = 12.0;
const TAB_FONT_SIZE: f32 = 13.0;
const TAB_PADDING_X: f32 = 10.0;
const DROP_DOWN_MAX_HEIGHT: f32 = 504.0;

const OTO_HEADERS: [&str; 12] = [
    "oto.alias",
    "oto.set",
    "oto.file",
    "oto.phonetic",
    "oto.prefix",
    "oto.suffix",
    "oto.color",
    "oto.offset",
    "oto.consonant",
    "oto.cutoff",
    "oto.preutter",
    "oto.overlap",
];
/// The line spacing of the singer information, measured on the original.
const INFO_LINE_HEIGHT: f32 = 16.0;
const SUBBANK_HEADERS: [&str; 4] =["oto.prefix", "oto.suffix", "singers.subbanks.toneranges", "singers.subbanks.color"];

/// The encodings of the Set Encoding menu: `WebName`, `EncodingName` and the encoding_rs
/// name a singer reports when it reads that encoding.
const ENCODINGS: [(&str, &str, &str); 8] = [
    ("shift_jis", "Japanese (Shift-JIS)", "Shift_JIS"),
    ("us-ascii", "US-ASCII", ""),
    ("utf-8", "Unicode (UTF-8)", "UTF-8"),
    ("gb2312", "Chinese Simplified (GB2312)", "GBK"),
    ("big5", "Chinese Traditional (Big5)", "Big5"),
    ("ks_c_5601-1987", "Korean", "EUC-KR"),
    ("Windows-1252", "Western European (Windows)", "windows-1252"),
    ("macintosh", "Western European (Mac)", "macintosh"),
];
const SINGER_TYPES: [&str; 4] = ["utau", "enunu", "diffsinger", "voicevox"];

pub type Notify = Rc<dyn Fn(Notification, &mut App)>;
pub type PlayFile = Rc<dyn Fn(String, &mut App)>;
/// The open project's file when it is saved.
pub type SavedProjectFile = Rc<dyn Fn(&App) -> Option<String>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    Oto,
    CharacterYaml,
    DsConfig,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Input {
    SingerSearch,
    AliasSearch,
    /// The text box of the oto cell being edited.
    OtoCell,
    /// The code of the YAML tab with this index in `yaml`.
    Yaml(usize),
}

/// The oto grid's columns that edit: offset, consonant, cutoff, preutter and overlap.
const EDITABLE_OTO_COLUMNS: Range<usize> = 7..12;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SingerMenuItem {
    VisitWebsite,
    SetImage,
    SetPortrait,
    EditSearchTerms,
    SetEncoding,
    SetSingerType,
    SetDefaultPhonemizer,
    UseFilenameAsAlias,
    Publish,
    Merge,
    ErrorReport,
    Refresh,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum OtoMenuItem {
    GotoSource,
    EditInVLabeler,
    EditInSetParam,
    RegenFrq,
}

enum Popup {
    Singers,
    SingerMenu { origin: Point<Pixels>, highlighted: Option<usize> },
    OtoMenu { origin: Point<Pixels>, highlighted: Option<usize> },
}

pub struct SingersDialog {
    look: Look,
    focus: FocusHandle,
    singers: Vec<SingerRef>,
    singer: Option<SingerRef>,
    singer_search: TextBox,
    alias_search: TextBox,
    input: Option<Input>,
    otos: Vec<Arc<UOto>>,
    displayed: Vec<Arc<UOto>>,
    /// The current row, whose sample the plot draws; always one of `selected_rows`.
    selected: Option<usize>,
    /// The rows of the original's `SelectionMode="Extended"` grid: control-click toggles a row,
    /// shift-click selects from `selection_anchor`.
    selected_rows: BTreeSet<usize>,
    selection_anchor: usize,
    /// The column of the oto grid's current cell, in the selected row. The grid has none until
    /// it is clicked.
    oto_column: Option<usize>,
    /// Whether the oto grid took the keyboard focus with a click; the current cell is outlined
    /// only while it keeps it.
    oto_grid_focused: bool,
    /// The row and column of the oto cell being edited in `oto_cell_box`.
    oto_edit: Option<(usize, usize)>,
    oto_cell_box: TextBox,
    oto_grid_probe: BoundsCell,
    oto_widths: Option<Vec<f32>>,
    subbanks: Vec<Arc<USubbank>>,
    subbank_widths: Option<Vec<f32>>,
    info: String,
    avatar: Option<Arc<gpui::Image>>,
    has_character_yaml: bool,
    has_ds_config: bool,
    /// The editors of character.yaml and dsconfig.yaml.
    yaml: [YamlEditor; 2],
    plot: OtoPlot,
    tab: Tab,
    popup: Option<Popup>,
    oto_scroll: UniformListScrollHandle,
    info_scroll: ScrollHandle,
    subbank_scroll: ScrollHandle,
    combo_probe: BoundsCell,
    gear_probe: BoundsCell,
    plot_load: Option<Task<()>>,
    notify: Notify,
    play_file: PlayFile,
    saved_project_file: SavedProjectFile,
}

thread_local! {
    static OPEN_DIALOG: std::cell::Cell<Option<gpui::WindowHandle<SingersDialog>>> = const { std::cell::Cell::new(None) };
}

/// `OpenSingersWindowAsync` and `ShowToolWindow`: a window of its own that leaves the main
/// window usable, brought to the front instead of opened again while it is open.
pub fn open(
    opener: &Window,
    cx: &mut App,
    look: Look,
    initial_singer: Option<SingerRef>,
    notify: Notify,
    play_file: PlayFile,
    saved_project_file: SavedProjectFile,
) {
    if let Some(open_dialog) = OPEN_DIALOG.get() {
        let shown = open_dialog.update(cx, |_, window, _| super::modal::bring_to_front(super::modal::native_handle(window)));
        if shown.is_ok() {
            return;
        }
    }
    let options = DialogOptions { title: look.get("singers.caption"), size: (WIDTH, HEIGHT), resizable: true, placement: Placement::CenterScreen };
    let handle = super::open_unowned(opener, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let mut dialog = SingersDialog {
            look,
            focus,
            singers: all_singers(),
            singer: None,
            singer_search: TextBox::with_placeholder(look.get("tracks.searchsinger")),
            alias_search: TextBox::with_placeholder(look.get("singers.editoto.searchalias")),
            input: None,
            otos: Vec::new(),
            displayed: Vec::new(),
            selected: None,
            selected_rows: BTreeSet::new(),
            selection_anchor: 0,
            oto_column: None,
            oto_grid_focused: false,
            oto_edit: None,
            oto_cell_box: TextBox::default(),
            oto_grid_probe: BoundsCell::default(),
            oto_widths: None,
            subbanks: Vec::new(),
            subbank_widths: None,
            info: String::new(),
            avatar: None,
            has_character_yaml: false,
            has_ds_config: false,
            yaml: Default::default(),
            plot: OtoPlot::default(),
            tab: Tab::Oto,
            popup: None,
            oto_scroll: UniformListScrollHandle::new(),
            info_scroll: ScrollHandle::new(),
            subbank_scroll: ScrollHandle::new(),
            combo_probe: BoundsCell::default(),
            gear_probe: BoundsCell::default(),
            plot_load: None,
            notify,
            play_file,
            saved_project_file,
        };
        if let Some(singer) = initial_singer.or_else(|| dialog.singers.first().cloned()) {
            dialog.select_singer(singer, window, cx);
        }
        // `SelectedIndex` starts at 0, so the first rows the window shows come selected, without
        // the selection event that draws the oto, so the plot stays empty.
        dialog.select_only((!dialog.displayed.is_empty()).then_some(0));
        dialog
    });
    OPEN_DIALOG.set(handle);
    // Replaces the closing handler `open_dialog` set, to keep the dialog open while a YAML file
    // has unsaved changes.
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, cx| {
            let entity = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let stays_open = entity.update(cx, |this, cx| this.confirm_close(window, cx)).unwrap_or(false);
                if !stays_open {
                    super::modal::release_owner(super::modal::native_handle(window));
                }
                !stays_open
            });
        });
    }
}

/// `SingerManager.Inst.SingerGroups.Values.SelectMany(l => l)`, the groups in type order.
fn all_singers() -> Vec<SingerRef> {
    let mut groups = SingerManager::inst().singer_groups();
    [USingerType::Classic, USingerType::Enunu, USingerType::Vogen, USingerType::DiffSinger, USingerType::Voicevox]
        .into_iter()
        .filter_map(|singer_type| groups.remove(&singer_type))
        .flatten()
        .collect()
}

fn sorting_language() -> String {
    preferences::get().sorting_order.clone().unwrap_or_default()
}

fn display_name(singer: &SingerRef) -> String {
    localized_name(singer.as_ref(), &sorting_language())
}

/// Folds case, full width forms and katakana, as `CompareOptions.IgnoreCase | IgnoreWidth |
/// IgnoreKanaType` compare.
fn fold_for_search(text: &str) -> String {
    text.chars()
        .map(|c| match c as u32 {
            0xFF01..=0xFF5E => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            0x3000 => ' ',
            0x30A1..=0x30F6 => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// `SingerTileViewModel.BuildSearchTerms`.
fn search_terms(singer: &SingerRef) -> Vec<String> {
    let mut terms = vec![display_name(singer), singer.name()];
    if let Some(names) = singer.localized_names() {
        terms.extend(names.into_values());
    }
    terms.push(singer.id());
    let location = singer.location();
    if !location.is_empty() {
        if let Some(name) = Path::new(&location).file_name() {
            terms.push(name.to_string_lossy().into_owned());
        }
    }
    terms.extend(singer.search_terms());
    let mut unique: Vec<String> = Vec::new();
    for term in terms.iter().map(|t| t.trim()).filter(|t| !t.is_empty()) {
        if !unique.iter().any(|u| u == term) {
            unique.push(term.to_string());
        }
    }
    unique
}

/// `SingersViewModel.MatchesSearch`: an empty query matches every singer.
fn matches_search(singer: &SingerRef, query: &str) -> bool {
    let query = fold_for_search(query.trim());
    query.is_empty() || search_terms(singer).iter().any(|term| fold_for_search(term).contains(&query))
}

/// `SingersDialog.ShowSearchTermsDialog` finished by `SingersViewModel.SetSearchTerms`: OK
/// writes the terms to character.yaml, reloads the singer and runs `on_saved`; a failure to
/// write is shown instead.
pub fn show_search_terms_dialog(
    owner: &Window,
    cx: &mut App,
    look: Look,
    singer: SingerRef,
    on_saved: impl FnOnce(&mut Window, &mut App) + 'static,
) {
    let title = format!("{}: {}", look.get("tracks.searchterms"), display_name(&singer));
    let text = singer.search_terms().join(", ");
    let options = TypeInOptions { title: &title, text: &text, prompt: Some(look.get("tracks.searchterms.prompt")), height: None };
    type_in::open(
        owner,
        cx,
        look,
        options,
        Box::new(move |text, window, cx| {
            let terms = split_search_terms(&text);
            match SingersDialog::write_config(&singer, |config| config.search_terms = (!terms.is_empty()).then_some(terms)) {
                Ok(()) => {
                    singer.reload();
                    on_saved(window, cx);
                }
                Err(e) => {
                    log::error!("{e:#}");
                    message_box::show_error(window, cx, look, &e, look.get("errors.failed.savesingerconfig"));
                }
            }
        }),
    );
}

/// `SingersViewModel.SplitSearchTerms`: separated by commas, including CJK ones, or semicolons.
pub fn split_search_terms(text: &str) -> Vec<String> {
    let mut terms: Vec<String> = Vec::new();
    for term in text.split([',', '\u{FF0C}', '\u{3001}', ';', '\u{FF1B}']).map(str::trim).filter(|t| !t.is_empty()) {
        if !terms.iter().any(|t| t == term) {
            terms.push(term.to_string());
        }
    }
    terms
}

/// The Info text block of the view model.
fn singer_info(singer: &SingerRef) -> String {
    format!(
        "Author: {}\nVoice: {}\nWeb: {}\nVersion: {}\n{}\n\n{}",
        singer.author(),
        singer.voice(),
        singer.web(),
        singer.version(),
        singer.other_info(),
        singer.errors().join("\n")
    )
}

fn avatar_image(bytes: &[u8]) -> Option<Arc<gpui::Image>> {
    let format = match bytes {
        [0x89, b'P', b'N', b'G', ..] => gpui::ImageFormat::Png,
        [0xFF, 0xD8, ..] => gpui::ImageFormat::Jpeg,
        [b'G', b'I', b'F', ..] => gpui::ImageFormat::Gif,
        [b'B', b'M', ..] => gpui::ImageFormat::Bmp,
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => gpui::ImageFormat::Webp,
        _ => return None,
    };
    Some(Arc::new(gpui::Image::from_bytes(format, bytes.to_vec())))
}

fn oto_cells(oto: &UOto) -> Vec<String> {
    vec![
        oto.alias.clone(),
        oto.set.clone(),
        oto.display_file.clone(),
        oto.phonetic.clone(),
        oto.prefix().to_string(),
        oto.suffix().to_string(),
        oto.color(),
        format_number(oto.offset),
        format_number(oto.consonant),
        format_number(oto.cutoff),
        format_number(oto.preutter),
        format_number(oto.overlap),
    ]
}

/// .NET's `double.ToString()`: the shortest round-trip text, without a trailing ".0".
fn format_number(value: f64) -> String {
    if value == value.trunc() && value.abs() < 1e15 {
        format!("{}", value as i64)
    } else {
        format!("{value}")
    }
}

fn subbank_cells(subbank: &USubbank) -> Vec<String> {
    vec![subbank.prefix.clone(), subbank.suffix.clone(), subbank.tone_ranges_string(), subbank.color.clone()]
}

fn timing_of(oto: &UOto) -> OtoTiming {
    OtoTiming { cutoff: oto.cutoff, offset: oto.offset, consonant: oto.consonant, preutter: oto.preutter, overlap: oto.overlap }
}

/// `SingersViewModel.FixCutoff`: keeps 1 ms between the consonant and the cutoff.
fn fix_cutoff(oto: &mut UOto, total_ms: f64) {
    let cutoff = if oto.cutoff >= 0.0 { total_ms - oto.cutoff } else { oto.offset - oto.cutoff };
    let min_cutoff = oto.offset + oto.overlap.max(oto.preutter).max(oto.consonant + 1.0);
    if cutoff < min_cutoff {
        oto.set_cutoff(-(min_cutoff - oto.offset));
    }
}

/// The timing a number key sets at `value` ms, as `SetOffset` .. `SetCutoff` do. `None` when
/// the original ignores the key.
fn set_timing(oto: &mut UOto, key: &str, value: f64, total_ms: f64) -> Option<()> {
    match key {
        "1" => {
            let delta = value - oto.offset;
            oto.set_offset(oto.offset + delta);
            oto.set_consonant(oto.consonant - delta);
            oto.set_preutter(oto.preutter - delta);
            oto.set_overlap(oto.overlap - delta);
            if oto.cutoff < 0.0 {
                oto.set_cutoff(oto.cutoff + delta);
            }
        }
        "2" => oto.set_overlap(value - oto.offset),
        "3" => oto.set_preutter(value - oto.offset),
        "4" => oto.set_consonant(value - oto.offset),
        "5" => {
            if value < oto.offset {
                return None;
            }
            oto.set_cutoff(-(value - oto.offset));
        }
        _ => return None,
    }
    fix_cutoff(oto, total_ms);
    Some(())
}

/// `OS.OpenFolder`, `OS.GotoFile` and `OS.OpenWeb`.
pub(super) mod shell {
    use std::path::Path;
    use std::process::Command;

    pub fn open_folder(path: &Path) -> std::io::Result<()> {
        open(path.as_os_str())
    }

    pub fn goto_file(path: &Path) -> std::io::Result<()> {
        if cfg!(target_os = "windows") {
            let mut select = std::ffi::OsString::from("/select,");
            select.push(path.as_os_str());
            Command::new("explorer.exe").arg(select).spawn().map(|_| ())
        } else {
            open(path.parent().unwrap_or(path).as_os_str())
        }
    }

    pub fn open(target: &std::ffi::OsStr) -> std::io::Result<()> {
        if cfg!(target_os = "windows") {
            Command::new("explorer.exe").arg(target).spawn().map(|_| ())
        } else if cfg!(target_os = "macos") {
            Command::new("open").arg(target).spawn().map(|_| ())
        } else {
            Command::new("xdg-open").arg(target).spawn().map(|_| ())
        }
    }
}

impl SingersDialog {
    fn is_classic(&self) -> bool {
        self.singer.as_ref().is_some_and(|s| s.singer_type() == USingerType::Classic)
    }

    fn uses_search_alias(&self) -> bool {
        self.singer.as_ref().is_some_and(|s| matches!(s.singer_type(), USingerType::Classic | USingerType::Enunu))
    }

    fn classic_singer(&self) -> Option<&ClassicSinger> {
        self.singer.as_ref()?.as_any().downcast_ref::<ClassicSinger>()
    }

    fn report_error(&self, window: &Window, cx: &mut App, error: anyhow::Error, message_key: &'static str) {
        log::error!("{error:#}");
        let message = if message_key.is_empty() { String::new() } else { self.look.get(message_key).to_string() };
        message_box::show_error(window, cx, self.look, &error, &message);
    }

    /// The `Singer` setter: stops playback, clears the oto view and attaches the singer.
    fn select_singer(&mut self, singer: SingerRef, window: &mut Window, cx: &mut Context<Self>) {
        self.cancel_oto_edit();
        self.oto_column = None;
        let unsaved: Vec<YamlEditor> = self.yaml.iter_mut().filter(|editor| editor.is_dirty()).map(std::mem::take).collect();
        if let Some(previous) = self.singer.clone() {
            for editor in unsaved {
                self.confirm_leaving_yaml(editor, previous.clone(), window, cx);
            }
        }
        self.plot_load = None;
        self.plot.set_wave(None);
        self.plot.f0 = None;
        singer.ensure_loaded();
        self.avatar = singer.avatar_data().and_then(|bytes| avatar_image(&bytes));
        self.otos = singer.otos();
        self.info = singer_info(&singer);
        let location = singer.location();
        self.has_character_yaml =
            matches!(singer.singer_type(), USingerType::Classic | USingerType::Enunu | USingerType::DiffSinger) && Path::new(&location).is_dir();
        self.has_ds_config = self.has_character_yaml && Path::new(&location).join("dsconfig.yaml").is_file();
        self.subbanks = singer.subbanks();
        self.singer = Some(singer);
        self.search_alias();
        // Clearing the original's rows drops the DataGrid's selection.
        self.select_only(None);
        self.oto_widths = None;
        self.subbank_widths = None;
        self.load_yaml();
        (self.notify)(Notification::OtoChanged { external: false }, cx);
        let _ = window;
        cx.notify();
    }

    /// Opens the singer's YAML files, keeping the unsaved changes made to them.
    fn load_yaml(&mut self) {
        let Some(singer) = &self.singer else {
            return;
        };
        let location = PathBuf::from(singer.location());
        let files = [
            (self.has_character_yaml, "character.yaml", yaml_editor::Schema::Character),
            (self.has_ds_config, "dsconfig.yaml", yaml_editor::Schema::DsConfig),
        ];
        for (editor, (shown, name, schema)) in self.yaml.iter_mut().zip(files) {
            let path = location.join(name);
            if editor.path() == path && editor.is_dirty() {
                continue;
            }
            *editor = if shown { YamlEditor::load(path, schema) } else { YamlEditor::default() };
        }
        if matches!(self.input, Some(Input::Yaml(_))) {
            self.input = None;
        }
        let hidden = (self.tab == Tab::CharacterYaml && !self.has_character_yaml) || (self.tab == Tab::DsConfig && !self.has_ds_config);
        if hidden {
            self.tab = Tab::Oto;
        }
    }

    /// `ConfirmClose(canStay: false)` for a file of the singer being left: saves it if asked, or
    /// tells that its changes are lost when it has errors.
    fn confirm_leaving_yaml(&mut self, mut editor: YamlEditor, singer: SingerRef, window: &Window, cx: &mut Context<Self>) {
        let look = self.look;
        editor.revalidate();
        let caption = look.get("yamleditor.unsaved.caption");
        if editor.has_errors() {
            let text = look.get("yamleditor.discarded").replace("{0}", &editor.file_name());
            message_box::show(window, cx, look, &text, caption, MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
            return;
        }
        let text = look.get("yamleditor.unsaved").replace("{0}", &editor.file_name());
        let dialog = window.window_handle();
        let on_result: message_box::OnResult = Box::new(move |result, cx| {
            if result != MessageBoxResult::Yes {
                return;
            }
            match editor.save() {
                Ok(_) => singer.reload(),
                Err(e) => {
                    let _ = dialog.update(cx, |_, window, cx| message_box::show_error(window, cx, look, &e, ""));
                }
            }
        });
        message_box::show(window, cx, look, &text, caption, MessageBoxButtons::YesNo, None, on_result);
    }

    /// `OnClosing`: asks about a YAML file with unsaved changes. Returns whether the dialog
    /// stays open, which it does until the answer.
    fn confirm_close(&mut self, window: &Window, cx: &mut Context<Self>) -> bool {
        let Some(index) = self.yaml.iter().position(YamlEditor::is_dirty) else {
            return false;
        };
        self.tab = if index == 0 { Tab::CharacterYaml } else { Tab::DsConfig };
        cx.notify();
        let editor = &mut self.yaml[index];
        editor.revalidate();
        let has_errors = editor.has_errors();
        let look = self.look;
        let (key, buttons) =
            if has_errors { ("yamleditor.unsaved.errors", MessageBoxButtons::YesNo) } else { ("yamleditor.unsaved", MessageBoxButtons::YesNoCancel) };
        let text = look.get(key).replace("{0}", &editor.file_name());
        let entity = cx.entity().downgrade();
        let dialog = window.window_handle();
        let on_result: message_box::OnResult = Box::new(move |result, cx| {
            let _ = dialog.update(cx, |_, window, cx| {
                let close = entity
                    .update(cx, |this, cx| {
                        let answered = match (result, has_errors) {
                            (MessageBoxResult::Yes, true) | (MessageBoxResult::No, false) => {
                                this.yaml[index].revert();
                                true
                            }
                            (MessageBoxResult::Yes, false) => this.save_yaml(index, window, cx),
                            _ => false,
                        };
                        answered && !this.confirm_close(window, cx)
                    })
                    .unwrap_or(false);
                if close {
                    super::close(window);
                }
            });
        });
        message_box::show(window, cx, look, &text, look.get("yamleditor.unsaved.caption"), buttons, None, on_result);
        true
    }

    /// `YamlEditor.Save` with `onSaved`. Returns whether the file was written.
    fn save_yaml(&mut self, index: usize, window: &Window, cx: &mut Context<Self>) -> bool {
        match self.yaml[index].save() {
            Ok(true) => {
                self.refresh_singer(cx);
                true
            }
            Ok(false) => {
                self.tab = if index == 0 { Tab::CharacterYaml } else { Tab::DsConfig };
                self.input = Some(Input::Yaml(index));
                false
            }
            Err(e) => {
                log::error!("Failed to save {}: {e:#}", self.yaml[index].path().display());
                message_box::show_error(window, cx, self.look, &e, "");
                false
            }
        }
    }

    /// `SingersViewModel.Search`.
    fn search_alias(&mut self) {
        let alias = self.alias_search.text.clone();
        self.displayed = if alias.trim().is_empty() {
            self.otos.clone()
        } else {
            self.otos.iter().filter(|o| o.alias.contains(alias.as_str())).cloned().collect()
        };
    }

    /// `SingersViewModel.RefreshSinger`: reloads the singer and keeps the selected row.
    fn refresh_singer(&mut self, cx: &mut Context<Self>) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        self.cancel_oto_edit();
        let index = self.selected;
        singer.reload();
        self.avatar = singer.avatar_data().and_then(|bytes| avatar_image(&bytes));
        self.otos = singer.otos();
        self.info = singer_info(&singer);
        self.search_alias();
        self.subbanks = singer.subbanks();
        self.subbank_widths = None;
        (self.notify)(Notification::SingersRefreshed { singer: Some(singer.clone()) }, cx);
        (self.notify)(Notification::OtoChanged { external: false }, cx);
        self.select_only(if self.displayed.is_empty() { None } else { Some(index.unwrap_or(0).min(self.displayed.len() - 1)) });
        self.draw_selected_oto(cx);
        cx.notify();
    }

    /// `OnEditSubbanksButton`.
    fn edit_subbanks(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        let entity = cx.entity().downgrade();
        let on_saved: super::edit_subbanks::OnSaved = Rc::new(move |_, cx| {
            let _ = entity.update(cx, |this, cx| this.refresh_singer(cx));
        });
        super::edit_subbanks::open(window, cx, self.look, singer, self.notify.clone(), on_saved);
    }

    /// `SingersViewModel.Refresh`: searches the singer folders again and keeps the singer.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let singer_id = self.singer.as_ref().map(|s| s.id());
        SingerManager::inst().search_all_singers();
        self.singers = all_singers();
        let singer = singer_id
            .and_then(|id| SingerManager::inst().singers().get(&id).cloned())
            .or_else(|| self.singers.first().cloned());
        if let Some(singer) = singer {
            self.select_singer(singer, window, cx);
        }
        (self.notify)(Notification::SingersRefreshed { singer: None }, cx);
    }

    fn select_oto(&mut self, index: usize, cx: &mut Context<Self>) {
        if index >= self.displayed.len() {
            return;
        }
        self.select_only(Some(index));
        self.oto_scroll.scroll_to_item(index, ScrollStrategy::Top);
        self.draw_selected_oto(cx);
        cx.notify();
    }

    fn select_only(&mut self, row: Option<usize>) {
        self.selected = row;
        self.selected_rows = row.into_iter().collect();
        self.selection_anchor = row.unwrap_or(0);
    }

    /// A left click with modifiers on the oto grid, as `DataGrid` handles it in extended mode.
    fn extend_oto_selection(&mut self, row: usize, modifiers: gpui::Modifiers, cx: &mut Context<Self>) {
        if modifiers.shift {
            let (start, end) = (self.selection_anchor.min(row), self.selection_anchor.max(row));
            self.selected_rows = (start..=end).collect();
            self.selected = Some(row);
        } else if self.selected_rows.remove(&row) {
            self.selection_anchor = row;
            self.selected = self.selected_rows.first().copied();
        } else {
            self.selected_rows.insert(row);
            self.selection_anchor = row;
            self.selected = Some(row);
        }
        self.draw_selected_oto(cx);
        cx.notify();
    }

    /// `DrawOto`: the timing at once, the sample and its pitch after they load.
    fn draw_selected_oto(&mut self, cx: &mut Context<Self>) {
        let Some(oto) = self.selected.and_then(|i| self.displayed.get(i)).cloned() else {
            self.plot_load = None;
            self.plot.set_wave(None);
            self.plot.f0 = None;
            return;
        };
        self.plot.timing = timing_of(&oto);
        if !Path::new(&oto.file).is_file() {
            return;
        }
        // Like `LoadWav`, the shown sample and its zoom are kept, but the pitch is read again.
        let keeps_shown_wave = self.plot.wave().is_some_and(|w| w.path == oto.file);
        let file = oto.file.clone();
        let load = cx.background_spawn(async move {
            let wave = if keeps_shown_wave {
                None
            } else {
                Wave::load(&file).map_err(|e| log::error!("Failed to load wav: {file} {e:#}")).ok()
            };
            (wave, oto_plot::load_f0(&file))
        });
        self.plot_load = Some(cx.spawn(async move |this, cx| {
            let (wave, f0) = load.await;
            let _ = this.update(cx, |this, cx| {
                if !keeps_shown_wave {
                    this.plot.set_wave(wave.map(Arc::new));
                }
                this.plot.f0 = f0;
                cx.notify();
            });
        }));
    }

    fn edit_selected_oto(&mut self, key: &str, cx: &mut Context<Self>) {
        let (Some(index), Some(wave)) = (self.selected, self.plot.wave()) else {
            return;
        };
        let Some(target) = self.displayed.get(index).cloned() else {
            return;
        };
        let total_ms = wave.duration() * 1000.0;
        let value = self.plot.pointer_ms();
        let mut edited = (*target).clone();
        if set_timing(&mut edited, key, value, total_ms).is_none() {
            return;
        }
        self.replace_oto(&target, edited, cx);
    }

    /// A click on the grid: a second click on the current cell of a timing column edits it, as
    /// the original's `DataGrid` does.
    fn click_oto_cell(&mut self, row: usize, column: usize, x: f32, window: &Window, cx: &mut Context<Self>) {
        if self.oto_edit == Some((row, column)) {
            self.oto_cell_box.click(x, window, &self.look);
            return;
        }
        self.commit_oto_edit(cx);
        let was_current = self.selected == Some(row) && self.oto_column == Some(column);
        self.oto_column = Some(column);
        if !was_current {
            self.select_oto(row, cx);
        } else if EDITABLE_OTO_COLUMNS.contains(&column) {
            self.begin_oto_edit(row, column, Some(x), window);
        }
    }

    fn begin_oto_edit(&mut self, row: usize, column: usize, x: Option<f32>, window: &Window) {
        let Some(oto) = self.displayed.get(row) else {
            return;
        };
        let Some(text) = oto_cells(oto).into_iter().nth(column) else {
            return;
        };
        self.blur_inputs();
        let mut text_box = TextBox::new(&text);
        text_box.focused = true;
        match x {
            Some(x) => text_box.click(x, window, &self.look),
            None => text_box.select_all(),
        }
        self.oto_cell_box = text_box;
        self.oto_edit = Some((row, column));
        self.input = Some(Input::OtoCell);
    }

    /// Ends a cell edit. Text that is not a number leaves the value as it was, as the
    /// original's binding rejects it.
    fn commit_oto_edit(&mut self, cx: &mut Context<Self>) {
        let Some((row, column)) = self.oto_edit.take() else {
            return;
        };
        self.input = None;
        let Some(target) = self.displayed.get(row).cloned() else {
            return;
        };
        let Ok(value) = self.oto_cell_box.text.trim().parse::<f64>() else {
            return;
        };
        let mut edited = (*target).clone();
        match column {
            7 => edited.set_offset(value),
            8 => edited.set_consonant(value),
            9 => edited.set_cutoff(value),
            10 => edited.set_preutter(value),
            11 => edited.set_overlap(value),
            _ => return,
        }
        self.replace_oto(&target, edited, cx);
        self.draw_selected_oto(cx);
    }

    fn cancel_oto_edit(&mut self) {
        if self.oto_edit.take().is_some() {
            self.input = None;
        }
    }

    fn replace_oto(&mut self, target: &Arc<UOto>, edited: UOto, cx: &mut Context<Self>) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        let replaced = match self.classic_singer() {
            Some(classic) => classic.update_oto(target, |oto| *oto = edited),
            None => Some(Arc::new(edited)),
        };
        let Some(replaced) = replaced else {
            return;
        };
        for list in [&mut self.otos, &mut self.displayed] {
            if let Some(slot) = list.iter_mut().find(|o| Arc::ptr_eq(o, target)) {
                *slot = replaced.clone();
            }
        }
        singer.set_oto_dirty(true);
        self.plot.timing = timing_of(&replaced);
        (self.notify)(Notification::OtoChanged { external: false }, cx);
        cx.notify();
    }

    fn save_otos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(singer) = &self.singer {
            singer.save();
        }
        let _ = window;
        self.refresh_singer(cx);
    }

    fn write_config(singer: &SingerRef, modify: impl FnOnce(&mut VoicebankConfig)) -> anyhow::Result<()> {
        let yaml_file = Path::new(&singer.location()).join("character.yaml");
        let mut config = if yaml_file.is_file() { VoicebankConfig::load(&yaml_file)?.unwrap_or_default() } else { VoicebankConfig::default() };
        modify(&mut config);
        config.save(&yaml_file)
    }

    /// `SingersViewModel.ModifyConfig`.
    fn modify_config(&mut self, window: &mut Window, cx: &mut Context<Self>, modify: impl FnOnce(&mut VoicebankConfig)) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        match Self::write_config(&singer, modify) {
            Ok(()) => {
                self.refresh_singer(cx);
                self.load_yaml();
            }
            Err(e) => self.report_error(window, cx, e, "errors.failed.savesingerconfig"),
        }
    }

    fn on_singer_menu(&mut self, item: SingerMenuItem, sub_index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        match item {
            SingerMenuItem::VisitWebsite => {
                if let Err(e) = shell::open(std::ffi::OsStr::new(&singer.web())) {
                    self.report_error(window, cx, e.into(), "");
                }
            }
            SingerMenuItem::SetImage | SingerMenuItem::SetPortrait => self.pick_image(item == SingerMenuItem::SetImage, window, cx),
            SingerMenuItem::EditSearchTerms => self.edit_search_terms(singer, window, cx),
            SingerMenuItem::SetEncoding => {
                if let Some((web_name, _, _)) = sub_index.and_then(|i| ENCODINGS.get(i)) {
                    self.modify_config(window, cx, |config| config.text_file_encoding = Some(web_name.to_string()));
                }
            }
            SingerMenuItem::SetSingerType => {
                if let Some(singer_type) = sub_index.and_then(|i| SINGER_TYPES.get(i)) {
                    self.modify_config(window, cx, |config| config.singer_type = Some(singer_type.to_string()));
                }
            }
            SingerMenuItem::SetDefaultPhonemizer => {
                if let Some(factory) = sub_index.and_then(|i| all_factories().into_iter().nth(i)) {
                    self.modify_config(window, cx, |config| config.default_phonemizer = Some(factory.id.clone()));
                }
            }
            SingerMenuItem::UseFilenameAsAlias => {
                let use_filename = self.classic_singer().and_then(|c| c.use_filename_as_alias()).unwrap_or(false);
                self.modify_config(window, cx, |config| config.use_filename_as_alias = Some(!use_filename));
            }
            SingerMenuItem::Publish => super::singer_publish::open(window, cx, self.look, singer, self.notify.clone()),
            SingerMenuItem::Merge => {
                if self.classic_singer().is_some() {
                    super::merge_voicebank::open(window, cx, self.look, singer, self.notify.clone());
                }
            }
            SingerMenuItem::ErrorReport => self.error_report(singer, window, cx),
            SingerMenuItem::Refresh => self.refresh(window, cx),
        }
    }

    /// `OnSetImage` and `OnSetPortrait`: an image outside the voicebank is copied into it.
    fn pick_image(&mut self, is_image: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        let location = PathBuf::from(singer.location());
        let title = self.look.get(if is_image { "singers.setimage" } else { "singers.setportrait" });
        let picked = crate::file_dialog::open_file(window, title, Some(&location), &crate::file_dialog::IMAGE_ALL);
        let entity = cx.entity().downgrade();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let Some(file) = picked.await else {
                return;
            };
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| {
                    let copied = if file.starts_with(&location) {
                        Ok(file.clone())
                    } else {
                        let target = location.join(file.file_name().unwrap_or_default());
                        std::fs::copy(&file, &target).map(|_| target)
                    };
                    match copied {
                        Ok(path) => {
                            let relative = path.strip_prefix(&location).unwrap_or(&path).to_string_lossy().into_owned();
                            this.modify_config(window, cx, |config| {
                                if is_image {
                                    config.image = Some(relative);
                                } else {
                                    config.portrait = Some(relative);
                                }
                            });
                        }
                        Err(e) => this.report_error(window, cx, e.into(), ""),
                    }
                });
            });
        })
        .detach();
    }

    fn edit_search_terms(&mut self, singer: SingerRef, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let saved = singer.clone();
        show_search_terms_dialog(window, cx, self.look, singer, move |_, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.load_yaml();
                (this.notify)(Notification::SingersRefreshed { singer: Some(saved) }, cx);
                cx.notify();
            });
        });
    }

    /// `SingersViewModel.ErrorReport`: writes errors.txt in the voicebank and shows it.
    fn error_report(&mut self, singer: SingerRef, window: &mut Window, cx: &mut Context<Self>) {
        if singer.singer_type() != USingerType::Classic {
            return;
        }
        let strings = self.look.strings;
        let task = cx.background_spawn(async move {
            let mut checker = VoicebankErrorChecker::new(singer.location(), singer.base_path());
            checker.check();
            let text_of = |error: &openutau_classic::error_checker::VoicebankError| {
                let mut text = String::new();
                if !error.message_key.is_empty() {
                    let mut message = strings.get(&error.message_key).to_string();
                    for (i, value) in error.strings.iter().enumerate() {
                        message = message.replace(&format!("{{{i}}}"), value);
                    }
                    text.push_str(&message);
                    text.push_str("\r\n");
                }
                if let Some(trace) = &error.trace {
                    text.push_str(&format!("{trace}\r\n"));
                }
                if !error.sound_file.is_empty() {
                    text.push_str(&error.sound_file);
                    text.push_str("\r\n");
                }
                if let Some(e) = &error.error {
                    text.push_str(&format!("{e:?}\r\n"));
                }
                text
            };
            let mut report = String::from("------ Informations ------\r\n\r\n");
            for (i, info) in checker.infos.iter().enumerate() {
                report.push_str(&format!("--- Info {} ---\r\n{}\r\n", i + 1, text_of(info)));
            }
            report.push_str(&format!("\r\n------ Errors ------\r\nTotal errors: {}\r\n\r\n", checker.errors.len()));
            for (i, error) in checker.errors.iter().enumerate() {
                report.push_str(&format!("--- Error {} ---\r\n{}\r\n", i + 1, text_of(error)));
            }
            let out_file = Path::new(&singer.location()).join("errors.txt");
            std::fs::write(&out_file, report)?;
            shell::goto_file(&out_file)?;
            anyhow::Ok(())
        });
        let window_handle = window.window_handle();
        let look = self.look;
        cx.spawn(async move |_, cx| {
            if let Err(e) = crate::views::loading::load_for(window_handle, look, task, cx).await {
                let _ = window_handle.update(cx, |_, window, cx| message_box::show_error(window, cx, look, &e, ""));
            }
        })
        .detach();
    }

    fn on_oto_menu(&mut self, item: OtoMenuItem, sub_index: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(oto) = self.selected.and_then(|i| self.displayed.get(i)).cloned() else {
            return;
        };
        match item {
            OtoMenuItem::GotoSource => {
                if let Err(e) = shell::goto_file(Path::new(&oto.file)) {
                    self.report_error(window, cx, e.into(), "");
                }
            }
            OtoMenuItem::EditInVLabeler => self.open_in_vlabeler(Some(oto.clone()), window, cx),
            OtoMenuItem::EditInSetParam => self.open_in_set_param(&oto, window, cx),
            OtoMenuItem::RegenFrq => {
                if let Some(&(_, method)) = sub_index.and_then(|i| FrqMethod::MENU.get(i)) {
                    let mut files: Vec<String> = Vec::new();
                    for row in &self.selected_rows {
                        let Some(file) = self.displayed.get(*row).map(|oto| &oto.file) else { continue };
                        if !files.contains(file) {
                            files.push(file.clone());
                        }
                    }
                    self.regenerate_frq(files, method, window, cx);
                }
            }
        }
    }

    /// `OpenInSetParam`: setParam edits the oto through a one-note UST; the singer reloads once
    /// setParam exits, as it may have rewritten oto.ini.
    fn open_in_set_param(&mut self, oto: &UOto, window: &mut Window, cx: &mut Context<Self>) {
        let set_param = PathBuf::from(preferences::get().set_param_path.clone());
        if !set_param.is_file() {
            self.show_error_text(window, cx, "singers.editoto.setsetparampath");
            return;
        }
        let Some(singer) = self.singer.clone() else {
            return;
        };
        let cache_path = openutau_core::util::path_manager::PathManager::inst().cache_path.clone();
        let temp_file = cache_path.join("temp.tmp");
        let cache_dir = cache_path.to_string_lossy().into_owned();
        let project_file = (self.saved_project_file)(cx);
        let started = openutau_formats::ust::write_for_set_param(project_file.as_deref(), &temp_file, &[(oto.file.clone(), oto.alias.clone())], &cache_dir)
            .and_then(|()| {
                let mut command = std::process::Command::new(&set_param);
                command.arg(&temp_file);
                if let Some(dir) = set_param.parent() {
                    command.current_dir(dir);
                }
                Ok(command.spawn()?)
            });
        match started {
            Ok(mut process) => cx
                .background_spawn(async move {
                    let _ = process.wait();
                    SingerManager::inst().schedule_reload(singer);
                })
                .detach(),
            Err(e) => self.report_error(window, cx, e, ""),
        }
    }

    /// `RegenFrq`: the selected sample's pitch shows again once its .frq is rewritten. More than
    /// one file shows a message box counting the finished files.
    fn regenerate_frq(&mut self, files: Vec<String>, method: FrqMethod, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.look;
        let total = files.len();
        let text = look.get("singers.editoto.regenfrq.regenerating");
        let progress_box = if total > 1 { message_box::show_modal(window, cx, look, text, text, Box::new(|_| {})) } else { None };
        if progress_box.is_some() {
            self.oto_grid_focused = false;
        }
        let (finished_counts, mut received) = mpsc::unbounded();
        let task = cx.background_spawn(async move {
            frq_regen::regenerate(&files, method, |count| {
                let _ = finished_counts.unbounded_send(count);
            })
        });
        let window_handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            while let Some(count) = received.next().await {
                if let Some(progress_box) = &progress_box {
                    let _ = cx.update(|cx| message_box::set_text(progress_box, &format!("{text}\n{count} / {total}"), cx));
                }
            }
            let result = task.await;
            if let Some(progress_box) = &progress_box {
                let _ = cx.update(|cx| message_box::close(progress_box, cx));
            }
            let _ = window_handle.update(cx, |_, window, cx| match result {
                Err(e) => message_box::show_error(window, cx, look, &e, ""),
                Ok(()) => {
                    let _ = this.update(cx, |this, cx| this.draw_selected_oto(cx));
                }
            });
        })
        .detach();
    }

    /// `OpenInVLabeler`: the button opens the singer, the oto menu also goes to the oto.
    fn open_in_vlabeler(&mut self, oto: Option<Arc<UOto>>, window: &mut Window, cx: &mut Context<Self>) {
        let path = preferences::get().v_labeler_path.clone();
        if path.is_empty() || !Path::new(&path).exists() {
            self.show_error_text(window, cx, "singers.editoto.setvlabelerpath");
            return;
        }
        let Some(singer) = self.singer.clone() else {
            return;
        };
        let task = cx.background_spawn(async move { crate::vlabeler::goto_oto(&singer, oto.as_deref()) });
        let window_handle = window.window_handle();
        let look = self.look;
        cx.spawn(async move |_, cx| {
            if let Err(e) = task.await {
                log::error!("{e:#}");
                let _ = window_handle.update(cx, |_, window, cx| message_box::show_error(window, cx, look, &e, ""));
            }
        })
        .detach();
    }

    fn show_error_text(&self, window: &mut Window, cx: &mut App, key: &'static str) {
        let look = self.look;
        message_box::show(window, cx, look, look.get(key), look.get("errors.caption"), MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
    }

    fn open_readme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(singer) = &self.singer else {
            return;
        };
        let readme = Path::new(&singer.location()).join("readme.txt");
        if readme.is_file() {
            if let Err(e) = shell::open(readme.as_os_str()) {
                log::error!("Failed to open {}: {e}", readme.display());
            }
        } else {
            self.show_error_text(window, cx, "singers.readme.notfound");
        }
    }

    /// `FindSampleAsync`: the singer's sample, else a random sound in a classic or VOICEVOX voicebank.
    fn play_character_sample(&mut self, cx: &mut Context<Self>) {
        let Some(singer) = self.singer.clone() else {
            return;
        };
        let play_file = self.play_file.clone();
        let find = cx.background_spawn(async move {
            let sample = singer.sample();
            if !sample.is_empty() && Path::new(&sample).is_file() {
                return Some(sample);
            }
            if !matches!(singer.singer_type(), USingerType::Classic | USingerType::Voicevox) {
                return None;
            }
            let mut sounds = Vec::new();
            collect_sounds(Path::new(&singer.location()), &mut sounds);
            if sounds.is_empty() {
                return None;
            }
            let pick = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.subsec_nanos() as usize);
            Some(sounds.swap_remove(pick % sounds.len()).to_string_lossy().into_owned())
        });
        cx.spawn(async move |_, cx| {
            if let Some(sample) = find.await {
                let _ = cx.update(|cx| play_file(sample, cx));
            }
        })
        .detach();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        if let Some(input) = self.input {
            self.on_text_key(input, event, window, cx);
            return;
        }
        if key == "escape" && self.popup.is_some() {
            self.popup = None;
            cx.notify();
            return;
        }
        let editable_column = self.oto_column.filter(|column| EDITABLE_OTO_COLUMNS.contains(column));
        if let (Tab::Oto, "f2", Some(column)) = (self.tab, key, editable_column) {
            if let Some(row) = self.selected {
                self.begin_oto_edit(row, column, None, window);
                cx.stop_propagation();
                cx.notify();
            }
            return;
        }
        if self.tab != Tab::Oto || self.plot.wave().is_none() || event.keystroke.modifiers.modified() {
            return;
        }
        match key {
            "1" | "2" | "3" | "4" | "5" => self.edit_selected_oto(key, cx),
            "w" => self.plot.zoom(0.5, 0.5),
            "s" => self.plot.zoom(1.5, 0.5),
            "a" => self.plot.pan(-0.25),
            "d" => self.plot.pan(0.25),
            "f" => self.plot.zoom(f64::INFINITY, 0.5),
            "q" => self.select_oto(self.selected.map_or(0, |i| i.saturating_sub(1)), cx),
            "e" => self.select_oto(self.selected.map_or(0, |i| i + 1), cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn on_text_key(&mut self, input: Input, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = event.keystroke.key.as_str();
        match (input, key) {
            (Input::OtoCell, "enter") => {
                let next_row = self.oto_edit.map(|(row, _)| row + 1);
                self.commit_oto_edit(cx);
                if let Some(row) = next_row.filter(|row| *row < self.displayed.len()) {
                    self.select_oto(row, cx);
                }
            }
            (Input::OtoCell, "escape") => self.cancel_oto_edit(),
            (Input::Yaml(index), _) => {
                let modifiers = event.keystroke.modifiers;
                if key == "s" && (modifiers.control || modifiers.platform) {
                    if self.yaml[index].is_dirty() {
                        self.save_yaml(index, window, cx);
                    }
                } else if self.yaml[index].key(event, cx) == TextBoxKey::Ignored {
                    return;
                }
            }
            (Input::SingerSearch, "enter") => {
                let query = self.singer_search.text.clone();
                if let Some(first) = self.singers.iter().find(|s| matches_search(s, &query)).cloned() {
                    self.select_singer(first, window, cx);
                }
            }
            (Input::SingerSearch, "escape") if !self.singer_search.text.is_empty() => {
                self.singer_search.text.clear();
                self.singer_search.select_all();
            }
            (_, "escape") => self.blur_inputs(),
            _ => {
                let edited = self.text_box_mut(input).key(event, cx);
                if edited == TextBoxKey::Ignored {
                    return;
                }
                if edited == TextBoxKey::Edited {
                    self.on_text_edited(input);
                }
            }
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn text_box_mut(&mut self, input: Input) -> &mut TextBox {
        match input {
            Input::SingerSearch => &mut self.singer_search,
            Input::AliasSearch => &mut self.alias_search,
            Input::OtoCell => &mut self.oto_cell_box,
            Input::Yaml(index) => &mut self.yaml[index].buffer,
        }
    }

    fn on_text_edited(&mut self, input: Input) {
        match input {
            Input::AliasSearch => {
                self.search_alias();
                self.select_only(None);
            }
            Input::Yaml(index) => self.yaml[index].revalidate(),
            Input::SingerSearch | Input::OtoCell => {}
        }
    }

    fn focus_input(&mut self, input: Input, x: f32, window: &Window) {
        self.blur_inputs();
        self.input = Some(input);
        let look = self.look;
        self.text_box_mut(input).click(x, window, &look);
    }

    fn blur_inputs(&mut self) {
        self.input = None;
        self.oto_edit = None;
        for editor in &mut self.yaml {
            editor.buffer.focused = false;
            editor.close_completion();
        }
        self.singer_search.focused = false;
        self.alias_search.focused = false;
    }

    fn active_text_box(&mut self) -> Option<&mut TextBox> {
        let input = self.input?;
        Some(self.text_box_mut(input))
    }
}

/// The sound files of a voicebank, at any depth.
fn collect_sounds(dir: &Path, sounds: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_sounds(&path, sounds);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| ["wav", "mp3", "flac", "aiff", "ogg", "opus"].contains(&e.to_ascii_lowercase().as_str()))
        {
            sounds.push(path);
        }
    }
}

impl EntityInputHandler for SingersDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.active_text_box()?.text_for_range_utf16(range, adjusted))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.active_text_box()?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        match self.input? {
            Input::SingerSearch => self.singer_search.marked_range_utf16(),
            Input::AliasSearch => self.alias_search.marked_range_utf16(),
            Input::OtoCell => self.oto_cell_box.marked_range_utf16(),
            Input::Yaml(index) => self.yaml[index].buffer.marked_range_utf16(),
        }
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text_box) = self.active_text_box() {
            text_box.unmark_text();
        }
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        let Some(input) = self.input else {
            return;
        };
        self.text_box_mut(input).replace_text_in_range(range, text);
        match input {
            Input::Yaml(index) => self.yaml[index].text_entered(text),
            _ => self.on_text_edited(input),
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        text: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(input) = self.input else {
            return;
        };
        self.text_box_mut(input).replace_and_mark_text_in_range(range, text, selected);
        self.on_text_edited(input);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range: Range<usize>, element: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        if let Some(Input::Yaml(index)) = self.input {
            return self.yaml[index].caret_bounds(window);
        }
        let look = self.look;
        Some(self.active_text_box()?.bounds_for_range_utf16(range, element, window, &look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl SingersDialog {
    fn text_box_element(&self, input: Input, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let text_box = match input {
            Input::SingerSearch => &self.singer_search,
            Input::AliasSearch => &self.alias_search,
            Input::OtoCell => &self.oto_cell_box,
            Input::Yaml(index) => &self.yaml[index].buffer,
        };
        let id = match input {
            Input::SingerSearch => "singer-search",
            Input::AliasSearch => "alias-search",
            Input::OtoCell => "oto-cell",
            Input::Yaml(_) => "yaml-code",
        };
        let mut element = div()
            .id(id)
            .relative()
            .child(text_box.render(window, &self.look))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.popup = None;
                    let left = this.text_box_left(input);
                    this.focus_input(input, f32::from(event.position.x) - left, window);
                    cx.notify();
                }),
            );
        if self.input == Some(input) {
            let entity = cx.entity();
            let focus = self.focus.clone();
            element = element.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
        }
        element
    }

    /// The window x of a text box, for placing the caret where it was clicked.
    fn text_box_left(&self, input: Input) -> f32 {
        match input {
            Input::SingerSearch => TOP_LEFT_INSET,
            Input::AliasSearch => 10.0 + LOCATION_WIDTH + BUTTON_SPACING + GEAR_BUTTON_WIDTH + BUTTON_SPACING,
            Input::OtoCell => self.oto_edit.map_or(0.0, |(_, column)| self.oto_cell_left(column)),
            Input::Yaml(_) => 0.0,
        }
    }

    fn oto_cell_left(&self, column: usize) -> f32 {
        const GRID_BORDER: f32 = 1.0;
        let grid_left = self.oto_grid_probe.get().map_or(0.0, |bounds| f32::from(bounds.origin.x)) + GRID_BORDER;
        let scrolled = f32::from(self.oto_scroll.0.borrow().base_handle.offset().x);
        let widths = self.oto_widths.as_deref().unwrap_or_default();
        grid_left + scrolled + widths.iter().take(column).sum::<f32>()
    }

    fn render_top(&mut self, left_width: f32, right_width: f32, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let has_singer = self.singer.is_some();
        let inset_width = left_width - TOP_LEFT_INSET;
        let mut top = div().relative().flex_none().h(px(TOP_HEIGHT)).w_full();

        if let Some(avatar) = &self.avatar {
            top = top.child(
                img(avatar.clone())
                    .absolute()
                    .left(px(10.0))
                    .top(px(10.0))
                    .size(px(AVATAR_SIZE))
                    .object_fit(ObjectFit::Contain),
            );
        }
        top = top.child(
            div().absolute().left(px(TOP_LEFT_INSET)).top(px(10.0)).w(px(inset_width)).child(self.text_box_element(Input::SingerSearch, window, cx)),
        );
        let singer_name = self.singer.as_ref().map(display_name).unwrap_or_default();
        let combo = combo_box(
            "singer-combo",
            &singer_name,
            true,
            &look,
            self.combo_probe.clone(),
            Box::new(cx.listener(|this, _, _, cx| {
                this.popup = match this.popup {
                    Some(Popup::Singers) => None,
                    _ => Some(Popup::Singers),
                };
                cx.notify();
            })),
        );
        top = top.child(div().absolute().left(px(TOP_LEFT_INSET)).top(px(36.0)).w(px(inset_width)).child(combo));
        let info_text = div()
            .id("singer-info")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.info_scroll)
            .text_size(px(FONT_SIZE))
            .line_height(px(INFO_LINE_HEIGHT))
            .text_color(theme.foreground)
            .child(self.info.clone());
        let info = div()
            .absolute()
            .left(px(TOP_LEFT_INSET))
            .top(px(66.0))
            .w(px(inset_width))
            .h(px(TOP_HEIGHT - 66.0 - 30.0))
            .child(info_text)
            .child(super::widgets::scroll_indicator(self.info_scroll.clone()));
        top = top.child(info);

        let mut bottom_left = div().absolute().left(px(10.0)).top(px(TOP_HEIGHT - CONTROL_HEIGHT)).flex().gap(px(BUTTON_SPACING));
        bottom_left = bottom_left.child(
            button(
                "location",
                look.get("singers.location"),
                has_singer,
                &look,
                Box::new(cx.listener(|this, _, window, cx| {
                    let Some(singer) = &this.singer else {
                        return;
                    };
                    let location = PathBuf::from(singer.location());
                    let opened = if location.is_file() { shell::goto_file(&location) } else { shell::open_folder(&location) };
                    if let Err(e) = opened {
                        this.report_error(window, cx, e.into(), "");
                    }
                })),
            )
            .w(px(LOCATION_WIDTH)),
        );
        bottom_left = bottom_left.child(self.gear_button(has_singer, cx));
        if self.uses_search_alias() {
            bottom_left = bottom_left.child(div().w(px(ALIAS_MIN_WIDTH)).child(self.text_box_element(Input::AliasSearch, window, cx)));
        }
        top = top.child(bottom_left);

        let bottom_right = div()
            .absolute()
            .left(px(0.0))
            .w(px(left_width))
            .top(px(TOP_HEIGHT - CONTROL_HEIGHT))
            .flex()
            .justify_end()
            .gap(px(BUTTON_SPACING))
            .child(button("readme", look.get("singers.readme"), true, &look, Box::new(cx.listener(|this, _, window, cx| this.open_readme(window, cx)))))
            .child(button(
                "play-sample",
                look.get("singers.playsample"),
                true,
                &look,
                Box::new(cx.listener(|this, _, _, cx| this.play_character_sample(cx))),
            ));
        top = top.child(bottom_right);

        let right_left = left_width + SPLITTER;
        top = top.child(self.subbank_grid(window).absolute().left(px(right_left)).top(px(10.0)).w(px(right_width - 10.0)).h(px(TOP_HEIGHT - 40.0)));
        if self.is_classic() {
            let dirty = self.singer.as_ref().is_some_and(|s| s.oto_dirty());
            let oto_buttons = div()
                .absolute()
                .left(px(right_left))
                .top(px(TOP_HEIGHT - CONTROL_HEIGHT))
                .flex()
                .gap(px(BUTTON_SPACING))
                .child(button("oto-reset", look.get("singers.editoto.reset"), dirty, &look, Box::new(cx.listener(|this, _, _, cx| this.refresh_singer(cx)))))
                .child(button(
                    "oto-save",
                    look.get("singers.editoto.save"),
                    dirty,
                    &look,
                    Box::new(cx.listener(|this, _, window, cx| this.save_otos(window, cx))),
                ))
                .child(button(
                    "oto-vlabeler",
                    look.get("singers.editoto.editinvlabeler"),
                    true,
                    &look,
                    Box::new(cx.listener(|this, _, window, cx| this.open_in_vlabeler(None, window, cx))),
                ));
            top = top.child(oto_buttons);
        }
        let edit_subbanks = div()
            .absolute()
            .left(px(right_left))
            .w(px(right_width - 10.0))
            .top(px(TOP_HEIGHT - CONTROL_HEIGHT))
            .flex()
            .justify_end()
            .child(button(
                "edit-subbanks",
                look.get("singers.subbanks.edit"),
                has_singer,
                &look,
                Box::new(cx.listener(|this, _, window, cx| this.edit_subbanks(window, cx))),
            ));
        top.child(edit_subbanks)
    }

    fn gear_button(&self, enabled: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let (background, foreground) = if enabled {
            (look.button_background(), theme.foreground)
        } else {
            (theme.palette.background_disabled, theme.foreground_disabled)
        };
        let icon_size = 24.0 * 0.67;
        let mut gear = div()
            .id("singer-menu")
            .relative()
            .flex_none()
            .w(px(GEAR_BUTTON_WIDTH))
            .h(px(CONTROL_HEIGHT))
            .bg(background)
            .child(
                svg()
                    .path(icons::GEAR.path())
                    .absolute()
                    .left(px(11.0 - 11.0 * 0.67 - 1.0))
                    .top(px(10.0 - 11.0 * 0.67 - 1.0))
                    .size(px(icon_size))
                    .text_color(foreground),
            )
            .child(super::widgets::bounds_probe(self.gear_probe.clone()));
        if enabled {
            let hover = theme.button_background_pointer_over;
            gear = gear.hover(move |style| style.bg(hover)).on_click(cx.listener(|this, _, _, cx| {
                let origin = this.gear_probe.get().map_or(point(px(0.0), px(0.0)), |b| b.bottom_left());
                this.popup = Some(Popup::SingerMenu { origin, highlighted: None });
                cx.notify();
            }));
        }
        gear
    }

    fn subbank_grid(&mut self, window: &Window) -> gpui::Div {
        let look = self.look;
        let headers: Vec<&str> = SUBBANK_HEADERS.iter().map(|key| look.get(key)).collect();
        let rows: Vec<Vec<String>> = self.subbanks.iter().map(|s| subbank_cells(s)).collect();
        let widths = self.subbank_widths.get_or_insert_with(|| data_grid::auto_widths(window, &look, &headers, &rows)).clone();
        let mut grid = div()
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(data_grid::border_color(&look))
            .child(data_grid::header_row(&headers, &widths, &look))
            .child(data_grid::header_separator(&look));
        let mut body = div().id("subbank-rows").size_full().overflow_y_scroll().track_scroll(&self.subbank_scroll).flex().flex_col();
        for row in rows {
            body = body.child(data_grid::cells(row, &widths, data_grid::DEFAULT_ROW_HEIGHT, &look));
        }
        let body = div().relative().flex_1().min_h_0().child(body).child(super::widgets::scroll_indicator(self.subbank_scroll.clone()));
        grid = grid.child(body);
        grid
    }

    fn render_tabs(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let mut tabs = vec![(Tab::Oto, look.get("singers.oto").to_string())];
        let yaml_header = |editor: &YamlEditor| if editor.is_dirty() { format!("{} *", editor.file_name()) } else { editor.file_name() };
        if self.has_character_yaml {
            tabs.push((Tab::CharacterYaml, yaml_header(&self.yaml[0])));
        }
        if self.has_ds_config {
            tabs.push((Tab::DsConfig, yaml_header(&self.yaml[1])));
        }
        let mut strip = div().flex_none().flex().h(px(TAB_HEIGHT));
        for (tab, header) in tabs {
            let selected = self.tab == tab;
            let foreground = if selected { theme.foreground } else { crate::theme::with_opacity(theme.foreground, 0.6) };
            let mut item = div()
                .id(SharedString::from(format!("tab-{tab:?}")))
                .relative()
                .flex_none()
                .h_full()
                .px(px(TAB_PADDING_X))
                .child(row_label(header, TAB_FONT_SIZE, foreground, TAB_HEIGHT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }));
            if selected {
                item = item.child(div().absolute().left(px(TAB_PADDING_X)).right(px(TAB_PADDING_X)).bottom(px(0.0)).h(px(2.0)).bg(theme.accent1));
            }
            strip = strip.child(item);
        }
        let content = match self.tab {
            Tab::Oto => self.render_oto_tab(window, cx).into_any_element(),
            Tab::CharacterYaml => self.render_yaml(0, window, cx).into_any_element(),
            Tab::DsConfig => self.render_yaml(1, window, cx).into_any_element(),
        };
        div().flex_1().min_h_0().mx(px(10.0)).mb(px(10.0)).flex().flex_col().child(strip).child(content)
    }

    fn render_yaml(&self, index: usize, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let editor = &self.yaml[index];
        let mut code = editor
            .render_code(window, &look)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.popup = None;
                    this.commit_oto_edit(cx);
                    this.blur_inputs();
                    this.input = Some(Input::Yaml(index));
                    this.yaml[index].click(event.position, event.modifiers.shift, window);
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                if event.pressed_button == Some(MouseButton::Left) && this.input == Some(Input::Yaml(index)) {
                    this.yaml[index].click(event.position, true, window);
                    cx.notify();
                }
            }));
        if self.input == Some(Input::Yaml(index)) {
            let entity = cx.entity();
            let focus = self.focus.clone();
            code = code.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
            code = code.children(editor.render_completion(window, &look, |row| {
                Box::new(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.yaml[index].click_suggestion(row, event.click_count >= 2);
                    cx.notify();
                }))
            }));
        }

        let revert: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.yaml[index].revert();
            cx.notify();
        }));
        let save: ClickHandler = Box::new(cx.listener(move |this, _, window, cx| {
            this.save_yaml(index, window, cx);
            cx.notify();
        }));
        let status = div()
            .flex_1()
            .min_w_0()
            .h(px(CONTROL_HEIGHT))
            .flex()
            .items_center()
            .overflow_hidden()
            .child(label(editor.status_text(&look), FONT_SIZE, look.theme.foreground));
        let buttons = div()
            .flex_none()
            .flex()
            .child(div().mx(px(4.0)).child(button(format!("yaml-revert-{index}"), look.get("yamleditor.revert"), editor.is_dirty(), &look, revert).min_w(px(yaml_editor::BUTTON_MIN_WIDTH))))
            .child(div().ml(px(4.0)).child(button(format!("yaml-save-{index}"), look.get("yamleditor.save"), editor.can_save(), &look, save).min_w(px(yaml_editor::BUTTON_MIN_WIDTH))));

        div()
            .flex_1()
            .min_h_0()
            .mt(px(TAB_CONTENT_GAP))
            .flex()
            .flex_col()
            .child(code)
            .children(editor.render_problems(&look, |problem| {
                Box::new(cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    this.blur_inputs();
                    this.input = Some(Input::Yaml(index));
                    this.yaml[index].select_problem(problem);
                    cx.notify();
                }))
            }))
            .child(div().flex_none().mt(px(6.0)).flex().items_center().child(status).child(buttons))
    }

    fn render_oto_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let headers: Vec<&str> = OTO_HEADERS.iter().map(|key| look.get(key)).collect();
        if self.oto_widths.is_none() {
            let rows: Vec<Vec<String>> = self.displayed.iter().take(60).map(|o| oto_cells(o)).collect();
            self.oto_widths = Some(data_grid::auto_widths(window, &look, &headers, &rows));
        }
        let widths = self.oto_widths.clone().unwrap_or_default();
        let selected_background = data_grid::selected_background(&look, true);
        let selected_hover = data_grid::selected_hover_background(&look);
        let hover = data_grid::hover_background(&look);
        let row_widths = widths.clone();
        let list = gpui::uniform_list(
            "oto-rows",
            self.displayed.len(),
            cx.processor(move |this, range: Range<usize>, window, cx| {
                range
                    .map(|index| {
                        let oto = this.displayed[index].clone();
                        let row = div()
                            .id(("oto-row", index))
                            .child(this.oto_row_cells(index, oto_cells(&oto), &row_widths, window, cx))
                            .on_mouse_down(
                                MouseButton::Right,
                                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                                    if !this.is_classic() {
                                        return;
                                    }
                                    if this.selected_rows.contains(&index) {
                                        this.selected = Some(index);
                                        this.draw_selected_oto(cx);
                                    } else {
                                        this.select_oto(index, cx);
                                    }
                                    this.popup = Some(Popup::OtoMenu { origin: event.position, highlighted: None });
                                    cx.notify();
                                }),
                            );
                        let selected = this.selected_rows.contains(&index);
                        let row = if selected { row.bg(selected_background) } else { row };
                        // An open popup's light-dismiss overlay keeps the pointer off the rows.
                        if this.popup.is_some() {
                            row
                        } else if selected {
                            row.hover(move |style| style.bg(selected_hover))
                        } else {
                            row.hover(move |style| style.bg(hover))
                        }
                    })
                    .collect()
            }),
        )
        .with_horizontal_sizing_behavior(gpui::ListHorizontalSizingBehavior::Unconstrained)
        .track_scroll(self.oto_scroll.clone())
        .flex_1();
        let rows_scroll = self.oto_scroll.0.borrow().base_handle.clone();
        // The header scrolls with the rows, from the offset of the last frame.
        let header = div().overflow_hidden().child(data_grid::header_row(&headers, &widths, &look).ml(rows_scroll.offset().x));
        let grid = div()
            .relative()
            .flex_1()
            .min_h(px(120.0))
            .flex()
            .flex_col()
            .overflow_hidden()
            .border_1()
            .border_color(data_grid::border_color(&look))
            .child(super::widgets::bounds_probe(self.oto_grid_probe.clone()))
            .child(header)
            .child(data_grid::header_separator(&look))
            .child(list)
            .child(
                div()
                    .absolute()
                    .top(px(data_grid::HEADER_HEIGHT))
                    .left_0()
                    .right_0()
                    .bottom_0()
                    .child(super::widgets::scroll_indicator(rows_scroll.clone()))
                    .child(super::widgets::horizontal_scroll_indicator(rows_scroll)),
            );

        div()
            .flex_1()
            .min_h_0()
            .pt(px(TAB_CONTENT_GAP))
            .flex()
            .flex_col()
            .child(grid)
            .child(div().flex_none().h(px(SPLITTER)))
            .child(self.render_plot(cx))
            .child(div().flex_none().h(px(SPLITTER)))
            .child(self.hint_row(&[("Q", "singers.otoview.selectprev"), ("E", "singers.otoview.selectnext"), ("F", "singers.otoview.showall"), ("W", "singers.otoview.zoomin"), ("S", "singers.otoview.zoomout"), ("A", "singers.otoview.moveleft"), ("D", "singers.otoview.moveright")]).relative().child(self.plot_buttons(cx)))
            .child(div().flex_none().h(px(4.0)))
            .child(self.hint_row(&[("1", "oto.edit.offset"), ("2", "oto.edit.overlap"), ("3", "oto.edit.preutter"), ("4", "oto.edit.consonant"), ("5", "oto.edit.cutoff")]))
    }

    fn oto_row_cells(&self, row: usize, texts: Vec<String>, widths: &[f32], window: &Window, cx: &mut Context<Self>) -> Div {
        let look = self.look;
        let grid_has_focus = self.oto_grid_focused && self.popup.is_none() && self.input.is_none();
        let mut cells = div().flex().h(px(OTO_ROW_HEIGHT));
        for (column, (text, width)) in texts.into_iter().zip(widths).enumerate() {
            let mut cell = div()
                .relative()
                .flex_none()
                .w(px(*width))
                .h(px(OTO_ROW_HEIGHT))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.popup = None;
                        this.oto_grid_focused = true;
                        if this.input.is_some_and(|input| !matches!(input, Input::OtoCell)) {
                            this.blur_inputs();
                        }
                        if event.modifiers.control || event.modifiers.shift {
                            this.commit_oto_edit(cx);
                            this.oto_column = Some(column);
                            this.extend_oto_selection(row, event.modifiers, cx);
                            return;
                        }
                        let left = this.oto_cell_left(column);
                        this.click_oto_cell(row, column, f32::from(event.position.x) - left, window, cx);
                        cx.notify();
                    }),
                );
            let is_editing = self.oto_edit == Some((row, column));
            cell = if is_editing {
                let entity = cx.entity();
                let focus = self.focus.clone();
                cell.child(self.oto_cell_box.render(window, &look).w_full()).child(
                    canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                        .absolute()
                        .size_full(),
                )
            } else {
                cell.child(data_grid::cell(text, *width, OTO_ROW_HEIGHT, &look))
            };
            if !is_editing && grid_has_focus && self.selected == Some(row) && self.oto_column == Some(column) {
                cell = cell.child(data_grid::current_cell_border(&look));
            }
            cells = cells.child(cell);
        }
        cells
    }

    fn render_plot(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        div()
            .id("oto-plot")
            .flex_none()
            .h(px(PLOT_HEIGHT))
            .w_full()
            .child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, window, cx| {
                        let _ = entity.update(cx, |this, cx| this.plot.paint(bounds, window, cx));
                    },
                )
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, _, cx| {
                    let x = this.plot_x(event.position);
                    this.plot.pointer_down(x);
                    cx.notify();
                }),
            )
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _: &MouseUpEvent, _, _| this.plot.pointer_up()),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                let x = this.plot_x(event.position);
                if this.plot.pointer_move(x, event.pressed_button == Some(MouseButton::Left)) {
                    cx.notify();
                }
            }))
            .on_scroll_wheel(cx.listener(|this, event: &ScrollWheelEvent, window, cx| {
                let x = this.plot_x(event.position);
                let delta_y = f32::from(event.delta.pixel_delta(window.line_height()).y);
                this.plot.wheel(x, delta_y);
                cx.notify();
            }))
    }

    fn plot_x(&self, position: Point<Pixels>) -> f32 {
        let left = self.plot.bounds.borrow().map_or(0.0, |b| f32::from(b.origin.x));
        f32::from(position.x) - left
    }

    fn hint_row(&self, hints: &[(&'static str, &'static str)]) -> gpui::Div {
        let look = self.look;
        let theme = look.theme;
        let key_border = crate::theme::with_opacity(theme.foreground, 0.6);
        let mut row = div().flex_none().h(px(HINT_ROW_HEIGHT)).flex().gap(px(3.0));
        for (key, text_key) in hints {
            row = row
                .child(div().flex_none().h(px(HINT_ROW_HEIGHT)).px(px(2.0)).border_1().border_color(key_border).rounded(px(4.0)).child(label(*key, FONT_SIZE, theme.foreground)))
                .child(div().flex_none().mt(px(1.0)).mr(px(6.0)).child(label(look.get(text_key), FONT_SIZE, theme.foreground)));
        }
        row
    }

    fn plot_buttons(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let border = crate::theme::with_opacity(theme.foreground, 0.6);
        let hover = theme.button_background_pointer_over;
        let play = div()
            .id("play-selected")
            .flex_none()
            .h(px(HINT_ROW_HEIGHT))
            .px(px(8.0))
            .border_1()
            .border_color(border)
            .rounded(px(4.0))
            .flex()
            .items_center()
            .hover(move |style| style.bg(hover))
            .child(svg().path(icons::PLAY_FILE.path()).w(px(7.0 * 0.95)).h(px(13.0 * 0.95)).text_color(theme.foreground))
            .child(div().ml(px(6.0)).child(label(look.get("singers.playselectedfile"), FONT_SIZE, theme.foreground)))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(oto) = this.selected.and_then(|i| this.displayed.get(i)) {
                    (this.play_file)(oto.file.clone(), cx);
                }
            }));
        let zoom_in_mel = self.plot.zoom_in_mel();
        let mut zoom = div()
            .id("zoom-in-mel")
            .flex_none()
            .h(px(HINT_ROW_HEIGHT))
            .w(px(30.0))
            .border_1()
            .border_color(border)
            .rounded(px(4.0))
            .flex()
            .items_center()
            .justify_center()
            .hover(move |style| style.bg(hover))
            .child(svg().path(icons::MAGNIFY.path()).size(px(18.0)).text_color(if zoom_in_mel { gpui::white() } else { theme.foreground.into() }))
            .on_click(cx.listener(|this, _, _, cx| {
                let zoom_in_mel = !this.plot.zoom_in_mel();
                this.plot.set_zoom_in_mel(zoom_in_mel);
                cx.notify();
            }));
        if zoom_in_mel {
            zoom = zoom.bg(theme.accent1);
        }
        div().absolute().right(px(0.0)).top(px(0.0)).flex().gap(px(3.0)).child(play).child(zoom)
    }

    fn singer_menu_entries(&self) -> Vec<(MenuEntry, Option<SingerMenuItem>)> {
        let look = self.look;
        let Some(singer) = &self.singer else {
            return Vec::new();
        };
        let item = |key: &'static str| MenuItem::new(look.get(key).to_string());
        let checked_item = |header: String, checked: bool| {
            let mut item = MenuItem::new(header);
            item.checked = Some(checked);
            MenuEntry::Item(item)
        };
        let encoding_name = singer.text_file_encoding().encoding().name();
        let encodings = ENCODINGS.iter().map(|(_, name, rs_name)| checked_item(name.to_string(), *rs_name == encoding_name)).collect();
        let type_name = singer.singer_type().name();
        let types = SINGER_TYPES.iter().map(|t| checked_item(t.to_string(), *t == type_name)).collect();
        let default_phonemizer = singer.default_phonemizer();
        let phonemizers = all_factories().iter().map(|f| checked_item(f.to_string(), f.id == default_phonemizer)).collect();
        let mut website = item("singers.visitwebsite");
        website.enabled = !singer.web().is_empty();
        let mut entries = vec![
            (MenuEntry::Item(website), Some(SingerMenuItem::VisitWebsite)),
            (MenuEntry::Item(item("singers.setimage")), Some(SingerMenuItem::SetImage)),
            (MenuEntry::Item(item("singers.setportrait")), Some(SingerMenuItem::SetPortrait)),
            (MenuEntry::Item(item("tracks.searchterms.edit")), Some(SingerMenuItem::EditSearchTerms)),
            (MenuEntry::Item(item("singers.setencoding").children(encodings)), Some(SingerMenuItem::SetEncoding)),
            (MenuEntry::Item(item("singers.setsingertype").children(types)), Some(SingerMenuItem::SetSingerType)),
            (MenuEntry::Item(item("singers.setdefaultphonemizer").children(phonemizers)), Some(SingerMenuItem::SetDefaultPhonemizer)),
        ];
        if self.is_classic() {
            let mut use_filename = item("singers.usefilename");
            use_filename.checked = Some(self.classic_singer().and_then(|c| c.use_filename_as_alias()).unwrap_or(false));
            entries.push((MenuEntry::Item(use_filename), Some(SingerMenuItem::UseFilenameAsAlias)));
        }
        entries.push((MenuEntry::Item(item("singers.publish")), Some(SingerMenuItem::Publish)));
        if self.is_classic() {
            entries.push((MenuEntry::Item(item("singers.merge")), Some(SingerMenuItem::Merge)));
        }
        entries.push((MenuEntry::Item(item("singers.errorreport")), Some(SingerMenuItem::ErrorReport)));
        entries.push((MenuEntry::Item(item("singers.refresh")), Some(SingerMenuItem::Refresh)));
        entries
    }

    fn oto_menu_entries(&self) -> Vec<(MenuEntry, OtoMenuItem)> {
        let look = self.look;
        let item = |key: &'static str| MenuEntry::Item(MenuItem::new(look.get(key).to_string()));
        let methods = FrqMethod::MENU.into_iter().map(|(name, _)| MenuEntry::Item(MenuItem::new(name))).collect();
        vec![
            (item("singers.editoto.gotosource"), OtoMenuItem::GotoSource),
            (item("singers.editoto.editinvlabeler"), OtoMenuItem::EditInVLabeler),
            (item("singers.editoto.editinsetparam"), OtoMenuItem::EditInSetParam),
            (MenuEntry::Item(MenuItem::new(look.get("singers.editoto.regenfrq").to_string()).children(methods)), OtoMenuItem::RegenFrq),
        ]
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if !matches!(self.popup, Some(Popup::Singers)) {
            return None;
        }
        let bounds = self.combo_probe.get()?;
        let query = self.singer_search.text.clone();
        let visible: Vec<usize> = (0..self.singers.len()).filter(|&i| matches_search(&self.singers[i], &query)).collect();
        let items: Vec<SharedString> = visible.iter().map(|&i| display_name(&self.singers[i]).into()).collect();
        let selected_id = self.singer.as_ref().map(|s| s.id());
        let selected = visible.iter().position(|&i| Some(self.singers[i].id()) == selected_id);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, window, cx| {
            let Some(&singer_index) = visible.get(index) else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                this.popup = None;
                if let Some(singer) = this.singers.get(singer_index).cloned() {
                    this.select_singer(singer, window, cx);
                }
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.popup = None);
        Some(drop_down::combo_list(window, bounds, items, selected, DROP_DOWN_MAX_HEIGHT, self.look, on_select, on_dismiss))
    }

    fn render_popup(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let look = self.look;
        let style = PopupStyle { theme: look.theme, family: look.family };
        match self.popup.as_ref()? {
            Popup::Singers => None,
            Popup::SingerMenu { origin, highlighted } => {
                let (origin, highlighted) = (*origin, *highlighted);
                let (entries, items): (Vec<MenuEntry>, Vec<Option<SingerMenuItem>>) = self.singer_menu_entries().into_iter().unzip();
                Some(self.menu_with_submenu(window, cx, entries, highlighted, origin, &style, move |this, index, sub_index, window, cx| {
                    if let Some(Some(item)) = items.get(index) {
                        this.on_singer_menu(*item, sub_index, window, cx);
                    }
                }))
            }
            Popup::OtoMenu { origin, highlighted } => {
                let (origin, highlighted) = (*origin, *highlighted);
                let (entries, items): (Vec<MenuEntry>, Vec<OtoMenuItem>) = self.oto_menu_entries().into_iter().unzip();
                Some(self.menu_with_submenu(window, cx, entries, highlighted, origin, &style, move |this, index, sub_index, window, cx| {
                    if let Some(item) = items.get(index) {
                        this.on_oto_menu(*item, sub_index, window, cx);
                    }
                }))
            }
        }
    }

    /// A context menu whose highlighted item shows its submenu to the right.
    #[allow(clippy::too_many_arguments)]
    fn menu_with_submenu(
        &self,
        window: &mut Window,
        cx: &mut Context<Self>,
        entries: Vec<MenuEntry>,
        highlighted: Option<usize>,
        origin: Point<Pixels>,
        style: &PopupStyle,
        on_choose: impl Fn(&mut Self, usize, Option<usize>, &mut Window, &mut Context<Self>) + 'static,
    ) -> gpui::AnyElement {
        let on_choose = Rc::new(on_choose);
        let layout = popup_layout(window, &entries, style.family, PopupKind::Context);
        let set_highlight = |this: &mut Self, index: usize, _: &mut Window, cx: &mut Context<Self>| {
            if let Some(Popup::SingerMenu { highlighted, .. } | Popup::OtoMenu { highlighted, .. }) = &mut this.popup {
                if *highlighted != Some(index) {
                    *highlighted = Some(index);
                    cx.notify();
                }
            }
        };
        let choose = on_choose.clone();
        let click_entries = entries.clone();
        let menu = render_popup(
            &entries,
            &layout,
            style,
            highlighted,
            set_highlight,
            move |this: &mut Self, index, window, cx| {
                let has_children = matches!(click_entries.get(index), Some(MenuEntry::Item(item)) if item.has_sub_menu());
                let enabled = matches!(click_entries.get(index), Some(MenuEntry::Item(item)) if item.enabled);
                if has_children || !enabled {
                    return;
                }
                this.popup = None;
                choose(this, index, None, window, cx);
                cx.notify();
            },
            cx,
        );
        let mut container = div().absolute().left(origin.x).top(origin.y).flex().items_start().child(menu);
        if let Some(index) = highlighted {
            if let Some(MenuEntry::Item(item)) = entries.get(index).filter(|e| matches!(e, MenuEntry::Item(i) if i.has_sub_menu())) {
                let children = item.children.clone();
                let sub_layout = popup_layout(window, &children, style.family, PopupKind::Context);
                let top: f32 = 1.0 + index as f32 * crate::views::menus::ITEM_HEIGHT;
                let choose = on_choose.clone();
                let submenu = render_popup(
                    &children,
                    &sub_layout,
                    style,
                    None,
                    |_: &mut Self, _, _, _| {},
                    move |this: &mut Self, sub_index, window, cx| {
                        this.popup = None;
                        choose(this, index, Some(sub_index), window, cx);
                        cx.notify();
                    },
                    cx,
                );
                container = container.child(div().mt(px(top)).child(submenu));
            }
        }
        deferred(container).into_any_element()
    }
}

impl Render for SingersDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let width = f32::from(window.viewport_size().width);
        let left_width = ((width - SPLITTER) / 2.0).max(LEFT_MIN_WIDTH);
        let right_width = (width - SPLITTER - left_width).max(RIGHT_MIN_WIDTH);
        let top = self.render_top(left_width, right_width, window, cx);
        let tabs = self.render_tabs(window, cx);
        let popup = self.render_popup(window, cx);
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    this.commit_oto_edit(cx);
                    this.blur_inputs();
                    if this.popup.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .child(top)
            .child(div().flex_none().h(px(SPLITTER)))
            .child(tabs)
            .children(popup)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn oto(offset: f64, consonant: f64, cutoff: f64, preutter: f64, overlap: f64) -> UOto {
        UOto { offset, consonant, cutoff, preutter, overlap, ..Default::default() }
    }

    #[test]
    fn moving_the_offset_keeps_the_other_marks_in_place() {
        let mut edited = oto(100.0, 50.0, -200.0, 40.0, 20.0);

        set_timing(&mut edited, "1", 120.0, 1000.0);

        assert_eq!((edited.offset, edited.consonant, edited.cutoff, edited.preutter, edited.overlap), (120.0, 30.0, -180.0, 20.0, 0.0));
    }

    #[test]
    fn a_cutoff_before_the_consonant_is_pushed_one_millisecond_past_it() {
        let mut edited = oto(100.0, 50.0, -200.0, 40.0, 20.0);

        set_timing(&mut edited, "5", 120.0, 1000.0);

        assert_eq!(edited.cutoff, -51.0);
    }

    #[test]
    fn a_cutoff_before_the_offset_is_ignored() {
        let mut edited = oto(100.0, 50.0, -200.0, 40.0, 20.0);

        assert!(set_timing(&mut edited, "5", 50.0, 1000.0).is_none());
        assert_eq!(edited.cutoff, -200.0);
    }

    #[test]
    fn search_terms_split_on_ascii_and_cjk_separators_without_duplicates() {
        assert_eq!(split_search_terms("teto, テト，重音、teto; kasane；"), vec!["teto", "テト", "重音", "kasane"]);
    }

    #[test]
    fn search_ignores_case_width_and_kana_type() {
        assert_eq!(fold_for_search("ＴＥＴＯ"), "teto");
        assert_eq!(fold_for_search("テト"), fold_for_search("てと"));
    }

    #[test]
    fn whole_numbers_print_without_a_decimal_point() {
        assert_eq!(format_number(120.0), "120");
        assert_eq!(format_number(-12.5), "-12.5");
    }
}
