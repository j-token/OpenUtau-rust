//! `LyricBox`: the lyric editor that opens over the lower half of the notes canvas on a double
//! click or Enter, with the singer's alias suggestions under it. Enter commits the lyric with
//! `ChangeNoteLyricCommand`, Escape cancels, and Tab or Shift+Tab commits and moves to the next
//! or previous note.

use gpui::Corners;
use openutau_core::ustx::{NoteId, UNote, UProject, UVoicePart};

use crate::i18n::Strings;
use crate::theme::{line_height, Theme};
use crate::views::paint::{DrawList, DrawOp, Layer, Rect};

const WIDTH: f32 = 360.0;
const TIPS_HEIGHT: f32 = 22.0;
const TIPS_MARGIN: f32 = 4.0;
/// `TextBlock.tips` has `LineHeight="18"`.
const TIPS_LINE_HEIGHT: f32 = 18.0;
/// The `TextBox` border is 1 px for layout; the focused 2 px border is drawn over it.
const BOX_BORDER: f32 = 1.0;
const CARET_INSET: f32 = 5.0;
const BOX_HEIGHT: f32 = 24.0;
const BOX_PADDING: (f32, f32) = (4.0, 3.0);
const FOCUS_BORDER: f32 = 2.0;
const ITEM_HEIGHT: f32 = 24.0;
const ITEM_MARGIN: f32 = 4.0;
const SOURCE_SIZE: f32 = 10.0;
const MAX_SUGGESTIONS: usize = 32;
const LIST_MAX_HEIGHT: f32 = 240.0;
const FONT_SIZE: f32 = 12.0;
/// How far above the bottom of the text line the composition's underline sits.
const UNDERLINE_RISE: f32 = 2.0;
/// `BoxShadow="0 0 5 1 #3F000000"`.
const SHADOW: (f32, f32, u32) = (5.0, 1.0, 0x0000003F);

pub struct Suggestion {
    pub alias: String,
    pub source: Source,
}

pub enum Source {
    None,
    Text(String),
    /// `oto.phonetic`: an alias that differs from the oto's own.
    Phonetic,
}

/// `LyricBoxNoteOrPhoneme`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricTarget {
    Note(NoteId),
    /// The position of the phoneme in the part's phonemes: the alias box.
    Phoneme(usize),
}

pub struct LyricBox {
    pub target: LyricTarget,
    pub text: String,
    /// `SelectAll` on show: the first typed character replaces the whole text.
    pub all_selected: bool,
    pub suggestions: Vec<Suggestion>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LyricKey {
    Edited,
    Commit,
    Cancel,
    Tab { backward: bool },
    Ignored,
}

impl LyricBox {
    pub fn show(project: &UProject, part: &UVoicePart, target: LyricTarget) -> Option<Self> {
        let text = Self::target_text(part, target)?.to_string();
        let mut lyric_box = LyricBox { target, text, all_selected: true, suggestions: vec![] };
        lyric_box.update_suggestions(project, part);
        Some(lyric_box)
    }

    /// The note's lyric or the phoneme's alias.
    fn target_text(part: &UVoicePart, target: LyricTarget) -> Option<&str> {
        match target {
            LyricTarget::Note(note_id) => part.notes.iter().find(|n| n.id == note_id).map(|n| n.lyric.as_str()),
            LyricTarget::Phoneme(index) => part.phonemes.get(index).map(|p| p.phoneme.as_str()),
        }
    }

    pub fn is_alias_box(&self) -> bool {
        matches!(self.target, LyricTarget::Phoneme(_))
    }

    /// `LyricBoxViewModel.UpdateSuggestion` without the lyrics helper.
    fn update_suggestions(&mut self, project: &UProject, part: &UVoicePart) {
        let singer = project.tracks.get(part.track_no).and_then(|t| t.singer_ref.clone());
        let Some(singer) = singer.filter(|s| s.found() && s.loaded()) else {
            self.suggestions = vec![Suggestion { alias: "No Singer".into(), source: Source::None }];
            return;
        };
        let mut seen = std::collections::HashSet::new();
        self.suggestions = singer
            .get_suggestions(&self.text, self.is_alias_box())
            .into_iter()
            .take(MAX_SUGGESTIONS)
            .filter(|(alias, _)| !alias.is_empty() && seen.insert(alias.clone()))
            .map(|(alias, oto)| {
                let source = if oto.set.is_empty() {
                    Source::Text(singer.id())
                } else if alias == oto.alias {
                    Source::Text(oto.set.clone())
                } else {
                    Source::Phonetic
                };
                Suggestion { alias, source }
            })
            .collect();
    }

    /// `Box_KeyDown` and typing into the `TextBox`.
    pub fn key(&mut self, project: &UProject, part: &UVoicePart, key: &str, shift: bool, typed: Option<&str>) -> LyricKey {
        match key {
            "enter" => return LyricKey::Commit,
            "escape" => return LyricKey::Cancel,
            "tab" => return LyricKey::Tab { backward: shift },
            "backspace" => {
                if self.all_selected {
                    self.text.clear();
                } else {
                    self.text.pop();
                }
            }
            "left" | "right" | "home" | "end" => {
                self.all_selected = false;
                return LyricKey::Ignored;
            }
            _ => {
                let Some(typed) = typed.filter(|t| !t.chars().any(char::is_control)) else {
                    return LyricKey::Ignored;
                };
                if self.all_selected {
                    self.text.clear();
                }
                self.text.push_str(typed);
            }
        }
        self.all_selected = false;
        self.update_suggestions(project, part);
        LyricKey::Edited
    }

    /// The note or phoneme Tab moves to: the next one, or the previous one with Shift.
    pub fn tab_target(&self, part: &UVoicePart, backward: bool) -> Option<LyricTarget> {
        match self.target {
            LyricTarget::Note(note_id) => {
                let index = part.notes.iter().position(|n| n.id == note_id)?;
                let target = if backward { index.checked_sub(1)? } else { index + 1 };
                part.notes.get(target).map(|n| LyricTarget::Note(n.id))
            }
            LyricTarget::Phoneme(index) => {
                let phoneme = part.phonemes.get(index)?;
                let target = if backward { phoneme.prev } else { phoneme.next };
                target.map(LyricTarget::Phoneme)
            }
        }
    }

    /// The note `FocusNoteNotification` brings into view when Tab shows this box.
    pub fn focus_note<'p>(&self, part: &'p UVoicePart) -> Option<&'p UNote> {
        match self.target {
            LyricTarget::Note(note_id) => part.notes.iter().find(|n| n.id == note_id),
            LyricTarget::Phoneme(index) => part.phonemes.get(index)?.parent.and_then(|parent| part.notes.get(parent)),
        }
    }

    /// `Commit`: the new text, unless it is the note's lyric or the phoneme's alias already.
    pub fn changed_text(&self, part: &UVoicePart) -> Option<&str> {
        let current = Self::target_text(part, self.target)?;
        (current != self.text).then_some(self.text.as_str())
    }
}

/// Centred at the top of the lower half of the notes canvas row.
pub fn box_origin(notes: Rect) -> (f32, f32) {
    ((notes.x + (notes.w - WIDTH) / 2.0).round(), (notes.y + notes.h / 2.0).round())
}

fn list_height(lyric_box: &LyricBox) -> f32 {
    (lyric_box.suggestions.len() as f32 * ITEM_HEIGHT).min(LIST_MAX_HEIGHT)
}

pub fn bounds(lyric_box: &LyricBox, notes: Rect) -> Rect {
    let (x, y) = box_origin(notes);
    Rect::new(x, y, WIDTH, TIPS_HEIGHT + BOX_HEIGHT + list_height(lyric_box))
}

/// `ListBox_PointerPressed`: the suggestion under the point.
pub fn suggestion_at(lyric_box: &LyricBox, notes: Rect, x: f32, y: f32) -> Option<usize> {
    let (left, top) = box_origin(notes);
    let list = Rect::new(left, top + TIPS_HEIGHT + BOX_HEIGHT, WIDTH, list_height(lyric_box));
    if !list.contains(x, y) {
        return None;
    }
    let index = ((y - list.y) / ITEM_HEIGHT) as usize;
    (index < lyric_box.suggestions.len()).then_some(index)
}

fn field(notes: Rect) -> Rect {
    let (x, y) = box_origin(notes);
    Rect::new(x, y + TIPS_HEIGHT, WIDTH, BOX_HEIGHT)
}

/// The committed text the field shows: none while an input method composes over the whole
/// selected text, which the composition replaces.
fn shown_text<'a>(lyric_box: &'a LyricBox, preedit: Option<&str>) -> &'a str {
    if lyric_box.all_selected && preedit.is_some() {
        ""
    } else {
        &lyric_box.text
    }
}

/// The caret after the text and `preedit`, where the input method puts its candidate window.
pub fn caret_bounds(lyric_box: &LyricBox, notes: Rect, preedit: Option<&str>, measure: &dyn Fn(&str, f32) -> f32) -> Rect {
    let field = field(notes);
    let text_x = field.x + BOX_BORDER + BOX_PADDING.0;
    let width = measure(shown_text(lyric_box, preedit), FONT_SIZE) + preedit.map_or(0.0, |preedit| measure(preedit, FONT_SIZE));
    Rect::new(text_x + width, field.y + CARET_INSET, 1.0, BOX_HEIGHT - 2.0 * CARET_INSET)
}

/// `preedit` is the input method's composition, underlined at the caret as `TextPresenter`
/// draws `PreeditText`.
pub fn paint(
    draw: &mut DrawList,
    lyric_box: &LyricBox,
    preedit: Option<&str>,
    notes: Rect,
    theme: &Theme,
    strings: &Strings,
    measure: &dyn Fn(&str, f32) -> f32,
) {
    let mut layer = Layer::default();
    let whole = bounds(lyric_box, notes);
    let (x, y) = (whole.x, whole.y);
    let list_height = list_height(lyric_box);
    let (blur, spread, color) = SHADOW;
    layer.ops.push(DrawOp::Shadow { rect: whole, color: gpui::rgba(color), blur, spread });
    layer.rect(whole, theme.background);

    let text_top = |top: f32, height: f32| top + ((height - line_height(FONT_SIZE)) / 2.0).round();
    let tips_top = y + TIPS_MARGIN + ((TIPS_LINE_HEIGHT - line_height(FONT_SIZE)) / 2.0).round();
    layer.text(x + TIPS_MARGIN, tips_top, strings.get("tip.lyricbox.prev"), FONT_SIZE, theme.foreground);
    let next = strings.get("tip.lyricbox.next");
    layer.text(x + WIDTH - TIPS_MARGIN - measure(next, FONT_SIZE), tips_top, next, FONT_SIZE, theme.foreground);
    if lyric_box.is_alias_box() {
        let alias_tip = strings.get("tip.aliasbox");
        layer.text(x + ((WIDTH - measure(alias_tip, FONT_SIZE)) / 2.0).round(), tips_top, alias_tip, FONT_SIZE, theme.foreground);
    }

    let field = field(notes);
    layer.ops.push(DrawOp::Quad {
        rect: field,
        color: theme.background,
        radius: Corners::default(),
        border: Some((FOCUS_BORDER, theme.system_accent)),
    });
    let text_x = field.x + BOX_BORDER + BOX_PADDING.0;
    let field_text_top = text_top(field.y, BOX_HEIGHT);
    let line = |x: f32, width: f32| Rect::new(x, field.y + CARET_INSET, width, BOX_HEIGHT - 2.0 * CARET_INSET);
    if lyric_box.all_selected && !lyric_box.text.is_empty() && preedit.is_none() {
        layer.rect(line(text_x, measure(&lyric_box.text, FONT_SIZE)), theme.system_accent);
        layer.text(text_x, field_text_top, lyric_box.text.clone(), FONT_SIZE, crate::theme::white());
    } else {
        let text = shown_text(lyric_box, preedit);
        let text_width = measure(text, FONT_SIZE);
        layer.text(text_x, field_text_top, text.to_string(), FONT_SIZE, theme.foreground);
        let mut caret_x = text_x + text_width;
        if let Some(preedit) = preedit {
            let preedit_width = measure(preedit, FONT_SIZE);
            layer.text(caret_x, field_text_top, preedit.to_string(), FONT_SIZE, theme.foreground);
            layer.rect(Rect::new(caret_x, field_text_top + line_height(FONT_SIZE) - UNDERLINE_RISE, preedit_width, 1.0), theme.foreground);
            caret_x += preedit_width;
        }
        layer.rect(line(caret_x, 1.0), theme.foreground);
    }

    let list_top = field.y + BOX_HEIGHT;
    let mut list = Layer::clipped(Rect::new(x, list_top, WIDTH, list_height));
    for (index, suggestion) in lyric_box.suggestions.iter().enumerate() {
        let item_top = list_top + index as f32 * ITEM_HEIGHT;
        list.text(x + ITEM_MARGIN, text_top(item_top, ITEM_HEIGHT), suggestion.alias.clone(), FONT_SIZE, theme.foreground);
        let source = match &suggestion.source {
            Source::None => continue,
            Source::Text(text) => text.as_str(),
            Source::Phonetic => strings.get("oto.phonetic"),
        };
        let source_x = x + WIDTH - ITEM_MARGIN - measure(source, SOURCE_SIZE);
        let source_top = item_top + ((ITEM_HEIGHT - line_height(SOURCE_SIZE)) / 2.0).round();
        list.text(source_x, source_top, source.to_string(), SOURCE_SIZE, theme.foreground);
    }
    draw.layers.push(layer);
    draw.layers.push(list);
}
