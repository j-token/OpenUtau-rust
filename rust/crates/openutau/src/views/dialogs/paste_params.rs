//! `PasteParamDialog` and `PasteParamViewModel`: which parameters of the copied notes to paste
//! onto the selected ones. Pitch points start checked. Enter or OK pastes, Escape cancels.

use gpui::{div, prelude::*, px, App, Context, FocusHandle, KeyDownEvent, ScrollHandle, Window};
use openutau_core::ustx::{NoteId, PartId, UExpressionType, UProject};
use openutau_doc::commands::{expression_note_has, SetNoteExpressionCommand, SetPitchPointsCommand, SetVibratoCommand};
use openutau_doc::DocManager;

use super::widgets::{button, row_label, scroll_indicator, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (300.0, 350.0);
const LIST_MARGIN: f32 = 10.0;
const BUTTON_ROW: f32 = 40.0;
const BUTTON_WIDTH: f32 = 100.0;
const ITEM_HEIGHT: f32 = 24.0;
const ITEM_PADDING: f32 = 4.0;

#[derive(Clone, Debug, PartialEq)]
pub enum PasteParameter {
    PitchPoints,
    Vibrato,
    Expression { name: String, abbr: String },
}

impl PasteParameter {
    fn name(&self) -> &str {
        match self {
            PasteParameter::PitchPoints => "pitch points",
            PasteParameter::Vibrato => "vibrato",
            PasteParameter::Expression { name, .. } => name,
        }
    }
}

/// Pitch points, vibrato, then the project's numerical and option expressions.
pub fn paste_parameters(project: &UProject) -> Vec<PasteParameter> {
    let expressions = project
        .expressions
        .iter()
        .filter(|(_, d)| matches!(d.kind, UExpressionType::Numerical | UExpressionType::Options))
        .map(|(abbr, d)| PasteParameter::Expression { name: d.name.clone(), abbr: abbr.clone() });
    [PasteParameter::PitchPoints, PasteParameter::Vibrato].into_iter().chain(expressions).collect()
}

/// `NotesViewModel.PasteSelectedParams` after OK: the copied notes are pasted onto the selected
/// ones in turn, starting over when there are more selected notes than copied ones.
pub fn paste_selected_params(doc: &mut DocManager, part_id: PartId, selected: &[NoteId], params: &[PasteParameter]) {
    let Some(copied) = doc.notes_clipboard.clone().filter(|notes| !notes.is_empty()) else {
        return;
    };
    doc.start_undo_group(Some("command.parameter.paste"), false);
    for (&note_id, copy) in selected.iter().zip(copied.iter().cycle()) {
        for param in params {
            let project = doc.project();
            match param {
                PasteParameter::PitchPoints => {
                    let command = SetPitchPointsCommand::new(project, part_id, vec![note_id], copy.pitch.clone());
                    doc.execute(Box::new(command));
                }
                PasteParameter::Vibrato => {
                    let command = SetVibratoCommand::new(project, part_id, note_id, copy.vibrato);
                    doc.execute(Box::new(command));
                }
                PasteParameter::Expression { abbr, .. } => {
                    let values = expression_note_has(copy, abbr);
                    let command = SetNoteExpressionCommand::new(project, part_id, note_id, abbr, values);
                    doc.execute(Box::new(command));
                }
            }
        }
    }
    doc.end_undo_group();
}

pub type OnFinish = Box<dyn FnOnce(Vec<PasteParameter>, &mut App)>;

pub struct PasteParamDialog {
    look: Look,
    params: Vec<PasteParameter>,
    checked: Vec<bool>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    on_finish: Option<OnFinish>,
}

pub fn open(owner: &Window, cx: &mut App, look: Look, project: &UProject, on_finish: OnFinish) {
    let params = paste_parameters(project);
    let mut checked = vec![false; params.len()];
    checked[0] = true;
    let options = DialogOptions { title: look.get("context.note.pasteparameters"), size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        PasteParamDialog { look, params, checked, scroll: ScrollHandle::new(), focus, on_finish: Some(on_finish) }
    });
}

impl PasteParamDialog {
    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let selected = self.params.iter().zip(&self.checked).filter(|(_, checked)| **checked).map(|(p, _)| p.clone()).collect();
        if let Some(on_finish) = self.on_finish.take() {
            on_finish(selected, cx);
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
}

impl Render for PasteParamDialog {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let hover = theme.button_background_pointer_over;
        let selected_background = look.list_selected();
        let selected_hover = look.list_selected_pointer_over();
        let mut items = div().id("params").size_full().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col();
        for (index, param) in self.params.iter().enumerate() {
            let content_height = ITEM_HEIGHT - 2.0 * ITEM_PADDING;
            let mut item = div()
                .id(("param", index))
                .flex_none()
                .h(px(ITEM_HEIGHT))
                .p(px(ITEM_PADDING))
                .child(row_label(param.name().to_string(), FONT_SIZE, theme.foreground, content_height))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.checked[index] = !this.checked[index];
                    cx.notify();
                }));
            item = if self.checked[index] { item.bg(selected_background).hover(move |style| style.bg(selected_hover)) } else { item.hover(move |style| style.bg(hover)) };
            items = items.child(item);
        }
        let list = div().relative().flex_1().min_h_0().m(px(LIST_MARGIN)).child(items).child(scroll_indicator(self.scroll.clone()));
        let on_ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let buttons = div()
            .flex_none()
            .h(px(BUTTON_ROW))
            .flex()
            .justify_center()
            .items_center()
            .child(button("ok", "OK", true, &look, on_ok).w(px(BUTTON_WIDTH)));
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .child(list)
            .child(buttons)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openutau_core::ustx::UExpressionDescriptor;

    #[test]
    fn paste_parameters_skip_curve_expressions() {
        let mut project = UProject::default();
        project.expressions.clear();
        project.expressions.insert("vel".into(), UExpressionDescriptor::numerical("velocity", "vel", 0.0, 200.0, 100.0));
        project.expressions.insert("pitd".into(), UExpressionDescriptor::curve("pitch deviation", "pitd", -1200.0, 1200.0, 0.0));

        let params = paste_parameters(&project);

        let names: Vec<_> = params.iter().map(PasteParameter::name).collect();
        assert_eq!(names, ["pitch points", "vibrato", "velocity"]);
    }
}
