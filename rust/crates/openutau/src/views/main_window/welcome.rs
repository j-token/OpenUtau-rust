//! The welcome page, the first page of the `Carousel` in MainWindow.axaml: the recovery
//! button, new and open, and the recent and template files. Positions follow the original's
//! grid (margins 60,50,60,40, two columns 15 px apart from the middle).

use std::path::{Path, PathBuf};

use gpui::{div, prelude::*, px, svg, AnyElement, Context, MouseButton, MouseDownEvent, Rgba, SharedString, Window};
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences;

use super::MainWindow;
use crate::icons::{self, Icon};
use crate::views::menus::MenuCommand;
use crate::theme::{line_height, with_opacity};
use crate::views::dialogs::widgets::{text_line_height, text_width};

const MARGIN: (f32, f32, f32, f32) = (60.0, 50.0, 60.0, 40.0);
const HEADING_SIZE: f32 = 20.0;
const HEADING_GAP: f32 = 8.0;
const RECENT_TOP_GAP: f32 = 24.0;
const COLUMN_GAP: f32 = 15.0;
const BIG_BUTTON_HEIGHT: f32 = 60.0;
const BIG_BUTTON_PADDING: f32 = 12.0;
const BIG_BUTTON_MARGIN: f32 = 4.0;
/// The icon `Viewbox`: 24 px with margins 8,4,12,4.
const ICON_MARGIN: (f32, f32) = (8.0, 12.0);
const RECOVERY_HEIGHT: f32 = 40.0;
const ITEM_MIN_HEIGHT: f32 = 48.0;
const ITEM_PADDING_X: f32 = 16.0;
const ITEM_CONTENT_MARGIN_Y: f32 = 4.0;
/// Measured: the headings and the folder lines sit 1 px lower in Avalonia than gpui draws
/// them in the same line box.
const GLYPH_SHIFT: f32 = 1.0;

/// `RecentFileInfo`: a file with its name and folder.
pub struct WelcomeFile {
    pub path: PathBuf,
    name: String,
    directory: String,
}

impl WelcomeFile {
    fn new(path: PathBuf) -> Self {
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let directory = path.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
        WelcomeFile { path, name, directory }
    }
}

enum WelcomeAction {
    Command(MenuCommand),
    Recovery(PathBuf),
    Recent(PathBuf),
    Template(PathBuf),
}

pub struct WelcomePage {
    pub recovery: Option<PathBuf>,
    pub recent: Vec<WelcomeFile>,
    pub templates: Vec<WelcomeFile>,
}

impl WelcomePage {
    /// `MainWindowViewModel`'s lists, read once when the window opens: recent files newest
    /// first by their write time, and the `.ustx` files of the templates folder.
    pub fn load() -> Self {
        let recovery = pending_recovery();
        let prefs = preferences::get();
        let mut recent: Vec<(std::time::SystemTime, WelcomeFile)> = prefs
            .recent_files
            .iter()
            .map(|file| {
                let modified = std::fs::metadata(file).and_then(|m| m.modified()).unwrap_or(std::time::UNIX_EPOCH);
                (modified, WelcomeFile::new(PathBuf::from(file)))
            })
            .collect();
        recent.sort_by(|a, b| b.0.cmp(&a.0));
        WelcomePage { recovery, recent: recent.into_iter().map(|(_, file)| file).collect(), templates: template_files() }
    }
}

/// The autosave left by a session that did not close normally (`Preferences.RecoveryPath`).
pub fn pending_recovery() -> Option<PathBuf> {
    let path = preferences::get().recovery_path.clone();
    Some(PathBuf::from(&path)).filter(|p| !path.trim().is_empty() && p.is_file())
}

fn template_files() -> Vec<WelcomeFile> {
    let folder = PathManager::inst().templates_path();
    if let Err(e) = std::fs::create_dir_all(&folder) {
        log::error!("Failed to create {}: {e}", folder.display());
    }
    let mut files: Vec<PathBuf> = std::fs::read_dir(&folder)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("ustx")))
        .collect();
    files.sort();
    files.into_iter().map(WelcomeFile::new).collect()
}

/// Avalonia's line boxes on this page, as measured: whole pixels rounded up, except 12 px
/// Hangul lines, which take the fallback font's taller line.
fn line_box(text: &str, size: f32) -> f32 {
    if size <= 12.0 {
        text_line_height(text, size)
    } else {
        line_height(size).ceil()
    }
}

/// `TextWrapping="Wrap"`: greedy lines broken at the Unicode line break opportunities (in a
/// Windows path only after a hyphen that a letter follows), and between characters when one
/// piece is wider than the line.
fn wrap(text: &str, max_width: f32, measure: impl Fn(&str) -> f32) -> Vec<String> {
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut start = 0;
    for (end, _) in unicode_linebreak::linebreaks(text) {
        let piece = &text[start..end];
        start = end;
        let candidate = format!("{line}{piece}");
        if measure(candidate.trim_end()) <= max_width {
            line = candidate;
            continue;
        }
        if !line.is_empty() {
            lines.push(std::mem::take(&mut line));
        }
        for c in piece.chars() {
            let candidate = format!("{line}{c}");
            if measure(candidate.trim_end()) > max_width && !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            line.push(c);
        }
    }
    lines.push(line);
    lines
}

fn text_line(text: impl Into<SharedString>, size: f32, color: Rgba) -> gpui::Div {
    let text: SharedString = text.into();
    let height = line_box(&text, size);
    div().flex_none().h(px(height)).line_height(px(height)).text_size(px(size)).text_color(color).whitespace_nowrap().child(text)
}

impl MainWindow {
    pub(super) fn render_welcome(&self, page: &WelcomePage, window: &Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.theme;
        let strings = self.strings;
        let (left, top, right, bottom) = MARGIN;
        let column_width = (f32::from(window.viewport_size().width) - left - right - 2.0 * COLUMN_GAP) / 2.0;
        let item_text_width = column_width - 2.0 * ITEM_PADDING_X;

        let mut content = div().absolute().left(px(left)).top(px(top)).right(px(right)).bottom(px(bottom)).flex().flex_col();
        if let Some(recovery) = &page.recovery {
            content = content.child(div().flex().child(self.recovery_button(recovery, cx)));
        }
        let start = div()
            .flex()
            .flex_col()
            .child(text_line(strings.get("welcome.start"), HEADING_SIZE, theme.foreground).pt(px(GLYPH_SHIFT)))
            .child(
                div()
                    .mt(px(HEADING_GAP - BIG_BUTTON_MARGIN))
                    .mb(px(-BIG_BUTTON_MARGIN))
                    .mx(px(-BIG_BUTTON_MARGIN))
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .child(self.big_button("welcome-new", &icons::WELCOME_NEW, "welcome.new", "welcome.new.description", MenuCommand::New, cx))
                    .child(self.big_button("welcome-open", &icons::WELCOME_OPEN, "welcome.open", "welcome.open.description", MenuCommand::Open, cx)),
            );
        let heading = |key: &'static str| text_line(strings.get(key), HEADING_SIZE, theme.foreground).pt(px(GLYPH_SHIFT)).mt(px(RECENT_TOP_GAP)).mb(px(HEADING_GAP));
        let recent = div()
            .flex_1()
            .min_w_0()
            .mr(px(COLUMN_GAP))
            .flex()
            .flex_col()
            .child(heading("welcome.recent"))
            .child(self.file_list("welcome-recent", &page.recent, Some((window, item_text_width)), cx));
        let templates = div()
            .flex_1()
            .min_w_0()
            .ml(px(COLUMN_GAP))
            .flex()
            .flex_col()
            .child(heading("welcome.template"))
            .child(self.file_list("welcome-templates", &page.templates, None, cx));
        content = content.child(start).child(div().flex_1().min_h_0().flex().flex_row().child(recent).child(templates));
        div()
            .id("welcome")
            .absolute()
            .size_full()
            .bg(theme.background)
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &MouseDownEvent, window, cx| {
                window.focus(&this.focus);
                this.dismiss_popups(cx);
            }))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, window, cx| this.on_drop(paths.paths(), window, cx)))
            .child(content)
            .into_any_element()
    }

    /// Light dismiss: a click while a menu is open only closes it. Returns whether one was.
    fn dismiss_popups(&mut self, cx: &mut Context<Self>) -> bool {
        if self.popups.is_empty() && self.singer_flyout.is_none() {
            return false;
        }
        self.close_menus();
        self.singer_flyout = None;
        cx.notify();
        true
    }

    fn welcome_click(&mut self, action: WelcomeAction, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus);
        if self.dismiss_popups(cx) {
            return;
        }
        match action {
            WelcomeAction::Command(command) => self.run_command(command, window, cx),
            // `OnWelcomeRecovery` opens the autosave without asking to save first.
            WelcomeAction::Recovery(path) => self.load_file(&path),
            WelcomeAction::Recent(path) => {
                let window_handle = window.window_handle();
                self.continue_unless_cancelled(window, cx, Box::new(move |this, cx| {
                    this.open_recent(&path, window_handle, cx);
                    cx.notify();
                }));
            }
            WelcomeAction::Template(path) => {
                let window_handle = window.window_handle();
                self.continue_unless_cancelled(window, cx, Box::new(move |this, cx| {
                    this.open_template(&path, window_handle, cx);
                    cx.notify();
                }));
            }
        }
        cx.notify();
    }

    /// `Button Click="OnWelcomeRecovery"`: 40 px tall on the warning color, sized to its text.
    fn recovery_button(&self, recovery: &Path, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.theme;
        let text = format!("{}\n{}", self.strings.get("dialogs.recovery"), recovery.display());
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let path = recovery.to_path_buf();
        div()
            .id("welcome-recovery")
            .flex_none()
            .my(px(4.0))
            .h(px(RECOVERY_HEIGHT))
            .px(px(4.0))
            .pb(px(2.0))
            .flex()
            .flex_col()
            .justify_center()
            .bg(theme.palette.warning)
            .hover(move |style| style.bg(theme.button_background_pointer_over))
            .children(lines.into_iter().map(|line| text_line(line, 12.0, theme.foreground)))
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.welcome_click(WelcomeAction::Recovery(path.clone()), window, cx);
            }))
    }

    /// The new and open buttons: an icon, a 14 px title and a 12 px description.
    fn big_button(
        &self,
        id: &'static str,
        icon: &Icon,
        title_key: &'static str,
        description_key: &'static str,
        command: MenuCommand,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let pressed = with_opacity(if theme.is_dark_mode { gpui::rgb(0xFFFFFF) } else { gpui::rgb(0x000000) }, 0.4);
        let background = with_opacity(if theme.is_dark_mode { gpui::rgb(0xFFFFFF) } else { gpui::rgb(0x000000) }, 0.2);
        div()
            .id(id)
            .flex_none()
            .m(px(BIG_BUTTON_MARGIN))
            .h(px(BIG_BUTTON_HEIGHT))
            .p(px(BIG_BUTTON_PADDING))
            .flex()
            .flex_row()
            .items_center()
            .bg(background)
            .hover(move |style| style.bg(theme.button_background_pointer_over))
            .active(move |style| style.bg(pressed))
            .child(
                svg()
                    .path(icon.path())
                    .flex_none()
                    .ml(px(ICON_MARGIN.0))
                    .mr(px(ICON_MARGIN.1))
                    .w(px(icon.width))
                    .h(px(icon.height))
                    .text_color(theme.neutral_accent),
            )
            .child(
                div()
                    .mr(px(8.0))
                    .flex()
                    .flex_col()
                    .child(text_line(self.strings.get(title_key), 14.0, theme.foreground))
                    .child(text_line(self.strings.get(description_key), 12.0, theme.foreground)),
            )
            .on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                this.welcome_click(WelcomeAction::Command(command), window, cx);
            }))
    }

    /// A `ListBox` of files on the list background; recent files show their folder too, wrapped
    /// to the given window's item width.
    fn file_list(
        &self,
        id: &'static str,
        files: &[WelcomeFile],
        directory_wrap: Option<(&Window, f32)>,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let theme = self.theme;
        let hover = with_opacity(theme.palette.foreground_pressed, 0.25);
        let recent = directory_wrap.is_some();
        let items = files.iter().enumerate().map(|(index, file)| {
            let mut lines = div()
                .my(px(ITEM_CONTENT_MARGIN_Y))
                .flex()
                .flex_col()
                .child(text_line(file.name.clone(), 16.0, theme.foreground));
            if let Some((window, width)) = directory_wrap {
                let height = line_box(&file.directory, 12.0);
                let wrapped = wrap(&file.directory, width, |text| text_width(window, text, 12.0, self.family));
                lines = lines.child(
                    div()
                        .pt(px(GLYPH_SHIFT))
                        .mb(px(-GLYPH_SHIFT))
                        .flex()
                        .flex_col()
                        .text_size(px(12.0))
                        .text_color(theme.foreground)
                        .children(wrapped.into_iter().map(|line| div().h(px(height)).line_height(px(height)).whitespace_nowrap().child(line))),
                );
            }
            let path = file.path.clone();
            // `PointerPressed` is on the item's `StackPanel`, inside the item padding.
            let lines = lines.on_mouse_down(MouseButton::Left, cx.listener(move |this, _: &MouseDownEvent, window, cx| {
                cx.stop_propagation();
                let action = if recent { WelcomeAction::Recent(path.clone()) } else { WelcomeAction::Template(path.clone()) };
                this.welcome_click(action, window, cx);
            }));
            div()
                .id((id, index))
                .min_h(px(ITEM_MIN_HEIGHT))
                .px(px(ITEM_PADDING_X))
                .flex()
                .flex_col()
                .justify_center()
                .hover(move |style| style.bg(hover))
                .child(lines)
        });
        div().id(id).flex_1().min_h_0().overflow_y_scroll().bg(theme.background_pointer_over).children(items)
    }
}

#[cfg(test)]
mod tests {
    use super::wrap;

    fn char_count(text: &str) -> f32 {
        text.chars().count() as f32
    }

    #[test]
    fn a_path_breaks_after_a_hyphen_that_a_letter_follows() {
        let lines = wrap(r"C:\Temp\abc\2c50ffcd-c6ff-429f-9724\mw", 24.0, char_count);

        assert_eq!(lines, [r"C:\Temp\abc\2c50ffcd-", r"c6ff-429f-9724\mw"]);
    }

    #[test]
    fn a_piece_wider_than_the_line_breaks_between_characters() {
        let lines = wrap("abcdefghij", 4.0, char_count);

        assert_eq!(lines, ["abcd", "efgh", "ij"]);
    }
}
