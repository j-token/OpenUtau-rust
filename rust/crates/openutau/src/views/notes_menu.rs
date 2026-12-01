//! The `NotesContextMenuItems` of `NotesCanvasRightPointerPressed`: the pitch point menu and
//! the note menu, with the batch edit lists PianoRoll.axaml.cs builds.

use openutau_core::ustx::{NoteId, PitchPointShape, UNote};
use openutau_doc::editing::{self, BatchEdit, LyricTransform};

use openutau_core::util::preferences::SerializablePreferences;

use crate::i18n::Strings;
use crate::views::menus::{MenuEntry, MenuItem};
use crate::views::pitch::PitchPointHit;

#[derive(Clone, Debug, PartialEq)]
pub enum MenuAction {
    SnapDiv(i32),
    Key(i32),
    PitchShape { note_id: NoteId, index: usize, shape: PitchPointShape },
    PitchSnap { note_id: NoteId },
    PitchDelete { note_id: NoteId, index: usize },
    PitchAdd { note_id: NoteId, index: usize, x: f32, y: f32 },
    NoteCopy,
    NoteDelete,
    NoteMerge,
    Batch(BatchKind),
    Undo,
    Redo,
    Cut,
    Paste,
    PastePlain,
    SelectAll,
    Singers,
    Pref(PrefToggle),
    DegreeStyle(i32),
    LockStartTime(i32),
    PlaybackAutoScroll(i32),
    FullScreen,
    EditLyrics,
    /// Items whose dialogs are not ported to the piano roll yet.
    Dialog(PendingDialog),
}

/// The check box items of the Edit and View menus, each flipping a preference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PrefToggle {
    LockPitchPoints,
    LockVibrato,
    LockExpressions,
    ShowPortrait,
    ShowIcon,
    ShowGhostNotes,
    DetachPianoRoll,
    UseTrackColor,
}

impl PrefToggle {
    pub fn value(self, prefs: &mut SerializablePreferences) -> &mut bool {
        match self {
            PrefToggle::LockPitchPoints => &mut prefs.lock_unselected_notes_pitch,
            PrefToggle::LockVibrato => &mut prefs.lock_unselected_notes_vibrato,
            PrefToggle::LockExpressions => &mut prefs.lock_unselected_notes_expressions,
            PrefToggle::ShowPortrait => &mut prefs.show_portrait,
            PrefToggle::ShowIcon => &mut prefs.show_icon,
            PrefToggle::ShowGhostNotes => &mut prefs.show_ghost_notes,
            PrefToggle::DetachPianoRoll => &mut prefs.detach_piano_roll,
            PrefToggle::UseTrackColor => &mut prefs.use_track_color,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PendingDialog {
    SearchNote,
    NoteDefaults,
    PasteParams,
}

/// The batch edits of the menus that this port runs. The others need a dialog, the rendered
/// pitch, the system clipboard or the phrase cache, and their items do nothing yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BatchKind {
    AddTailDash,
    AddTailRest,
    RemoveTailDash,
    RemoveTailRest,
    OctaveUp,
    OctaveDown,
    AutoLegato,
    FixOverlap,
    RandomizeTiming,
    RandomizePhonemeOffset,
    Lyric(LyricTransform),
    HanziToPinyin,
    MoveSuffixToVoiceColor,
    AddPhoneticHints,
    InsertSlur,
    ResetAll,
    ResetPitchBends,
    ResetAllExpressions,
    ClearVibratos,
    ResetVibratos,
    ClearTimings,
    ResetAliases,
}

impl BatchKind {
    pub fn edit(self) -> Box<dyn BatchEdit> {
        use BatchKind::*;
        match self {
            AddTailDash => Box::new(editing::AddTailNote::new("-", "pianoroll.menu.notes.addtaildash")),
            AddTailRest => Box::new(editing::AddTailNote::new("R", "pianoroll.menu.notes.addtailrest")),
            RemoveTailDash => Box::new(editing::RemoveTailNote::new("-", "pianoroll.menu.notes.removetaildash")),
            RemoveTailRest => Box::new(editing::RemoveTailNote::new("R", "pianoroll.menu.notes.removetailrest")),
            OctaveUp => Box::new(editing::Transpose::new(12, "pianoroll.menu.notes.octaveup")),
            OctaveDown => Box::new(editing::Transpose::new(-12, "pianoroll.menu.notes.octavedown")),
            AutoLegato => Box::new(editing::AutoLegato),
            FixOverlap => Box::new(editing::FixOverlap),
            RandomizeTiming => Box::new(editing::RandomizeTiming),
            RandomizePhonemeOffset => Box::new(editing::RandomizePhonemeOffset),
            Lyric(transform) => Box::new(editing::SingleNoteLyricEdit(transform)),
            HanziToPinyin => Box::new(editing::HanziToPinyin { romanize: Box::new(openutau_phonemizers::base::chinese::romanize) }),
            MoveSuffixToVoiceColor => Box::new(editing::MoveSuffixToVoiceColor),
            AddPhoneticHints => Box::new(editing::AddPhoneticHints::default()),
            InsertSlur => Box::new(editing::InsertSlur),
            ResetAll => Box::new(editing::ResetAll),
            ResetPitchBends => Box::new(editing::ResetPitchBends),
            ResetAllExpressions => Box::new(editing::ResetAllExpressions),
            ClearVibratos => Box::new(editing::ClearVibratos),
            ResetVibratos => Box::new(editing::ResetVibratos),
            ClearTimings => Box::new(editing::ClearTimings),
            ResetAliases => Box::new(editing::ResetAliases),
        }
    }
}

/// A `MenuItemViewModel` with its command.
#[derive(Clone, Debug, PartialEq)]
pub struct ContextItem {
    pub header: String,
    gesture: Option<&'static str>,
    checked: Option<bool>,
    pub enabled: bool,
    /// `Header="-"`: a separator line, never highlighted or run.
    pub separator: bool,
    pub action: Option<MenuAction>,
    pub children: Vec<ContextItem>,
}

impl ContextItem {
    pub fn new(header: impl Into<String>, action: Option<MenuAction>) -> Self {
        ContextItem { header: header.into(), gesture: None, checked: None, enabled: true, separator: false, action, children: Vec::new() }
    }

    fn separator() -> Self {
        ContextItem { separator: true, ..Self::new("-", None) }
    }

    pub fn is_runnable(&self) -> bool {
        self.enabled && !self.separator
    }

    fn enabled(mut self, enabled: bool) -> Self {
        self.enabled = enabled;
        self
    }

    fn keyed(strings: &Strings, key: &str, action: Option<MenuAction>) -> Self {
        Self::new(strings.get(key), action)
    }

    fn gesture(mut self, gesture: &'static str) -> Self {
        self.gesture = Some(gesture);
        self
    }

    fn checked(mut self, checked: bool) -> Self {
        self.checked = Some(checked);
        self
    }

    fn children(mut self, children: Vec<ContextItem>) -> Self {
        self.children = children;
        self
    }

    pub fn entry(&self) -> MenuEntry {
        if self.separator {
            return MenuEntry::Separator;
        }
        let mut item = MenuItem::new(self.header.clone()).children(self.children.iter().map(ContextItem::entry).collect());
        if let Some(gesture) = self.gesture {
            item = item.gesture(gesture);
        }
        item.checked = self.checked;
        item.enabled = self.enabled;
        MenuEntry::Item(item)
    }
}

/// The pitch point menu: the shape of the segment from the hit point, then snapping the first
/// point, deleting a middle point, or adding one on the curve.
pub fn pitch_point_menu(strings: &Strings, note: &UNote, hit: &PitchPointHit) -> Vec<ContextItem> {
    let current = note.pitch.data.get(hit.index).map(|p| p.shape);
    let shape = |key: &str, shape: PitchPointShape| {
        let action = MenuAction::PitchShape { note_id: note.id, index: hit.index, shape };
        ContextItem::keyed(strings, key, Some(action)).checked(current == Some(shape))
    };
    let shapes = vec![
        shape("context.pitch.easeinout", PitchPointShape::Io),
        shape("context.pitch.linear", PitchPointShape::L),
        shape("context.pitch.easein", PitchPointShape::I),
        shape("context.pitch.easeout", PitchPointShape::O),
        shape("context.pitch.smooth", PitchPointShape::Sp),
    ];
    let mut items = vec![ContextItem::keyed(strings, "context.pitch.shape", None).children(shapes)];
    if hit.on_point && hit.index == 0 {
        let action = MenuAction::PitchSnap { note_id: note.id };
        items.push(ContextItem::keyed(strings, "context.pitch.pointsnapprev", Some(action)).checked(note.pitch.snap_first));
    }
    if hit.on_point && hit.index != 0 && hit.index + 1 != note.pitch.data.len() {
        let action = MenuAction::PitchDelete { note_id: note.id, index: hit.index };
        items.push(ContextItem::keyed(strings, "context.pitch.pointdel", Some(action)));
    }
    if !hit.on_point {
        let action = MenuAction::PitchAdd { note_id: note.id, index: hit.index + 1, x: hit.x, y: hit.y };
        items.push(ContextItem::keyed(strings, "context.pitch.pointadd", Some(action)));
    }
    items
}

/// The note menu for the selection, `selected` notes long.
pub fn note_menu(strings: &Strings, selected: usize) -> Vec<ContextItem> {
    let item = |key: &str, action: Option<MenuAction>| ContextItem::keyed(strings, key, action);
    let mut items = vec![
        item("context.note.copy", Some(MenuAction::NoteCopy)).gesture("Ctrl+C"),
        item("context.note.delete", Some(MenuAction::NoteDelete)).gesture("Delete"),
    ];
    if selected > 1 {
        items.push(item("context.note.merge", Some(MenuAction::NoteMerge)).gesture("Ctrl+U"));
    }
    let [notes, lyrics, resets] = batch_lists(strings);
    items.extend([
        item("context.note.pasteparameters", Some(MenuAction::Dialog(PendingDialog::PasteParams))).gesture("Alt+V"),
        item("pianoroll.menu.notes", None).children(notes),
        item("pianoroll.menu.lyrics", None).children(lyrics),
        item("pianoroll.menu.reset", None).children(resets),
        item("pianoroll.menu.part.legacypluginexp", None).children(legacy_plugins(strings)),
        // No external batch edits are loaded yet, so this stays empty.
        item("pianoroll.menu.external", None),
        item("pianoroll.menu.lyrics.edit", Some(MenuAction::EditLyrics)),
        item("pianoroll.menu.notedefaults", Some(MenuAction::Dialog(PendingDialog::NoteDefaults))),
        item("context.note.clearcache", None),
    ]);
    items
}

/// `LoadLegacyPlugins` with no plugins found: the separator and the folder commands.
fn legacy_plugins(strings: &Strings) -> Vec<ContextItem> {
    vec![
        ContextItem::separator(),
        ContextItem::keyed(strings, "pianoroll.menu.plugin.openfolder", None),
        ContextItem::keyed(strings, "pianoroll.menu.plugin.reload", None),
    ]
}

/// What the top menus show that the piano roll knows.
pub struct MenuBarState {
    pub can_undo: bool,
    pub can_redo: bool,
    pub undo_text: String,
    pub redo_text: String,
}

/// The items of the `Menu` header at `index` in PianoRoll.axaml: Edit, View, Batch, then the
/// Edit Lyrics and Note Defaults headers that run without a submenu (None).
pub fn menu_bar_items(strings: &Strings, index: usize, state: &MenuBarState, prefs: &SerializablePreferences) -> Option<Vec<ContextItem>> {
    let item = |key: &str, action: Option<MenuAction>| ContextItem::keyed(strings, key, action);
    let check = |key: &str, toggle: PrefToggle, value: bool| item(key, Some(MenuAction::Pref(toggle))).checked(value);
    let choice = |key: &str, action: MenuAction, checked: bool| item(key, Some(action)).checked(checked);
    let items = match index {
        0 => vec![
            ContextItem::new(state.undo_text.clone(), Some(MenuAction::Undo)).gesture("Ctrl+Z").enabled(state.can_undo),
            ContextItem::new(state.redo_text.clone(), Some(MenuAction::Redo)).gesture("Ctrl+Y").enabled(state.can_redo),
            ContextItem::separator(),
            item("menu.edit.cut", Some(MenuAction::Cut)).gesture("Ctrl+X"),
            item("menu.edit.copy", Some(MenuAction::NoteCopy)).gesture("Ctrl+C"),
            item("menu.edit.paste", Some(MenuAction::Paste)).gesture("Ctrl+V"),
            item("menu.edit.pasteplainnotes", Some(MenuAction::PastePlain)).gesture("Ctrl+Shift+V"),
            item("menu.edit.delete", Some(MenuAction::NoteDelete)).gesture("Delete"),
            ContextItem::separator(),
            item("pianoroll.menu.searchnote", Some(MenuAction::Dialog(PendingDialog::SearchNote))).gesture("Ctrl+F"),
            item("menu.edit.selectall", Some(MenuAction::SelectAll)).gesture("Ctrl+A"),
            ContextItem::separator(),
            item("pianoroll.menu.part.singer", Some(MenuAction::Singers)),
            item("menu.edit.lockunselectednotes", None).children(vec![
                check("menu.edit.lockunselectednotes.pitchpoints", PrefToggle::LockPitchPoints, prefs.lock_unselected_notes_pitch),
                check("menu.edit.lockunselectednotes.vibrato", PrefToggle::LockVibrato, prefs.lock_unselected_notes_vibrato),
                check("menu.edit.lockunselectednotes.expressions", PrefToggle::LockExpressions, prefs.lock_unselected_notes_expressions),
            ]),
        ],
        1 => {
            let degree = |key: &str, style: i32| choice(key, MenuAction::DegreeStyle(style), prefs.degree_style == style);
            let lock = |key: &str, mode: i32| choice(key, MenuAction::LockStartTime(mode), prefs.lock_start_time == mode);
            let scroll = |key: &str, mode: i32| choice(key, MenuAction::PlaybackAutoScroll(mode), prefs.playback_auto_scroll == mode);
            vec![
                check("prefs.appearance.showportrait", PrefToggle::ShowPortrait, prefs.show_portrait),
                check("prefs.appearance.showicon", PrefToggle::ShowIcon, prefs.show_icon),
                check("prefs.appearance.showghostnotes", PrefToggle::ShowGhostNotes, prefs.show_ghost_notes),
                check("prefs.appearance.detachpianoroll", PrefToggle::DetachPianoRoll, prefs.detach_piano_roll),
                check("prefs.appearance.trackcolor", PrefToggle::UseTrackColor, prefs.use_track_color),
                item("menu.tools.fullscreen", Some(MenuAction::FullScreen)).gesture("F11"),
                item("prefs.appearance.degree", None).children(vec![
                    degree("prefs.appearance.degree.off", 0),
                    degree("prefs.appearance.degree.solfege", 1),
                    degree("prefs.appearance.degree.numbered", 2),
                ]),
                item("prefs.playback.lockstarttime", None).children(vec![
                    lock("prefs.playback.lockstarttime.off", 0),
                    lock("prefs.playback.lockstarttime.on", 1),
                    lock("prefs.playback.lockstarttime.onlycursor", 2),
                ]),
                item("prefs.playback.autoscroll", None).children(vec![
                    scroll("prefs.playback.autoscrollmode.off", 0),
                    scroll("prefs.playback.autoscrollmode.stationarycursor", 1),
                    scroll("prefs.playback.autoscrollmode.pagescroll", 2),
                ]),
            ]
        }
        2 => {
            let [notes, lyrics, resets] = batch_lists(strings);
            vec![
                item("pianoroll.menu.notes", None).children(notes),
                item("pianoroll.menu.lyrics", None).children(lyrics),
                item("pianoroll.menu.reset", None).children(resets),
                item("pianoroll.menu.external", None),
                item("pianoroll.menu.part.legacypluginexp", None).children(legacy_plugins(strings)),
            ]
        }
        _ => return None,
    };
    Some(items)
}

/// `NoteBatchEdits`, `LyricBatchEdits` and `ResetBatchEdits`.
fn batch_lists(strings: &Strings) -> [Vec<ContextItem>; 3] {
    let item = |key: &str, action: Option<MenuAction>| ContextItem::keyed(strings, key, action);
    let batch = |key: &str, kind: Option<BatchKind>| item(key, kind.map(MenuAction::Batch));
    use BatchKind::*;
    let notes = vec![
        batch("pianoroll.menu.notes.loadrenderedpitch", None).gesture("Ctrl+R"),
        batch("pianoroll.menu.notes.refreshrealcurves", None),
        batch("pianoroll.menu.notes.addtaildash", Some(AddTailDash)),
        batch("pianoroll.menu.notes.addtailrest", Some(AddTailRest)),
        batch("pianoroll.menu.notes.removetaildash", Some(RemoveTailDash)),
        batch("pianoroll.menu.notes.removetailrest", Some(RemoveTailRest)),
        batch("pianoroll.menu.notes.addbreath", None),
        batch("pianoroll.menu.notes.octaveup", Some(OctaveUp)),
        batch("pianoroll.menu.notes.octavedown", Some(OctaveDown)),
        batch("pianoroll.menu.notes.quantize", None),
        batch("pianoroll.menu.notes.autolegato", Some(AutoLegato)),
        batch("pianoroll.menu.notes.commonnotecopy", None),
        batch("pianoroll.menu.notes.commonnotepaste", None),
        batch("pianoroll.menu.notes.fixoverlap", Some(FixOverlap)),
        batch("pianoroll.menu.notes.bakepitch", None),
        batch("pianoroll.menu.notes.randomizetiming", Some(RandomizeTiming)),
        batch("pianoroll.menu.notes.randomizeoffset", Some(RandomizePhonemeOffset)),
        batch("pianoroll.menu.notes.randomizetuning", None),
        batch("pianoroll.menu.notes.lengthencrossfade", None),
    ];
    let lyrics = vec![
        batch("pianoroll.menu.lyrics.romajitohiragana", None),
        batch("pianoroll.menu.lyrics.hiraganatoromaji", None),
        batch("pianoroll.menu.lyrics.javcvtocv", Some(Lyric(LyricTransform::JapaneseVcvToCv))),
        batch("pianoroll.menu.notes.hanzitopinyin", Some(HanziToPinyin)),
        batch("pianoroll.menu.lyrics.removetonesuffix", Some(Lyric(LyricTransform::RemoveToneSuffix))),
        batch("pianoroll.menu.lyrics.removelettersuffix", Some(Lyric(LyricTransform::RemoveLetterSuffix))),
        batch("pianoroll.menu.lyrics.movesuffixtovoicecolor", Some(MoveSuffixToVoiceColor)),
        batch("pianoroll.menu.lyrics.removephonetichint", Some(Lyric(LyricTransform::RemovePhoneticHint))),
        batch("pianoroll.menu.lyrics.addphonetichints", Some(AddPhoneticHints)),
        batch("pianoroll.menu.lyrics.dashtoplus", Some(Lyric(LyricTransform::DashToPlus))),
        batch("pianoroll.menu.lyrics.dashtoplustilda", Some(Lyric(LyricTransform::DashToPlusTilda))),
        batch("pianoroll.menu.lyrics.insertslur", Some(InsertSlur)),
        batch("lyricsreplace.replace", None),
    ];
    let resets = vec![
        batch("pianoroll.menu.notes.reset.all", Some(ResetAll)),
        batch("pianoroll.menu.notes.reset.pitchbends", Some(ResetPitchBends)),
        batch("pianoroll.menu.notes.reset.exps", Some(ResetAllExpressions)),
        batch("pianoroll.menu.notes.clear.vibratos", Some(ClearVibratos)),
        batch("pianoroll.menu.notes.reset.vibratos", Some(ResetVibratos)),
        batch("pianoroll.menu.notes.reset.phonemetimings", Some(ClearTimings)),
        batch("pianoroll.menu.notes.reset.aliases", Some(ResetAliases)),
    ];
    [notes, lyrics, resets]
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::PitchPoint;

    fn note_with_points(count: usize) -> UNote {
        let mut note = UNote::default();
        note.pitch.data = (0..count).map(|i| PitchPoint::new(i as f32 * 10.0, 0.0, PitchPointShape::L)).collect();
        note
    }

    fn headers(items: &[ContextItem]) -> Vec<&str> {
        items.iter().map(|item| item.header.as_str()).collect()
    }

    #[test]
    fn a_middle_point_offers_its_shapes_and_deletion_with_linear_checked() {
        let strings = Strings::new("en-US");
        let note = note_with_points(3);
        let hit = PitchPointHit { note_id: note.id, index: 1, on_point: true, x: 10.0, y: 0.0 };

        let items = pitch_point_menu(&strings, &note, &hit);

        assert_eq!(headers(&items), vec![strings.get("context.pitch.shape"), strings.get("context.pitch.pointdel")]);
        let checked: Vec<bool> = items[0].children.iter().map(|item| item.checked == Some(true)).collect();
        assert_eq!(checked, vec![false, true, false, false, false]);
    }

    #[test]
    fn the_curve_between_points_offers_adding_one_after_the_segment_start() {
        let strings = Strings::new("en-US");
        let note = note_with_points(2);
        let hit = PitchPointHit { note_id: note.id, index: 0, on_point: false, x: 5.0, y: 1.0 };

        let items = pitch_point_menu(&strings, &note, &hit);

        assert_eq!(items[1].action, Some(MenuAction::PitchAdd { note_id: note.id, index: 1, x: 5.0, y: 1.0 }));
    }

    #[test]
    fn merging_is_offered_only_for_more_than_one_note() {
        let strings = Strings::new("en-US");

        let one = note_menu(&strings, 1);
        let two = note_menu(&strings, 2);

        assert_eq!(two.len(), one.len() + 1);
        assert_eq!(two[2].action, Some(MenuAction::NoteMerge));
    }
}
