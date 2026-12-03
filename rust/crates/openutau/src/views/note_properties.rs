//! `NotePropertiesControl`: the title, and the basic, portamento, vibrato and expressions
//! expanders, enabled with the first selected note's values, or disabled with the note
//! defaults while no note is selected.
//!
//! Fluent's Expander, TextBox, ComboBox, Slider and ToggleSwitch templates are not ported; the
//! offsets below were measured on the original at 100% scale, relative to the panel.

use std::cell::Cell;

use gpui::{rgb, Corners, Rgba};
use openutau_core::api as phonemizer;
use openutau_core::ustx::{PitchPoint, UExpressionType, UNote, UPitch, UProject, UVoicePart};
use openutau_core::util::music_math;
use openutau_core::util::note_presets::{NotePresets, PitchPointJson, PortamentoPreset};
use openutau_doc::commands::{
    ChangeNoteLyricCommand, ChangeNotePhonemizerCommand, ChangeNoteTuningCommand, MoveNoteCommand, PitchPointCommand,
    SetNoteExpressionCommand, SetPitchPointShapeCommand, SetPitchPointsCommand, VibratoField, VibratoFieldCommand,
};
use openutau_doc::UCommand;

use crate::i18n::Strings;
use crate::theme::{line_height, Theme};
use crate::views::dialogs::text_box::TextBox;
use crate::views::notes_menu::{ContextItem, MenuAction};
use crate::views::paint::{DrawList, DrawOp, Layer, Rect};

const FONT_SIZE: f32 = 12.0;
const SCROLL_TOP: f32 = 48.0;
const TITLE_PADDING: f32 = 4.0;
const EXPANDER_RIGHT_MARGIN: f32 = 4.0;
const EXPANDER_GAP: f32 = 4.0;
const HEADER_HEIGHT: f32 = 32.0;
const HEADER_TEXT_X: f32 = 8.0;
/// The content `StackPanel` inside the expander border.
const CONTENT_PADDING_X: f32 = 5.0;
const LABEL_PADDING: f32 = 4.0;
const CONTROL_HEIGHT: f32 = 20.0;
const TEXT_INSET_X: f32 = 4.0;
/// The label column of the rows whose control fills the rest of the row.
const LABEL_COLUMN: f32 = 143.0;
/// The `50` column of `ColumnDefinitions="130,20,50,20,*"`, and of `"180,20,50,20,*"`.
const NUMBER_COLUMN: f32 = 150.0;
const AUTO_VIBRATO_NUMBER_COLUMN: f32 = 200.0;
/// TextBox `MinWidth` overflows the 50 px column it is centred in.
const NUMBER_BOX_WIDTH: f32 = 64.0;
const SLIDER_THUMB: (f32, f32) = (20.0, 10.0);
const SLIDER_THUMB_FILL: (f32, f32) = (16.0, 6.0);
const TOGGLE_SWITCH: (f32, f32) = (40.0, 20.0);
const TOGGLE_CONTENT_GAP: f32 = 12.0;
const KNOB_RADIUS: f32 = 5.0;
const CHECK_BOX_SIZE: f32 = 20.0;
const FOCUS_BORDER: f32 = 2.0;
/// The style's `TextBox` margin `0,0,0,4` makes a row 24 px tall; a `ComboBox`'s `0,4` 28.
const NUMBER_ROW_HEIGHT: f32 = 24.0;
const OPTIONS_ROW_HEIGHT: f32 = 28.0;
const COMBO_MARGIN_Y: f32 = 4.0;
/// `NotePropertyExpression`'s ComboBox `MinWidth`, and the Fluent template's 32 px glyph column.
const OPTIONS_COMBO_MIN_WIDTH: f32 = 120.0;
const COMBO_GLYPH_COLUMN: f32 = 32.0;
/// The style's `ComboBox` padding `4,0,0,2`, and `ComboBoxItem` `Height="20"` with padding 4,2.
const COMBO_PADDING_BOTTOM: f32 = 2.0;
const DROP_DOWN_ITEM_HEIGHT: f32 = 20.0;
const DROP_DOWN_ITEM_PADDING: (f32, f32) = (4.0, 2.0);
const DROP_DOWN_CONTENT_MARGIN: f32 = 4.0;
const DROP_DOWN_MAX_HEIGHT: f32 = 200.0;
/// How far above the bottom of the text line the composition's underline sits.
const UNDERLINE_RISE: f32 = 2.0;
const CARET_WIDTH: f32 = 1.0;
/// `ScrollViewer` with `AllowAutoHide`: the collapsed scroll bar is a 2 px line inset from both ends.
const SCROLL_INDICATOR: (f32, f32) = (2.0, 16.0);

struct Colors {
    border: Rgba,
    header_border: Rgba,
    header_fill: Option<Rgba>,
    header_text: Rgba,
    box_border: Rgba,
    box_fill: Rgba,
    combo_border: Rgba,
    combo_fill: Rgba,
    button_fill: Rgba,
    text: Rgba,
    glyph: Rgba,
    toggle: Rgba,
    /// The slider track before the thumb, and after it.
    track_filled: Rgba,
    track: Rgba,
    thumb: Rgba,
    scroll_indicator: Rgba,
}

/// Fluent's light theme, measured on the original, with the panel enabled while a note is
/// selected.
fn colors(enabled: bool, theme: &Theme) -> Colors {
    if theme.is_dark_mode {
        return dark_colors(enabled, theme);
    }
    let common = Colors {
        border: rgb(0xCCCCCC),
        header_border: rgb(0xCCCCCC),
        header_fill: None,
        header_text: theme.foreground,
        box_border: rgb(0xB9B9B9),
        box_fill: rgb(0xD1D1D1),
        combo_border: rgb(0xB9B9B9),
        combo_fill: rgb(0xCCCCCC),
        button_fill: rgb(0xD0D0D0),
        text: rgb(0x757575),
        glyph: rgb(0x969696),
        toggle: rgb(0x909090),
        track_filled: rgb(0xCCCCCC),
        track: rgb(0xCCCCCC),
        thumb: rgb(0xCACACA),
        scroll_indicator: rgb(0x777777),
    };
    if !enabled {
        return common;
    }
    Colors {
        box_border: rgb(0xC4C4C4),
        box_fill: theme.background,
        combo_border: rgb(0xC4C4C4),
        combo_fill: theme.background,
        button_fill: rgb(0xCCCCCC),
        text: theme.foreground,
        glyph: rgb(0x757575),
        toggle: rgb(0xA6A6A6),
        track_filled: theme.system_accent,
        track: rgb(0x999999),
        thumb: theme.system_accent,
        ..common
    }
}

/// Fluent's dark theme, measured on the original like [`colors`]. The expander headers are
/// filled, with white text.
fn dark_colors(enabled: bool, theme: &Theme) -> Colors {
    let common = Colors {
        border: rgb(0x515055),
        header_border: rgb(0x454449),
        header_fill: Some(rgb(0x08080A)),
        header_text: rgb(0xFFFFFF),
        box_border: rgb(0x55525B),
        box_fill: rgb(0x2C2932),
        combo_border: rgb(0x636069),
        combo_fill: rgb(0x504F55),
        button_fill: rgb(0x2C2932),
        text: rgb(0x8D8C94),
        glyph: rgb(0x7B7A80),
        toggle: rgb(0x7B787F),
        track_filled: rgb(0x343138),
        track: rgb(0x343138),
        thumb: rgb(0x343233),
        scroll_indicator: rgb(0x8D8D8F),
    };
    if !enabled {
        return common;
    }
    Colors {
        box_border: rgb(0x54515A),
        box_fill: rgb(0x17151A),
        combo_border: rgb(0x54515A),
        combo_fill: theme.background,
        button_fill: rgb(0x504F55),
        text: rgb(0xFFFFFF),
        glyph: rgb(0x9F9CA5),
        toggle: rgb(0x868094),
        track_filled: theme.system_accent,
        track: rgb(0x7C7982),
        thumb: theme.system_accent,
        ..common
    }
}

/// A row label: a string resource, or an expression's name.
enum Label {
    Key(&'static str),
    Text(String),
}

impl Label {
    fn resolve(&self, strings: &Strings) -> String {
        match self {
            Label::Key(key) => strings.get(key).to_string(),
            Label::Text(text) => text.clone(),
        }
    }
}

enum Row {
    TextBox { label: &'static str, field: TextField, value: String },
    Button { label: &'static str, text: String },
    /// `min_width`: a combo box as wide as its text, at least this wide; `None` stretches.
    ComboBox { label: Label, bold: bool, combo: ComboKind, text: Option<Label>, min_width: Option<f32> },
    SaveRemove(PresetKind),
    Slider(SliderRow),
    Toggle { on: bool },
    CheckBox { label: &'static str, checked: bool },
}

/// A label, a number text box and a fader slider.
struct SliderRow {
    label: Label,
    bold: bool,
    tag: SliderTag,
    value: f64,
    range: (f64, f64),
    reversed: bool,
    /// Rows whose TextBox keeps its style margin are 4 px taller, which moves the vertically
    /// centred slider 2 px below the box.
    track_shift: f32,
    number_column: f32,
    enabled: bool,
}

struct Expander {
    header: &'static str,
    content_height: f32,
    /// Each row's control top, from the top of the content.
    rows: Vec<(f32, Row)>,
}

/// A `NotePropertyExpViewModel`: a numerical expression with its slider, or an options one
/// with its combo box.
#[derive(Clone, Debug, PartialEq)]
pub enum ExpControl {
    Numerical { min: f64, max: f64, value: f64 },
    Options { options: Vec<String>, selected: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct ExpValue {
    pub abbr: String,
    pub name: String,
    pub control: ExpControl,
    /// `HasValue`: a selected note sets the expression, and the name is bold.
    pub has_value: bool,
}

/// What `NotePropertiesViewModel.OnSelectNotes` shows: the first selected note, or the note
/// defaults while nothing is selected.
#[derive(Clone, Debug, PartialEq)]
pub struct NoteValues {
    pub lyric: String,
    pub phonemizer: String,
    /// `IsPhonemizerEnabled`: the phonemizer menu opens unless the note extends another.
    pub phonemizer_enabled: bool,
    pub tone: String,
    pub tuning: f64,
    /// `TuningFontWeight`: bold while any selected note is tuned.
    pub tuning_bold: bool,
    pub portamento_length: f64,
    pub portamento_start: f64,
    pub vibrato_enabled: bool,
    pub vibrato_length: f64,
    pub vibrato_period: f64,
    pub vibrato_depth: f64,
    pub vibrato_in: f64,
    pub vibrato_out: f64,
    pub vibrato_shift: f64,
    pub vibrato_drift: f64,
    pub vibrato_vol_link: f64,
    pub choices: PanelChoices,
    pub expressions: Vec<ExpValue>,
}

impl NoteValues {
    pub fn defaults(presets: &NotePresets) -> Self {
        let portamento = &presets.default_portamento;
        let vibrato = &presets.default_vibrato;
        NoteValues {
            lyric: String::new(),
            phonemizer: "Default".into(),
            phonemizer_enabled: true,
            tone: String::new(),
            tuning: 0.0,
            tuning_bold: false,
            portamento_length: portamento.portamento_length as f64,
            portamento_start: portamento.portamento_start as f64,
            vibrato_enabled: false,
            vibrato_length: vibrato.vibrato_length as f64,
            vibrato_period: vibrato.vibrato_period as f64,
            vibrato_depth: vibrato.vibrato_depth as f64,
            vibrato_in: vibrato.vibrato_in as f64,
            vibrato_out: vibrato.vibrato_out as f64,
            vibrato_shift: vibrato.vibrato_shift as f64,
            vibrato_drift: vibrato.vibrato_drift as f64,
            vibrato_vol_link: vibrato.vibrato_vol_link as f64,
            choices: PanelChoices::new(presets),
            expressions: Vec::new(),
        }
    }

    pub fn of_note(note: &UNote, phonemizer: String, presets: &NotePresets) -> Self {
        let defaults = Self::defaults(presets);
        let (portamento_length, portamento_start) = match (note.pitch.data.first(), note.pitch.data.last()) {
            (Some(first), Some(last)) if note.pitch.data.len() >= 2 => ((last.x - first.x) as f64, first.x as f64),
            _ => (defaults.portamento_length, defaults.portamento_start),
        };
        let vibrato = &note.vibrato;
        NoteValues {
            lyric: note.lyric.clone(),
            phonemizer,
            phonemizer_enabled: !note.lyric.starts_with('+'),
            tone: music_math::get_tone_name(note.tone),
            tuning: note.tuning as f64,
            tuning_bold: note.tuning != 0,
            portamento_length,
            portamento_start,
            vibrato_enabled: vibrato.length() != 0.0,
            vibrato_length: vibrato.length() as f64,
            vibrato_period: vibrato.period() as f64,
            vibrato_depth: vibrato.depth() as f64,
            vibrato_in: vibrato.fade_in() as f64,
            vibrato_out: vibrato.fade_out() as f64,
            vibrato_shift: vibrato.shift() as f64,
            vibrato_drift: vibrato.drift() as f64,
            vibrato_vol_link: vibrato.vol_link() as f64,
            ..defaults
        }
    }

    /// `AutoVibratoToggle` with `AutoVibratoNoteLength`: notes shorter than this get no vibrato
    /// unless they are the first selected.
    pub fn auto_vibrato_min_length(&self) -> Option<f64> {
        self.choices.auto_vibrato_toggle.then_some(self.choices.auto_vibrato_length)
    }

    fn slider_value(&self, tag: SliderTag) -> f64 {
        match tag {
            SliderTag::Tuning => self.tuning,
            SliderTag::PortamentoLength => self.portamento_length,
            SliderTag::PortamentoStart => self.portamento_start,
            SliderTag::Vibrato(VibratoField::Length) => self.vibrato_length,
            SliderTag::Vibrato(VibratoField::Period) => self.vibrato_period,
            SliderTag::Vibrato(VibratoField::Depth) => self.vibrato_depth,
            SliderTag::Vibrato(VibratoField::FadeIn) => self.vibrato_in,
            SliderTag::Vibrato(VibratoField::FadeOut) => self.vibrato_out,
            SliderTag::Vibrato(VibratoField::Shift) => self.vibrato_shift,
            SliderTag::Vibrato(VibratoField::Drift) => self.vibrato_drift,
            SliderTag::Vibrato(VibratoField::VolumeLink) => self.vibrato_vol_link,
            SliderTag::AutoVibratoLength => self.choices.auto_vibrato_length,
            SliderTag::Exp(index) => match self.expressions.get(index).map(|exp| &exp.control) {
                Some(ExpControl::Numerical { value, .. }) => *value,
                _ => 0.0,
            },
        }
    }

    /// The text a text box shows: its `Mode=OneWay` binding.
    pub fn field_text(&self, field: TextField) -> String {
        match field {
            TextField::Lyric => self.lyric.clone(),
            TextField::Tone => self.tone.clone(),
            TextField::Number(tag) => format_number(self.slider_value(tag)),
        }
    }
}

/// The panel's own state, which `OnSelectNotes` resets: the applied presets, the pitch shape
/// and the auto vibrato settings, which the original never saves.
#[derive(Clone, Debug, PartialEq)]
pub struct PanelChoices {
    pub portamento_preset: Option<usize>,
    pub vibrato_preset: Option<usize>,
    pub pitch_shape: Option<usize>,
    pub auto_vibrato_toggle: bool,
    pub auto_vibrato_length: f64,
}

impl PanelChoices {
    pub fn new(presets: &NotePresets) -> Self {
        PanelChoices {
            portamento_preset: None,
            vibrato_preset: None,
            pitch_shape: None,
            auto_vibrato_toggle: presets.auto_vibrato_toggle,
            auto_vibrato_length: presets.auto_vibrato_note_duration as f64,
        }
    }
}

/// `PhonemizerOverrideText`: the note's own phonemizer, or the track's after "Default".
pub fn phonemizer_text(note: &UNote, track_phonemizer_id: &str, strings: &Strings) -> String {
    if note.lyric.starts_with('+') {
        return strings.get("noteproperty.parent.phonemizer").to_string();
    }
    match note.phonemizer_override.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => note_phonemizer_name(Some(id)),
        None if track_phonemizer_id.is_empty() => "Default".into(),
        None => format!("Default ({})", note_phonemizer_name(Some(track_phonemizer_id))),
    }
}

fn note_phonemizer_name(id: Option<&str>) -> String {
    let Some(id) = id else {
        return "Default".into();
    };
    let factory = phonemizer::all_factories().into_iter().find(|f| f.id == id || f.name == id || f.id.rsplit('.').next() == Some(id));
    match factory {
        Some(f) if !f.tag.is_empty() => f.tag,
        Some(f) if !f.language.is_empty() => f.language,
        Some(f) => f.to_string(),
        None => id.to_string(),
    }
}

/// `RefreshPhonemizers`: "Default" with the track's phonemizer, the recent phonemizers by tag,
/// then every phonemizer under "More ..." grouped by language.
pub fn phonemizer_menu(strings: &Strings, track_phonemizer_id: &str, recent_ids: &[String]) -> Vec<ContextItem> {
    let select = |name: Option<String>| Some(MenuAction::NotePhonemizer(name));
    let default_header = if track_phonemizer_id.is_empty() {
        "Default".to_string()
    } else {
        format!("Default ({})", note_phonemizer_name(Some(track_phonemizer_id)))
    };
    // NotePropertiesControl's menu style binds no Height, so the `Height = 1` of the view model's
    // separator does not reach it.
    let mut items = vec![ContextItem::new(default_header, select(None)), ContextItem::separator_row()];
    let mut recent: Vec<phonemizer::PhonemizerFactory> = recent_ids.iter().filter_map(|id| phonemizer::find_factory(id)).collect();
    recent.sort_by(|a, b| phonemizer::tag_order(&a.tag, &b.tag));
    items.extend(recent.iter().map(|factory| ContextItem::new(factory.to_string(), select(Some(factory.name.clone())))));

    let factories = phonemizer::all_factories();
    let mut languages: Vec<&str> = factories.iter().map(|f| f.language.as_str()).collect();
    languages.sort_by(|a, b| phonemizer::tag_order(a, b));
    languages.dedup();
    let groups = languages
        .into_iter()
        .map(|language| {
            let members = factories
                .iter()
                .filter(|f| f.language == language)
                .map(|f| ContextItem::new(f.to_string(), select(Some(f.name.clone()))))
                .collect();
            ContextItem::new(phonemizer_group_header(strings, language), None).children(members)
        })
        .collect();
    items.push(ContextItem::new(format!("{} ...", strings.get("tracks.more")), None).children(groups));
    items
}

fn phonemizer_group_header(strings: &Strings, language: &str) -> String {
    if language.is_empty() {
        return "General".into();
    }
    match strings.try_get(&format!("languages.{}", language.to_lowercase())) {
        Some(name) => format!("{language}: {name}"),
        None => language.to_string(),
    }
}

/// `NotePropertiesViewModel.LoadPart` and `AttachExpressions`: the numerical and options
/// expressions the track's renderer supports, with the first selected note's values.
pub fn expression_values(project: &UProject, part: &UVoicePart, selection: &[&UNote]) -> Vec<ExpValue> {
    let Some(track) = project.tracks.get(part.track_no) else {
        return Vec::new();
    };
    let Some(renderer) = openutau_render::renderers::renderer_for(track) else {
        return Vec::new();
    };
    project
        .expressions
        .keys()
        .filter_map(|abbr| track.try_get_exp_descriptor(&project.expressions, abbr))
        .filter(|d| matches!(d.kind, UExpressionType::Numerical | UExpressionType::Options) && renderer.supports_expression(d))
        .map(|descriptor| {
            let own = selection
                .first()
                .and_then(|note| note.phoneme_expressions.iter().find(|e| e.abbr == descriptor.abbr && e.index == Some(0)));
            let value = own.map_or(descriptor.custom_default_value(), |e| e.value);
            let has_value = own.is_some() || selection.iter().any(|note| note.phoneme_expressions.iter().any(|e| e.abbr == descriptor.abbr));
            let control = match descriptor.kind {
                UExpressionType::Options => ExpControl::Options { options: descriptor.option_list().to_vec(), selected: value.max(0.0) as usize },
                _ => ExpControl::Numerical { min: descriptor.min as f64, max: descriptor.max as f64, value: value as f64 },
            };
            ExpValue { abbr: descriptor.abbr.clone(), name: descriptor.name.clone(), control, has_value }
        })
        .collect()
}

pub const EXPANDER_COUNT: usize = 4;
/// `ScrollContentPresenter` scrolls 50 px a wheel notch when the content is not logically
/// scrollable.
pub const WHEEL_NOTCH_SCROLL: f32 = 50.0;

/// The `ScrollViewer` offset and the expanders the user collapsed.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct PanelView {
    pub scroll: f32,
    pub collapsed: [bool; EXPANDER_COUNT],
}

impl PanelView {
    /// Scrolls by `delta` px, within the content `area` and its expanders show.
    pub fn scroll_by(&mut self, area: Rect, values: &NoteValues, delta: f32) {
        self.scroll = (self.scroll + delta).clamp(0.0, self.max_scroll(area, values));
    }

    pub fn toggle(&mut self, area: Rect, values: &NoteValues, expander: usize) {
        self.collapsed[expander] = !self.collapsed[expander];
        self.scroll = self.scroll.min(self.max_scroll(area, values));
    }

    fn max_scroll(&self, area: Rect, values: &NoteValues) -> f32 {
        let expanders = expanders(values);
        let content_height: f32 = (0..expanders.len()).map(|i| shown_height(&expanders[i], self.collapsed[i]) + EXPANDER_GAP).sum::<f32>() - EXPANDER_GAP;
        (content_height - viewport(area).h).max(0.0)
    }
}

/// The text box with the keyboard focus, and the text it had when it got the focus, which
/// `OnTextBoxLostFocus` compares with.
pub struct PanelEdit {
    pub field: TextField,
    pub text: TextBox,
    original: String,
    /// The horizontal offset of the text's `ScrollViewer`, which painting moves to keep the
    /// caret in view.
    scroll_x: Cell<f32>,
}

impl PanelEdit {
    pub fn new(field: TextField, value: String) -> Self {
        PanelEdit { field, text: TextBox::new(&value), original: value, scroll_x: Cell::new(0.0) }
    }

    pub fn changed_text(&self) -> Option<&str> {
        (self.text.text != self.original).then_some(self.text.text.as_str())
    }

    /// A press `x` px from the left of the box: one click places the caret at the nearest
    /// character boundary, a double click selects the word there, a triple click all the text.
    pub fn click(&mut self, x: f32, click_count: usize, measure: &dyn Fn(&str, f32) -> f32) {
        self.text.focused = true;
        let text = &self.text.text;
        let target = x - TEXT_INSET_X + self.scroll_x.get();
        let boundaries = text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len()));
        let nearest = boundaries
            .min_by(|&a, &b| (measure(&text[..a], FONT_SIZE) - target).abs().total_cmp(&(measure(&text[..b], FONT_SIZE) - target).abs()))
            .unwrap_or(0);
        match click_count {
            0 | 1 => self.text.move_caret(nearest, false),
            2 => {
                let (start, end) = word_at(text, nearest);
                self.text.move_caret(start, false);
                self.text.move_caret(end, true);
            }
            _ => self.text.select_all(),
        }
    }

    /// The scroll offset after bringing the caret, past the composition, into the `width` the
    /// box shows its text in; it shrinks as the text does.
    fn scroll_to_caret(&self, width: f32, preedit: Option<&str>, measure: &dyn Fn(&str, f32) -> f32) -> f32 {
        let (caret, _) = caret_and_selection(&self.text);
        let preedit_width = preedit.map_or(0.0, |p| measure(p, FONT_SIZE));
        let caret_x = measure(&self.text.text[..caret], FONT_SIZE) + preedit_width;
        let extent = measure(&self.text.text, FONT_SIZE) + preedit_width + CARET_WIDTH;
        let mut scroll = self.scroll_x.get().min((extent - width).max(0.0));
        if caret_x < scroll {
            scroll = caret_x;
        } else if caret_x + CARET_WIDTH > scroll + width {
            scroll = caret_x + CARET_WIDTH - width;
        }
        self.scroll_x.set(scroll);
        scroll
    }
}

#[derive(PartialEq)]
enum CharClass {
    Whitespace,
    AlphaNumeric,
    Other,
}

fn char_class(c: char) -> CharClass {
    if c.is_whitespace() {
        CharClass::Whitespace
    } else if c.is_alphanumeric() {
        CharClass::AlphaNumeric
    } else {
        CharClass::Other
    }
}

/// Avalonia's double click selection, `StringUtils.PreviousWord` to `NextWord`: the run of
/// characters of one class at the byte offset `at`, and the whitespace after it.
fn word_at(text: &str, at: usize) -> (usize, usize) {
    let chars: Vec<(usize, char)> = text.char_indices().collect();
    let index = chars.iter().position(|&(i, _)| i >= at).unwrap_or(chars.len());
    let class = |i: usize| char_class(chars[i].1);
    let is_start_of_word = index < chars.len() && class(index) != CharClass::Whitespace && (index == 0 || class(index - 1) != class(index));
    let mut start = index;
    if !is_start_of_word {
        while start > 0 && class(start - 1) == CharClass::Whitespace {
            start -= 1;
        }
        if start > 0 {
            let word = class(start - 1);
            while start > 0 && class(start - 1) == word {
                start -= 1;
            }
        }
    }
    let mut end = index;
    if end < chars.len() {
        let word = class(end);
        while end < chars.len() && class(end) == word {
            end += 1;
        }
        while end < chars.len() && class(end) == CharClass::Whitespace {
            end += 1;
        }
    }
    let byte = |i: usize| chars.get(i).map_or(text.len(), |&(offset, _)| offset);
    (byte(start), byte(end))
}

pub struct PanelState<'a> {
    pub selected_count: usize,
    pub values: NoteValues,
    pub view: PanelView,
    /// The focused text box with the input method's composition.
    pub edit: Option<(&'a PanelEdit, Option<&'a str>)>,
    /// `SelectedTrackAccentBrush`, the focused text box's border.
    pub focus_accent: Rgba,
}

/// The `Tag` of a fader `Slider`, which `SetNoteParams` dispatches on.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SliderTag {
    Tuning,
    PortamentoLength,
    PortamentoStart,
    Vibrato(VibratoField),
    /// `AutoVibratoNoteLength`, bound to the view model only.
    AutoVibratoLength,
    /// The expression at this index of [`NoteValues::expressions`].
    Exp(usize),
}

impl SliderTag {
    /// `TickFrequency` with `IsSnapToTickEnabled`.
    fn tick(self) -> f64 {
        match self {
            SliderTag::Vibrato(_) => 0.1,
            _ => 1.0,
        }
    }

    /// `Minimum` and `Maximum`; an expression's come from its descriptor.
    fn range(self) -> (f64, f64) {
        match self {
            SliderTag::Tuning => (-100.0, 100.0),
            SliderTag::PortamentoLength => (2.0, 320.0),
            SliderTag::PortamentoStart => (-200.0, 200.0),
            SliderTag::Vibrato(VibratoField::Period) => (5.0, 500.0),
            SliderTag::Vibrato(VibratoField::Depth) => (5.0, 200.0),
            SliderTag::Vibrato(VibratoField::Drift | VibratoField::VolumeLink) => (-100.0, 100.0),
            SliderTag::Vibrato(_) => (0.0, 100.0),
            SliderTag::AutoVibratoLength => (10.0, 1920.0),
            SliderTag::Exp(_) => (0.0, 0.0),
        }
    }

    /// The value `SetNoteParams(tag, null)` sets: what a right press on the slider resets to.
    pub fn reset_value(self, presets: &NotePresets) -> f64 {
        let portamento = &presets.default_portamento;
        let vibrato = &presets.default_vibrato;
        let value = match self {
            SliderTag::Tuning | SliderTag::Exp(_) => 0.0,
            SliderTag::PortamentoLength => portamento.portamento_length as f32,
            SliderTag::PortamentoStart => portamento.portamento_start as f32,
            SliderTag::Vibrato(VibratoField::Length) => vibrato.vibrato_length,
            SliderTag::Vibrato(VibratoField::Period) => vibrato.vibrato_period,
            SliderTag::Vibrato(VibratoField::Depth) => vibrato.vibrato_depth,
            SliderTag::Vibrato(VibratoField::FadeIn) => vibrato.vibrato_in,
            SliderTag::Vibrato(VibratoField::FadeOut) => vibrato.vibrato_out,
            SliderTag::Vibrato(VibratoField::Shift) => vibrato.vibrato_shift,
            SliderTag::Vibrato(VibratoField::Drift) => vibrato.vibrato_drift,
            SliderTag::Vibrato(VibratoField::VolumeLink) => vibrato.vibrato_vol_link,
            SliderTag::AutoVibratoLength => presets.auto_vibrato_note_duration as f32,
        };
        value as f64
    }

    /// `SetNoteParams` with a text box's text: the tuning must be a whole number within its
    /// range, the vibrato a number within its range, else the default; the portamento text
    /// boxes take any number.
    fn parse(self, text: &str, presets: &NotePresets) -> f64 {
        let text = text.trim();
        let (min, max) = self.range();
        let parsed = match self {
            SliderTag::Tuning => text.parse::<i32>().ok().map(f64::from).filter(|v| (min..=max).contains(v)),
            SliderTag::PortamentoLength | SliderTag::PortamentoStart => text.parse::<f32>().ok().map(f64::from),
            _ => text.parse::<f32>().ok().map(f64::from).filter(|v| (min..=max).contains(v)),
        };
        parsed.unwrap_or_else(|| self.reset_value(presets))
    }
}

/// A text box of the panel, by what it edits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextField {
    Lyric,
    Tone,
    /// The text box beside a slider.
    Number(SliderTag),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetKind {
    Portamento,
    Vibrato,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ComboKind {
    Preset(PresetKind),
    PitchShape,
    /// The options expression at this index of [`NoteValues::expressions`].
    ExpOptions(usize),
}

/// The `ComboBoxItem`s of `PitchCurveShape`, in `PitchPointShape` order.
const PITCH_SHAPES: [&str; 5] =
    ["context.pitch.easeinout", "context.pitch.linear", "context.pitch.easein", "context.pitch.easeout", "context.pitch.smooth"];

/// The items a combo box lists.
pub fn combo_items(combo: ComboKind, values: &NoteValues, presets: &NotePresets, strings: &Strings) -> Vec<String> {
    match combo {
        ComboKind::Preset(PresetKind::Portamento) => presets.portamento_presets.iter().map(|p| p.name.clone()).collect(),
        ComboKind::Preset(PresetKind::Vibrato) => presets.vibrato_presets.iter().map(|p| p.name.clone()).collect(),
        ComboKind::PitchShape => PITCH_SHAPES.iter().map(|key| strings.get(key).to_string()).collect(),
        ComboKind::ExpOptions(index) => match values.expressions.get(index).map(|exp| &exp.control) {
            Some(ExpControl::Options { options, .. }) => options.clone(),
            _ => Vec::new(),
        },
    }
}

/// The item a combo box shows as selected.
pub fn combo_selected(combo: ComboKind, values: &NoteValues) -> Option<usize> {
    match combo {
        ComboKind::Preset(PresetKind::Portamento) => values.choices.portamento_preset,
        ComboKind::Preset(PresetKind::Vibrato) => values.choices.vibrato_preset,
        ComboKind::PitchShape => values.choices.pitch_shape,
        ComboKind::ExpOptions(index) => match values.expressions.get(index).map(|exp| &exp.control) {
            Some(ExpControl::Options { selected, .. }) => Some(*selected),
            _ => None,
        },
    }
}

fn expanders(values: &NoteValues) -> Vec<Expander> {
    const STYLE_MARGIN_SHIFT: f32 = 2.0;
    let slider = |label, tag: SliderTag, value: f64| SliderRow {
        label: Label::Key(label),
        bold: false,
        tag,
        value,
        range: tag.range(),
        reversed: false,
        track_shift: STYLE_MARGIN_SHIFT,
        number_column: NUMBER_COLUMN,
        enabled: true,
    };
    let preset_combo = |kind, index: Option<usize>, names: Vec<String>| Row::ComboBox {
        label: Label::Key("notedefaults.preset"),
        bold: false,
        combo: ComboKind::Preset(kind),
        text: index.and_then(|i| names.get(i).cloned()).map(Label::Text),
        min_width: None,
    };
    let presets = openutau_core::util::note_presets::current();
    let choices = &values.choices;
    let vibrato = |field| SliderTag::Vibrato(field);
    let vibrato_rows = [
        SliderRow { reversed: true, ..slider("notedefaults.vibrato.length", vibrato(VibratoField::Length), values.vibrato_length) },
        slider("notedefaults.vibrato.period", vibrato(VibratoField::Period), values.vibrato_period),
        slider("notedefaults.vibrato.depth", vibrato(VibratoField::Depth), values.vibrato_depth),
        slider("notedefaults.vibrato.in", vibrato(VibratoField::FadeIn), values.vibrato_in),
        slider("notedefaults.vibrato.out", vibrato(VibratoField::FadeOut), values.vibrato_out),
        slider("notedefaults.vibrato.shift", vibrato(VibratoField::Shift), values.vibrato_shift),
        slider("notedefaults.vibrato.drift", vibrato(VibratoField::Drift), values.vibrato_drift),
        slider("notedefaults.vibrato.vollink", vibrato(VibratoField::VolumeLink), values.vibrato_vol_link),
    ];
    let vibrato_names = presets.vibrato_presets.iter().map(|p| p.name.clone()).collect();
    let mut vibrato_content = vec![
        (10.0, Row::Toggle { on: values.vibrato_enabled }),
        (38.0, preset_combo(PresetKind::Vibrato, choices.vibrato_preset, vibrato_names)),
        (63.0, Row::SaveRemove(PresetKind::Vibrato)),
    ];
    vibrato_content.extend(vibrato_rows.into_iter().enumerate().map(|(i, row)| (87.0 + NUMBER_ROW_HEIGHT * i as f32, Row::Slider(row))));
    vibrato_content.push((279.0, Row::CheckBox { label: "noteproperty.setlongnote", checked: choices.auto_vibrato_toggle }));
    vibrato_content.push((
        302.0,
        Row::Slider(SliderRow {
            track_shift: 0.0,
            number_column: AUTO_VIBRATO_NUMBER_COLUMN,
            enabled: choices.auto_vibrato_toggle,
            ..slider("notedefaults.vibrato.autominlength", SliderTag::AutoVibratoLength, choices.auto_vibrato_length)
        }),
    ));

    let portamento_names = presets.portamento_presets.iter().map(|p| p.name.clone()).collect();
    vec![
        Expander {
            header: "noteproperty.basic",
            content_height: 102.0,
            rows: vec![
                (4.0, Row::TextBox { label: "notedefaults.lyric", field: TextField::Lyric, value: values.lyric.clone() }),
                (28.0, Row::Button { label: "noteproperty.phonemizer", text: values.phonemizer.clone() }),
                (53.0, Row::TextBox { label: "noteproperty.tone", field: TextField::Tone, value: values.tone.clone() }),
                (
                    76.0,
                    Row::Slider(SliderRow {
                        bold: values.tuning_bold,
                        track_shift: 0.0,
                        ..slider("noteproperty.tuning", SliderTag::Tuning, values.tuning)
                    }),
                ),
            ],
        },
        Expander {
            header: "notedefaults.portamento",
            content_height: 130.0,
            rows: vec![
                (6.0, preset_combo(PresetKind::Portamento, choices.portamento_preset, portamento_names)),
                (31.0, Row::SaveRemove(PresetKind::Portamento)),
                (55.0, Row::Slider(slider("notedefaults.portamento.length", SliderTag::PortamentoLength, values.portamento_length))),
                (
                    81.0,
                    Row::Slider(SliderRow {
                        track_shift: 0.0,
                        ..slider("notedefaults.portamento.start", SliderTag::PortamentoStart, values.portamento_start)
                    }),
                ),
                (
                    104.0,
                    Row::ComboBox {
                        label: Label::Key("context.pitch.shape"),
                        bold: false,
                        combo: ComboKind::PitchShape,
                        text: choices.pitch_shape.and_then(|i| PITCH_SHAPES.get(i)).map(|key| Label::Key(key)),
                        min_width: None,
                    },
                ),
            ],
        },
        Expander { header: "notedefaults.vibrato", content_height: 328.0, rows: vibrato_content },
        expressions_expander(values),
    ]
}

/// The `ExpressionsPanel`: a `NotePropertyExpression` row per expression.
fn expressions_expander(values: &NoteValues) -> Expander {
    const CONTENT_PADDING_TOP: f32 = 4.0;
    const CONTENT_PADDING_BOTTOM: f32 = 5.0;
    let mut top = CONTENT_PADDING_TOP;
    let mut rows = Vec::new();
    for (index, exp) in values.expressions.iter().enumerate() {
        let label = Label::Text(exp.name.clone());
        match &exp.control {
            ExpControl::Numerical { min, max, value } => {
                let row = Row::Slider(SliderRow {
                    label,
                    bold: exp.has_value,
                    tag: SliderTag::Exp(index),
                    value: *value,
                    range: (*min, *max),
                    reversed: false,
                    track_shift: 2.0,
                    number_column: NUMBER_COLUMN,
                    enabled: true,
                });
                rows.push((top, row));
                top += NUMBER_ROW_HEIGHT;
            }
            ExpControl::Options { options, selected } => {
                let row = Row::ComboBox {
                    label,
                    bold: exp.has_value,
                    combo: ComboKind::ExpOptions(index),
                    text: options.get(*selected).cloned().map(Label::Text),
                    min_width: Some(OPTIONS_COMBO_MIN_WIDTH),
                };
                rows.push((top + COMBO_MARGIN_Y, row));
                top += OPTIONS_ROW_HEIGHT;
            }
        }
    }
    let content_height = if rows.is_empty() { 0.0 } else { top + CONTENT_PADDING_BOTTOM };
    Expander { header: "exps.caption", content_height, rows }
}

/// C#'s `float.ToString()`: the shortest text that reads back as the same `float`.
fn format_number(value: f64) -> String {
    format!("{}", value as f32)
}

/// Where a row's controls lie, from its control top.
struct RowGeometry {
    inner_left: f32,
    inner_right: f32,
    row_top: f32,
}

impl RowGeometry {
    fn filled(&self) -> Rect {
        Rect::new(self.inner_left + LABEL_COLUMN, self.row_top, self.inner_right - self.inner_left - LABEL_COLUMN, CONTROL_HEIGHT)
    }

    fn combo(&self, min_width: Option<f32>, text: &str, measure: &dyn Fn(&str, f32) -> f32) -> Rect {
        let filled = self.filled();
        match min_width {
            None => filled,
            Some(min_width) => {
                let desired = (TEXT_INSET_X + measure(text, FONT_SIZE) + COMBO_GLYPH_COLUMN).ceil().max(min_width);
                Rect::new(filled.x, filled.y, desired.min(filled.w), CONTROL_HEIGHT)
            }
        }
    }

    fn save_remove(&self) -> [Rect; 2] {
        const GAP: f32 = 20.0;
        let column = (self.inner_right - self.inner_left - LABEL_COLUMN - GAP) / 2.0;
        std::array::from_fn(|i| {
            let x = (self.inner_left + LABEL_COLUMN + i as f32 * (column + GAP)).round();
            Rect::new(x, self.row_top, column.round(), CONTROL_HEIGHT)
        })
    }

    fn number_box(&self, number_column: f32) -> Rect {
        let column_x = self.inner_left + number_column;
        Rect::new(column_x + (50.0 - NUMBER_BOX_WIDTH) / 2.0, self.row_top, NUMBER_BOX_WIDTH, CONTROL_HEIGHT)
    }

    fn slider_track(&self, number_column: f32, track_shift: f32) -> Rect {
        let track_x = self.inner_left + number_column + 70.0;
        Rect::new(track_x, self.row_top + track_shift, self.inner_right - track_x, CONTROL_HEIGHT)
    }

    fn toggle_switch(&self) -> Rect {
        Rect::new(self.inner_left, self.row_top, TOGGLE_SWITCH.0, TOGGLE_SWITCH.1)
    }

    fn check_box(&self) -> Rect {
        Rect::new(self.inner_left + LABEL_COLUMN, self.row_top, CHECK_BOX_SIZE, CHECK_BOX_SIZE)
    }
}

pub fn paint_note_properties(
    list: &mut DrawList,
    area: Rect,
    state: &PanelState,
    theme: &Theme,
    strings: &Strings,
    measure: &dyn Fn(&str, f32) -> f32,
) {
    let selected = state.selected_count > 0;
    let colors_of = |enabled: bool| colors(enabled, theme);
    let colors = colors_of(selected);
    let mut panel = Layer::default();
    panel.rect(area, theme.background);
    let text_top = |top: f32, height: f32| top + ((height - line_height(FONT_SIZE)) / 2.0).round();
    let title = format!("{} ({} notes)", strings.get("noteproperty"), state.selected_count);
    panel.text(area.x + TITLE_PADDING, area.y + TITLE_PADDING, title, FONT_SIZE, theme.foreground);

    let viewport = viewport(area);
    let mut content = Layer::clipped(viewport);
    let mut focused: Option<Rect> = None;
    let mut texts = Vec::new();
    let left = area.x;
    let right = area.x + area.w - EXPANDER_RIGHT_MARGIN;
    let expanders = expanders(&state.values);
    let tops = expander_tops(viewport, &expanders, &state.view);
    for ((expander, &top), collapsed) in expanders.iter().zip(&tops).zip(state.view.collapsed) {
        let header = Rect::new(left, top, right - left, HEADER_HEIGHT);
        match colors.header_fill {
            Some(fill) => filled_box(&mut content, header, fill, colors.header_border),
            None => stroke_rect(&mut content, header, colors.header_border),
        }
        content.text(left + HEADER_TEXT_X, text_top(top, HEADER_HEIGHT), strings.get(expander.header), FONT_SIZE, colors.header_text);
        let chevron_y = top + HEADER_HEIGHT / 2.0;
        // Up while expanded, down while collapsed.
        let (tip, ends) = if collapsed { (chevron_y + 3.0, chevron_y - 3.5) } else { (chevron_y - 4.0, chevron_y + 2.5) };
        let chevron = vec![(right - 32.0, ends), (right - 25.5, tip), (right - 19.0, ends)];
        content.ops.push(DrawOp::Polyline { points: chevron, width: 1.0, color: colors.header_text });
        if collapsed {
            continue;
        }

        let content_top = top + HEADER_HEIGHT;
        if expander.content_height > 0.0 {
            let body = Rect::new(left, content_top - 1.0, right - left, expander.content_height + 1.0);
            stroke_rect(&mut content, body, colors.border);
        }
        let inner_left = left + CONTENT_PADDING_X;
        let inner_right = right - CONTENT_PADDING_X;
        for (offset, row) in &expander.rows {
            let geometry = RowGeometry { inner_left, inner_right, row_top: content_top + offset };
            let row_top = geometry.row_top;
            let label_x = inner_left + LABEL_PADDING;
            let label_top = text_top(row_top, CONTROL_HEIGHT);
            let (label, bold) = match row {
                Row::TextBox { label, .. } | Row::Button { label, .. } | Row::CheckBox { label, .. } => (Some(strings.get(label).to_string()), false),
                Row::ComboBox { label, bold, .. } | Row::Slider(SliderRow { label, bold, .. }) => (Some(label.resolve(strings)), *bold),
                Row::SaveRemove(_) | Row::Toggle { .. } => (None, false),
            };
            if let Some(text) = label {
                content.ops.push(DrawOp::Text { x: label_x, y: label_top, text: text.into(), size: FONT_SIZE, color: theme.foreground, bold });
            }
            let editing = |field: TextField| state.edit.filter(|(edit, _)| edit.field == field);
            match row {
                Row::TextBox { field, value, .. } => {
                    let rect = geometry.filled();
                    if editing(*field).is_some() {
                        focused = Some(rect);
                    } else {
                        text_box(&mut content, &mut texts, viewport, rect, value, &colors, label_top);
                    }
                }
                Row::Button { text, .. } => {
                    let button = geometry.filled();
                    content.rect(button, colors.button_fill);
                    content.text(button.x + TEXT_INSET_X, label_top, text.clone(), FONT_SIZE, colors.text);
                }
                Row::ComboBox { text, min_width, .. } => {
                    let text = text.as_ref().map(|t| t.resolve(strings));
                    let combo = geometry.combo(*min_width, text.as_deref().unwrap_or(""), measure);
                    filled_box(&mut content, combo, colors.combo_fill, colors.combo_border);
                    if let Some(text) = text {
                        let top = text_top(row_top, CONTROL_HEIGHT - COMBO_PADDING_BOTTOM);
                        content.text(combo.x + TEXT_INSET_X, top, text, FONT_SIZE, colors.text);
                    }
                    let (cx, cy) = (combo.x + combo.w - 16.5, row_top + 9.0);
                    let points = vec![(cx - 5.5, cy - 2.5), (cx, cy + 3.0), (cx + 5.5, cy - 2.5)];
                    content.ops.push(DrawOp::Polyline { points, width: 1.0, color: colors.glyph });
                }
                Row::SaveRemove(_) => {
                    for (button, key) in geometry.save_remove().into_iter().zip(["button.save", "button.remove"]) {
                        content.rect(button, colors.button_fill);
                        let text = strings.get(key);
                        let text_x = button.x + ((button.w - measure(text, FONT_SIZE)) / 2.0).round();
                        content.text(text_x, label_top, text, FONT_SIZE, colors.text);
                    }
                }
                Row::Slider(row) => {
                    let colors = colors_of(selected && row.enabled);
                    let field = geometry.number_box(row.number_column);
                    if editing(TextField::Number(row.tag)).is_some() {
                        focused = Some(field);
                    } else {
                        text_box(&mut content, &mut texts, viewport, field, &format_number(row.value), &colors, label_top);
                    }
                    let track = geometry.slider_track(row.number_column, row.track_shift);
                    slider(&mut content, track, row.value, row.range, row.reversed, &colors, theme.background);
                }
                Row::Toggle { on } => {
                    let switch = geometry.toggle_switch();
                    let (fill, knob_color, knob_x) = if *on {
                        (colors.thumb, theme.background, switch.x + switch.w - 5.0 - 2.0 * KNOB_RADIUS)
                    } else {
                        (theme.background, colors.toggle, switch.x + 5.0)
                    };
                    let border = if *on { colors.thumb } else { colors.toggle };
                    content.ops.push(DrawOp::Quad {
                        rect: switch,
                        color: fill,
                        radius: Corners::all(TOGGLE_SWITCH.1 / 2.0),
                        border: Some((1.0, border)),
                    });
                    let knob = Rect::new(knob_x, row_top + 5.0, 2.0 * KNOB_RADIUS, 2.0 * KNOB_RADIUS);
                    content.ops.push(DrawOp::Quad { rect: knob, color: knob_color, radius: Corners::all(KNOB_RADIUS), border: None });
                    let text_x = switch.x + switch.w + TOGGLE_CONTENT_GAP;
                    let text_color = if selected { theme.foreground } else { colors.toggle };
                    let text = strings.get(if *on { "button.on" } else { "button.off" });
                    content.text(text_x, label_top, text, FONT_SIZE, text_color);
                }
                Row::CheckBox { checked, .. } => {
                    let check = geometry.check_box();
                    if *checked {
                        content.ops.push(DrawOp::Quad { rect: check, color: colors.thumb, radius: Corners::all(3.0), border: None });
                        let (x, y) = (check.x, check.y);
                        let points = vec![(x + 5.0, y + 10.0), (x + 8.5, y + 13.5), (x + 15.0, y + 6.5)];
                        content.ops.push(DrawOp::Polyline { points, width: 1.2, color: theme.background });
                    } else {
                        let border = Some((1.0, colors.toggle));
                        content.ops.push(DrawOp::Quad { rect: check, color: theme.background, radius: Corners::all(3.0), border });
                    }
                }
            }
        }
    }
    let content_bottom = match (expanders.last(), tops.last()) {
        (Some(last), Some(top)) => top + shown_height(last, state.view.collapsed[EXPANDER_COUNT - 1]),
        _ => viewport.y,
    };
    let content_height = content_bottom - (viewport.y - state.view.scroll);
    scroll_indicator(&mut content, viewport, content_height, state.view.scroll, colors.scroll_indicator);
    list.layers.push(panel);
    list.layers.push(content);
    list.layers.extend(texts);
    if let (Some(rect), Some((edit, preedit))) = (focused, state.edit) {
        if let Some(clip) = intersect(rect, viewport) {
            let mut layer = Layer::clipped(clip);
            let fill = if theme.is_dark_mode { rgb(0x000000) } else { theme.background };
            layer.ops.push(DrawOp::Quad { rect, color: fill, radius: Corners::default(), border: Some((FOCUS_BORDER, state.focus_accent)) });
            list.layers.push(layer);
        }
        if let Some(clip) = intersect(text_area(rect), viewport) {
            let mut layer = Layer::clipped(clip);
            focused_text(&mut layer, rect, edit, preedit, theme, measure);
            list.layers.push(layer);
        }
    }
}

/// Where a text box shows its text: inside its padding, which clips it.
fn text_area(rect: Rect) -> Rect {
    Rect::new(rect.x + TEXT_INSET_X, rect.y, rect.w - 2.0 * TEXT_INSET_X, rect.h)
}

fn intersect(a: Rect, b: Rect) -> Option<Rect> {
    let (x0, y0) = (a.x.max(b.x), a.y.max(b.y));
    let (x1, y1) = ((a.x + a.w).min(b.x + b.w), (a.y + a.h).min(b.y + b.h));
    (x1 > x0 && y1 > y0).then(|| Rect::new(x0, y0, x1 - x0, y1 - y0))
}

fn utf16_to_byte(text: &str, offset_utf16: usize) -> usize {
    let mut counted = 0;
    for (index, c) in text.char_indices() {
        if counted >= offset_utf16 {
            return index;
        }
        counted += c.len_utf16();
    }
    text.len()
}

/// The caret's byte offset and the selected byte range of a text box.
fn caret_and_selection(text: &TextBox) -> (usize, (usize, usize)) {
    let selection = text.selection_utf16();
    let start = utf16_to_byte(&text.text, selection.range.start);
    let end = utf16_to_byte(&text.text, selection.range.end);
    let caret = if selection.reversed { start } else { end };
    (caret, (start, end))
}

/// The text of Fluent's focused TextBox, whose box is a 2 px accent border around
/// `TextControlBackgroundFocused` (black in the dark theme): scrolled to the caret, the
/// selection on the system accent in white, and the input method's composition underlined at
/// the caret.
fn focused_text(layer: &mut Layer, rect: Rect, edit: &PanelEdit, preedit: Option<&str>, theme: &Theme, measure: &dyn Fn(&str, f32) -> f32) {
    let text = &edit.text.text;
    let (caret, (start, end)) = caret_and_selection(&edit.text);
    let x = rect.x + TEXT_INSET_X - edit.scroll_to_caret(text_area(rect).w, preedit, measure);
    let top = rect.y + ((rect.h - line_height(FONT_SIZE)) / 2.0).round();
    let line = |x: f32, width: f32| Rect::new(x, top, width, line_height(FONT_SIZE).ceil());
    match preedit {
        Some(preedit) => {
            let before = &text[..caret];
            let before_width = measure(before, FONT_SIZE);
            let preedit_width = measure(preedit, FONT_SIZE);
            layer.text(x, top, before.to_string(), FONT_SIZE, theme.foreground);
            layer.text(x + before_width, top, preedit.to_string(), FONT_SIZE, theme.foreground);
            layer.rect(Rect::new(x + before_width, top + line_height(FONT_SIZE) - UNDERLINE_RISE, preedit_width, 1.0), theme.foreground);
            layer.text(x + before_width + preedit_width, top, text[caret..].to_string(), FONT_SIZE, theme.foreground);
            layer.rect(line(x + before_width + preedit_width, 1.0), theme.foreground);
        }
        None => {
            layer.text(x, top, text.clone(), FONT_SIZE, theme.foreground);
            if start != end {
                let selection_x = x + measure(&text[..start], FONT_SIZE);
                layer.rect(line(selection_x, measure(&text[start..end], FONT_SIZE)), theme.system_accent);
                layer.text(selection_x, top, text[start..end].to_string(), FONT_SIZE, crate::theme::white());
            } else {
                layer.rect(line(x + measure(&text[..caret], FONT_SIZE), 1.0), theme.foreground);
            }
        }
    }
}

/// Where the input method puts its candidate window: at the caret of the focused text box.
pub fn caret_bounds(area: Rect, values: &NoteValues, view: &PanelView, edit: &PanelEdit, preedit: Option<&str>, measure: &dyn Fn(&str, f32) -> f32) -> Option<Rect> {
    let rect = text_field_rect(area, values, view, edit.field)?;
    let (caret, _) = caret_and_selection(&edit.text);
    let scroll = edit.scroll_x.get();
    let x = rect.x + TEXT_INSET_X - scroll + measure(&edit.text.text[..caret], FONT_SIZE) + preedit.map_or(0.0, |p| measure(p, FONT_SIZE));
    let top = rect.y + ((rect.h - line_height(FONT_SIZE)) / 2.0).round();
    Some(Rect::new(x, top, 1.0, line_height(FONT_SIZE).ceil()))
}

fn text_field_rect(area: Rect, values: &NoteValues, view: &PanelView, field: TextField) -> Option<Rect> {
    let mut found = None;
    for_each_row(area, values, view, |row, geometry| {
        let rect = match row {
            Row::TextBox { field: f, .. } if *f == field => geometry.filled(),
            Row::Slider(row) if TextField::Number(row.tag) == field => geometry.number_box(row.number_column),
            _ => return,
        };
        found = Some(rect);
    });
    found
}

fn viewport(area: Rect) -> Rect {
    Rect::new(area.x, area.y + SCROLL_TOP, area.w, area.h - SCROLL_TOP)
}

fn shown_height(expander: &Expander, collapsed: bool) -> f32 {
    if collapsed {
        HEADER_HEIGHT
    } else {
        HEADER_HEIGHT + expander.content_height
    }
}

/// The expanders' tops, scrolled with the viewport.
fn expander_tops(viewport: Rect, expanders: &[Expander], view: &PanelView) -> Vec<f32> {
    let mut top = viewport.y - view.scroll;
    expanders
        .iter()
        .zip(view.collapsed)
        .map(|(expander, collapsed)| {
            let this_top = top;
            top += shown_height(expander, collapsed) + EXPANDER_GAP;
            this_top
        })
        .collect()
}

/// Calls `visit` with each row of the expanded expanders and where it lies.
fn for_each_row(area: Rect, values: &NoteValues, view: &PanelView, mut visit: impl FnMut(&Row, &RowGeometry)) {
    let viewport = viewport(area);
    let inner_left = area.x + CONTENT_PADDING_X;
    let inner_right = area.x + area.w - EXPANDER_RIGHT_MARGIN - CONTENT_PADDING_X;
    let expanders = expanders(values);
    let tops = expander_tops(viewport, &expanders, view);
    for (index, (expander, top)) in expanders.iter().zip(tops).enumerate() {
        if view.collapsed[index] {
            continue;
        }
        for (offset, row) in &expander.rows {
            visit(row, &RowGeometry { inner_left, inner_right, row_top: top + HEADER_HEIGHT + offset });
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct SliderHit {
    pub tag: SliderTag,
    pub track: Rect,
    pub range: (f64, f64),
    pub reversed: bool,
}

impl SliderHit {
    /// The value at a pointer x, snapped to the slider's ticks: the thumb centre follows the
    /// pointer between the track ends.
    pub fn value_at(&self, x: f32) -> f64 {
        let travel = self.track.w - SLIDER_THUMB.0;
        let mut fraction = ((x - self.track.x - SLIDER_THUMB.0 / 2.0) / travel).clamp(0.0, 1.0) as f64;
        if self.reversed {
            fraction = 1.0 - fraction;
        }
        let value = self.range.0 + fraction * (self.range.1 - self.range.0);
        let tick = self.tag.tick();
        ((value / tick).round() * tick * 10.0).round() / 10.0
    }
}

#[derive(Clone, Copy, Debug)]
pub enum PanelHit {
    /// The header of the expander at this index, which expands or collapses it.
    Header(usize),
    /// `enabled`: the auto vibrato length is disabled while the long note check box is off.
    Slider { slider: SliderHit, enabled: bool },
    /// The text box and its bounds.
    Text { field: TextField, rect: Rect, enabled: bool },
    Phonemizer(Rect),
    Combo(ComboKind, Rect),
    Save(PresetKind),
    Remove(PresetKind),
    VibratoToggle,
    AutoVibratoCheck,
}

pub fn hit_test(area: Rect, values: &NoteValues, view: &PanelView, x: f32, y: f32, measure: &dyn Fn(&str, f32) -> f32) -> Option<PanelHit> {
    let viewport = viewport(area);
    if !viewport.contains(x, y) {
        return None;
    }
    let expanders = expanders(values);
    let tops = expander_tops(viewport, &expanders, view);
    let header = tops.iter().position(|&top| Rect::new(area.x, top, area.w - EXPANDER_RIGHT_MARGIN, HEADER_HEIGHT).contains(x, y));
    if let Some(index) = header {
        return Some(PanelHit::Header(index));
    }
    let mut hit = None;
    for_each_row(area, values, view, |row, geometry| {
        if hit.is_some() {
            return;
        }
        hit = match row {
            Row::TextBox { field, .. } => {
                let rect = geometry.filled();
                rect.contains(x, y).then_some(PanelHit::Text { field: *field, rect, enabled: true })
            }
            Row::Button { .. } => {
                let rect = geometry.filled();
                rect.contains(x, y).then_some(PanelHit::Phonemizer(rect))
            }
            Row::ComboBox { combo, text, min_width, .. } => {
                // Only the expressions' combo boxes, whose items are not string resources, fit their text.
                let text = match text {
                    Some(Label::Text(text)) => text.as_str(),
                    _ => "",
                };
                let rect = geometry.combo(*min_width, text, measure);
                rect.contains(x, y).then_some(PanelHit::Combo(*combo, rect))
            }
            Row::SaveRemove(kind) => {
                let [save, remove] = geometry.save_remove();
                if save.contains(x, y) {
                    Some(PanelHit::Save(*kind))
                } else {
                    remove.contains(x, y).then_some(PanelHit::Remove(*kind))
                }
            }
            Row::Slider(row) => {
                let field = geometry.number_box(row.number_column);
                let track = geometry.slider_track(row.number_column, row.track_shift);
                if field.contains(x, y) {
                    Some(PanelHit::Text { field: TextField::Number(row.tag), rect: field, enabled: row.enabled })
                } else {
                    let slider = SliderHit { tag: row.tag, track, range: row.range, reversed: row.reversed };
                    track.contains(x, y).then_some(PanelHit::Slider { slider, enabled: row.enabled })
                }
            }
            Row::Toggle { .. } => geometry.toggle_switch().contains(x, y).then_some(PanelHit::VibratoToggle),
            Row::CheckBox { .. } => geometry.check_box().contains(x, y).then_some(PanelHit::AutoVibratoCheck),
        };
    });
    hit
}

/// The open drop-down of a panel combo box, below it, or above it where the panel ends.
#[derive(Clone, Copy, Debug)]
pub struct ComboDropDown {
    pub combo: ComboKind,
    pub rect: Rect,
    pub hovered: Option<usize>,
    /// The item with the keyboard focus: the selected one when it opens.
    pub focused: Option<usize>,
    scroll: f32,
}

impl ComboDropDown {
    pub fn new(
        combo: ComboKind,
        combo_rect: Rect,
        items: &[String],
        selected: Option<usize>,
        bottom_limit: f32,
        measure: &dyn Fn(&str, f32) -> f32,
    ) -> Self {
        let widest = items.iter().map(|item| measure(item, FONT_SIZE)).fold(0.0, f32::max);
        let width = combo_rect.w.max((widest + DROP_DOWN_ITEM_PADDING.0 * 2.0 + 2.0).ceil());
        let content = items.len() as f32 * DROP_DOWN_ITEM_HEIGHT + 2.0 * DROP_DOWN_CONTENT_MARGIN + 2.0;
        let height = content.min(DROP_DOWN_MAX_HEIGHT);
        let below = combo_rect.y + combo_rect.h;
        let top = if below + height > bottom_limit { (combo_rect.y - height).max(0.0) } else { below };
        let mut dropdown = ComboDropDown { combo, rect: Rect::new(combo_rect.x, top, width, height), hovered: None, focused: selected, scroll: 0.0 };
        if let Some(index) = selected {
            dropdown.scroll_into_view(items.len(), index);
        }
        dropdown
    }

    /// Up (`step` -1) or Down (1) moves the focus to the item beside, stopping at the ends;
    /// with no item focused either focuses the first.
    pub fn move_focus(&mut self, count: usize, step: isize) {
        if count == 0 {
            return;
        }
        let index = match self.focused {
            Some(focused) => focused.saturating_add_signed(step).min(count - 1),
            None => 0,
        };
        self.focused = Some(index);
        self.scroll_into_view(count, index);
    }

    fn scroll_into_view(&mut self, count: usize, index: usize) {
        let item = self.item_rect(index);
        let (top, bottom) = (self.rect.y + 1.0, self.rect.y + self.rect.h - 1.0);
        if item.y < top {
            self.scroll_by(count, item.y - top);
        } else if item.y + item.h > bottom {
            self.scroll_by(count, item.y + item.h - bottom);
        }
    }

    fn item_rect(&self, index: usize) -> Rect {
        let y = self.rect.y + 1.0 + DROP_DOWN_CONTENT_MARGIN + index as f32 * DROP_DOWN_ITEM_HEIGHT - self.scroll;
        Rect::new(self.rect.x + 1.0, y, self.rect.w - 2.0, DROP_DOWN_ITEM_HEIGHT)
    }

    pub fn item_at(&self, count: usize, x: f32, y: f32) -> Option<usize> {
        if !self.rect.contains(x, y) {
            return None;
        }
        (0..count).find(|&index| self.item_rect(index).contains(x, y))
    }

    pub fn scroll_by(&mut self, count: usize, delta: f32) {
        let content = count as f32 * DROP_DOWN_ITEM_HEIGHT + 2.0 * DROP_DOWN_CONTENT_MARGIN + 2.0;
        self.scroll = (self.scroll + delta).clamp(0.0, (content - self.rect.h).max(0.0));
    }

    /// Fluent's `ComboBoxDropDownBackground` and border, as measured on the original, with the
    /// selected item on `SelectedTrackAccentLightBrushSemi`.
    #[allow(clippy::too_many_arguments)]
    pub fn paint(&self, list: &mut DrawList, items: &[String], selected: Option<usize>, selected_background: Rgba, theme: &Theme) {
        let gray = |v: f32| Rgba { r: v / 255.0, g: v / 255.0, b: v / 255.0, a: 1.0 };
        let (background, border) = if theme.is_dark_mode { (gray(43.0), gray(14.0)) } else { (gray(255.0), gray(196.0)) };
        let mut layer = Layer::clipped(self.rect);
        layer.rect(self.rect, background);
        for (index, item) in items.iter().enumerate() {
            let rect = self.item_rect(index);
            if selected == Some(index) {
                layer.rect(rect, selected_background);
            } else if self.hovered == Some(index) {
                layer.rect(rect, theme.background_pointer_over);
            }
            let (padding_x, padding_top) = DROP_DOWN_ITEM_PADDING;
            let text_top = rect.y + padding_top + ((rect.h - padding_top - line_height(FONT_SIZE)) / 2.0).round();
            layer.text(rect.x + padding_x, text_top, item.clone(), FONT_SIZE, theme.foreground);
        }
        let transparent = Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.0 };
        layer.bordered(self.rect, transparent, 0.0, 1.0, border);
        list.layers.push(layer);
    }
}

fn note_ids(selection: &[&UNote]) -> Vec<openutau_core::ustx::NoteId> {
    selection.iter().map(|n| n.id).collect()
}

/// `SetNoteParams` for a slider value: the commands for the selected notes, first note first.
/// `auto_vibrato_min_length` is [`NoteValues::auto_vibrato_min_length`].
pub fn slider_commands(
    project: &UProject,
    part: &UVoicePart,
    selection: &[&UNote],
    tag: SliderTag,
    value: f64,
    presets: &NotePresets,
    auto_vibrato_min_length: Option<f64>,
) -> Vec<Box<dyn UCommand>> {
    let part_id = part.id;
    let mut commands: Vec<Box<dyn UCommand>> = vec![];
    match tag {
        SliderTag::Tuning => {
            let tuning = vec![value as i32; selection.len()];
            commands.push(Box::new(ChangeNoteTuningCommand::new(project, part_id, note_ids(selection), tuning)));
        }
        SliderTag::PortamentoLength => {
            let length = value as f32;
            for note in selection {
                let data = &note.pitch.data;
                let Some(first) = data.first().filter(|_| data.len() >= 2) else {
                    continue;
                };
                let old_length = data[data.len() - 1].x - first.x;
                if old_length <= 0.0 {
                    continue;
                }
                let scale = length / old_length;
                for (index, point) in data.iter().enumerate().skip(1) {
                    let delta_x = first.x + (point.x - first.x) * scale - point.x;
                    if delta_x != 0.0 {
                        commands.push(Box::new(PitchPointCommand::move_point(part_id, note.id, index, delta_x, 0.0)));
                    }
                }
            }
        }
        SliderTag::PortamentoStart => {
            let old_start = selection
                .first()
                .and_then(|n| n.pitch.data.first())
                .map_or(presets.default_portamento.portamento_start as f32, |p| p.x);
            let delta_x = value as f32 - old_start;
            if delta_x != 0.0 {
                for note in selection {
                    for index in 0..note.pitch.data.len() {
                        commands.push(Box::new(PitchPointCommand::move_point(part_id, note.id, index, delta_x, 0.0)));
                    }
                }
            }
        }
        SliderTag::Vibrato(VibratoField::Length) => {
            for (i, note) in selection.iter().enumerate() {
                let too_short = auto_vibrato_min_length.is_some_and(|min| (note.duration as f64) < min);
                if i > 0 && too_short {
                    if note.vibrato.length() != 0.0 {
                        commands.push(Box::new(VibratoFieldCommand::new(project, part_id, note.id, VibratoField::Length, 0.0)));
                    }
                } else {
                    commands.push(Box::new(VibratoFieldCommand::new(project, part_id, note.id, VibratoField::Length, value as f32)));
                }
            }
        }
        SliderTag::Vibrato(field) => {
            for note in selection {
                commands.push(Box::new(VibratoFieldCommand::new(project, part_id, note.id, field, value as f32)));
            }
        }
        SliderTag::AutoVibratoLength | SliderTag::Exp(_) => {}
    }
    commands
}

/// `SetNumericalExpressionsChanges` and `SetOptionalExpressionsChanges`: `None` resets the
/// expression of the selected notes, as does the default value, the custom one for a
/// numerical expression.
pub fn exp_commands(project: &UProject, part: &UVoicePart, selection: &[&UNote], abbr: &str, value: Option<f32>) -> Vec<Box<dyn UCommand>> {
    let Some(track) = project.tracks.get(part.track_no) else {
        return vec![];
    };
    let default = track.try_get_exp_descriptor(&project.expressions, abbr).map(|d| match d.kind {
        UExpressionType::Options => d.default_value,
        _ => d.custom_default_value(),
    });
    let value = value.filter(|v| Some(*v) != default);
    vec![Box::new(SetNoteExpressionCommand::same(project, part.id, note_ids(selection), abbr, value))]
}

/// `OnTextBoxLostFocus`: `SetNoteParams` with the changed text of a text box.
pub fn text_commands(
    project: &UProject,
    part: &UVoicePart,
    selection: &[&UNote],
    values: &NoteValues,
    field: TextField,
    text: &str,
    presets: &NotePresets,
) -> Vec<Box<dyn UCommand>> {
    match field {
        TextField::Lyric if text.is_empty() => vec![],
        TextField::Lyric => {
            let lyrics = vec![text.to_string(); selection.len()];
            vec![Box::new(ChangeNoteLyricCommand::new(project, part.id, note_ids(selection), lyrics))]
        }
        TextField::Tone => tone_commands(project, part, selection, text),
        TextField::Number(SliderTag::Exp(index)) => match values.expressions.get(index) {
            // `SetNumericalExpressions`: text that is not a number resets the expression.
            Some(exp) => exp_commands(project, part, selection, &exp.abbr, text.trim().parse::<f32>().ok()),
            None => vec![],
        },
        TextField::Number(tag) => {
            let value = tag.parse(text, presets);
            slider_commands(project, part, selection, tag, value, presets, values.auto_vibrato_min_length())
        }
    }
}

/// `SetNoteParams("Tone")`: "+2" or "-1" moves the notes by semitones, a tone name like "C4"
/// moves each to it; anything else changes nothing.
fn tone_commands(project: &UProject, part: &UVoicePart, selection: &[&UNote], text: &str) -> Vec<Box<dyn UCommand>> {
    if text.is_empty() {
        return vec![];
    }
    if text.starts_with(['+', '-']) {
        if let Ok(delta) = text.trim().parse::<i32>() {
            if delta != 0 {
                return vec![Box::new(MoveNoteCommand::new(project, part.id, note_ids(selection), 0, delta))];
            }
        }
    }
    let tone = music_math::name_to_tone(text);
    if tone < 0 {
        return vec![];
    }
    selection
        .iter()
        .map(|note| Box::new(MoveNoteCommand::new(project, part.id, vec![note.id], 0, tone - note.tone)) as Box<dyn UCommand>)
        .collect()
}

/// `SelectPhonemizerCommand`: the selected notes whose override differs get the phonemizer of
/// this name, or none for "Default".
pub fn phonemizer_commands(project: &UProject, part: &UVoicePart, selection: &[&UNote], name: Option<String>) -> Vec<Box<dyn UCommand>> {
    let name = name.filter(|n| !n.is_empty());
    selection
        .iter()
        .filter(|note| note.phonemizer_override != name)
        .map(|note| Box::new(ChangeNotePhonemizerCommand::new(project, part.id, note.id, name.clone())) as Box<dyn UCommand>)
        .collect()
}

/// `CreatePitchFromPreset`: the preset's own points, or a two point curve of its start and
/// length in the default shape.
fn pitch_from_preset(preset: &PortamentoPreset, presets: &NotePresets) -> UPitch {
    let mut pitch = UPitch::default();
    if preset.pitch_points.len() >= 2 {
        for point in &preset.pitch_points {
            pitch.add_point(PitchPoint::from(*point));
        }
    } else {
        let shape = presets.default_pitch_shape();
        let start = preset.portamento_start as f32;
        pitch.add_point(PitchPoint::new(start, 0.0, shape));
        pitch.add_point(PitchPoint::new(start + preset.portamento_length as f32, 0.0, shape));
    }
    pitch
}

/// Choosing a combo box item: the portamento preset's curve, the vibrato preset's values
/// clamped to the sliders, the pitch shape, or an options expression. Returns the undo group's
/// name with the commands.
pub fn combo_commands(
    project: &UProject,
    part: &UVoicePart,
    selection: &[&UNote],
    values: &NoteValues,
    combo: ComboKind,
    item: usize,
    presets: &NotePresets,
) -> Option<(&'static str, Vec<Box<dyn UCommand>>)> {
    match combo {
        ComboKind::Preset(PresetKind::Portamento) => {
            let preset = presets.portamento_presets.get(item)?;
            let command = SetPitchPointsCommand::new(project, part.id, note_ids(selection), pitch_from_preset(preset, presets));
            Some(("command.pitch.editpoint", vec![Box::new(command)]))
        }
        ComboKind::Preset(PresetKind::Vibrato) => {
            let preset = presets.vibrato_presets.get(item)?;
            let fields = [
                (VibratoField::Length, preset.vibrato_length, (0.0, 100.0)),
                (VibratoField::Period, preset.vibrato_period, (5.0, 500.0)),
                (VibratoField::Depth, preset.vibrato_depth, (5.0, 200.0)),
                (VibratoField::FadeIn, preset.vibrato_in, (0.0, 100.0)),
                (VibratoField::FadeOut, preset.vibrato_out, (0.0, 100.0)),
                (VibratoField::Shift, preset.vibrato_shift, (0.0, 100.0)),
                (VibratoField::Drift, preset.vibrato_drift, (-100.0, 100.0)),
                // The original clamps the volume link to 0..100 here.
                (VibratoField::VolumeLink, preset.vibrato_vol_link, (0.0, 100.0)),
            ];
            let auto_vibrato = values.auto_vibrato_min_length();
            let commands = fields
                .into_iter()
                .flat_map(|(field, value, (min, max))| {
                    slider_commands(project, part, selection, SliderTag::Vibrato(field), value.clamp(min, max) as f64, presets, auto_vibrato)
                })
                .collect();
            Some(("command.vibrato.edit", commands))
        }
        ComboKind::PitchShape => {
            let shape = PitchPoint::from(PitchPointJson { x: 0.0, y: 0.0, shape: item as i32 }).shape;
            Some(("command.pitch.editpoint", vec![Box::new(SetPitchPointShapeCommand::new(project, part.id, note_ids(selection), shape))]))
        }
        ComboKind::ExpOptions(index) => {
            let exp = values.expressions.get(index)?;
            Some(("command.exp.edit", exp_commands(project, part, selection, &exp.abbr, Some(item as f32))))
        }
    }
}

/// `SavePortamentoPreset`: the first note's curve when it has more than two points, else the
/// panel's length and start.
pub fn portamento_preset_to_save(name: &str, first_note: Option<&UNote>, values: &NoteValues) -> PortamentoPreset {
    match first_note.filter(|note| note.pitch.data.len() > 2) {
        Some(note) => PortamentoPreset::from_points(name, &note.pitch.data),
        None => PortamentoPreset::new(name, values.portamento_length as i32, values.portamento_start as i32),
    }
}

/// `SaveVibratoPreset`: the panel's vibrato values.
pub fn vibrato_preset_to_save(name: &str, values: &NoteValues) -> openutau_core::util::note_presets::VibratoPreset {
    openutau_core::util::note_presets::VibratoPreset::new(
        name,
        values.vibrato_length as f32,
        values.vibrato_period as f32,
        values.vibrato_depth as f32,
        values.vibrato_in as f32,
        values.vibrato_out as f32,
        values.vibrato_shift as f32,
        values.vibrato_drift as f32,
        values.vibrato_vol_link as f32,
    )
}

/// `SetVibratoEnable`: the toggle turns the vibrato off, or back on at the default length.
pub fn vibrato_toggle_commands(
    project: &UProject,
    part: &UVoicePart,
    selection: &[&UNote],
    presets: &NotePresets,
    auto_vibrato_min_length: Option<f64>,
) -> Vec<Box<dyn UCommand>> {
    let Some(first) = selection.first() else {
        return vec![];
    };
    let was_enabled = first.vibrato.length() != 0.0;
    let default_length = presets.default_vibrato.vibrato_length;
    let mut commands: Vec<Box<dyn UCommand>> = vec![];
    for (i, note) in selection.iter().enumerate() {
        let too_short = auto_vibrato_min_length.is_some_and(|min| (note.duration as f64) < min);
        let length = if was_enabled || (i > 0 && too_short) { 0.0 } else { default_length };
        if note.vibrato.length() != length {
            commands.push(Box::new(VibratoFieldCommand::new(project, part.id, note.id, VibratoField::Length, length)));
        }
    }
    commands
}

/// Avalonia's `PlacementMode.Left`: the menu's right edge at the button's left, centred on the
/// button, within the window.
pub fn phonemizer_menu_origin(button: Rect, menu_width: f32, menu_height: f32, window_height: f32) -> (f32, f32) {
    let x = (button.x - menu_width).max(0.0);
    let centred = button.y + button.h / 2.0 - menu_height / 2.0;
    let y = centred.min(window_height - menu_height).max(0.0);
    (x, y)
}

fn stroke_rect(layer: &mut Layer, rect: Rect, color: Rgba) {
    layer.ops.push(DrawOp::Quad { rect, color: gpui::rgba(0), radius: Corners::default(), border: Some((1.0, color)) });
}

fn filled_box(layer: &mut Layer, rect: Rect, fill: Rgba, border: Rgba) {
    layer.ops.push(DrawOp::Quad { rect, color: fill, radius: Corners::default(), border: Some((1.0, border)) });
}

/// The box goes on `layer`, its text on a layer of `texts` that clips it to the box's padding
/// and the panel's `viewport`.
#[allow(clippy::too_many_arguments)]
fn text_box(layer: &mut Layer, texts: &mut Vec<Layer>, viewport: Rect, rect: Rect, value: &str, colors: &Colors, text_top: f32) {
    filled_box(layer, rect, colors.box_fill, colors.box_border);
    let Some(clip) = intersect(text_area(rect), viewport).filter(|_| !value.is_empty()) else {
        return;
    };
    let mut text = Layer::clipped(clip);
    text.text(rect.x + TEXT_INSET_X, text_top, value.to_string(), FONT_SIZE, colors.text);
    texts.push(text);
}

/// The `fader` Slider: a 2 px track through the row middle, and a thumb with a 2 px border of
/// the background that cuts the track either side.
fn slider(layer: &mut Layer, track: Rect, value: f64, range: (f64, f64), reversed: bool, colors: &Colors, background: Rgba) {
    let middle = track.y + track.h / 2.0;
    let span = range.1 - range.0;
    let mut fraction = if span > 0.0 { ((value - range.0) / span).clamp(0.0, 1.0) as f32 } else { 0.0 };
    if reversed {
        fraction = 1.0 - fraction;
    }
    let thumb_x = (track.x + fraction * (track.w - SLIDER_THUMB.0)).round();
    let thumb_center = thumb_x + SLIDER_THUMB.0 / 2.0;
    // A reversed slider fills from the right end.
    let (filled_from, filled_to) = if reversed { (thumb_center, track.x + track.w) } else { (track.x, thumb_center) };
    layer.rect(Rect::new(track.x, middle - 1.0, track.w, 2.0), colors.track);
    layer.rect(Rect::new(filled_from, middle - 1.0, filled_to - filled_from, 2.0), colors.track_filled);
    let thumb = Rect::new(thumb_x, middle - SLIDER_THUMB.1 / 2.0, SLIDER_THUMB.0, SLIDER_THUMB.1);
    layer.rect(thumb, background);
    let inset_x = (SLIDER_THUMB.0 - SLIDER_THUMB_FILL.0) / 2.0;
    let inset_y = (SLIDER_THUMB.1 - SLIDER_THUMB_FILL.1) / 2.0;
    layer.rect(Rect::new(thumb.x + inset_x, thumb.y + inset_y, SLIDER_THUMB_FILL.0, SLIDER_THUMB_FILL.1), colors.thumb);
}

fn scroll_indicator(layer: &mut Layer, viewport: Rect, content_height: f32, scroll: f32, color: Rgba) {
    if content_height <= viewport.h {
        return;
    }
    let (width, inset) = SCROLL_INDICATOR;
    let track = viewport.h - 2.0 * inset;
    let length = (track * viewport.h / content_height).round();
    let offset = ((track - length) * scroll / (content_height - viewport.h)).round();
    let x = viewport.x + viewport.w - EXPANDER_RIGHT_MARGIN;
    layer.rect(Rect::new(x, viewport.y + inset + offset, width, length), color);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 650 px window's panel: 571 px of viewport under the title.
    const AREA: Rect = Rect { x: 800.0, y: 30.0, w: 400.0, h: 619.0 };

    fn values() -> NoteValues {
        NoteValues::defaults(&NotePresets::default())
    }

    fn measure(text: &str, _: f32) -> f32 {
        text.chars().count() as f32 * 6.0
    }

    #[test]
    fn the_wheel_scrolls_no_further_than_the_end_of_the_expanders() {
        let mut view = PanelView::default();

        view.scroll_by(AREA, &values(), 10_000.0);

        assert_eq!(view.scroll, 134.0 + 162.0 + 360.0 + 32.0 + 3.0 * EXPANDER_GAP - 571.0);
    }

    #[test]
    fn collapsing_an_expander_pulls_the_scroll_back_inside_the_shorter_content() {
        let mut view = PanelView::default();
        view.scroll_by(AREA, &values(), 10_000.0);

        view.toggle(AREA, &values(), 2);

        assert!(view.collapsed[2]);
        assert_eq!(view.scroll, 0.0);
    }

    #[test]
    fn a_right_press_resets_the_tuning_to_zero_and_the_vibrato_to_the_default_preset() {
        let presets = NotePresets::default();

        assert_eq!(SliderTag::Tuning.reset_value(&presets), 0.0);
        assert_eq!(SliderTag::Vibrato(VibratoField::Depth).reset_value(&presets), presets.default_vibrato.vibrato_depth as f64);
    }

    #[test]
    fn typed_tuning_outside_its_range_or_not_whole_becomes_zero() {
        let presets = NotePresets::default();

        assert_eq!(SliderTag::Tuning.parse(" 42 ", &presets), 42.0);
        assert_eq!(SliderTag::Tuning.parse("101", &presets), 0.0);
        assert_eq!(SliderTag::Tuning.parse("1.5", &presets), 0.0);
    }

    #[test]
    fn typed_vibrato_outside_its_range_becomes_the_default_but_the_portamento_is_kept() {
        let presets = NotePresets::default();

        assert_eq!(SliderTag::Vibrato(VibratoField::Period).parse("1", &presets), 175.0);
        assert_eq!(SliderTag::PortamentoStart.parse("-500", &presets), -500.0);
    }

    #[test]
    fn the_number_box_shows_a_float_as_csharp_formats_it() {
        let mut values = values();
        values.vibrato_depth = 0.1f32 as f64;

        assert_eq!(values.field_text(TextField::Number(SliderTag::Vibrato(VibratoField::Depth))), "0.1");
        assert_eq!(values.field_text(TextField::Number(SliderTag::PortamentoStart)), "-40");
    }

    #[test]
    fn a_press_on_the_lyric_box_hits_its_text_field() {
        let view = PanelView::default();
        let lyric_top = AREA.y + SCROLL_TOP + HEADER_HEIGHT + 4.0;

        let hit = hit_test(AREA, &values(), &view, AREA.x + 200.0, lyric_top + 5.0, &measure);

        assert!(matches!(hit, Some(PanelHit::Text { field: TextField::Lyric, .. })));
    }

    #[test]
    fn each_expression_adds_a_row_to_the_expressions_expander() {
        let mut values = values();
        values.expressions = vec![
            ExpValue { abbr: "vel".into(), name: "velocity".into(), control: ExpControl::Numerical { min: 0.0, max: 200.0, value: 100.0 }, has_value: false },
            ExpValue { abbr: "clr".into(), name: "voice color".into(), control: ExpControl::Options { options: vec!["a".into()], selected: 0 }, has_value: true },
        ];

        let expander = expressions_expander(&values);

        assert_eq!(expander.rows.len(), 2);
        assert_eq!(expander.content_height, 4.0 + 24.0 + 28.0 + 5.0);
    }

    #[test]
    fn the_phonemizer_menu_opens_left_of_the_button_centred_on_it() {
        let button = Rect::new(948.0, 140.0, 247.0, 20.0);

        assert_eq!(phonemizer_menu_origin(button, 200.0, 100.0, 650.0), (748.0, 100.0));
    }

    #[test]
    fn a_double_click_selects_the_word_and_the_whitespace_after_it() {
        let text = "ab cd-e";

        assert_eq!(word_at(text, 1), (0, 3));
        assert_eq!(word_at(text, 3), (3, 5));
        assert_eq!(word_at(text, 5), (5, 6));
        assert_eq!(word_at(text, 7), (6, 7));
    }

    #[test]
    fn a_double_click_on_a_word_of_multibyte_letters_selects_whole_characters() {
        assert_eq!(word_at("あい う", 3), (0, 7));
    }

    #[test]
    fn typing_past_the_right_edge_scrolls_the_text_to_keep_the_caret_in_view() {
        let mut edit = PanelEdit::new(TextField::Lyric, "abcdefghij".into());
        edit.text.move_caret(10, false);

        let scroll = edit.scroll_to_caret(30.0, None, &measure);
        edit.text.move_caret(0, false);
        let back = edit.scroll_to_caret(30.0, None, &measure);

        assert_eq!(scroll, 31.0);
        assert_eq!(back, 0.0);
    }

    #[test]
    fn a_click_on_a_scrolled_box_places_the_caret_under_the_pointer() {
        let mut edit = PanelEdit::new(TextField::Lyric, "abcdefghij".into());
        edit.text.move_caret(10, false);
        edit.scroll_to_caret(30.0, None, &measure);

        edit.click(TEXT_INSET_X + 1.0, 1, &measure);

        assert_eq!(edit.text.caret(), 5);
    }

    #[test]
    fn the_arrow_keys_move_the_drop_down_focus_and_stop_at_the_ends() {
        let items: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        let mut dropdown = ComboDropDown::new(ComboKind::PitchShape, Rect::new(0.0, 0.0, 100.0, 20.0), &items, None, 600.0, &measure);

        dropdown.move_focus(3, -1);
        assert_eq!(dropdown.focused, Some(0));
        dropdown.move_focus(3, -1);
        assert_eq!(dropdown.focused, Some(0));
        dropdown.move_focus(3, 1);
        dropdown.move_focus(3, 1);
        dropdown.move_focus(3, 1);
        assert_eq!(dropdown.focused, Some(2));
    }
}
