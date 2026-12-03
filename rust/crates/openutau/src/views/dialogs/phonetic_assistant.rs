//! `PhoneticAssistant` and its view model: the phonemes a built-in G2P gives a typed word,
//! with a button that copies them. The chosen G2P is kept in the preferences.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, ClipboardItem, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, SharedString, UTF16Selection, Window, WindowHandle,
};
use openutau_core::util::preferences;
use openutau_phonemizers::g2p::{self, G2pRef};

use super::drop_down::{self, DropDown};
use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{bounds_probe, button, combo_box, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const SIZE: (f32, f32) = (400.0, 136.0);
const MARGIN: f32 = 10.0;
/// The combo box's `Margin="0,0,0,4"`, the TextBox style's bottom margin and the Button
/// style's `Margin="0,4"`.
const ROW_GAP: f32 = 4.0;
const PHONEMES_HEIGHT: f32 = 40.0;

/// `G2ps`, by class name.
const G2PS: [(&str, fn() -> G2pRef); 13] = [
    ("ArpabetG2p", g2p::arpabet_g2p),
    ("ArpabetPlusG2p", g2p::arpabet_plus_g2p),
    ("FrenchG2p", g2p::french_g2p),
    ("FrenchMillefeuilleG2p", g2p::french_millefeuille_g2p),
    ("GermanG2p", g2p::german_g2p),
    ("GermanMarzipanG2p", g2p::german_marzipan_g2p),
    ("ItalianG2p", g2p::italian_g2p),
    ("PortugueseG2p", g2p::portuguese_g2p),
    ("RussianG2p", g2p::russian_g2p),
    ("SpanishG2p", g2p::spanish_g2p),
    ("KoreanG2p", g2p::korean_g2p),
    ("FilipinoG2p", g2p::filipino_g2p),
    ("UkrainianG2p", g2p::ukrainian_g2p),
];

thread_local! {
    static OPEN: RefCell<Option<WindowHandle<PhoneticAssistant>>> = const { RefCell::new(None) };
}

pub struct PhoneticAssistant {
    look: Look,
    g2p_index: usize,
    g2p: G2pRef,
    grapheme: TextBox,
    phonemes: String,
    combo_probe: BoundsCell,
    box_probe: BoundsCell,
    combo_open: bool,
    focus: FocusHandle,
}

/// `OnMenuPhoneticAssistant` and `ShowToolWindow`: the one window, without an owner, brought
/// to the front when it is already open.
pub fn open(owner: &Window, cx: &mut App, look: Look) {
    let existing = OPEN.with(|open| *open.borrow());
    if let Some(handle) = existing {
        if handle.update(cx, |_, window, _| super::modal::bring_to_front(super::modal::native_handle(window))).is_ok() {
            return;
        }
    }
    let options = DialogOptions { title: look.get("phoneticassistant.caption"), size: SIZE, resizable: false, placement: Placement::CenterScreen };
    let handle = super::open_unowned(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let name = preferences::get().phonetic_assistant.clone();
        let g2p_index = G2PS.iter().position(|(g2p_name, _)| *g2p_name == name).unwrap_or(0);
        let mut assistant = PhoneticAssistant {
            look,
            g2p_index,
            g2p: (G2PS[g2p_index].1)(),
            grapheme: TextBox::default(),
            phonemes: String::new(),
            combo_probe: BoundsCell::default(),
            box_probe: BoundsCell::default(),
            combo_open: false,
            focus,
        };
        assistant.select_g2p(g2p_index);
        assistant
    });
    OPEN.with(|open| *open.borrow_mut() = handle);
}

/// `Refresh`: the phonemes joined by spaces, or nothing for a word the G2P has none for.
fn query(g2p: &G2pRef, grapheme: &str) -> String {
    g2p.query(grapheme).map(|phonemes| phonemes.join(" ")).unwrap_or_default()
}

impl PhoneticAssistant {
    fn select_g2p(&mut self, index: usize) {
        self.g2p_index = index;
        self.g2p = (G2PS[index].1)();
        preferences::get_mut().phonetic_assistant = G2PS[index].0.to_string();
        preferences::save();
        self.refresh();
    }

    fn refresh(&mut self) {
        self.phonemes = query(&self.g2p, &self.grapheme.text);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.grapheme.focused {
            return;
        }
        let key = self.grapheme.key(event, cx);
        if key == TextBoxKey::Edited {
            self.refresh();
        }
        if key != TextBoxKey::Ignored {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if !self.combo_open {
            return None;
        }
        let bounds = self.combo_probe.get()?;
        let items: Vec<SharedString> = G2PS.iter().map(|(name, _)| SharedString::from(*name)).collect();
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.combo_open = false;
                this.select_g2p(index);
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.combo_open = false);
        Some(drop_down::combo_list(window, bounds, items, Some(self.g2p_index), drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }
}

impl EntityInputHandler for PhoneticAssistant {
    fn text_for_range(&mut self, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.grapheme.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.grapheme.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.grapheme.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.grapheme.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.grapheme.replace_text_in_range(range, text);
        self.refresh();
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
        self.grapheme.replace_and_mark_text_in_range(range, new_text, new_selected_range);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, element_bounds: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(self.grapheme.bounds_for_range_utf16(range_utf16, element_bounds, window, &self.look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for PhoneticAssistant {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;

        let toggle_combo: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.combo_open = !this.combo_open;
            cx.notify();
        }));
        let combo = combo_box("g2p", G2PS[self.g2p_index].0, true, &look, self.combo_probe.clone(), toggle_combo).mb(px(ROW_GAP));

        let mut grapheme = div()
            .id("grapheme")
            .relative()
            .mb(px(ROW_GAP))
            .child(self.grapheme.render(window, &look))
            .child(bounds_probe(self.box_probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.combo_open = false;
                    let left = this.box_probe.get().map_or(0.0, |bounds| f32::from(bounds.origin.x));
                    let look = this.look;
                    this.grapheme.click(f32::from(event.position.x) - left, window, &look);
                    cx.notify();
                }),
            );
        if self.grapheme.focused {
            let entity = cx.entity();
            let focus = self.focus.clone();
            grapheme = grapheme.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
        }

        let box_width = self.box_probe.get().map_or(SIZE.0 - 2.0 * MARGIN, |bounds| f32::from(bounds.size.width));
        let phonemes = TextBox::multiline(&self.phonemes);
        let phonemes = div().h(px(PHONEMES_HEIGHT)).mb(px(ROW_GAP)).child(phonemes.render_multiline(window, &look, box_width, theme.system_accent));

        let copy: ClickHandler = Box::new(cx.listener(|this, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(this.phonemes.clone()))));
        let copy = button("copy", look.get("phoneticassistant.copy"), true, &look, copy).my(px(ROW_GAP));

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.grapheme.focused = false;
                    this.combo_open = false;
                    cx.notify();
                }),
            )
            .child(div().m(px(MARGIN)).flex().flex_col().child(combo).child(grapheme).child(phonemes).child(copy))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arpabet_gives_the_cmudict_phonemes_of_a_word() {
        assert_eq!(query(&g2p::arpabet_g2p(), "hello"), "hh ah l ow");
    }

    #[test]
    fn an_empty_word_has_no_phonemes() {
        assert_eq!(query(&g2p::arpabet_g2p(), ""), "");
    }
}
