//! The Fluent `DataGrid` with the Styles.axaml sizes: 12 px text, 20 px minimum header and
//! cell height, `Auto` columns as wide as their widest text plus the cell padding, and the
//! `BackgroundColorPointerOver` header row of Brushes.axaml.

use gpui::{div, prelude::*, px, Div, Rgba, SharedString, Window};

use super::widgets::{row_label, text_width, Look, FONT_SIZE};

/// The header row with the line under it, as measured on the original.
pub const HEADER_HEIGHT: f32 = 20.0;
pub const DEFAULT_ROW_HEIGHT: f32 = 20.0;
const CELL_PADDING_X: f32 = 12.0;
const HEADER_PADDING_LEFT: f32 = 12.0;
/// The header keeps a column for the sort icon even when the column is not sorted.
const SORT_ICON_MIN_WIDTH: f32 = 32.0;
const SEPARATOR_WIDTH: f32 = 1.0;
/// Rows measured for `Auto` widths. The original only measures the rows it has realized,
/// which are the visible ones until the grid scrolls.
const MEASURED_ROWS: usize = 60;

/// The foreground blended into the background: the grid lines of the original are opaque, the
/// same gray over the header and over the rows.
fn opaque_base(look: &Look, amount: f32) -> Rgba {
    let (background, foreground) = (look.theme.background, look.theme.foreground);
    let mix = |b: f32, f: f32| b + (f - b) * amount;
    Rgba { r: mix(background.r, foreground.r), g: mix(background.g, foreground.g), b: mix(background.b, foreground.b), a: 1.0 }
}

/// The border the dialogs give their grids, #B0B0B0 in the light theme.
pub fn border_color(look: &Look) -> Rgba {
    opaque_base(look, 0.31)
}

/// The column and header lines, #CACACA in the light theme.
fn grid_lines(look: &Look) -> Rgba {
    opaque_base(look, 0.21)
}

/// The width of each `Auto` column: its header or its widest measured cell.
pub fn auto_widths(window: &Window, look: &Look, headers: &[&str], rows: &[Vec<String>]) -> Vec<f32> {
    headers
        .iter()
        .enumerate()
        .map(|(column, header)| {
            let header_width =
                HEADER_PADDING_LEFT + text_width(window, header, FONT_SIZE, look.family) + SORT_ICON_MIN_WIDTH + SEPARATOR_WIDTH;
            let cell_width = rows
                .iter()
                .take(MEASURED_ROWS)
                .filter_map(|row| row.get(column))
                .map(|text| 2.0 * CELL_PADDING_X + text_width(window, text, FONT_SIZE, look.family))
                .fold(0.0, f32::max);
            header_width.max(cell_width).ceil()
        })
        .collect()
}

/// `*` columns sharing `total`, each ending on the whole pixel its exact share rounds to, as
/// the layout rounding of the original places them.
pub fn star_widths(total: f32, count: usize) -> Vec<f32> {
    let boundary = |index: usize| (total * index as f32 / count as f32).round();
    (0..count).map(|index| boundary(index + 1) - boundary(index)).collect()
}

pub fn header_row(headers: &[&str], widths: &[f32], look: &Look) -> Div {
    header_row_with_separators(headers, widths, look, |_| true)
}

/// The header of a grid whose `*` columns fill it. The original shows no separator after the
/// last column, as no filler column follows it, and none after the first either: the
/// EditSubbanks grid of the original, its only all-`*` grid, draws only the middle ones.
pub fn star_header_row(headers: &[&str], widths: &[f32], look: &Look) -> Div {
    let last = headers.len().saturating_sub(1);
    header_row_with_separators(headers, widths, look, |column| column != 0 && column != last)
}

fn header_row_with_separators(headers: &[&str], widths: &[f32], look: &Look, separator_visible: impl Fn(usize) -> bool) -> Div {
    let theme = look.theme;
    let height = HEADER_HEIGHT - SEPARATOR_WIDTH;
    let mut row = div().flex_none().flex().h(px(height)).bg(theme.palette.background_pointer_over);
    for (column, (header, width)) in headers.iter().zip(widths).enumerate() {
        let separator_color = if separator_visible(column) { grid_lines(look) } else { theme.palette.background_pointer_over };
        let cell = div()
            .flex_none()
            .w(px(*width))
            .h_full()
            .flex()
            .pl(px(HEADER_PADDING_LEFT))
            .overflow_hidden()
            .child(div().flex_1().child(row_label(SharedString::from(header.to_string()), FONT_SIZE, theme.foreground, height)))
            .child(div().flex_none().w(px(SEPARATOR_WIDTH)).h_full().bg(separator_color));
        row = row.child(cell);
    }
    row
}

/// The line between the headers and the rows.
pub fn header_separator(look: &Look) -> Div {
    div().flex_none().h(px(1.0)).bg(grid_lines(look))
}

pub fn cells(texts: Vec<String>, widths: &[f32], height: f32, look: &Look) -> Div {
    let mut row = div().flex().h(px(height));
    for (text, width) in texts.into_iter().zip(widths) {
        row = row.child(cell(text, *width, height, look));
    }
    row
}

pub fn cell(text: String, width: f32, height: f32, look: &Look) -> Div {
    div()
        .flex_none()
        .w(px(width))
        .h(px(height))
        .px(px(CELL_PADDING_X))
        .overflow_hidden()
        .child(row_label(text, FONT_SIZE, look.theme.foreground, height))
}

/// The focus rectangle of the grid's current cell while it is not being edited.
pub const CURRENT_CELL_BORDER: f32 = 2.0;

pub fn current_cell_border(look: &Look) -> Div {
    div().absolute().inset_0().border(px(CURRENT_CELL_BORDER)).border_color(look.theme.foreground)
}

/// `DataGridRowSelectedBackground`: the accent at 0.4, or 0.6 while the grid has focus.
pub fn selected_background(look: &Look, focused: bool) -> Rgba {
    crate::theme::with_opacity(look.theme.system_accent, if focused { 0.6 } else { 0.4 })
}

/// The selected row under the pointer, measured on the original's oto grid.
pub fn selected_hover_background(look: &Look) -> Rgba {
    crate::theme::with_opacity(look.theme.system_accent, 0.8)
}

pub fn hover_background(look: &Look) -> Rgba {
    look.base(0.1)
}
