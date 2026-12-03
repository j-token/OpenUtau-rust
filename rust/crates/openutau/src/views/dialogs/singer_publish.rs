//! `SingerPublishDialog` and `SingerPublishViewModel`: packs a voicebank folder into a zip,
//! skipping the file types of a gitignore list, or copies a single file singer.

use std::ops::Range;
use std::path::{Path, PathBuf};

use futures::StreamExt;
use gpui::{
    canvas, div, prelude::*, px, App, Bounds, Context, ElementInputHandler, EntityInputHandler, FocusHandle, KeyDownEvent,
    MouseButton, MouseDownEvent, Pixels, Point, UTF16Selection, Window,
};
use openutau_classic::installer::Progress;
use openutau_classic::publisher::VoicebankPublisher;
use openutau_core::ustx::SingerRef;
use openutau_core::util::preferences;
use openutau_doc::Notification;

use super::singers::Notify;
use super::text_box::{TextBox, TextBoxKey};
use super::widgets::{bounds_probe, button, centered, check_box, label, row_label, BoundsCell, ClickHandler, Look, FONT_SIZE};
use super::{DialogOptions, Placement};
use crate::file_dialog::FileType;
use crate::theme::UiFont;

const SIZE: (f32, f32) = (500.0, 500.0);
const MARGIN: f32 = 5.0;
const CHECK_ROW_MARGIN: f32 = 4.0;
const CHECK_ROW_HEIGHT: f32 = 25.0;
/// Measured on the original: the TextBlock starts 4 px after the 20 px box.
const CHECK_TEXT_GAP: f32 = 4.0;
const CHECK_BOX_SIZE: f32 = 20.0;
const IGNORES_HEIGHT: f32 = 300.0;
/// The TextBox style's bottom margin.
const BOX_MARGIN_BOTTOM: f32 = 4.0;
const PUBLISH_MARGIN_TOP: f32 = 10.0;

/// `FilePicker.ZIP`.
const ZIP: FileType = FileType { name: "ZIP", extensions: &["zip"] };

pub struct SingerPublishDialog {
    look: Look,
    singer: SingerRef,
    use_ignore: bool,
    ignore_types: TextBox,
    box_probe: BoundsCell,
    focus: FocusHandle,
    notify: Notify,
}

/// `OnPublish` of the singers dialog.
pub fn open(owner: &Window, cx: &mut App, look: Look, singer: SingerRef, notify: Notify) {
    let options = DialogOptions { title: look.get("singers.publish"), size: SIZE, resizable: true, placement: Placement::CenterScreen };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        let prefs = preferences::get();
        let dialog = SingerPublishDialog {
            look,
            singer,
            use_ignore: prefs.voicebank_publish_use_ignore,
            ignore_types: TextBox::multiline(&prefs.voicebank_publish_ignores),
            box_probe: BoundsCell::default(),
            focus,
            notify,
        };
        drop(prefs);
        dialog
    });
}

/// `SingerPublishViewModel.Publish`, off the UI thread: a folder is zipped, a file copied.
fn publish(singer: &SingerRef, ignores: Option<&str>, output: &Path, progress: &Progress) -> anyhow::Result<()> {
    let location = PathBuf::from(singer.location());
    if location.is_dir() {
        VoicebankPublisher::new(progress, ignores).publish(singer.as_ref(), output)
    } else if location.is_file() {
        std::fs::copy(&location, output)?;
        Ok(())
    } else {
        Ok(())
    }
}

impl SingerPublishDialog {
    fn publish_clicked(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let location = PathBuf::from(self.singer.location());
        let suffix = location.is_file().then(|| location.extension().map(|e| e.to_string_lossy().into_owned())).flatten();
        // A file singer saves with its own suffix. `FileType` holds static names, so the few
        // bytes of this one are leaked.
        let file_type = match suffix {
            Some(suffix) => {
                let name: &'static str = Box::leak(suffix.to_uppercase().into_boxed_str());
                let extension: &'static str = Box::leak(suffix.into_boxed_str());
                FileType { name, extensions: Box::leak(Box::new([extension])) }
            }
            None => ZIP,
        };
        let picked = crate::file_dialog::save_file(window, self.look.get("singers.publish"), None, None, &file_type);
        let entity = cx.entity().downgrade();
        let window_handle = window.window_handle();
        cx.spawn(async move |_, cx| {
            let Some(output) = picked.await else {
                return;
            };
            let _ = window_handle.update(cx, |_, window, cx| {
                let _ = entity.update(cx, |this, cx| this.publish_to(output, window, cx));
            });
        })
        .detach();
    }

    /// `Publish`: saves the choice in the preferences, closes the dialog and publishes in the
    /// background with the progress in the main window's bar.
    fn publish_to(&mut self, output: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        {
            let mut prefs = preferences::get_mut();
            prefs.voicebank_publish_use_ignore = self.use_ignore;
            if self.use_ignore {
                prefs.voicebank_publish_ignores = self.ignore_types.text.clone();
            }
        }
        preferences::save();
        let singer = self.singer.clone();
        let ignores = self.use_ignore.then(|| self.ignore_types.text.clone());
        let notify = self.notify.clone();
        let (progress_sender, mut progress) = futures::channel::mpsc::unbounded::<(f64, String)>();
        let work = cx.background_spawn(async move {
            let report = move |value: f64, info: &str| {
                let _ = progress_sender.unbounded_send((value, info.to_string()));
            };
            publish(&singer, ignores.as_deref(), &output, &report)
        });
        cx.spawn(async move |_, cx| {
            while let Some((value, info)) = progress.next().await {
                let notify = notify.clone();
                let _ = cx.update(|cx| notify(Notification::ProgressBar { progress: value, info }, cx));
            }
            let result = work.await;
            let _ = cx.update(|cx| {
                if let Err(e) = result {
                    log::error!("Failed to publish singer: {e:#}");
                    notify(Notification::error_with(e.to_string(), &e), cx);
                }
                notify(Notification::ProgressBar { progress: 0.0, info: String::new() }, cx);
            });
        })
        .detach();
        super::close(window);
    }

    fn on_key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        if !self.ignore_types.focused {
            return;
        }
        if self.ignore_types.key(event, cx) != TextBoxKey::Ignored {
            cx.stop_propagation();
            cx.notify();
        }
    }
}

impl EntityInputHandler for SingerPublishDialog {
    fn text_for_range(&mut self, range: Range<usize>, adjusted_range: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        Some(self.ignore_types.text_for_range_utf16(range, adjusted_range))
    }

    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(self.ignore_types.selection_utf16())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.ignore_types.marked_range_utf16()
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.ignore_types.unmark_text();
        cx.notify();
    }

    fn replace_text_in_range(&mut self, range: Option<Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.ignore_types.replace_text_in_range(range, text);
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
        self.ignore_types.replace_and_mark_text_in_range(range, new_text, new_selected_range);
        cx.notify();
    }

    fn bounds_for_range(&mut self, range_utf16: Range<usize>, element_bounds: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        Some(self.ignore_types.bounds_for_range_utf16(range_utf16, element_bounds, window, &self.look))
    }

    fn character_index_for_point(&mut self, _: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        None
    }
}

impl Render for SingerPublishDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;

        let toggle: ClickHandler = Box::new(cx.listener(|this, _, _, cx| {
            this.use_ignore = !this.use_ignore;
            if !this.use_ignore {
                this.ignore_types.focused = false;
            }
            cx.notify();
        }));
        // The check box's own "Use file type ignoring" content is not shown by the app's
        // 20 px CheckBox template, so only the TextBlock beside it reads.
        let check_row = div()
            .id("use-ignore")
            .m(px(CHECK_ROW_MARGIN))
            .h(px(CHECK_ROW_HEIGHT))
            .flex()
            .items_start()
            .child(
                check_box("use-ignore-check", self.use_ignore, &look, Box::new(|_, _, _| {}))
                    .mt(px(centered(CHECK_ROW_HEIGHT, CHECK_BOX_SIZE)))
                    .mr(px(CHECK_TEXT_GAP)),
            )
            .child(row_label(look.get("singers.publish.useignore"), FONT_SIZE, theme.foreground, CHECK_ROW_HEIGHT))
            .on_click(toggle);

        let box_width = self.box_probe.get().map_or(SIZE.0 - 2.0 * MARGIN, |bounds| f32::from(bounds.size.width));
        let mut ignores = div()
            .id("ignore-types")
            .relative()
            .h(px(IGNORES_HEIGHT))
            .mb(px(BOX_MARGIN_BOTTOM))
            .child(self.ignore_types.render_multiline(window, &look, box_width, theme.system_accent))
            .child(bounds_probe(self.box_probe.clone()));
        if self.use_ignore {
            ignores = ignores.on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, event: &MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    let Some(bounds) = this.box_probe.get() else {
                        return;
                    };
                    let position = event.position - bounds.origin;
                    let look = this.look;
                    this.ignore_types.click_multiline(f32::from(position.x), f32::from(position.y), f32::from(bounds.size.width), window, &look);
                    cx.notify();
                }),
            );
        } else {
            ignores = ignores.child(div().absolute().inset_0().bg(crate::theme::with_opacity(theme.palette.background_disabled, 0.5)));
        }
        if self.ignore_types.focused {
            let entity = cx.entity();
            let focus = self.focus.clone();
            ignores = ignores.child(
                canvas(|_, _, _| {}, move |bounds, _, window, cx| window.handle_input(&focus, ElementInputHandler::new(bounds, entity), cx))
                    .absolute()
                    .size_full(),
            );
        }

        let publish: ClickHandler = Box::new(cx.listener(|this, _, window, cx| this.publish_clicked(window, cx)));
        let publish = div().flex().mt(px(PUBLISH_MARGIN_TOP)).child(button("publish", look.get("singers.publish.publish"), true, &look, publish));

        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key_down))
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .overflow_hidden()
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.ignore_types.focused = false;
                    cx.notify();
                }),
            )
            .child(
                div()
                    .m(px(MARGIN))
                    .flex()
                    .flex_col()
                    .child(label(look.get("singers.publish.description"), FONT_SIZE, theme.foreground))
                    .child(check_row)
                    .child(label(look.get("singers.publish.ignoretypes"), FONT_SIZE, theme.foreground))
                    .child(ignores)
                    .child(publish),
            )
    }
}
