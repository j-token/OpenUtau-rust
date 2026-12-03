//! `LyricsReplaceDialog` and `LyricsReplaceViewModel`: a regular expression and its
//! replacement run on the lyrics of the notes, previewed as they are typed, with presets.
//! Apply changes the lyrics that differ in one undo group.

use std::ops::Range;

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Point, SharedString, UTF16Selection, WeakEntity, Window, Entity,
};
use openutau_core::ustx::{NoteId, PartId};
use openutau_doc::commands::ChangeNoteLyricCommand;
use regex::Regex;

use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{bounds_probe, button, label, text_width, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::{TrackColor, UiFont};
use crate::views::main_window::MainWindow;

const SIZE: (f32, f32) = (300.0, 350.0);
const MARGIN: f32 = 10.0;
const ROW_GAP: f32 = 10.0;
const BOX_MIN_WIDTH: f32 = 200.0;
/// The box's border and `Padding="4,1"` on each side.
const BOX_INSET_X: f32 = 5.0;
const PREVIEW_MARGIN: f32 = 5.0;
const LIST_MARGIN: f32 = 5.0;
const ITEM_HEIGHT: f32 = 24.0;
const ITEM_PADDING: f32 = 4.0;
const FOCUS_BORDER: f32 = 2.0;
const APPLY_MIN_WIDTH: f32 = 50.0;

/// `PresetList`: a name key, or `None` for the "-" entry, the pattern and the replacement.
const PRESETS: [(Option<&str>, &str, &str); 6] = [
    (None, "", ""),
    (Some("lyricsreplace.preset.rmvalphabet"), "[a-zA-Z]", ""),
    (Some("lyricsreplace.preset.rmvnonhiragana"), r"[^\p{IsHiragana}ヴ]+", ""),
    (Some("lyricsreplace.preset.rmvphonetichint"), r"\[.*\]", ""),
    (Some("lyricsreplace.preset.rmvtone"), "_?[A-G](#|b)?[1-7]", ""),
    (Some("lyricsreplace.preset.rmvspace"), ".* ", ""),
];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Old,
    New,
}

pub struct LyricsReplaceDialog {
    look: Look,
    track_color: &'static TrackColor,
    old_value: TextBox,
    new_value: TextBox,
    box_probes: [BoundsCell; 2],
    focused: Option<Field>,
    focus: FocusHandle,
    selected_preset: Option<usize>,
    part_id: PartId,
    notes: Vec<(NoteId, String)>,
    preview: String,
    main: WeakEntity<MainWindow>,
}

/// .NET's `\p{IsBlock}` names the Unicode block, which the regex crate has as the script.
fn dotnet_pattern(pattern: &str) -> String {
    pattern.replace(r"\p{Is", r"\p{").replace(r"\P{Is", r"\P{")
}

/// `Replace`: `Regex.Replace` on every lyric.
pub fn replace_all(lyrics: &[String], pattern: &str, replacement: &str) -> Result<Vec<String>, regex::Error> {
    let regex = Regex::new(&dotnet_pattern(pattern))?;
    Ok(lyrics.iter().map(|lyric| regex.replace_all(lyric, replacement).into_owned()).collect())
}

/// `PianoRoll.ReplaceLyrics` on the `selected` notes of the part, or on all of them.
pub fn open(owner: &Window, cx: &mut App, main: &Entity<MainWindow>, part_id: PartId, selected: &[NoteId]) {
    let main_window = main.read(cx);
    let look = main_window.look();
    let project = main_window.doc().project();
    let Some(part) = project.part(part_id) else {
        return;
    };
    let Some(voice) = part.as_voice() else {
        return;
    };
    let track_color = crate::theme::track_color_by_name(project.tracks.get(part.track_no()).map_or("Blue", |t| t.track_color.as_str()));
    let chosen: Vec<_> = voice.notes.iter().filter(|note| selected.contains(&note.id)).collect();
    let notes: Vec<(NoteId, String)> =
        if chosen.is_empty() { voice.notes.iter().collect() } else { chosen }.into_iter().map(|note| (note.id, note.lyric.clone())).collect();
    let main = main.downgrade();
    if notes.is_empty() {
        let (text, title) = (look.get("lyrics.nonote"), look.get("lyrics.caption"));
        super::message_box::show(owner, cx, look, text, title, super::message_box::MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
        return;
    }
    let options = DialogOptions { title: look.get("lyricsreplace.replace"), size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let preview = notes.iter().map(|(_, lyric)| lyric.as_str()).collect::<Vec<_>>().join(", ");
        LyricsReplaceDialog {
            look,
            track_color,
            old_value: TextBox::with_placeholder(look.get("lyricsreplace.regex")),
            new_value: TextBox::default(),
            box_probes: Default::default(),
            focused: None,
            focus,
            selected_preset: None,
            part_id,
            notes,
            preview,
            main,
        }
    });
}

impl LyricsReplaceDialog {
    fn start_lyrics(&self) -> Vec<String> {
        self.notes.iter().map(|(_, lyric)| lyric.clone()).collect()
    }

    fn update_preview(&mut self) {
        self.preview = match replace_all(&self.start_lyrics(), &self.old_value.text, &self.new_value.text) {
            Ok(lyrics) => lyrics.join(", "),
            Err(_) => self.look.get("errors.lyrics.regexpreview").to_string(),
        };
    }

    fn text_box(&mut self, field: Field) -> &mut TextBox {
        match field {
            Field::Old => &mut self.old_value,
            Field::New => &mut self.new_value,
        }
    }

    fn focused_box(&mut self) -> Option<&mut TextBox> {
        let field = self.focused?;
        Some(self.text_box(field))
    }

    fn select_preset(&mut self, index: usize, cx: &mut Context<Self>) {
        self.selected_preset = Some(index);
        let (_, old_value, new_value) = PRESETS[index];
        let mut old_box = TextBox::new(old_value);
        old_box.placeholder = std::mem::take(&mut self.old_value.placeholder);
        self.old_value = old_box;
        self.new_value = TextBox::new(new_value);
        self.focused = None;
        self.update_preview();
        cx.notify();
    }

    /// `Finish`: an invalid expression shows the error and keeps the dialog open.
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let lyrics = match replace_all(&self.start_lyrics(), &self.old_value.text, &self.new_value.text) {
            Ok(lyrics) => lyrics,
            Err(e) => {
                let error = anyhow::Error::new(e).context("Character not allowed in regular expression.");
                super::message_box::show_error(window, cx, self.look, &error, self.look.get("errors.lyrics.regex"));
                return;
            }
        };
        let part_id = self.part_id;
        let changes: Vec<(NoteId, String)> =
            self.notes.iter().zip(lyrics).filter(|((_, old), new)| old != new).map(|((id, _), new)| (*id, new)).collect();
        super::close(window);
        let _ = self.main.update(cx, |main, cx| {
            main.start_undo_group("command.batch.lyric");
            for (id, lyric) in changes {
                let command = ChangeNoteLyricCommand::single(main.doc().project(), part_id, id, lyric);
                main.execute(Box::new(command));
            }
            main.end_undo_group();
            cx.notify();
        });
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text_box) = self.focused_box() else {
            return;
        };
        let key = text_box.key(event, cx);
        if key == TextBoxKey::Edited {
            self.update_preview();
        }
        if key != TextBoxKey::Ignored {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn box_width(&self, window: &Window, field: Field) -> f32 {
        let text_box = match field {
            Field::Old => &self.old_value,
            Field::New => &self.new_value,
        };
        let shown = if text_box.text.is_empty() { &text_box.placeholder } else { &text_box.text };
        let content = text_width(window, shown, FONT_SIZE, self.look.family).ceil() + 2.0 * BOX_INSET_X + 1.0;
        content.max(BOX_MIN_WIDTH)
    }

    /// A row of `StackPanel Orientation="Horizontal"`: the label, then the box with
    /// `Margin="10,0"`.
    fn box_row(&self, field: Field, key: &'static str, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let probe = self.box_probes[field as usize].clone();
        let text_box = match field {
            Field::Old => &self.old_value,
            Field::New => &self.new_value,
        };
        let mut element = div()
            .id(match field {
                Field::Old => "old-value",
                Field::New => "new-value",
            })
            .relative()
            .flex_none()
            .w(px(self.box_width(window, field)))
            .mx(px(MARGIN))
            .child(text_box.render(window, &look))
            .child(bounds_probe(probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(other) = this.focused.filter(|&other| other != field) {
                        this.text_box(other).focused = false;
                    }
                    this.focused = Some(field);
                    let left = probe.get().map_or(0.0, |bounds| f32::from(bounds.origin.x));
                    let look = this.look;
                    this.text_box(field).click(f32::from(event.position.x) - left, window, &look);
                    cx.notify();
                }),
            );
        if self.focused == Some(field) {
            let entity = cx.entity();
            let focus = self.focus.clone();
            element = element
                .child(div().absolute().inset_0().border(px(FOCUS_BORDER)).border_color(self.track_color.accent))
                .child(
                    canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                        .absolute()
                        .size_full(),
                );
        }
        div().flex().h(px(CONTROL_HEIGHT)).child(label(look.get(key), FONT_SIZE, look.theme.foreground)).child(element)
    }

    fn preset_list(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let hover = theme.button_background_pointer_over;
        let selected_background = self.track_color.accent_light_semi();
        let mut list = div().m(px(LIST_MARGIN)).bg(look.list_background()).flex().flex_col();
        for (index, (key, _, _)) in PRESETS.iter().enumerate() {
            let name: SharedString = key.map_or("-", |key| look.get(key)).into();
            let mut item = div()
                .id(("preset", index))
                .flex_none()
                .h(px(ITEM_HEIGHT))
                .p(px(ITEM_PADDING))
                .child(label(name, FONT_SIZE, theme.foreground))
                .on_click(cx.listener(move |this, _, _, cx| this.select_preset(index, cx)));
            item = if self.selected_preset == Some(index) {
                item.bg(selected_background)
            } else {
                item.hover(move |style| style.bg(hover))
            };
            list = list.child(item);
        }
        list
    }
}

impl EntityInputHandler for LyricsReplaceDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.focused_box()?.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.focused_box()?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        match self.focused? {
            Field::Old => self.old_value.marked_range_utf16(),
            Field::New => self.new_value.marked_range_utf16(),
        }
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text_box) = self.focused_box() {
            text_box.unmark_text();
        }
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text_box) = self.focused_box() {
            text_box.replace_text_in_range(range, text);
            self.update_preview();
        }
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selected_range: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if let Some(text_box) = self.focused_box() {
            text_box.replace_and_mark_text_in_range(range, new_text, new_selected_range);
        }
        cx.notify();
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, element_bounds: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let look = self.look;
        Some(self.focused_box()?.bounds_for_range_utf16(range_utf16, element_bounds, window, &look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for LyricsReplaceDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let preview = div()
            .flex()
            .flex_col()
            .child(label(look.get("lyricsreplace.preview"), FONT_SIZE, theme.foreground))
            .child(div().m(px(PREVIEW_MARGIN)).overflow_hidden().child(label(self.preview.clone(), FONT_SIZE, theme.foreground)));
        let presets = div()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .flex()
            .flex_col()
            .child(label(look.get("lyricsreplace.presets"), FONT_SIZE, theme.foreground))
            .child(self.preset_list(cx));
        let apply: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let buttons = div().flex().justify_end().child(button("apply", look.get("button.apply"), true, &look, apply).min_w(px(APPLY_MIN_WIDTH)));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .p(px(MARGIN))
            .flex()
            .flex_col()
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if let Some(text_box) = this.focused_box() {
                        text_box.focused = false;
                    }
                    this.focused = None;
                    cx.notify();
                }),
            )
            .child(self.box_row(Field::Old, "lyricsreplace.before", window, cx))
            .child(div().flex_none().h(px(ROW_GAP)))
            .child(self.box_row(Field::New, "lyricsreplace.after", window, cx))
            .child(div().flex_none().h(px(ROW_GAP)))
            .child(preview)
            .child(div().flex_none().h(px(ROW_GAP)))
            .child(presets)
            .child(div().flex_none().h(px(ROW_GAP)))
            .child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn lyrics(values: &[&str]) -> Vec<String> {
        values.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn the_non_hiragana_preset_keeps_hiragana_and_vu() {
        let (_, pattern, replacement) = PRESETS[2];

        let replaced = replace_all(&lyrics(&["aかb", "ヴ-"]), pattern, replacement).unwrap();

        assert_eq!(replaced, lyrics(&["か", "ヴ"]));
    }

    #[test]
    fn the_tone_preset_removes_the_pitch_suffix() {
        let (_, pattern, replacement) = PRESETS[4];

        let replaced = replace_all(&lyrics(&["la_C#4", "ri"]), pattern, replacement).unwrap();

        assert_eq!(replaced, lyrics(&["la", "ri"]));
    }

    #[test]
    fn an_unclosed_group_is_an_error() {
        assert!(replace_all(&lyrics(&["a"]), "(a", "").is_err());
    }
}
