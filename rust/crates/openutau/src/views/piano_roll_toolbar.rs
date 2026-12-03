//! The toolbar row of PianoRoll.axaml: the tips toggle, the tool `ListBox`, the view toggles,
//! the snap and key buttons, and the note properties toggle in the side column.

use openutau_core::util::preferences::SerializablePreferences;

use crate::piano_roll_icons::{self as glyphs, Glyph};
use crate::theme::{line_height, Theme};
use crate::views::paint::{DrawOp, Layer, Rect};

const BUTTON: f32 = 20.0;
const GROUP_GAP: f32 = 12.0;
/// The snap division and key `Button`s.
const TEXT_BUTTON_WIDTH: f32 = 40.0;
const TOP: f32 = 2.0;
const TIPS_FONT_SIZE: f32 = 12.0;
/// `FontSize="10"` of the snap division and key texts.
const BUTTON_TEXT_SIZE: f32 = 10.0;
const SUB_TOOL_ARROW_OPACITY: f32 = 0.7;
pub const TOOL_COUNT: i32 = 10;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToolbarButton {
    Tips,
    /// `ToolIndex`, the base tool of `EditTool`.
    Tool(i32),
    PitchOverwrite,
    Vibrato,
    Pitch,
    FinalPitch,
    Waveform,
    Phoneme,
    Expressions,
    PhonemizerTags,
    PlayTone,
    Snap,
    SnapDiv,
    Key,
    NoteParams,
}

impl ToolbarButton {
    /// The string key of the button's `ToolTip.Tip`; the pen tool keeps its own while it shows
    /// the pen plus glyph.
    pub fn tip_key(self) -> &'static str {
        const TOOLS: [&str; TOOL_COUNT as usize] = [
            "pianoroll.tool.selectionv2",
            "pianoroll.tool.penv2",
            "pianoroll.tool.eraser",
            "pianoroll.tool.knife",
            "pianoroll.tool.pitchpoint",
            "pianoroll.tool.drawpitch",
            "pianoroll.tool.pitchline",
            "pianoroll.tool.pitchscurve",
            "pianoroll.tool.pitchesinewave",
            "pianoroll.tool.pitchsmoothen",
        ];
        match self {
            ToolbarButton::Tips => "pianoroll.toggle.tips",
            ToolbarButton::Tool(index) => TOOLS[index.clamp(0, TOOL_COUNT - 1) as usize],
            ToolbarButton::PitchOverwrite => "pianoroll.toggle.overwritepitch",
            ToolbarButton::Vibrato => "pianoroll.toggle.vibrato",
            ToolbarButton::Pitch => "pianoroll.toggle.pitch",
            ToolbarButton::FinalPitch => "pianoroll.toggle.finalpitch",
            ToolbarButton::Waveform => "pianoroll.toggle.waveform",
            ToolbarButton::Phoneme => "pianoroll.toggle.phoneme",
            ToolbarButton::Expressions => "pianoroll.toggle.expressions",
            ToolbarButton::PhonemizerTags => "pianoroll.toggle.phonemizer",
            ToolbarButton::PlayTone => "pianoroll.toggle.tone",
            ToolbarButton::Snap => "pianoroll.toggle.snap",
            ToolbarButton::SnapDiv => "pianoroll.snapdiv",
            ToolbarButton::Key => "pianoroll.key",
            ToolbarButton::NoteParams => "pianoroll.toggle.noteparams",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct ToolbarItem {
    pub button: ToolbarButton,
    pub rect: Rect,
}

/// `left` is where the toolbar `StackPanel` starts, after the menu and its 12 px column.
/// The note properties toggle sits in row 0 of the side column with the panel shown, else row 1.
pub fn toolbar_items(left: f32, note_params_column: Rect, show_note_params: bool) -> Vec<ToolbarItem> {
    use ToolbarButton::*;
    let mut items = Vec::new();
    let mut x = left;
    let mut push = |button: ToolbarButton, width: f32, x: &mut f32| {
        items.push(ToolbarItem { button, rect: Rect::new(*x, TOP, width, BUTTON) });
        *x += width;
    };
    push(Tips, BUTTON, &mut x);
    x += GROUP_GAP;
    for index in 0..TOOL_COUNT {
        push(Tool(index), BUTTON, &mut x);
    }
    push(PitchOverwrite, BUTTON, &mut x);
    x += GROUP_GAP;
    for button in [Vibrato, Pitch, FinalPitch, Waveform, Phoneme, Expressions, PhonemizerTags] {
        push(button, BUTTON, &mut x);
    }
    x += GROUP_GAP;
    push(PlayTone, BUTTON, &mut x);
    push(Snap, BUTTON, &mut x);
    push(SnapDiv, TEXT_BUTTON_WIDTH, &mut x);
    push(Key, TEXT_BUTTON_WIDTH, &mut x);
    items.push(ToolbarItem { button: NoteParams, rect: note_params_toggle(note_params_column, show_note_params) });
    items
}

fn note_params_border(column: Rect, show_note_params: bool) -> Rect {
    let row_top = if show_note_params { 0.0 } else { column.w };
    Rect::new(column.x, row_top, column.w, column.w)
}

fn note_params_toggle(column: Rect, show_note_params: bool) -> Rect {
    let border = note_params_border(column, show_note_params);
    let inset = (border.w - BUTTON) / 2.0;
    Rect::new(border.x + inset, border.y + inset, BUTTON, BUTTON)
}

pub struct ToolbarState<'a> {
    pub prefs: &'a SerializablePreferences,
    pub is_snap_on: bool,
    pub snap_div_text: String,
    pub key_text: String,
}

impl ToolbarState<'_> {
    fn is_checked(&self, button: ToolbarButton) -> bool {
        let prefs = self.prefs;
        match button {
            ToolbarButton::Tips => prefs.show_tips,
            ToolbarButton::Tool(index) => prefs.edit_tool.base_tool == index,
            ToolbarButton::PitchOverwrite => prefs.edit_tool.overwrite_pitch,
            ToolbarButton::Vibrato => prefs.show_vibrato,
            ToolbarButton::Pitch => prefs.show_pitch,
            ToolbarButton::FinalPitch => prefs.show_final_pitch,
            ToolbarButton::Waveform => prefs.show_waveform,
            ToolbarButton::Phoneme => prefs.show_phoneme,
            ToolbarButton::Expressions => prefs.show_expressions,
            ToolbarButton::PhonemizerTags => prefs.show_phonemizer_tags,
            ToolbarButton::PlayTone => prefs.play_tone,
            ToolbarButton::Snap => self.is_snap_on,
            ToolbarButton::NoteParams => prefs.show_note_params,
            ToolbarButton::SnapDiv | ToolbarButton::Key => false,
        }
    }

    fn glyph(&self, button: ToolbarButton) -> Option<&'static Glyph> {
        const TOOLS: [&Glyph; TOOL_COUNT as usize] = [
            &glyphs::CURSOR,
            &glyphs::PEN,
            &glyphs::ERASER,
            &glyphs::KNIFE,
            &glyphs::PITCH_POINT,
            &glyphs::DRAW_PITCH,
            &glyphs::PITCH_LINE,
            &glyphs::PITCH_S_CURVE,
            &glyphs::PITCH_SINE_WAVE,
            &glyphs::PITCH_SMOOTHEN,
        ];
        Some(match button {
            ToolbarButton::Tool(1) if self.prefs.edit_tool.pen_tool_variation == 1 => &glyphs::PEN_PLUS,
            ToolbarButton::Tool(index) => TOOLS.get(index as usize)?,
            ToolbarButton::PitchOverwrite => &glyphs::PITCH_OVERWRITE,
            ToolbarButton::Vibrato => &glyphs::VIBRATO,
            ToolbarButton::Pitch => &glyphs::PITCH,
            ToolbarButton::FinalPitch => &glyphs::FINAL_PITCH,
            ToolbarButton::Waveform => &glyphs::WAVEFORM,
            ToolbarButton::Phoneme => &glyphs::PHONEME,
            ToolbarButton::Expressions => &glyphs::EXPRESSIONS,
            ToolbarButton::PhonemizerTags => &glyphs::PHONEMIZER,
            ToolbarButton::PlayTone => &glyphs::TONE,
            ToolbarButton::Snap => &glyphs::SNAP,
            ToolbarButton::NoteParams => &glyphs::NOTE_PARAMS,
            ToolbarButton::Tips | ToolbarButton::SnapDiv | ToolbarButton::Key => return None,
        })
    }
}

/// The side column's 24x24 `Border` behind the note properties toggle is painted over the end
/// of the toolbar `StackPanel`, as the later sibling in the grid; the panel to its right
/// covers the rest.
pub fn paint_toolbar(
    layer: &mut Layer,
    items: &[ToolbarItem],
    state: &ToolbarState,
    theme: &Theme,
    note_params_column: Rect,
    measure: &dyn Fn(&str, f32) -> f32,
) {
    for item in items.iter().filter(|item| item.button != ToolbarButton::NoteParams) {
        paint_item(layer, item, state, theme, measure);
    }
    layer.rect(note_params_border(note_params_column, state.prefs.show_note_params), theme.background);
    for item in items.iter().filter(|item| item.button == ToolbarButton::NoteParams) {
        paint_item(layer, item, state, theme, measure);
    }
}

fn paint_item(layer: &mut Layer, item: &ToolbarItem, state: &ToolbarState, theme: &Theme, measure: &dyn Fn(&str, f32) -> f32) {
    let rect = item.rect;
    if state.is_checked(item.button) {
        layer.rect(rect, theme.neutral_accent_semi);
    }
    let foreground = theme.foreground;
    if let Some(glyph) = state.glyph(item.button) {
        let icon = Rect::new(rect.x + 1.0, rect.y + 1.0, glyphs::SIZE, glyphs::SIZE);
        layer.ops.push(DrawOp::Svg { rect: icon, path: glyph.path(), color: foreground });
    }
    match item.button {
        ToolbarButton::Tips => {
            let x = rect.x + ((rect.w - measure("?", TIPS_FONT_SIZE)) / 2.0).round();
            let y = rect.y + ((rect.h - line_height(TIPS_FONT_SIZE)) / 2.0).round();
            layer.bold_text(x, y, "?", TIPS_FONT_SIZE, foreground);
        }
        ToolbarButton::Tool(1) => {
            // PART_SubToolArrow: a 4 px triangle at the bottom right of the 18x18 icon grid,
            // margin -1, scaled by 0.8 about its centre.
            let (right, bottom) = (rect.x + 1.0 + 18.0 + 1.0, rect.y + 1.0 + 18.0 + 1.0);
            let (cx, cy) = (right - 2.0, bottom - 2.0);
            let half = 2.0 * 0.8;
            let mut color = foreground;
            color.a *= SUB_TOOL_ARROW_OPACITY;
            layer.ops.push(DrawOp::Polygon {
                points: vec![(cx - half, cy + half), (cx + half, cy + half), (cx + half, cy - half)],
                color,
            });
        }
        ToolbarButton::SnapDiv | ToolbarButton::Key => {
            let text = if item.button == ToolbarButton::SnapDiv { &state.snap_div_text } else { &state.key_text };
            let x = rect.x + ((rect.w - measure(text, BUTTON_TEXT_SIZE)) / 2.0).round();
            let y = rect.y + ((rect.h - line_height(BUTTON_TEXT_SIZE)) / 2.0).round();
            layer.text(x, y, text.clone(), BUTTON_TEXT_SIZE, foreground);
        }
        _ => {}
    }
}

/// The click on a toolbar button, as its binding writes `Preferences.Default`.
pub fn toggle(button: ToolbarButton, prefs: &mut SerializablePreferences) {
    match button {
        ToolbarButton::Tips => prefs.show_tips = !prefs.show_tips,
        ToolbarButton::Tool(index) => prefs.edit_tool.base_tool = index,
        ToolbarButton::PitchOverwrite => prefs.edit_tool.overwrite_pitch = !prefs.edit_tool.overwrite_pitch,
        ToolbarButton::Vibrato => prefs.show_vibrato = !prefs.show_vibrato,
        ToolbarButton::Pitch => prefs.show_pitch = !prefs.show_pitch,
        ToolbarButton::FinalPitch => prefs.show_final_pitch = !prefs.show_final_pitch,
        ToolbarButton::Waveform => prefs.show_waveform = !prefs.show_waveform,
        ToolbarButton::Phoneme => prefs.show_phoneme = !prefs.show_phoneme,
        ToolbarButton::Expressions => prefs.show_expressions = !prefs.show_expressions,
        ToolbarButton::PhonemizerTags => prefs.show_phonemizer_tags = !prefs.show_phonemizer_tags,
        ToolbarButton::PlayTone => prefs.play_tone = !prefs.play_tone,
        ToolbarButton::NoteParams => prefs.show_note_params = !prefs.show_note_params,
        ToolbarButton::Snap | ToolbarButton::SnapDiv | ToolbarButton::Key => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toolbar_groups_are_twelve_pixels_apart() {
        let items = toolbar_items(311.0, Rect::new(776.0, 0.0, 24.0, 24.0), true);

        let x_of = |button| items.iter().find(|item| item.button == button).unwrap().rect.x;
        assert_eq!(x_of(ToolbarButton::Tool(0)), 343.0);
        assert_eq!(x_of(ToolbarButton::PitchOverwrite), 543.0);
        assert_eq!(x_of(ToolbarButton::Vibrato), 575.0);
        assert_eq!(x_of(ToolbarButton::PlayTone), 727.0);
        assert_eq!(x_of(ToolbarButton::SnapDiv), 767.0);
        assert_eq!(x_of(ToolbarButton::NoteParams), 778.0);
    }
}
