//! `SingerFlyout`, the singer picker of a track header's singer button: a search box, singer
//! type chips, a grid of singer tiles in columns that scrolls sideways, and a footer of tools.
//!
//! The original is a popup window that may grow to the screen's edge; here it is drawn in the
//! main window and grows to the window's edge instead.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui::{
    canvas, div, fill, img, point, prelude::*, px, size, AnyElement, Bounds, Context, ImageSource, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, RenderImage, ScrollWheelEvent, Window,
};
use openutau_core::ustx::{localized_name, SingerRef, USingerType};
use openutau_core::util::preferences;

use crate::i18n::Strings;
use crate::icons::{self, Icon};
use crate::theme::{Theme, UiFont};
use crate::views::dialogs::text_box::TextBox;
use crate::views::dialogs::widgets::Look;
use crate::views::menus::measure_text;

pub const TILE_WIDTH: f32 = 180.0;
pub const TILE_HEIGHT: f32 = 40.0;
const MIN_ROWS: usize = 3;
const WHEEL_STEP: f32 = 60.0;
/// The C# fit: the presenter, search box, type filter row and footer around the grid.
const CHROME_HEIGHT: f32 = 78.0;
const TYPE_CHIPS_HEIGHT: f32 = 24.0;
const CHROME_WIDTH: f32 = 20.0;
const MIN_HOVER_SPEED: f32 = 150.0;
const MAX_HOVER_SPEED: f32 = 1200.0;

/// Measured on the original: the presenter's 1 px border and 5 px padding.
const INSET: f32 = 6.0;
const SEARCH_HEIGHT: f32 = 24.0;
const ROW_MARGIN: f32 = 4.0;
/// The chips row: 20 px buttons 4 px down a 28 px row.
const CHIPS_ROW_HEIGHT: f32 = 28.0;
const CHIP_TOP: f32 = 4.0;
const CHIP_HEIGHT: f32 = 20.0;
const CHIP_PADDING_X: f32 = 6.0;
const CHIP_SPACING: f32 = 4.0;
const CHIP_FONT_SIZE: f32 = 12.0;
/// The footer: a 4 px margin, a 1 px rule, 4 px padding and 20 px buttons 2 px apart.
const FOOTER_HEIGHT: f32 = 29.0;
const FOOTER_BUTTON: f32 = 20.0;
const FOOTER_SPACING: f32 = 2.0;
const GRABBER_WIDTH: f32 = 20.0;
const AVATAR_SIZE: f32 = 32.0;
const STAR_SIZE: f32 = 16.0;
const TILE_NAME_SIZE: f32 = 12.0;
/// The tile less its 2 px border and padding on both sides, the avatar, and the name's 6 px and
/// 2 px margins.
const TILE_NAME_WIDTH: f32 = TILE_WIDTH - 8.0 - AVATAR_SIZE - 8.0;

/// `TextTrimming="CharacterEllipsis"`: as many characters as fit before the ellipsis. gpui's own
/// truncation is skipped for text that does not wrap, as it keeps the size measured unbounded.
fn trim_with_ellipsis(text: &str, max_width: f32, width_of: impl Fn(&str) -> f32) -> String {
    if width_of(text) <= max_width {
        return text.to_string();
    }
    let mut trimmed = String::new();
    for c in text.chars() {
        let candidate = format!("{trimmed}{c}…");
        if width_of(&candidate) > max_width {
            break;
        }
        trimmed.push(c);
    }
    trimmed.push('…');
    trimmed
}

pub struct Tile {
    pub singer: SingerRef,
    pub name: String,
    search_terms: Vec<String>,
    pub is_current: bool,
}

impl Tile {
    fn new(singer: SingerRef, language: &str, current: Option<&SingerRef>) -> Self {
        let name = localized_name(singer.as_ref(), language);
        let is_current = current.is_some_and(|c| c.id() == singer.id());
        let search_terms = search_terms(&singer, &name);
        Tile { singer, name, search_terms, is_current }
    }

    pub fn is_missing(&self) -> bool {
        !self.singer.found()
    }

    pub fn is_favourite(&self) -> bool {
        preferences::get().favorite_singers.contains(&self.singer.id())
    }
}

/// `BuildSearchTerms`: the displayed and original names, all localized names, the id and folder
/// name, then the voicebank's own terms, trimmed and each once.
fn search_terms(singer: &SingerRef, localized: &str) -> Vec<String> {
    let mut terms = vec![localized.to_string(), singer.name()];
    if let Some(names) = singer.localized_names() {
        let mut names: Vec<(String, String)> = names.into_iter().collect();
        names.sort();
        terms.extend(names.into_iter().map(|(_, name)| name));
    }
    terms.push(singer.id());
    let location = singer.location();
    if !location.is_empty() {
        if let Some(folder) = std::path::Path::new(&location).file_name() {
            terms.push(folder.to_string_lossy().into_owned());
        }
    }
    terms.extend(singer.search_terms());
    let mut seen = HashSet::new();
    terms
        .into_iter()
        .map(|term| term.trim().to_string())
        .filter(|term| !term.is_empty() && seen.insert(term.clone()))
        .collect()
}

/// Whether any term contains the query, ignoring case, width and hiragana/katakana, as
/// `CompareOptions.IgnoreCase | IgnoreKanaType | IgnoreWidth` does. An empty query matches all.
pub fn matches(terms: &[String], query: &str) -> bool {
    if query.is_empty() {
        return true;
    }
    let query = fold(query);
    terms.iter().any(|term| fold(term).contains(&query))
}

fn fold(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            '\u{30A1}'..='\u{30F6}' => char::from_u32(c as u32 - 0x60).unwrap_or(c),
            _ => c,
        })
        .flat_map(char::to_lowercase)
        .collect()
}

/// `OrderSingers`: favorites (the recent ones first, then the rest by name), recent
/// non-favorites, then everything else by type name and the group's order. Each singer once.
pub fn order_singers(
    singers: &HashMap<String, SingerRef>,
    groups: &HashMap<USingerType, Vec<SingerRef>>,
    recent_ids: &[String],
    favorite_ids: &[String],
    language: &str,
) -> [Vec<SingerRef>; 3] {
    let mut sections: [Vec<SingerRef>; 3] = Default::default();
    let mut added = HashSet::new();
    let mut add = |section: usize, singer: &SingerRef| {
        if added.insert(singer.id()) {
            sections[section].push(singer.clone());
        }
    };
    let lookup = |ids: &[String]| -> Vec<SingerRef> {
        ids.iter().filter(|id| !id.trim().is_empty()).filter_map(|id| singers.get(id).cloned()).collect()
    };
    let mut favorites = lookup(favorite_ids);
    let favorite_set: HashSet<String> = favorites.iter().map(|s| s.id()).collect();
    let recents = lookup(recent_ids);
    for singer in recents.iter().filter(|s| favorite_set.contains(&s.id())) {
        add(0, singer);
    }
    favorites.sort_by_cached_key(|s| localized_name(s.as_ref(), language).to_lowercase());
    for singer in &favorites {
        add(0, singer);
    }
    for singer in &recents {
        add(1, singer);
    }
    let mut types: Vec<&USingerType> = groups.keys().collect();
    types.sort_by_key(|t| format!("{t:?}"));
    for singer_type in types {
        for singer in &groups[singer_type] {
            add(2, singer);
        }
    }
    sections
}

/// The order of the type filter's chips.
const TYPE_ORDER: [USingerType; 5] =
    [USingerType::Classic, USingerType::DiffSinger, USingerType::Enunu, USingerType::Voicevox, USingerType::Vogen];

pub struct Chip {
    pub singer_type: Option<USingerType>,
    pub label: String,
    pub is_on: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FooterButton {
    Install,
    OpenSingers,
    OpenAdditionalSingers,
    Clear,
    Refresh,
}

#[derive(Clone, Copy, Debug)]
pub enum FlyoutEvent {
    TilePressed(usize),
    TileReleased(usize),
    TileContext(usize, f32, f32),
    TileHover(usize, bool),
    Star(usize),
    Chip(Option<USingerType>),
    Footer(FooterButton),
    /// Hovering a grabber at `depth` 0 (inner edge) to 1 (outer edge); negative scrolls left.
    Grabber(Option<f32>),
    Wheel(f32),
    SearchClick(f32),
}

pub struct SingerFlyout {
    pub track_no: usize,
    anchor_x: f32,
    anchor_top: f32,
    anchor_bottom: f32,
    current: Option<SingerRef>,
    sections: Vec<Vec<Tile>>,
    available_types: Vec<USingerType>,
    pub type_filter: Option<USingerType>,
    pub search: TextBox,
    pub scroll_x: f32,
    pub hovered_tile: Option<usize>,
    pub pressed_tile: Option<usize>,
    /// Pixels a second while a grabber is hovered.
    pub hover_speed: f32,
    pub hover_clock: Option<std::time::Instant>,
}

/// Where the flyout and its parts are, in window coordinates.
pub struct FlyoutLayout {
    pub bounds: Bounds<gpui::Pixels>,
    pub search: (f32, f32),
    pub chips: Vec<(f32, f32)>,
    pub grid_x: f32,
    pub grid_y: f32,
    pub grid_width: f32,
    pub rows: usize,
    pub columns: usize,
}

impl SingerFlyout {
    /// Opens below the button whose left edge is `anchor_x`, or above it when even a few rows
    /// do not fit below.
    pub fn new(track_no: usize, current: Option<SingerRef>, anchor_x: f32, anchor_top: f32, anchor_bottom: f32, placeholder: &str) -> Self {
        let mut search = TextBox::with_placeholder(placeholder);
        search.focused = true;
        search.padding_top = Some(3.0);
        let mut flyout = SingerFlyout {
            track_no,
            anchor_x,
            anchor_top,
            anchor_bottom,
            current,
            sections: Vec::new(),
            available_types: Vec::new(),
            type_filter: None,
            search,
            scroll_x: 0.0,
            hovered_tile: None,
            pressed_tile: None,
            hover_speed: 0.0,
            hover_clock: None,
        };
        flyout.rebuild();
        flyout
    }

    /// `Rebuild`: the sections from the installed singers and the preferences, with the track's
    /// missing singer in a section of its own.
    pub fn rebuild(&mut self) {
        let manager = openutau_classic::singer_manager::SingerManager::inst();
        let (recent, favorites, language) = {
            let prefs = preferences::get();
            (prefs.recent_singers.clone(), prefs.favorite_singers.clone(), prefs.sorting_order.clone().unwrap_or_default())
        };
        let [favorite, recent, rest] = order_singers(&manager.singers(), &manager.singer_groups(), &recent, &favorites, &language);
        let mut sections = vec![favorite, recent, rest];
        if let Some(current) = self.current.as_ref().filter(|c| !c.found() && !c.name().is_empty()) {
            sections.insert(0, vec![current.clone()]);
        }
        let current = self.current.clone();
        self.sections = sections
            .into_iter()
            .filter(|section| !section.is_empty())
            .map(|section| section.into_iter().map(|singer| Tile::new(singer, &language, current.as_ref())).collect())
            .collect();
        let types: HashSet<USingerType> = self.sections.iter().flatten().map(|tile| tile.singer.singer_type()).collect();
        self.available_types = TYPE_ORDER.into_iter().filter(|t| types.contains(t)).collect();
        if self.type_filter.is_some_and(|filter| !self.available_types.contains(&filter)) {
            self.type_filter = None;
        }
        self.scroll_x = 0.0;
    }

    pub fn is_empty(&self) -> bool {
        self.sections.iter().all(Vec::is_empty)
    }

    pub fn can_clear_singer(&self) -> bool {
        self.current.as_ref().is_some_and(|c| c.found() || !c.name().is_empty())
    }

    fn has_additional_singers_folder() -> bool {
        let path = preferences::get().additional_singer_path.clone();
        !path.trim().is_empty() && std::path::Path::new(&path).is_dir()
    }

    pub fn footer_buttons(&self) -> Vec<FooterButton> {
        let mut buttons = vec![FooterButton::Install, FooterButton::OpenSingers];
        if Self::has_additional_singers_folder() {
            buttons.push(FooterButton::OpenAdditionalSingers);
        }
        if self.can_clear_singer() {
            buttons.push(FooterButton::Clear);
        }
        buttons.push(FooterButton::Refresh);
        buttons
    }

    /// `ToggleTypeFilter`: the lit type, or the All chip, goes back to all types.
    pub fn toggle_type_filter(&mut self, singer_type: Option<USingerType>) {
        self.type_filter = if singer_type.is_none() || self.type_filter == singer_type { None } else { singer_type };
        self.scroll_x = 0.0;
    }

    fn matches_type(&self, singer_type: USingerType) -> bool {
        self.type_filter.is_none_or(|filter| filter == singer_type)
    }

    /// The tiles left by the type filter and the search, and where each section after the first
    /// starts among them.
    pub fn visible_tiles(&self) -> (Vec<&Tile>, Vec<usize>) {
        let query = self.search.text.trim().to_string();
        let mut tiles = Vec::new();
        let mut starts = Vec::new();
        for section in &self.sections {
            let start = tiles.len();
            tiles.extend(section.iter().filter(|t| self.matches_type(t.singer.singer_type()) && matches(&t.search_terms, &query)));
            if start > 0 && tiles.len() > start {
                starts.push(start);
            }
        }
        (tiles, starts)
    }

    /// The tiles the type filter leaves, ignoring the search: the grid's size, so typing does
    /// not resize the flyout.
    fn grid_tile_count(&self) -> usize {
        self.sections.iter().flatten().filter(|t| self.matches_type(t.singer.singer_type())).count()
    }

    pub fn chips(&self) -> Vec<Chip> {
        let mut chips = vec![Chip { singer_type: None, label: "All".into(), is_on: self.type_filter.is_none() }];
        for &singer_type in &self.available_types {
            let is_on = self.type_filter.is_none_or(|filter| filter == singer_type);
            chips.push(Chip { singer_type: Some(singer_type), label: singer_type.name().to_string(), is_on });
        }
        chips
    }

    pub fn show_chips(&self) -> bool {
        self.chips().len() > 1
    }

    pub fn layout(&self, window: &Window, family: &str, strings: &Strings) -> FlyoutLayout {
        let viewport = window.viewport_size();
        let (window_w, window_h) = (f32::from(viewport.width), f32::from(viewport.height));
        let show_chips = self.show_chips();

        let chrome = CHROME_HEIGHT + if show_chips { TYPE_CHIPS_HEIGHT } else { 0.0 };
        let rows_for = |pixels: f32| ((pixels - chrome) / TILE_HEIGHT).max(0.0) as usize;
        let below = rows_for(window_h - self.anchor_bottom);
        let above = rows_for(self.anchor_top);
        let max_rows = MIN_ROWS.max(if below >= MIN_ROWS { below } else { below.max(above) });
        let max_columns = (((window_w - self.anchor_x - CHROME_WIDTH) / TILE_WIDTH) as usize).max(1);

        let count = self.grid_tile_count();
        let rows = count.clamp(1, max_rows.max(1));
        let columns = count.div_ceil(rows).max(1);
        let grid_width = columns.min(max_columns) as f32 * TILE_WIDTH;

        let mut chips = Vec::new();
        let mut chips_right = 0.0;
        if show_chips {
            for chip in self.chips() {
                let label = if chip.singer_type.is_none() { strings.get("tracks.filtertype.all") } else { chip.label.as_str() };
                let width = (measure_text(window, label, CHIP_FONT_SIZE, family) + 2.0 * CHIP_PADDING_X + 2.0).ceil();
                chips.push((chips_right, width));
                chips_right += width + CHIP_SPACING;
            }
            chips_right -= CHIP_SPACING;
        }
        let content_width = grid_width.max(chips_right);
        let width = content_width + 2.0 * INSET;
        let chips_height = if show_chips { CHIPS_ROW_HEIGHT + ROW_MARGIN } else { 0.0 };
        let grid_top = INSET + SEARCH_HEIGHT + ROW_MARGIN + chips_height;
        let height = grid_top + rows as f32 * TILE_HEIGHT + FOOTER_HEIGHT + INSET;

        let fits_below = self.anchor_bottom + height <= window_h;
        let top = if fits_below || self.anchor_top < height { self.anchor_bottom } else { self.anchor_top - height };
        let left = self.anchor_x.min(window_w - width).max(0.0);
        FlyoutLayout {
            bounds: Bounds::new(point(px(left), px(top)), size(px(width), px(height))),
            search: (INSET, content_width),
            chips,
            grid_x: INSET,
            grid_y: grid_top,
            grid_width,
            rows,
            columns,
        }
    }

    pub fn scroll_to(&mut self, x: f32, layout: &FlyoutLayout, tile_count: usize) {
        let extent = tile_count.div_ceil(layout.rows) as f32 * TILE_WIDTH;
        let max = (extent - layout.grid_width).max(0.0);
        self.scroll_x = x.clamp(0.0, max);
    }

    /// Hovering a grabber scrolls towards it, faster nearer its outer edge.
    pub fn set_grabber(&mut self, depth: Option<f32>) {
        match depth {
            Some(depth) => {
                let speed = MIN_HOVER_SPEED + (MAX_HOVER_SPEED - MIN_HOVER_SPEED) * depth.abs().clamp(0.0, 1.0);
                self.hover_speed = if depth < 0.0 { -speed } else { speed };
                self.hover_clock.get_or_insert_with(std::time::Instant::now);
            }
            None => {
                self.hover_speed = 0.0;
                self.hover_clock = None;
            }
        }
    }

    /// Advances a grabber's scroll; returns whether it goes on.
    pub fn step_hover_scroll(&mut self, layout: &FlyoutLayout, tile_count: usize) -> bool {
        let Some(clock) = self.hover_clock else {
            return false;
        };
        let seconds = clock.elapsed().as_secs_f32();
        self.hover_clock = Some(std::time::Instant::now());
        let before = self.scroll_x;
        self.scroll_to(self.scroll_x + self.hover_speed * seconds, layout, tile_count);
        if (self.scroll_x - before).abs() < f32::EPSILON && seconds > 0.0 {
            self.set_grabber(None);
            return false;
        }
        true
    }
}

pub struct FlyoutStyle<'a> {
    pub theme: Theme,
    pub look: &'a Look,
    pub family: &'static str,
    pub strings: &'a Strings,
}

pub fn render<V: 'static>(
    flyout: &SingerFlyout,
    layout: &FlyoutLayout,
    style: &FlyoutStyle,
    avatar: impl Fn(&SingerRef) -> Option<Arc<RenderImage>>,
    window: &Window,
    on_event: impl Fn(&mut V, FlyoutEvent, &mut Window, &mut Context<V>) + Clone + 'static,
    cx: &mut Context<V>,
) -> AnyElement {
    let theme = style.theme;
    let strings = style.strings;
    let bounds = layout.bounds;
    let event = |e: FlyoutEvent| {
        let on_event = on_event.clone();
        move |view: &mut V, window: &mut Window, cx: &mut Context<V>| on_event(view, e, window, cx)
    };

    let mut root = div()
        .id("singer-flyout")
        .occlude()
        .relative()
        .w(bounds.size.width)
        .h(bounds.size.height)
        .bg(theme.background)
        .border_1()
        .border_color(theme.menu_border)
        .ui_font(style.family)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .on_mouse_up(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll_wheel(|_, _, cx| cx.stop_propagation());
    // Children are placed from the border box's inner edge, 1 px in.
    let at = |x: f32, y: f32| (x - 1.0, y - 1.0);

    let (search_x, search_w) = layout.search;
    let (sx, sy) = at(search_x, INSET);
    let on_search = on_event.clone();
    root = root.child(
        div()
            .absolute()
            .left(px(sx))
            .top(px(sy))
            .w(px(search_w))
            .h(px(SEARCH_HEIGHT))
            .child(flyout.search.render(window, style.look).w_full().h(px(SEARCH_HEIGHT)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |view, e: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let x = f32::from(e.position.x) - f32::from(bounds.origin.x) - search_x;
                    on_search(view, FlyoutEvent::SearchClick(x), window, cx);
                }),
            ),
    );

    let chips_top = INSET + SEARCH_HEIGHT + ROW_MARGIN + CHIP_TOP;
    for (chip, &(chip_x, chip_w)) in flyout.chips().into_iter().zip(&layout.chips) {
        let (cx0, cy0) = at(INSET + chip_x, chips_top);
        let label = if chip.singer_type.is_none() { strings.get("tracks.filtertype.all").to_string() } else { chip.label.clone() };
        let click = event(FlyoutEvent::Chip(chip.singer_type));
        let mut element = div()
            .id(("flyout-chip", chip_x as usize))
            .absolute()
            .left(px(cx0))
            .top(px(cy0))
            .w(px(chip_w))
            .h(px(CHIP_HEIGHT))
            .border_1()
            .border_color(theme.neutral_accent_semi)
            .rounded(px(9.0))
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(CHIP_FONT_SIZE))
            .text_color(theme.foreground)
            .child(label)
            .on_mouse_down(MouseButton::Left, cx.listener(move |view, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                click(view, window, cx);
            }));
        element = if chip.is_on {
            element.bg(theme.neutral_accent_semi)
        } else {
            element.hover(|s| s.bg(theme.neutral_accent_semi2))
        };
        root = root.child(element);
    }

    let (tiles, starts) = flyout.visible_tiles();
    let (gx, gy) = at(layout.grid_x, layout.grid_y);
    let grid_h = layout.rows as f32 * TILE_HEIGHT;
    let mut grid = div()
        .id("flyout-grid")
        .absolute()
        .left(px(gx))
        .top(px(gy))
        .w(px(layout.grid_width))
        .h(px(grid_h))
        .overflow_hidden()
        .on_scroll_wheel(cx.listener({
            let on_event = on_event.clone();
            move |view, e: &ScrollWheelEvent, window, cx| {
                cx.stop_propagation();
                let delta = e.delta.pixel_delta(px(TILE_HEIGHT));
                let (dx, dy) = (f32::from(delta.x), f32::from(delta.y));
                let notches = if dx.abs() > dy.abs() { dx } else { dy } / TILE_HEIGHT;
                on_event(view, FlyoutEvent::Wheel(-notches * WHEEL_STEP), window, cx);
            }
        }));
    if tiles.is_empty() {
        let message = strings.get(if flyout.is_empty() { "tracks.nosinger" } else { "tracks.nosingermatch" });
        grid = grid.child(
            div().size_full().flex().items_center().justify_center().text_size(px(12.0)).text_color(theme.foreground).child(message.to_string()),
        );
    }
    let rows = layout.rows;
    for (index, tile) in tiles.iter().enumerate() {
        let column = index / rows;
        let row = index % rows;
        let x = column as f32 * TILE_WIDTH - flyout.scroll_x;
        let y = row as f32 * TILE_HEIGHT;
        if x + TILE_WIDTH < 0.0 || x > layout.grid_width {
            continue;
        }
        let name = trim_with_ellipsis(&tile.name, TILE_NAME_WIDTH, |text| crate::views::menus::measure_text(window, text, TILE_NAME_SIZE, style.family));
        grid = grid.child(render_tile(tile, name, index, x, y, flyout.hovered_tile == Some(index), &theme, &avatar, &event, &on_event, cx));
    }
    let dividers = section_dividers(rows, tiles.len(), &starts, flyout.scroll_x);
    let stroke = theme.neutral_accent;
    grid = grid.child(
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                for (x, y, w, h) in &dividers {
                    let origin = bounds.origin + point(px(*x), px(*y));
                    window.paint_quad(fill(Bounds::new(origin, size(px(*w), px(*h))), stroke));
                }
            },
        )
        .absolute()
        .size_full(),
    );
    let extent = tiles.len().div_ceil(rows) as f32 * TILE_WIDTH;
    if flyout.scroll_x > 0.5 {
        grid = grid.child(grabber(true, layout.grid_width, grid_h, &theme, &on_event, cx));
    }
    if flyout.scroll_x < extent - layout.grid_width - 0.5 {
        grid = grid.child(grabber(false, layout.grid_width, grid_h, &theme, &on_event, cx));
    }
    root = root.child(grid);

    let rule_y = layout.grid_y + grid_h + ROW_MARGIN;
    let (rx, ry) = at(INSET, rule_y);
    root = root.child(div().absolute().left(px(rx)).top(px(ry)).w(px(f32::from(bounds.size.width) - 2.0 * INSET)).h(px(1.0)).bg(theme.neutral_accent_semi));
    for (i, button) in flyout.footer_buttons().into_iter().enumerate() {
        let (bx, by) = at(INSET + i as f32 * (FOOTER_BUTTON + FOOTER_SPACING), rule_y + 1.0 + ROW_MARGIN);
        let icon = match button {
            FooterButton::Install => &icons::FLYOUT_INSTALL,
            FooterButton::OpenSingers => &icons::FLYOUT_FOLDER,
            FooterButton::OpenAdditionalSingers => &icons::FLYOUT_FOLDER_PLUS,
            FooterButton::Clear => &icons::FLYOUT_CLEAR,
            FooterButton::Refresh => &icons::FLYOUT_REFRESH,
        };
        let click = event(FlyoutEvent::Footer(button));
        root = root.child(
            div()
                .id(("flyout-footer", i))
                .absolute()
                .left(px(bx))
                .top(px(by))
                .size(px(FOOTER_BUTTON))
                .flex()
                .items_center()
                .justify_center()
                .hover(|s| s.bg(theme.neutral_accent))
                .child(icon_element(icon, theme.foreground))
                .on_mouse_down(MouseButton::Left, cx.listener(move |view, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    click(view, window, cx);
                })),
        );
    }
    root.into_any_element()
}

fn icon_element(icon: &Icon, color: gpui::Rgba) -> gpui::Svg {
    gpui::svg().path(icon.path()).w(px(icon.width)).h(px(icon.height)).flex_none().text_color(color)
}

#[allow(clippy::too_many_arguments)]
fn render_tile<V: 'static, E>(
    tile: &Tile,
    name: String,
    index: usize,
    x: f32,
    y: f32,
    hovered: bool,
    theme: &Theme,
    avatar: &impl Fn(&SingerRef) -> Option<Arc<RenderImage>>,
    event: &impl Fn(FlyoutEvent) -> E,
    on_event: &(impl Fn(&mut V, FlyoutEvent, &mut Window, &mut Context<V>) + Clone + 'static),
    cx: &mut Context<V>,
) -> AnyElement
where
    E: Fn(&mut V, &mut Window, &mut Context<V>) + 'static,
{
    let missing = tile.is_missing();
    let opacity = if missing { 0.5 } else { 1.0 };
    let mut avatar_box = div().relative().flex_none().size(px(AVATAR_SIZE)).bg(theme.neutral_accent_semi2);
    if let Some(image) = avatar(&tile.singer) {
        avatar_box = avatar_box.child(img(ImageSource::Render(image)).absolute().size_full().opacity(opacity));
    }
    let favourite = tile.is_favourite();
    if !missing && (favourite || hovered) {
        let star = if favourite { &icons::STAR_FILLED } else { &icons::STAR_OUTLINE };
        let toggle = event(FlyoutEvent::Star(index));
        avatar_box = avatar_box.child(
            div()
                .id(("flyout-star", index))
                .absolute()
                .top(px(-4.0))
                .left(px(AVATAR_SIZE - STAR_SIZE + 4.0))
                .size(px(STAR_SIZE))
                .rounded(px(8.0))
                .bg(theme.background)
                .border_1()
                .border_color(theme.neutral_accent_semi)
                .flex()
                .items_center()
                .justify_center()
                .child(icon_element(star, gpui::rgb(0xFFC107)))
                .on_mouse_down(MouseButton::Left, cx.listener(move |view, _: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    toggle(view, window, cx);
                })),
        );
    }
    let border = if tile.is_current { theme.accent1 } else { gpui::transparent_black().into() };
    let pressed = event(FlyoutEvent::TilePressed(index));
    let released = event(FlyoutEvent::TileReleased(index));
    let on_hover = on_event.clone();
    let on_context = on_event.clone();
    let mut element = div()
        .id(("flyout-tile", index))
        .absolute()
        .left(px(x))
        .top(px(y))
        .w(px(TILE_WIDTH))
        .h(px(TILE_HEIGHT))
        .p(px(2.0))
        .border_2()
        .border_color(border)
        .rounded(px(3.0))
        .flex()
        .items_center()
        .child(avatar_box)
        .child(
            div()
                .ml(px(6.0))
                .mr(px(2.0))
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_size(px(TILE_NAME_SIZE))
                .text_color(theme.foreground)
                .opacity(opacity)
                .child(name),
        )
        .on_hover(cx.listener(move |view, hovered: &bool, window, cx| on_hover(view, FlyoutEvent::TileHover(index, *hovered), window, cx)))
        .on_mouse_down(MouseButton::Left, cx.listener(move |view, _: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            pressed(view, window, cx);
        }))
        .on_mouse_up(MouseButton::Left, cx.listener(move |view, _: &MouseUpEvent, window, cx| {
            cx.stop_propagation();
            released(view, window, cx);
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(move |view, e: &MouseDownEvent, window, cx| {
            cx.stop_propagation();
            let (px_, py_) = (f32::from(e.position.x), f32::from(e.position.y));
            on_context(view, FlyoutEvent::TileContext(index, px_, py_), window, cx);
        }));
    if hovered {
        element = element.bg(theme.neutral_accent_semi2);
    }
    element.into_any_element()
}

fn grabber<V: 'static>(
    left: bool,
    grid_width: f32,
    grid_height: f32,
    theme: &Theme,
    on_event: &(impl Fn(&mut V, FlyoutEvent, &mut Window, &mut Context<V>) + Clone + 'static),
    cx: &mut Context<V>,
) -> AnyElement {
    let x = if left { 0.0 } else { grid_width - GRABBER_WIDTH };
    let edge = theme.neutral_accent;
    let clear = gpui::Rgba { a: 0.0, ..edge };
    let (from, to) = if left { (edge, clear) } else { (clear, edge) };
    let on_move = on_event.clone();
    let on_leave = on_event.clone();
    let icon = if left { &icons::FLYOUT_LEFT } else { &icons::FLYOUT_RIGHT };
    div()
        .id(if left { "flyout-grabber-left" } else { "flyout-grabber-right" })
        .absolute()
        .left(px(x))
        .top(px(0.0))
        .w(px(GRABBER_WIDTH))
        .h(px(grid_height))
        .opacity(0.7)
        .hover(|s| s.opacity(1.0))
        .bg(gpui::linear_gradient(90.0, gpui::linear_color_stop(from, 0.0), gpui::linear_color_stop(to, 1.0)))
        .flex()
        .items_center()
        .justify_center()
        .child(icon_element(icon, theme.foreground))
        .on_mouse_move(cx.listener(move |view, e: &MouseMoveEvent, window, cx| {
            let _ = e;
            let depth = if left { -1.0 } else { 1.0 };
            on_move(view, FlyoutEvent::Grabber(Some(depth)), window, cx);
        }))
        .on_hover(cx.listener(move |view, hovered: &bool, window, cx| {
            if !*hovered {
                on_leave(view, FlyoutEvent::Grabber(None), window, cx);
            }
        }))
        .into_any_element()
}

/// `SingerSectionDividers`: the 1 px lines between sections, as (x, y, w, h) in grid pixels.
/// A section starting mid-column is bounded by a step: down the right of the previous
/// section's last column, across under its last tile, down the left of the section's tiles.
pub fn section_dividers(rows: usize, count: usize, starts: &[usize], scroll_x: f32) -> Vec<(f32, f32, f32, f32)> {
    let mut lines = Vec::new();
    if rows == 0 {
        return lines;
    }
    let x = |column: usize| (column as f32 * TILE_WIDTH).round() - scroll_x;
    let y = |row: usize| (row as f32 * TILE_HEIGHT).round();
    for &start in starts {
        if start == 0 || start >= count {
            continue;
        }
        let column = start / rows;
        let row = start % rows;
        if row == 0 {
            lines.push((x(column), y(0), 1.0, y(rows) - y(0) + 1.0));
            continue;
        }
        if count > (column + 1) * rows {
            lines.push((x(column + 1), y(0), 1.0, y(row) - y(0) + 1.0));
        }
        lines.push((x(column), y(row), x(column + 1) - x(column) + 1.0, 1.0));
        if column > 0 {
            lines.push((x(column), y(row), 1.0, y(rows) - y(row) + 1.0));
        }
    }
    lines
}

/// `OS.OpenFolder`.
pub fn open_folder(path: &std::path::Path) -> std::io::Result<()> {
    let program = if cfg!(target_os = "windows") {
        "explorer.exe"
    } else if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(program).arg(path).spawn().map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_too_wide_keeps_the_characters_that_fit_before_an_ellipsis() {
        let ten_per_char = |text: &str| text.chars().count() as f32 * 10.0;

        let trimmed = trim_with_ellipsis("abcdefgh", 50.0, ten_per_char);
        let fitting = trim_with_ellipsis("abcde", 50.0, ten_per_char);

        assert_eq!(trimmed, "abcd…");
        assert_eq!(fitting, "abcde");
    }

    struct TestSinger {
        id: &'static str,
        name: &'static str,
        singer_type: USingerType,
    }

    impl openutau_core::ustx::Singer for TestSinger {
        fn id(&self) -> String {
            self.id.into()
        }
        fn name(&self) -> String {
            self.name.into()
        }
        fn singer_type(&self) -> USingerType {
            self.singer_type
        }
        fn found(&self) -> bool {
            true
        }
        fn loaded(&self) -> bool {
            true
        }
        fn as_any(&self) -> &dyn std::any::Any {
            self
        }
    }

    fn singer(id: &'static str, name: &'static str, singer_type: USingerType) -> SingerRef {
        Arc::new(TestSinger { id, name, singer_type })
    }

    fn ids(section: &[SingerRef]) -> Vec<String> {
        section.iter().map(|s| s.id()).collect()
    }

    #[test]
    fn favorites_then_recent_then_the_rest_by_type_each_singer_once() {
        let a = singer("a", "Alto", USingerType::Classic);
        let b = singer("b", "Bass", USingerType::Classic);
        let c = singer("c", "Cello", USingerType::DiffSinger);
        let d = singer("d", "Drum", USingerType::Classic);
        let singers: HashMap<String, SingerRef> = [&a, &b, &c, &d].iter().map(|s| (s.id(), (*s).clone())).collect();
        let groups = HashMap::from([
            (USingerType::Classic, vec![a.clone(), b.clone(), d.clone()]),
            (USingerType::DiffSinger, vec![c.clone()]),
        ]);
        let recent = vec!["d".to_string(), "b".to_string()];
        let favorites = vec!["c".to_string(), "b".to_string()];

        let [favorite, recent, rest] = order_singers(&singers, &groups, &recent, &favorites, "");

        assert_eq!(ids(&favorite), ["b", "c"]);
        assert_eq!(ids(&recent), ["d"]);
        assert_eq!(ids(&rest), ["a"]);
    }

    #[test]
    fn the_search_ignores_case_width_and_kana_type() {
        let terms = vec!["カサネテト".to_string(), "Teto".to_string()];

        assert!(matches(&terms, "かさね"));
        assert!(matches(&terms, "ＴＥＴＯ"));
        assert!(matches(&terms, ""));
        assert!(!matches(&terms, "miku"));
    }

    #[test]
    fn a_section_starting_mid_column_is_bounded_by_a_step() {
        let lines = section_dividers(3, 7, &[4], 0.0);

        assert_eq!(lines, vec![(360.0, 0.0, 1.0, 41.0), (180.0, 40.0, 181.0, 1.0), (180.0, 40.0, 1.0, 81.0)]);
    }

    #[test]
    fn a_section_starting_a_column_is_bounded_by_one_line() {
        let lines = section_dividers(2, 4, &[2], 0.0);

        assert_eq!(lines, vec![(180.0, 0.0, 1.0, 81.0)]);
    }
}
