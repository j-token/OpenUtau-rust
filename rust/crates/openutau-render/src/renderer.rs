//! The phrase renderer interface (C# `IRenderer.cs`), render progress and the events the render
//! pipeline reports to the application.

use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;

use openutau_core::ustx::{PartId, SingerRef, UExpressionDescriptor, UPhoneme, UProject, URenderSettings, USingerType, UTrack};
use parking_lot::Mutex;

use crate::phrase::RenderPhrase;
use crate::real_curve::RealCurveUpdate;

/// A cooperative cancellation flag shared by a render pass and the renderers it runs.
#[derive(Clone, Debug, Default)]
pub struct CancellationToken(Arc<AtomicBool>);

impl CancellationToken {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::SeqCst);
    }

    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}

/// The placement of a phrase's audio, and the audio once rendered. `layout` returns it without
/// samples.
#[derive(Clone, Debug, Default)]
pub struct RenderResult {
    pub samples: Option<Vec<f32>>,
    /// The length of the leading samples before `position_ms`.
    pub leading_ms: f64,
    /// Start of the non-leading samples.
    pub position_ms: f64,
    /// The length estimated before the render.
    pub estimated_length_ms: f64,
}

#[derive(Clone, Debug, Default)]
pub struct RenderPitchResult {
    /// Ticks relative to the start of the phrase.
    pub ticks: Vec<f32>,
    /// Semitones on the MIDI scale.
    pub tones: Vec<f32>,
    /// Retaken frames; `None` means a full retake.
    pub retake_mask: Option<Vec<bool>>,
    /// Voiced frames; `None` means every frame is voiced.
    pub voiced: Option<Vec<bool>>,
}

#[derive(Clone, Debug, Default)]
pub struct RenderRealCurveResult {
    pub abbr: String,
    /// Ticks relative to the start of the phrase.
    pub ticks: Vec<f32>,
    /// Values normalized to [0, 1].
    pub values: Vec<f32>,
}

/// Forwards the real curves a renderer reports while rendering one phrase.
pub struct RenderPhraseEvents<'a> {
    real_curves: Option<Box<dyn Fn(&[RenderRealCurveResult]) + Send + Sync + 'a>>,
}

impl<'a> RenderPhraseEvents<'a> {
    pub fn new(real_curves: Option<Box<dyn Fn(&[RenderRealCurveResult]) + Send + Sync + 'a>>) -> Self {
        Self { real_curves }
    }

    pub fn report_real_curves(&self, real_curves: &[RenderRealCurveResult]) {
        if real_curves.is_empty() {
            return;
        }
        if let Some(callback) = &self.real_curves {
            callback(real_curves);
        }
    }
}

/// A user-facing render error: `message` for logs, `translatable_message` with
/// `<translate:key>` markers for the UI.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct MessageCustomizableError {
    pub message: String,
    pub translatable_message: String,
    pub detail: Option<String>,
}

impl MessageCustomizableError {
    pub fn new(message: impl Into<String>, translatable_message: impl Into<String>, detail: Option<String>) -> Self {
        Self { message: message.into(), translatable_message: translatable_message.into(), detail }
    }
}

pub const MISSING_PACKAGE_KEY: &str = "<translate:packages.errors.missing>";

/// C# `new MissingPackageException(ids)`, as the message the UI translates.
pub fn missing_package(package_ids: &[&str]) -> anyhow::Error {
    let message = format!("Package \"{}\" not found", package_ids.join(", "));
    MessageCustomizableError::new(message.clone(), MISSING_PACKAGE_KEY, Some(message)).into()
}

/// An external resampler ran but produced no file. Carries the resampler's output.
#[derive(Debug, thiserror::Error)]
#[error("{0}")]
pub struct ResamplerFailedError(pub String);

/// C# `NoResamplerException`. The original declares it, and its main window answers it with
/// the "no resampler" dialog, but nothing in the original throws it.
#[derive(Debug, thiserror::Error)]
#[error("No resampler.")]
pub struct NoResamplerError;

/// C# `NoWavtoolException`, shown like [`NoResamplerError`].
#[derive(Debug, thiserror::Error)]
#[error("No wavtool.")]
pub struct NoWavtoolError;

/// A render failure as the application shows it.
#[derive(Clone, Debug)]
pub struct RenderFailure {
    pub message: String,
    pub translatable_message: String,
    pub detail: String,
    /// [`NoResamplerError`] or [`NoWavtoolError`]: the "no resampler" dialog instead of the error.
    pub missing_tool: bool,
}

/// What the render pipeline and playback report to the application, which forwards them to its
/// document notifications. Called from render threads; implementations must be cheap and must
/// not block on the UI thread.
pub trait RenderEvents: Send + Sync {
    /// Coalesced: at most one call is in flight, intermediate values are dropped.
    fn progress(&self, _progress: f64, _info: &str) {}
    fn rebuild_phrase_blocks(&self, _part: PartId) {}
    fn phrase_render_state(&self, _part: PartId, _start_tick: i32, _end_tick: i32, _rendered: bool) {}
    fn part_rendered(&self, _part: PartId) {}
    fn real_curves_updated(&self, _part: PartId, _updates: &[RealCurveUpdate]) {}
    fn real_curve_coverage(&self, _part: PartId, _ranges: &[(i32, i32)]) {}
    fn waveform_ready(&self) {}
    fn error(&self, _failure: &RenderFailure) {}
    fn toast(&self, _window_type: &str, _message: &str, _translation_key: &str, _detail: &str) {}
    fn set_play_pos_tick(&self, _tick: i32, _waiting_rendering: bool, _pause: bool) {}
}

pub struct NoRenderEvents;

impl RenderEvents for NoRenderEvents {}

/// Render progress of a pass, counted in phones.
pub struct Progress {
    total: i32,
    completed: AtomicI32,
    events: Arc<dyn RenderEvents>,
    dispatch: Mutex<ProgressDispatch>,
}

#[derive(Default)]
struct ProgressDispatch {
    pending: Option<(f64, String)>,
    in_flight: bool,
}

impl Progress {
    pub fn new(total: i32, events: Arc<dyn RenderEvents>) -> Self {
        Self { total, completed: AtomicI32::new(0), events, dispatch: Mutex::new(ProgressDispatch::default()) }
    }

    pub fn complete(&self, n: i32, info: &str) {
        let completed = self.completed.fetch_add(n, Ordering::SeqCst) + n;
        self.notify(completed as f64 * 100.0 / self.total as f64, info);
    }

    pub fn clear(&self) {
        self.notify(0.0, "");
    }

    /// The thread that finds no dispatch in flight delivers, and keeps delivering while newer
    /// values arrive, so the latest value is never lost and callers never queue up.
    fn notify(&self, progress: f64, info: &str) {
        {
            let mut dispatch = self.dispatch.lock();
            dispatch.pending = Some((progress, info.to_string()));
            if dispatch.in_flight {
                return;
            }
            dispatch.in_flight = true;
        }
        loop {
            let next = {
                let mut dispatch = self.dispatch.lock();
                match dispatch.pending.take() {
                    Some(next) => next,
                    None => {
                        dispatch.in_flight = false;
                        return;
                    }
                }
            };
            self.events.progress(next.0, &next.1);
        }
    }
}

/// What a renderer gets for one phrase render.
pub struct RenderContext<'a> {
    pub progress: &'a Progress,
    pub track_no: usize,
    pub cancellation: &'a CancellationToken,
    pub is_pre_render: bool,
    pub events: &'a dyn RenderEvents,
    pub phrase_events: Option<&'a RenderPhraseEvents<'a>>,
}

/// A phrase-based renderer (C# `IRenderer`).
pub trait Renderer: Send + Sync {
    /// The renderer id, which is also written into phrase hashes.
    fn name(&self) -> &str;
    fn singer_type(&self) -> USingerType {
        USingerType::Classic
    }
    fn supports_render_pitch(&self) -> bool {
        false
    }
    fn supports_real_curve(&self) -> bool {
        false
    }
    fn supports_phoneme_envelope(&self) -> bool {
        true
    }
    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool;
    /// Fails when the singer is not usable.
    fn layout(&self, phrase: &RenderPhrase) -> anyhow::Result<RenderResult>;

    /// How much (ms) the rendered audio is padded before the first phoneme and after the last.
    fn phrase_padding(&self, _singer: Option<&SingerRef>, _phonemes: &[&UPhoneme]) -> (f64, f64) {
        (0.0, 0.0)
    }

    /// Whether two phoneme groups separated by a gap stay one phrase: by default, when the gap is
    /// shorter than the tail padding of `prev` plus the head padding of `next`.
    fn should_merge_phrases(&self, _project: &UProject, track: &UTrack, prev: &UPhoneme, next: &UPhoneme) -> bool {
        let gap_ms = next.position_ms - prev.end_ms;
        let (_, tail_ms) = self.phrase_padding(track.singer_ref.as_ref(), &[prev]);
        let (head_ms, _) = self.phrase_padding(track.singer_ref.as_ref(), &[next]);
        gap_ms < head_ms + tail_ms
    }

    fn render(&self, phrase: &RenderPhrase, context: &RenderContext) -> anyhow::Result<RenderResult>;

    /// Whether the engine may render this phrase on the render pool while other phrases render.
    /// Off for renderers that drive one external process, server or model session per phrase.
    fn renders_concurrently(&self, _phrase: &RenderPhrase) -> bool {
        false
    }

    fn load_rendered_pitch(&self, _phrase: &RenderPhrase) -> Option<RenderPitchResult> {
        None
    }

    fn load_rendered_real_curves(&self, _phrase: &RenderPhrase) -> Vec<RenderRealCurveResult> {
        Vec::new()
    }

    fn suggested_expressions(&self, _singer: Option<&SingerRef>, _settings: &URenderSettings) -> Vec<UExpressionDescriptor> {
        Vec::new()
    }

    /// The renderer id whose expression graphs this renderer uses.
    fn expression_graph_slot(&self) -> String {
        openutau_expression_graph::expression_graph_slot(self.name()).to_string()
    }

    /// Phrases of the sine fallback are grouped by notes instead of phonemes.
    fn is_sine(&self) -> bool {
        false
    }
}

/// What the expression graph needs to know of a renderer.
pub struct GraphCapabilities<'a>(pub &'a dyn Renderer);

impl openutau_expression_graph::RendererCapabilities for GraphCapabilities<'_> {
    fn supports_render_pitch(&self) -> bool {
        self.0.supports_render_pitch()
    }

    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool {
        self.0.supports_expression(descriptor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phrase_events_report_non_empty_real_curves_only() {
        let reports = AtomicI32::new(0);
        let events = RenderPhraseEvents::new(Some(Box::new(|_: &[RenderRealCurveResult]| {
            reports.fetch_add(1, Ordering::SeqCst);
        })));

        events.report_real_curves(&[]);
        events.report_real_curves(&[RenderRealCurveResult { abbr: "ene".into(), ticks: vec![0.0], values: vec![0.1] }]);

        assert_eq!(reports.load(Ordering::SeqCst), 1);
    }

    struct RecordingEvents(Mutex<Vec<(f64, String)>>);

    impl RenderEvents for RecordingEvents {
        fn progress(&self, progress: f64, info: &str) {
            self.0.lock().push((progress, info.to_string()));
        }
    }

    #[test]
    fn progress_reports_percent_of_completed_phones_then_clears() {
        let events = Arc::new(RecordingEvents(Mutex::new(Vec::new())));
        let progress = Progress::new(4, events.clone());

        progress.complete(1, "a");
        progress.complete(3, "b");
        progress.clear();

        assert_eq!(*events.0.lock(), vec![(25.0, "a".to_string()), (100.0, "b".to_string()), (0.0, String::new())]);
    }
}
