//! The main menu of MainWindow.axaml and the Fluent menu look of Styles.axaml:
//! 24 px items with 8,2 padding, a 1 px border and no padding around the items,
//! input gestures and submenu chevrons in shared columns.

use gpui::{
    div, prelude::*, px, svg, AnyElement, Context, Hsla, MouseButton, MouseDownEvent, MouseMoveEvent,
    SharedString, Window,
};
use openutau_core::api;
use openutau_core::ustx::{PartId, UPart, UProject, UTrack};
use openutau_render::renderers;

use crate::i18n::Strings;
use crate::icons;
use crate::theme::{font_size, hsla, kerned_font, line_height, Theme, UiFont};
use crate::window_layout::WindowLayout;

pub const MENU_HEIGHT: f32 = 24.0;
pub const ITEM_HEIGHT: f32 = 24.0;
pub const ITEM_PADDING_X: f32 = 8.0;
pub const SEPARATOR_HEIGHT: f32 = 1.0;
const SEPARATOR_ROW_LINE_TOP: f32 = 12.0;
const GESTURE_MARGIN: f32 = 24.0;
/// Measured on the original: the chevron column, from the gesture's right edge to the
/// item's right padding.
const CHEVRON_COLUMN: f32 = 21.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MenuCommand {
    New,
    Open,
    /// The index into `Preferences.RecentFiles`.
    OpenRecent(usize),
    /// The index into the templates listed when the menu opened.
    OpenTemplate(usize),
    /// `OnMenuOpenProjectLocation`, which "Open Export Location" also runs.
    OpenProjectLocation,
    Save,
    SaveAs,
    ImportTracks,
    ImportAudio,
    ExportUst,
    ExportUstTo,
    ExportMidi,
    ExportDs,
    Undo,
    Redo,
    FullScreen,
    Layout(WindowLayout),
    ExportWav,
    ExportWavTo,
    ExportMixdown,
    ExportWavRangeTo,
    ExportMixdownRange,
    ClearCache,
    Wiki,
    CheckUpdate,
    PhoneticAssistant,
    InstallWavtoolResampler,
    ReportIssue,
    LogsLocation,
    Preferences,
    Singers,
    Packages,
    DawIntegration,
    DeveloperWindow,
    InstallSinger,
    Expressions,
    SaveTemplate,
    RemapTimeAxis,
    TimelineAddTimeSig(i32),
    TimelineDelTimeSig(i32),
    TimelineAddTempo(i32),
    TimelineDelTempo(i32),
    /// `PartDeleteCommand`: deletes the selected parts.
    PartDelete,
    PartRename(PartId),
    PartGotoFile(PartId),
    PartReplaceAudio(PartId),
    PartTranscribe(PartId),
    PartMerge(PartId),
    PartSplit(PartId),
    /// The voice part, then the wave part whose pitch it takes.
    PartApplyPitch(PartId, PartId),
    Track(usize, TrackAction),
    /// A track and an index into `api::all_factories()`.
    TrackPhonemizer(usize, usize),
    /// A track and an index into `renderers::supported_renderers` of its singer's type.
    TrackRenderer(usize, usize),
    /// An index into the open singer flyout's visible tiles.
    SingerTile(SingerTileAction, usize),
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SingerTileAction {
    OpenLocation,
    EditSearchTerms,
    RemoveFromRecent,
}

/// `SingerFlyout.TileContextRequested`, for a singer that is installed.
pub fn singer_tile_menu(strings: &Strings, index: usize, is_recent: bool) -> Vec<MenuEntry> {
    let action = |key: &'static str, action: SingerTileAction| item(strings, key).command(MenuCommand::SingerTile(action, index));
    let mut items = vec![
        action("tracks.openlocation", SingerTileAction::OpenLocation),
        action("tracks.searchterms.edit", SingerTileAction::EditSearchTerms),
    ];
    if is_recent {
        items.push(action("tracks.removefromrecent", SingerTileAction::RemoveFromRecent));
    }
    entries(items)
}

/// `TrackHeaderViewModel.RefreshPhonemizers`: the singer's default, the recent ones by tag, then
/// every phonemizer under "More ..." grouped by language.
pub fn phonemizer_menu(strings: &Strings, track: &UTrack, recent_ids: &[String]) -> Vec<MenuEntry> {
    let factories = api::all_factories();
    let select = |factory: &api::PhonemizerFactory, header: String| {
        let index = factories.iter().position(|f| f.id == factory.id).unwrap_or_default();
        MenuEntry::Item(MenuItem::new(header).command(MenuCommand::TrackPhonemizer(track.track_no, index)))
    };
    let mut items = Vec::new();
    if let Some(singer) = track.singer_ref.as_ref().filter(|s| s.found()) {
        if let Some(factory) = api::find_factory(&singer.default_phonemizer()) {
            items.push(select(&factory, format!("{}{factory}", strings.get("tracks.singerdefault"))));
        }
    }
    let mut recent: Vec<api::PhonemizerFactory> = recent_ids.iter().filter_map(|id| api::find_factory(id)).collect();
    recent.sort_by(|a, b| api::tag_order(&a.tag, &b.tag));
    items.extend(recent.iter().map(|factory| select(factory, factory.to_string())));

    let mut languages: Vec<&str> = factories.iter().map(|f| f.language.as_str()).collect();
    languages.sort_by(|a, b| api::tag_order(a, b));
    languages.dedup();
    let groups = languages
        .into_iter()
        .map(|language| {
            let members = factories.iter().filter(|f| f.language == language).map(|f| select(f, f.to_string())).collect();
            MenuEntry::Item(MenuItem::new(phonemizer_group_header(strings, language)).children(members))
        })
        .collect();
    items.push(MenuEntry::Item(MenuItem::new(format!("{} ...", strings.get("tracks.more"))).children(groups)));
    items
}

/// `GetPhonemizerGroupHeader`: phonemizers without a language are "General".
fn phonemizer_group_header(strings: &Strings, language: &str) -> String {
    if language.is_empty() {
        return "General".into();
    }
    match strings.try_get(&format!("languages.{}", language.to_lowercase())) {
        Some(name) => format!("{language}: {name}"),
        None => language.to_string(),
    }
}

/// `TrackHeaderViewModel.RefreshRenderers`: empty without a found singer, and the button then
/// opens nothing.
pub fn renderer_menu(track: &UTrack) -> Vec<MenuEntry> {
    let Some(singer) = track.singer_ref.as_ref().filter(|s| s.found()) else {
        return Vec::new();
    };
    renderers::supported_renderers(singer.singer_type())
        .iter()
        .enumerate()
        .map(|(index, name)| MenuEntry::Item(MenuItem::new(*name).command(MenuCommand::TrackRenderer(track.track_no, index))))
        .collect()
}

/// The context menus of a track header and of its mute and solo buttons.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TrackAction {
    Remove,
    MoveUp,
    MoveDown,
    Rename,
    Duplicate,
    DuplicateSettings,
    ToggleMute,
    MuteOnly,
    MuteAllOthers,
    UnmuteAll,
    SoloOnly,
    SoloAdditionally,
    UnsoloAll,
    TrackColor,
    VoiceColorRemapping,
    MixFx,
}

/// The `ContextMenu` of TrackHeader.axaml.
pub fn track_context_menu(strings: &Strings, track_no: usize) -> Vec<MenuEntry> {
    let action = |key: &'static str, action: TrackAction| MenuEntry::Item(item(strings, key).command(MenuCommand::Track(track_no, action)));
    vec![
        action("tracks.remove", TrackAction::Remove),
        action("tracks.moveup", TrackAction::MoveUp),
        action("tracks.movedown", TrackAction::MoveDown),
        action("tracks.rename", TrackAction::Rename),
        action("tracks.trackcolor", TrackAction::TrackColor),
        action("tracks.duplicate", TrackAction::Duplicate),
        action("tracks.duplicatesettings", TrackAction::DuplicateSettings),
        action("dialogs.voicecolorremapping", TrackAction::VoiceColorRemapping),
        MenuEntry::Separator,
        action("tracks.mixfx", TrackAction::MixFx),
    ]
}

/// The `ContextMenu` of the mute button.
pub fn mute_context_menu(strings: &Strings, track_no: usize) -> Vec<MenuEntry> {
    let action = |key: &'static str, action: TrackAction| item(strings, key).command(MenuCommand::Track(track_no, action));
    entries([
        action("tracks.mute", TrackAction::ToggleMute),
        action("tracks.mute.only", TrackAction::MuteOnly),
        action("tracks.mute.allothers", TrackAction::MuteAllOthers),
        action("tracks.mute.unmuteall", TrackAction::UnmuteAll),
    ])
}

/// The `ContextMenu` of the solo button.
pub fn solo_context_menu(strings: &Strings, track_no: usize) -> Vec<MenuEntry> {
    let action = |key: &'static str, action: TrackAction| item(strings, key).command(MenuCommand::Track(track_no, action));
    entries([
        action("tracks.solo.only", TrackAction::SoloOnly),
        action("tracks.solo.add", TrackAction::SoloAdditionally),
        action("tracks.solo.unsoloall", TrackAction::UnsoloAll),
    ])
}

#[derive(Clone)]
pub enum MenuEntry {
    Item(MenuItem),
    /// `<Separator/>`, or `Header="-"` with `Height="1"`.
    Separator,
    /// `Header="-"` in a menu whose item style binds no `Height`: measured on the original,
    /// the item keeps its full height and draws the line across its middle.
    SeparatorRow,
}

impl MenuEntry {
    pub fn height(&self) -> f32 {
        match self {
            MenuEntry::Item(_) | MenuEntry::SeparatorRow => ITEM_HEIGHT,
            MenuEntry::Separator => SEPARATOR_HEIGHT,
        }
    }
}

#[derive(Clone)]
pub struct MenuItem {
    pub header: SharedString,
    pub gesture: Option<&'static str>,
    pub enabled: bool,
    pub children: Vec<MenuEntry>,
    pub command: MenuCommand,
    /// `MenuItemViewModel(isChecked)`: an icon slot, with the check mark when true.
    pub checked: Option<bool>,
    pub tooltip: Option<SharedString>,
}

impl MenuItem {
    pub fn new(header: impl Into<SharedString>) -> Self {
        MenuItem { header: header.into(), gesture: None, enabled: true, children: Vec::new(), command: MenuCommand::Other, checked: None, tooltip: None }
    }

    pub fn gesture(mut self, gesture: &'static str) -> Self {
        self.gesture = Some(gesture);
        self
    }

    fn command(mut self, command: MenuCommand) -> Self {
        self.command = command;
        self
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    pub fn children(mut self, children: Vec<MenuEntry>) -> Self {
        self.children = children;
        self
    }

    pub fn has_sub_menu(&self) -> bool {
        !self.children.is_empty()
    }
}

fn item(strings: &Strings, key: &'static str) -> MenuItem {
    MenuItem::new(strings.get(key).to_string())
}

fn entries(items: impl IntoIterator<Item = MenuItem>) -> Vec<MenuEntry> {
    items.into_iter().map(MenuEntry::Item).collect()
}

/// The top level of the `Menu` in PianoRoll.axaml.
pub fn piano_roll_menu(strings: &Strings) -> Vec<MenuItem> {
    ["menu.edit", "menu.view", "pianoroll.menu.batch", "pianoroll.menu.lyrics.edit", "pianoroll.menu.notedefaults"]
        .into_iter()
        .map(|key| item(strings, key))
        .collect()
}

pub struct MainMenuState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_text: String,
    pub redo_text: String,
    pub has_range_selection: bool,
    pub project_page: bool,
    pub recent_files: Vec<String>,
    /// Template paths relative to the templates folder.
    pub templates: Vec<String>,
    /// `RefreshCacheSize` measures it after the menu opens; until then the header shows alone.
    pub cache_size: Option<String>,
}

/// The `Menu` of MainWindow.axaml, item for item.
pub fn main_menu(strings: &Strings, state: &MainMenuState) -> Vec<MenuItem> {
    use MenuEntry::Separator;
    let s = strings;
    let file = item(s, "menu.file").enabled(state.project_page).children(vec![
        MenuEntry::Item(item(s, "menu.file.new").gesture("Ctrl+N").command(MenuCommand::New)),
        MenuEntry::Item(item(s, "menu.file.newfromtemplate").children(entries(
            state.templates.iter().enumerate().map(|(i, name)| MenuItem::new(name).command(MenuCommand::OpenTemplate(i))),
        ))),
        MenuEntry::Item(item(s, "menu.file.savetemplate").command(MenuCommand::SaveTemplate)),
        Separator,
        MenuEntry::Item(item(s, "menu.file.open").gesture("Ctrl+O").command(MenuCommand::Open)),
        MenuEntry::Item(item(s, "menu.file.openrecent").children(entries(
            state.recent_files.iter().enumerate().map(|(i, file)| MenuItem::new(file).command(MenuCommand::OpenRecent(i))),
        ))),
        MenuEntry::Item(item(s, "menu.file.openprojectlocation").command(MenuCommand::OpenProjectLocation)),
        Separator,
        MenuEntry::Item(item(s, "menu.file.save").gesture("Ctrl+S").command(MenuCommand::Save)),
        MenuEntry::Item(item(s, "menu.file.saveas").gesture("Ctrl+Shift+S").command(MenuCommand::SaveAs)),
        Separator,
        MenuEntry::Item(item(s, "menu.file.importtracks").command(MenuCommand::ImportTracks)),
        MenuEntry::Item(item(s, "menu.file.importaudio").command(MenuCommand::ImportAudio)),
        Separator,
        MenuEntry::Item(item(s, "menu.file.exportaudio").children(vec![
            MenuEntry::Item(item(s, "menu.file.exportwav").command(MenuCommand::ExportWav)),
            MenuEntry::Item(item(s, "menu.file.exportwavto").command(MenuCommand::ExportWavTo)),
            MenuEntry::Item(item(s, "menu.file.exportmixdown").command(MenuCommand::ExportMixdown)),
            Separator,
            MenuEntry::Item(
                item(s, "menu.file.exportwavrangeto").enabled(state.has_range_selection).command(MenuCommand::ExportWavRangeTo),
            ),
            MenuEntry::Item(
                item(s, "menu.file.exportmixdownrange").enabled(state.has_range_selection).command(MenuCommand::ExportMixdownRange),
            ),
        ])),
        MenuEntry::Item(item(s, "menu.file.exportproject").children(entries([
            item(s, "menu.file.exportust").command(MenuCommand::ExportUst),
            item(s, "menu.file.exportustto").command(MenuCommand::ExportUstTo),
            item(s, "menu.file.exportmidi").command(MenuCommand::ExportMidi),
            item(s, "menu.file.exportds").command(MenuCommand::ExportDs),
        ]))),
        MenuEntry::Item(item(s, "menu.file.openexportlocation").command(MenuCommand::OpenProjectLocation)),
    ]);
    let edit = item(s, "menu.edit").enabled(state.project_page).children(entries([
        MenuItem::new(state.undo_text.clone()).gesture("Ctrl+Z").enabled(state.can_undo).command(MenuCommand::Undo),
        MenuItem::new(state.redo_text.clone()).gesture("Ctrl+Y").enabled(state.can_redo).command(MenuCommand::Redo),
    ]));
    let project = item(s, "menu.project")
        .enabled(state.project_page)
        .children(entries([
            item(s, "menu.project.expressions").command(MenuCommand::Expressions),
            item(s, "menu.project.remaptimeaxis").command(MenuCommand::RemapTimeAxis),
        ]));
    let tools = item(s, "menu.tools").children(entries([
        item(s, "menu.tools.layout").children(entries([
            item(s, "menu.tools.layout.reset").command(MenuCommand::Layout(WindowLayout::Reset)),
            item(s, "menu.tools.layout.vsplit11").command(MenuCommand::Layout(WindowLayout::VSplit(2))),
            item(s, "menu.tools.layout.vsplit12").command(MenuCommand::Layout(WindowLayout::VSplit(3))),
            item(s, "menu.tools.layout.vsplit13").command(MenuCommand::Layout(WindowLayout::VSplit(4))),
            item(s, "menu.tools.layout.hsplit11").command(MenuCommand::Layout(WindowLayout::HSplit(2))),
            item(s, "menu.tools.layout.hsplit12").command(MenuCommand::Layout(WindowLayout::HSplit(3))),
            item(s, "menu.tools.layout.hsplit13").command(MenuCommand::Layout(WindowLayout::HSplit(4))),
        ])),
        item(s, "menu.tools.fullscreen").gesture("F11").command(MenuCommand::FullScreen),
        item(s, "menu.tools.dawintegration").command(MenuCommand::DawIntegration),
        clear_cache_item(s, state.cache_size.as_deref()),
        item(s, "menu.tools.debugwindow").command(MenuCommand::DeveloperWindow),
        item(s, "phoneticassistant.caption").command(MenuCommand::PhoneticAssistant),
        item(s, "menu.tools.singers").command(MenuCommand::Singers),
        item(s, "menu.tools.singer.install").command(MenuCommand::InstallSinger),
        item(s, "menu.tools.wavtoolresampler.install").command(MenuCommand::InstallWavtoolResampler),
        item(s, "menu.tools.packages").command(MenuCommand::Packages),
        item(s, "menu.tools.prefs").command(MenuCommand::Preferences),
    ]));
    let help = item(s, "menu.help").children(entries([
        item(s, "menu.help.wiki").command(MenuCommand::Wiki),
        item(s, "menu.help.checkupdate").command(MenuCommand::CheckUpdate),
        item(s, "menu.help.reportissue").command(MenuCommand::ReportIssue),
        item(s, "menu.help.logslocation").command(MenuCommand::LogsLocation),
    ]));
    vec![file, edit, project, tools, help]
}

fn clear_cache_item(strings: &Strings, cache_size: Option<&str>) -> MenuItem {
    let header = strings.get("menu.tools.clearcache");
    let header = match cache_size {
        Some(size) => format!("{header} ({size})"),
        None => header.to_string(),
    };
    MenuItem::new(header).command(MenuCommand::ClearCache)
}

/// `MainWindowViewModel.RefreshTimelineContextMenu`.
pub fn timeline_context_menu(
    strings: &Strings,
    project: &UProject,
    tick: i32,
    tick_width: f64,
    line_tick: (i32, i32),
) -> Vec<MenuEntry> {
    let mut items = Vec::new();
    let (bar, _, _) = project.time_axis.tick_pos_to_bar_beat(tick);
    let time_sig = project.time_axis.time_signature_at_bar(bar);
    if bar != 0 {
        if time_sig.bar_position != bar {
            items.push(item(strings, "context.timeline.addtimesig").command(MenuCommand::TimelineAddTimeSig(bar)));
        } else {
            items.push(item(strings, "context.timeline.deltimesig").command(MenuCommand::TimelineDelTimeSig(bar)));
        }
    }
    let tempo = project.tempos.iter().filter(|t| t.position < tick).next_back();
    if let Some(tempo) = tempo {
        if tempo.position > 0 && (tick - tempo.position) as f64 * tick_width < 40.0 {
            let header = format_placeholder(strings.get("context.timeline.deltempo"), tempo.position);
            items.push(MenuItem::new(header).command(MenuCommand::TimelineDelTempo(tempo.position)));
        }
    }
    let (left, _) = line_tick;
    if tempo.is_none_or(|t| t.position != left) {
        let header = format_placeholder(strings.get("context.timeline.addtempo"), left);
        items.push(MenuItem::new(header).command(MenuCommand::TimelineAddTempo(left)));
    }
    entries(items)
}

/// `PartsContextMenu`: wave parts and voice parts show different items.
pub fn parts_context_menu(strings: &Strings, project: &UProject, part: &UPart) -> Vec<MenuEntry> {
    let is_wave = part.as_wave().is_some();
    let mut items = vec![item(strings, "context.part.delete").command(MenuCommand::PartDelete)];
    if is_wave {
        items.extend([
            item(strings, "context.part.gotofile").command(MenuCommand::PartGotoFile(part.id())),
            item(strings, "context.part.replaceaudio").command(MenuCommand::PartReplaceAudio(part.id())),
            item(strings, "context.part.transcribe").command(MenuCommand::PartTranscribe(part.id())),
        ]);
    } else {
        items.extend([
            item(strings, "context.part.rename").command(MenuCommand::PartRename(part.id())),
            item(strings, "context.part.merge").command(MenuCommand::PartMerge(part.id())),
            item(strings, "context.part.split").command(MenuCommand::PartSplit(part.id())),
            item(strings, "context.part.applypitch").children(apply_pitch_sources(strings, project, part.id())),
        ]);
    }
    entries(items)
}

/// `PartApplyPitchMenuItems`: wave parts by track and position, or a disabled placeholder.
fn apply_pitch_sources(strings: &Strings, project: &UProject, target: PartId) -> Vec<MenuEntry> {
    let mut waves: Vec<&UPart> = project.parts.iter().filter(|p| p.as_wave().is_some()).collect();
    waves.sort_by_key(|p| (p.track_no(), p.position()));
    let sources: Vec<MenuItem> = waves
        .into_iter()
        .map(|p| {
            let track_name = project.tracks.get(p.track_no()).map_or("", |t| t.track_name.as_str());
            MenuItem::new(format!("{track_name} - {}", p.display_name())).command(MenuCommand::PartApplyPitch(target, p.id()))
        })
        .collect();
    if sources.is_empty() {
        return entries([item(strings, "context.part.nopitchsource").enabled(false)]);
    }
    entries(sources)
}

fn format_placeholder(template: &str, value: i32) -> String {
    template.replace("{0}", &value.to_string())
}

/// Lays out one popup: the shared columns of every item, so gestures and chevrons line up.
pub struct PopupLayout {
    pub width: f32,
    pub height: f32,
    gesture_column: f32,
    chevron_column: f32,
    padding_x: f32,
    icon_column: f32,
}

/// Fluent's `FlyoutThemeMaxWidth`: a longer header is cut off, without an ellipsis.
const POPUP_MAX_WIDTH: f32 = 456.0;

/// The Fluent `PART_IconPresenter`: 16 px with a 12 px right margin.
const ICON_SIZE: f32 = 16.0;
const ICON_MARGIN: f32 = 12.0;

pub fn measure_text(window: &Window, text: &str, size: f32, family: &str) -> f32 {
    // gpui shapes one line at a time; text read from files, such as a voicebank's YAML block
    // scalar, can hold line breaks, and is as wide as its widest line.
    if text.contains(['\n', '\r']) {
        return text.split(['\n', '\r']).map(|line| measure_text(window, line, size, family)).fold(0.0, f32::max);
    }
    if text.is_empty() {
        return 0.0;
    }
    let run = gpui::TextRun {
        len: text.len(),
        font: kerned_font(family.to_string()),
        color: gpui::black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(SharedString::from(text.to_string()), px(size), &[run], None);
    f32::from(line.width)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PopupKind {
    Menu,
    /// `ContextMenu MenuItem` of Styles.axaml pads 4,2 instead of 8,2. The original also
    /// adds 24 px right of the header, measured, with or without a submenu chevron.
    Context,
}

impl PopupKind {
    fn padding_x(self) -> f32 {
        match self {
            PopupKind::Menu => ITEM_PADDING_X,
            PopupKind::Context => 4.0,
        }
    }

    fn extra_trailing(self) -> f32 {
        match self {
            PopupKind::Menu => 0.0,
            PopupKind::Context => 24.0,
        }
    }

    /// Where a submenu opens relative to the parent's right edge and the item's top, measured
    /// on the original: a context submenu overlaps its parent by 5 px.
    pub fn submenu_offset(self) -> (f32, f32) {
        match self {
            PopupKind::Menu => (0.0, -1.0),
            PopupKind::Context => (-5.0, 0.0),
        }
    }
}

pub fn popup_layout(window: &Window, entries: &[MenuEntry], family: &str, kind: PopupKind) -> PopupLayout {
    let mut header_width: f32 = 0.0;
    let mut gesture_width: Option<f32> = None;
    let mut has_chevron = false;
    let mut has_icon = false;
    let mut height = 2.0;
    for entry in entries {
        height += entry.height();
        match entry {
            MenuEntry::Separator | MenuEntry::SeparatorRow => {}
            MenuEntry::Item(item) => {
                has_icon |= item.checked.is_some();
                header_width = header_width.max(measure_text(window, &item.header, font_size::UI, family));
                if let Some(gesture) = item.gesture {
                    let width = measure_text(window, gesture, font_size::UI, family);
                    gesture_width = Some(gesture_width.unwrap_or(0.0).max(width));
                }
                has_chevron |= item.has_sub_menu();
            }
        }
    }
    // Measured on the original: a menu keeps the gesture's 24 px margin when no item has a
    // gesture (the Help menu and the piano roll's Batch menu).
    let gesture_column = match (kind, gesture_width) {
        (_, Some(width)) => GESTURE_MARGIN + width,
        (PopupKind::Menu, None) => GESTURE_MARGIN,
        (PopupKind::Context, None) => 0.0,
    };
    let chevron_column = if has_chevron { CHEVRON_COLUMN } else { 0.0 } + kind.extra_trailing();
    let padding_x = kind.padding_x();
    let icon_column = if has_icon { ICON_SIZE + ICON_MARGIN } else { 0.0 };
    let width = 2.0 + 2.0 * padding_x + icon_column + header_width.ceil() + gesture_column.ceil() + chevron_column;
    let width = width.min(POPUP_MAX_WIDTH);
    PopupLayout { width, height, gesture_column, chevron_column, padding_x, icon_column }
}

/// Fluent's MenuFlyoutItemKeyboardAcceleratorTextForeground: BaseMedium, #99 black.
fn gesture_color(theme: &Theme, enabled: bool) -> Hsla {
    if enabled {
        hsla(crate::theme::with_opacity(theme.foreground, 0.6))
    } else {
        hsla(theme.foreground_disabled)
    }
}

pub struct PopupStyle {
    pub theme: Theme,
    pub family: &'static str,
}

/// One open popup: its entries and the index of the item whose submenu is open.
pub fn render_popup<V: 'static>(
    entries: &[MenuEntry],
    layout: &PopupLayout,
    style: &PopupStyle,
    highlighted: Option<usize>,
    on_hover: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
    on_click: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let theme = style.theme;
    let mut column = div()
        .w(px(layout.width))
        .h(px(layout.height))
        .bg(theme.background)
        .border_1()
        .border_color(theme.menu_border)
        .flex()
        .flex_col()
        .ui_font(style.family)
        .text_size(px(font_size::UI))
        .line_height(px(line_height(font_size::UI)))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation());
    for (index, entry) in entries.iter().enumerate() {
        let child = match entry {
            MenuEntry::Separator => div()
                .h(px(SEPARATOR_HEIGHT))
                .mx(px(2.0))
                .bg(theme.separator)
                .into_any_element(),
            MenuEntry::SeparatorRow => div()
                .h(px(ITEM_HEIGHT))
                .flex_none()
                .pt(px(SEPARATOR_ROW_LINE_TOP))
                .child(div().h(px(SEPARATOR_HEIGHT)).mx(px(2.0)).bg(theme.separator))
                .into_any_element(),
            MenuEntry::Item(item) => {
                let selected = highlighted == Some(index) && item.enabled;
                let foreground: Hsla = if item.enabled { hsla(theme.foreground) } else { hsla(theme.foreground_disabled) };
                let background = if !item.enabled {
                    Some(theme.palette.background_disabled)
                } else if selected {
                    Some(theme.background_pointer_over)
                } else {
                    None
                };
                let on_hover = on_hover.clone();
                let on_click = on_click.clone();
                let mut row = div()
                    .id(("menu-item", index))
                    .h(px(ITEM_HEIGHT))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px(px(layout.padding_x))
                    .text_color(foreground)
                    .on_mouse_move(cx.listener(move |view, _: &MouseMoveEvent, window, cx| {
                        on_hover(view, index, window, cx);
                    }))
                    .on_mouse_down(
                        MouseButton::Left,
                        cx.listener(move |view, _: &MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            on_click(view, index, window, cx);
                        }),
                    );
                if layout.icon_column > 0.0 {
                    let check = (item.checked == Some(true)).then(|| check_mark(theme.accent1));
                    row = row.child(div().flex_none().size(px(ICON_SIZE)).mr(px(ICON_MARGIN)).children(check));
                }
                row = row.child(div().flex_1().overflow_hidden().whitespace_nowrap().child(item.header.clone()));
                if let Some(tip) = item.tooltip.clone() {
                    row = row.tooltip(crate::views::dialogs::widgets::text_tip(theme, style.family, tip));
                }
                if let Some(background) = background {
                    row = row.bg(background);
                }
                if layout.gesture_column > 0.0 {
                    row = row.child(
                        div()
                            .w(px(layout.gesture_column.ceil()))
                            .flex()
                            .justify_end()
                            .whitespace_nowrap()
                            .text_color(gesture_color(&theme, item.enabled))
                            // Measured: the original's gesture sits 1 px below the header.
                            .pt(px(1.0))
                            .children(item.gesture),
                    );
                }
                if layout.chevron_column > 0.0 {
                    let chevron = item.has_sub_menu().then(|| {
                        svg()
                            .path(icons::CHEVRON.path())
                            .w(px(icons::CHEVRON.width))
                            .h(px(icons::CHEVRON.height))
                            .text_color(gesture_color(&theme, item.enabled))
                    });
                    row = row.child(
                        div()
                            .w(px(layout.chevron_column))
                            .flex()
                            .justify_end()
                            .items_center()
                            .children(chevron),
                    );
                }
                row.into_any_element()
            }
        };
        column = column.child(child);
    }
    column.into_any_element()
}

/// `Path.checkmenu` of Styles.axaml: "M1,5 L4,8 L9,1" stroked 2 px in a 12 px path, centred in
/// the 16 px icon presenter.
fn check_mark(color: gpui::Rgba) -> AnyElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds, _, window, cx| {
            let offset = (ICON_SIZE - 12.0) / 2.0;
            let mut layer = crate::views::paint::Layer::default();
            layer.polyline(vec![(offset + 1.0, offset + 5.0), (offset + 4.0, offset + 8.0), (offset + 9.0, offset + 1.0)], 2.0, color);
            let list = crate::views::paint::DrawList { layers: vec![layer] };
            crate::views::paint::paint(list, bounds.origin, "", window, cx);
        },
    )
    .size_full()
    .into_any_element()
}

/// Widths of the top level headers with their 8 px padding, left to right, rounded up as
/// Avalonia's layout rounding rounds measured sizes.
pub fn menu_bar_item_bounds(window: &Window, items: &[MenuItem], family: &str) -> Vec<(f32, f32)> {
    let mut x = 0.0;
    items
        .iter()
        .map(|item| {
            let width = measure_text(window, &item.header, font_size::UI, family) + 2.0 * ITEM_PADDING_X;
            let width = width.ceil();
            let bounds = (x, width);
            x += width;
            bounds
        })
        .collect()
}
