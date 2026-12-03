//! `VoiceColorMappingDialog` and `VoiceColorMappingViewModel`: one row per old voice color,
//! each with a combo box of the singer's current colors. Enter or OK applies, Escape cancels.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Context, FocusHandle, KeyDownEvent, ScrollHandle, SharedString, Window};
use openutau_core::ustx::{abbr, PartId, UProject, UVoicePart};
use openutau_doc::commands::SetPhonemeExpressionCommand;
use openutau_doc::DocManager;

use super::drop_down::{self, DropDown};
use super::widgets::{button, combo_box, label, scroll_indicator, text_width, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (350.0, 350.0);
const MARGIN: f32 = 10.0;
const HEADER_ROW: f32 = 40.0;
const BUTTON_ROW: f32 = 30.0;
const BUTTON_WIDTH: f32 = 100.0;
const BUTTON_SPACING: f32 = 10.0;
const CELL_MARGIN_Y: f32 = 5.0;
const CELL_GAP: f32 = 10.0;
const COMBO_MIN_WIDTH: f32 = 100.0;
/// The combo box padding left of the text and the drop down glyph column of Fluent's template.
const COMBO_CHROME_WIDTH: f32 = 4.0 + 32.0;
const MAX_DROP_DOWN_HEIGHT: f32 = 504.0;
const DEFAULT_COLOR: &str = "(Default)";

#[derive(Clone, Debug, PartialEq)]
pub struct ColorMapping {
    pub name: String,
    pub old_index: usize,
    pub selected_index: usize,
}

/// `VoiceColorMappingViewModel`: the first old color is the default one, and an old color is
/// mapped to the new color of the same name, else to the one at its index, else to the default.
pub fn color_mappings(old_colors: &[String], new_colors: &[String]) -> Vec<ColorMapping> {
    old_colors
        .iter()
        .enumerate()
        .map(|(i, old)| {
            let (name, selected_index) = if i == 0 {
                (DEFAULT_COLOR.to_string(), 0)
            } else if let Some(index) = new_colors.iter().position(|c| c == old) {
                (old.clone(), index)
            } else if i < new_colors.len() {
                (old.clone(), i)
            } else {
                (old.clone(), 0)
            };
            ColorMapping { name, old_index: i, selected_index }
        })
        .collect()
}

fn voice_parts_with_notes(project: &UProject, track_no: usize) -> impl Iterator<Item = (PartId, &UVoicePart)> {
    project
        .parts
        .iter()
        .filter(move |p| p.track_no() == track_no)
        .filter_map(|p| p.as_voice().filter(|v| !v.notes.is_empty()).map(|v| (p.id(), v)))
}

pub fn track_has_notes(project: &UProject, track_no: usize) -> bool {
    voice_parts_with_notes(project, track_no).next().is_some()
}

/// `MainWindow.SetVoiceColorRemapping` in one undo group: every phoneme's voice color moves to
/// the color its old one maps to, and a color with no mapping goes back to the default.
pub fn remap_voice_colors(doc: &mut DocManager, track_no: usize, mappings: &[ColorMapping]) {
    let project = doc.project();
    let Some(table) = project.tracks.get(track_no).map(|t| t.exp_table.clone()) else {
        return;
    };
    let mut edits = Vec::new();
    for (part_id, part) in voice_parts_with_notes(project, track_no) {
        for (position, phoneme) in part.phonemes.iter().enumerate() {
            let Some(parent) = phoneme.parent.and_then(|i| part.notes.get(i)) else {
                continue;
            };
            let leading = parent.extends.and_then(|i| part.notes.get(i)).unwrap_or(parent);
            let (color, _) = phoneme.get_expression(&table, leading, abbr::CLR);
            let new_color = match mappings.iter().find(|m| m.old_index as f32 == color) {
                Some(m) if m.old_index == m.selected_index => continue,
                Some(m) if m.selected_index != 0 => Some(m.selected_index as f32),
                _ => None,
            };
            edits.push((part_id, position, new_color));
        }
    }
    doc.start_undo_group(Some("command.track.remapvc"), false);
    for (part_id, position, color) in edits {
        if let Some(command) = SetPhonemeExpressionCommand::new(doc.project(), part_id, position, abbr::CLR, color) {
            doc.execute(Box::new(command));
        }
    }
    doc.end_undo_group();
}

pub type OnFinish = Box<dyn FnOnce(Vec<ColorMapping>, &mut App)>;

pub struct VoiceColorMappingDialog {
    look: Look,
    track_name: String,
    new_colors: Vec<SharedString>,
    mappings: Vec<ColorMapping>,
    popup: Option<usize>,
    probes: Vec<BoundsCell>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    on_finish: Option<OnFinish>,
}

pub fn open(owner: &Window, cx: &mut App, look: Look, old_colors: &[String], new_colors: &[String], track_name: &str, on_finish: OnFinish) {
    let mappings = color_mappings(old_colors, new_colors);
    let mut shown_colors: Vec<SharedString> = new_colors.iter().map(|c| SharedString::from(c.clone())).collect();
    if let Some(first) = shown_colors.first_mut() {
        *first = DEFAULT_COLOR.into();
    }
    let track_name = track_name.to_string();
    let options = DialogOptions { title: look.get("dialogs.voicecolorremapping"), size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        VoiceColorMappingDialog {
            look,
            track_name,
            new_colors: shown_colors,
            probes: mappings.iter().map(|_| BoundsCell::default()).collect(),
            mappings,
            popup: None,
            scroll: ScrollHandle::new(),
            focus,
            on_finish: Some(on_finish),
        }
    });
}

impl VoiceColorMappingDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(self.mappings.clone(), cx);
        }
        super::close(window);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match event.keystroke.key.as_str() {
            "escape" => super::close(window),
            "enter" => self.finish(window, cx),
            _ => {}
        }
    }

    fn render_row(&self, row: usize, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let mapping = &self.mappings[row];
        let text = self.new_colors.get(mapping.selected_index).map_or_else(String::new, |c| c.to_string());
        let width = (COMBO_CHROME_WIDTH + text_width(window, &text, FONT_SIZE, look.family).ceil()).max(COMBO_MIN_WIDTH);
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.popup = if this.popup == Some(row) { None } else { Some(row) };
            cx.notify();
        }));
        let combo = combo_box(format!("color-{row}"),&text, true, look, self.probes[row].clone(), on_click).w(px(width));
        div()
            .flex()
            .child(
                div()
                    .flex_1()
                    .flex()
                    .justify_end()
                    .mt(px(CELL_MARGIN_Y))
                    .mr(px(CELL_GAP))
                    .child(label(mapping.name.clone(), FONT_SIZE, look.theme.foreground)),
            )
            .child(div().flex_1().flex().ml(px(CELL_GAP)).my(px(CELL_MARGIN_Y)).child(combo))
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let row = self.popup?;
        let bounds = self.probes[row].get()?;
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.mappings[row].selected_index = index;
                this.popup = None;
                cx.notify();
            });
        });
        let selected = Some(self.mappings[row].selected_index);
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.popup = None);
        Some(drop_down::combo_list(window, bounds, self.new_colors.clone(), selected, MAX_DROP_DOWN_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl Render for VoiceColorMappingDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
        let header = div()
            .flex_none()
            .h(px(HEADER_ROW))
            .flex()
            .flex_col()
            .child(label(look.get("dialogs.voicecolorremapping.caption"), FONT_SIZE, theme.foreground))
            .child(label(self.track_name.clone(), FONT_SIZE, theme.foreground));
        let mut rows = div().id("mappings").size_full().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col();
        for row in 0..self.mappings.len() {
            rows = rows.child(self.render_row(row, window, cx));
        }
        let list = div().relative().flex_1().min_h_0().child(rows).child(scroll_indicator(self.scroll.clone()));
        let on_ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let on_cancel: ClickHandler = Box::new(|_, window, _| super::close(window));
        let buttons = div()
            .flex_none()
            .h(px(BUTTON_ROW))
            .flex()
            .justify_center()
            .items_center()
            .gap(px(BUTTON_SPACING))
            .child(button("ok", look.get("button.ok"), true, &look, on_ok).w(px(BUTTON_WIDTH)))
            .child(button("cancel", look.get("button.cancel"), true, &look, on_cancel).w(px(BUTTON_WIDTH)));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.popup.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(div().size_full().p(px(MARGIN)).flex().flex_col().child(header).child(list).child(buttons))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(colors: &[&str]) -> Vec<String> {
        colors.iter().map(|c| c.to_string()).collect()
    }

    #[test]
    fn old_colors_map_by_name_then_by_index_then_to_the_default() {
        let old = names(&["", "soft", "power", "whisper", "falsetto"]);
        let new = names(&["", "power", "soft", "airy"]);

        let mappings = color_mappings(&old, &new);

        let pairs: Vec<_> = mappings.iter().map(|m| (m.name.as_str(), m.old_index, m.selected_index)).collect();
        assert_eq!(pairs, [("(Default)", 0, 0), ("soft", 1, 2), ("power", 2, 1), ("whisper", 3, 3), ("falsetto", 4, 0)]);
    }
}
