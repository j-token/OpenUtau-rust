//! The Fluent `TextBox` as Styles.axaml restyles it: 20 px tall, padding 4,1, a 1 px border
//! that turns into the 2 px accent border while focused. A multiline box fills its parent and
//! wraps its lines.
//!
//! Editing keys arrive as key events. Typed characters and input method composition arrive
//! through the window's input handler, which the dialog owning the box registers.

use std::ops::Range;

use gpui::{div, point, prelude::*, px, size, Bounds, ClipboardItem, Div, KeyDownEvent, Pixels, UTF16Selection, Window};

use super::widgets::{label, text_width, Look, CONTROL_HEIGHT};

const PADDING_X: f32 = 4.0;
const PADDING_Y: f32 = 1.0;
const BORDER: f32 = 1.0;
const FOCUS_BORDER: f32 = 2.0;
const CARET_INSET_Y: f32 = 3.0;
const FONT_SIZE: f32 = 12.0;

#[derive(Default)]
pub struct TextBox {
    pub text: String,
    /// Byte offsets of the caret and of the other end of the selection.
    caret: usize,
    anchor: usize,
    /// Byte range of the text an input method is still composing.
    marked: Option<Range<usize>>,
    pub focused: bool,
    /// `PlaceholderText`, shown while the box is empty.
    pub placeholder: String,
    /// `AcceptsReturn` with `TextWrapping="Wrap"`: Shift+Enter and pasted text break lines.
    pub multiline: bool,
    /// The top of a `Padding` the XAML sets on the box, like the 3 of `Padding="4,3"`;
    /// `None` keeps the 1 of the app style.
    pub padding_top: Option<f32>,
    /// `TextAlignment="Right"` on a single line box this wide.
    pub right_aligned_width: Option<f32>,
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextBoxKey {
    Edited,
    Moved,
    Ignored,
}

impl TextBox {
    pub fn new(text: &str) -> Self {
        TextBox { text: text.to_string(), ..Default::default() }
    }

    pub fn with_placeholder(placeholder: &str) -> Self {
        TextBox { placeholder: placeholder.to_string(), ..Default::default() }
    }

    pub fn multiline(text: &str) -> Self {
        TextBox { text: text.to_string(), multiline: true, ..Default::default() }
    }

    /// Typed or pasted text as the box keeps it: line breaks become `\n` in a multiline box and
    /// are dropped from a single line one, with the other control characters.
    fn accepted(&self, text: &str) -> String {
        let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
        normalized.chars().filter(|&c| !c.is_control() || (self.multiline && c == '\n')).collect()
    }

    fn single_line_text_left(&self, window: &Window, look: &Look) -> f32 {
        let left = BORDER + PADDING_X;
        match self.right_aligned_width {
            Some(width) => width - left - text_width(window, &self.text, FONT_SIZE, look.family),
            None => left,
        }
    }

    fn text_top(&self) -> f32 {
        BORDER + self.padding_top.unwrap_or(PADDING_Y)
    }

    pub fn select_all(&mut self) {
        self.anchor = 0;
        self.caret = self.text.len();
    }

    pub fn selection(&self) -> (usize, usize) {
        (self.caret.min(self.anchor), self.caret.max(self.anchor))
    }

    pub fn caret(&self) -> usize {
        self.caret
    }

    pub fn marked(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn replace_selection(&mut self, inserted: &str) {
        let (start, end) = self.selection();
        self.text.replace_range(start..end, inserted);
        self.caret = start + inserted.len();
        self.anchor = self.caret;
        self.marked = None;
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.text[..offset].char_indices().next_back().map_or(0, |(i, _)| i)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.text[offset..].chars().next().map_or(offset, |c| offset + c.len_utf8())
    }

    pub fn move_caret(&mut self, to: usize, extend: bool) {
        self.caret = to;
        if !extend {
            self.anchor = to;
        }
    }

    pub fn key(&mut self, event: &KeyDownEvent, cx: &mut gpui::App) -> TextBoxKey {
        self.focused = true;
        let keystroke = &event.keystroke;
        let m = keystroke.modifiers;
        let shift = m.shift;
        let (start, end) = self.selection();
        match keystroke.key.as_str() {
            "a" if m.control => {
                self.select_all();
                TextBoxKey::Moved
            }
            "c" if m.control => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text[start..end].to_string()));
                TextBoxKey::Ignored
            }
            "x" if m.control => {
                cx.write_to_clipboard(ClipboardItem::new_string(self.text[start..end].to_string()));
                self.replace_selection("");
                TextBoxKey::Edited
            }
            "v" if m.control => {
                let pasted = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
                let accepted = self.accepted(&pasted);
                self.replace_selection(&accepted);
                TextBoxKey::Edited
            }
            "enter" if self.multiline && m.shift => {
                self.replace_selection("\n");
                TextBoxKey::Edited
            }
            "backspace" => {
                if start == end {
                    self.anchor = self.previous_boundary(self.caret);
                }
                self.replace_selection("");
                TextBoxKey::Edited
            }
            "delete" => {
                if start == end {
                    self.anchor = self.next_boundary(self.caret);
                }
                self.replace_selection("");
                TextBoxKey::Edited
            }
            "left" => {
                let to = if start != end && !shift { start } else { self.previous_boundary(self.caret) };
                self.move_caret(to, shift);
                TextBoxKey::Moved
            }
            "right" => {
                let to = if start != end && !shift { end } else { self.next_boundary(self.caret) };
                self.move_caret(to, shift);
                TextBoxKey::Moved
            }
            "home" => {
                self.move_caret(0, shift);
                TextBoxKey::Moved
            }
            "end" => {
                self.move_caret(self.text.len(), shift);
                TextBoxKey::Moved
            }
            _ => TextBoxKey::Ignored,
        }
    }

    /// The range an input method edits: the given UTF-16 range, else the text being
    /// composed, else the selection.
    fn input_range(&self, range_utf16: Option<Range<usize>>) -> Range<usize> {
        match (range_utf16, &self.marked) {
            (Some(range), _) => self.byte_offset(range.start)..self.byte_offset(range.end),
            (None, Some(marked)) => marked.clone(),
            (None, None) => {
                let (start, end) = self.selection();
                start..end
            }
        }
    }

    /// Typed text and the result of an input method composition.
    pub fn replace_text_in_range(&mut self, range_utf16: Option<Range<usize>>, text: &str) {
        self.focused = true;
        let range = self.input_range(range_utf16);
        let accepted = self.accepted(text);
        self.text.replace_range(range.clone(), &accepted);
        self.caret = range.start + accepted.len();
        self.anchor = self.caret;
        self.marked = None;
    }

    /// Text being composed by an input method, such as a Hangul syllable still being typed.
    pub fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        text: &str,
        selected_utf16: Option<Range<usize>>,
    ) {
        self.focused = true;
        let range = self.input_range(range_utf16);
        self.text.replace_range(range.clone(), text);
        let marked = range.start..range.start + text.len();
        let in_marked = |offset_utf16: usize| range.start + utf16_to_byte(text, offset_utf16);
        match selected_utf16 {
            Some(selected) => {
                self.anchor = in_marked(selected.start);
                self.caret = in_marked(selected.end);
            }
            None => {
                self.anchor = marked.end;
                self.caret = marked.end;
            }
        }
        self.marked = (!text.is_empty()).then_some(marked);
    }

    pub fn unmark_text(&mut self) {
        self.marked = None;
    }

    pub fn marked_range_utf16(&self) -> Option<Range<usize>> {
        self.marked.as_ref().map(|marked| self.utf16_offset(marked.start)..self.utf16_offset(marked.end))
    }

    pub fn selection_utf16(&self) -> UTF16Selection {
        let (start, end) = self.selection();
        UTF16Selection { range: self.utf16_offset(start)..self.utf16_offset(end), reversed: self.caret < self.anchor }
    }

    pub fn text_for_range_utf16(&self, range_utf16: Range<usize>, adjusted: &mut Option<Range<usize>>) -> String {
        let range = self.byte_offset(range_utf16.start)..self.byte_offset(range_utf16.end);
        *adjusted = Some(self.utf16_offset(range.start)..self.utf16_offset(range.end));
        self.text[range].to_string()
    }

    /// Where the input method puts its candidate window: under the start of `range_utf16`.
    pub fn bounds_for_range_utf16(&self, range_utf16: Range<usize>, element: Bounds<Pixels>, window: &Window, look: &Look) -> Bounds<Pixels> {
        let start = self.byte_offset(range_utf16.start);
        let x = self.single_line_text_left(window, look) + text_width(window, &self.text[..start], FONT_SIZE, look.family);
        Bounds { origin: element.origin + point(px(x), px(0.0)), size: size(px(1.0), element.size.height) }
    }

    fn byte_offset(&self, offset_utf16: usize) -> usize {
        utf16_to_byte(&self.text, offset_utf16)
    }

    fn utf16_offset(&self, offset: usize) -> usize {
        self.text[..offset].encode_utf16().count()
    }

    /// Places the caret at the character boundary nearest to `x`, relative to the box.
    pub fn click(&mut self, x: f32, window: &Window, look: &Look) {
        self.focused = true;
        let target = x - self.single_line_text_left(window, look);
        let mut best = (0, f32::MAX);
        let boundaries = self.text.char_indices().map(|(i, _)| i).chain(std::iter::once(self.text.len()));
        for offset in boundaries {
            let distance = (text_width(window, &self.text[..offset], FONT_SIZE, look.family) - target).abs();
            if distance < best.1 {
                best = (offset, distance);
            }
        }
        self.move_caret(best.0, false);
    }

    pub fn render(&self, window: &Window, look: &Look) -> Div {
        self.render_enabled(window, look, true)
    }

    /// The byte ranges of the lines a multiline box `width` wide shows: each paragraph wrapped
    /// at its line break opportunities, and within a word too long for a line.
    fn visual_lines(&self, window: &Window, look: &Look, width: f32) -> Vec<Range<usize>> {
        let max_width = width - 2.0 * (BORDER + PADDING_X);
        let fits = |s: &str| text_width(window, s.trim_end(), FONT_SIZE, look.family) <= max_width;
        let mut lines = Vec::new();
        let mut base = 0;
        for paragraph in self.text.split('\n') {
            let (mut start, mut end) = (0, 0);
            for (break_at, _) in unicode_linebreak::linebreaks(paragraph) {
                if fits(&paragraph[start..break_at]) {
                    end = break_at;
                    continue;
                }
                if end > start {
                    lines.push(base + start..base + end);
                    start = end;
                }
                if fits(&paragraph[start..break_at]) {
                    end = break_at;
                    continue;
                }
                for (offset, c) in paragraph[start..break_at].char_indices() {
                    let char_end = start + offset + c.len_utf8();
                    if !fits(&paragraph[start..char_end]) && end > start {
                        lines.push(base + start..base + end);
                        start = end;
                    }
                    end = char_end;
                }
            }
            lines.push(base + start..base + end.max(start));
            base += paragraph.len() + 1;
        }
        lines
    }

    fn line_height(&self, line: &Range<usize>) -> f32 {
        super::widgets::text_line_height(&self.text[line.clone()], FONT_SIZE)
    }

    /// Places the caret nearest to (`x`, `y`) in a multiline box `width` wide.
    pub fn click_multiline(&mut self, x: f32, y: f32, width: f32, window: &Window, look: &Look) {
        self.focused = true;
        let lines = self.visual_lines(window, look, width);
        let mut top = self.text_top();
        let mut line = lines[lines.len() - 1].clone();
        for candidate in &lines {
            top += self.line_height(candidate);
            if y < top {
                line = candidate.clone();
                break;
            }
        }
        let target = x - BORDER - PADDING_X;
        let mut best = (line.start, f32::MAX);
        let boundaries = self.text[line.clone()].char_indices().map(|(i, _)| line.start + i).chain(std::iter::once(line.end));
        for offset in boundaries {
            let distance = (text_width(window, &self.text[line.start..offset], FONT_SIZE, look.family) - target).abs();
            if distance < best.1 {
                best = (offset, distance);
            }
        }
        self.move_caret(best.0, false);
    }

    /// A multiline box filling its parent, `width` wide, with a 2 px border in `focus_color`
    /// while focused.
    pub fn render_multiline(&self, window: &Window, look: &Look, width: f32, focus_color: gpui::Rgba) -> Div {
        let theme = look.theme;
        let measure = |text: &str| text_width(window, text, FONT_SIZE, look.family);
        let (start, end) = self.selection();
        let text_left = BORDER + PADDING_X;
        let mut field = div().relative().size_full().bg(theme.background).overflow_hidden();
        let mut top = self.text_top();
        let lines = self.visual_lines(window, look, width);
        let caret_line = lines.iter().rposition(|line| line.start <= self.caret).unwrap_or(0);
        for (index, line) in lines.iter().enumerate() {
            let height = self.line_height(line);
            let (selected_start, selected_end) = (start.max(line.start), end.min(line.end));
            if self.focused && selected_start < selected_end {
                let x = text_left + measure(&self.text[line.start..selected_start]);
                let selected_width = measure(&self.text[selected_start..selected_end]);
                field = field.child(div().absolute().left(px(x)).top(px(top)).w(px(selected_width)).h(px(height)).bg(theme.system_accent));
            }
            let text = self.text[line.clone()].to_string();
            field = field.child(div().absolute().left(px(text_left)).top(px(top)).child(label(text, FONT_SIZE, theme.foreground)));
            if self.focused && start == end && index == caret_line {
                let x = (text_left + measure(&self.text[line.start..self.caret])).round();
                field = field.child(div().absolute().left(px(x)).top(px(top)).w(px(1.0)).h(px(height)).bg(theme.foreground));
            }
            top += height;
        }
        let border = div().absolute().inset_0();
        let border = if self.focused {
            border.border(px(FOCUS_BORDER)).border_color(focus_color)
        } else {
            border.border_1().border_color(look.border())
        };
        field.child(border)
    }

    /// A disabled box has the disabled background of the combo box and never shows the caret.
    pub fn render_enabled(&self, window: &Window, look: &Look, enabled: bool) -> Div {
        let theme = look.theme;
        if !enabled {
            let disabled = theme.palette.background_disabled;
            return div()
                .relative()
                .h(px(CONTROL_HEIGHT))
                .bg(disabled)
                .overflow_hidden()
                .child(
                    div()
                        .absolute()
                        .left(px(self.single_line_text_left(window, look)))
                        .top(px(self.text_top()))
                        .child(label(self.text.clone(), FONT_SIZE, theme.foreground_disabled)),
                )
                .child(div().absolute().inset_0().border_1().border_color(disabled_border(look)));
        }
        let width = |text: &str| text_width(window, text, FONT_SIZE, look.family);
        let (start, end) = self.selection();
        let text_left = self.single_line_text_left(window, look);
        let text_top = self.text_top();
        let line_top = CARET_INSET_Y + self.padding_top.map_or(0.0, |top| top - PADDING_Y);
        let line_height = CONTROL_HEIGHT - 2.0 * CARET_INSET_Y;
        let mut field = div()
            .relative()
            .h(px(CONTROL_HEIGHT))
            .bg(theme.background)
            .overflow_hidden()
            .child(div().absolute().left(px(text_left)).top(px(text_top)).child(label(self.text.clone(), FONT_SIZE, theme.foreground)));
        if self.text.is_empty() && !self.placeholder.is_empty() {
            // Measured on the original: #B3B3B3 at the darkest over white.
            let placeholder_color = crate::theme::with_opacity(theme.foreground, 0.3);
            let placeholder = label(self.placeholder.clone(), FONT_SIZE, placeholder_color);
            field = field.child(div().absolute().left(px(text_left)).top(px(text_top)).child(placeholder));
        }
        if self.focused && start != end {
            let x = text_left + width(&self.text[..start]);
            let selected = &self.text[start..end];
            field = field.child(
                div()
                    .absolute()
                    .left(px(x))
                    .top(px(line_top))
                    .w(px(width(selected)))
                    .h(px(line_height))
                    .bg(theme.system_accent),
            );
            field = field.child(div().absolute().left(px(x)).top(px(text_top)).child(label(selected.to_string(), FONT_SIZE, crate::theme::white())));
        } else if self.focused {
            let x = (text_left + width(&self.text[..self.caret])).round();
            field = field.child(div().absolute().left(px(x)).top(px(line_top)).w(px(1.0)).h(px(line_height)).bg(theme.foreground));
        }
        if let Some(marked) = &self.marked {
            let x = text_left + width(&self.text[..marked.start]);
            let underline = div()
                .absolute()
                .left(px(x))
                .top(px(line_top + line_height))
                .w(px(width(&self.text[marked.clone()])))
                .h(px(1.0))
                .bg(theme.foreground);
            field = field.child(underline);
        }
        let border = div().absolute().inset_0();
        let border = if self.focused {
            border.border(px(FOCUS_BORDER)).border_color(theme.system_accent)
        } else {
            border.border_1().border_color(look.border())
        };
        field.child(border)
    }
}

/// Fluent's `TextControlBorderBrushDisabled`, the base color at 0x33. Avalonia's stroke lands
/// half over the disabled background and half over the window, so the ref shows the mean of the
/// two blends: #B9B9B9 in the light theme.
fn disabled_border(look: &Look) -> gpui::Rgba {
    let palette = &look.theme.palette;
    blend_half_over(look.base(0.2), palette.background_disabled, palette.background)
}

fn blend_half_over(stroke: gpui::Rgba, inside_background: gpui::Rgba, outside_background: gpui::Rgba) -> gpui::Rgba {
    let over = |under: gpui::Rgba| -> [f32; 3] {
        let a = stroke.a;
        [stroke.r * a + under.r * (1.0 - a), stroke.g * a + under.g * (1.0 - a), stroke.b * a + under.b * (1.0 - a)]
    };
    let (inside, outside) = (over(inside_background), over(outside_background));
    gpui::Rgba { r: (inside[0] + outside[0]) / 2.0, g: (inside[1] + outside[1]) / 2.0, b: (inside[2] + outside[2]) / 2.0, a: 1.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_disabled_box_in_the_light_theme_has_the_ref_border() {
        let base_low = gpui::Rgba { r: 0.0, g: 0.0, b: 0.0, a: 0.2 };

        let border = blend_half_over(base_low, gpui::rgb(0xD0D0D0), gpui::rgb(0xFFFFFF));

        assert_eq!((border.r * 255.0).round() as u8, 0xB9);
        assert_eq!((border.b * 255.0).round() as u8, 0xB9);
    }

    #[test]
    fn typed_text_replaces_the_selection() {
        let mut text_box = TextBox::new("120");
        text_box.select_all();

        text_box.replace_text_in_range(None, "140");

        assert_eq!(text_box.text, "140");
        assert_eq!(text_box.selection_utf16().range, 3..3);
    }

    #[test]
    fn composed_hangul_is_replaced_by_the_committed_syllable() {
        let mut text_box = TextBox::new("가");
        text_box.move_caret(3, false);

        text_box.replace_and_mark_text_in_range(None, "ㄴ", None);
        text_box.replace_and_mark_text_in_range(None, "나", None);
        text_box.replace_text_in_range(None, "난");

        assert_eq!(text_box.text, "가난");
        assert_eq!(text_box.marked_range_utf16(), None);
        assert_eq!(text_box.selection_utf16().range, 2..2);
    }

    #[test]
    fn composition_is_marked_in_utf16_offsets() {
        let mut text_box = TextBox::new("가");
        text_box.move_caret(3, false);

        text_box.replace_and_mark_text_in_range(None, "ㄴ", None);

        assert_eq!(text_box.marked_range_utf16(), Some(1..2));
    }

    #[test]
    fn line_breaks_are_dropped_from_typed_text() {
        let mut text_box = TextBox::new("");

        text_box.replace_text_in_range(None, "1\r\n2");

        assert_eq!(text_box.text, "12");
    }
}
