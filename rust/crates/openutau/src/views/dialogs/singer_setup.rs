//! `SingerSetupDialog` and `SingerSetupViewModel`: installs a voicebank archive in up to three
//! steps, choosing the encoding of the archive's file names, then of its text files, then the
//! singer type when the archive's character.yaml doesn't name one.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use anyhow::Result;
use encoding_rs::{Encoding, BIG5, EUC_KR, GBK, MACINTOSH, SHIFT_JIS, UTF_8, WINDOWS_1252};
use gpui::{div, prelude::*, px, App, Context, SharedString, Window};
use openutau_classic::installer::VoicebankInstaller;
use openutau_classic::text;
use openutau_classic::voicebank_config::VoicebankConfig;
use openutau_core::util::path_manager::PathManager;
use openutau_doc::{DocSender, Notification};

use super::drop_down::{self, DropDown};
use super::widgets::{button, combo_box, label, row_label, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::theme::UiFont;

const WIDTH: f32 = 600.0;
const HEIGHT: f32 = 400.0;
const BAR_HEIGHT: f32 = 40.0;
const MARGIN: f32 = 10.0;
const SPACING: f32 = 10.0;
const COMBO_WIDTH: f32 = 240.0;
const TYPE_LABEL_WIDTH: f32 = 120.0;
const ITEM_HEIGHT: f32 = 24.0;
const ITEM_PADDING: f32 = 4.0;
/// Lines shown of each text file.
const MAX_PREVIEW_LINES: usize = 256;
const SINGER_TYPES: [&str; 3] = ["utau", "enunu", "diffsinger"];

/// `Encodings` with their .NET `EncodingName`.
fn encodings() -> [(&'static Encoding, &'static str); 7] {
    [
        (SHIFT_JIS, "Japanese (Shift-JIS)"),
        (UTF_8, "Unicode (UTF-8)"),
        (GBK, "Chinese Simplified (GB2312)"),
        (BIG5, "Chinese Traditional (Big5)"),
        (EUC_KR, "Korean"),
        (WINDOWS_1252, "Western European (Windows)"),
        (MACINTOSH, "Western European (Mac)"),
    ]
}

fn open_archive(path: &Path) -> Result<zip::ZipArchive<File>> {
    Ok(zip::ZipArchive::new(File::open(path)?)?)
}

/// The entry names decoded with `encoding`, with forward slashes.
pub fn archive_entries(path: &Path, encoding: &'static Encoding) -> Result<Vec<String>> {
    let mut archive = open_archive(path)?;
    let mut keys = Vec::with_capacity(archive.len());
    for index in 0..archive.len() {
        let entry = archive.by_index_raw(index)?;
        keys.push(text::decode(entry.name_raw(), encoding).replace('\\', "/"));
    }
    Ok(keys)
}

fn is_encrypted(path: &Path) -> Result<bool> {
    let mut archive = open_archive(path)?;
    for index in 0..archive.len() {
        if archive.by_index_raw(index)?.encrypted() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn load_character_yaml(path: &Path) -> Result<Option<VoicebankConfig>> {
    let mut archive = open_archive(path)?;
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let name = String::from_utf8_lossy(entry.name_raw()).into_owned();
        if name.rsplit(['/', '\\']).next() == Some("character.yaml") {
            let mut bytes = Vec::new();
            entry.read_to_end(&mut bytes)?;
            return VoicebankConfig::load_str(&text::decode(&bytes, UTF_8));
        }
    }
    Ok(None)
}

/// `RefreshTextItems`: every character.txt and oto.ini, each under a header line, with up to
/// 256 of its non-blank lines and "..." when more follow.
pub fn text_items(path: &Path, archive_encoding: &'static Encoding, text_encoding: &'static Encoding) -> Result<Vec<String>> {
    let mut archive = open_archive(path)?;
    let mut items = Vec::new();
    for index in 0..archive.len() {
        let mut entry = archive.by_index(index)?;
        let key = text::decode(entry.name_raw(), archive_encoding);
        if !key.ends_with("character.txt") && !key.ends_with("oto.ini") {
            continue;
        }
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes)?;
        let content = text::decode(&bytes, text_encoding);
        let lines = text::lines(&content);
        items.push(format!("------ {} ------", key.replace('\\', "/")));
        let mut read = 0;
        let mut shown = 0;
        while shown < MAX_PREVIEW_LINES && read < lines.len() {
            let line = lines[read];
            read += 1;
            if !line.trim().is_empty() {
                items.push(line.to_string());
                shown += 1;
            }
        }
        if read < lines.len() {
            items.push("...".to_string());
        }
    }
    Ok(items)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Combo {
    ArchiveEncoding,
    TextEncoding,
    SingerType,
}

pub struct SingerSetupDialog {
    look: Look,
    archive: PathBuf,
    step: usize,
    text_items: Vec<String>,
    archive_encoding: &'static Encoding,
    text_encoding: &'static Encoding,
    missing_info: bool,
    singer_type: usize,
    popup: Option<Combo>,
    combo_probe: BoundsCell,
    list_scroll: gpui::ScrollHandle,
    sender: DocSender,
}

/// Opens the dialog for a .zip, .rar or .uar archive. An encrypted archive is refused with an error.
pub fn open(owner: &Window, cx: &mut App, look: Look, archive: PathBuf, sender: DocSender) -> Result<()> {
    if is_encrypted(&archive)? {
        anyhow::bail!("Encrypted archive file isn't supported");
    }
    let config = load_character_yaml(&archive)?;
    let missing_info = config.as_ref().and_then(|c| c.singer_type.as_deref()).unwrap_or("").is_empty();
    let text_encoding = config
        .as_ref()
        .and_then(|c| c.text_file_encoding.as_deref())
        .filter(|name| !name.is_empty())
        .and_then(text::encoding_for_name)
        .unwrap_or(SHIFT_JIS);
    let mut dialog = SingerSetupDialog {
        look,
        archive,
        step: 0,
        text_items: Vec::new(),
        archive_encoding: SHIFT_JIS,
        text_encoding,
        missing_info,
        singer_type: 0,
        popup: None,
        combo_probe: Default::default(),
        list_scroll: gpui::ScrollHandle::new(),
        sender,
    };
    dialog.refresh_items();
    let options = DialogOptions { title: look.get("singersetup.title"), size: (WIDTH, HEIGHT), resizable: true, placement: Placement::CenterScreen };
    super::open_dialog(owner, cx, options, move |_, _| dialog);
    Ok(())
}

impl SingerSetupDialog {
    fn refresh_items(&mut self) {
        let items = match self.step {
            0 => archive_entries(&self.archive, self.archive_encoding),
            1 => text_items(&self.archive, self.archive_encoding, self.text_encoding),
            _ => return,
        };
        match items {
            Ok(items) => self.text_items = items,
            Err(e) if self.step == 1 => {
                self.sender.post(Notification::error_with(e.to_string(), &e));
                self.set_step(0);
            }
            Err(e) => log::error!("Failed to read {}: {e:#}", self.archive.display()),
        }
    }

    fn set_step(&mut self, step: usize) {
        self.step = step;
        self.popup = None;
        self.refresh_items();
    }

    fn select(&mut self, combo: Combo, index: usize) {
        match combo {
            Combo::ArchiveEncoding => self.archive_encoding = encodings()[index].0,
            Combo::TextEncoding => self.text_encoding = encodings()[index].0,
            Combo::SingerType => self.singer_type = index,
        }
        self.popup = None;
        self.refresh_items();
    }

    /// `Install` runs in the background; the dialog closes at once.
    fn install(&mut self, window: &mut Window) {
        let archive = self.archive.clone();
        let (archive_encoding, text_encoding) = (self.archive_encoding, self.text_encoding);
        let singer_type = SINGER_TYPES[self.singer_type];
        let sender = self.sender.clone();
        let succeeded = self.look.get("singersetup.succeeded");
        let failed = self.look.get("singersetup.failed");
        std::thread::spawn(move || {
            let progress_sender = sender.clone();
            let progress = move |progress: f64, info: &str| {
                progress_sender.post(Notification::ProgressBar { progress, info: info.to_string() });
            };
            let installed = VoicebankInstaller::new(PathManager::inst().singers_install_path(), &progress, archive_encoding, text_encoding)
                .and_then(|mut installer| installer.install(&archive, singer_type));
            let info = if installed.is_ok() { succeeded } else { failed };
            sender.post(Notification::ProgressBar { progress: 0.0, info: info.to_string() });
            sender.post(Notification::SingersChanged);
            if let Err(e) = installed {
                log::error!("Failed to install singer {}: {e:#}", archive.display());
                sender.post(Notification::error_with(failed, format!("{e:#}")));
            }
        });
        super::close(window);
    }

    fn combo_items(&self, combo: Combo) -> (Vec<SharedString>, Option<usize>) {
        match combo {
            Combo::ArchiveEncoding | Combo::TextEncoding => {
                let selected = if combo == Combo::ArchiveEncoding { self.archive_encoding } else { self.text_encoding };
                let names = encodings().iter().map(|(_, name)| SharedString::from(*name)).collect();
                (names, encodings().iter().position(|(e, _)| *e == selected))
            }
            Combo::SingerType => (SINGER_TYPES.iter().map(|t| SharedString::from(*t)).collect(), Some(self.singer_type)),
        }
    }

    fn render_combo(&self, combo: Combo, cx: &mut Context<Self>) -> impl IntoElement {
        let (items, selected) = self.combo_items(combo);
        let text = selected.and_then(|i| items.get(i)).map_or_else(String::new, |s| s.to_string());
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.popup = if this.popup == Some(combo) { None } else { Some(combo) };
            cx.notify();
        }));
        combo_box("combo", &text, true, &self.look, self.combo_probe.clone(), on_click).w(px(COMBO_WIDTH))
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let combo = self.popup?;
        let bounds = self.combo_probe.get()?;
        let (items, selected) = self.combo_items(combo);
        let entity = cx.entity().downgrade();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let _ = entity.update(cx, |this, cx| {
                this.select(combo, index);
                cx.notify();
            });
        });
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.popup = None);
        Some(drop_down::combo_list(window, bounds, items, selected, drop_down::MAX_HEIGHT, self.look, on_select, on_dismiss))
    }

    /// The top row: a prompt and the step's encoding combo box, at the right.
    fn render_encoding_bar(&self, prompt_key: &'static str, combo: Combo, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.look.theme;
        div()
            .h(px(BAR_HEIGHT))
            .p(px(MARGIN))
            .flex()
            .justify_end()
            .gap(px(SPACING))
            .child(label(self.look.get(prompt_key), FONT_SIZE, theme.foreground).mt(px(1.0)))
            .child(self.render_combo(combo, cx))
    }

    fn render_items(&self) -> impl IntoElement {
        let look = &self.look;
        let mut list = div()
            .id("text-items")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.list_scroll)
            .bg(look.list_background())
            .flex()
            .flex_col();
        for item in &self.text_items {
            list = list.child(
                div()
                    .flex_none()
                    .h(px(ITEM_HEIGHT))
                    .px(px(ITEM_PADDING))
                    .child(row_label(item.clone(), FONT_SIZE, look.theme.foreground, ITEM_HEIGHT)),
            );
        }
        div()
            .relative()
            .flex_1()
            .mx(px(MARGIN))
            .overflow_hidden()
            .child(list)
            .child(super::widgets::scroll_indicator(self.list_scroll.clone()))
    }

    /// The bottom row: Back at the left; a prompt and Next or Install at the right.
    fn render_buttons(&self, prompt_key: Option<&'static str>, cx: &mut Context<Self>) -> impl IntoElement {
        let look = &self.look;
        let theme = look.theme;
        let next = |cx: &mut Context<Self>| -> ClickHandler {
            Box::new(cx.listener(|this, _, _, cx| {
                this.set_step(this.step + 1);
                cx.notify();
            }))
        };
        let back: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.set_step(this.step - 1);
            cx.notify();
        }));
        let install: ClickHandler = Box::new(cx.listener(|this, _, window, _| this.install(window)));
        // Ids per page: a button under the pointer keeps the pressed look of the click that
        // turned the page when the next page has a button with the same id.
        let step = self.step;
        let finish = if self.step == 0 || (self.step == 1 && self.missing_info) {
            button(format!("next-{step}"), look.get("singersetup.next"), true, look, next(cx))
        } else {
            button("install", look.get("singersetup.install"), true, look, install)
        };
        let right = div()
            .flex()
            .gap(px(SPACING))
            .children(prompt_key.map(|key| label(look.get(key), FONT_SIZE, theme.foreground).mt(px(1.0))))
            .child(finish);
        div()
            .h(px(BAR_HEIGHT))
            .p(px(MARGIN))
            .flex()
            .justify_between()
            .child(if self.step > 0 { button(format!("back-{step}"), look.get("singersetup.back"), true, look, back).into_any_element() } else { div().into_any_element() })
            .child(right)
    }

    fn render_singer_type(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = self.look.theme;
        div()
            .flex_1()
            .mx(px(MARGIN))
            .flex()
            .items_start()
            .child(div().w(px(TYPE_LABEL_WIDTH)).child(label(self.look.get("singersetup.singertype"), FONT_SIZE, theme.foreground).mt(px(1.0))))
            .child(self.render_combo(Combo::SingerType, cx))
    }
}

impl Render for SingerSetupDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let look = self.look;
        let theme = look.theme;
        let page = div().size_full().flex().flex_col();
        let page = match self.step {
            0 => page
                .child(self.render_encoding_bar("singersetup.archivefileencoding", Combo::ArchiveEncoding, cx))
                .child(self.render_items())
                .child(self.render_buttons(Some("singersetup.archivefileencoding.prompt"), cx)),
            1 => page
                .child(self.render_encoding_bar("singersetup.textfileencoding", Combo::TextEncoding, cx))
                .child(self.render_items())
                .child(self.render_buttons(Some("singersetup.textfileencoding.prompt"), cx)),
            _ => page
                .child(
                    div()
                        .h(px(BAR_HEIGHT))
                        .p(px(MARGIN))
                        .child(label(look.get("singersetup.missinginfo"), FONT_SIZE, theme.foreground).mt(px(1.0))),
                )
                .child(self.render_singer_type(cx))
                .child(self.render_buttons(None, cx)),
        };
        div()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .on_mouse_down(
                gpui::MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    if this.popup.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .child(page)
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    fn write_zip(path: &Path, entries: &[(&str, &[u8])]) {
        let mut zip = zip::ZipWriter::new(File::create(path).unwrap());
        let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        for (name, content) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(content).unwrap();
        }
        zip.finish().unwrap();
    }

    #[test]
    fn text_items_show_non_blank_lines_under_a_header() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.zip");
        write_zip(&path, &[("bank/character.txt", b"name=test\r\n\r\nimage=a.bmp\r\n"), ("bank/a.wav", b"RIFF")]);

        let items = text_items(&path, SHIFT_JIS, SHIFT_JIS).unwrap();

        assert_eq!(items, ["------ bank/character.txt ------", "name=test", "image=a.bmp"]);
    }

    #[test]
    fn text_items_stop_after_256_lines() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.zip");
        let oto: String = (0..300).map(|i| format!("{i}.wav=a,0,0,0,0,0\n")).collect();
        write_zip(&path, &[("oto.ini", oto.as_bytes())]);

        let items = text_items(&path, SHIFT_JIS, SHIFT_JIS).unwrap();

        assert_eq!(items.len(), 1 + 256 + 1);
        assert_eq!(items.last().unwrap(), "...");
    }

    #[test]
    fn character_yaml_is_found_in_a_folder() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bank.zip");
        write_zip(&path, &[("bank/character.yaml", b"singer_type: diffsinger\ntext_file_encoding: utf-8\n")]);

        let config = load_character_yaml(&path).unwrap().unwrap();

        assert_eq!(config.singer_type.as_deref(), Some("diffsinger"));
        assert_eq!(config.text_file_encoding.as_deref(), Some("utf-8"));
    }
}
