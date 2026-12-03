//! `ExeSetupDialog` and `ExeInstaller`: copies an exe into the resamplers or the wavtools
//! folder. The window sizes to its content: the wrapped message with a 20 px margin over a
//! 50 px row of two buttons, all inside a 10 px margin.

use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result};
use gpui::{div, prelude::*, px, App, Context, Window};
use openutau_core::util::path_manager::PathManager;
use openutau_doc::{DocSender, Notification};

use super::widgets::{button, label, text_line_height, text_width, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const MARGIN: f32 = 10.0;
const TEXT_MARGIN: f32 = 20.0;
const TEXT_MAX_WIDTH: f32 = 560.0;
const BUTTON_ROW_HEIGHT: f32 = 50.0;
const BUTTON_MARGIN_X: f32 = 15.0;
const BUTTON_MIN_WIDTH: f32 = 80.0;
const BUTTON_PADDING_X: f32 = 4.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExeType {
    Resampler,
    Wavtool,
}

pub struct ExeSetupDialog {
    look: Look,
    file: PathBuf,
    lines: Vec<String>,
    sender: DocSender,
}

pub fn open(owner: &Window, cx: &mut App, look: Look, file: PathBuf, sender: DocSender) {
    let message = look.get("exesetup.installing").replace("{0}", &file.to_string_lossy());
    let lines = super::message_box::wrap(owner, &message, look.family, TEXT_MAX_WIDTH);
    let lines_width = lines.iter().map(|line| text_width(owner, line.trim_end(), FONT_SIZE, look.family).ceil()).fold(0.0, f32::max);
    let text_height: f32 = lines.iter().map(|line| text_line_height(line, FONT_SIZE)).sum();
    let buttons_width: f32 = [look.get("exesetup.resampler"), look.get("exesetup.wavtool")]
        .iter()
        .map(|caption| {
            let width = text_width(owner, caption, FONT_SIZE, look.family) + 2.0 * BUTTON_PADDING_X;
            width.ceil().max(BUTTON_MIN_WIDTH) + 2.0 * BUTTON_MARGIN_X
        })
        .sum();
    let width = (lines_width + 2.0 * TEXT_MARGIN).max(buttons_width) + 2.0 * MARGIN;
    let height = text_height + 2.0 * TEXT_MARGIN + BUTTON_ROW_HEIGHT + 2.0 * MARGIN;
    let options = DialogOptions { title: look.get("exesetup.title"), size: (width, height), resizable: true, placement: Placement::CenterOwner };
    super::open_dialog(owner, cx, options, move |_, _| ExeSetupDialog { look, file, lines, sender });
}

/// `ExeInstaller.Install`: overwrites a file of the same name.
pub fn install(file: &Path, exe_type: ExeType, sender: &DocSender) -> Result<()> {
    let file_name = file.file_name().context("The file has no name")?;
    let folder = match exe_type {
        ExeType::Resampler => PathManager::inst().resamplers_path(),
        ExeType::Wavtool => PathManager::inst().wavtools_path(),
    };
    std::fs::create_dir_all(&folder)?;
    std::fs::copy(file, folder.join(file_name)).with_context(|| format!("Failed to copy {}", file.display()))?;
    sender.post(Notification::SingersChanged);
    sender.post(Notification::ProgressBar { progress: 0.0, info: format!("Installed {}", file_name.to_string_lossy()) });
    Ok(())
}

impl ExeSetupDialog {
    fn install_as(&mut self, exe_type: ExeType, window: &mut Window) {
        if let Err(e) = install(&self.file, exe_type, &self.sender) {
            log::error!("Failed to install {}: {e:#}", self.file.display());
            self.sender.post(Notification::error_with(e.to_string(), &e));
        }
        super::close(window);
    }
}

impl Render for ExeSetupDialog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        let text = div().flex().flex_col().children(self.lines.iter().map(|line| label(line.clone(), FONT_SIZE, theme.foreground)));
        let install_button = |id: &'static str, key: &'static str, exe_type: ExeType, cx: &mut Context<Self>| {
            let on_click: ClickHandler = Box::new(cx.listener(move |this, _, window, _| this.install_as(exe_type, window)));
            button(id, look.get(key), true, &look, on_click).min_w(px(BUTTON_MIN_WIDTH)).mx(px(BUTTON_MARGIN_X))
        };
        let buttons = div()
            .h(px(BUTTON_ROW_HEIGHT))
            .flex_none()
            .flex()
            .justify_center()
            .items_center()
            .child(install_button("resampler", "exesetup.resampler", ExeType::Resampler, cx))
            .child(install_button("wavtool", "exesetup.wavtool", ExeType::Wavtool, cx));
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .p(px(MARGIN))
            .flex()
            .flex_col()
            .child(div().flex_1().flex().items_center().justify_center().p(px(TEXT_MARGIN)).child(text))
            .child(buttons)
    }
}
