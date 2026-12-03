//! `MessageBox`: the app-wide error and info box. It sizes to its content, at least 300x150,
//! with the text centred above a 50 px row of buttons. URLs in the text become links, and
//! `show_error` adds the details in an expander and a Copy button.

use gpui::{div, prelude::*, px, App, ClipboardItem, Context, FocusHandle, Rgba, SharedString, Window, WindowHandle};

use super::widgets::{button, label, line_height_label, text_line_height, text_width, Look};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const MIN_WIDTH: f32 = 300.0;
const MIN_HEIGHT: f32 = 150.0;
const MAX_HEIGHT: f32 = 700.0;
const TEXT_MARGIN: f32 = 20.0;
const TEXT_MAX_WIDTH: f32 = 560.0;
const LINE_HEIGHT: f32 = 22.0;
const LINK_HEIGHT: f32 = 20.0;
const BUTTON_ROW_HEIGHT: f32 = 50.0;
const BUTTON_MARGIN_X: f32 = 15.0;
const BUTTON_MIN_WIDTH: f32 = 80.0;
const BUTTON_PADDING_X: f32 = 4.0;
const EXPANDER_MARGIN_TOP: f32 = 20.0;
/// The Fluent `Expander` as measured on the original: a 32 px header with a 1 px border, its
/// text 9 px from the left edge and centred in the header, and the 14x7 chevron at 528,12; the
/// content's border leaves out the top and pads the text 4 px. Offsets are from the header's
/// outer corner.
const EXPANDER_HEADER_HEIGHT: f32 = 32.0;
const EXPANDER_BORDER: f32 = 1.0;
const EXPANDER_HEADER_TEXT_LEFT: f32 = 9.0;
const EXPANDER_CHEVRON: (f32, f32, f32, f32) = (528.0, 12.0, 14.0, 7.0);
const EXPANDER_CONTENT_PADDING: f32 = 4.0;
const DETAILS_WRAP_WIDTH: f32 = TEXT_MAX_WIDTH - 2.0 * (EXPANDER_BORDER + EXPANDER_CONTENT_PADDING);
const FONT_SIZE: f32 = 12.0;

/// The expander's height below the text, with or without its content.
fn expander_height(details_height: f32, expanded: bool) -> f32 {
    let content = if expanded { details_height + 2.0 * EXPANDER_CONTENT_PADDING + EXPANDER_BORDER } else { 0.0 };
    EXPANDER_MARGIN_TOP + EXPANDER_HEADER_HEIGHT + content
}

/// The height of the `ScrollViewer`'s content: the text with its margin and the button row.
fn content_height(text_height: f32, details_height: Option<f32>, expanded: bool) -> f32 {
    let expander = details_height.map_or(0.0, |height| expander_height(height, expanded));
    text_height + expander + 2.0 * TEXT_MARGIN + BUTTON_ROW_HEIGHT
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageBoxButtons {
    Ok,
    OkCancel,
    YesNo,
    YesNoCancel,
    OkCopy,
    /// `ShowModal`: a progress box the caller closes.
    None,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MessageBoxResult {
    Ok,
    Cancel,
    Yes,
    No,
}

pub type OnResult = Box<dyn FnOnce(MessageBoxResult, &mut App)>;

#[derive(Clone, Debug, PartialEq)]
enum Segment {
    Text(String),
    Link(String),
}

/// `SetTextWithLink`: the text split around `http(s)://` runs, which end at a space, a line
/// break, a parenthesis or a `|` as the original's character class does.
fn split_links(text: &str) -> Vec<Segment> {
    let mut segments = Vec::new();
    let mut rest = text;
    while let Some(start) = find_link_start(rest) {
        let link_len = rest[start..]
            .find(|c: char| matches!(c, '(' | ')' | '\r' | '\n' | '|' | ' '))
            .unwrap_or(rest.len() - start);
        segments.push(Segment::Text(rest[..start].to_string()));
        segments.push(Segment::Link(rest[start..start + link_len].trim().to_string()));
        rest = &rest[start + link_len..];
    }
    if !rest.is_empty() {
        segments.push(Segment::Text(rest.to_string()));
    }
    segments
}

fn find_link_start(text: &str) -> Option<usize> {
    let lower = text.to_ascii_lowercase();
    let http = lower.find("http://");
    let https = lower.find("https://");
    match (http, https) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
    .filter(|&start| {
        let after = &text[start..];
        let scheme_len = if after.to_ascii_lowercase().starts_with("https") { 8 } else { 7 };
        after[scheme_len..].chars().next().is_some_and(|c| !matches!(c, '(' | ')' | '\r' | '\n' | '|' | ' '))
    })
}

/// Greedy wrap at `max_width`, as `TextWrapping="Wrap"` does: lines break at the Unicode line
/// break opportunities, such as after a space or a hyphen and before a backslash after a
/// colon, and pieces wider than the line break between characters.
pub(super) fn wrap(window: &Window, text: &str, family: &str, max_width: f32) -> Vec<String> {
    wrap_sized(window, text, family, FONT_SIZE, max_width)
}

/// [`wrap`] for text of `size`.
pub(super) fn wrap_sized(window: &Window, text: &str, family: &str, size: f32, max_width: f32) -> Vec<String> {
    let measure = |s: &str| text_width(window, s.trim_end(), size, family);
    let mut lines = Vec::new();
    for paragraph in text.split('\n') {
        let paragraph = paragraph.trim_end_matches('\r');
        let mut line = String::new();
        let mut start = 0;
        for (end, _) in unicode_linebreak::linebreaks(paragraph) {
            let piece = &paragraph[start..end];
            start = end;
            let candidate = format!("{line}{piece}");
            if measure(&candidate) <= max_width {
                line = candidate;
                continue;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            if measure(piece) <= max_width {
                line = piece.to_string();
                continue;
            }
            for c in piece.chars() {
                let candidate = format!("{line}{c}");
                if measure(&candidate) > max_width && !line.is_empty() {
                    lines.push(std::mem::take(&mut line));
                }
                line.push(c);
            }
        }
        lines.push(line);
    }
    lines
}

enum Block {
    Lines(Vec<String>),
    Link(String),
    /// The plain `Text` block of `ShowModal`, without the 22 px `LineHeight` of the panel.
    PlainLines(Vec<String>),
}

struct Content {
    blocks: Vec<Block>,
    width: f32,
    height: f32,
}

fn layout(window: &Window, text: &str, family: &str, max_width: f32) -> Content {
    let mut blocks = Vec::new();
    let (mut width, mut height) = (0.0f32, 0.0f32);
    for segment in split_links(text) {
        match segment {
            Segment::Text(text) if !text.is_empty() => {
                let lines = wrap(window, &text, family, max_width);
                for line in &lines {
                    width = width.max(text_width(window, line.trim_end(), FONT_SIZE, family).ceil());
                }
                height += lines.len() as f32 * LINE_HEIGHT;
                blocks.push(Block::Lines(lines));
            }
            Segment::Text(_) => {}
            Segment::Link(url) => {
                width = width.max(text_width(window, &url, FONT_SIZE, family).ceil().min(max_width));
                height += LINK_HEIGHT;
                blocks.push(Block::Link(url));
            }
        }
    }
    Content { blocks, width, height }
}

fn layout_plain(window: &Window, text: &str, family: &str) -> Content {
    let lines = wrap(window, text, family, TEXT_MAX_WIDTH);
    let width = lines.iter().map(|line| text_width(window, line.trim_end(), FONT_SIZE, family).ceil()).fold(0.0, f32::max);
    let height = lines.iter().map(|line| text_line_height(line, FONT_SIZE)).sum();
    Content { blocks: vec![Block::PlainLines(lines)], width, height }
}

/// The window size of a box without buttons and details: the text with its margin over the
/// empty button row, at least the minimum size.
fn plain_size(content: &Content) -> (f32, f32) {
    let width = (content.width + 2.0 * TEXT_MARGIN).max(MIN_WIDTH);
    let height = content_height(content.height, None, false).clamp(MIN_HEIGHT, MAX_HEIGHT);
    (width, height)
}

fn button_captions(look: &Look, buttons: MessageBoxButtons) -> Vec<(&'static str, Option<MessageBoxResult>)> {
    use MessageBoxButtons as B;
    use MessageBoxResult as R;
    let mut captions = Vec::new();
    if matches!(buttons, B::Ok | B::OkCancel | B::OkCopy) {
        captions.push((look.get("button.ok"), Some(R::Ok)));
    }
    if matches!(buttons, B::YesNo | B::YesNoCancel) {
        captions.push((look.get("button.yes"), Some(R::Yes)));
        captions.push((look.get("button.no"), Some(R::No)));
    }
    if matches!(buttons, B::OkCancel | B::YesNoCancel) {
        captions.push((look.get("button.cancel"), Some(R::Cancel)));
    }
    if buttons == B::OkCopy {
        captions.push((look.get("dialogs.messagebox.copy"), None));
    }
    captions
}

/// The result when the box is closed without a button: the last default button's.
fn default_result(buttons: MessageBoxButtons) -> MessageBoxResult {
    match buttons {
        MessageBoxButtons::Ok | MessageBoxButtons::OkCopy => MessageBoxResult::Ok,
        MessageBoxButtons::YesNo => MessageBoxResult::No,
        MessageBoxButtons::OkCancel | MessageBoxButtons::YesNoCancel | MessageBoxButtons::None => MessageBoxResult::Cancel,
    }
}

pub struct MessageBox {
    look: Look,
    text: String,
    content: Content,
    details: Option<(String, Content)>,
    details_expanded: bool,
    buttons: MessageBoxButtons,
    focus: FocusHandle,
    scroll: gpui::ScrollHandle,
    on_result: Option<OnResult>,
}

/// `MessageBox.Show`. `parent` measures the text, so the box opens at its final size.
pub fn show(
    parent: &Window,
    cx: &mut App,
    look: Look,
    text: &str,
    title: &str,
    buttons: MessageBoxButtons,
    details: Option<&str>,
    on_result: OnResult,
) {
    let content = layout(parent, text, look.family, TEXT_MAX_WIDTH);
    let details = details.map(|details| (details.to_string(), layout(parent, details, look.family, DETAILS_WRAP_WIDTH)));
    let captions = button_captions(&look, buttons);
    let buttons_width: f32 = captions
        .iter()
        .map(|(caption, _)| {
            let width = text_width(parent, caption, FONT_SIZE, look.family) + 2.0 * BUTTON_PADDING_X;
            width.ceil().max(BUTTON_MIN_WIDTH) + 2.0 * BUTTON_MARGIN_X
        })
        .sum();
    let panel_width = if details.is_some() { TEXT_MAX_WIDTH } else { content.width };
    let width = (panel_width + 2.0 * TEXT_MARGIN).max(buttons_width).max(MIN_WIDTH);
    let details_height = details.as_ref().map(|(_, details)| details.height);
    let height = content_height(content.height, details_height, true).clamp(MIN_HEIGHT, MAX_HEIGHT);
    let text = text.to_string();
    let options = DialogOptions { title, size: (width, height), resizable: false, placement: Placement::CenterScreen };
    let handle = super::open_dialog(parent, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        MessageBox {
            look,
            text,
            content,
            details,
            details_expanded: true,
            buttons,
            focus,
            scroll: gpui::ScrollHandle::new(),
            on_result: Some(on_result),
        }
    });
    if let Some(handle) = handle {
        let _ = handle.update(cx, |_, window, cx| {
            let entity = cx.entity().downgrade();
            super::on_closing(window, cx, move |_, cx| {
                let _ = entity.update(cx, |this, cx| this.report(None, cx));
            });
        });
    }
}

/// `MessageBox.ShowError`: the error's message, or `message` when given, with the error
/// chain as details.
pub fn show_error(parent: &Window, cx: &mut App, look: Look, error: &anyhow::Error, message: &str) {
    let text = if message.is_empty() { error.to_string() } else { message.to_string() };
    let details = format!("{error}\n\n{error:?}\n\n{}\n", crate::state::app_version());
    let title = look.get("errors.caption");
    show(parent, cx, look, &text, title, MessageBoxButtons::OkCopy, Some(&details), Box::new(|_, _| {}));
}

/// `MessageBox.ShowModal`: `text` with no buttons, until the caller closes it with [`close`].
/// `on_closed` runs when the user closes it instead.
pub fn show_modal(parent: &Window, cx: &mut App, look: Look, text: &str, title: &str, on_closed: Box<dyn FnOnce(&mut App)>) -> Option<WindowHandle<MessageBox>> {
    let content = layout_plain(parent, text, look.family);
    let options = DialogOptions { title, size: plain_size(&content), resizable: false, placement: Placement::CenterScreen };
    let text = text.to_string();
    let handle = super::open_dialog(parent, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        MessageBox {
            look,
            text,
            content,
            details: None,
            details_expanded: false,
            buttons: MessageBoxButtons::None,
            focus,
            scroll: gpui::ScrollHandle::new(),
            on_result: Some(Box::new(move |_, cx| on_closed(cx))),
        }
    })?;
    let _ = handle.update(cx, |_, window, cx| {
        let entity = cx.entity().downgrade();
        super::on_closing(window, cx, move |_, cx| {
            let _ = entity.update(cx, |this, cx| this.report(None, cx));
        });
    });
    Some(handle)
}

/// `SetText` of a box from [`show_modal`], which resizes to the new text as `SizeToContent` does.
pub fn set_text(handle: &WindowHandle<MessageBox>, text: &str, cx: &mut App) {
    let _ = handle.update(cx, |this, window, cx| {
        this.text = text.to_string();
        this.content = layout_plain(window, text, this.look.family);
        let (width, height) = plain_size(&this.content);
        window.resize(gpui::size(px(width), px(height)));
        cx.notify();
    });
}

/// `Close` of a box from [`show_modal`], without running its `on_closed`.
pub fn close(handle: &WindowHandle<MessageBox>, cx: &mut App) {
    let _ = handle.update(cx, |this, window, _| {
        this.on_result = None;
        super::close(window);
    });
}

impl MessageBox {
    fn report(&mut self, result: Option<MessageBoxResult>, cx: &mut App) {
        if let Some(on_result) = self.on_result.take() {
            on_result(result.unwrap_or(default_result(self.buttons)), cx);
        }
    }

    fn on_button(&mut self, result: Option<MessageBoxResult>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(result) = result else {
            let details = self.details.as_ref().map_or("", |(details, _)| details.as_str());
            cx.write_to_clipboard(ClipboardItem::new_string(format!("{}\n{details}", self.text)));
            return;
        };
        super::modal::release_owner(super::modal::native_handle(window));
        self.report(Some(result), cx);
        window.remove_window();
    }

    fn render_blocks(content: &Content, look: &Look) -> Vec<gpui::AnyElement> {
        let theme = look.theme;
        let link_color: Rgba = gpui::rgb(0x0000FF);
        content
            .blocks
            .iter()
            .enumerate()
            .map(|(index, block)| match block {
                Block::Lines(lines) => div()
                    .flex()
                    .flex_col()
                    .children(lines.iter().map(|line| {
                        div().h(px(LINE_HEIGHT)).child(line_height_label(line.clone(), FONT_SIZE, theme.foreground, LINE_HEIGHT))
                    }))
                    .into_any_element(),
                Block::PlainLines(lines) => div()
                    .flex()
                    .flex_col()
                    .children(lines.iter().map(|line| label(line.clone(), FONT_SIZE, theme.foreground)))
                    .into_any_element(),
                Block::Link(url) => {
                    let url_to_open = url.clone();
                    div()
                        .id(("link", index))
                        .h(px(LINK_HEIGHT))
                        .flex()
                        .items_center()
                        .cursor_pointer()
                        .child(label(SharedString::from(url.clone()), FONT_SIZE, link_color).underline())
                        .on_click(move |_, _, cx| cx.open_url(&url_to_open))
                        .into_any_element()
                }
            })
            .collect()
    }
}

impl MessageBox {
    /// The `Expander` with the details: a bordered header with the chevron, then the
    /// content in a border open at the top.
    fn render_expander(&self, details: &Content, cx: &mut Context<Self>) -> gpui::Div {
        let look = self.look;
        let theme = look.theme;
        let border = look.button_background();
        let expanded = self.details_expanded;
        let (chevron_left, chevron_top, chevron_width, chevron_height) = EXPANDER_CHEVRON;
        let (top, bottom) = (0.5, chevron_height - 0.5);
        let (left, right) = (0.5, chevron_width - 0.5);
        let chevron_points = if expanded {
            vec![(left, bottom), (chevron_width / 2.0, top), (right, bottom)]
        } else {
            vec![(left, top), (chevron_width / 2.0, bottom), (right, top)]
        };
        let header_text = look.get("errors.details");
        let text_top = super::widgets::centered(EXPANDER_HEADER_HEIGHT, text_line_height(header_text, FONT_SIZE));
        let header = div()
            .id("details-header")
            .relative()
            .w(px(TEXT_MAX_WIDTH))
            .h(px(EXPANDER_HEADER_HEIGHT))
            .border(px(EXPANDER_BORDER))
            .border_color(border)
            .child(div().absolute().left(px(EXPANDER_HEADER_TEXT_LEFT - EXPANDER_BORDER)).top(px(text_top - EXPANDER_BORDER)).child(label(header_text, FONT_SIZE, theme.foreground)))
            .child(
                div()
                    .absolute()
                    .left(px(chevron_left - EXPANDER_BORDER))
                    .top(px(chevron_top - EXPANDER_BORDER))
                    .w(px(chevron_width))
                    .h(px(chevron_height))
                    .child(super::widgets::stroke(chevron_points, 1.0, theme.foreground)),
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.details_expanded = !this.details_expanded;
                cx.notify();
            }));
        let mut expander = div().mt(px(EXPANDER_MARGIN_TOP)).flex().flex_col().child(header);
        if expanded {
            let content = div()
                .w(px(TEXT_MAX_WIDTH))
                .border_l(px(EXPANDER_BORDER))
                .border_r(px(EXPANDER_BORDER))
                .border_b(px(EXPANDER_BORDER))
                .border_color(border)
                .p(px(EXPANDER_CONTENT_PADDING))
                .flex()
                .flex_col()
                .children(Self::render_blocks(details, &look));
            expander = expander.child(content);
        }
        expander
    }
}

impl Render for MessageBox {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let mut panel = div().flex().flex_col().children(Self::render_blocks(&self.content, &look));
        if let Some((_, details)) = &self.details {
            panel = panel.child(self.render_expander(details, cx));
        }
        let details_height = self.details.as_ref().map(|(_, details)| details.height);
        let viewport_height = f32::from(window.viewport_size().height);
        let height = content_height(self.content.height, details_height, self.details_expanded).max(viewport_height);
        let captions = button_captions(&look, self.buttons);
        let button_widths: Vec<f32> = captions
            .iter()
            .map(|(caption, _)| (text_width(window, caption, FONT_SIZE, look.family) + 2.0 * BUTTON_PADDING_X).ceil().max(BUTTON_MIN_WIDTH))
            .collect();
        let row_width: f32 = button_widths.iter().map(|width| width + 2.0 * BUTTON_MARGIN_X).sum();
        // Centred as Avalonia rounds the arranged position, half pixels to even.
        let row_left = ((f32::from(window.viewport_size().width) - row_width) / 2.0).round_ties_even().max(0.0);
        let buttons = div().h(px(BUTTON_ROW_HEIGHT)).flex_none().flex().pl(px(row_left)).items_center().children(
            captions.into_iter().zip(button_widths).enumerate().map(|(index, ((caption, result), width))| {
                let on_click = cx.listener(move |this, _, window, cx| this.on_button(result, window, cx));
                button(format!("message-box-button-{index}"), caption, true, &look, Box::new(on_click))
                    .w(px(width))
                    .mx(px(BUTTON_MARGIN_X))
            }),
        );
        let scrolled = div()
            .id("message-box-scroll")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(
                div()
                    .h(px(height))
                    .flex()
                    .flex_col()
                    .child(div().flex_1().flex().items_center().justify_center().p(px(TEXT_MARGIN)).child(panel))
                    .child(buttons),
            );
        div()
            .id("message-box")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .child(scrolled)
            .child(super::widgets::scroll_indicator(self.scroll.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_without_urls_is_one_segment() {
        let segments = split_links("Please save first.");

        assert_eq!(segments, vec![Segment::Text("Please save first.".into())]);
    }

    #[test]
    fn urls_become_links_between_text() {
        let segments = split_links("See https://example.com/a?b=1 for details");

        assert_eq!(
            segments,
            vec![
                Segment::Text("See ".into()),
                Segment::Link("https://example.com/a?b=1".into()),
                Segment::Text(" for details".into()),
            ]
        );
    }

    #[test]
    fn url_ends_at_line_break_and_parenthesis() {
        let segments = split_links("(http://a.b)\nnext");

        assert_eq!(
            segments,
            vec![Segment::Text("(".into()), Segment::Link("http://a.b".into()), Segment::Text(")\nnext".into())]
        );
    }

    #[test]
    fn closing_without_a_button_returns_the_default_result() {
        assert_eq!(default_result(MessageBoxButtons::YesNo), MessageBoxResult::No);
        assert_eq!(default_result(MessageBoxButtons::YesNoCancel), MessageBoxResult::Cancel);
        assert_eq!(default_result(MessageBoxButtons::OkCopy), MessageBoxResult::Ok);
    }
}
