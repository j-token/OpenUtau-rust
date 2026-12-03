//! `PreferencesDialog` and `PreferencesViewModel`: a drawer of nine pages on the left and the
//! selected page on the right. Every change is written to the preferences file at once, as
//! the view model's `PersistOn` subscriptions do, and reported to the main window.

use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

use gpui::{
    div, point, prelude::*, px, size, AnyElement, App, Bounds, Context, FocusHandle, MouseButton, MouseDownEvent,
    MouseMoveEvent, PathPromptOptions, ScrollHandle, SharedString, Window,
};
use openutau_audio::audio::AudioOutputDevice;
use openutau_classic::singer_manager::SingerManager;
use openutau_core::util::path_manager::PathManager;
use openutau_core::util::preferences::{self, SerializablePreferences};

use super::drop_down::{self, DropDown};
use super::widgets::{
    self, button, check_box, combo_box, label, row_label, slider, slider_value_at,
    text_line_height, toggle_switch, BoundsCell, ClickHandler, Look, CONTROL_HEIGHT, FONT_SIZE, TOGGLE_HEIGHT,
};
use crate::i18n::{Strings, REGISTERED_LANGUAGES};
use crate::theme::{Theme, UiFont};

const WIDTH: f32 = 700.0;
const HEIGHT: f32 = 460.0;
const DRAWER_WIDTH: f32 = 150.0;
const DRAWER_ITEM_HEIGHT: f32 = 48.0;
const DRAWER_ITEM_PADDING_X: f32 = 16.0;
const PAGE_MARGIN: f32 = 10.0;
const SPACING: f32 = 4.0;
const RESTART_NOTE_SIZE: f32 = 11.0;
const PATH_TEXT_SIZE: f32 = 11.0;
const PATH_PADDING_X: f32 = 5.0;
/// `Button` in a path row: 4 px padding around its text, and at least 50 px wide.
const BUTTON_PADDING_X: f32 = 4.0;
const BUTTON_MIN_WIDTH: f32 = 50.0;
const DROP_DOWN_MAX_HEIGHT: f32 = 504.0;
const FONT_DROP_DOWN_MAX_HEIGHT: f32 = 320.0;

const PAGES: [&str; 9] = [
    "prefs.general",
    "prefs.playback",
    "prefs.paths",
    "prefs.editing",
    "prefs.rendering",
    "prefs.appearance",
    "prefs.utau",
    "prefs.diffsinger",
    "prefs.advanced",
];

/// `ActiveLyricsHelper.Available`, by class name.
const LYRICS_HELPERS: [&str; 16] = [
    "HiraganaLyricsHelper",
    "PinyinLyricsHelper",
    "JyutpingLyricsHelper",
    "ArpabetG2pLyricsHelper",
    "ArpabetPlusG2pLyricsHelper",
    "FilipinoG2pLyricsHelper",
    "FrenchG2pLyricsHelper",
    "FrenchMillefeuilleG2pLyricsHelper",
    "GermanG2pLyricsHelper",
    "GermanMarzipanG2pLyricsHelper",
    "ItalianG2pLyricsHelper",
    "PortugueseG2pLyricsHelper",
    "RussianG2pLyricsHelper",
    "SpanishG2pLyricsHelper",
    "KoreanG2pLyricsHelper",
    "UkrainianG2pLyricsHelper",
];
/// `Renderers.getRendererOptions()`.
const RENDERERS: [&str; 3] = ["WORLDLINE-R", "WORLDLINE-R1.1", "CLASSIC"];
const MERGE_PHRASES_SECS: [&str; 5] = ["Auto", "2.5", "5", "7.5", "10"];
const DIFFSINGER_STEPS: [i32; 9] = [2, 5, 10, 20, 50, 100, 200, 500, 1000];

/// `Onnx.getRunnerOptions()` on this OS.
fn onnx_runners() -> &'static [&'static str] {
    if cfg!(windows) {
        &["CPU", "DirectML"]
    } else if cfg!(target_os = "macos") {
        &["CPU", "WebGPU"]
    } else {
        &["CPU", "CUDA"]
    }
}

/// `CultureInfo.NativeName` of the languages App.axaml registers.
fn native_name(culture: &str) -> &str {
    match culture {
        "en-US" => "English (United States)",
        "de-DE" => "Deutsch (Deutschland)",
        "es-ES" => "español (España)",
        "es-MX" => "español (México)",
        "fi-FI" => "suomi (Suomi)",
        "fr-FR" => "français (France)",
        "id-ID" => "Indonesia (Indonesia)",
        "it-IT" => "italiano (Italia)",
        "ja-JP" => "日本語 (日本)",
        "ko-KR" => "한국어(대한민국)",
        "nl-NL" => "Nederlands (Nederland)",
        "pl-PL" => "polski (Polska)",
        "pt-BR" => "português (Brasil)",
        "ru-RU" => "русский (Россия)",
        "vi-VN" => "Tiếng Việt (Việt Nam)",
        "zh-CN" => "中文（中国）",
        "zh-TW" => "中文（台灣）",
        "th-TH" => "ไทย (ไทย)",
        "tr-TR" => "Türkçe (Türkiye)",
        "uk-UA" => "українська (Україна)",
        other => other,
    }
}

fn logical_core_count() -> i32 {
    std::thread::available_parallelism().map_or(1, |n| n.get() as i32)
}

/// `PreferencesViewModel.SafeMaxThreadCount`.
fn safe_max_thread_count() -> i32 {
    8.min(logical_core_count() / 2)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Combo {
    Language,
    SortingOrder,
    Channel,
    AudioDevice,
    AudioBackEnd,
    LockStartTime,
    AutoScroll,
    LyricsHelper,
    OnnxRunner,
    GameBackend,
    MergePhrases,
    Theme,
    UiFontFamily,
    DegreeStyle,
    DefaultRenderer,
    OtoEditor,
    DiffSingerSteps,
    DiffSingerStepsVariance,
    DiffSingerStepsPitch,
}

impl Combo {
    fn items(self, look: &Look, font_families: &[String]) -> Vec<SharedString> {
        let keys = |keys: &[&'static str]| keys.iter().map(|key| SharedString::from(look.get(key))).collect();
        let names = |names: &[&str]| names.iter().map(|name| SharedString::from(name.to_string())).collect();
        let steps = || DIFFSINGER_STEPS.iter().map(|s| SharedString::from(s.to_string())).collect();
        match self {
            Combo::Language => REGISTERED_LANGUAGES.iter().map(|l| SharedString::from(native_name(l).to_string())).collect(),
            Combo::SortingOrder => std::iter::once(SharedString::from(look.get("languages.invariant")))
                .chain(REGISTERED_LANGUAGES.iter().map(|l| SharedString::from(native_name(l).to_string())))
                .collect(),
            Combo::Channel => keys(&["prefs.channel.stable", "prefs.channel.beta", "prefs.channel.alpha"]),
            Combo::AudioDevice | Combo::Theme => Vec::new(),
            Combo::AudioBackEnd => keys(&[
                "prefs.playback.backend.auto",
                "prefs.playback.backend.mini",
                "prefs.playback.backend.sdl3",
            ]),
            Combo::LockStartTime => keys(&[
                "prefs.playback.lockstarttime.off",
                "prefs.playback.lockstarttime.on",
                "prefs.playback.lockstarttime.onlycursor",
            ]),
            Combo::AutoScroll => keys(&[
                "prefs.playback.autoscrollmode.off",
                "prefs.playback.autoscrollmode.stationarycursor",
                "prefs.playback.autoscrollmode.pagescroll",
            ]),
            Combo::LyricsHelper => names(&LYRICS_HELPERS),
            Combo::OnnxRunner => names(onnx_runners()),
            Combo::GameBackend => names(&["ONNX", "GGML"]),
            Combo::MergePhrases => names(&MERGE_PHRASES_SECS),
            Combo::UiFontFamily => font_families.iter().map(|f| SharedString::from(f.clone())).collect(),
            Combo::DegreeStyle => keys(&[
                "prefs.appearance.degree.off",
                "prefs.appearance.degree.solfege",
                "prefs.appearance.degree.numbered",
            ]),
            Combo::DefaultRenderer => names(&RENDERERS),
            Combo::OtoEditor => names(&["OpenUtau", "vLabeler", "setParam"]),
            Combo::DiffSingerSteps | Combo::DiffSingerStepsVariance | Combo::DiffSingerStepsPitch => steps(),
        }
    }

    fn selected(self, prefs: &SerializablePreferences, font_families: &[String]) -> Option<usize> {
        let position = |list: &[&str], value: &str| list.iter().position(|item| *item == value);
        let steps = |value: i32| DIFFSINGER_STEPS.iter().position(|s| *s == value);
        match self {
            Combo::Language => position(REGISTERED_LANGUAGES, &prefs.language),
            Combo::SortingOrder => match prefs.sorting_order.as_deref() {
                None => position(REGISTERED_LANGUAGES, &prefs.language).map(|i| i + 1),
                Some("") => Some(0),
                Some(order) => position(REGISTERED_LANGUAGES, order).map(|i| i + 1),
            },
            Combo::Channel => Some(match prefs.channel.as_str() {
                "beta" => 1,
                "alpha" => 2,
                _ => 0,
            }),
            Combo::AudioDevice | Combo::Theme => None,
            Combo::AudioBackEnd => Some(prefs.audio_back_end as usize).filter(|i| *i < 3),
            Combo::LockStartTime => usize::try_from(prefs.lock_start_time).ok().filter(|i| *i < 3),
            Combo::AutoScroll => usize::try_from(prefs.playback_auto_scroll).ok().filter(|i| *i < 3),
            Combo::LyricsHelper => position(&LYRICS_HELPERS, &prefs.lyric_helper).or(Some(0)),
            Combo::OnnxRunner => position(onnx_runners(), &prefs.onnx_runner).or(Some(0)),
            Combo::GameBackend => Some(if prefs.game_backend == "ggml" { 1 } else { 0 }),
            Combo::MergePhrases => {
                let text = if prefs.merge_phrases_sec == 0.0 { "Auto".to_string() } else { prefs.merge_phrases_sec.to_string() };
                Some(position(&MERGE_PHRASES_SECS, &text).unwrap_or(0))
            }
            Combo::UiFontFamily => font_families.iter().position(|f| f.eq_ignore_ascii_case(&prefs.ui_font_family)),
            Combo::DegreeStyle => usize::try_from(prefs.degree_style).ok().filter(|i| *i < 3),
            Combo::DefaultRenderer => position(&RENDERERS, &prefs.default_renderer).or(Some(0)),
            Combo::OtoEditor => usize::try_from(prefs.oto_editor).ok().filter(|i| *i < 3),
            Combo::DiffSingerSteps => steps(prefs.diff_singer_steps),
            Combo::DiffSingerStepsVariance => steps(prefs.diff_singer_steps_variance),
            Combo::DiffSingerStepsPitch => steps(prefs.diff_singer_steps_pitch),
        }
    }

    fn select(self, prefs: &mut SerializablePreferences, index: usize, font_families: &[String]) {
        let steps = DIFFSINGER_STEPS.get(index).copied();
        match self {
            Combo::Language => {
                if let Some(language) = REGISTERED_LANGUAGES.get(index) {
                    prefs.language = language.to_string();
                }
            }
            Combo::SortingOrder => {
                prefs.sorting_order = match index {
                    0 => Some(String::new()),
                    i => REGISTERED_LANGUAGES.get(i - 1).map(|l| l.to_string()),
                }
            }
            Combo::Channel => prefs.channel = ["stable", "beta", "alpha"][index.min(2)].to_string(),
            Combo::AudioDevice | Combo::Theme => {}
            Combo::AudioBackEnd => prefs.audio_back_end = index as u32,
            Combo::LockStartTime => prefs.lock_start_time = index as i32,
            Combo::AutoScroll => prefs.playback_auto_scroll = index as i32,
            Combo::LyricsHelper => prefs.lyric_helper = LYRICS_HELPERS[index].to_string(),
            Combo::OnnxRunner => prefs.onnx_runner = onnx_runners()[index].to_string(),
            Combo::GameBackend => prefs.game_backend = if index == 1 { "ggml" } else { "onnx" }.to_string(),
            Combo::MergePhrases => {
                let item = MERGE_PHRASES_SECS[index];
                prefs.merge_phrases_sec = if item == "Auto" { 0.0 } else { item.parse().unwrap_or(0.0) };
            }
            Combo::UiFontFamily => {
                if let Some(family) = font_families.get(index) {
                    prefs.ui_font_family = family.trim().to_string();
                }
            }
            Combo::DegreeStyle => prefs.degree_style = index as i32,
            Combo::DefaultRenderer => prefs.default_renderer = RENDERERS[index].to_string(),
            Combo::OtoEditor => prefs.oto_editor = index as i32,
            Combo::DiffSingerSteps => prefs.diff_singer_steps = steps.unwrap_or(prefs.diff_singer_steps),
            Combo::DiffSingerStepsVariance => {
                prefs.diff_singer_steps_variance = steps.unwrap_or(prefs.diff_singer_steps_variance)
            }
            Combo::DiffSingerStepsPitch => prefs.diff_singer_steps_pitch = steps.unwrap_or(prefs.diff_singer_steps_pitch),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Toggle {
    PlaySineWhenNoSinger,
    UseSystemDefaultDevice,
    InstallToAdditionalSingersPath,
    LoadDeepFolders,
    LyricsHelperBrackets,
    PreRender,
    SkipRenderingMutedTracks,
    ClearCacheOnQuit,
    UseUiFontForNotes,
    UseTrackColor,
    ShowPortrait,
    ShowIcon,
    ShowGhostNotes,
    RenderStatusInTrackBar,
    NoteHoverGlow,
    ShowPlaybackNoteHighlight,
    ShowPlaybackNoteBounce,
    ReduceAnimations,
    DetachPianoRoll,
    DiffSingerTensorCache,
    DiffSingerVarianceLocalPitchPatch,
    DiffSingerLangCodeHide,
    RememberMid,
    RememberUst,
    RememberVsqx,
}

impl Toggle {
    fn value(self, prefs: &mut SerializablePreferences) -> &mut bool {
        match self {
            Toggle::PlaySineWhenNoSinger => &mut prefs.play_sine_when_no_singer,
            Toggle::UseSystemDefaultDevice => &mut prefs.use_system_default_audio_device,
            Toggle::InstallToAdditionalSingersPath => &mut prefs.install_to_additional_singers_path,
            Toggle::LoadDeepFolders => &mut prefs.load_deep_folder_singer,
            Toggle::LyricsHelperBrackets => &mut prefs.lyrics_helper_brackets,
            Toggle::PreRender => &mut prefs.pre_render,
            Toggle::SkipRenderingMutedTracks => &mut prefs.skip_rendering_muted_tracks,
            Toggle::ClearCacheOnQuit => &mut prefs.clear_cache_on_quit,
            Toggle::UseUiFontForNotes => &mut prefs.use_ui_font_for_notes,
            Toggle::UseTrackColor => &mut prefs.use_track_color,
            Toggle::ShowPortrait => &mut prefs.show_portrait,
            Toggle::ShowIcon => &mut prefs.show_icon,
            Toggle::ShowGhostNotes => &mut prefs.show_ghost_notes,
            Toggle::RenderStatusInTrackBar => &mut prefs.render_status_in_track_bar,
            Toggle::NoteHoverGlow => &mut prefs.note_hover_glow,
            Toggle::ShowPlaybackNoteHighlight => &mut prefs.show_playback_note_highlight,
            Toggle::ShowPlaybackNoteBounce => &mut prefs.show_playback_note_bounce,
            Toggle::ReduceAnimations => &mut prefs.reduce_animations,
            Toggle::DetachPianoRoll => &mut prefs.detach_piano_roll,
            Toggle::DiffSingerTensorCache => &mut prefs.diff_singer_tensor_cache,
            Toggle::DiffSingerVarianceLocalPitchPatch => &mut prefs.diff_singer_variance_local_pitch_patch,
            Toggle::DiffSingerLangCodeHide => &mut prefs.diff_singer_lang_code_hide,
            Toggle::RememberMid => &mut prefs.remember_mid,
            Toggle::RememberUst => &mut prefs.remember_ust,
            Toggle::RememberVsqx => &mut prefs.remember_vsqx,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Fader {
    PlayPosMarkerMargin,
    MetronomeVolume,
    MetronomeHighFrequency,
    MetronomeLowFrequency,
    NumRenderThreads,
    DiffSingerDepth,
}

impl Fader {
    /// Minimum, maximum and `TickFrequency`.
    fn range(self) -> (f64, f64, f64) {
        match self {
            Fader::PlayPosMarkerMargin => (0.0, 1.0, 0.1),
            Fader::MetronomeVolume => (0.0, 100.0, 1.0),
            Fader::MetronomeHighFrequency => (20.0, 5000.0, 1.0),
            Fader::MetronomeLowFrequency => (20.0, 3000.0, 1.0),
            Fader::NumRenderThreads => (1.0, logical_core_count() as f64, 1.0),
            Fader::DiffSingerDepth => (0.0, 100.0, 1.0),
        }
    }

    fn value(self, prefs: &SerializablePreferences) -> f64 {
        match self {
            Fader::PlayPosMarkerMargin => prefs.play_pos_marker_margin,
            Fader::MetronomeVolume => prefs.metronome_volume as f64,
            Fader::MetronomeHighFrequency => prefs.metronome_high_frequency as f64,
            Fader::MetronomeLowFrequency => prefs.metronome_low_frequency as f64,
            Fader::NumRenderThreads => prefs.num_render_threads as f64,
            Fader::DiffSingerDepth => prefs.diff_singer_depth * 100.0,
        }
    }

    fn set(self, prefs: &mut SerializablePreferences, value: f64) {
        match self {
            Fader::PlayPosMarkerMargin => prefs.play_pos_marker_margin = value,
            Fader::MetronomeVolume => prefs.metronome_volume = value.round() as i32,
            Fader::MetronomeHighFrequency => prefs.metronome_high_frequency = value.round() as i32,
            Fader::MetronomeLowFrequency => prefs.metronome_low_frequency = value.round() as i32,
            Fader::NumRenderThreads => prefs.num_render_threads = value.round() as i32,
            Fader::DiffSingerDepth => prefs.diff_singer_depth = value / 100.0,
        }
    }

    /// The `StringFormat` of the value next to the slider.
    fn text(self, value: f64) -> String {
        match self {
            Fader::PlayPosMarkerMargin => format!("{value:.1}"),
            Fader::DiffSingerDepth => format!("{}%", value.round()),
            _ => format!("{}", value.round()),
        }
    }

    /// Right-clicking a metronome slider restores its default.
    fn default_on_right_click(self) -> Option<f64> {
        let defaults = SerializablePreferences::default();
        match self {
            Fader::MetronomeVolume => Some(defaults.metronome_volume as f64),
            Fader::MetronomeHighFrequency => Some(defaults.metronome_high_frequency as f64),
            Fader::MetronomeLowFrequency => Some(defaults.metronome_low_frequency as f64),
            _ => None,
        }
    }
}

/// `PreferencesViewModel.DecreaseUiScale` / `IncreaseUiScale`: 5 % steps within 75–200 %.
fn step_ui_scale(scale: f64, delta: f64) -> f64 {
    ((scale + delta) * 100.0).round_ties_even() / 100.0
}

fn clamp_ui_scale(scale: f64) -> f64 {
    scale.clamp(0.75, 2.0)
}

/// `{0:P0}` in the invariant culture.
fn percent_text(scale: f64) -> String {
    format!("{} %", (scale * 100.0).round())
}

pub type OnChanged = Rc<dyn Fn(&mut App)>;

/// The output's devices when the dialog opens and the `PlaybackManager` calls of the Playback
/// page. `select_device` reports its own failure, as the view model's
/// `ErrorMessageNotification` does.
pub struct AudioActions {
    pub output_devices: Vec<AudioOutputDevice>,
    pub device_number: i32,
    pub select_device: Rc<dyn Fn(&AudioOutputDevice, &mut App)>,
    pub play_test_sound: Rc<dyn Fn(&mut App)>,
    pub play_metronome_click: Rc<dyn Fn(&mut App)>,
}

struct OpenCombo {
    combo: Combo,
    x: f32,
    y: f32,
    width: f32,
}

pub struct PreferencesDialog {
    look: Look,
    page: usize,
    open_combo: Option<OpenCombo>,
    combo_bounds: HashMap<Combo, BoundsCell>,
    fader_bounds: HashMap<Fader, BoundsCell>,
    dragging: Option<Fader>,
    font_families: Vec<String>,
    scroll: ScrollHandle,
    focus: FocusHandle,
    on_changed: OnChanged,
    on_singers_refreshed: OnChanged,
    audio: AudioActions,
    audio_devices: Vec<AudioOutputDevice>,
    audio_device: Option<usize>,
    theme_names: Vec<String>,
}

/// `ThemeManager.GetAvailableThemes`.
fn available_themes() -> Vec<String> {
    let custom = crate::custom_theme::list_themes().into_iter().map(|(name, _)| name);
    ["Light".to_string(), "Dark".to_string()].into_iter().chain(custom).collect()
}

fn is_theme_editable(name: &str) -> bool {
    name != "Light" && name != "Dark"
}

/// `on_changed` follows every change of a preference; `on_singers_refreshed` follows the
/// singer search of the Refresh button, for `SingersRefreshedNotification`.
pub fn open(owner: &Window, cx: &mut App, look: Look, on_changed: OnChanged, on_singers_refreshed: OnChanged, mut audio: AudioActions) {
    let title = look.get("prefs.caption");
    let mut font_families = cx.text_system().all_font_names();
    font_families.sort();
    font_families.dedup();
    let audio_devices = std::mem::take(&mut audio.output_devices);
    let audio_device = audio_devices.iter().position(|device| device.device_number == audio.device_number);
    let options = super::DialogOptions { title, size: (WIDTH, HEIGHT), resizable: true, placement: super::Placement::CenterScreen };
    super::open_dialog(owner, cx, options, move |window, cx| {
        let focus = cx.focus_handle();
        window.focus(&focus);
        PreferencesDialog {
            look,
            page: 0,
            open_combo: None,
            combo_bounds: HashMap::new(),
            fader_bounds: HashMap::new(),
            dragging: None,
            font_families,
            scroll: ScrollHandle::new(),
            focus,
            on_changed,
            on_singers_refreshed,
            audio,
            audio_devices,
            audio_device,
            theme_names: available_themes(),
        }
    });
}

impl PreferencesDialog {
    /// Writes a change, saves the file and lets the main window pick it up.
    fn change(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut SerializablePreferences)) {
        edit(&mut preferences::get_mut());
        preferences::save();
        let prefs = preferences::get();
        self.look.theme = Theme::for_theme_name(&prefs.theme_name);
        self.look.strings = Strings::for_preferences(&prefs.language);
        drop(prefs);
        (self.on_changed)(cx);
        cx.notify();
    }

    fn heading(&self, key: &'static str, margin_top: f32) -> AnyElement {
        div().pt(px(margin_top)).child(label(self.look.get(key), FONT_SIZE, self.look.theme.foreground)).into_any_element()
    }

    fn restart_note(&self) -> AnyElement {
        let text = self.look.get("prefs.note.restart");
        div()
            .px(px(4.0))
            .text_size(px(RESTART_NOTE_SIZE))
            .line_height(px(text_line_height(text, RESTART_NOTE_SIZE)))
            .text_color(self.look.theme.foreground)
            .child(text)
            .into_any_element()
    }

    /// The device list is the output's, read when the dialog opened, as the view model does.
    fn combo_items(&self, combo: Combo) -> Vec<SharedString> {
        match combo {
            Combo::AudioDevice => self.audio_devices.iter().map(|device| SharedString::from(device.to_string())).collect(),
            Combo::Theme => self.theme_names.iter().map(|name| SharedString::from(name.clone())).collect(),
            _ => combo.items(&self.look, &self.font_families),
        }
    }

    fn combo_selected(&self, combo: Combo) -> Option<usize> {
        match combo {
            Combo::AudioDevice => self.audio_device,
            Combo::Theme => {
                let prefs = preferences::get();
                self.theme_names.iter().position(|name| *name == prefs.theme_name)
            }
            _ => combo.selected(&preferences::get(), &self.font_families),
        }
    }

    fn select_theme(&mut self, name: String, cx: &mut Context<Self>) {
        self.change(cx, |prefs| prefs.theme_name = name);
    }

    /// `OpenCustomThemeEditor`: the editor previews its colors on every window, this dialog
    /// included, and keeps the theme box locked until it closes.
    fn open_theme_editor(&mut self, cx: &mut Context<Self>) {
        let name = preferences::get().theme_name.clone();
        let Some(path) = crate::custom_theme::theme_path(&name) else {
            return;
        };
        let dialog = cx.entity().downgrade();
        let on_changed = self.on_changed.clone();
        let refresh: OnChanged = Rc::new(move |cx: &mut App| {
            let _ = dialog.update(cx, |this, cx| {
                this.look.theme = Theme::for_theme_name(&preferences::get().theme_name);
                cx.notify();
            });
            on_changed(cx);
        });
        super::theme_editor::open(cx, self.look, path, refresh);
        cx.notify();
    }

    /// `OnCustomThemeCreate`.
    fn create_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.look;
        let dialog = cx.entity().downgrade();
        let owner = window.window_handle();
        let on_finish: super::type_in::OnFinish = Box::new(move |name: String, _, cx: &mut App| {
            if name.is_empty() {
                cx.defer(move |cx| {
                    let _ = owner.update(cx, |_, window, cx| {
                        let text = look.get("prefs.appearance.customtheme.create.empty");
                        let title = look.get("prefs.appearance.customtheme.create.title");
                        super::message_box::show_modal(window, cx, look, text, title, Box::new(|_| {}));
                    });
                });
                return;
            }
            let yaml = crate::custom_theme::ThemeYaml { name: name.clone(), ..Default::default() };
            let path = PathManager::inst().themes_path().join(crate::custom_theme::file_name_for(&name));
            if let Err(e) = yaml.create(&path) {
                log::error!("Failed to write {}: {e:#}", path.display());
            }
            let _ = dialog.update(cx, |this, cx| {
                this.theme_names = available_themes();
                cx.notify();
            });
        });
        let options = super::type_in::TypeInOptions {
            title: look.get("prefs.appearance.customtheme.create.title"),
            text: "",
            prompt: Some(look.get("prefs.appearance.customtheme.create.prompt")),
            height: None,
        };
        super::type_in::open(window, cx, look, options, on_finish);
    }

    /// `OnCustomThemeDelete`: the theme before it in the list is selected after the file goes.
    fn delete_theme(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let look = self.look;
        let dialog = cx.entity().downgrade();
        let on_result: super::message_box::OnResult = Box::new(move |result, cx: &mut App| {
            if result != super::message_box::MessageBoxResult::Yes {
                return;
            }
            let _ = dialog.update(cx, |this, cx| {
                let name = preferences::get().theme_name.clone();
                let previous = this.theme_names.iter().take_while(|item| **item != name).last().cloned().unwrap_or_default();
                if let Some(path) = crate::custom_theme::theme_path(&name) {
                    if let Err(e) = std::fs::remove_file(&path) {
                        log::error!("Failed to delete {}: {e}", path.display());
                    }
                }
                this.theme_names = available_themes();
                this.select_theme(previous, cx);
            });
        });
        let text = look.get("prefs.appearance.customtheme.delete.message");
        let title = look.get("prefs.appearance.customtheme.delete.title");
        super::message_box::show(window, cx, look, text, title, super::message_box::MessageBoxButtons::YesNo, None, on_result);
    }

    /// The `AudioOutputDevice` subscription: the device is opened unless the system default
    /// device is used.
    fn select_audio_device(&mut self, index: usize, cx: &mut Context<Self>) {
        let Some(device) = self.audio_devices.get(index) else {
            return;
        };
        if self.audio_device == Some(index) {
            return;
        }
        self.audio_device = Some(index);
        if !preferences::get().use_system_default_audio_device {
            (self.audio.select_device)(device, cx);
        }
        cx.notify();
    }

    fn combo(&mut self, combo: Combo, enabled: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let items = self.combo_items(combo);
        let text = self.combo_selected(combo).and_then(|i| items.get(i).cloned()).unwrap_or_default();
        let probe = self.combo_bounds.entry(combo).or_default().clone();
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| this.toggle_combo(combo, cx)));
        combo_box(format!("{combo:?}"), &text, enabled, &self.look, probe, on_click)
    }

    fn combo_row(&mut self, combo: Combo, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        div().py(px(4.0)).child(self.combo(combo, enabled, cx).w_full()).into_any_element()
    }

    fn toggle_combo(&mut self, combo: Combo, cx: &mut Context<Self>) {
        if self.open_combo.as_ref().is_some_and(|open| open.combo == combo) {
            self.open_combo = None;
        } else if let Some(bounds) = self.combo_bounds.get(&combo).and_then(|cell| cell.get()) {
            self.open_combo = Some(OpenCombo {
                combo,
                x: f32::from(bounds.origin.x),
                y: f32::from(bounds.origin.y + bounds.size.height),
                width: f32::from(bounds.size.width),
            });
        }
        cx.notify();
    }

    fn toggle(&self, toggle: Toggle, enabled: bool, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let on = *toggle.value(&mut preferences::get_mut());
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
            this.change(cx, |prefs| {
                let value = toggle.value(prefs);
                *value = !*value;
            })
        }));
        toggle_switch(format!("{toggle:?}"), on, enabled, &self.look, on_click)
    }

    /// A `Grid` with the label on the left and the toggle switch on the right.
    fn toggle_row(&self, key: &'static str, toggle: Toggle, margin_top: f32, cx: &mut Context<Self>) -> AnyElement {
        self.toggle_row_enabled(key, toggle, margin_top, true, cx)
    }

    fn toggle_row_enabled(&self, key: &'static str, toggle: Toggle, margin_top: f32, enabled: bool, cx: &mut Context<Self>) -> AnyElement {
        div()
            .mt(px(margin_top))
            .h(px(TOGGLE_HEIGHT))
            .flex()
            .justify_between()
            .items_start()
            .child(row_label(self.look.get(key), FONT_SIZE, self.look.theme.foreground, TOGGLE_HEIGHT))
            .child(self.toggle(toggle, enabled, cx))
            .into_any_element()
    }

    /// `Grid ColumnDefinitions="Auto,8,{value_width},8,*"`: label, value and slider.
    fn fader_row(&mut self, key: &'static str, fader: Fader, value_width: f32, margin_top: f32, cx: &mut Context<Self>) -> AnyElement {
        let theme = self.look.theme;
        let value = fader.value(&preferences::get());
        let (min, max, _) = fader.range();
        let probe = self.fader_bounds.entry(fader).or_default().clone();
        let slider = div()
            .id(SharedString::from(format!("{fader:?}")))
            .flex_1()
            .child(slider(value, min, max, &self.look, probe))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    this.dragging = Some(fader);
                    this.drag_fader(fader, event.position.x, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, _: &MouseDownEvent, _, cx| {
                    if let Some(default) = fader.default_on_right_click() {
                        this.change(cx, |prefs| fader.set(prefs, default));
                    }
                }),
            );
        div()
            .mt(px(margin_top))
            .h(px(CONTROL_HEIGHT))
            .flex()
            .items_start()
            .child(row_label(self.look.get(key), FONT_SIZE, theme.foreground, CONTROL_HEIGHT))
            .child(div().flex_none().w(px(8.0)))
            .child(
                div()
                    .flex_none()
                    .w(px(value_width))
                    .child(row_label(fader.text(value), FONT_SIZE, theme.foreground, CONTROL_HEIGHT)),
            )
            .child(div().flex_none().w(px(8.0)))
            .child(slider)
            .into_any_element()
    }

    fn drag_fader(&mut self, fader: Fader, x: gpui::Pixels, cx: &mut Context<Self>) {
        let (min, max, tick) = fader.range();
        let Some(value) = self.fader_bounds.get(&fader).and_then(|probe| slider_value_at(probe, x, min, max, tick)) else {
            return;
        };
        if (fader.value(&preferences::get()) - value).abs() > f64::EPSILON {
            self.change(cx, |prefs| fader.set(prefs, value));
        }
    }

    fn action_button(&self, id: &str, key: &'static str, cx: &mut Context<Self>, action: fn(&mut Self, &mut Window, &mut Context<Self>)) -> gpui::Stateful<gpui::Div> {
        self.text_button(id, self.look.get(key), cx, action)
    }

    fn text_button(&self, id: &str, text: &str, cx: &mut Context<Self>, action: fn(&mut Self, &mut Window, &mut Context<Self>)) -> gpui::Stateful<gpui::Div> {
        let on_click: ClickHandler = Box::new(cx.listener(move |this, _, window, cx| action(this, window, cx)));
        button(id.to_string(), text, true, &self.look, on_click).min_w(px(50.0))
    }

    /// A row of buttons that share the width, `ColumnDefinitions="*,10,*,..."`.
    fn button_row(&self, buttons: Vec<gpui::Stateful<gpui::Div>>) -> AnyElement {
        div().py(px(4.0)).flex().gap(px(10.0)).children(buttons.into_iter().map(|b| b.flex_1())).into_any_element()
    }

    /// `TextBox.no-input` with `TextWrapping="Wrap"`: a read-only path in 11 px text, with the
    /// placeholder when empty, `width` wide and as tall as its lines.
    fn path_box(&self, path: &str, placeholder: bool, width: f32, window: &Window) -> gpui::Div {
        let theme = self.look.theme;
        let (text, color) = if path.is_empty() && placeholder {
            (self.look.get("prefs.placeholdertext.none").to_string(), theme.foreground_disabled)
        } else {
            (path.to_string(), theme.foreground)
        };
        let line_height = text_line_height(&text, PATH_TEXT_SIZE);
        let text_top = widgets::centered(CONTROL_HEIGHT, line_height);
        let lines = super::message_box::wrap_sized(window, &text, self.look.family, PATH_TEXT_SIZE, width - 2.0 * PATH_PADDING_X);
        let height = path_box_height(lines.len());
        div()
            .relative()
            .flex_none()
            .w(px(width))
            .h(px(height))
            .bg(theme.background)
            .pl(px(PATH_PADDING_X))
            .pt(px(text_top))
            .overflow_hidden()
            .children(lines.into_iter().map(|line| label(line, PATH_TEXT_SIZE, color).h(px(line_height))))
            .child(div().absolute().inset_0().border_1().border_color(self.look.border()))
    }

    /// A path row's box beside its 10 px gap and open button.
    fn path_row_box_width(&self, window: &Window) -> f32 {
        let open = widgets::text_width(window, self.look.get("button.open"), FONT_SIZE, self.look.family) + 2.0 * BUTTON_PADDING_X;
        Self::page_width(window) - 10.0 - open.ceil().max(BUTTON_MIN_WIDTH)
    }

    /// The width of the page's content, inside its margins.
    fn page_width(window: &Window) -> f32 {
        f32::from(window.viewport_size().width) - DRAWER_WIDTH - 2.0 * PAGE_MARGIN
    }

    fn general_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = self.look.theme;
        let channel = div()
            .mt(px(5.0))
            .h(px(CONTROL_HEIGHT + 8.0))
            .flex()
            .justify_between()
            .items_start()
            .child(row_label(self.look.get("prefs.channel"), FONT_SIZE, theme.foreground, CONTROL_HEIGHT + 8.0))
            .child(div().py(px(4.0)).child(self.combo(Combo::Channel, true, cx).w(px(120.0))))
            .into_any_element();
        vec![
            self.heading("prefs.appearance.lang", 10.0),
            self.combo_row(Combo::Language, true, cx),
            self.heading("prefs.appearance.sortorder", 10.0),
            self.combo_row(Combo::SortingOrder, true, cx),
            channel,
            self.restart_note(),
            self.toggle_row("prefs.general.sinewhennosinger", Toggle::PlaySineWhenNoSinger, 5.0, cx),
        ]
    }

    fn playback_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let use_default_device = preferences::get().use_system_default_audio_device;
        let test_audio = self.action_button("test-audio", "prefs.playback.test", cx, |this, _, cx| {
            (this.audio.play_test_sound)(cx);
        });
        let test_metronome = self.action_button("test-metronome", "prefs.playback.test", cx, |this, _, cx| {
            (this.audio.play_metronome_click)(cx);
        });
        vec![
            self.toggle_row("prefs.playback.systemdefault", Toggle::UseSystemDefaultDevice, 0.0, cx),
            self.restart_note(),
            self.heading("prefs.playback.device", 10.0),
            self.combo_row(Combo::AudioDevice, !use_default_device, cx),
            div().py(px(4.0)).child(test_audio.w_full()).into_any_element(),
            self.heading("prefs.playback.backend", 10.0),
            self.combo_row(Combo::AudioBackEnd, true, cx),
            self.restart_note(),
            self.heading("prefs.playback.lockstarttime", 10.0),
            self.combo_row(Combo::LockStartTime, true, cx),
            self.heading("prefs.playback.autoscroll", 10.0),
            self.combo_row(Combo::AutoScroll, true, cx),
            self.fader_row("prefs.playback.cursorposition", Fader::PlayPosMarkerMargin, 20.0, 10.0, cx),
            self.heading("prefs.playback.metronome", 10.0),
            self.fader_row("prefs.playback.metronome.volume", Fader::MetronomeVolume, 30.0, 10.0, cx),
            self.fader_row("prefs.playback.metronome.highfrequency", Fader::MetronomeHighFrequency, 40.0, 10.0, cx),
            self.fader_row("prefs.playback.metronome.lowfrequency", Fader::MetronomeLowFrequency, 40.0, 10.0, cx),
            div().py(px(4.0)).child(test_metronome.w_full()).into_any_element(),
        ]
    }

    fn paths_page(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let singer_path = PathManager::inst().singers_path().to_string_lossy().into_owned();
        let additional_path = PathManager::inst().additional_singers_path();
        let box_width = self.path_row_box_width(window);
        let path_row = |this: &Self, path: &str, placeholder: bool, open: gpui::Stateful<gpui::Div>| {
            // The box has no margin and the button 4 px above and below, so the row is as tall
            // as the taller of the two, centring the other.
            div()
                .min_h(px(CONTROL_HEIGHT + 8.0))
                .flex()
                .items_center()
                .child(this.path_box(path, placeholder, box_width, window))
                .child(div().flex_none().w(px(10.0)))
                .child(open)
        };
        let open_singers = self.action_button("open-singers", "button.open", cx, |_, _, cx| {
            let path = PathManager::inst().singers_path();
            if let Err(e) = std::fs::create_dir_all(&path) {
                log::error!("Failed to create {}: {e}", path.display());
            }
            cx.open_with_system(&path);
        });
        let open_additional = self.action_button("open-additional", "button.open", cx, |_, _, cx| {
            let path = PathBuf::from(PathManager::inst().additional_singers_path());
            if path.is_dir() {
                cx.open_with_system(&path);
            }
        });
        let reset = self.action_button("reset-additional", "button.reset", cx, |this, _, cx| {
            this.change(cx, |prefs| prefs.additional_singer_path = String::new());
        });
        let select = self.action_button("select-additional", "button.select", cx, |_, _, cx| {
            let options = PathPromptOptions { files: false, directories: true, multiple: false, prompt: None };
            let paths = cx.prompt_for_paths(options);
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = paths.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next().filter(|p| p.is_dir()) else {
                    return;
                };
                let _ = this.update(cx, |this, cx| {
                    this.change(cx, |prefs| prefs.additional_singer_path = path.to_string_lossy().into_owned());
                });
            })
            .detach();
        });
        let refresh = self.action_button("refresh-singers", "singers.refresh", cx, |this, window, cx| {
            let on_singers_refreshed = this.on_singers_refreshed.clone();
            let search = cx.background_spawn(async { SingerManager::inst().search_all_singers() });
            let owner = window.window_handle();
            let look = this.look.clone();
            cx.spawn(async move |_, cx| {
                crate::views::loading::load_for(owner, look, search, cx).await;
                let _ = cx.update(|cx| on_singers_refreshed(cx));
            })
            .detach();
        });
        vec![
            label(self.look.get("prefs.paths.singer"), FONT_SIZE, self.look.theme.foreground).into_any_element(),
            path_row(self, &singer_path, false, open_singers).mb(px(10.0)).into_any_element(),
            label(self.look.get("prefs.paths.addlsinger"), FONT_SIZE, self.look.theme.foreground).into_any_element(),
            path_row(self, &additional_path, true, open_additional).into_any_element(),
            self.button_row(vec![reset, select, refresh]),
            self.toggle_row("prefs.paths.addlsinger.install", Toggle::InstallToAdditionalSingersPath, 5.0, cx),
            self.toggle_row("prefs.paths.loaddeepfolders", Toggle::LoadDeepFolders, 0.0, cx),
        ]
    }

    fn editing_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        vec![
            self.heading("prefs.advanced.lyricshelper", 10.0),
            self.combo_row(Combo::LyricsHelper, true, cx),
            self.toggle_row("prefs.advanced.lyricshelper.brackets", Toggle::LyricsHelperBrackets, 0.0, cx),
        ]
    }

    fn rendering_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let prefs = preferences::get();
        let high_threads = prefs.num_render_threads > safe_max_thread_count();
        let show_onnx_gpu = matches!(prefs.onnx_runner.as_str(), "DirectML" | "CUDA" | "WebGPU");
        drop(prefs);
        let mut rows = vec![
            self.toggle_row("prefs.rendering.prerender", Toggle::PreRender, 0.0, cx),
            self.fader_row("prefs.rendering.threads.numthreads", Fader::NumRenderThreads, 16.0, 0.0, cx),
        ];
        if high_threads {
            let warning = self.look.get("prefs.rendering.threads.cpuwarn");
            rows.push(
                div()
                    .mb(px(4.0))
                    .text_size(px(RESTART_NOTE_SIZE))
                    .line_height(px(text_line_height(warning, RESTART_NOTE_SIZE)))
                    .font_weight(gpui::FontWeight::BOLD)
                    .text_color(gpui::rgb(0xFF0000))
                    .child(warning)
                    .into_any_element(),
            );
        }
        rows.extend([
            self.restart_note(),
            self.toggle_row("prefs.rendering.skipmuted", Toggle::SkipRenderingMutedTracks, 0.0, cx),
            self.toggle_row("prefs.cache.clearonquit", Toggle::ClearCacheOnQuit, 0.0, cx),
            self.heading("prefs.rendering.onnxrunner", 10.0),
            self.combo_row(Combo::OnnxRunner, true, cx),
        ]);
        if show_onnx_gpu {
            rows.push(self.heading("prefs.rendering.onnxgpu", 10.0));
            rows.push(self.restart_note());
        }
        rows.extend([
            self.heading("prefs.rendering.gamebackend", 10.0),
            self.combo_row(Combo::GameBackend, true, cx),
            self.heading("prefs.rendering.mergephrases", 10.0),
            self.combo_row(Combo::MergePhrases, true, cx),
        ]);
        rows
    }

    /// An 18 px glyph button next to the theme box, locked while the theme editor is open.
    fn theme_button(
        &self,
        id: &'static str,
        tip_key: &'static str,
        glyph: AnyElement,
        cx: &mut Context<Self>,
        on_click: fn(&mut Self, &mut Window, &mut Context<Self>),
    ) -> AnyElement {
        let look = self.look;
        let theme = look.theme;
        let enabled = !super::theme_editor::is_open();
        let background = if enabled { look.button_background() } else { theme.palette.background_disabled };
        let mut button = div()
            .id(id)
            .relative()
            .flex_none()
            .ml(px(5.0))
            .w(px(18.0))
            .h(px(CONTROL_HEIGHT))
            .bg(background)
            .child(div().absolute().top(px(1.0)).size(px(18.0)).child(glyph))
            .tooltip(widgets::text_tip(theme, look.family, look.get(tip_key)));
        if enabled {
            button = button
                .hover(move |style| style.bg(theme.button_background_pointer_over))
                .on_click(cx.listener(move |this, _, window, cx| on_click(this, window, cx)));
        }
        button.into_any_element()
    }

    fn theme_buttons(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = self.look.theme;
        let color = if super::theme_editor::is_open() { theme.foreground_disabled } else { theme.foreground };
        let glyph = |icon: &crate::icons::Icon| gpui::svg().path(icon.path()).size(px(18.0)).text_color(color).into_any_element();
        let bar = |x: f32, y: f32, w: f32, h: f32| div().absolute().left(px(x)).top(px(y)).w(px(w)).h(px(h)).rounded(px(0.4)).bg(color);
        let plus = div().size_full().relative().child(bar(8.05, 3.33, 1.92, 11.34)).child(bar(3.33, 8.06, 11.34, 1.91)).into_any_element();
        let mut buttons = Vec::new();
        if is_theme_editable(&preferences::get().theme_name) {
            buttons.push(self.theme_button(
                "edit-theme",
                "prefs.appearance.customtheme.edit.title",
                glyph(&crate::icons::THEME_EDIT),
                cx,
                |this, _, cx| this.open_theme_editor(cx),
            ));
            buttons.push(self.theme_button(
                "delete-theme",
                "prefs.appearance.customtheme.delete.title",
                glyph(&crate::icons::THEME_DELETE),
                cx,
                Self::delete_theme,
            ));
        }
        buttons.push(self.theme_button("create-theme", "prefs.appearance.customtheme.create.title", plus, cx, Self::create_theme));
        buttons
    }

    fn appearance_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = self.look.theme;
        let prefs = preferences::get();
        let scale = prefs.ui_scale;
        let font_path = prefs.ui_font_path.clone();
        drop(prefs);
        let theme_row = div()
            .flex()
            .items_center()
            .child(div().flex_1().py(px(4.0)).child(self.combo(Combo::Theme, !super::theme_editor::is_open(), cx).w_full()))
            .children(self.theme_buttons(cx))
            .into_any_element();
        let minus = self.text_button("ui-scale-minus", "-", cx, |this, _, cx| {
            this.change(cx, |prefs| prefs.ui_scale = clamp_ui_scale(step_ui_scale(prefs.ui_scale, -0.05)));
        });
        let plus = self.text_button("ui-scale-plus", "+", cx, |this, _, cx| {
            this.change(cx, |prefs| prefs.ui_scale = clamp_ui_scale(step_ui_scale(prefs.ui_scale, 0.05)));
        });
        let reset_scale = self.text_button("ui-scale-reset", "100%", cx, |this, _, cx| this.change(cx, |prefs| prefs.ui_scale = 1.0));
        let scale_row = div()
            .mt(px(4.0))
            .h(px(CONTROL_HEIGHT + 8.0))
            .flex()
            .items_start()
            .child(minus.my(px(4.0)))
            .child(
                div()
                    .flex_none()
                    .w(px(60.0))
                    .flex()
                    .justify_center()
                    .child(row_label(percent_text(scale), FONT_SIZE, theme.foreground, CONTROL_HEIGHT + 8.0)),
            )
            .child(plus.my(px(4.0)))
            .child(div().flex_1())
            .child(reset_scale.min_w(px(60.0)).my(px(4.0)))
            .into_any_element();
        let font_text = if font_path.is_empty() { self.look.get("prefs.appearance.customfont.none").to_string() } else { font_path };
        let select_font = self.action_button("select-font", "button.select", cx, |_, _, cx| {
            let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: None };
            let paths = cx.prompt_for_paths(options);
            cx.spawn(async move |this, cx| {
                let Ok(Ok(Some(paths))) = paths.await else {
                    return;
                };
                let Some(path) = paths.into_iter().next() else {
                    return;
                };
                let is_font = path
                    .extension()
                    .is_some_and(|e| ["ttf", "otf", "ttc", "otc"].contains(&e.to_string_lossy().to_lowercase().as_str()));
                if !is_font {
                    return;
                }
                let family = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
                let _ = this.update(cx, |this, cx| {
                    this.change(cx, |prefs| {
                        prefs.ui_font_path = path.to_string_lossy().into_owned();
                        prefs.ui_font_family = family;
                    });
                });
            })
            .detach();
        });
        let reset_font = self.action_button("reset-font", "button.reset", cx, |this, _, cx| {
            this.change(cx, |prefs| {
                prefs.ui_font_path = String::new();
                prefs.ui_font_family = String::new();
            });
        });
        let font_row = div()
            .mt(px(2.0))
            .h(px(CONTROL_HEIGHT + 8.0))
            .flex()
            .items_start()
            .child(div().flex_1().ml(px(4.0)).mr(px(6.0)).child(row_label(font_text, FONT_SIZE, theme.foreground, CONTROL_HEIGHT + 8.0)))
            .child(select_font.mr(px(5.0)).mt(px(4.0)))
            .child(reset_font.my(px(4.0)))
            .into_any_element();
        vec![
            self.heading("prefs.appearance.theme", 10.0),
            theme_row,
            self.heading("prefs.appearance.uiscale", 10.0),
            scale_row,
            self.heading("prefs.appearance.customfont", 10.0),
            font_row,
            self.heading("prefs.appearance.customfont.family", 4.0),
            div().mt(px(2.0)).child(self.combo(Combo::UiFontFamily, true, cx).w_full()).into_any_element(),
            self.toggle_row("prefs.appearance.customfont.notes", Toggle::UseUiFontForNotes, 5.0, cx),
            self.heading("prefs.appearance.degree", 10.0),
            self.combo_row(Combo::DegreeStyle, true, cx),
            self.toggle_row("prefs.appearance.trackcolor", Toggle::UseTrackColor, 5.0, cx),
            self.toggle_row("prefs.appearance.showportrait", Toggle::ShowPortrait, 5.0, cx),
            self.toggle_row("prefs.appearance.showicon", Toggle::ShowIcon, 5.0, cx),
            self.toggle_row("prefs.appearance.showghostnotes", Toggle::ShowGhostNotes, 5.0, cx),
            self.toggle_row("prefs.appearance.renderbackground", Toggle::RenderStatusInTrackBar, 5.0, cx),
            self.toggle_row("prefs.appearance.notehoverglow", Toggle::NoteHoverGlow, 5.0, cx),
            self.toggle_row("prefs.appearance.playbacknotehighlight", Toggle::ShowPlaybackNoteHighlight, 5.0, cx),
            self.toggle_row("prefs.appearance.playbacknotebounce", Toggle::ShowPlaybackNoteBounce, 5.0, cx),
            self.toggle_row("prefs.appearance.reduceanimations", Toggle::ReduceAnimations, 5.0, cx),
            self.toggle_row("prefs.appearance.detachpianoroll", Toggle::DetachPianoRoll, 5.0, cx),
        ]
    }

    fn utau_page(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let prefs = preferences::get();
        let vlabeler = prefs.v_labeler_path.clone();
        let set_param = prefs.set_param_path.clone();
        drop(prefs);
        let reset_vlabeler = self.action_button("reset-vlabeler", "button.reset", cx, |this, _, cx| {
            this.change(cx, |prefs| prefs.v_labeler_path = String::new());
        });
        let select_vlabeler = self.action_button("select-vlabeler", "button.select", cx, |this, _, cx| {
            this.pick_file(cx, |prefs, path| prefs.v_labeler_path = path);
        });
        let reset_set_param = self.action_button("reset-setparam", "button.reset", cx, |this, _, cx| {
            this.change(cx, |prefs| prefs.set_param_path = String::new());
        });
        let select_set_param = self.action_button("select-setparam", "button.select", cx, |this, _, cx| {
            this.pick_file(cx, |prefs, path| prefs.set_param_path = path);
        });
        vec![
            self.heading("prefs.rendering.defaultrenderer", 10.0),
            self.combo_row(Combo::DefaultRenderer, true, cx),
            self.heading("prefs.otoeditor.select", 10.0),
            self.combo_row(Combo::OtoEditor, true, cx),
            self.heading("prefs.advanced.vlabelerpath", 10.0),
            div().py(px(4.0)).child(self.path_box(&vlabeler, true, Self::page_width(window), window)).into_any_element(),
            self.button_row(vec![reset_vlabeler, select_vlabeler]),
            self.heading("prefs.otoeditor.setparampath", 10.0),
            div().py(px(4.0)).child(self.path_box(&set_param, true, Self::page_width(window), window)).into_any_element(),
            self.button_row(vec![reset_set_param, select_set_param]),
        ]
    }

    fn pick_file(&mut self, cx: &mut Context<Self>, assign: fn(&mut SerializablePreferences, String)) {
        let options = PathPromptOptions { files: true, directories: false, multiple: false, prompt: None };
        let paths = cx.prompt_for_paths(options);
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = paths.await else {
                return;
            };
            let Some(path) = paths.into_iter().next().filter(|p| p.exists()) else {
                return;
            };
            let _ = this.update(cx, |this, cx| this.change(cx, |prefs| assign(prefs, path.to_string_lossy().into_owned())));
        })
        .detach();
    }

    fn diffsinger_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let tensor_cache = preferences::get().diff_singer_tensor_cache;
        vec![
            self.heading("prefs.rendering.diffsingersteps", 10.0),
            self.combo_row(Combo::DiffSingerSteps, true, cx),
            self.heading("prefs.rendering.diffsingerstepsvariance", 10.0),
            self.combo_row(Combo::DiffSingerStepsVariance, true, cx),
            self.heading("prefs.rendering.diffsingerstepspitch", 10.0),
            self.combo_row(Combo::DiffSingerStepsPitch, true, cx),
            self.fader_row("prefs.rendering.diffsingerdepth", Fader::DiffSingerDepth, 40.0, 10.0, cx),
            self.toggle_row("prefs.cache.diffsingertensorcache", Toggle::DiffSingerTensorCache, 5.0, cx),
            self.toggle_row_enabled(
                "prefs.rendering.diffsingervariancelocalpitchpatch",
                Toggle::DiffSingerVarianceLocalPitchPatch,
                5.0,
                tensor_cache,
                cx,
            ),
            self.toggle_row("prefs.appearance.diffsingerlangcodehide", Toggle::DiffSingerLangCodeHide, 5.0, cx),
        ]
    }

    fn advanced_page(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = self.look.theme;
        let row = |this: &Self, toggle: Toggle, text: &'static str, cx: &mut Context<Self>| {
            let checked = *toggle.value(&mut preferences::get_mut());
            let on_click: ClickHandler = Box::new(cx.listener(move |this, _, _, cx| {
                this.change(cx, |prefs| {
                    let value = toggle.value(prefs);
                    *value = !*value;
                })
            }));
            div()
                .h(px(25.0))
                .flex()
                .items_start()
                .child(check_box(format!("{toggle:?}"), checked, &this.look, on_click).mt(px(widgets::centered(25.0, 20.0))))
                .child(row_label(text, FONT_SIZE, theme.foreground, 25.0))
        };
        let file_types = div()
            .m(px(4.0))
            .flex()
            .flex_col()
            .child(row(self, Toggle::RememberMid, " .mid", cx))
            .child(row(self, Toggle::RememberUst, " .ust", cx))
            .child(row(self, Toggle::RememberVsqx, " .vsqx", cx))
            .into_any_element();
        vec![self.heading("prefs.advanced.rememberfiletypes", 10.0), file_types]
    }

    fn page(&mut self, window: &Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        match self.page {
            0 => self.general_page(cx),
            1 => self.playback_page(cx),
            2 => self.paths_page(window, cx),
            3 => self.editing_page(cx),
            4 => self.rendering_page(cx),
            5 => self.appearance_page(cx),
            6 => self.utau_page(window, cx),
            7 => self.diffsinger_page(cx),
            _ => self.advanced_page(cx),
        }
    }

    fn drawer(&self, cx: &mut Context<Self>) -> AnyElement {
        let look = self.look;
        let theme = look.theme;
        let hover = theme.button_background_pointer_over;
        let selected_background = look.list_selected();
        let selected_hover = look.list_selected_pointer_over();
        let mut list = div().flex_none().w(px(DRAWER_WIDTH)).h_full().bg(look.list_background()).flex().flex_col();
        for (index, key) in PAGES.iter().enumerate() {
            let text = look.get(key);
            let mut item = div()
                .id(("drawer", index))
                .flex_none()
                .h(px(DRAWER_ITEM_HEIGHT))
                .px(px(DRAWER_ITEM_PADDING_X))
                .child(row_label(text, FONT_SIZE, theme.foreground, DRAWER_ITEM_HEIGHT))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.page = index;
                    this.open_combo = None;
                    this.scroll.set_offset(point(px(0.0), px(0.0)));
                    cx.notify();
                }));
            item = if index == self.page { item.bg(selected_background).hover(move |style| style.bg(selected_hover)) } else { item.hover(move |style| style.bg(hover)) };
            list = list.child(item);
        }
        list.into_any_element()
    }

    fn scroll_indicator(&self) -> AnyElement {
        super::widgets::scroll_indicator(self.scroll.clone())
    }

    fn drop_down(&self, window: &Window, cx: &mut Context<Self>) -> Option<DropDown> {
        let open = self.open_combo.as_ref()?;
        let combo = open.combo;
        let items = self.combo_items(combo);
        let selected = self.combo_selected(combo);
        let entity = cx.entity().downgrade();
        let font_families = self.font_families.clone();
        let on_select: Rc<dyn Fn(usize, &mut Window, &mut App)> = Rc::new(move |index, _, cx| {
            let font_families = font_families.clone();
            let _ = entity.update(cx, |this, cx| {
                this.open_combo = None;
                if combo == Combo::AudioDevice {
                    this.select_audio_device(index, cx);
                } else if combo == Combo::Theme {
                    if let Some(name) = this.theme_names.get(index).cloned() {
                        this.select_theme(name, cx);
                    }
                } else {
                    this.change(cx, |prefs| combo.select(prefs, index, &font_families));
                }
            });
        });
        let max_height = if combo == Combo::UiFontFamily { FONT_DROP_DOWN_MAX_HEIGHT } else { DROP_DOWN_MAX_HEIGHT };
        let anchor = Bounds { origin: point(px(open.x), px(open.y - CONTROL_HEIGHT)), size: size(px(open.width), px(CONTROL_HEIGHT)) };
        let on_dismiss = drop_down::on_dismiss(cx, |this: &mut Self| this.open_combo = None);
        Some(drop_down::combo_list(window, anchor, items, selected, max_height, self.look, on_select, on_dismiss))
    }
}

impl Render for PreferencesDialog {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let look = self.look;
        let theme = look.theme;
        window.set_window_title(look.get("prefs.caption"));
        let rows = self.page(window, cx);
        let drawer = self.drawer(cx);
        let pages = div()
            .id("pages")
            .flex_1()
            .min_w_0()
            .h_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .child(div().p(px(PAGE_MARGIN)).flex().flex_col().gap(px(SPACING)).children(rows));
        let drop_down = self.drop_down(window, cx);
        drop_down::sync(window, cx, drop_down);
        let indicator = self.scroll_indicator();
        div()
            .id("preferences")
            .track_focus(&self.focus)
            .relative()
            .size_full()
            .bg(theme.background)
            .text_color(theme.foreground)
            .ui_font(look.family)
            .text_size(px(FONT_SIZE))
            .flex()
            .child(drawer)
            .child(pages)
            .child(indicator)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _: &MouseDownEvent, _, cx| {
                    if this.open_combo.take().is_some() {
                        cx.notify();
                    }
                }),
            )
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, _, cx| {
                if let Some(fader) = this.dragging {
                    if event.pressed_button == Some(MouseButton::Left) {
                        this.drag_fader(fader, event.position.x, cx);
                    } else {
                        this.dragging = None;
                    }
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, _| {
                    this.dragging = None;
                }),
            )
    }
}

/// Measured on the original: one line keeps the 20 px control height, and each further 11 px
/// line adds its line height, rounded down (two lines are 34 px).
fn path_box_height(lines: usize) -> f32 {
    (CONTROL_HEIGHT + lines.saturating_sub(1) as f32 * crate::theme::line_height(PATH_TEXT_SIZE)).floor()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wrapped_path_box_grows_by_a_line_height_per_line() {
        assert_eq!(path_box_height(1), 20.0);
        assert_eq!(path_box_height(2), 34.0);
    }

    #[test]
    fn ui_scale_steps_by_five_percent_within_the_limits() {
        assert_eq!(clamp_ui_scale(step_ui_scale(1.0, 0.05)), 1.05);
        assert_eq!(clamp_ui_scale(step_ui_scale(0.75, -0.05)), 0.75);
        assert_eq!(clamp_ui_scale(step_ui_scale(2.0, 0.05)), 2.0);
    }

    #[test]
    fn ui_scale_is_shown_as_a_whole_percent_with_a_space() {
        assert_eq!(percent_text(1.0), "100 %");
        assert_eq!(percent_text(0.75), "75 %");
    }

    #[test]
    fn empty_sorting_order_selects_invariant() {
        let prefs = SerializablePreferences { sorting_order: Some(String::new()), ..Default::default() };

        assert_eq!(Combo::SortingOrder.selected(&prefs, &[]), Some(0));
    }

    #[test]
    fn unset_sorting_order_follows_the_language() {
        let prefs = SerializablePreferences { language: "ko-KR".into(), sorting_order: None, ..Default::default() };
        let korean = REGISTERED_LANGUAGES.iter().position(|l| *l == "ko-KR").unwrap();

        assert_eq!(Combo::SortingOrder.selected(&prefs, &[]), Some(korean + 1));
    }

    #[test]
    fn merge_phrases_auto_is_zero_seconds() {
        let mut prefs = SerializablePreferences { merge_phrases_sec: 5.0, ..Default::default() };

        Combo::MergePhrases.select(&mut prefs, 0, &[]);

        assert_eq!(prefs.merge_phrases_sec, 0.0);
        assert_eq!(Combo::MergePhrases.selected(&prefs, &[]), Some(0));
    }

    #[test]
    fn game_backend_is_stored_in_lower_case() {
        let mut prefs = SerializablePreferences::default();

        Combo::GameBackend.select(&mut prefs, 1, &[]);

        assert_eq!(prefs.game_backend, "ggml");
    }

    #[test]
    fn diffsinger_depth_is_shown_in_percent() {
        let prefs = SerializablePreferences { diff_singer_depth: 1.0, ..Default::default() };

        assert_eq!(Fader::DiffSingerDepth.text(Fader::DiffSingerDepth.value(&prefs)), "100%");
    }

    #[test]
    fn right_click_resets_only_metronome_sliders() {
        assert_eq!(Fader::MetronomeVolume.default_on_right_click(), Some(60.0));
        assert_eq!(Fader::PlayPosMarkerMargin.default_on_right_click(), None);
    }
}
