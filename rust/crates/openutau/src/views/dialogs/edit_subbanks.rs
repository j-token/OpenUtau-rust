//! `EditSubbanksDialog` and `EditSubbanksViewModel`: the prefix and suffix of every tone, per
//! voice color, saved as the subbanks of character.yaml. A prefix.map imports and exports the
//! tones of the main color.

use std::collections::BTreeMap;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use gpui::{
    canvas, div, prelude::*, px, App, Bounds, ClickEvent, Context, ElementInputHandler, EntityInputHandler, FocusHandle,
    KeyDownEvent, MouseButton, MouseDownEvent, Pixels, Point, ScrollHandle, SharedString, UTF16Selection, Window,
};
use openutau_classic::{Subbank, VoicebankConfig};
use openutau_core::ustx::SingerRef;
use openutau_core::util::music_math::{get_tone_name, try_parse_tone_range, TONE_COUNT};
use openutau_doc::Notification;

use super::data_grid;
use super::drop_down::{self, DropDown};
use super::singers::Notify;
use super::text_box::{TextBox, TextBoxKey};
use super::type_in::{self, TypeInOptions};
use super::widgets::{bounds_probe, button, combo_box, label, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;
use crate::file_dialog::FileType;

const SIZE: (f32, f32) = (500.0, 600.0);
const MARGIN: f32 = 10.0;
const SIDE_WIDTH: f32 = 160.0;
/// The Button style's `Margin="0,4"` and the TextBox and ComboBox bottom margins.
const GAP: f32 = 4.0;

/// `FilePicker.PrefixMap`.
const PREFIX_MAP: FileType = FileType { name: "Prefix Map", extensions: &["map"] };

/// `VoiceColorRow`: a tone, highest first, with its prefix and suffix.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    tone: i32,
    prefix: String,
    suffix: String,
}

/// `VoiceColor`: the rows of one color, `""` being the main one.
#[derive(Clone, Debug, PartialEq, Eq)]
struct VoiceColor {
    name: String,
    rows: Vec<Row>,
}

impl VoiceColor {
    fn new(name: &str, subbanks: &[&Subbank]) -> Self {
        let mut rows: Vec<Row> = (0..TONE_COUNT).rev().map(|tone| Row { tone, prefix: String::new(), suffix: String::new() }).collect();
        for subbank in subbanks {
            for range in subbank.tone_ranges.iter().flatten() {
                let Some((start, end)) = try_parse_tone_range(range) else {
                    continue;
                };
                for tone in start.max(0)..=end.min(TONE_COUNT - 1) {
                    let row = &mut rows[(TONE_COUNT - 1 - tone) as usize];
                    row.prefix = subbank.prefix.clone();
                    row.suffix = subbank.suffix.clone();
                }
            }
        }
        VoiceColor { name: name.to_string(), rows }
    }

    fn display_name(&self) -> &str {
        if self.name.is_empty() {
            "(main)"
        } else {
            &self.name
        }
    }
}

/// `LoadSubbanks`: one color per subbank color, in order, or the main one alone.
fn colors_of(subbanks: &[Subbank]) -> Vec<VoiceColor> {
    let mut by_color: BTreeMap<&str, Vec<&Subbank>> = BTreeMap::new();
    for subbank in subbanks {
        by_color.entry(subbank.color.as_str()).or_default().push(subbank);
    }
    let colors: Vec<VoiceColor> = by_color.iter().map(|(name, subbanks)| VoiceColor::new(name, subbanks)).collect();
    if colors.is_empty() {
        vec![VoiceColor::new("", &[])]
    } else {
        colors
    }
}

/// `ToneSetToRanges`: runs of consecutive tones, a single tone written alone.
fn tone_ranges(tones: &[i32]) -> Vec<String> {
    let mut ranges = Vec::new();
    let mut start: Option<i32> = None;
    for tone in 0..TONE_COUNT {
        match (start, tones.contains(&tone)) {
            (None, true) => start = Some(tone),
            (Some(first), false) => {
                ranges.push(if first == tone - 1 { get_tone_name(first) } else { format!("{}-{}", get_tone_name(first), get_tone_name(tone - 1)) });
                start = None;
            }
            _ => {}
        }
    }
    if let Some(first) = start {
        ranges.push(format!("{}-{}", get_tone_name(first), get_tone_name(TONE_COUNT - 1)));
    }
    ranges
}

/// `ColorsToSubbanks`: a subbank per prefix and suffix pair of each color, in first row order.
fn colors_to_subbanks(colors: &[VoiceColor]) -> Vec<Subbank> {
    let mut result = Vec::new();
    for color in colors {
        let mut pairs: Vec<((&str, &str), Vec<i32>)> = Vec::new();
        for row in &color.rows {
            let key = (row.prefix.as_str(), row.suffix.as_str());
            match pairs.iter_mut().find(|(pair, _)| *pair == key) {
                Some((_, tones)) => tones.push(row.tone),
                None => pairs.push((key, vec![row.tone])),
            }
        }
        for ((prefix, suffix), tones) in pairs {
            result.push(Subbank {
                color: color.name.clone(),
                prefix: prefix.to_string(),
                suffix: suffix.to_string(),
                tone_ranges: Some(tone_ranges(&tones)),
            });
        }
    }
    result
}

fn load_config(yaml_file: &Path) -> VoicebankConfig {
    VoicebankConfig::load(yaml_file).ok().flatten().unwrap_or_default()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Field {
    Prefix,
    Suffix,
}

pub type OnSaved = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct EditSubbanksDialog {
    look: Look,
    singer: SingerRef,
    colors: Vec<VoiceColor>,
    selected_color: usize,
    /// The selected rows in the order they were selected, `SelectedItems`.
    selection: Vec<usize>,
    anchor: Option<usize>,
    prefix: TextBox,
    suffix: TextBox,
    box_probes: [BoundsCell; 2],
    focused: Option<Field>,
    combo_probe: BoundsCell,
    combo_open: bool,
    scroll: ScrollHandle,
    focus: FocusHandle,
    notify: Notify,
    on_saved: OnSaved,
}

/// `OnEditSubbanksButton` of the singers dialog.
pub fn open(owner: &Window, cx: &mut App, look: Look, singer: SingerRef, notify: Notify, on_saved: OnSaved) {
    let options = DialogOptions { title: look.get("singers.subbanks.edit"), size: SIZE, resizable: true, placement: Placement::CenterScreen };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let closing_notify = notify.clone();
        super::on_closing(window, cx, move |_, cx| closing_notify(Notification::VoiceColorRemapping { track_no: -1, validate: true }, cx));
        let mut dialog = EditSubbanksDialog {
            look,
            singer,
            colors: Vec::new(),
            selected_color: 0,
            selection: Vec::new(),
            anchor: None,
            prefix: TextBox::default(),
            suffix: TextBox::default(),
            box_probes: Default::default(),
            focused: None,
            combo_probe: BoundsCell::default(),
            combo_open: false,
            scroll: ScrollHandle::new(),
            focus,
            notify,
            on_saved,
        };
        dialog.load_subbanks();
        dialog
    });
}

impl EditSubbanksDialog {
    fn yaml_file(&self) -> PathBuf {
        Path::new(&self.singer.location()).join("character.yaml")
    }

    /// `LoadSubbanks`, from character.yaml as `Singer.Subbanks` reads it.
    fn load_subbanks(&mut self) {
        let subbanks: Vec<Subbank> = self
            .singer
            .subbanks()
            .iter()
            .map(|s| Subbank { color: s.color.clone(), prefix: s.prefix.clone(), suffix: s.suffix.clone(), tone_ranges: Some(s.tone_ranges.clone()) })
            .collect();
        self.colors = colors_of(&subbanks);
        self.select_color(0);
    }

    fn select_color(&mut self, index: usize) {
        self.selected_color = index;
        self.selection.clear();
        self.anchor = None;
    }

    fn rows(&self) -> &[Row] {
        &self.colors[self.selected_color].rows
    }

    fn is_editable_color(&self) -> bool {
        !self.colors[self.selected_color].name.is_empty()
    }

    fn text_box(&mut self, field: Field) -> &mut TextBox {
        match field {
            Field::Prefix => &mut self.prefix,
            Field::Suffix => &mut self.suffix,
        }
    }

    fn focused_box(&mut self) -> Option<&mut TextBox> {
        let field = self.focused?;
        Some(self.text_box(field))
    }

    fn blur(&mut self) {
        if let Some(text_box) = self.focused_box() {
            text_box.focused = false;
        }
        self.focused = None;
        self.combo_open = false;
    }

    /// Extended selection: a click selects the row, Ctrl toggles it, Shift selects the run
    /// from the anchor. The boxes take the first selected row's texts.
    fn click_row(&mut self, index: usize, event: &ClickEvent) {
        let modifiers = event.modifiers();
        if modifiers.shift {
            let anchor = self.anchor.unwrap_or(index);
            let (low, high) = (anchor.min(index), anchor.max(index));
            self.selection = if index >= anchor { (low..=high).collect() } else { (low..=high).rev().collect() };
        } else if modifiers.control {
            match self.selection.iter().position(|&i| i == index) {
                Some(position) => {
                    self.selection.remove(position);
                }
                None => self.selection.push(index),
            }
            self.anchor = Some(index);
        } else {
            self.selection = vec![index];
            self.anchor = Some(index);
        }
        if let Some(row) = self.selection.first().map(|&i| self.rows()[i].clone()) {
            self.prefix = TextBox::new(&row.prefix);
            self.suffix = TextBox::new(&row.suffix);
            self.focused = None;
        }
    }

    fn set_selected(&mut self, prefix: &str, suffix: &str) {
        let color = self.selected_color;
        for &index in &self.selection {
            let row = &mut self.colors[color].rows[index];
            row.prefix = prefix.to_string();
            row.suffix = suffix.to_string();
        }
    }

    fn ask_name(&mut self, key: &'static str, window: &mut Window, cx: &mut Context<Self>, apply: fn(&mut Self, String)) {
        let entity = cx.entity().downgrade();
        let options = TypeInOptions { title: self.look.get(key), text: "", prompt: None, height: None };
        type_in::open(
            window,
            cx,
            self.look,
            options,
            Box::new(move |name, _, cx| {
                let _ = entity.update(cx, |this, cx| {
                    apply(this, name);
                    cx.notify();
                });
            }),
        );
    }

    /// `AddSubbank`: a new color unless the name is empty or taken.
    fn add_color(&mut self, name: String) {
        if name.is_empty() || self.colors.iter().any(|color| color.name == name) {
            return;
        }
        self.colors.push(VoiceColor::new(&name, &[]));
        self.select_color(self.colors.len() - 1);
    }

    fn remove_color(&mut self) {
        if !self.is_editable_color() {
            return;
        }
        self.colors.remove(self.selected_color);
        self.select_color(0);
    }

    fn rename_color(&mut self, name: String) {
        if name.is_empty() || !self.is_editable_color() || self.colors[self.selected_color].name == name {
            return;
        }
        self.colors[self.selected_color].name = name;
    }

    /// `SaveSubbanks`, then the singers dialog reloads the singer and this one closes.
    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let yaml_file = self.yaml_file();
        let mut config = load_config(&yaml_file);
        config.subbanks = Some(colors_to_subbanks(&self.colors));
        if let Err(e) = config.save(&yaml_file) {
            log::error!("Failed to save subbanks: {e:#}");
            let message = format!("{}: subbanks", self.look.get("errors.failed.save"));
            (self.notify)(Notification::error_with(message, &e), cx);
        }
        (self.on_saved)(window, cx);
        super::close(window);
    }

    fn import_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let location = PathBuf::from(self.singer.location());
        let picked = crate::file_dialog::open_file(window, self.look.get("singers.subbanks.import"), Some(&location), &PREFIX_MAP);
        let encoding = self.singer.text_file_encoding().encoding();
        let entity = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let Some(file) = picked.await else {
                return;
            };
            let _ = entity.update(cx, |this, cx| {
                match std::fs::read(&file) {
                    Ok(bytes) => {
                        let (text, _, _) = encoding.decode(&bytes);
                        let color = this.selected_color;
                        for line in text.lines() {
                            let parts: Vec<&str> = line.trim().split('\t').collect();
                            if let [tone, prefix, suffix] = parts[..] {
                                if let Some(row) = this.colors[color].rows.iter_mut().find(|row| get_tone_name(row.tone) == tone) {
                                    row.prefix = prefix.to_string();
                                    row.suffix = suffix.to_string();
                                }
                            }
                        }
                    }
                    Err(e) => {
                        let e = anyhow::Error::new(e);
                        let message = format!("{}: prefix map", this.look.get("errors.failed.load"));
                        (this.notify)(Notification::error_with(message, &e), cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn export_map(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(main) = self.colors.iter().find(|color| color.name.is_empty()) else {
            return;
        };
        let text: String = main.rows.iter().map(|row| format!("{}\t{}\t{}\n", get_tone_name(row.tone), row.prefix, row.suffix)).collect();
        let location = PathBuf::from(self.singer.location());
        let picked = crate::file_dialog::save_file(window, self.look.get("singers.subbanks.export"), Some(&location), Some("prefix.map"), &PREFIX_MAP);
        let encoding = self.singer.text_file_encoding().encoding();
        let notify = self.notify.clone();
        let look = self.look;
        cx.spawn(async move |_, cx| {
            let Some(file) = picked.await else {
                return;
            };
            let (bytes, _, _) = encoding.encode(&text);
            if let Err(e) = std::fs::write(&file, &bytes) {
                let e = anyhow::Error::new(e);
                let message = format!("{}: prefix map", look.get("errors.failed.save"));
                let _ = cx.update(|cx| notify(Notification::error_with(message, &e), cx));
            }
        })
        .detach();
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(text_box) = self.focused_box() else {
            return;
        };
        if text_box.key(event, cx) != TextBoxKey::Ignored {
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        if !self.combo_open {
            return None;
        }
        let bounds = self.combo_probe.get()?;
        let items: Vec<SharedString> = self.colors.iter().map(|color| SharedString::from(color.display_name().to_string())).collect();
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.combo_open = false;
                this.select_color(index);
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.combo_open = false);
        Some(drop_down::combo_list(window, bounds, items, Some(self.selected_color), drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }

    fn grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let headers = [look.get("singers.subbanks.tone"), look.get("oto.prefix"), look.get("oto.suffix")];
        let grid_width = SIZE.0 - 2.0 * MARGIN - MARGIN - SIDE_WIDTH;
        let widths = data_grid::star_widths(self.grid_width_hint().unwrap_or(grid_width), 3);
        let selected_background = data_grid::selected_background(&look, true);
        let hover = data_grid::hover_background(&look);
        let mut body = div().id("subbank-rows").size_full().overflow_y_scroll().track_scroll(&self.scroll).flex().flex_col();
        for (index, row) in self.rows().iter().enumerate() {
            let cells = data_grid::cells(vec![get_tone_name(row.tone), row.prefix.clone(), row.suffix.clone()], &widths, data_grid::DEFAULT_ROW_HEIGHT, &look);
            let mut row = div()
                .id(("row", index))
                .flex_none()
                .child(cells)
                .hover(move |style| style.bg(hover))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.blur();
                    this.click_row(index, event);
                    cx.notify();
                }));
            if self.selection.contains(&index) {
                row = row.bg(selected_background);
            }
            body = body.child(row);
        }
        div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .overflow_hidden()
            .child(data_grid::star_header_row(&headers, &widths, &look))
            .child(data_grid::header_separator(&look))
            .child(div().relative().flex_1().min_h_0().child(body).child(super::widgets::scroll_indicator(self.scroll.clone())))
    }

    /// The inner width of the grid from the last layout, as its star columns share it.
    fn grid_width_hint(&self) -> Option<f32> {
        let bounds = self.scroll.bounds();
        let width = f32::from(bounds.size.width);
        (width > 0.0).then_some(width)
    }

    fn text_box_element(&self, field: Field, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let probe = self.box_probes[field as usize].clone();
        let text_box = match field {
            Field::Prefix => &self.prefix,
            Field::Suffix => &self.suffix,
        };
        let mut element = div()
            .id(match field {
                Field::Prefix => "prefix",
                Field::Suffix => "suffix",
            })
            .relative()
            .my(px(GAP))
            .child(text_box.render(window, &self.look))
            .child(bounds_probe(probe.clone()))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.blur();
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
            element = element.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
        }
        element
    }

    fn side_button(&self, id: &'static str, key: &'static str, enabled: bool, on_click: ClickHandler) -> gpui::Stateful<gpui::Div> {
        button(id, self.look.get(key), enabled, &self.look, on_click).my(px(GAP))
    }

    fn side_panel(&self, window: &Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let editable = self.is_editable_color();
        let toggle_combo: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            let open = !this.combo_open;
            this.blur();
            this.combo_open = open;
            cx.notify();
        }));
        let combo = combo_box("colors", self.colors[self.selected_color].display_name(), true, &look, self.combo_probe.clone(), toggle_combo).mb(px(GAP));
        let listener = |cx: &mut Context<Self>, run: fn(&mut Self, &mut Window, &mut Context<Self>)| -> ClickHandler {
            Box::new(cx.listener(move |this, _, window, cx| {
                run(this, window, cx);
                cx.notify();
            }))
        };
        let colors = div()
            .flex()
            .flex_col()
            .child(combo)
            .child(self.side_button("add", "singers.subbanks.color.add", true, listener(cx, |this, window, cx| this.ask_name("singers.subbanks.color.add", window, cx, Self::add_color))))
            .child(self.side_button("remove", "singers.subbanks.color.remove", editable, listener(cx, |this, _, _| this.remove_color())))
            .child(self.side_button(
                "rename",
                "singers.subbanks.color.rename",
                editable,
                listener(cx, |this, window, cx| {
                    if this.is_editable_color() {
                        this.ask_name("singers.subbanks.color.rename", window, cx, Self::rename_color);
                    }
                }),
            ));
        let edit = div()
            .flex()
            .flex_col()
            .child(self.side_button(
                "select-all",
                "singers.subbanks.selectall",
                true,
                listener(cx, |this, _, _| {
                    this.selection = (0..this.rows().len()).collect();
                }),
            ))
            .child(label(look.get("oto.prefix"), FONT_SIZE, look.theme.foreground))
            .child(self.text_box_element(Field::Prefix, window, cx))
            .child(label(look.get("oto.suffix"), FONT_SIZE, look.theme.foreground))
            .child(self.text_box_element(Field::Suffix, window, cx))
            .child(self.side_button(
                "set",
                "singers.subbanks.set",
                true,
                listener(cx, |this, _, _| {
                    let (prefix, suffix) = (this.prefix.text.clone(), this.suffix.text.clone());
                    this.set_selected(&prefix, &suffix);
                }),
            ))
            .child(self.side_button("clear", "singers.subbanks.clear", true, listener(cx, |this, _, _| this.set_selected("", ""))))
            .child(self.side_button("import", "singers.subbanks.import", true, listener(cx, Self::import_map)));
        let bottom = div()
            .flex()
            .flex_col()
            .child(self.side_button("reset", "button.reset", true, listener(cx, |this, _, _| this.load_subbanks())))
            .child(self.side_button("save", "button.save", true, listener(cx, Self::save)))
            .child(self.side_button("export", "singers.subbanks.export", true, listener(cx, Self::export_map)))
            .child(button("cancel", look.get("button.cancel"), true, &look, Box::new(|_, window, _| super::close(window))).mt(px(GAP)));
        div()
            .flex_none()
            .w(px(SIDE_WIDTH))
            .flex()
            .flex_col()
            .child(colors)
            .child(div().flex_1())
            .child(edit)
            .child(div().flex_1())
            .child(bottom)
    }
}

impl EntityInputHandler for EditSubbanksDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.focused_box()?.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.focused_box()?.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        match self.focused? {
            Field::Prefix => self.prefix.marked_range_utf16(),
            Field::Suffix => self.suffix.marked_range_utf16(),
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

impl Render for EditSubbanksDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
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
            .gap(px(MARGIN))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.blur();
                    cx.notify();
                }),
            )
            .child(self.grid(cx))
            .child(self.side_panel(window, cx))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn subbank(color: &str, prefix: &str, suffix: &str, ranges: &[&str]) -> Subbank {
        Subbank {
            color: color.to_string(),
            prefix: prefix.to_string(),
            suffix: suffix.to_string(),
            tone_ranges: Some(ranges.iter().map(|r| r.to_string()).collect()),
        }
    }

    #[test]
    fn colors_are_sorted_with_the_main_one_first() {
        let colors = colors_of(&[subbank("soft", "", "_S", &["C4"]), subbank("", "", "", &["C1-B7"])]);

        assert_eq!(colors.iter().map(|c| c.display_name()).collect::<Vec<_>>(), ["(main)", "soft"]);
    }

    #[test]
    fn a_range_fills_its_tones_highest_row_first() {
        let colors = colors_of(&[subbank("", "", "_H", &["C4-D4"])]);
        let rows = &colors[0].rows;

        let tagged: Vec<String> = rows.iter().filter(|r| r.suffix == "_H").map(|r| get_tone_name(r.tone)).collect();

        assert_eq!(tagged, ["D4", "C#4", "C4"]);
        assert_eq!(get_tone_name(rows[0].tone), get_tone_name(TONE_COUNT - 1));
    }

    #[test]
    fn saving_groups_each_pair_into_ranges_and_a_lone_tone() {
        let mut colors = colors_of(&[]);
        for row in colors[0].rows.iter_mut().filter(|r| r.tone == 60 || r.tone == 62 || r.tone == 63) {
            row.suffix = "_H".to_string();
        }

        let subbanks = colors_to_subbanks(&colors);

        let high = subbanks.iter().find(|s| s.suffix == "_H").unwrap();
        assert_eq!(high.tone_ranges.as_deref(), Some(&["C4".to_string(), "D4-D#4".to_string()][..]));
    }
}
