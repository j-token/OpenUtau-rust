//! `Controls/YamlEditor`: a YAML file the app reads, in a code editor with line numbers, the
//! problems found in it, and Revert and Save. Errors, which keep OpenUtau from loading the file,
//! block saving; warnings, parts OpenUtau ignores, do not.
//!
//! The TextMate grammar is followed for keys, plain and quoted values, numbers, booleans, null,
//! comments, anchors, aliases, tags, block scalars and flow collections, with quoted values and
//! flow collections going on over lines. Tips show over the colored span under the pointer.

use std::ops::Range;
use std::path::{Path, PathBuf};

use gpui::{div, point, prelude::*, px, size, Bounds, Div, KeyDownEvent, Pixels, Rgba, ScrollHandle, SharedString, Window};
use openutau_classic::VoicebankConfig;
use openutau_diffsinger::config::DsConfig;

use super::text_box::{TextBox, TextBoxKey};
use super::yaml_validator::{self, Diagnostic, DiagnosticKind, Field, KeyTip, Mark, Shape, Suggestion};
use super::widgets::{bounds_probe, label, lines_tip, scroll_indicator, stroke, text_width, tip_box, BoundsCell, Look, TipLine, FONT_SIZE};
use crate::theme::UiFont;

const CODE_FONT: &str = "Cascadia Mono";
const CODE_FONT_SIZE: f32 = 13.0;
/// Measured on the original: the only pitch that puts each of 13 lines on the pixel row it has
/// there is between 17.55 and 17.5625 px.
const LINE_HEIGHT: f32 = 17.556;
const CRLF: &str = "\r\n";
/// The editor's `Padding="4,0,0,0"`.
const PADDING_LEFT: f32 = 4.0;
/// AvaloniaEdit's line number margin shows at least two digits.
const MIN_NUMBER_DIGITS: usize = 2;
/// The dotted line margin after the line numbers: 2 px of space on each side of a 1 px line.
const SEPARATOR_MARGIN: f32 = 2.0;
const INDENTATION_SIZE: usize = 2;
const BORDER: f32 = 1.0;
/// `ListBoxItem` padding of the problem list.
const PROBLEM_PADDING: (f32, f32) = (8.0, 2.0);
/// Measured on the original: its one row list is 24 px tall, the text 2 px from the top.
const PROBLEM_LIST_PADDING_BOTTOM: f32 = 4.0;
/// The problem list's `MaxHeight="120"`.
const PROBLEM_LIST_MAX_HEIGHT: f32 = 120.0;
/// `DiagnosticRenderer`: a zigzag 2 px high in steps 2 px wide.
const SQUIGGLE_STEP: f32 = 2.0;
pub const BUTTON_MIN_WIDTH: f32 = 80.0;
/// Measured on the original's completion list: its size, the height of a row, and where the
/// text starts in a row, after the room for an icon.
const COMPLETION_SIZE: (f32, f32) = (175.0, 225.0);
const COMPLETION_ROW_HEIGHT: f32 = 24.0;
const COMPLETION_TEXT_LEFT: f32 = 22.0;
/// The list is at least `COMPLETION_SIZE.0` wide, and wider for a long item, ending this far
/// after its text.
const COMPLETION_TEXT_RIGHT: f32 = 5.0;
/// Measured on the original: the list's border starts 2 px above the bottom of the line.
const COMPLETION_RISE: f32 = 2.0;
/// The `MaxWidth` of a key's tip, and the padding and border of the box it shows in beside the
/// list, as measured on the original.
const KEY_TIP_MAX_WIDTH: f32 = 420.0;
const COMPLETION_TIP_PADDING: (f32, f32, f32, f32) = (4.0, 3.0, 4.0, 2.0);
const COMPLETION_TIP_BORDER: (u32, u32) = (0xD6D6D6, 0x404040);
const UTF8_BOM: char = '\u{feff}';

pub fn error_color() -> Rgba {
    gpui::rgb(0xE51400)
}

fn warning_color() -> Rgba {
    gpui::rgb(0xD48B00)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Schema {
    #[default]
    Character,
    DsConfig,
}

fn from_yaml_error(kind: DiagnosticKind, error: &serde_yaml::Error) -> Diagnostic {
    let (line, column) = error.location().map_or((1, 1), |l| (l.line(), l.column()));
    Diagnostic {
        kind,
        path: String::new(),
        detail: without_location(&error.to_string()),
        start: Mark { line, column },
        end: Mark { line, column: column + 1 },
        is_error: true,
    }
}

fn describe(diagnostic: &Diagnostic, look: &Look) -> String {
    let key = match diagnostic.kind {
        DiagnosticKind::Syntax => "yamleditor.syntax",
        DiagnosticKind::UnknownKey => "yamleditor.unknownkey",
        DiagnosticKind::WrongType => "yamleditor.wrongtype",
        DiagnosticKind::Invalid => return diagnostic.detail.clone(),
    };
    look.get(key).replace("{0}", &diagnostic.detail)
}

/// serde_yaml puts "at line L column C" into its messages; the problem list shows it apart.
fn without_location(message: &str) -> String {
    let Some(start) = message.find(" at line ") else {
        return message.to_string();
    };
    let rest = &message[start + " at line ".len()..];
    let location_end = rest
        .find(" column ")
        .map(|i| i + " column ".len())
        .map(|i| i + rest[i..].find(|c: char| !c.is_ascii_digit()).unwrap_or(rest.len() - i))
        .unwrap_or(0);
    format!("{}{}", &message[..start], &rest[location_end..])
}

/// The problems of the text, and the keys that have tips.
fn validate(text: &str, schema: Schema) -> (Vec<Diagnostic>, Vec<KeyTip>) {
    if let Err(e) = serde_yaml::from_str::<serde_yaml::Value>(text) {
        return (vec![from_yaml_error(DiagnosticKind::Syntax, &e)], Vec::new());
    }
    let (shape, loaded) = match schema {
        Schema::Character => (&*yaml_validator::VOICEBANK_CONFIG, VoicebankConfig::load_str(text).map(|_| ())),
        Schema::DsConfig => (&*yaml_validator::DS_CONFIG, DsConfig::parse(text).map(|_| ())),
    };
    let reader_error = loaded.err().map(|error| match error.downcast_ref::<serde_yaml::Error>() {
        Some(yaml_error) => from_yaml_error(DiagnosticKind::Invalid, yaml_error),
        None => Diagnostic {
            kind: DiagnosticKind::Invalid,
            path: String::new(),
            detail: format!("{error:#}"),
            start: Mark { line: 1, column: 1 },
            end: Mark { line: 1, column: 2 },
            is_error: true,
        },
    });
    let root = yaml_validator::parse(text);
    let tips = root.as_ref().map(|root| yaml_validator::key_tips(root, shape)).unwrap_or_default();
    (yaml_validator::validate(root.as_ref(), shape, reader_error), tips)
}

#[derive(Default)]
pub struct YamlEditor {
    path: PathBuf,
    schema: Schema,
    pub buffer: TextBox,
    saved_text: String,
    has_bom: bool,
    problems: Vec<Diagnostic>,
    key_tips: Vec<KeyTip>,
    /// The row of the problem list last clicked.
    selected_problem: Option<usize>,
    validated_text: Option<String>,
    pub scroll: ScrollHandle,
    /// The code area, for placing clicks and the input method's window.
    pub probe: BoundsCell,
    completion: Option<Completion>,
}

/// AvaloniaEdit's `CompletionWindow`: suggestions replacing the text from `start` to the caret,
/// filtered by that text.
struct Completion {
    start: usize,
    items: Vec<Suggestion>,
    /// The items that match the typed text.
    shown: Vec<usize>,
    /// The row of `shown` that Enter or Tab takes.
    selected: usize,
    scroll: ScrollHandle,
}

/// `CompletionList.GetMatchQuality`, without its camel case matching: 0 is no match.
fn match_quality(item: &str, query: &str) -> u8 {
    let (item_lower, query_lower) = (item.to_lowercase(), query.to_lowercase());
    if item == query {
        8
    } else if item_lower == query_lower {
        7
    } else if item.starts_with(query) {
        6
    } else if item_lower.starts_with(&query_lower) {
        5
    } else if item.contains(query) {
        2
    } else if item_lower.contains(&query_lower) {
        1
    } else {
        0
    }
}

impl YamlEditor {
    /// Opens `path`, or an empty document if it does not exist yet.
    pub fn load(path: PathBuf, schema: Schema) -> YamlEditor {
        let mut editor = YamlEditor { path, schema, ..Default::default() };
        editor.saved_text = editor.read_file();
        editor.buffer = TextBox::multiline(&editor.saved_text);
        editor.revalidate();
        editor
    }

    fn read_file(&mut self) -> String {
        let Ok(bytes) = std::fs::read(&self.path) else {
            self.has_bom = false;
            return String::new();
        };
        let text = String::from_utf8_lossy(&bytes);
        self.has_bom = text.starts_with(UTF8_BOM);
        text.strip_prefix(UTF8_BOM).unwrap_or(&text).to_string()
    }

    pub fn file_name(&self) -> String {
        self.path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn is_dirty(&self) -> bool {
        self.buffer.text != self.saved_text
    }

    pub fn has_errors(&self) -> bool {
        self.problems.iter().any(|p| p.is_error)
    }

    pub fn can_save(&self) -> bool {
        self.is_dirty() && !self.has_errors()
    }

    /// Validates the text if it changed since the last time.
    pub fn revalidate(&mut self) {
        if self.validated_text.as_deref() == Some(self.buffer.text.as_str()) {
            return;
        }
        (self.problems, self.key_tips) = validate(&self.buffer.text, self.schema);
        self.selected_problem = None;
        self.validated_text = Some(self.buffer.text.clone());
    }

    /// Writes the text, keeping the file's byte order mark. A text with errors is not written:
    /// the first error is selected instead, and this returns `Ok(false)`.
    pub fn save(&mut self) -> anyhow::Result<bool> {
        self.revalidate();
        if let Some(first_error) = self.problems.iter().position(|p| p.is_error) {
            self.select_problem(first_error);
            return Ok(false);
        }
        let text = self.buffer.text.clone();
        let mut bytes = Vec::with_capacity(text.len() + UTF8_BOM.len_utf8());
        if self.has_bom {
            bytes.extend_from_slice(UTF8_BOM.to_string().as_bytes());
        }
        bytes.extend_from_slice(text.as_bytes());
        std::fs::write(&self.path, bytes)?;
        self.saved_text = text;
        Ok(true)
    }

    pub fn revert(&mut self) {
        self.saved_text = self.read_file();
        let focused = self.buffer.focused;
        self.buffer = TextBox::multiline(&self.saved_text);
        self.buffer.focused = focused;
        self.completion = None;
        self.revalidate();
    }

    /// `OnProblemSelected`: selects the problem's text and highlights its row.
    pub fn select_problem(&mut self, index: usize) {
        let Some(problem) = self.problems.get(index) else {
            return;
        };
        let (start, end) = offsets_of(&self.buffer.text, problem);
        self.selected_problem = Some(index);
        self.completion = None;
        self.buffer.move_caret(start, false);
        self.buffer.move_caret(end, true);
        self.buffer.focused = true;
        self.scroll_to_caret();
    }

    fn shape(&self) -> &'static Shape {
        match self.schema {
            Schema::Character => &yaml_validator::VOICEBANK_CONFIG,
            Schema::DsConfig => &yaml_validator::DS_CONFIG,
        }
    }

    /// `ShowSuggestions`: opens the suggestions for the caret. When `typing`, a single suggestion
    /// that is already typed is not shown.
    pub fn show_suggestions(&mut self, typing: bool) {
        if self.completion.is_some() {
            return;
        }
        let text = &self.buffer.text;
        let caret = self.buffer.caret();
        let lines = line_ranges(text);
        let line_number = line_index(&lines, caret);
        let line = lines[line_number].clone();
        let column = text[line.start..caret].chars().count() + 1;
        let Some(suggestions) = yaml_validator::suggest_at(text, self.shape(), line_number + 1, column) else {
            return;
        };
        let start = line.start + text[line.clone()].char_indices().nth(suggestions.start_column - 1).map_or(line.len(), |(i, _)| i);
        let typed = &text[start..caret];
        let typed_lower = typed.to_lowercase();
        let items: Vec<Suggestion> = suggestions.items.into_iter().filter(|item| item.text().to_lowercase().contains(&typed_lower)).collect();
        if items.is_empty() || (typing && items.len() == 1 && items[0].text() == typed) {
            return;
        }
        let selected = items.iter().position(|item| item.text().to_lowercase().starts_with(&typed_lower)).unwrap_or(0);
        let completion = Completion { start, shown: (0..items.len()).collect(), items, selected, scroll: ScrollHandle::new() };
        completion.scroll.scroll_to_item(selected);
        self.completion = Some(completion);
    }

    pub fn close_completion(&mut self) {
        self.completion = None;
    }

    /// `OnTextEntered`: typing a key or a value, a new line, or a space after "key:" or "-"
    /// suggests what can follow.
    pub fn text_entered(&mut self, entered: &str) {
        self.revalidate();
        self.filter_completion();
        if entered.contains(['\n', '\r']) {
            self.show_suggestions(true);
            return;
        }
        let Some(last) = entered.chars().last() else {
            return;
        };
        let caret = self.buffer.caret();
        let lines = line_ranges(&self.buffer.text);
        let line = lines[line_index(&lines, caret)].clone();
        let before = self.buffer.text[line.start..caret].trim_end();
        let after_marker = last == ' ' && (before.ends_with(':') || before.ends_with('-'));
        if last.is_alphanumeric() || last == '_' || after_marker {
            self.show_suggestions(true);
        }
    }

    /// Filters the open suggestions by the text typed since they opened, and closes them when
    /// the caret leaves that text or nothing matches.
    fn filter_completion(&mut self) {
        let Some(completion) = &mut self.completion else {
            return;
        };
        let caret = self.buffer.caret();
        let typed = self.buffer.text.get(completion.start..caret).filter(|typed| !typed.contains(['\n', '\r']));
        let Some(typed) = typed else {
            self.completion = None;
            return;
        };
        let qualities: Vec<(usize, u8)> =
            completion.items.iter().enumerate().map(|(i, item)| (i, match_quality(item.text(), typed))).filter(|(_, quality)| *quality > 0).collect();
        let Some(best) = qualities.iter().map(|(_, quality)| *quality).max() else {
            self.completion = None;
            return;
        };
        completion.selected = qualities.iter().position(|(_, quality)| *quality == best).unwrap_or(0);
        completion.shown = qualities.into_iter().map(|(i, _)| i).collect();
        completion.scroll.scroll_to_item(completion.selected);
    }

    /// The keys of the open suggestions: moving through them, taking one, or closing them.
    fn completion_key(&mut self, key: &str) -> Option<TextBoxKey> {
        let completion = self.completion.as_mut()?;
        let last = completion.shown.len().saturating_sub(1);
        let page = (COMPLETION_SIZE.1 / COMPLETION_ROW_HEIGHT) as usize;
        completion.selected = match key {
            "up" => completion.selected.saturating_sub(1),
            "down" => (completion.selected + 1).min(last),
            "pageup" => completion.selected.saturating_sub(page),
            "pagedown" => (completion.selected + page).min(last),
            "home" => 0,
            "end" => last,
            "enter" | "tab" => {
                self.take_suggestion();
                return Some(TextBoxKey::Edited);
            }
            "escape" => {
                self.completion = None;
                return Some(TextBoxKey::Moved);
            }
            _ => return None,
        };
        completion.scroll.scroll_to_item(completion.selected);
        Some(TextBoxKey::Moved)
    }

    /// A click on a row selects it; a double click takes it.
    pub fn click_suggestion(&mut self, row: usize, take: bool) {
        let Some(completion) = &mut self.completion else {
            return;
        };
        completion.selected = row.min(completion.shown.len().saturating_sub(1));
        if take {
            self.take_suggestion();
        }
    }

    /// `KeySuggestion.Complete` and `ValueSuggestion.Complete`. A key gets "key: " for a scalar,
    /// a new deeper line for a section, or a new line starting a list item for a list; then what
    /// can follow is suggested.
    fn take_suggestion(&mut self) {
        let Some(completion) = self.completion.take() else {
            return;
        };
        let Some(item) = completion.shown.get(completion.selected).map(|&i| &completion.items[i]) else {
            return;
        };
        let text = &self.buffer.text;
        let caret = self.buffer.caret();
        let lines = line_ranges(text);
        let line_start = lines[line_index(&lines, completion.start)].start;
        let column = text[line_start..completion.start].chars().count();
        let newline = if text.contains(CRLF) { CRLF } else { "\n" };
        let (replacement, is_key) = match item {
            Suggestion::Key(field) => {
                let name = field.name;
                let replacement = match field.shape {
                    Shape::List(_) => format!("{name}:{newline}{}- ", " ".repeat(column)),
                    Shape::Map(_) | Shape::Section(_) => format!("{name}:{newline}{}", " ".repeat(column + 2)),
                    _ => format!("{name}: "),
                };
                (replacement, true)
            }
            Suggestion::Value { text, .. } => (text.clone(), false),
        };
        self.buffer.move_caret(completion.start, false);
        self.buffer.move_caret(caret, true);
        self.buffer.replace_selection(&replacement);
        self.revalidate();
        if is_key {
            self.show_suggestions(false);
        }
    }

    /// The editing keys of a code editor; the others go to the text box.
    pub fn key(&mut self, event: &KeyDownEvent, cx: &mut gpui::App) -> TextBoxKey {
        let typed_before = (self.buffer.caret(), self.buffer.text.len());
        let handled = self.code_key(event, cx);
        if (self.buffer.caret(), self.buffer.text.len()) != typed_before {
            self.filter_completion();
        }
        handled
    }

    fn code_key(&mut self, event: &KeyDownEvent, cx: &mut gpui::App) -> TextBoxKey {
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        if !m.modified() {
            if let Some(handled) = self.completion_key(&keystroke.key) {
                self.scroll_to_caret();
                return handled;
            }
        }
        if keystroke.key == "space" && m.control && !m.shift && !m.alt {
            self.show_suggestions(false);
            return TextBoxKey::Moved;
        }
        let text = &self.buffer.text;
        let caret = self.buffer.caret();
        let lines = line_ranges(text);
        let caret_line = line_index(&lines, caret);
        let line = lines[caret_line].clone();
        let (selection_start, selection_end) = self.buffer.selection();
        let nothing_selected = selection_start == selection_end;
        let handled = match keystroke.key.as_str() {
            "enter" if !m.modified() || m.shift => {
                // AvaloniaEdit breaks lines as the document already does.
                let newline = if text.contains(CRLF) { CRLF } else { "\n" };
                let indentation: String = text[line.clone()].chars().take_while(|c| *c == ' ').collect();
                self.buffer.replace_selection(&format!("{newline}{indentation}"));
                self.revalidate();
                self.show_suggestions(true);
                TextBoxKey::Edited
            }
            "backspace" if nothing_selected && !m.modified() && text[..caret].ends_with(CRLF) => {
                self.buffer.move_caret(caret - CRLF.len(), true);
                self.buffer.replace_selection("");
                TextBoxKey::Edited
            }
            "delete" if nothing_selected && !m.modified() && text[caret..].starts_with(CRLF) => {
                self.buffer.move_caret(caret + CRLF.len(), true);
                self.buffer.replace_selection("");
                TextBoxKey::Edited
            }
            "left" if !m.control && (m.shift || nothing_selected) && text[..caret].ends_with(CRLF) => {
                self.buffer.move_caret(caret - CRLF.len(), m.shift);
                TextBoxKey::Moved
            }
            "right" if !m.control && (m.shift || nothing_selected) && text[caret..].starts_with(CRLF) => {
                self.buffer.move_caret(caret + CRLF.len(), m.shift);
                TextBoxKey::Moved
            }
            "tab" if !m.modified() => {
                let column = text[line.start..caret].chars().count();
                let spaces = INDENTATION_SIZE - column % INDENTATION_SIZE;
                self.buffer.replace_selection(&" ".repeat(spaces));
                TextBoxKey::Edited
            }
            "home" if m.control => {
                self.buffer.move_caret(0, m.shift);
                TextBoxKey::Moved
            }
            "end" if m.control => {
                self.buffer.move_caret(text.len(), m.shift);
                TextBoxKey::Moved
            }
            "home" => {
                let first_text = line.start + text[line.clone()].len() - text[line.clone()].trim_start().len();
                let to = if caret == first_text { line.start } else { first_text };
                self.buffer.move_caret(to, m.shift);
                TextBoxKey::Moved
            }
            "end" => {
                self.buffer.move_caret(line.end, m.shift);
                TextBoxKey::Moved
            }
            "up" | "down" => {
                let target_line = if keystroke.key == "up" { caret_line.checked_sub(1) } else { Some(caret_line + 1).filter(|i| *i < lines.len()) };
                let to = match target_line {
                    Some(target) => {
                        let column = text[line.start..caret].chars().count();
                        let target = lines[target].clone();
                        target.start + text[target.clone()].char_indices().nth(column).map_or(target.len(), |(i, _)| i)
                    }
                    None if keystroke.key == "up" => 0,
                    None => text.len(),
                };
                self.buffer.move_caret(to, m.shift);
                TextBoxKey::Moved
            }
            _ => self.buffer.key(event, cx),
        };
        if handled == TextBoxKey::Edited {
            self.revalidate();
        }
        if handled != TextBoxKey::Ignored {
            self.scroll_to_caret();
        }
        handled
    }

    fn code_left(&self, window: &Window) -> f32 {
        let digits = line_ranges(&self.buffer.text).len().to_string().len().max(MIN_NUMBER_DIGITS);
        BORDER + PADDING_LEFT + digit_width(window) * digits as f32 + 2.0 * SEPARATOR_MARGIN + 1.0
    }

    /// Places the caret nearest to a window point in the code area.
    pub fn click(&mut self, position: gpui::Point<Pixels>, extend: bool, window: &Window) {
        let Some(bounds) = self.probe.get() else {
            return;
        };
        let offset = self.scroll.offset();
        let x = f32::from(position.x - bounds.origin.x - offset.x) - self.code_left(window);
        let y = f32::from(position.y - bounds.origin.y - offset.y) - BORDER;
        let lines = line_ranges(&self.buffer.text);
        let line = lines[((y / LINE_HEIGHT).floor().max(0.0) as usize).min(lines.len() - 1)].clone();
        let text = &self.buffer.text;
        let boundaries = text[line.clone()].char_indices().map(|(i, _)| line.start + i).chain(std::iter::once(line.end));
        let nearest = boundaries
            .map(|offset| (offset, (code_width(window, &text[line.start..offset]) - x).abs()))
            .fold((line.start, f32::MAX), |best, candidate| if candidate.1 < best.1 { candidate } else { best });
        self.buffer.focused = true;
        self.buffer.move_caret(nearest.0, extend);
        self.completion = None;
    }

    /// Scrolls the code area so the caret's line shows.
    fn scroll_to_caret(&mut self) {
        let Some(bounds) = self.probe.get() else {
            return;
        };
        let caret_line = line_index(&line_ranges(&self.buffer.text), self.buffer.caret()) as f32;
        let viewport = f32::from(bounds.size.height) - 2.0 * BORDER;
        let mut offset = self.scroll.offset();
        let top = caret_line * LINE_HEIGHT;
        let scrolled = -f32::from(offset.y);
        if top < scrolled {
            offset.y = px(-top);
        } else if top + LINE_HEIGHT > scrolled + viewport {
            offset.y = px(-(top + LINE_HEIGHT - viewport));
        }
        self.scroll.set_offset(offset);
    }

    /// Where the input method puts its candidate window: under the caret.
    pub fn caret_bounds(&self, window: &Window) -> Option<Bounds<Pixels>> {
        let bounds = self.probe.get()?;
        let text = &self.buffer.text;
        let lines = line_ranges(text);
        let caret = self.buffer.caret();
        let line_number = line_index(&lines, caret);
        let x = self.code_left(window) + code_width(window, &text[lines[line_number].start..caret]);
        let y = BORDER + line_number as f32 * LINE_HEIGHT;
        let origin = bounds.origin + self.scroll.offset() + point(px(x), px(y));
        Some(Bounds { origin, size: size(px(1.0), px(LINE_HEIGHT)) })
    }

    /// The bordered code area with its line numbers.
    pub fn render_code(&self, window: &Window, look: &Look) -> Div {
        let theme = look.theme;
        let text = &self.buffer.text;
        let lines = line_ranges(text);
        let digit = digit_width(window);
        let digits = lines.len().to_string().len().max(MIN_NUMBER_DIGITS);
        let numbers_width = digit * digits as f32;
        let separator_x = BORDER + PADDING_LEFT + numbers_width + SEPARATOR_MARGIN;
        let code_left = self.code_left(window);
        let colors = SyntaxColors::for_theme(theme.is_dark_mode);
        let mut highlighted = highlight_document(&lines.iter().map(|line| &text[line.clone()]).collect::<Vec<_>>(), &colors).into_iter();
        let number_color = gpui::rgb(0x808080);
        let (selection_start, selection_end) = self.buffer.selection();
        let caret = self.buffer.caret();
        let marked = self.buffer.marked();
        let content_width = lines.iter().map(|line| code_width(window, &text[line.clone()])).fold(0.0, f32::max) + code_left + 20.0;

        let document_height = lines.len() as f32 * LINE_HEIGHT;
        let viewport_height = self.probe.get().map_or(0.0, |bounds| f32::from(bounds.size.height) - 2.0 * BORDER);
        let height_below_document = scroll_below_document(document_height, viewport_height);
        let mut content = div().relative().w(px(content_width)).h(px(document_height + height_below_document + 2.0 * BORDER));
        for (index, line) in lines.iter().enumerate() {
            let top = BORDER + index as f32 * LINE_HEIGHT;
            let x_of = |offset: usize| code_left + code_width(window, &text[line.start..offset]);
            let (start, end) = (selection_start.max(line.start), selection_end.min(line.end));
            let selection_covers_break = selection_start <= line.end && line.end < selection_end;
            if self.buffer.focused && (start < end || selection_covers_break) {
                let right = if selection_covers_break { x_of(line.end) + digit } else { x_of(end) };
                content = content.child(
                    div().absolute().left(px(x_of(start))).top(px(top)).w(px(right - x_of(start))).h(px(LINE_HEIGHT)).bg(crate::theme::with_opacity(theme.system_accent, 0.4)),
                );
            }
            content = content
                .child(
                    div()
                        .absolute()
                        .left(px(BORDER + PADDING_LEFT))
                        .top(px(top))
                        .w(px(numbers_width))
                        .h(px(LINE_HEIGHT))
                        .flex()
                        .items_center()
                        .justify_end()
                        .text_color(number_color)
                        .child((index + 1).to_string()),
                )
                .child(
                    div()
                        .absolute()
                        .left(px(code_left))
                        .top(px(top))
                        .h(px(LINE_HEIGHT))
                        .flex()
                        .items_center()
                        .whitespace_nowrap()
                        .children(self.highlighted_spans(line.clone(), index + 1, highlighted.next().unwrap_or_default(), look)),
                );
            if let Some(marked) = marked.as_ref().filter(|m| line.start <= m.start && m.end <= line.end) {
                content = content.child(div().absolute().left(px(x_of(marked.start))).top(px(top + LINE_HEIGHT - 2.0)).w(px(x_of(marked.end) - x_of(marked.start))).h(px(1.0)).bg(theme.foreground));
            }
            if self.buffer.focused && selection_start == selection_end && line_index(&lines, caret) == index {
                content = content.child(div().absolute().left(px(x_of(caret).round())).top(px(top)).w(px(1.0)).h(px(LINE_HEIGHT)).bg(theme.foreground));
            }
        }
        let separator = div().absolute().left(px(separator_x)).top_0().bottom_0().w(px(1.0)).bg(look.base(0.3));
        for problem in &self.problems {
            let color = if problem.is_error { error_color() } else { warning_color() };
            for points in self.squiggles(problem, &lines, code_left, window) {
                content = content.child(div().absolute().inset_0().child(stroke(points, 1.0, color)));
            }
        }

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .bg(theme.background)
            .ui_font(CODE_FONT)
            .text_size(px(CODE_FONT_SIZE))
            .child(bounds_probe(self.probe.clone()))
            .child(div().id("yaml-code").absolute().inset_0().overflow_scroll().track_scroll(&self.scroll).child(content.child(separator)))
            .child(div().absolute().inset_0().child(scroll_indicator(self.scroll.clone())))
            .child(div().absolute().inset_0().border(px(BORDER)).border_color(super::data_grid::border_color(look)))
    }

    /// The colored spans of a line; a span over a known key or a problem has its tip.
    fn highlighted_spans(&self, line: Range<usize>, line_number: usize, colored: Spans, look: &Look) -> Vec<gpui::AnyElement> {
        let mut start = line.start;
        let mut spans = Vec::new();
        for (span, color) in colored {
            let range = start..start + span.len();
            start = range.end;
            let element = div().text_color(color).child(SharedString::from(span));
            let tip = self.tip_lines(range.clone(), line.start, line_number, look);
            spans.push(match tip {
                Some(tip) => element.id(("yaml-span", range.start)).tooltip(lines_tip(look.theme, look.family, tip)).into_any_element(),
                None => element.into_any_element(),
            });
        }
        spans
    }

    /// `OnEditorPointerHover`: help for the key in the span, then the problems over it.
    fn tip_lines(&self, span: Range<usize>, line_start: usize, line_number: usize, look: &Look) -> Option<Vec<TipLine>> {
        let text = &self.buffer.text;
        let trimmed = text[span.clone()].trim_start();
        let first = span.end - trimmed.len();
        let at = Mark { line: line_number, column: text[line_start..first].chars().count() + 1 };
        let key = self.key_tips.iter().find(|tip| tip.start <= at && at < tip.end && !trimmed.is_empty());
        let problems: Vec<&Diagnostic> = self
            .problems
            .iter()
            .filter(|problem| {
                let (start, end) = offsets_of(text, problem);
                start < span.end && first < end
            })
            .collect();
        if key.is_none() && problems.is_empty() {
            return None;
        }
        let mut lines = key.map(|key| key_tip_lines(&key.name, key.field, key.shape, look)).unwrap_or_default();
        for problem in problems {
            let color = problem.is_error.then(error_color);
            lines.push(TipLine { color, ..TipLine::plain(describe(problem, look)) });
        }
        Some(lines)
    }

    /// `DiagnosticRenderer.Draw`: a zigzag under each line of the problem's text.
    fn squiggles(&self, problem: &Diagnostic, lines: &[Range<usize>], code_left: f32, window: &Window) -> Vec<Vec<(f32, f32)>> {
        let (start, end) = offsets_of(&self.buffer.text, problem);
        let mut squiggles = Vec::new();
        for (index, line) in lines.iter().enumerate().filter(|(_, line)| line.start < end && start <= line.end) {
            let (from, to) = (start.max(line.start), end.min(line.end));
            if to <= from {
                continue;
            }
            let left = code_left + code_width(window, &self.buffer.text[line.start..from]);
            let right = code_left + code_width(window, &self.buffer.text[line.start..to]);
            let y = BORDER + (index + 1) as f32 * LINE_HEIGHT - 1.0;
            let mut points = vec![(left, y)];
            let mut x = left + SQUIGGLE_STEP;
            let mut raised = true;
            while x <= right + SQUIGGLE_STEP {
                points.push((x, if raised { y - SQUIGGLE_STEP } else { y }));
                raised = !raised;
                x += SQUIGGLE_STEP;
            }
            squiggles.push(points);
        }
        squiggles
    }

    /// The problem list under the code, while there are problems: errors in red, warnings in
    /// the text color. It scrolls past `PROBLEM_LIST_MAX_HEIGHT`.
    /// The open suggestions under the start of their text, with the selected one's tip beside
    /// them. `on_row` handles a press on a row.
    pub fn render_completion(&self, window: &Window, look: &Look, mut on_row: impl FnMut(usize) -> ProblemClick) -> Option<gpui::AnyElement> {
        let completion = self.completion.as_ref()?;
        let bounds = self.probe.get()?;
        let theme = look.theme;
        let text = &self.buffer.text;
        let lines = line_ranges(text);
        let line_number = line_index(&lines, completion.start);
        let x = self.code_left(window) + code_width(window, &text[lines[line_number].start..completion.start]) - BORDER;
        let y = BORDER + (line_number + 1) as f32 * LINE_HEIGHT - COMPLETION_RISE;
        let origin = bounds.origin + self.scroll.offset() + point(px(x), px(y));
        let (list_background, selected_background) = if theme.is_dark_mode {
            (gpui::rgb(0x2B2B2B), crate::theme::with_opacity(theme.system_accent, 0.6))
        } else {
            (gpui::rgb(0xF0F0F0), gpui::rgb(0xAFD2EE))
        };

        let widest_text = completion.shown.iter().map(|&item| text_width(window, completion.items[item].text(), FONT_SIZE, look.family).ceil()).fold(0.0, f32::max);
        let list_width = COMPLETION_SIZE.0.max(COMPLETION_TEXT_LEFT + widest_text + COMPLETION_TEXT_RIGHT);

        let rows = completion.shown.iter().enumerate().map(|(row, &item)| {
            let background = if row == completion.selected { selected_background } else { list_background };
            div()
                .id(("yaml-suggestion", row))
                .flex_none()
                .h(px(COMPLETION_ROW_HEIGHT))
                .pl(px(COMPLETION_TEXT_LEFT))
                .flex()
                .items_center()
                .bg(background)
                .whitespace_nowrap()
                .child(label(completion.items[item].text().to_string(), FONT_SIZE, theme.foreground))
                .on_mouse_down(gpui::MouseButton::Left, on_row(row))
        });
        let list = div()
            .relative()
            .border_1()
            .border_color(theme.background)
            .child(
                div()
                    .id("yaml-suggestions")
                    .w(px(list_width))
                    .max_h(px(COMPLETION_SIZE.1))
                    .bg(list_background)
                    .flex()
                    .flex_col()
                    .overflow_y_scroll()
                    .track_scroll(&completion.scroll)
                    .ui_font(look.family)
                    .children(rows),
            )
            .child(div().absolute().inset_0().child(scroll_indicator(completion.scroll.clone())));

        let tip = completion.shown.get(completion.selected).and_then(|&item| match &completion.items[item] {
            Suggestion::Key(field) => Some(key_tip_lines(field.name, Some(field), &field.shape, look)),
            Suggestion::Value { description: Some(description), .. } => Some(vec![TipLine::plain(description.clone())]),
            Suggestion::Value { description: None, .. } => None,
        });
        let selected_top = BORDER + completion.selected as f32 * COMPLETION_ROW_HEIGHT + f32::from(completion.scroll.offset().y);
        let (left, _, right, _) = COMPLETION_TIP_PADDING;
        let border = if theme.is_dark_mode { COMPLETION_TIP_BORDER.1 } else { COMPLETION_TIP_BORDER.0 };
        let tip = tip.map(|lines| {
            tip_box(theme, look.family, &lines, KEY_TIP_MAX_WIDTH, COMPLETION_TIP_PADDING, window)
                .border_color(gpui::rgb(border))
                .max_w(px(KEY_TIP_MAX_WIDTH + left + right + 2.0))
                .mt(px(selected_top.max(0.0)))
                .ml(px(1.0))
        });
        let popup = div().occlude().flex().items_start().ui_font(look.family).child(list).children(tip);
        Some(gpui::deferred(gpui::anchored().position(origin).snap_to_window().child(popup)).with_priority(1).into_any_element())
    }

    pub fn render_problems(&self, look: &Look, mut on_select: impl FnMut(usize) -> ProblemClick) -> Option<Div> {
        if self.problems.is_empty() {
            return None;
        }
        let rows = self.problems.iter().enumerate().map(|(index, problem)| {
            let text = format!("{}:{}  {}", problem.start.line, problem.start.column, describe(problem, look));
            let color = if problem.is_error { error_color() } else { look.theme.foreground };
            let row = div()
                .id(("yaml-problem", index))
                .px(px(PROBLEM_PADDING.0))
                .py(px(PROBLEM_PADDING.1))
                .overflow_hidden()
                .on_mouse_down(gpui::MouseButton::Left, on_select(index))
                .child(label(text, FONT_SIZE, color));
            if self.selected_problem == Some(index) {
                row.bg(super::data_grid::selected_background(look, true))
            } else {
                row.hover(|style| style.bg(super::data_grid::hover_background(look)))
            }
        });
        Some(
            div()
                .flex_none()
                .border_l(px(BORDER))
                .border_r(px(BORDER))
                .border_b(px(BORDER))
                .border_color(super::data_grid::border_color(look))
                .bg(look.theme.palette.background_pointer_over)
                .child(div().id("yaml-problems").max_h(px(PROBLEM_LIST_MAX_HEIGHT - 2.0 * BORDER)).overflow_y_scroll().pb(px(PROBLEM_LIST_PADDING_BOTTOM)).children(rows)),
        )
    }

    /// `ShowDiagnostics`.
    pub fn status_text(&self, look: &Look) -> String {
        let errors = self.problems.iter().filter(|p| p.is_error).count();
        if errors > 0 {
            look.get("yamleditor.errors").replace("{0}", &errors.to_string()).replace("{1}", &(self.problems.len() - errors).to_string())
        } else if !self.problems.is_empty() {
            look.get("yamleditor.warnings").replace("{0}", &self.problems.len().to_string())
        } else {
            look.get("yamleditor.noproblems").to_string()
        }
    }
}

/// `KeyTip`: the key's name, its description, and what its value looks like.
fn key_tip_lines(name: &str, field: Option<&Field>, shape: &Shape, look: &Look) -> Vec<TipLine> {
    let mut lines = vec![TipLine { semibold: true, ..TipLine::plain(name.to_string()) }];
    if let Some(description) = field.map(|field| field.description).filter(|d| !d.is_empty()) {
        lines.push(TipLine::plain(description));
    }
    let mut value = look.get("yamleditor.value").replace("{0}", &describe_type(shape, look));
    if let Some(default) = field.and_then(|field| field.default) {
        value += &format!(" · {}", look.get("yamleditor.default").replace("{0}", default));
    }
    lines.push(TipLine { opacity: 0.7, ..TipLine::plain(value) });
    lines
}

/// `DescribeType`: what a value looks like in YAML, e.g. "list of text".
fn describe_type(shape: &Shape, look: &Look) -> String {
    match shape {
        Shape::Text => look.get("yamleditor.type.text").to_string(),
        Shape::Bool => look.get("yamleditor.type.bool").to_string(),
        Shape::Choice(names) => look.get("yamleditor.type.choice").replace("{0}", &names.join(", ")),
        Shape::Number => look.get("yamleditor.type.number").to_string(),
        Shape::Integer => look.get("yamleditor.type.integer").to_string(),
        Shape::Map(value) => look.get("yamleditor.type.map").replace("{0}", &describe_type(value, look)),
        Shape::List(item) => look.get("yamleditor.type.list").replace("{0}", &describe_type(item, look)),
        Shape::Section(_) => look.get("yamleditor.type.section").to_string(),
    }
}

pub type ProblemClick = Box<dyn Fn(&gpui::MouseDownEvent, &mut Window, &mut gpui::App)>;

/// `OffsetsOf`: the byte range of a problem, clamped to the text; an empty one runs to the end
/// of its line.
fn offsets_of(text: &str, problem: &Diagnostic) -> (usize, usize) {
    let lines = line_ranges(text);
    let offset = |mark: Mark| {
        let line = lines[mark.line.clamp(1, lines.len()) - 1].clone();
        let line_text = &text[line.clone()];
        line.start + line_text.char_indices().nth(mark.column.saturating_sub(1)).map_or(line_text.len(), |(i, _)| i)
    };
    let start = offset(problem.start);
    let end = offset(problem.end).max(start);
    if end > start {
        return (start, end);
    }
    (start, lines[line_index(&lines, start)].end)
}

fn digit_width(window: &Window) -> f32 {
    code_width(window, "0")
}

fn code_width(window: &Window, text: &str) -> f32 {
    text_width(window, text, CODE_FONT_SIZE, CODE_FONT)
}

/// The byte range of each line, without its line break, `\r\n` or `\n`.
fn line_ranges(text: &str) -> Vec<Range<usize>> {
    let mut lines = Vec::new();
    let mut start = 0;
    for (index, _) in text.match_indices('\n') {
        let end = if text[start..index].ends_with('\r') { index - 1 } else { index };
        lines.push(start..end);
        start = index + 1;
    }
    lines.push(start..text.len());
    lines
}

fn line_index(lines: &[Range<usize>], offset: usize) -> usize {
    lines.iter().rposition(|line| line.start <= offset).unwrap_or(0)
}

/// The colors the original's Light+ and Dark+ TextMate themes give the scopes of the YAML
/// grammar, read from the themes TextMateSharp embeds.
struct SyntaxColors {
    plain: Rgba,
    /// `entity.name.tag`.
    key: Rgba,
    /// `string.unquoted.plain.out` and `string.quoted.single`.
    value: Rgba,
    /// `string.quoted.double`.
    double_quoted: Rgba,
    /// `constant.numeric`.
    number: Rgba,
    /// `constant.language`: booleans and null; also `storage`, of tags and chomping indicators.
    constant: Rgba,
    comment: Rgba,
    /// `keyword.control`: `&`, `*` and block scalar indicators.
    keyword: Rgba,
    /// `entity.name.type`: anchor names.
    anchor: Rgba,
    /// `variable`: alias names.
    alias: Rgba,
}

impl SyntaxColors {
    fn for_theme(is_dark: bool) -> SyntaxColors {
        if is_dark {
            SyntaxColors {
                plain: gpui::rgb(0xD4D4D4),
                key: gpui::rgb(0x569CD6),
                value: gpui::rgb(0xCE9178),
                double_quoted: gpui::rgb(0xCE9178),
                number: gpui::rgb(0xB5CEA8),
                constant: gpui::rgb(0x569CD6),
                comment: gpui::rgb(0x6A9955),
                keyword: gpui::rgb(0xC586C0),
                anchor: gpui::rgb(0x4EC9B0),
                alias: gpui::rgb(0x9CDCFE),
            }
        } else {
            SyntaxColors {
                plain: gpui::rgb(0x000000),
                key: gpui::rgb(0x800000),
                value: gpui::rgb(0x0000FF),
                double_quoted: gpui::rgb(0xA31515),
                number: gpui::rgb(0x098658),
                constant: gpui::rgb(0x0000FF),
                comment: gpui::rgb(0x008000),
                keyword: gpui::rgb(0xAF00DB),
                anchor: gpui::rgb(0x267F99),
                alias: gpui::rgb(0x001080),
            }
        }
    }
}

/// The grammar's `flow-scalar-plain-out-implicit-type`: a whole plain scalar that reads as null,
/// a boolean (YAML 1.1's yes/no/on/off included) or a number.
fn implicit_type_color(scalar: &str, colors: &SyntaxColors) -> Option<Rgba> {
    static NULL_OR_BOOLEAN: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(r"^(?:null|Null|NULL|~|y|Y|yes|Yes|YES|n|N|no|No|NO|true|True|TRUE|false|False|FALSE|on|On|ON|off|Off|OFF|=|<<)$").unwrap()
    });
    static NUMBER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| {
        regex::Regex::new(
            r"^(?:[-+]?0b[0-1_]+|[-+]?0[0-7_]+|[-+]?(?:0|[1-9][0-9_]*)|[-+]?0x[0-9a-fA-F_]+|[-+]?[1-9][0-9_]*(?::[0-5]?[0-9])+|[-+]?(?:[0-9][0-9_]*)?\.[0-9.]*(?:[eE][-+][0-9]+)?|[-+]?[0-9][0-9_]*(?::[0-5]?[0-9])+\.[0-9_]*|[-+]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$",
        )
        .unwrap()
    });
    if NULL_OR_BOOLEAN.is_match(scalar) {
        Some(colors.constant)
    } else if NUMBER.is_match(scalar) {
        Some(colors.number)
    } else {
        None
    }
}

fn scalar_color(scalar: &str, colors: &SyntaxColors) -> Rgba {
    if scalar.starts_with('"') {
        colors.double_quoted
    } else if scalar.starts_with('\'') {
        colors.value
    } else {
        implicit_type_color(scalar, colors).unwrap_or(colors.value)
    }
}

/// Where a quoted value ends, past its closing quote, so a `#` inside the quotes is not taken
/// for a comment; 0 for a plain value. `''` inside single quotes is an escaped quote.
fn quoted_scalar_end(value: &str) -> usize {
    let trimmed = value.trim_start();
    let start = value.len() - trimmed.len();
    let mut chars = trimmed.char_indices().peekable();
    let Some((_, quote @ ('\'' | '"'))) = chars.next() else {
        return 0;
    };
    while let Some((i, c)) = chars.next() {
        if quote == '"' && c == '\\' {
            chars.next();
        } else if c == quote {
            if quote == '\'' && chars.peek().is_some_and(|&(_, next)| next == '\'') {
                chars.next();
            } else {
                return start + i + 1;
            }
        }
    }
    value.len()
}

/// AvaloniaEdit's `AllowScrollBelowDocument`, on by default: the extent grows by the shown part
/// of the document less a line, so the view scrolls until one line is left at the top.
fn scroll_below_document(document_height: f32, viewport_height: f32) -> f32 {
    (document_height.min(viewport_height) - LINE_HEIGHT).max(0.0)
}

/// The grammar's block scalar header: `|` or `>`, an indentation indicator and a chomping
/// indicator.
static BLOCK_HEADER: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"^([|>])([1-9])?([-+])?(\s*)$").unwrap());

const FLOW_INDICATORS: [char; 5] = [',', '[', ']', '{', '}'];

/// What a line leaves open for the next: a quoted scalar, and flow collections.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct LineState {
    quote: Option<char>,
    flow_depth: usize,
}

type Spans = Vec<(String, Rgba)>;

fn push_span(spans: &mut Spans, text: &str, color: Rgba) {
    if !text.is_empty() {
        spans.push((text.to_string(), color));
    }
}

/// The spans of every line, carrying quoted scalars and flow collections across lines.
fn highlight_document(lines: &[&str], colors: &SyntaxColors) -> Vec<Spans> {
    let block_text = block_scalar_lines(lines);
    let mut state = LineState::default();
    lines
        .iter()
        .zip(block_text)
        .map(|(line, is_block_text)| if is_block_text { vec![(line.to_string(), colors.value)] } else { highlight(line, &mut state, colors) })
        .collect()
}

/// A quoted scalar from `start` of `text`, which begins with its opening quote or continues it
/// from the line before; the length up to its closing quote, or `None` when the line ends inside.
/// The grammar's escape scopes get no color of their own in the original's theme, so escapes
/// only keep a quote from closing the scalar.
fn quoted_spans(text: &str, start: usize, quote: char, colors: &SyntaxColors, spans: &mut Spans) -> Option<usize> {
    let string_color = if quote == '"' { colors.double_quoted } else { colors.value };
    let mut chars = text[start..].char_indices().map(|(i, c)| (start + i, c)).peekable();
    while let Some((i, c)) = chars.next() {
        let is_escape = match quote {
            '"' => c == '\\',
            _ => c == '\'' && chars.peek().is_some_and(|&(_, next)| next == '\''),
        };
        if is_escape {
            chars.next();
        } else if c == quote {
            push_span(spans, &text[..i + 1], string_color);
            return Some(i + 1);
        }
    }
    push_span(spans, text, string_color);
    None
}

/// Spaces, then a comment or text the grammar leaves plain.
fn trailing_spans(text: &str, colors: &SyntaxColors, spans: &mut Spans) {
    let trimmed = text.trim_start();
    push_span(spans, &text[..text.len() - trimmed.len()], colors.plain);
    push_span(spans, trimmed, if trimmed.starts_with('#') { colors.comment } else { colors.plain });
}

/// An anchor (`&name`), alias (`*name`) or tag (`!tag`) at the start of `text`; its length.
fn property_spans(text: &str, stops: &[char], colors: &SyntaxColors, spans: &mut Spans) -> usize {
    let end = text.find(|c: char| c.is_whitespace() || stops.contains(&c)).unwrap_or(text.len());
    let token = &text[..end];
    if let Some(name) = token.strip_prefix('&') {
        push_span(spans, "&", colors.keyword);
        push_span(spans, name, colors.anchor);
    } else if let Some(name) = token.strip_prefix('*') {
        push_span(spans, "*", colors.keyword);
        push_span(spans, name, colors.alias);
    } else {
        push_span(spans, token, colors.constant);
    }
    end
}

/// Whether `text` starts with a `:` that separates a key from its value in a flow collection.
fn is_flow_separator(text: &str) -> bool {
    text.strip_prefix(':').is_some_and(|after| after.chars().next().is_none_or(|c| c.is_whitespace() || FLOW_INDICATORS.contains(&c)))
}

/// The grammar's `flow-collection`, from wherever the line is in it: indicators and commas are
/// plain, a plain scalar before `:` is a key, and the rest of the line after the outermost
/// collection closes is a comment or plain.
fn flow_spans(text: &str, state: &mut LineState, colors: &SyntaxColors, spans: &mut Spans) {
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if let Some(quote) = state.quote {
            match quoted_spans(rest, 0, quote, colors, spans) {
                Some(end) => {
                    state.quote = None;
                    i += end;
                    continue;
                }
                None => return,
            }
        }
        if state.flow_depth == 0 {
            trailing_spans(rest, colors, spans);
            return;
        }
        let c = rest.chars().next().unwrap_or(' ');
        let after_space = i == 0 || text[..i].ends_with(char::is_whitespace);
        if c.is_whitespace() {
            let end = rest.find(|c: char| !c.is_whitespace()).unwrap_or(rest.len());
            push_span(spans, &rest[..end], colors.plain);
            i += end;
        } else if c == '#' && after_space {
            push_span(spans, rest, colors.comment);
            return;
        } else if FLOW_INDICATORS.contains(&c) {
            match c {
                '[' | '{' => state.flow_depth += 1,
                ']' | '}' => state.flow_depth -= 1,
                _ => {}
            }
            push_span(spans, &rest[..1], colors.plain);
            i += 1;
        } else if c == '"' || c == '\'' {
            match quoted_spans(rest, 1, c, colors, spans) {
                Some(end) => i += end,
                None => {
                    state.quote = Some(c);
                    return;
                }
            }
        } else if matches!(c, '&' | '*' | '!') {
            i += property_spans(rest, &FLOW_INDICATORS, colors, spans);
        } else if is_flow_separator(rest) || (c == '?' && rest[1..].starts_with(char::is_whitespace)) {
            push_span(spans, &rest[..1], colors.plain);
            i += 1;
        } else {
            let end = flow_plain_scalar_end(rest);
            let scalar = &rest[..end];
            let is_key = is_flow_separator(rest[end..].trim_start());
            let color = implicit_type_color(scalar, colors).unwrap_or(if is_key { colors.key } else { colors.value });
            push_span(spans, scalar, color);
            i += end.max(1);
        }
    }
}

/// Where a plain scalar inside a flow collection ends: before a flow indicator, a key's `:`, or
/// the spaces before a comment or the end of the line.
fn flow_plain_scalar_end(text: &str) -> usize {
    let mut end = 0;
    for (i, c) in text.char_indices() {
        if FLOW_INDICATORS.contains(&c) || (i > 0 && is_flow_separator(&text[i..])) {
            break;
        }
        if c.is_whitespace() && text[i..].trim_start().starts_with('#') {
            break;
        }
        if !c.is_whitespace() {
            end = i + c.len_utf8();
        }
    }
    end
}

/// A block value: its anchors (`&name`) and tags (`!tag`), then an alias (`*name`), a block
/// scalar header, a flow collection, a quoted scalar or a plain one, and a comment.
fn value_spans(value: &str, state: &mut LineState, colors: &SyntaxColors, spans: &mut Spans) {
    let mut rest = value;
    loop {
        let trimmed = rest.trim_start();
        if !trimmed.starts_with(['&', '!']) {
            break;
        }
        push_span(spans, &rest[..rest.len() - trimmed.len()], colors.plain);
        rest = &trimmed[property_spans(trimmed, &[], colors, spans)..];
    }
    let trimmed = rest.trim_start();
    if trimmed.starts_with(['*', '|', '>', '[', '{', '"', '\'']) {
        push_span(spans, &rest[..rest.len() - trimmed.len()], colors.plain);
        rest = trimmed;
    }
    if rest.starts_with('*') {
        let end = property_spans(rest, &[], colors, spans);
        trailing_spans(&rest[end..], colors, spans);
    } else if let Some(header) = BLOCK_HEADER.captures(rest) {
        let parts = [(1, colors.keyword), (2, colors.number), (3, colors.constant), (4, colors.plain)];
        for (group, color) in parts {
            push_span(spans, header.get(group).map_or("", |m| m.as_str()), color);
        }
    } else if rest.starts_with(['[', '{']) {
        push_span(spans, &rest[..1], colors.plain);
        state.flow_depth = 1;
        flow_spans(&rest[1..], state, colors, spans);
    } else if let Some(quote) = rest.chars().next().filter(|c| matches!(c, '"' | '\'')) {
        match quoted_spans(rest, 1, quote, colors, spans) {
            Some(end) => trailing_spans(&rest[end..], colors, spans),
            None => state.quote = Some(quote),
        }
    } else {
        let comment = rest.find(" #").map(|i| i + 1);
        let (scalar, comment) = match comment {
            Some(comment) => (&rest[..comment], &rest[comment..]),
            None => (rest, ""),
        };
        push_span(spans, scalar, scalar_color(scalar.trim(), colors));
        push_span(spans, comment, colors.comment);
    }
}

/// The lines of block scalars' text, which the grammar colors as `string.unquoted.block`: after
/// a line whose value is a block scalar header, the lines indented as the first indented one,
/// and blank lines, up to a line that is not.
fn block_scalar_lines(lines: &[&str]) -> Vec<bool> {
    let mut is_block = vec![false; lines.len()];
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let comment_free = line.find(" #").map_or(line, |at| &line[..at]);
        let value = comment_free.rsplit_once(": ").map_or(comment_free.trim_start_matches([' ', '-']), |(_, value)| value);
        let is_header = value.split_whitespace().last().is_some_and(|last| BLOCK_HEADER.is_match(last))
            && value.split_whitespace().rev().skip(1).all(|property| property.starts_with(['&', '!']));
        i += 1;
        if !is_header {
            continue;
        }
        let mut indentation: Option<usize> = None;
        while i < lines.len() {
            let line = lines[i];
            let spaces = line.len() - line.trim_start_matches(' ').len();
            match indentation {
                None if line.is_empty() => {}
                None if spaces == 0 => break,
                None => {
                    indentation = Some(spaces);
                    is_block[i] = true;
                }
                Some(indentation) if line.trim().is_empty() || spaces >= indentation => is_block[i] = true,
                Some(_) => break,
            }
            i += 1;
        }
    }
    is_block
}

/// Splits a line into indentation and list markers, a key, its colon, and a value or comment;
/// a line inside a quoted scalar or a flow collection goes on with it.
fn highlight(line: &str, state: &mut LineState, colors: &SyntaxColors) -> Spans {
    let mut spans = Vec::new();
    if state.quote.is_some() || state.flow_depth > 0 {
        flow_spans(line, state, colors, &mut spans);
        return spans;
    }
    let marker_end = line.len() - line.trim_start_matches([' ', '-']).len();
    push_span(&mut spans, &line[..marker_end], colors.plain);
    let rest = &line[marker_end..];
    if rest.starts_with('#') {
        push_span(&mut spans, rest, colors.comment);
        return spans;
    }
    let value = if rest.starts_with(['\'', '"']) {
        let key_end = quoted_scalar_end(rest);
        let after_key = rest[key_end..].trim_start();
        match after_key.strip_prefix(':').filter(|after| after.is_empty() || after.starts_with(' ')) {
            Some(value) => {
                let quote = rest.chars().next().unwrap_or('"');
                quoted_spans(&rest[..key_end], 1, quote, colors, &mut spans);
                push_span(&mut spans, &rest[key_end..rest.len() - after_key.len()], colors.plain);
                push_span(&mut spans, ":", colors.plain);
                value
            }
            None => rest,
        }
    } else if rest.starts_with(['[', '{']) {
        rest
    } else {
        let colon = rest.char_indices().find(|&(i, c)| c == ':' && rest[i + 1..].chars().next().is_none_or(|next| next == ' ')).map(|(i, _)| i);
        match colon {
            Some(colon) => {
                let key = &rest[..colon];
                push_span(&mut spans, key, implicit_type_color(key.trim_end(), colors).unwrap_or(colors.key));
                push_span(&mut spans, ":", colors.plain);
                &rest[colon + 1..]
            }
            None => rest,
        }
    };
    value_spans(value, state, colors, &mut spans);
    spans
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unclosed_flow_sequence_is_a_syntax_error_at_its_end() {
        let (problems, _) = validate("a: 1\nfoo: [\n", Schema::Character);

        assert_eq!(problems.len(), 1);
        assert_eq!(problems[0].kind, DiagnosticKind::Syntax);
        assert_eq!(problems[0].start.line, 3);
        assert!(!problems[0].detail.contains(" at line "));
    }

    #[test]
    fn a_flow_mapping_of_the_wrong_type_is_marked_to_the_end_of_its_line() {
        let text = "web: {low: C1} # range\n";

        let (problems, _) = validate(text, Schema::Character);

        assert_eq!(problems.len(), 1);
        assert_eq!(offsets_of(text, &problems[0]), (5, 22));
    }

    #[test]
    fn a_list_where_the_config_wants_text_is_an_error_as_the_reader_rejects_it() {
        let (problems, _) = validate("name: [a, b]\n", Schema::Character);

        assert_eq!(problems.len(), 1);
        assert_eq!((problems[0].kind, problems[0].start.line, problems[0].is_error), (DiagnosticKind::WrongType, 1, true));
    }

    #[test]
    fn a_yes_for_a_boolean_is_only_a_warning_as_the_reader_takes_it() {
        let editor = YamlEditor { problems: validate("use_filename_as_alias: yes\n", Schema::Character).0, ..Default::default() };

        assert_eq!(editor.problems.len(), 1);
        assert!(!editor.has_errors());
    }

    #[test]
    fn an_empty_problem_range_runs_to_the_end_of_its_line() {
        let text = "a: 1\nsubbanks:\n  - x\n";
        let problem = Diagnostic {
            kind: DiagnosticKind::WrongType,
            path: String::new(),
            detail: String::new(),
            start: Mark { line: 3, column: 3 },
            end: Mark { line: 3, column: 3 },
            is_error: false,
        };

        assert_eq!(offsets_of(text, &problem), (17, 20));
    }

    fn editor_with_caret_at_end(text: &str) -> YamlEditor {
        let mut editor = YamlEditor { buffer: TextBox::multiline(text), ..Default::default() };
        editor.buffer.move_caret(text.len(), false);
        editor
    }

    fn shown_texts(editor: &YamlEditor) -> Vec<&str> {
        let completion = editor.completion.as_ref().unwrap();
        completion.shown.iter().map(|&i| completion.items[i].text()).collect()
    }

    #[test]
    fn typing_part_of_a_key_selects_the_key_it_starts() {
        let mut editor = editor_with_caret_at_end("name: a\nsin");

        editor.show_suggestions(true);

        let completion = editor.completion.as_ref().unwrap();
        assert_eq!(shown_texts(&editor), ["singer_type"]);
        assert_eq!(completion.selected, 0);
    }

    #[test]
    fn taking_a_list_key_starts_an_item_on_a_new_line() {
        let mut editor = editor_with_caret_at_end("name: a\nsearch");
        editor.show_suggestions(true);

        editor.completion_key("enter");

        assert_eq!(editor.buffer.text, "name: a\nsearch_terms:\n- ");
    }

    #[test]
    fn taking_a_boolean_key_suggests_true_and_false_next() {
        let mut editor = editor_with_caret_at_end("use_file");
        editor.show_suggestions(true);

        editor.completion_key("enter");

        assert_eq!(editor.buffer.text, "use_filename_as_alias: ");
        assert_eq!(shown_texts(&editor), ["true", "false"]);
    }

    #[test]
    fn typing_narrows_the_open_suggestions_and_closes_them_when_nothing_matches() {
        let mut editor = editor_with_caret_at_end("use_filename_as_alias: ");
        editor.show_suggestions(false);

        editor.buffer.replace_selection("f");
        editor.filter_completion();
        let narrowed: Vec<String> = shown_texts(&editor).iter().map(|text| text.to_string()).collect();
        editor.buffer.replace_selection("x");
        editor.filter_completion();

        assert_eq!(narrowed, ["false"]);
        assert!(editor.completion.is_none());
    }

    #[test]
    fn down_moves_the_selection_and_escape_closes_the_suggestions() {
        let mut editor = editor_with_caret_at_end("use_filename_as_alias: ");
        editor.show_suggestions(false);

        editor.completion_key("down");
        let selected = editor.completion.as_ref().unwrap().selected;
        editor.completion_key("escape");

        assert_eq!(selected, 1);
        assert!(editor.completion.is_none());
    }

    #[test]
    fn a_valid_character_yaml_has_no_problem() {
        assert_eq!(validate("text_file_encoding: utf-8\nsubbanks:\n- prefix: ''\n", Schema::Character).0, Vec::new());
    }

    #[test]
    fn the_location_is_cut_out_of_the_message() {
        assert_eq!(
            without_location("did not find expected node content at line 3 column 1, while parsing a flow node"),
            "did not find expected node content, while parsing a flow node"
        );
    }

    #[test]
    fn a_crlf_line_break_is_not_part_of_the_line() {
        let text = "subbanks:\r\n- color: Strong\r\n";

        let lines = line_ranges(text);

        assert_eq!(lines, vec![0..9, 11..26, 28..28]);
        assert_eq!(highlight_line(&text[lines[0].clone()], &SyntaxColors::for_theme(false))[0].1, SyntaxColors::for_theme(false).key);
    }

    fn highlight_line(line: &str, colors: &SyntaxColors) -> Spans {
        highlight(line, &mut LineState::default(), colors)
    }

    fn texts_and_colors(spans: &Spans) -> Vec<(&str, Rgba)> {
        spans.iter().map(|(text, color)| (text.as_str(), *color)).collect()
    }

    #[test]
    fn a_flow_mapping_colors_its_keys_and_values_and_leaves_indicators_plain() {
        let colors = SyntaxColors::for_theme(false);

        let spans = highlight_line("tones: {low: C1, high: 7} # range", &colors);

        assert_eq!(
            texts_and_colors(&spans)[3..],
            [
                ("{", colors.plain),
                ("low", colors.key),
                (":", colors.plain),
                (" ", colors.plain),
                ("C1", colors.value),
                (",", colors.plain),
                (" ", colors.plain),
                ("high", colors.key),
                (":", colors.plain),
                (" ", colors.plain),
                ("7", colors.number),
                ("}", colors.plain),
                (" ", colors.plain),
                ("# range", colors.comment),
            ]
        );
    }

    #[test]
    fn a_flow_sequence_goes_on_over_the_next_lines_until_it_closes() {
        let colors = SyntaxColors::for_theme(false);

        let spans = highlight_document(&["terms: [a,", "  'b', [c]]", "name: d"], &colors);

        assert_eq!(texts_and_colors(&spans[1]), [("  ", colors.plain), ("'b'", colors.value), (",", colors.plain), (" ", colors.plain), ("[", colors.plain), ("c", colors.value), ("]", colors.plain), ("]", colors.plain)]);
        assert_eq!(spans[2][0], ("name".to_string(), colors.key));
    }

    #[test]
    fn an_escaped_quote_does_not_close_a_quoted_scalar() {
        let colors = SyntaxColors::for_theme(false);

        let double = highlight_line(r#"name: "a\"b" # c"#, &colors);
        let single = highlight_line("name: 'it''s' # c", &colors);

        assert_eq!(texts_and_colors(&double)[3..], [("\"a\\\"b\"", colors.double_quoted), (" ", colors.plain), ("# c", colors.comment)]);
        assert_eq!(texts_and_colors(&single)[3..], [("'it''s'", colors.value), (" ", colors.plain), ("# c", colors.comment)]);
    }

    #[test]
    fn a_quoted_scalar_goes_on_over_the_next_lines_until_its_quote_closes() {
        let colors = SyntaxColors::for_theme(false);

        let spans = highlight_document(&["voice: \"one", "  two: x\" # c", "web: y"], &colors);

        assert_eq!(texts_and_colors(&spans[1]), [("  two: x\"", colors.double_quoted), (" ", colors.plain), ("# c", colors.comment)]);
        assert_eq!(spans[2][0], ("web".to_string(), colors.key));
    }

    #[test]
    fn a_quoted_key_is_a_string_followed_by_its_value() {
        let colors = SyntaxColors::for_theme(false);

        let spans = highlight_line("\"a b\": 1", &colors);

        assert_eq!(texts_and_colors(&spans), [("\"a b\"", colors.double_quoted), (":", colors.plain), (" 1", colors.number)]);
    }

    #[test]
    fn a_key_and_its_value_get_their_colors() {
        let colors = SyntaxColors::for_theme(false);

        let spans = highlight_line("- color: Strong", &colors);

        assert_eq!(spans.iter().map(|(text, _)| text.as_str()).collect::<Vec<_>>(), ["- ", "color", ":", " Strong"]);
        assert_eq!(spans[1].1, colors.key);
        assert_eq!(spans[3].1, colors.value);
    }

    #[test]
    fn numbers_booleans_and_double_quoted_values_get_their_own_colors() {
        let colors = SyntaxColors::for_theme(false);

        let color_of_value = |line: &str| highlight_line(line, &colors).last().unwrap().1;

        assert_eq!(color_of_value("portrait_opacity: 0.67"), gpui::rgb(0x098658));
        assert_eq!(color_of_value("portrait_height: 0"), gpui::rgb(0x098658));
        assert_eq!(color_of_value("use_filename_as_alias: yes"), gpui::rgb(0x0000FF));
        assert_eq!(color_of_value("name: \"Teto\""), gpui::rgb(0xA31515));
        assert_eq!(color_of_value("tone_ranges: C1-B7"), gpui::rgb(0x0000FF));
    }

    #[test]
    fn a_comment_after_a_quoted_value_is_a_comment_but_a_hash_inside_quotes_is_not() {
        let colors = SyntaxColors::for_theme(false);

        let after = highlight_line("- color: 'Soft'  # a comment", &colors);
        let inside = highlight_line("name: 'a # b'", &colors);

        assert_eq!(after.last().unwrap(), &("# a comment".to_string(), colors.comment));
        assert_eq!(inside.last().unwrap(), &("'a # b'".to_string(), colors.value));
    }

    #[test]
    fn an_anchor_a_tag_and_an_alias_get_their_scope_colors() {
        let colors = SyntaxColors::for_theme(false);

        let anchored = highlight_line("name: &n !!str Teto", &colors);
        let aliased = highlight_line("author: *n", &colors);

        let anchored: Vec<(&str, Rgba)> = anchored.iter().skip(2).map(|(text, color)| (text.as_str(), *color)).collect();
        assert_eq!(
            anchored,
            [(" ", colors.plain), ("&", colors.keyword), ("n", colors.anchor), (" ", colors.plain), ("!!str", colors.constant), (" Teto", colors.value)]
        );
        assert_eq!(aliased[3..], [("*".to_string(), colors.keyword), ("n".to_string(), colors.alias)]);
    }

    #[test]
    fn a_block_scalar_header_colors_its_indicators() {
        let colors = SyntaxColors::for_theme(false);

        let spans = highlight_line("web: |2-", &colors);

        assert_eq!(spans[3..], [("|".to_string(), colors.keyword), ("2".to_string(), colors.number), ("-".to_string(), colors.constant)]);
    }

    #[test]
    fn the_view_scrolls_below_the_document_until_one_line_is_left() {
        let short = scroll_below_document(10.0 * LINE_HEIGHT, 400.0);
        let long = scroll_below_document(100.0 * LINE_HEIGHT, 400.0);

        assert_eq!(short, 9.0 * LINE_HEIGHT);
        assert_eq!(long, 400.0 - LINE_HEIGHT);
    }

    #[test]
    fn block_scalar_text_runs_while_lines_keep_its_indentation_or_are_blank() {
        let lines = ["voice: >", "  one", "", "    two", "  three", "web: x", "- |", "  four", "five"];

        let is_block = block_scalar_lines(&lines);

        assert_eq!(is_block, [false, true, true, true, true, false, false, true, false]);
    }

}
