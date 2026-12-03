//! `SearchBar` and `SearchNoteViewModel`: the note search bar over the bottom left of the notes
//! canvas, opened with Ctrl+F or Edit > Search note.

use openutau_core::ustx::{NoteId, UVoicePart};

use crate::i18n::Strings;
use crate::piano_roll_icons::{self as glyphs, Glyph};
use crate::theme::{line_height, with_opacity, Theme, TrackColor};
use crate::views::paint::{DrawOp, Layer, Rect};

const FONT_SIZE: f32 = 12.0;
/// `Margin="12,12,12,70"` of the StackPanel in the notes canvas cell.
const MARGIN_LEFT: f32 = 12.0;
const MARGIN_BOTTOM: f32 = 70.0;
/// Measured on the original: the bar is 36 px tall and its controls are centred 20 px below its
/// top.
const HEIGHT: f32 = 36.0;
const CONTENT_TOP: f32 = 8.0;
const CONTENT_HEIGHT: f32 = 24.0;
/// The RadioButton template: a 20 px column with a 14 px ellipse, then the text.
const RADIO_GLYPH_COLUMN: f32 = 20.0;
const RADIO_ELLIPSE: f32 = 14.0;
const RADIO_CHECK: f32 = 8.0;
const NOTE_RADIO_MARGIN: (f32, f32) = (2.0, 0.0);
const ALIAS_RADIO_MARGIN: (f32, f32) = (2.0, 4.0);
const BOX_WIDTH: f32 = 100.0;
const BOX_PADDING_LEFT: f32 = 4.0;
const BOX_BORDER: f32 = 1.0;
const FOCUS_BORDER: f32 = 2.0;
const COUNT_COLUMN: f32 = 40.0;
const BUTTON_COLUMN: f32 = 28.0;
const BUTTON_MARGIN: f32 = 2.0;
const GLYPH_INSET: f32 = 3.0;
/// How far above the bottom of the text line the composition's underline sits.
const UNDERLINE_RISE: f32 = 2.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Prev,
    Next,
    All,
    Close,
}

const BUTTONS: [(Button, &Glyph); 4] =
    [(Button::Prev, &glyphs::SEARCH_PREV), (Button::Next, &glyphs::SEARCH_NEXT), (Button::All, &glyphs::SEARCH_ALL), (Button::Close, &glyphs::SEARCH_CLOSE)];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    NoteMode,
    AliasMode,
    Box,
    Button(Button),
    Background,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SearchKey {
    Next,
    Prev,
    Hide,
    Edited,
    Ignored,
}

pub struct SearchBar {
    pub note_mode: bool,
    pub text: String,
    /// `box.SelectAll()`: the first typed character replaces the whole text.
    pub all_selected: bool,
    /// Whether the text box has the keyboard focus.
    pub focused: bool,
    /// The control under the pointer, for the `:pointerover` styles.
    pub hovered: Option<Hit>,
    matches: Vec<NoteId>,
    selection: Option<usize>,
}

impl SearchBar {
    /// `SearchBar.Show`: the lyric of the first selected note becomes the search word.
    pub fn show(part: &UVoicePart, first_selected_lyric: Option<&str>, note_mode: bool) -> Self {
        let text = first_selected_lyric.filter(|lyric| !lyric.is_empty()).unwrap_or_default().to_string();
        let mut bar = SearchBar { note_mode, text, all_selected: true, focused: true, hovered: None, matches: Vec::new(), selection: None };
        bar.search(part);
        bar
    }

    /// `SearchNoteViewModel.Search`: a case-sensitive substring match of the lyrics, or of the
    /// aliases giving their notes.
    pub fn search(&mut self, part: &UVoicePart) {
        self.matches.clear();
        if !self.text.is_empty() {
            if self.note_mode {
                self.matches = part.notes.iter().filter(|note| note.lyric.contains(&self.text)).map(|note| note.id).collect();
            } else {
                for phoneme in part.phonemes.iter().filter(|phoneme| phoneme.phoneme.contains(&self.text)) {
                    let note = phoneme.parent.and_then(|index| part.notes.get(index));
                    if let Some(note) = note.filter(|note| !self.matches.contains(&note.id)) {
                        self.matches.push(note.id);
                    }
                }
            }
        }
        self.selection = None;
    }

    /// Avalonia's `TextBox.ClearSelectionOnLostFocus`: the selected word is no longer selected.
    pub fn lose_focus(&mut self) {
        self.focused = false;
        self.all_selected = false;
    }

    pub fn set_note_mode(&mut self, part: &UVoicePart, note_mode: bool) {
        if self.note_mode != note_mode {
            self.note_mode = note_mode;
            self.search(part);
        }
    }

    pub fn matches(&self) -> &[NoteId] {
        &self.matches
    }

    /// `SearchNoteViewModel.Next`: the next match, from the first after the last.
    pub fn next(&mut self) -> Option<NoteId> {
        let count = self.matches.len();
        self.selection = match self.selection {
            _ if count == 0 => None,
            Some(selection) if selection + 1 < count => Some(selection + 1),
            _ => Some(0),
        };
        self.selection.map(|index| self.matches[index])
    }

    /// `SearchNoteViewModel.Prev`: the previous match, from the last before the first.
    pub fn prev(&mut self) -> Option<NoteId> {
        let count = self.matches.len();
        self.selection = match self.selection {
            _ if count == 0 => None,
            _ if count == 1 => Some(0),
            Some(selection) if selection > 0 => Some(selection - 1),
            _ => Some(count - 1),
        };
        self.selection.map(|index| self.matches[index])
    }

    /// `ResultCount`: "2/5" with a match selected, else "5".
    pub fn result_count(&self) -> String {
        match self.selection {
            Some(selection) => format!("{}/{}", selection + 1, self.matches.len()),
            None => self.matches.len().to_string(),
        }
    }

    /// `Box_KeyDown` and typing into the `TextBox`. `shift_only` is `KeyModifiers == Shift`.
    pub fn key(&mut self, part: &UVoicePart, key: &str, shift_only: bool, typed: Option<&str>) -> SearchKey {
        match key {
            "enter" if shift_only => return SearchKey::Prev,
            "enter" => return SearchKey::Next,
            "escape" => return SearchKey::Hide,
            "backspace" => {
                if self.all_selected {
                    self.text.clear();
                } else {
                    self.text.pop();
                }
            }
            "left" | "right" | "home" | "end" => {
                self.all_selected = false;
                return SearchKey::Ignored;
            }
            _ => {
                let Some(typed) = typed.filter(|t| !t.chars().any(char::is_control)) else {
                    return SearchKey::Ignored;
                };
                if self.all_selected {
                    self.text.clear();
                }
                self.text.push_str(typed);
            }
        }
        self.all_selected = false;
        self.search(part);
        SearchKey::Edited
    }
}

/// The controls of the bar, left to right, in window coordinates.
pub struct BarLayout {
    pub bar: Rect,
    note_radio: Rect,
    alias_radio: Rect,
    text_box: Rect,
    count: Rect,
    buttons: [Rect; 4],
}

pub fn layout(notes: Rect, strings: &Strings, measure: &dyn Fn(&str, f32) -> f32) -> BarLayout {
    let top = notes.y + notes.h - MARGIN_BOTTOM - HEIGHT;
    let content_top = top + CONTENT_TOP;
    let radio_width = |key: &str| RADIO_GLYPH_COLUMN + measure(strings.get(key), FONT_SIZE).ceil();
    let column = |x: &mut f32, width: f32| {
        let rect = Rect::new(*x, content_top, width, CONTENT_HEIGHT);
        *x += width;
        rect
    };

    let left = notes.x + MARGIN_LEFT;
    let mut x = left + NOTE_RADIO_MARGIN.0;
    let note_radio = column(&mut x, radio_width("pianoroll.menu.searchnote.note"));
    x += NOTE_RADIO_MARGIN.1 + ALIAS_RADIO_MARGIN.0;
    let alias_radio = column(&mut x, radio_width("pianoroll.menu.searchnote.alias"));
    x += ALIAS_RADIO_MARGIN.1;
    let text_box = column(&mut x, BOX_WIDTH);
    let count = column(&mut x, COUNT_COLUMN);
    let buttons = std::array::from_fn(|_| {
        let cell = column(&mut x, BUTTON_COLUMN);
        Rect::new(cell.x + BUTTON_MARGIN, cell.y, cell.w - 2.0 * BUTTON_MARGIN, cell.h)
    });
    BarLayout { bar: Rect::new(left, top, x - left, HEIGHT), note_radio, alias_radio, text_box, count, buttons }
}

pub fn hit(layout: &BarLayout, x: f32, y: f32) -> Option<Hit> {
    if !layout.bar.contains(x, y) {
        return None;
    }
    let button = layout.buttons.iter().zip(BUTTONS).find(|(rect, _)| rect.contains(x, y)).map(|(_, (button, _))| Hit::Button(button));
    Some(if layout.note_radio.contains(x, y) {
        Hit::NoteMode
    } else if layout.alias_radio.contains(x, y) {
        Hit::AliasMode
    } else if layout.text_box.contains(x, y) {
        Hit::Box
    } else {
        button.unwrap_or(Hit::Background)
    })
}

/// `track` gives `SelectedTrackAccentBrush` and `SelectedTrackAccentLightBrush`; `preedit` is
/// the input method's composition, underlined at the caret as `TextPresenter` draws
/// `PreeditText`.
#[allow(clippy::too_many_arguments)]
pub fn paint(
    layer: &mut Layer,
    bar: &SearchBar,
    preedit: Option<&str>,
    layout: &BarLayout,
    theme: &Theme,
    track: &TrackColor,
    strings: &Strings,
    measure: &dyn Fn(&str, f32) -> f32,
) {
    layer.rect(layout.bar, theme.background);
    let text_top = |rect: Rect| rect.y + ((rect.h - line_height(FONT_SIZE)) / 2.0).round();

    let radios = [
        (layout.note_radio, "pianoroll.menu.searchnote.note", bar.note_mode, Hit::NoteMode),
        (layout.alias_radio, "pianoroll.menu.searchnote.alias", !bar.note_mode, Hit::AliasMode),
    ];
    for (rect, key, checked, hit) in radios {
        paint_radio(layer, rect, checked, bar.hovered == Some(hit), theme, track);
        layer.text(rect.x + RADIO_GLYPH_COLUMN, text_top(rect), strings.get(key), FONT_SIZE, theme.foreground);
    }

    paint_text_box(layer, bar, preedit, layout.text_box, theme, track.accent, strings, measure);

    let count = bar.result_count();
    let count_x = layout.count.x + ((layout.count.w - measure(&count, FONT_SIZE)) / 2.0).round();
    layer.text(count_x, text_top(layout.count), count, FONT_SIZE, theme.foreground);

    for (rect, (button, glyph)) in layout.buttons.iter().zip(BUTTONS) {
        if bar.hovered == Some(Hit::Button(button)) {
            layer.rect(*rect, theme.button_background_pointer_over);
        }
        let glyph_rect = Rect::new(rect.x + GLYPH_INSET, rect.y + GLYPH_INSET, glyphs::SIZE, glyphs::SIZE);
        layer.ops.push(DrawOp::Svg { rect: glyph_rect, path: glyph.path(), color: theme.neutral_accent });
    }
}

/// The PianoRollStyles RadioButton: Fluent's `SystemControlForegroundBaseMediumHighBrush` ring,
/// or an accent disc around a background dot when checked.
fn paint_radio(layer: &mut Layer, rect: Rect, checked: bool, hovered: bool, theme: &Theme, track: &TrackColor) {
    let center = (rect.x + RADIO_GLYPH_COLUMN / 2.0, rect.y + rect.h / 2.0);
    let circle = |diameter: f32| Rect::new(center.0 - diameter / 2.0, center.1 - diameter / 2.0, diameter, diameter);
    if checked {
        let disc = if hovered { track.accent_light } else { track.accent };
        layer.bordered(circle(RADIO_ELLIPSE), disc, RADIO_ELLIPSE / 2.0, 0.0, disc);
        layer.bordered(circle(RADIO_CHECK), theme.background, RADIO_CHECK / 2.0, 0.0, theme.background);
        return;
    }
    let base = if theme.is_dark_mode { crate::theme::white() } else { gpui::rgb(0x000000) };
    // `RadioButtonOuterEllipseStrokePointerOver` is `SystemControlHighlightBaseHighBrush`.
    let ring = if hovered { theme.palette.foreground_pointer_over } else { with_opacity(base, 0.7) };
    layer.bordered(circle(RADIO_ELLIPSE), with_opacity(base, 0.0), RADIO_ELLIPSE / 2.0, 1.0, ring);
}

/// Fluent's TextBox: `TextControlBorderBrush` (`TextControlBorderBrushPointerOver` under the
/// pointer) around the set background, or a 2 px `SelectedTrackAccentBrush` border around
/// `TextControlBackgroundFocused` (black in the dark theme) while focused.
#[allow(clippy::too_many_arguments)]
fn paint_text_box(
    layer: &mut Layer,
    bar: &SearchBar,
    preedit: Option<&str>,
    rect: Rect,
    theme: &Theme,
    accent: gpui::Rgba,
    strings: &Strings,
    measure: &dyn Fn(&str, f32) -> f32,
) {
    let unfocused_border = if bar.hovered == Some(Hit::Box) { theme.separator } else { theme.menu_border };
    let (fill, border) = match (bar.focused, theme.is_dark_mode) {
        (true, true) => (gpui::rgb(0x000000), (FOCUS_BORDER, accent)),
        (true, false) => (theme.background, (FOCUS_BORDER, accent)),
        (false, _) => (theme.background, (BOX_BORDER, unfocused_border)),
    };
    layer.ops.push(DrawOp::Quad { rect, color: fill, radius: gpui::Corners::default(), border: Some(border) });

    let text_x = rect.x + BOX_BORDER + BOX_PADDING_LEFT;
    let text_top = rect.y + ((rect.h - line_height(FONT_SIZE)) / 2.0).round();
    let text = shown_text(bar, preedit);
    if text.is_empty() && preedit.is_none() {
        let watermark = strings.get(if bar.note_mode { "pianoroll.menu.searchnote" } else { "pianoroll.menu.searchnote.searchalias" });
        layer.text(text_x, text_top, watermark, FONT_SIZE, theme.foreground_secondary);
    }
    let text_width = measure(text, FONT_SIZE);
    let line = |x: f32, width: f32| Rect::new(x, text_top, width, line_height(FONT_SIZE).ceil());
    if bar.all_selected && !bar.text.is_empty() && preedit.is_none() {
        layer.rect(line(text_x, text_width), theme.system_accent);
        layer.text(text_x, text_top, bar.text.clone(), FONT_SIZE, crate::theme::white());
        return;
    }
    layer.text(text_x, text_top, text.to_string(), FONT_SIZE, theme.foreground);
    let mut caret_x = text_x + text_width;
    if let Some(preedit) = preedit {
        let preedit_width = measure(preedit, FONT_SIZE);
        layer.text(caret_x, text_top, preedit.to_string(), FONT_SIZE, theme.foreground);
        layer.rect(Rect::new(caret_x, text_top + line_height(FONT_SIZE) - UNDERLINE_RISE, preedit_width, 1.0), theme.foreground);
        caret_x += preedit_width;
    }
    if bar.focused {
        layer.rect(line(caret_x, 1.0), theme.foreground);
    }
}

/// The committed text the box shows: none while an input method composes over the whole
/// selected text, which the composition replaces.
fn shown_text<'a>(bar: &'a SearchBar, preedit: Option<&str>) -> &'a str {
    if bar.all_selected && preedit.is_some() {
        ""
    } else {
        &bar.text
    }
}

/// The caret after the text and `preedit`, where the input method puts its candidate window.
pub fn caret_bounds(bar: &SearchBar, layout: &BarLayout, preedit: Option<&str>, measure: &dyn Fn(&str, f32) -> f32) -> Rect {
    let rect = layout.text_box;
    let text_x = rect.x + BOX_BORDER + BOX_PADDING_LEFT;
    let text_top = rect.y + ((rect.h - line_height(FONT_SIZE)) / 2.0).round();
    let width = measure(shown_text(bar, preedit), FONT_SIZE) + preedit.map_or(0.0, |preedit| measure(preedit, FONT_SIZE));
    Rect::new(text_x + width, text_top, 1.0, line_height(FONT_SIZE).ceil())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::{UNote, UPhoneme};

    fn part(lyrics: &[&str]) -> UVoicePart {
        let mut part = UVoicePart::default();
        for (index, lyric) in lyrics.iter().enumerate() {
            let mut note = UNote::default();
            note.position = index as i32 * 480;
            note.lyric = lyric.to_string();
            part.notes.push(note);
        }
        part
    }

    #[test]
    fn next_wraps_from_the_last_match_to_the_first() {
        let part = part(&["la", "a", "la"]);
        let mut bar = SearchBar::show(&part, Some("la"), true);

        let found: Vec<_> = (0..3).map(|_| bar.next()).collect();

        assert_eq!(found, vec![Some(part.notes[0].id), Some(part.notes[2].id), Some(part.notes[0].id)]);
        assert_eq!(bar.result_count(), "1/2");
    }

    #[test]
    fn prev_from_no_selection_goes_to_the_last_match() {
        let part = part(&["la", "a", "la"]);
        let mut bar = SearchBar::show(&part, Some("la"), true);

        assert_eq!(bar.prev(), Some(part.notes[2].id));
        assert_eq!(bar.prev(), Some(part.notes[0].id));
        assert_eq!(bar.prev(), Some(part.notes[2].id));
    }

    #[test]
    fn the_search_is_case_sensitive_and_shows_only_the_count_until_a_match_is_chosen() {
        let part = part(&["La", "la", "lala"]);

        let bar = SearchBar::show(&part, Some("la"), true);

        assert_eq!(bar.matches(), &[part.notes[1].id, part.notes[2].id]);
        assert_eq!(bar.result_count(), "2");
    }

    #[test]
    fn the_alias_mode_finds_each_note_once_through_its_phonemes() {
        let mut part = part(&["a", "b"]);
        for (parent, alias) in [(0, "- ka"), (0, "a ka"), (1, "b")] {
            let mut phoneme = UPhoneme::default();
            phoneme.phoneme = alias.to_string();
            phoneme.parent = Some(parent);
            part.phonemes.push(phoneme);
        }

        let bar = SearchBar::show(&part, Some("ka"), false);

        assert_eq!(bar.matches(), &[part.notes[0].id]);
    }

    #[test]
    fn typing_replaces_the_selected_word_and_searches_again() {
        let part = part(&["la", "a"]);
        let mut bar = SearchBar::show(&part, Some("la"), true);
        bar.next();

        let key = bar.key(&part, "a", false, Some("a"));

        assert_eq!(key, SearchKey::Edited);
        assert_eq!(bar.text, "a");
        assert_eq!(bar.result_count(), "2");
    }

    #[test]
    fn a_composition_over_the_selected_word_puts_the_caret_after_the_composition_alone() {
        let part = part(&["la"]);
        let bar = SearchBar::show(&part, Some("la"), true);
        let measure = |text: &str, _: f32| text.chars().count() as f32 * 10.0;
        let layout = layout(Rect::new(0.0, 0.0, 800.0, 600.0), &Strings::new("en-US"), &measure);

        let composing = caret_bounds(&bar, &layout, Some("가"), &measure);
        let idle = caret_bounds(&bar, &layout, None, &measure);

        assert_eq!(composing.x, layout.text_box.x + BOX_BORDER + BOX_PADDING_LEFT + 10.0);
        assert_eq!(idle.x, layout.text_box.x + BOX_BORDER + BOX_PADDING_LEFT + 20.0);
    }

    #[test]
    fn shift_enter_goes_back_and_escape_hides() {
        let part = part(&["la"]);
        let mut bar = SearchBar::show(&part, None, true);

        assert_eq!(bar.key(&part, "enter", true, None), SearchKey::Prev);
        assert_eq!(bar.key(&part, "enter", false, None), SearchKey::Next);
        assert_eq!(bar.key(&part, "escape", false, None), SearchKey::Hide);
    }
}
