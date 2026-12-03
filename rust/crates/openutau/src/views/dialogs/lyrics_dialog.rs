//! `LyricsDialog` and `LyricsViewModel`: the lyrics of a part's notes as one text, split back
//! into note lyrics as it is edited. The edits are previewed in an open undo group, which Apply
//! keeps and Cancel rolls back.

use std::ops::Range;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Point, Rgba, UTF16Selection, Window,
};
use openutau_core::ustx::{NoteId, PartId, UVoicePart};
use openutau_core::util::preferences;
use openutau_doc::commands::ChangeNoteLyricCommand;
use openutau_doc::editing::split_lyrics;
use openutau_doc::DocManager;

use super::message_box::{self, MessageBoxButtons};
use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{bounds_probe, button, label, row_label, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const WIDTH: f32 = 600.0;
const HEIGHT: f32 = 300.0;
/// The grid's margin: 10 px around but 4 px at the bottom.
const MARGIN: f32 = 10.0;
const MARGIN_BOTTOM: f32 = 4.0;
/// The TextBox style's bottom margin.
const BOX_MARGIN_BOTTOM: f32 = 4.0;
const ROW_GAP_COUNT: f32 = 6.0;
const ROW_GAP_TOGGLES: f32 = 4.0;
/// The separators' Hangul label and the chips' fallback glyphs are 17 px lines, with 2 px
/// margins or padding above and below.
const COUNT_ROW_HEIGHT: f32 = 21.0;
/// The labels' `Margin="0,8"` around a 17 px Hangul line.
const BOTTOM_ROW_HEIGHT: f32 = 33.0;
const CHIP_SPACING: f32 = 4.0;
const CHIP_PADDING: (f32, f32) = (4.0, 2.0);
const CHIP_RADIUS: f32 = 5.0;
const CHIPS: [&str; 5] = ["⎵", ",", "\"", "↵", "字"];
const BOTTOM_SPACING: f32 = 10.0;
/// A ToggleSwitch with its texts hidden: the 40 px track and the 12 px column before the
/// empty content, as measured on the original.
const SWITCH_WIDTH: f32 = 52.0;
const SWITCH_TRACK: (f32, f32) = (40.0, 20.0);
const SWITCH_KNOB: f32 = 10.0;

/// Runs an edit on the document of the main window. It must not be called while that window
/// is being updated.
pub type WithDoc = Rc<dyn Fn(&mut App, &mut dyn FnMut(&mut DocManager))>;

/// `NotesViewModel.PrepareInsertLyrics`: without a selection every note of the part, else the
/// notes from the first selected one to the end of the part, and the selected notes.
pub fn prepare_insert_lyrics(part: &UVoicePart, selected: &[NoteId]) -> (Vec<(NoteId, String)>, Vec<(NoteId, String)>) {
    let entry = |note: &openutau_core::ustx::UNote| (note.id, note.lyric.clone());
    let Some(first) = part.notes.iter().position(|n| selected.contains(&n.id)) else {
        return (part.notes.iter().map(entry).collect(), Vec::new());
    };
    let selection = part.notes.iter().filter(|n| selected.contains(&n.id)).map(entry).collect();
    (part.notes[first..].iter().map(entry).collect(), selection)
}

pub struct LyricsDialog {
    look: Look,
    /// The selected track's accent: the focused box's border and the switches' color.
    accent: Rgba,
    text_box: TextBox,
    box_probe: BoundsCell,
    focus: FocusHandle,
    live_preview: bool,
    apply_selection: bool,
    current_count: usize,
    total_count: usize,
    part_id: PartId,
    notes: Vec<(NoteId, String)>,
    selection: Vec<(NoteId, String)>,
    start_lyrics: Vec<String>,
    with_doc: WithDoc,
    /// Set once Apply or Cancel ended the undo group.
    ended: bool,
}

/// `PianoRoll.EditLyrics`: a message without notes, else the dialog for the part's notes or
/// the selected ones.
pub fn edit_lyrics(owner: &Window, cx: &mut App, look: Look, accent: Rgba, part_id: PartId, part: &UVoicePart, selected: &[NoteId], with_doc: WithDoc) {
    if part.notes.is_empty() {
        let text = look.get("lyrics.nonote");
        message_box::show(owner, cx, look, text, look.get("lyrics.caption"), MessageBoxButtons::Ok, None, Box::new(|_, _| {}));
        return;
    }
    let (notes, selection) = prepare_insert_lyrics(part, selected);
    let options = DialogOptions { title: look.get("lyrics.caption"), size: (WIDTH, HEIGHT), resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let entity = cx.entity().downgrade();
        super::on_closing(window, cx, move |_, cx| {
            let _ = entity.update(cx, |this: &mut LyricsDialog, cx| this.cancel(cx));
        });
        let prefs = preferences::get();
        let mut dialog = LyricsDialog {
            look,
            accent,
            text_box: TextBox::multiline(""),
            box_probe: Default::default(),
            focus,
            live_preview: prefs.lyric_live_preview,
            apply_selection: prefs.lyric_apply_selection_only,
            current_count: 0,
            total_count: 0,
            part_id,
            notes,
            selection,
            start_lyrics: Vec::new(),
            with_doc,
            ended: false,
        };
        drop(prefs);
        dialog.start(cx);
        dialog
    });
}

impl LyricsDialog {
    /// `Start`. The undo group opens once the caller's update is over.
    fn start(&mut self, cx: &mut Context<Self>) {
        if self.selection.is_empty() {
            self.apply_selection = false;
        }
        self.update_total_count();
        self.current_count = self.total_count;
        self.text_box = TextBox::multiline(&split_lyrics::join(&self.start_lyrics));
        self.text_box.focused = true;
        let with_doc = self.with_doc.clone();
        cx.defer(move |cx| with_doc(cx, &mut |doc| doc.start_undo_group(Some("command.note.lyric"), false)));
    }

    fn targets(&self) -> &[(NoteId, String)] {
        if self.apply_selection {
            &self.selection
        } else {
            &self.notes
        }
    }

    fn update_total_count(&mut self) {
        self.total_count = self.targets().len();
        self.start_lyrics = self.targets().iter().map(|(_, lyric)| lyric.clone()).collect();
    }

    /// `Preview`: rolls back the previous preview, then changes the lyrics that differ when
    /// `update` is set.
    fn preview(&mut self, update: bool, cx: &mut App) {
        let lyrics = split_lyrics::split(Some(&self.text_box.text));
        self.current_count = lyrics.len();
        let changes: Vec<(NoteId, String)> = if update {
            self.targets().iter().zip(lyrics).filter(|((_, old), new)| old != new).map(|((id, _), new)| (*id, new)).collect()
        } else {
            Vec::new()
        };
        let part_id = self.part_id;
        (self.with_doc)(cx, &mut |doc| {
            doc.roll_back_undo_group();
            for (id, lyric) in &changes {
                let command = ChangeNoteLyricCommand::single(doc.project(), part_id, *id, lyric.clone());
                doc.execute(Box::new(command));
            }
        });
    }

    fn on_text_changed(&mut self, cx: &mut App) {
        self.preview(self.live_preview, cx);
    }

    fn reset(&mut self, cx: &mut App) {
        self.text_box = TextBox::multiline(&split_lyrics::join(&self.start_lyrics));
        self.text_box.focused = true;
        self.on_text_changed(cx);
    }

    fn save_preferences(&self) {
        {
            let mut prefs = preferences::get_mut();
            prefs.lyric_live_preview = self.live_preview;
            prefs.lyric_apply_selection_only = self.apply_selection;
        }
        preferences::save();
    }

    /// `Cancel`, also when the title bar closes the dialog.
    fn cancel(&mut self, cx: &mut App) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        (self.with_doc)(cx, &mut |doc| {
            doc.roll_back_undo_group();
            doc.end_undo_group();
        });
        self.save_preferences();
    }

    fn finish(&mut self, cx: &mut App) {
        if std::mem::replace(&mut self.ended, true) {
            return;
        }
        self.preview(true, cx);
        (self.with_doc)(cx, &mut |doc| doc.end_undo_group());
        self.save_preferences();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        let plain = !keystroke.modifiers.shift && !keystroke.modifiers.control && !keystroke.modifiers.alt;
        match keystroke.key.as_str() {
            "enter" if plain => {
                self.finish(cx);
                super::close(window);
            }
            "escape" => {
                self.cancel(cx);
                super::close(window);
            }
            _ => {
                let key = self.text_box.key(event, cx);
                if key == TextBoxKey::Edited {
                    self.on_text_changed(cx);
                }
                if key != TextBoxKey::Ignored {
                    cx.stop_propagation();
                    cx.notify();
                }
            }
        }
    }

    fn render_switch(&self, id: &'static str, on: bool, on_click: ClickHandler) -> impl IntoElement {
        let theme = self.look.theme;
        let (track_width, track_height) = SWITCH_TRACK;
        let knob_left = if on { track_width - 5.0 - SWITCH_KNOB } else { 5.0 };
        let knob_color = if on { crate::theme::white() } else { theme.palette.border_pointer_over };
        let mut track = div()
            .relative()
            .mt(px(super::widgets::centered(BOTTOM_ROW_HEIGHT, track_height)))
            .w(px(track_width))
            .h(px(track_height))
            .rounded(px(track_height / 2.0));
        track = if on {
            track.bg(self.accent)
        } else {
            track.child(div().absolute().inset_0().rounded(px(track_height / 2.0)).border_1().border_color(self.look.border()))
        };
        let knob = div()
            .absolute()
            .left(px(knob_left))
            .top(px((track_height - SWITCH_KNOB) / 2.0))
            .size(px(SWITCH_KNOB))
            .rounded_full()
            .bg(knob_color);
        div().id(id).flex_none().w(px(SWITCH_WIDTH)).h(px(BOTTOM_ROW_HEIGHT)).cursor_pointer().child(track.child(knob)).on_click(on_click)
    }

    fn render_count_row(&self) -> impl IntoElement {
        let look = &self.look;
        let theme = look.theme;
        let chip_background = theme.palette.background_pointer_over;
        let mut chips = div()
            .flex()
            .gap(px(CHIP_SPACING))
            .child(row_label(look.get("lyrics.separators"), FONT_SIZE, theme.foreground, COUNT_ROW_HEIGHT));
        for chip in CHIPS {
            chips = chips.child(
                div()
                    .flex_none()
                    .h(px(COUNT_ROW_HEIGHT))
                    .px(px(CHIP_PADDING.0))
                    .pt(px(CHIP_PADDING.1))
                    .rounded(px(CHIP_RADIUS))
                    .bg(chip_background)
                    .child(label(chip, FONT_SIZE, theme.foreground)),
            );
        }
        let count = format!("{}/{}", self.current_count, self.total_count);
        div()
            .flex_none()
            .h(px(COUNT_ROW_HEIGHT))
            .flex()
            .justify_between()
            .child(chips)
            .child(row_label(count, FONT_SIZE, theme.foreground, COUNT_ROW_HEIGHT))
    }

    fn render_bottom_row(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let theme = look.theme;
        let on_live: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.live_preview = !this.live_preview;
            this.preview(this.live_preview, cx);
            cx.notify();
        }));
        let on_selection: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.apply_selection = !this.apply_selection;
            this.update_total_count();
            this.preview(this.live_preview, cx);
            cx.notify();
        }));
        let on_reset: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.reset(cx);
            cx.notify();
        }));
        let on_cancel: ClickHandler = Box::new(cx.listener(|this, _, window, cx| {
            this.cancel(cx);
            super::close(window);
        }));
        let on_apply: ClickHandler = Box::new(cx.listener(|this, _, window, cx| {
            this.finish(cx);
            super::close(window);
        }));
        let toggles = div()
            .flex()
            .gap(px(BOTTOM_SPACING))
            .child(row_label(look.get("lyrics.livepreview"), FONT_SIZE, theme.foreground, BOTTOM_ROW_HEIGHT))
            .child(self.render_switch("live-preview", self.live_preview, on_live))
            .child(row_label(look.get("lyrics.applyselected"), FONT_SIZE, theme.foreground, BOTTOM_ROW_HEIGHT))
            .child(self.render_switch("apply-selection", self.apply_selection, on_selection));
        let buttons = div()
            .flex()
            .mt(px(super::widgets::centered(BOTTOM_ROW_HEIGHT, super::widgets::CONTROL_HEIGHT)))
            .gap(px(BOTTOM_SPACING))
            .child(button("reset", look.get("button.reset"), true, look, on_reset))
            .child(button("cancel", look.get("button.cancel"), true, look, on_cancel))
            .child(button("apply", look.get("button.apply"), true, look, on_apply));
        div().flex_none().h(px(BOTTOM_ROW_HEIGHT)).flex().justify_between().child(toggles).child(buttons)
    }
}

impl EntityInputHandler for LyricsDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.text_box.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.text_box.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.text_box.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.text_box.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.text_box.replace_text_in_range(range, text);
        self.on_text_changed(cx);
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
        self.text_box.replace_and_mark_text_in_range(range, new_text, new_selected_range);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, element_bounds: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(self.text_box.bounds_for_range_utf16(range_utf16, element_bounds, window, &self.look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for LyricsDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let entity = cx.entity();
        let focus = self.focus.clone();
        let input_handler = canvas(
            |_, _, _| {},
            move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx),
        )
        .absolute()
        .size_full();
        let box_width = self.box_probe.get().map_or(WIDTH - 2.0 * MARGIN, |b| f32::from(b.size.width));
        let text_box = div()
            .id("lyrics")
            .relative()
            .flex_1()
            .mb(px(BOX_MARGIN_BOTTOM))
            .child(self.text_box.render_multiline(window, &look, box_width, self.accent))
            .child(input_handler)
            .child(bounds_probe(self.box_probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    let Some(bounds) = this.box_probe.get() else {
                        return;
                    };
                    let position = event.position - bounds.origin;
                    let width = f32::from(bounds.size.width);
                    this.text_box.click_multiline(f32::from(position.x), f32::from(position.y), width, window, &this.look);
                    cx.notify();
                }),
            );
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .pt(px(MARGIN))
            .px(px(MARGIN))
            .pb(px(MARGIN_BOTTOM))
            .flex()
            .flex_col()
            .child(text_box)
            .child(div().flex_none().h(px(ROW_GAP_COUNT)))
            .child(self.render_count_row())
            .child(div().flex_none().h(px(ROW_GAP_TOGGLES)))
            .child(self.render_bottom_row(cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UNote;

    fn part(lyrics: &[&str]) -> UVoicePart {
        let mut part = UVoicePart::default();
        for (i, lyric) in lyrics.iter().enumerate() {
            let mut note = UNote::default();
            note.id = i as NoteId + 1;
            note.position = i as i32 * 480;
            note.lyric = lyric.to_string();
            part.notes.push(note);
        }
        part
    }

    #[test]
    fn without_a_selection_every_note_is_taken() {
        let part = part(&["a", "i", "u"]);

        let (notes, selection) = prepare_insert_lyrics(&part, &[]);

        assert_eq!(notes, [(1, "a".to_string()), (2, "i".to_string()), (3, "u".to_string())]);
        assert!(selection.is_empty());
    }

    #[test]
    fn with_a_selection_the_notes_start_at_the_first_selected() {
        let part = part(&["a", "i", "u", "e"]);

        let (notes, selection) = prepare_insert_lyrics(&part, &[3, 2]);

        assert_eq!(notes, [(2, "i".to_string()), (3, "u".to_string()), (4, "e".to_string())]);
        assert_eq!(selection, [(2, "i".to_string()), (3, "u".to_string())]);
    }
}
