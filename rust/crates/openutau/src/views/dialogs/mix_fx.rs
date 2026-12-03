//! `MixFxDialog` and `MixFxViewModel`: a track's Track Polish rack of EQ, compressor and reverb
//! faceplates. Every edit is applied to the track at once; OK keeps the edits and Cancel or the
//! title bar's close button puts back the effects the track had when the rack opened.
//! `Knob` and the curve screens of `MixFxDisplays` are painted here too.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use gpui::{
    canvas, div, linear_color_stop, linear_gradient, point, prelude::*, px, rgb, size, AnyWindowHandle, App,
    Bounds, BoxShadow, Context, Div, FontWeight, MouseButton, MouseDownEvent, MouseMoveEvent, PathBuilder, Pixels, Rgba, ScrollDelta,
    ScrollWheelEvent, SharedString, Window,
};
use openutau_audio::signal_chain::effects::{fx_presets, BiquadEq, Freeverb, SimpleCompressor};
use openutau_audio::signal_chain::{CHANNELS, EQ_MID_Q, SAMPLE_RATE};
use openutau_core::ustx::UMixFx;
use openutau_core::util::preferences::{self, MixFxUserPreset};

use super::drop_down::{self, DropDown, DropDownContent};
use super::type_in::{self, TypeInOptions};
use super::widgets::{button, combo_box, text_line_height, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::{kerned_font, with_opacity, UiFont};

const WIDTH: f32 = 840.0;
const MARGIN: f32 = 10.0;
const BAR_PADDING: (f32, f32) = (12.0, 8.0);
const BAR_RADIUS: f32 = 6.0;
const TOP_BAR_HEIGHT: f32 = 36.0;
const BOTTOM_BAR_HEIGHT: f32 = 44.0;
const PLATE_GAP: f32 = 8.0;
const PLATE_PADDING: (f32, f32, f32, f32) = (18.0, 12.0, 18.0, 22.0);
const TITLE_ROW_MARGIN: (f32, f32) = (8.0, 10.0);
const SCREEN_HEIGHT: f32 = 120.0;
const PRESET_HEIGHT: f32 = 26.0;
const BEZEL_BORDER: f32 = 2.0;
const KNOBS_MARGIN_TOP: f32 = 14.0;
const RULE_MARGIN: f32 = 10.0;
const LARGE_KNOB: f32 = 68.0;
const SMALL_KNOB: f32 = 52.0;
const SCREW_SIZE: f32 = 11.0;
const SCREW_MARGIN: f32 = 7.0;
const CAPTION_SIZE: f32 = 11.0;
const TITLE_SIZE: f32 = 17.0;
const LIBRARY_COMBO_WIDTH: f32 = 240.0;
const BUTTON_MIN_WIDTH: f32 = 70.0;
const MAX_DROP_DOWN_HEIGHT: f32 = drop_down::MAX_HEIGHT;
const PRESET_ITEM_HEIGHT: f32 = 24.0;
/// `FontFamily.Default`, which the screens' scale labels use.
const LABEL_FAMILY: &str = "Segoe UI";
const LABEL_SIZE: f32 = 9.0;

/// `Knob`: 21 tick dots over a 270° sweep; 200 px of vertical drag turns it end to end.
const TICK_COUNT: usize = 21;
const SWEEP_DEGREES: f64 = 270.0;
const DRAG_PIXELS: f64 = 200.0;
const FINE_FACTOR: f64 = 0.1;

fn argb(value: u32) -> Rgba {
    let mut color = rgb(value & 0xFF_FFFF);
    color.a = (value >> 24) as f32 / 255.0;
    color
}

struct RackColors {
    background: Rgba,
    bar: Rgba,
    text: Rgba,
    text_dim: Rgba,
}

fn rack_colors(dark: bool) -> RackColors {
    if dark {
        RackColors { background: rgb(0x181818), bar: rgb(0x262626), text: rgb(0xE0E0E0), text_dim: rgb(0xA8A8A8) }
    } else {
        RackColors { background: rgb(0xCFCFCF), bar: rgb(0xEDEDED), text: rgb(0x1E1E1E), text_dim: rgb(0x555555) }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Module {
    Eq,
    Comp,
    Reverb,
}

/// The `Border.Resources` of a faceplate.
#[derive(Clone, Copy)]
struct PlateColors {
    plate: Rgba,
    title: Rgba,
    text: Rgba,
    text_dim: Rgba,
    rule: Rgba,
    tick: Rgba,
    tick_active: Rgba,
    knob_cap: Rgba,
    knob_pointer: Rgba,
    screen_background: Rgba,
    screen_curve: Rgba,
    screen_grid: Rgba,
    screen_hover: Rgba,
}

fn plate_colors(module: Module, dark: bool) -> PlateColors {
    match module {
        Module::Eq => PlateColors {
            plate: if dark { rgb(0x1F3656) } else { rgb(0x2B5283) },
            title: rgb(0xF2F6FA),
            text: rgb(0xE6EDF5),
            text_dim: rgb(0xAFC2D9),
            rule: argb(0x33FFFFFF),
            tick: rgb(0x4D6A8E),
            tick_active: rgb(0x8FD8FF),
            knob_cap: rgb(0xB9B1A4),
            knob_pointer: rgb(0x1A1A1A),
            screen_background: rgb(0x0B1622),
            screen_curve: rgb(0x6FC8FF),
            screen_grid: rgb(0x5C7A99),
            screen_hover: rgb(0x1A2C40),
        },
        Module::Comp => PlateColors {
            plate: if dark { rgb(0x1C1C1C) } else { rgb(0x2B2B2B) },
            title: rgb(0xD8D8D8),
            text: rgb(0xE2E2E2),
            text_dim: rgb(0xABABAB),
            rule: argb(0x26FFFFFF),
            tick: rgb(0x4A4A4A),
            tick_active: rgb(0xF2B544),
            knob_cap: rgb(0xCFCFCF),
            knob_pointer: rgb(0x1A1A1A),
            screen_background: rgb(0xEADBAE),
            screen_curve: rgb(0x8C2416),
            screen_grid: rgb(0x7D6B3E),
            screen_hover: rgb(0xDCCB98),
        },
        Module::Reverb => PlateColors {
            plate: if dark { rgb(0xE0D8C8) } else { rgb(0xF0E9DB) },
            title: rgb(0xA3281E),
            text: rgb(0x2B2621),
            text_dim: rgb(0x5E564C),
            rule: argb(0x30000000),
            tick: rgb(0xB5AC9C),
            tick_active: rgb(0xB8342A),
            knob_cap: rgb(0x2E2E2E),
            knob_pointer: rgb(0xF0F0F0),
            screen_background: rgb(0x231F1A),
            screen_curve: rgb(0xD9B872),
            screen_grid: rgb(0x8C7D62),
            screen_hover: rgb(0x332D25),
        },
    }
}

/// The knobs of the rack, with the `Minimum`, `Maximum` and `DefaultValue` of each.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Knob {
    EqLow,
    EqMid,
    EqHigh,
    EqFreq,
    CompThreshold,
    CompRatio,
    CompMakeup,
    ReverbSize,
    ReverbDamp,
    ReverbPreDelay,
    ReverbWet,
}

impl Knob {
    fn range(self) -> (f64, f64, f64) {
        match self {
            Knob::EqLow | Knob::EqMid | Knob::EqHigh => (-12.0, 12.0, 0.0),
            Knob::EqFreq => (200.0, 6000.0, 3000.0),
            Knob::CompThreshold => (-40.0, 0.0, 0.0),
            Knob::CompRatio => (1.0, 20.0, 1.0),
            Knob::CompMakeup => (0.0, 12.0, 0.0),
            Knob::ReverbSize => (0.0, 1.0, 0.3),
            Knob::ReverbDamp => (0.0, 1.0, 0.5),
            Knob::ReverbPreDelay => (0.0, 200.0, 0.0),
            Knob::ReverbWet => (0.0, 2.0, 1.0),
        }
    }

    fn value(self, fx: &UMixFx) -> f64 {
        match self {
            Knob::EqLow => fx.eq_low_db,
            Knob::EqMid => fx.eq_mid_db,
            Knob::EqHigh => fx.eq_high_db,
            Knob::EqFreq => fx.eq_mid_freq,
            Knob::CompThreshold => fx.comp_threshold_db,
            Knob::CompRatio => fx.comp_ratio,
            Knob::CompMakeup => fx.comp_makeup_db,
            Knob::ReverbSize => fx.reverb_size,
            Knob::ReverbDamp => fx.reverb_damp,
            Knob::ReverbPreDelay => fx.reverb_pre_delay_ms,
            Knob::ReverbWet => fx.reverb_wet,
        }
    }

    fn value_mut(self, fx: &mut UMixFx) -> &mut f64 {
        match self {
            Knob::EqLow => &mut fx.eq_low_db,
            Knob::EqMid => &mut fx.eq_mid_db,
            Knob::EqHigh => &mut fx.eq_high_db,
            Knob::EqFreq => &mut fx.eq_mid_freq,
            Knob::CompThreshold => &mut fx.comp_threshold_db,
            Knob::CompRatio => &mut fx.comp_ratio,
            Knob::CompMakeup => &mut fx.comp_makeup_db,
            Knob::ReverbSize => &mut fx.reverb_size,
            Knob::ReverbDamp => &mut fx.reverb_damp,
            Knob::ReverbPreDelay => &mut fx.reverb_pre_delay_ms,
            Knob::ReverbWet => &mut fx.reverb_wet,
        }
    }

    /// The `StringFormat` of the value under the knob.
    fn format(self, value: f64) -> String {
        match self {
            Knob::EqLow | Knob::EqMid | Knob::EqHigh => format!("{} dB", signed_one_decimal(value)),
            Knob::EqFreq => format!("{value:.0} Hz"),
            Knob::CompThreshold | Knob::CompMakeup => format!("{value:.1} dB"),
            Knob::CompRatio => format!("{value:.1}:1"),
            Knob::ReverbSize | Knob::ReverbDamp | Knob::ReverbWet => format!("{value:.2}"),
            Knob::ReverbPreDelay => format!("{value:.0} ms"),
        }
    }
}

/// `{0:+0.0;-0.0;0.0}`: a value that rounds to zero uses the zero section.
fn signed_one_decimal(value: f64) -> String {
    let rounded = (value * 10.0).round() / 10.0;
    if rounded == 0.0 {
        "0.0".to_string()
    } else if rounded > 0.0 {
        format!("+{rounded:.1}")
    } else {
        format!("{rounded:.1}")
    }
}

/// `MixFxViewModel.PrettyLabel`: `vocal_air` reads "Vocal Air".
fn pretty_label(key: &str) -> String {
    key.split('_')
        .map(|part| {
            let mut chars = part.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().chain(chars).collect(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn preset_names(module: Module) -> &'static [&'static str] {
    match module {
        Module::Eq => &fx_presets::EQ_PRESET_NAMES,
        Module::Comp => &fx_presets::COMP_PRESET_NAMES,
        Module::Reverb => &fx_presets::REVERB_PRESET_NAMES,
    }
}

/// `FindOrFirst`: an unknown preset key selects the first preset.
fn preset_or_first(module: Module, key: &str) -> &'static str {
    let names = preset_names(module);
    names.iter().copied().find(|n| *n == key).unwrap_or(names[0])
}

/// `MixFxViewModel.BuildDefaultFx`: the Recommended settings behind the library's Default entry.
pub fn default_fx() -> UMixFx {
    let eq = fx_presets::eq("vocal_air").unwrap();
    let comp = fx_presets::comp("gentle").unwrap();
    let reverb = fx_presets::reverb("small_room").unwrap();
    UMixFx {
        enabled: true,
        eq_preset: "vocal_air".into(),
        eq_low_db: eq.low_db,
        eq_mid_freq: eq.mid_freq,
        eq_mid_db: eq.mid_db,
        eq_high_db: eq.high_db,
        comp_preset: "gentle".into(),
        comp_threshold_db: comp.threshold_db,
        comp_ratio: comp.ratio,
        comp_makeup_db: comp.makeup_db,
        reverb_preset: "small_room".into(),
        reverb_size: reverb.room_size,
        reverb_damp: reverb.damp,
        reverb_wet: 1.0,
        reverb_pre_delay_ms: reverb.pre_delay_ms,
        ..UMixFx::default()
    }
}

/// Picking a preset reloads its parameters into the knobs; the reverb's wet knob goes back to 1.
fn load_preset(fx: &mut UMixFx, module: Module, key: &str) {
    match module {
        Module::Eq => {
            if let Some(eq) = fx_presets::eq(key) {
                (fx.eq_low_db, fx.eq_mid_freq, fx.eq_mid_db, fx.eq_high_db) = (eq.low_db, eq.mid_freq, eq.mid_db, eq.high_db);
            }
        }
        Module::Comp => {
            if let Some(comp) = fx_presets::comp(key) {
                (fx.comp_threshold_db, fx.comp_ratio, fx.comp_makeup_db) = (comp.threshold_db, comp.ratio, comp.makeup_db);
            }
        }
        Module::Reverb => {
            if let Some(reverb) = fx_presets::reverb(key) {
                (fx.reverb_size, fx.reverb_damp, fx.reverb_wet, fx.reverb_pre_delay_ms) = (reverb.room_size, reverb.damp, 1.0, reverb.pre_delay_ms);
            }
        }
    }
}

/// `LoadUserPreset`: the rack takes the preset's settings, and stays powered if it was.
fn load_user_preset(fx: &mut UMixFx, preset: &UMixFx) {
    let enabled = preset.enabled || fx.enabled;
    *fx = preset.clone();
    fx.enabled = enabled;
    fx.eq_preset = preset_or_first(Module::Eq, &preset.eq_preset).to_string();
    fx.comp_preset = preset_or_first(Module::Comp, &preset.comp_preset).to_string();
    fx.reverb_preset = preset_or_first(Module::Reverb, &preset.reverb_preset).to_string();
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LibraryEntry {
    Default,
    Saved(usize),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Combo {
    Preset(Module),
    Library,
}

/// What the rack does to the track: `set` applies effects to it, `apply_on_export` reports OK.
pub struct MixFxActions {
    pub set: Rc<dyn Fn(Option<UMixFx>, &mut App)>,
}

thread_local! {
    /// `MixFxDialog.open`: one rack per track.
    static OPEN: RefCell<HashMap<usize, AnyWindowHandle>> = RefCell::new(HashMap::new());
}

pub struct MixFxDialog {
    look: Look,
    track_name: String,
    original: Option<UMixFx>,
    fx: UMixFx,
    apply_on_export: bool,
    library: Vec<MixFxUserPreset>,
    selected_library: Option<LibraryEntry>,
    popup: Option<Combo>,
    probes: HashMap<&'static str, BoundsCell>,
    drag: Option<(Knob, f32)>,
    revert_on_close: bool,
    actions: MixFxActions,
}

/// `MixFxDialog.Open`: brings the track's rack to the front, or opens one beside the owner.
pub fn open(owner: &Window, cx: &mut App, look: Look, track_no: usize, track_name: &str, mix_fx: Option<UMixFx>, actions: MixFxActions) {
    let existing = OPEN.with(|open| open.borrow().get(&track_no).copied());
    if let Some(handle) = existing {
        if handle.update(cx, |_, window, _| window.activate_window()).is_ok() {
            return;
        }
    }
    let track_name = track_name.to_string();
    let (apply_on_export, library) = {
        let prefs = preferences::get();
        (prefs.mix_fx_apply_on_export_mixdown, prefs.mix_fx_user_presets.clone())
    };
    let mut fx = mix_fx.clone().unwrap_or_default();
    fx.enabled = mix_fx.as_ref().is_some_and(|f| f.enabled);
    fx.eq_preset = preset_or_first(Module::Eq, &fx.eq_preset).to_string();
    fx.comp_preset = preset_or_first(Module::Comp, &fx.comp_preset).to_string();
    fx.reverb_preset = preset_or_first(Module::Reverb, &fx.reverb_preset).to_string();
    let options = DialogOptions { title: look.get("mixfx.caption"), size: (WIDTH, content_height()), resizable: false, placement: Placement::CenterOwner };
    let handle = super::open_window(owner, cx, options, move |_, cx| {
        cx.on_release(move |this: &mut MixFxDialog, cx| {
            OPEN.with(|open| open.borrow_mut().remove(&track_no));
            if this.revert_on_close {
                let set = this.actions.set.clone();
                let original = this.original.clone();
                cx.defer(move |cx| set(original, cx));
            }
        })
        .detach();
        MixFxDialog {
            look,
            track_name,
            original: mix_fx,
            fx,
            apply_on_export,
            library,
            selected_library: None,
            popup: None,
            probes: HashMap::new(),
            drag: None,
            revert_on_close: true,
            actions,
        }
    });
    if let Some(handle) = handle {
        OPEN.with(|open| open.borrow_mut().insert(track_no, handle.into()));
    }
}

/// `SizeToContent="Height"`: the two bars and the faceplates with their margins.
fn content_height() -> f32 {
    let caption = text_line_height("A", CAPTION_SIZE);
    let title_row = text_line_height("A", TITLE_SIZE) + TITLE_ROW_MARGIN.1;
    let bezel = 2.0 * BEZEL_BORDER + SCREEN_HEIGHT + PRESET_HEIGHT;
    let knob_cell = |knob: f32| 2.0 * caption + 2.0 + knob;
    let plate = 2.0 + PLATE_PADDING.1 + title_row + bezel + KNOBS_MARGIN_TOP + knob_cell(LARGE_KNOB) + 2.0 * RULE_MARGIN + 1.0 + knob_cell(SMALL_KNOB) + PLATE_PADDING.3;
    4.0 * MARGIN + TOP_BAR_HEIGHT + plate + BOTTOM_BAR_HEIGHT
}

impl MixFxDialog {
    fn dark(&self) -> bool {
        self.look.theme.is_dark_mode
    }

    fn probe(&mut self, key: &'static str) -> BoundsCell {
        self.probes.entry(key).or_default().clone()
    }

    /// The live preview: every edit replaces the track's effects.
    fn changed(&mut self, cx: &mut Context<Self>) {
        (self.actions.set)(Some(self.fx.clone()), cx);
        cx.notify();
    }

    fn library_fx(&self, entry: LibraryEntry) -> Option<UMixFx> {
        match entry {
            LibraryEntry::Default => Some(default_fx()),
            LibraryEntry::Saved(index) => self.library.get(index).map(|p| p.fx.clone()),
        }
    }

    fn select_library(&mut self, entry: Option<LibraryEntry>, cx: &mut Context<Self>) {
        self.selected_library = entry;
        if let Some(preset) = entry.and_then(|e| self.library_fx(e)) {
            load_user_preset(&mut self.fx, &preset);
        }
        self.changed(cx);
    }

    fn select_preset(&mut self, module: Module, key: &'static str, cx: &mut Context<Self>) {
        let current = match module {
            Module::Eq => &mut self.fx.eq_preset,
            Module::Comp => &mut self.fx.comp_preset,
            Module::Reverb => &mut self.fx.reverb_preset,
        };
        if current != key {
            *current = key.to_string();
            load_preset(&mut self.fx, module, key);
        }
        self.changed(cx);
    }

    fn set_knob(&mut self, knob: Knob, value: f64, cx: &mut Context<Self>) {
        let (min, max, _) = knob.range();
        *knob.value_mut(&mut self.fx) = value.clamp(min, max);
        self.changed(cx);
    }

    fn nudge(&mut self, knob: Knob, delta: f64, cx: &mut Context<Self>) {
        let value = knob.value(&self.fx) + delta;
        self.set_knob(knob, value, cx);
    }

    fn persist_library(&self) {
        preferences::get_mut().mix_fx_user_presets = self.library.clone();
        preferences::save();
    }

    /// `SaveUserPresetAsync`: a name that is new adds a preset, a saved name replaces it, and
    /// the Default entry's name is refused.
    fn save_preset(&mut self, name: String, cx: &mut Context<Self>) {
        if name.trim().is_empty() || name == self.look.get("mixfx.library.default") {
            return;
        }
        let snapshot = MixFxUserPreset { name: name.clone(), fx: self.fx.clone() };
        let index = match self.library.iter().position(|p| p.name == name) {
            Some(index) => {
                self.library[index] = snapshot;
                index
            }
            None => {
                self.library.push(snapshot);
                self.library.len() - 1
            }
        };
        self.persist_library();
        self.select_library(Some(LibraryEntry::Saved(index)), cx);
    }

    fn delete_preset(&mut self, cx: &mut Context<Self>) {
        let Some(LibraryEntry::Saved(index)) = self.selected_library else {
            return;
        };
        self.library.remove(index);
        self.persist_library();
        self.selected_library = None;
        self.changed(cx);
    }

    fn ask_preset_name(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        let options = TypeInOptions { title: self.look.get("mixfx.library.save"), text: "", prompt: None, height: None };
        type_in::open(
            window,
            cx,
            self.look,
            options,
            Box::new(move |name, _, cx| {
                let _ = entity.update(cx, |this, cx| this.save_preset(name, cx));
            }),
        );
    }

    fn ok(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.revert_on_close = false;
        (self.actions.set)(Some(self.fx.clone()), cx);
        preferences::get_mut().mix_fx_apply_on_export_mixdown = self.apply_on_export;
        preferences::save();
        window.remove_window();
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some((knob, last_y)) = self.drag else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.drag = None;
            return;
        }
        let y = f32::from(event.position.y);
        let (min, max, _) = knob.range();
        let mut scale = (max - min) / DRAG_PIXELS;
        if event.modifiers.shift {
            scale *= FINE_FACTOR;
        }
        self.drag = Some((knob, y));
        self.nudge(knob, (last_y - y) as f64 * scale, cx);
    }

    fn render_bar(&self) -> Div {
        let rack = rack_colors(self.dark());
        div().flex_none().flex().items_center().px(px(BAR_PADDING.0)).py(px(BAR_PADDING.1)).rounded(px(BAR_RADIUS)).bg(rack.bar)
    }

    fn render_top_bar(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let rack = rack_colors(self.dark());
        let on_toggle_export = cx.listener(|this, _, _, cx| {
            this.apply_on_export = !this.apply_on_export;
            cx.notify();
        });
        let export = div()
            .id("apply-on-export")
            .flex()
            .items_center()
            .gap(px(6.0))
            .mr(px(20.0))
            .cursor_pointer()
            .child(check_box(self.apply_on_export, look))
            .child(text(look.get("mixfx.applyonexport"), FONT_SIZE, FontWeight::NORMAL, rack.text))
            .on_click(on_toggle_export);
        let on_recommended: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.select_library(Some(LibraryEntry::Default), cx)));
        let on_power = cx.listener(|this, _, _, cx| {
            this.fx.enabled = !this.fx.enabled;
            this.changed(cx);
        });
        self.render_bar()
            .h(px(TOP_BAR_HEIGHT))
            .child(spaced_text("TRACK", CAPTION_SIZE, FontWeight::SEMIBOLD, 1.0, rack.text_dim).mr(px(10.0)))
            .child(text(self.track_name.clone(), 14.0, FontWeight::SEMIBOLD, rack.text))
            .child(div().flex_1())
            .child(export)
            .child(button("recommended", look.get("mixfx.recommended"), true, look, on_recommended).rounded(px(3.0)).mr(px(20.0)))
            .child(power_switch("power", self.fx.enabled, false, Some(rack.text)).on_click(on_power))
    }

    fn render_bottom_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let rack = rack_colors(self.dark());
        let library_text = match self.selected_library {
            Some(LibraryEntry::Default) => look.get("mixfx.library.default").to_string(),
            Some(LibraryEntry::Saved(index)) => self.library.get(index).map_or_else(String::new, |p| p.name.clone()),
            None => String::new(),
        };
        let on_library: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.popup = if this.popup == Some(Combo::Library) { None } else { Some(Combo::Library) };
            cx.notify();
        }));
        let mut combo = combo_box("library", &library_text, true, &look, self.probe("library"), on_library).w(px(LIBRARY_COMBO_WIDTH)).rounded(px(3.0));
        if self.selected_library.is_none() {
            let placeholder = div()
                .absolute()
                .left(px(4.0))
                .top_0()
                .child(super::widgets::row_label(look.get("mixfx.library.placeholder"), FONT_SIZE, look.base(0.6), 18.0));
            combo = combo.child(placeholder);
        }
        let on_save: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.ask_preset_name(window, cx)));
        let on_delete: ClickHandler = Box::new(cx.listener(|this, _, _, cx| this.delete_preset(cx)));
        let can_delete = matches!(self.selected_library, Some(LibraryEntry::Saved(_)));
        let on_cancel: ClickHandler = Box::new(|_, window, _| window.remove_window());
        let on_ok: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.ok(window, cx)));
        self.render_bar()
            .h(px(BOTTOM_BAR_HEIGHT))
            .child(spaced_text(look.get("mixfx.library"), CAPTION_SIZE, FontWeight::SEMIBOLD, 1.0, rack.text_dim).mr(px(10.0)))
            .child(combo)
            .child(button("save", look.get("mixfx.library.save"), true, &look, on_save).rounded(px(3.0)).ml(px(6.0)))
            .child(button("delete", look.get("mixfx.library.delete"), can_delete, &look, on_delete).rounded(px(3.0)).ml(px(6.0)))
            .child(div().flex_1())
            .child(button("cancel", look.get("button.cancel"), true, &look, on_cancel).rounded(px(3.0)).min_w(px(BUTTON_MIN_WIDTH)).mr(px(8.0)))
            .child(button("ok", look.get("button.ok"), true, &look, on_ok).rounded(px(3.0)).min_w(px(BUTTON_MIN_WIDTH)))
    }

    fn render_knob(&self, knob: Knob, label: &'static str, size: f32, colors: &PlateColors, cap: Option<(Rgba, Rgba)>, cx: &mut Context<Self>) -> Div {
        let value = knob.value(&self.fx);
        let (min, max, default) = knob.range();
        let (cap_color, pointer) = cap.unwrap_or((colors.knob_cap, colors.knob_pointer));
        let style = KnobStyle { cap: cap_color, pointer, tick: colors.tick, tick_active: colors.tick_active };
        let dial = div()
            .id(SharedString::from(format!("knob-{knob:?}")))
            .size(px(size))
            .cursor(gpui::CursorStyle::ResizeUpDown)
            .child(canvas(|_, _, _| {}, move |bounds, _, window, _| paint_knob(window, bounds, value, min, max, &style)).size_full())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    cx.stop_propagation();
                    if event.click_count == 2 {
                        this.drag = None;
                        this.set_knob(knob, default, cx);
                    } else {
                        this.drag = Some((knob, f32::from(event.position.y)));
                    }
                }),
            )
            .on_scroll_wheel(cx.listener(move |this, event: &ScrollWheelEvent, _, cx| {
                let notches = match event.delta {
                    ScrollDelta::Lines(lines) => lines.y as f64,
                    ScrollDelta::Pixels(pixels) => f32::from(pixels.y) as f64 / 50.0,
                };
                let mut step = (max - min) / 100.0;
                if event.modifiers.shift {
                    step *= FINE_FACTOR;
                }
                this.nudge(knob, notches * step, cx);
            }));
        div()
            .flex()
            .flex_col()
            .items_center()
            .gap(px(1.0))
            .child(spaced_text(label, CAPTION_SIZE, FontWeight::SEMIBOLD, 1.0, colors.text))
            .child(dial)
            .child(text(knob.format(value), CAPTION_SIZE, FontWeight::NORMAL, colors.text_dim))
    }

    fn render_preset_combo(&mut self, module: Module, colors: &PlateColors, cx: &mut Context<Self>) -> impl IntoElement {
        let key = match module {
            Module::Eq => &self.fx.eq_preset,
            Module::Comp => &self.fx.comp_preset,
            Module::Reverb => &self.fx.reverb_preset,
        };
        let label = pretty_label(key);
        let probe_key = match module {
            Module::Eq => "eq",
            Module::Comp => "comp",
            Module::Reverb => "reverb",
        };
        let hover = colors.screen_hover;
        let curve = colors.screen_curve;
        div()
            .id(probe_key)
            .relative()
            .h(px(PRESET_HEIGHT))
            .border_t_1()
            .border_color(colors.screen_grid)
            .pl(px(8.0))
            .flex()
            .items_center()
            .hover(move |style| style.bg(hover))
            .child(spaced_text(label, FONT_SIZE, FontWeight::SEMIBOLD, 1.0, curve))
            .child(div().absolute().top(px(9.0)).right(px(9.0)).w(px(14.0)).h(px(8.0)).child(super::widgets::stroke(vec![(1.0, 1.0), (7.0, 7.0), (13.0, 1.0)], 1.0, curve)))
            .child(super::widgets::bounds_probe(self.probe(probe_key)))
            .on_click(cx.listener(move |this, _, _, cx| {
                let combo = Combo::Preset(module);
                this.popup = if this.popup == Some(combo) { None } else { Some(combo) };
                cx.notify();
            }))
    }

    fn render_plate(&mut self, module: Module, cx: &mut Context<Self>) -> impl IntoElement {
        let colors = plate_colors(module, self.dark());
        let (title, module_enabled) = match module {
            Module::Eq => ("EQ", self.fx.eq_enabled),
            Module::Comp => ("COMPRESSOR", self.fx.comp_enabled),
            Module::Reverb => ("REVERB", self.fx.reverb_enabled),
        };
        let on_power = cx.listener(move |this, _, _, cx| {
            let enabled = match module {
                Module::Eq => &mut this.fx.eq_enabled,
                Module::Comp => &mut this.fx.comp_enabled,
                Module::Reverb => &mut this.fx.reverb_enabled,
            };
            *enabled = !*enabled;
            this.changed(cx);
        });
        let title_row = div()
            .flex()
            .items_center()
            .justify_between()
            .ml(px(TITLE_ROW_MARGIN.0))
            .mb(px(TITLE_ROW_MARGIN.1))
            .child(spaced_text(title, TITLE_SIZE, FontWeight::BOLD, 2.0, colors.title))
            .child(power_switch(SharedString::from(format!("power-{module:?}")), module_enabled, !self.fx.enabled, None).on_click(on_power));
        let fx = self.fx.clone();
        let screen = canvas(|_, _, _| {}, move |bounds, _, window, cx| paint_screen(window, cx, bounds, module, &fx, &colors)).w_full().h(px(SCREEN_HEIGHT));
        let bezel = div()
            .flex()
            .flex_col()
            .rounded(px(4.0))
            .border(px(BEZEL_BORDER))
            .border_color(argb(0xE0080808))
            .bg(colors.screen_background)
            .overflow_hidden()
            .shadow(vec![BoxShadow { color: argb(0x30FFFFFF).into(), offset: point(px(0.0), px(1.0)), blur_radius: px(0.0), spread_radius: px(0.0) }])
            .child(screen)
            .child(self.render_preset_combo(module, &colors, cx));
        let rule = div().h(px(1.0)).my(px(RULE_MARGIN)).bg(colors.rule);
        let cell = || div().flex_1().flex().justify_center();
        let fixed = |label: &'static str| cell().items_center().child(text(label, CAPTION_SIZE, FontWeight::NORMAL, colors.text_dim));
        let (large, small) = match module {
            Module::Eq => (
                div()
                    .flex()
                    .child(cell().child(self.render_knob(Knob::EqLow, "LOW", LARGE_KNOB, &colors, None, cx)))
                    .child(cell().child(self.render_knob(Knob::EqMid, "MID", LARGE_KNOB, &colors, None, cx)))
                    .child(cell().child(self.render_knob(Knob::EqHigh, "HIGH", LARGE_KNOB, &colors, None, cx))),
                div()
                    .flex()
                    .child(fixed("200 Hz"))
                    .child(cell().child(self.render_knob(Knob::EqFreq, "FREQUENCY", SMALL_KNOB, &colors, Some((rgb(0x3F7FB0), rgb(0xF2F6FA))), cx)))
                    .child(fixed("8 kHz")),
            ),
            Module::Comp => (
                div()
                    .flex()
                    .child(cell().child(self.render_knob(Knob::CompThreshold, "THRESHOLD", LARGE_KNOB, &colors, None, cx)))
                    .child(cell().child(self.render_knob(Knob::CompRatio, "RATIO", LARGE_KNOB, &colors, None, cx))),
                div().flex().child(cell().child(self.render_knob(Knob::CompMakeup, "MAKEUP", SMALL_KNOB, &colors, None, cx))),
            ),
            Module::Reverb => (
                div()
                    .flex()
                    .child(cell().child(self.render_knob(Knob::ReverbSize, "SIZE", LARGE_KNOB, &colors, None, cx)))
                    .child(cell().child(self.render_knob(Knob::ReverbDamp, "DAMPING", LARGE_KNOB, &colors, None, cx))),
                div()
                    .flex()
                    .child(cell().child(self.render_knob(Knob::ReverbPreDelay, "PRE-DELAY", SMALL_KNOB, &colors, None, cx)))
                    .child(cell().child(self.render_knob(Knob::ReverbWet, "WET", SMALL_KNOB, &colors, None, cx))),
            ),
        };
        let (left, top, right, bottom) = PLATE_PADDING;
        let content = div()
            .relative()
            .flex()
            .flex_col()
            .pl(px(left))
            .pt(px(top))
            .pr(px(right))
            .pb(px(bottom))
            .child(title_row)
            .child(bezel)
            .child(large.mt(px(KNOBS_MARGIN_TOP)))
            .child(rule)
            .child(small);
        let decoration = canvas(|_, _, _| {}, |bounds, _, window, _| paint_plate_decoration(window, bounds)).absolute().inset_0();
        // The original's plates clip to bounds, which hides their BoxShadow, and its #80000000
        // border pixels come out half over the rack, half over the plate.
        let edge = mix(mix(rack_colors(self.dark()).background, colors.plate, 0.5), rgb(0x000000), 0.5);
        div()
            .flex_1()
            .relative()
            .rounded(px(6.0))
            .border_1()
            .border_color(edge)
            .bg(colors.plate)
            .overflow_hidden()
            .child(decoration)
            .child(content)
    }

    fn drop_down(&mut self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let combo = self.popup?;
        let entity = cx.entity().downgrade();
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.popup = None);
        match combo {
            Combo::Library => {
                let bounds = self.probe("library").get()?;
                let mut items: Vec<SharedString> = vec![self.look.get("mixfx.library.default").into()];
                items.extend(self.library.iter().map(|p| SharedString::from(p.name.clone())));
                let selected = self.selected_library.map(|e| match e {
                    LibraryEntry::Default => 0,
                    LibraryEntry::Saved(index) => index + 1,
                });
                let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
                    let _ = entity.update(cx, |this, cx| {
                        this.popup = None;
                        let entry = if index == 0 { LibraryEntry::Default } else { LibraryEntry::Saved(index - 1) };
                        this.select_library(Some(entry), cx);
                    });
                });
                Some(drop_down::combo_list(window, bounds, items, selected, MAX_DROP_DOWN_HEIGHT, self.look, on_select, on_dismiss))
            }
            Combo::Preset(module) => {
                let key = match module {
                    Module::Eq => "eq",
                    Module::Comp => "comp",
                    Module::Reverb => "reverb",
                };
                let bounds = self.probe(key).get()?;
                let colors = plate_colors(module, self.dark());
                let current = match module {
                    Module::Eq => self.fx.eq_preset.clone(),
                    Module::Comp => self.fx.comp_preset.clone(),
                    Module::Reverb => self.fx.reverb_preset.clone(),
                };
                let names = preset_names(module);
                let width = f32::from(bounds.size.width);
                let height = (names.len() as f32 * PRESET_ITEM_HEIGHT + 2.0).min(MAX_DROP_DOWN_HEIGHT);
                let content: DropDownContent = Rc::new(move |_, _| {
                    let hover = colors.screen_hover;
                    let mut list = div().size_full().bg(colors.screen_background).border_1().border_color(colors.screen_grid).flex().flex_col();
                    for (index, name) in names.iter().copied().enumerate() {
                        let entity = entity.clone();
                        let mut item = div()
                            .id(("preset", index))
                            .flex_none()
                            .h(px(PRESET_ITEM_HEIGHT))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .child(text(pretty_label(name), FONT_SIZE, FontWeight::SEMIBOLD, colors.screen_curve))
                            .hover(move |style| style.bg(hover))
                            .on_click(move |_, _, cx| {
                                let _ = entity.update(cx, |this, cx| {
                                    this.popup = None;
                                    this.select_preset(module, name, cx);
                                });
                            });
                        if name == current {
                            item = item.bg(hover);
                        }
                        list = list.child(item);
                    }
                    div().id("drop-down").size_full().overflow_y_scroll().child(list).into_any_element()
                });
                Some(DropDown { anchor: bounds, placement: super::drop_down::PopupPlacement::Below, size: size(px(width), px(height)), look: self.look, content, on_dismiss })
            }
        }
    }
}

impl Render for MixFxDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let rack = rack_colors(self.dark());
        let plates = div()
            .flex()
            .gap(px(PLATE_GAP))
            .child(self.render_plate(Module::Eq, cx))
            .child(self.render_plate(Module::Comp, cx))
            .child(self.render_plate(Module::Reverb, cx));
        let top = self.render_top_bar(cx);
        let bottom = self.render_bottom_bar(cx);
        div()
            .size_full()
            .bg(rack.background)
            .text_color(look.theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .flex_col()
            .gap(px(MARGIN))
            .p(px(MARGIN))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.popup.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.drag = None))
            .child(top)
            .child(plates)
            .child(bottom)
    }
}

/// A single line `TextBlock` in the given weight.
fn text(content: impl Into<SharedString>, size: f32, weight: FontWeight, color: Rgba) -> Div {
    let content: SharedString = content.into();
    let height = text_line_height(&content, size);
    div().flex_none().h(px(height)).line_height(px(height)).text_size(px(size)).font_weight(weight).text_color(color).whitespace_nowrap().child(content)
}

/// `LetterSpacing`: gpui has none, so each character is laid out with the spacing after it.
fn spaced_text(content: impl Into<SharedString>, size: f32, weight: FontWeight, spacing: f32, color: Rgba) -> Div {
    let content: SharedString = content.into();
    let height = text_line_height(&content, size);
    let mut row = div().flex_none().flex().h(px(height)).line_height(px(height)).text_size(px(size)).font_weight(weight).text_color(color);
    for ch in content.chars() {
        row = row.child(div().flex_none().mr(px(spacing)).child(ch.to_string()));
    }
    row
}

/// The app's `CheckBox` with the bar's 3 px corners.
fn check_box(checked: bool, look: &Look) -> Div {
    let theme = look.theme;
    let base = div().relative().flex_none().size(px(20.0)).rounded(px(3.0));
    if checked {
        let check = div().absolute().inset_0().child(super::widgets::stroke(vec![(5.0, 10.0), (8.5, 13.5), (15.0, 6.5)], 1.2, crate::theme::white()));
        base.bg(theme.accent1).child(check)
    } else {
        base.bg(theme.background).border_1().border_color(look.border())
    }
}

/// `ToggleButton.power`: an LED and a slide switch, with an optional caption.
fn power_switch(id: impl Into<SharedString>, on: bool, idle: bool, caption: Option<Rgba>) -> gpui::Stateful<Div> {
    let led = match (on, idle) {
        (true, false) => rgb(0x3FE063),
        (true, true) => rgb(0x2F6B3C),
        (false, _) => rgb(0x1C2A1F),
    };
    let thumb = div().size(px(13.0)).rounded_full().bg(if on { rgb(0xEDEDED) } else { rgb(0x7A7A7A) });
    let track = div().flex_none().w(px(32.0)).h(px(17.0)).rounded(px(9.0)).bg(rgb(0x0A0A0A)).px(px(2.0)).flex().items_center();
    let track = if on { track.justify_end() } else { track.justify_start() }.child(thumb);
    let mut switch = div()
        .id(id.into())
        .flex()
        .items_center()
        .gap(px(7.0))
        .cursor_pointer()
        .child(div().flex_none().size(px(9.0)).rounded(px(5.0)).bg(led))
        .child(track);
    if let Some(color) = caption {
        switch = switch.child(spaced_text("POWER", CAPTION_SIZE, FontWeight::SEMIBOLD, 1.0, color));
    }
    switch
}

#[derive(Clone, Copy)]
struct KnobStyle {
    cap: Rgba,
    pointer: Rgba,
    tick: Rgba,
    tick_active: Rgba,
}

fn mix(a: Rgba, b: Rgba, f: f32) -> Rgba {
    Rgba { r: a.r + (b.r - a.r) * f, g: a.g + (b.g - a.g) * f, b: a.b + (b.b - a.b) * f, a: 1.0 }
}

/// Colour at `t` of a gradient whose stops are sorted by offset.
fn gradient_at(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    let t = t.clamp(0.0, 1.0);
    for pair in stops.windows(2) {
        let ((t0, c0), (t1, c1)) = (pair[0], pair[1]);
        if t <= t1 {
            let f = if t1 > t0 { (t - t0) / (t1 - t0) } else { 0.0 };
            let mut color = mix(c0, c1, f);
            color.a = c0.a + (c1.a - c0.a) * f;
            return color;
        }
    }
    stops.last().map_or(gpui::transparent_black().into(), |s| s.1)
}

/// A disc painted pixel by pixel, for the radial and multi-stop gradients that gpui cannot
/// fill a circle with. Edge pixels are blended by how much of them the circle covers.
fn paint_disc(window: &mut Window, origin: gpui::Point<Pixels>, center: (f32, f32), radius: f32, color_at: impl Fn(f32, f32) -> Rgba) {
    let (cx, cy) = center;
    let x0 = (cx - radius - 1.0).floor() as i32;
    let x1 = (cx + radius + 1.0).ceil() as i32;
    let y0 = (cy - radius - 1.0).floor() as i32;
    let y1 = (cy + radius + 1.0).ceil() as i32;
    for y in y0..y1 {
        for x in x0..x1 {
            let (px_center, py_center) = (x as f32 + 0.5, y as f32 + 0.5);
            let distance = ((px_center - cx).powi(2) + (py_center - cy).powi(2)).sqrt();
            let coverage = (radius - distance + 0.5).clamp(0.0, 1.0);
            if coverage <= 0.0 {
                continue;
            }
            let mut color = color_at(px_center, py_center);
            color.a *= coverage;
            let bounds = Bounds { origin: origin + point(px(x as f32), px(y as f32)), size: size(px(1.0), px(1.0)) };
            window.paint_quad(gpui::fill(bounds, color));
        }
    }
}

fn stroke_circle(window: &mut Window, origin: gpui::Point<Pixels>, center: (f32, f32), radius: f32, width: f32, color: Rgba) {
    let mut builder = PathBuilder::stroke(px(width));
    let start = origin + point(px(center.0 + radius), px(center.1));
    let opposite = origin + point(px(center.0 - radius), px(center.1));
    let radii = point(px(radius), px(radius));
    builder.move_to(start);
    builder.arc_to(radii, px(0.0), false, true, opposite);
    builder.arc_to(radii, px(0.0), false, true, start);
    builder.close();
    if let Ok(path) = builder.build() {
        window.paint_path(path, color);
    }
}

fn dot(window: &mut Window, origin: gpui::Point<Pixels>, center: (f32, f32), radius: f32, color: Rgba) {
    let bounds = Bounds { origin: origin + point(px(center.0 - radius), px(center.1 - radius)), size: size(px(2.0 * radius), px(2.0 * radius)) };
    window.paint_quad(gpui::quad(bounds, px(radius), color, px(0.0), gpui::transparent_black(), gpui::BorderStyle::Solid));
}

/// Point at fraction `t` of the sweep, 0 at 7:30 and 1 at 4:30.
fn point_at(center: (f32, f32), radius: f32, t: f64) -> (f32, f32) {
    let radians = (-SWEEP_DEGREES / 2.0 + SWEEP_DEGREES * t).to_radians();
    (center.0 + (radians.sin() as f32) * radius, center.1 - (radians.cos() as f32) * radius)
}

/// `Knob.Render`: tick dots lit from the origin to the value, the skirt and its shadow, the
/// domed cap and the pointer.
fn paint_knob(window: &mut Window, bounds: Bounds<Pixels>, value: f64, min: f64, max: f64, style: &KnobStyle) {
    let origin = bounds.origin;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let size = width.min(height);
    if size <= 16.0 {
        return;
    }
    let center = (width / 2.0, height / 2.0);
    let tick_radius = size / 2.0 - 2.0;
    let skirt_radius = size / 2.0 - 8.0;
    let cap_radius = skirt_radius * 0.78;
    let range = (max - min).max(0.0);
    let t = if range > 0.0 { ((value - min) / range).clamp(0.0, 1.0) } else { 0.0 };
    let tick_origin = if min < 0.0 && max > 0.0 { -min / range } else { 0.0 };
    let (lit_from, lit_to) = (tick_origin.min(t) - 1e-6, tick_origin.max(t) + 1e-6);
    let dot_radius = (size / 44.0).max(1.2);
    for i in 0..TICK_COUNT {
        let ti = i as f64 / (TICK_COUNT - 1) as f64;
        let color = if ti >= lit_from && ti <= lit_to { style.tick_active } else { style.tick };
        dot(window, origin, point_at(center, tick_radius, ti), dot_radius, color);
    }

    paint_disc(window, origin, (center.0, center.1 + 2.0), skirt_radius + 1.0, |_, _| argb(0x60000000));
    let skirt_top = center.1 - skirt_radius;
    let skirt_stops = [(0.0, rgb(0x4A4A4A)), (0.5, rgb(0x1A1A1A)), (1.0, rgb(0x050505))];
    paint_disc(window, origin, center, skirt_radius, |_, y| gradient_at(&skirt_stops, (y - skirt_top) / (2.0 * skirt_radius)));
    stroke_circle(window, origin, center, skirt_radius, 1.0, argb(0x50000000));

    let cap = style.cap;
    let cap_stops = [(0.0, mix(cap, rgb(0xFFFFFF), 0.45)), (0.55, cap), (1.0, mix(cap, rgb(0x000000), 0.45))];
    let diameter = 2.0 * cap_radius;
    let (left, top) = (center.0 - cap_radius, center.1 - cap_radius);
    let gradient_origin = (left + 0.35 * diameter, top + 0.25 * diameter);
    let gradient_center = (left + 0.45 * diameter, top + 0.4 * diameter);
    let gradient_radius = 0.7 * diameter;
    paint_disc(window, origin, center, cap_radius, |x, y| {
        gradient_at(&cap_stops, radial_offset((x, y), gradient_origin, gradient_center, gradient_radius))
    });
    stroke_circle(window, origin, center, cap_radius, 1.0, argb(0x50000000));

    let pointer_width = (size / 22.0).max(2.0);
    let from = point_at(center, cap_radius * 0.25, t);
    let to = point_at(center, skirt_radius - 2.0, t);
    let mut builder = PathBuilder::stroke(px(pointer_width));
    builder.move_to(origin + point(px(from.0), px(from.1)));
    builder.line_to(origin + point(px(to.0), px(to.1)));
    if let Ok(path) = builder.build() {
        window.paint_path(path, style.pointer);
    }
    dot(window, origin, from, pointer_width / 2.0, style.pointer);
    dot(window, origin, to, pointer_width / 2.0, style.pointer);
}

/// Where a point falls on a radial gradient whose focal point `focus` differs from its centre:
/// 0 at the focal point, 1 on the circle of `radius` around `center`.
fn radial_offset(point: (f32, f32), focus: (f32, f32), center: (f32, f32), radius: f32) -> f32 {
    let (dx, dy) = (point.0 - focus.0, point.1 - focus.1);
    let length = (dx * dx + dy * dy).sqrt();
    if length < 1e-4 {
        return 0.0;
    }
    let (ux, uy) = (dx / length, dy / length);
    let (fx, fy) = (focus.0 - center.0, focus.1 - center.1);
    let b = fx * ux + fy * uy;
    let c = fx * fx + fy * fy - radius * radius;
    let edge = -b + (b * b - c).max(0.0).sqrt();
    if edge <= 0.0 {
        1.0
    } else {
        length / edge
    }
}

/// The faceplate sheen and the four corner screws.
fn paint_plate_decoration(window: &mut Window, bounds: Bounds<Pixels>) {
    let origin = bounds.origin;
    let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
    let band = |from: f32, to: f32, top: Rgba, bottom: Rgba, window: &mut Window| {
        let band_bounds = Bounds { origin: origin + point(px(0.0), px(from * height)), size: size(px(width), px((to - from) * height)) };
        window.paint_quad(gpui::fill(band_bounds, linear_gradient(180.0, linear_color_stop(top, 0.0), linear_color_stop(bottom, 1.0))));
    };
    band(0.0, 0.35, argb(0x1AFFFFFF), argb(0x00FFFFFF), window);
    band(0.7, 1.0, argb(0x00000000), argb(0x22000000), window);

    let screw_stops = [(0.0, rgb(0xE0E0E0)), (0.6, rgb(0x8A8A8A)), (1.0, rgb(0x3C3C3C))];
    let radius = SCREW_SIZE / 2.0;
    let inset = SCREW_MARGIN + radius;
    for (x, y) in [(inset, inset), (width - inset, inset), (inset, height - inset), (width - inset, height - inset)] {
        let (left, top) = (x - radius, y - radius);
        let focus = (left + 0.35 * SCREW_SIZE, top + 0.30 * SCREW_SIZE);
        let center = (left + 0.45 * SCREW_SIZE, top + 0.40 * SCREW_SIZE);
        paint_disc(window, origin, (x, y), radius, |px_x, px_y| gradient_at(&screw_stops, radial_offset((px_x, px_y), focus, center, 0.5 * SCREW_SIZE)));
        stroke_circle(window, origin, (x, y), radius - 0.5, 1.0, argb(0x60000000));
    }
}

struct Screen<'a> {
    window: &'a mut Window,
    cx: &'a mut App,
    origin: gpui::Point<Pixels>,
    colors: PlateColors,
}

impl Screen<'_> {
    fn grid(&self, opacity: f32) -> Rgba {
        with_opacity(self.colors.screen_grid, opacity)
    }

    fn line(&mut self, from: (f64, f64), to: (f64, f64), color: Rgba, dash: f32) {
        let mut builder = PathBuilder::stroke(px(1.0));
        if dash > 0.0 {
            builder = builder.dash_array(&[px(dash), px(dash)]);
        }
        builder.move_to(self.origin + point(px(from.0 as f32), px(from.1 as f32)));
        builder.line_to(self.origin + point(px(to.0 as f32), px(to.1 as f32)));
        if let Ok(path) = builder.build() {
            self.window.paint_path(path, color);
        }
    }

    /// `Polyline` drawn with `DrawGeometry`: with `close_to_y` the figure runs down to that line
    /// at both ends and is closed, so a stroke outlines the filled area too.
    fn polyline(&mut self, points: &[(f64, f64)], stroke: Option<(f32, Rgba)>, fill: Option<(f64, Rgba)>) {
        let to_point = |(x, y): (f64, f64)| self.origin + point(px(x as f32), px(y as f32));
        let close_to_y = fill.map(|(y, _)| y);
        let trace = |builder: &mut PathBuilder| {
            let first = points[0];
            match close_to_y {
                Some(y) => {
                    builder.move_to(to_point((first.0, y)));
                    builder.line_to(to_point(first));
                }
                None => builder.move_to(to_point(first)),
            }
            for p in &points[1..] {
                builder.line_to(to_point(*p));
            }
            if let Some(y) = close_to_y {
                builder.line_to(to_point((points[points.len() - 1].0, y)));
                builder.close();
            }
        };
        if let Some((_, color)) = fill {
            let mut builder = PathBuilder::fill();
            trace(&mut builder);
            if let Ok(path) = builder.build() {
                self.window.paint_path(path, color);
            }
        }
        if let Some((width, color)) = stroke {
            let mut builder = PathBuilder::stroke(px(width));
            trace(&mut builder);
            if let Ok(path) = builder.build() {
                self.window.paint_path(path, color);
            }
        }
    }

    /// `DrawMarker`: a ring in the screen colour around a curve-coloured dot.
    fn marker(&mut self, at: (f64, f64)) {
        let outer = 3.5 + 0.75;
        let bounds = Bounds {
            origin: self.origin + point(px(at.0 as f32 - outer), px(at.1 as f32 - outer)),
            size: size(px(2.0 * outer), px(2.0 * outer)),
        };
        let quad = gpui::quad(bounds, px(outer), self.colors.screen_background, px(1.5), self.colors.screen_curve, gpui::BorderStyle::Solid);
        self.window.paint_quad(quad);
    }

    /// `DrawLabel`: `anchor` is the top left, top centre or top right of the 9 px label.
    fn label(&mut self, content: &str, anchor: (f64, f64), align: Align, color: Option<Rgba>) {
        let color = color.unwrap_or(self.colors.screen_grid);
        let run = gpui::TextRun { len: content.len(), font: kerned_font(LABEL_FAMILY), color: color.into(), background_color: None, underline: None, strikethrough: None };
        let line = self.window.text_system().shape_line(SharedString::from(content.to_string()), px(LABEL_SIZE), &[run], None);
        let width = f32::from(line.width) as f64;
        let x = match align {
            Align::Left => anchor.0,
            Align::Center => anchor.0 - width / 2.0,
            Align::Right => anchor.0 - width,
        };
        let line_height = text_line_height(content, LABEL_SIZE);
        let _ = line.paint(self.origin + point(px(x as f32), px(anchor.1 as f32)), px(line_height), self.window, self.cx);
    }
}

#[derive(Clone, Copy)]
enum Align {
    Left,
    Center,
    Right,
}

/// `FxDisplay.Render`: the background, the module's plot inside 6,6,6,4 and the glass on top.
fn paint_screen(window: &mut Window, cx: &mut App, bounds: Bounds<Pixels>, module: Module, fx: &UMixFx, colors: &PlateColors) {
    let (width, height) = (f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64);
    window.paint_quad(gpui::fill(bounds, colors.screen_background));
    if width < 16.0 || height < 16.0 {
        return;
    }
    let plot = (6.0, 6.0, width - 6.0, height - 4.0);
    let mut screen = Screen { window, cx, origin: bounds.origin, colors: *colors };
    match module {
        Module::Eq => paint_eq(&mut screen, plot, fx),
        Module::Comp => paint_comp(&mut screen, plot, fx),
        Module::Reverb => paint_reverb(&mut screen, plot, fx),
    }
    let glass = Bounds { origin: bounds.origin, size: size(bounds.size.width, bounds.size.height / 2.0) };
    window.paint_quad(gpui::fill(glass, linear_gradient(180.0, linear_color_stop(argb(0x1CFFFFFF), 0.0), linear_color_stop(argb(0x00FFFFFF), 1.0))));
}

/// The rectangle of a plot as left, top, right and bottom.
type Plot = (f64, f64, f64, f64);

fn sample_count(plot: Plot) -> usize {
    (((plot.2 - plot.0) / 2.0) as usize).max(2)
}

/// `EqCurveDisplay`: magnitude response over 20 Hz to 20 kHz on a log scale, ±15 dB.
fn paint_eq(screen: &mut Screen, plot: Plot, fx: &UMixFx) {
    const MIN_FREQ: f64 = 20.0;
    const MAX_FREQ: f64 = 20000.0;
    const RANGE_DB: f64 = 15.0;
    let (left, top, right, bottom) = plot;
    let center_y = (top + bottom) / 2.0;
    let x = |f: f64| left + (f / MIN_FREQ).ln() / (MAX_FREQ / MIN_FREQ).ln() * (right - left);
    let y = |db: f64| center_y - db.clamp(-RANGE_DB, RANGE_DB) / RANGE_DB * (bottom - top) / 2.0;

    let minor = screen.grid(0.25);
    for f in [50.0, 200.0, 500.0, 2000.0, 5000.0] {
        screen.line((x(f), top), (x(f), bottom), minor, 0.0);
    }
    for db in [-12.0, -6.0, 6.0, 12.0] {
        screen.line((left, y(db)), (right, y(db)), minor, 0.0);
    }
    let major = screen.grid(0.6);
    for (f, label) in [(100.0, "100"), (1000.0, "1k"), (10000.0, "10k")] {
        screen.line((x(f), top), (x(f), bottom), major, 0.0);
        screen.label(label, (x(f) + 2.0, bottom - 11.0), Align::Left, None);
    }
    screen.line((left, y(0.0)), (right, y(0.0)), major, 0.0);
    screen.label("+12", (left, y(12.0) - 5.0), Align::Left, None);
    screen.label("-12", (left, y(-12.0) - 5.0), Align::Left, None);

    let mut eq = BiquadEq::new(SAMPLE_RATE, CHANNELS as usize);
    eq.configure(fx.eq_low_db, fx.eq_mid_freq, EQ_MID_Q, fx.eq_mid_db, fx.eq_high_db);
    let n = sample_count(plot);
    let points: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let f = MIN_FREQ * (MAX_FREQ / MIN_FREQ).powf(i as f64 / (n - 1) as f64);
            (x(f), y(eq.response_db(f)))
        })
        .collect();
    let curve = screen.colors.screen_curve;
    screen.polyline(&points, None, Some((y(0.0), with_opacity(curve, 0.22))));
    screen.polyline(&points, Some((2.0, curve)), None);
    for f in [200.0, fx.eq_mid_freq, 8000.0] {
        screen.marker((x(f), y(eq.response_db(f))));
    }
}

/// `CompCurveDisplay`: input -60..0 dB against output -60..+6 dB, makeup included.
fn paint_comp(screen: &mut Screen, plot: Plot, fx: &UMixFx) {
    const IN_MIN: f64 = -60.0;
    const IN_MAX: f64 = 0.0;
    const OUT_MIN: f64 = -60.0;
    const OUT_MAX: f64 = 6.0;
    const KNEE_DB: f64 = 6.0;
    let (left, top, right, bottom) = plot;
    let x = |db: f64| left + (db - IN_MIN) / (IN_MAX - IN_MIN) * (right - left);
    let y = |db: f64| bottom - (db.clamp(OUT_MIN, OUT_MAX) - OUT_MIN) / (OUT_MAX - OUT_MIN) * (bottom - top);
    let out = |input: f64| input + SimpleCompressor::curve_gain_db(input, fx.comp_threshold_db, fx.comp_ratio, KNEE_DB) + fx.comp_makeup_db;

    let minor = screen.grid(0.3);
    for db in [-48.0, -36.0, -24.0, -12.0] {
        screen.line((x(db), top), (x(db), bottom), minor, 0.0);
        screen.line((left, y(db)), (right, y(db)), minor, 0.0);
        screen.label(&format!("{db:.0}"), (x(db), bottom - 11.0), Align::Center, None);
    }
    screen.line((x(IN_MIN), y(IN_MIN)), (x(IN_MAX), y(IN_MAX)), screen.grid(0.6), 3.0);
    screen.line((x(fx.comp_threshold_db), top), (x(fx.comp_threshold_db), bottom), screen.grid(0.9), 2.0);

    let n = sample_count(plot);
    let points: Vec<(f64, f64)> = (0..n)
        .map(|i| {
            let input = IN_MIN + (IN_MAX - IN_MIN) * i as f64 / (n - 1) as f64;
            (x(input), y(out(input)))
        })
        .collect();
    let curve = screen.colors.screen_curve;
    screen.polyline(&points, None, Some((bottom, with_opacity(curve, 0.12))));
    screen.polyline(&points, Some((2.0, curve)), None);
    screen.marker((x(fx.comp_threshold_db), y(out(fx.comp_threshold_db))));
    screen.label(&format!("{:.1}:1", fx.comp_ratio), (right, top), Align::Right, Some(curve));
}

/// `ReverbCurveDisplay`: the decay over 4 s in dB, the full band and the shorter damped high
/// band, after the pre-delay at the wet level.
fn paint_reverb(screen: &mut Screen, plot: Plot, fx: &UMixFx) {
    const SECONDS: f64 = 4.0;
    const FLOOR_DB: f64 = -48.0;
    const FULL_SCALE_WET: f64 = 0.5;
    let (left, top, right, bottom) = plot;
    let preset_wet = fx_presets::reverb(&fx.reverb_preset).map_or(0.0, |p| p.wet);
    let wet = preset_wet * fx.reverb_wet.clamp(0.0, 2.0) / FULL_SCALE_WET;
    let (low, high) = Freeverb::decay_seconds(fx.reverb_size, fx.reverb_damp);
    let pre_delay = fx.reverb_pre_delay_ms / 1000.0;
    let plot_top = top + 12.0;
    let x = |t: f64| left + t / SECONDS * (right - left);
    let y = |db: f64| plot_top + (db / FLOOR_DB).clamp(0.0, 1.0) * (bottom - plot_top);

    let minor = screen.grid(0.3);
    let mut t = 0.5;
    while t < SECONDS {
        screen.line((x(t), top), (x(t), bottom), minor, 0.0);
        if t % 1.0 == 0.0 {
            screen.label(&format!("{t:.0}s"), (x(t) + 2.0, bottom - 11.0), Align::Left, None);
        }
        t += 0.5;
    }
    for db in [-12.0, -24.0, -36.0] {
        screen.line((left, y(db)), (right, y(db)), minor, 0.0);
    }

    let curve = screen.colors.screen_curve;
    let audible = wet > 1e-4;
    if audible {
        let level_db = 20.0 * wet.log10();
        let n = sample_count(plot);
        let envelope = |rt60: f64| -> Vec<(f64, f64)> {
            (0..n)
                .map(|i| {
                    let t = SECONDS * i as f64 / (n - 1) as f64;
                    let db = if t < pre_delay { FLOOR_DB } else { level_db - 60.0 * (t - pre_delay) / rt60 };
                    (x(t), y(db))
                })
                .collect()
        };
        let full = envelope(low);
        screen.polyline(&full, Some((1.5, curve)), Some((bottom, with_opacity(curve, 0.35))));
        screen.polyline(&envelope(high), None, Some((bottom, with_opacity(rgb(0xF2DFA8), 0.55))));
        screen.marker((x(pre_delay), y(level_db)));
    }
    let caption = if audible { format!("RT60 {low:.1} s") } else { "DRY".to_string() };
    screen.label(&caption, (right, top), Align::Right, Some(curve));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eq_values_use_the_zero_section_when_they_round_to_zero() {
        assert_eq!(signed_one_decimal(1.5), "+1.5");
        assert_eq!(signed_one_decimal(-3.0), "-3.0");
        assert_eq!(signed_one_decimal(-0.04), "0.0");
        assert_eq!(signed_one_decimal(0.0), "0.0");
    }

    #[test]
    fn preset_keys_read_as_title_case_labels() {
        assert_eq!(pretty_label("vocal_air"), "Vocal Air");
        assert_eq!(pretty_label("off"), "Off");
    }

    #[test]
    fn a_user_preset_keeps_the_rack_powered() {
        let mut fx = UMixFx { enabled: true, ..UMixFx::default() };
        let preset = UMixFx { enabled: false, eq_preset: "unknown".into(), eq_low_db: -6.0, ..UMixFx::default() };

        load_user_preset(&mut fx, &preset);

        assert!(fx.enabled);
        assert_eq!(fx.eq_preset, "off");
        assert_eq!(fx.eq_low_db, -6.0);
    }

    #[test]
    fn choosing_a_reverb_preset_resets_the_wet_knob() {
        let mut fx = UMixFx { reverb_wet: 0.4, ..UMixFx::default() };

        load_preset(&mut fx, Module::Reverb, "hall");

        assert_eq!((fx.reverb_size, fx.reverb_damp, fx.reverb_wet, fx.reverb_pre_delay_ms), (0.85, 0.4, 1.0, 40.0));
    }

    #[test]
    fn the_rack_is_as_tall_as_the_original() {
        assert_eq!(content_height(), 558.0);
    }
}
