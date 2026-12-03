//! `TimeSignatureDialog`: beats per bar and beat unit in two combo boxes over an OK button.

use std::rc::Rc;

use gpui::{div, prelude::*, px, App, Context, SharedString, Window};

use super::drop_down::{self, DropDown};
use super::widgets::{button, combo_box, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (320.0, 100.0);
/// Fluent's `ComboBox.MaxDropDownHeight`.
const MAX_DROP_DOWN_HEIGHT: f32 = 504.0;
const BEAT_UNITS: [i32; 6] = [1, 2, 4, 8, 16, 32];

pub type OnOk = Box<dyn FnOnce(i32, i32, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combo {
    BeatPerBar,
    BeatUnit,
}

pub struct TimeSignatureDialog {
    look: Look,
    beat_per_bar: i32,
    beat_unit: i32,
    popup: Option<Combo>,
    probes: [BoundsCell; 2],
    on_ok: Option<OnOk>,
}

pub fn open(owner: &Window, cx: &mut App, look: Look, beat_per_bar: i32, beat_unit: i32, on_ok: OnOk) {
    let options = DialogOptions { title: look.get("dialogs.timesig.caption"), size: SIZE, resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |_, _| TimeSignatureDialog {
        look,
        beat_per_bar,
        beat_unit,
        popup: None,
        probes: Default::default(),
        on_ok: Some(on_ok),
    });
}

fn items(combo: Combo) -> Vec<i32> {
    match combo {
        Combo::BeatPerBar => (1..=32).collect(),
        Combo::BeatUnit => BEAT_UNITS.to_vec(),
    }
}

impl TimeSignatureDialog {
    fn value(&self, combo: Combo) -> i32 {
        match combo {
            Combo::BeatPerBar => self.beat_per_bar,
            Combo::BeatUnit => self.beat_unit,
        }
    }

    fn select(&mut self, combo: Combo, index: usize) {
        let value = items(combo)[index];
        match combo {
            Combo::BeatPerBar => self.beat_per_bar = value,
            Combo::BeatUnit => self.beat_unit = value,
        }
        self.popup = None;
    }

    fn finish(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(on_ok) = self.on_ok.take() {
            on_ok(self.beat_per_bar, self.beat_unit, cx);
        }
        super::close(window);
    }

    /// A value outside the list, like a time signature from an imported file, shows empty as
    /// the original's unmatched `SelectedItem` does.
    fn render_combo(&self, combo: Combo, cx: &mut Context<Self>) -> impl IntoElement {
        let value = self.value(combo);
        let text = if items(combo).contains(&value) { value.to_string() } else { String::new() };
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.popup = if this.popup == Some(combo) { None } else { Some(combo) };
            cx.notify();
        }));
        let id = match combo {
            Combo::BeatPerBar => "beat-per-bar",
            Combo::BeatUnit => "beat-unit",
        };
        combo_box(id, &text, true, &self.look, self.probes[combo as usize].clone(), on_click).flex_1().m(px(4.0))
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let combo = self.popup?;
        let bounds = self.probes[combo as usize].get()?;
        let values = items(combo);
        let labels: Vec<SharedString> = values.iter().map(|v| SharedString::from(v.to_string())).collect();
        let selected = values.iter().position(|v| *v == self.value(combo));
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new({
            let entity = entity.clone();
            move |index, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    this.select(combo, index);
                    cx.notify();
                });
            }
        });
        let on_dismiss = Rc::new(move |cx: &mut App| {
            let _ = entity.update(cx, |this, cx| {
                this.popup = None;
                cx.notify();
            });
        });
        Some(drop_down::combo_list(window, bounds, labels, selected, MAX_DROP_DOWN_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl Render for TimeSignatureDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
        let combos = div()
            .flex()
            .mx(px(4.0))
            .child(self.render_combo(Combo::BeatPerBar, cx))
            .child(self.render_combo(Combo::BeatUnit, cx));
        let on_ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.finish(window, cx)));
        let ok = button("ok", "OK", true, &look, on_ok).mx(px(8.0)).my(px(4.0));
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .justify_center()
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.popup.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(combos)
            .child(ok)
    }
}
