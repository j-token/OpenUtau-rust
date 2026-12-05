//! The render pass behind playback, export and pre-render (C# `Render/RenderEngine.cs`,
//! `Render/WaveformRefresh.cs`).

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use once_cell::sync::Lazy;
use openutau_audio::signal_chain::{stft_blend, Fader, FaderControl, LiveMixFx, MixFxSource, MixPlanner, SignalSource, SlotMixSource, SlotSpec, WaveMix};
use openutau_core::ustx::{PartId, UProject};
use openutau_core::util::{music_math, preferences};
use parking_lot::Mutex;

use crate::phrase::RenderPhrase;
use crate::priority;
use crate::real_curve::{self, RealCurveUpdate};
use crate::renderer::{
    CancellationToken, MessageCustomizableError, Progress, RenderContext, RenderEvents, RenderFailure, RenderPhraseEvents,
    NoResamplerError, NoWavtoolError, RenderRealCurveResult, ResamplerFailedError,
};
use crate::renderers::render_pool;

struct PhraseRender {
    rendered: anyhow::Result<Option<Vec<f32>>>,
    published: Option<Vec<RealCurveUpdate>>,
}

/// `PlaybackManager.DecibelToVolume`: -24 dB and below is silence, and the bottom 8 dB fall off
/// twice as fast.
pub fn decibel_to_volume(db: f64) -> f32 {
    if db <= -24.0 {
        0.0
    } else {
        music_math::decibel_to_linear(if db < -16.0 { db * 2.0 + 16.0 } else { db }) as f32
    }
}

/// One part's phrases with their placement in the transport.
struct RenderPartRequest {
    part: PartId,
    track_no: usize,
    part_position: i32,
    phrases: Vec<Arc<RenderPhrase>>,
    phrase_offset_ms: Vec<f64>,
    phrase_estimated_length_ms: Vec<f64>,
}

/// The track tree of a mixdown and the controls the UI changes while it plays.
pub struct Mixdown {
    pub mix: WaveMix,
    /// One per mixed track, in track order.
    pub faders: Vec<(usize, Arc<FaderControl>)>,
    /// The live Mix-FX of each track when the mix follows the tracks' FX (playback).
    pub live_fx: Vec<(usize, Arc<LiveMixFx>)>,
    /// The background render pass; joined already when the mixdown waited for it.
    pub render: Option<JoinHandle<()>>,
}

#[derive(Clone)]
pub struct RenderEngine {
    project: Arc<UProject>,
    start_tick: i32,
    end_tick: Option<i32>,
    track_no: Option<usize>,
    focus_part: Option<PartId>,
    focus_tick: Option<i32>,
    events: Arc<dyn RenderEvents>,
    on_failure: Option<Arc<dyn Fn() + Send + Sync>>,
}

static XSY_BLEND_CACHE: Lazy<Mutex<HashMap<String, Arc<Vec<f32>>>>> = Lazy::new(Default::default);

impl RenderEngine {
    pub fn new(project: Arc<UProject>, events: Arc<dyn RenderEvents>) -> Self {
        Self { project, start_tick: 0, end_tick: None, track_no: None, focus_part: None, focus_tick: None, events, on_failure: None }
    }

    /// Renders only `[start_tick, end_tick)`; `None` renders to the end.
    pub fn with_range(mut self, start_tick: i32, end_tick: Option<i32>) -> Self {
        self.start_tick = start_tick;
        self.end_tick = end_tick;
        self
    }

    pub fn with_track(mut self, track_no: usize) -> Self {
        self.track_no = Some(track_no);
        self
    }

    /// Pre-render renders the focused part, and phrases near the focus tick, first.
    pub fn with_focus(mut self, focus_part: Option<PartId>, focus_tick: Option<i32>) -> Self {
        self.focus_part = focus_part;
        self.focus_tick = focus_tick;
        self
    }

    /// Called on the render thread when a playback pass fails, before the error is reported.
    pub fn on_failure(mut self, on_failure: Arc<dyn Fn() + Send + Sync>) -> Self {
        self.on_failure = Some(on_failure);
        self
    }

    /// Cancels the previous pass in `cancellation` and installs a fresh token for this one.
    fn renew(cancellation: &mut CancellationToken) -> CancellationToken {
        cancellation.cancel();
        *cancellation = CancellationToken::new();
        cancellation.clone()
    }

    /// For playback (`wait == false`: the pass streams into the session) or export (`wait`: the
    /// pass completes first). Export passes its own planner so it does not clobber the live
    /// playback session.
    pub fn render_mixdown(&self, cancellation: &mut CancellationToken, wait: bool, apply_mix_fx: bool, planner: Arc<MixPlanner>) -> Mixdown {
        self.render_mixdown_with_token(Self::renew(cancellation), wait, apply_mix_fx, planner)
    }

    /// [`Self::render_mixdown`] with a token the caller already installed, for a caller that
    /// cannot hold the token's owner while an export renders.
    pub fn render_mixdown_with_token(&self, token: CancellationToken, wait: bool, apply_mix_fx: bool, planner: Arc<MixPlanner>) -> Mixdown {
        let axis = &self.project.time_axis;
        let start_ms = axis.tick_pos_to_ms_pos(self.start_tick as f64);
        let end_ms = self.end_tick.map_or(f64::INFINITY, |t| axis.tick_pos_to_ms_pos(t as f64));
        let requests: Vec<RenderPartRequest> = self
            .prepare_requests()
            .into_iter()
            .filter(|r| {
                let last_end = r.phrase_offset_ms.iter().zip(&r.phrase_estimated_length_ms).map(|(o, l)| o + l).fold(f64::MIN, f64::max);
                let first_start = r.phrase_offset_ms.iter().cloned().fold(f64::MAX, f64::min);
                !r.phrases.is_empty() && last_end > start_ms && (end_ms.is_infinite() || first_start < end_ms)
            })
            .collect();

        let mut specs = phrase_specs(&requests);
        let mut wave_trims = Vec::new();
        for wave in self.project.parts.iter().filter_map(|p| p.as_wave()) {
            if self.track_no.is_some_and(|t| t != wave.track_no) || wave.samples.is_none() {
                continue;
            }
            let (offset_ms, length_ms, channels, pcm) = wave.trimmed_samples(axis);
            specs.push(SlotSpec::new(wave.id, wave.track_no as i32, 0, offset_ms, length_ms, channels));
            wave_trims.push((wave.id, wave.track_no, offset_ms, length_ms, channels, pcm));
        }
        planner.begin_session(&specs);

        let mut outputs: Vec<Box<dyn SignalSource>> = Vec::new();
        let mut faders = Vec::new();
        let mut live_fx = Vec::new();
        for (i, track) in self.project.tracks.iter().enumerate() {
            if self.track_no.is_some_and(|t| t != i) {
                continue;
            }
            // Wave parts are published before playback can read the slots.
            for (id, _, offset_ms, length_ms, channels, pcm) in wave_trims.iter().filter(|w| w.1 == i) {
                planner.register_wave_pcm(*id, *offset_ms, *length_ms, *channels, pcm.clone());
            }
            let mut fader = Fader::new(Box::new(planner.get_track_source(i as i32)));
            let control = fader.control();
            control.set_scale(decibel_to_volume(if track.muted { -24.0 } else { track.volume }));
            control.set_pan(track.pan as f32);
            fader.set_scale_to_target();
            faders.push((i, control));
            // Playback follows the track's Mix-FX live; export uses a fixed snapshot.
            let output: Box<dyn SignalSource> = if !apply_mix_fx {
                Box::new(fader)
            } else if wait {
                MixFxSource::wrap_with(Box::new(fader), track.mix_fx.as_ref())
            } else {
                let live = LiveMixFx::new(track.mix_fx.clone());
                live_fx.push((i, live.clone()));
                Box::new(MixFxSource::wrap_live(Box::new(fader), live))
            };
            outputs.push(output);
        }

        let engine = self.clone();
        let render = std::thread::Builder::new()
            .name("render-pass".into())
            .spawn(move || {
                if let Err(error) = engine.render_requests(&requests, &token, !wait, &planner) {
                    log::error!("Failed to render: {error:#}");
                    if !wait && !token.is_cancelled() {
                        if let Some(on_failure) = &engine.on_failure {
                            on_failure();
                        }
                        engine.events.error(&failure_of(&error));
                    }
                }
            })
            .expect("spawn render pass");
        let render = if wait {
            let _ = render.join();
            None
        } else {
            Some(render)
        };
        Mixdown { mix: WaveMix::new(outputs), faders, live_fx, render }
    }

    /// For per-track export: renders each track's phrases and returns its slot source, `None` for
    /// tracks without voice parts.
    pub fn render_tracks(&self, cancellation: &mut CancellationToken, planner: &MixPlanner) -> anyhow::Result<Vec<Option<SlotMixSource>>> {
        self.render_tracks_with_token(Self::renew(cancellation), planner)
    }

    /// [`Self::render_tracks`] with a token the caller already installed.
    pub fn render_tracks_with_token(&self, token: CancellationToken, planner: &MixPlanner) -> anyhow::Result<Vec<Option<SlotMixSource>>> {
        let requests = self.prepare_requests();
        let Some(max_track) = requests.iter().map(|r| r.track_no).max() else {
            return Ok(Vec::new());
        };
        planner.begin_session(&phrase_specs(&requests));
        let mut mixes = Vec::new();
        for track_no in 0..=max_track {
            let track_requests: Vec<&RenderPartRequest> = requests.iter().filter(|r| r.track_no == track_no).collect();
            if track_requests.is_empty() {
                mixes.push(None);
                continue;
            }
            self.render_request_refs(&track_requests, &token, false, planner)?;
            mixes.push(Some(planner.get_track_source(track_no as i32)));
        }
        Ok(mixes)
    }

    /// Renders the whole project in the background after a short debounce.
    pub fn pre_render_project(&self, cancellation: &mut CancellationToken, planner: Arc<MixPlanner>) -> JoinHandle<()> {
        self.pre_render_project_after(cancellation, planner, Duration::from_millis(200))
    }

    /// [`Self::pre_render_project`] with the debounce given; a caller that already waited before
    /// taking the project snapshot passes zero.
    pub fn pre_render_project_after(&self, cancellation: &mut CancellationToken, planner: Arc<MixPlanner>, delay: Duration) -> JoinHandle<()> {
        let token = Self::renew(cancellation);
        let engine = self.clone();
        std::thread::Builder::new()
            .name("pre-render".into())
            .spawn(move || {
                std::thread::sleep(delay);
                if token.is_cancelled() {
                    return;
                }
                if let Err(error) = engine.render_requests(&engine.prepare_requests(), &token, false, &planner) {
                    if token.is_cancelled() {
                        return;
                    }
                    log::error!("Failed to pre-render: {error:#}");
                    // During playback this pass feeds the session, so a failure ends playback.
                    if let Some(on_failure) = &engine.on_failure {
                        on_failure();
                    }
                    engine.events.toast("Pianoroll", "Failed to pre-render.", "errors.failed.prerender", &format!("{error:#}"));
                }
            })
            .expect("spawn pre-render")
    }

    fn prepare_requests(&self) -> Vec<RenderPartRequest> {
        let skip_muted = preferences::get().skip_rendering_muted_tracks;
        let mut requests = Vec::new();
        for part in self.project.parts.iter().filter_map(|p| p.as_voice()) {
            if self.track_no.is_some_and(|t| t != part.track_no) {
                continue;
            }
            let Some(track) = self.project.tracks.get(part.track_no) else {
                continue;
            };
            if skip_muted && track.muted {
                continue;
            }
            let mut phrases = crate::phrases_from_part(&self.project, track, part);
            if let Some(end_tick) = self.end_tick {
                phrases.retain(|p| p.end > self.start_tick && p.position < end_tick);
            }
            let (phrase_offset_ms, phrase_estimated_length_ms) =
                phrases.iter().map(|p| (p.layout.start_ms, p.layout.estimated_ms)).unzip();
            requests.push(RenderPartRequest {
                part: part.id,
                track_no: part.track_no,
                part_position: part.position,
                phrases,
                phrase_offset_ms,
                phrase_estimated_length_ms,
            });
        }
        requests
    }

    fn render_requests(&self, requests: &[RenderPartRequest], token: &CancellationToken, playing: bool, planner: &MixPlanner) -> anyhow::Result<()> {
        self.render_request_refs(&requests.iter().collect::<Vec<_>>(), token, playing, planner)
    }

    fn render_request_refs(&self, requests: &[&RenderPartRequest], token: &CancellationToken, playing: bool, planner: &MixPlanner) -> anyhow::Result<()> {
        if requests.is_empty() || token.is_cancelled() {
            return Ok(());
        }
        let mut items: Vec<(usize, usize)> = Vec::new();
        for (r, request) in requests.iter().enumerate() {
            if !request.phrases.is_empty() {
                self.events.rebuild_phrase_blocks(request.part);
            }
            items.extend((0..request.phrases.len()).map(|i| (r, i)));
        }
        if items.is_empty() {
            return Ok(());
        }
        if playing {
            let start_ms = self.project.time_axis.tick_pos_to_ms_pos(self.start_tick as f64);
            let span = |&(r, i): &(usize, usize)| {
                let offset = requests[r].phrase_offset_ms[i];
                (offset, offset + requests[r].phrase_estimated_length_ms[i])
            };
            items.sort_by(|a, b| {
                let (a0, a1) = span(a);
                let (b0, b1) = span(b);
                priority::playback_bucket(a0, a1, start_ms)
                    .cmp(&priority::playback_bucket(b0, b1, start_ms))
                    .then(priority::playback_distance(a0, a1, start_ms).total_cmp(&priority::playback_distance(b0, b1, start_ms)))
            });
        } else if self.focus_part.is_some() || self.focus_tick.is_some() {
            items.sort_by_key(|&(r, i)| {
                let phrase = &requests[r].phrases[i];
                let overlaps = self.focus_tick.is_some_and(|t| phrase.position <= t && phrase.end > t);
                let after = self.focus_tick.map_or(true, |t| phrase.end > t);
                let bucket = priority::pre_render_bucket(self.focus_part == Some(requests[r].part), overlaps, after);
                let distance = self.focus_tick.map_or(0, |t| priority::pre_render_distance(phrase.position, phrase.end, t));
                (bucket, distance)
            });
        }

        let total_phones = items.iter().map(|&(r, i)| requests[r].phrases[i].phones.len() as i32).sum();
        let progress = Progress::new(total_phones, self.events.clone());
        let concurrent: Vec<usize> = (0..items.len())
            .filter(|&k| {
                let phrase = &requests[items[k].0].phrases[items[k].1];
                phrase.renderer.renders_concurrently(phrase)
            })
            .collect();
        let abandoned = AtomicBool::new(false);
        let (sender, receiver) = mpsc::channel::<(usize, PhraseRender)>();

        std::thread::scope(|scope| {
            if !concurrent.is_empty() {
                let (items, progress, abandoned) = (&items, &progress, &abandoned);
                scope.spawn(move || {
                    render_pool().scope_fifo(|pool| {
                        for k in concurrent {
                            let sender = sender.clone();
                            pool.spawn_fifo(move |_| {
                                let (r, i) = items[k];
                                let outcome = if abandoned.load(Ordering::Relaxed) || token.is_cancelled() {
                                    PhraseRender { rendered: Ok(None), published: None }
                                } else {
                                    self.render_phrase(requests[r], &requests[r].phrases[i], progress, token)
                                };
                                let _ = sender.send((k, outcome));
                            });
                        }
                    });
                });
            }
            let result = self.publish_in_order(requests, &items, &progress, token, planner, &receiver);
            abandoned.store(true, Ordering::Relaxed);
            result
        })?;
        progress.clear();
        self.events.waveform_ready();
        Ok(())
    }

    /// Renders one phrase: its samples (`None` when cancelled) and the real curves it reported.
    fn render_phrase(&self, request: &RenderPartRequest, phrase: &Arc<RenderPhrase>, progress: &Progress, token: &CancellationToken) -> PhraseRender {
        let published: Mutex<Option<Vec<RealCurveUpdate>>> = Mutex::new(None);
        let rendered = {
            let report = |results: &[RenderRealCurveResult]| {
                let updates = real_curve::build_updates(request.part_position, phrase.position, phrase.hash, results);
                if !updates.is_empty() {
                    self.events.real_curves_updated(request.part, &updates);
                    *published.lock() = Some(updates);
                }
            };
            let phrase_events = phrase.renderer.supports_real_curve().then(|| RenderPhraseEvents::new(Some(Box::new(report))));
            let context = RenderContext {
                progress,
                track_no: request.track_no,
                cancellation: token,
                is_pre_render: true,
                events: &*self.events,
                phrase_events: phrase_events.as_ref(),
            };
            let use_xsy = phrase.xsy.as_ref().is_some_and(|x| x.iter().any(|&v| v > 0.0));
            if use_xsy {
                self.render_xsy(phrase, &context, token)
            } else {
                phrase.renderer.render(phrase, &context).map(|result| (!token.is_cancelled()).then(|| result.samples.unwrap_or_default()))
            }
        };
        PhraseRender { rendered, published: published.into_inner() }
    }

    /// Takes the phrases in `items` order, rendering here the ones the pool does not render and
    /// waiting for the others on `receiver`, and publishes each to the planner and the events.
    fn publish_in_order(
        &self,
        requests: &[&RenderPartRequest],
        items: &[(usize, usize)],
        progress: &Progress,
        token: &CancellationToken,
        planner: &MixPlanner,
        receiver: &mpsc::Receiver<(usize, PhraseRender)>,
    ) -> anyhow::Result<()> {
        // Only full-project passes keep the real curves trimmed to what was rendered; a partial
        // playback pass must not trim curves outside its window.
        let maintain_coverage = self.start_tick == 0 && self.end_tick.is_none();
        let mut coverage: HashMap<PartId, Vec<(i32, i32)>> = HashMap::new();
        let mut completed = vec![0usize; requests.len()];
        let mut waveform = WaveformRefresh::default();
        let mut pooled: HashMap<usize, PhraseRender> = HashMap::new();

        for (k, &(r, i)) in items.iter().enumerate() {
            if token.is_cancelled() {
                break;
            }
            let request = requests[r];
            let phrase = &request.phrases[i];
            let outcome = if phrase.renderer.renders_concurrently(phrase) {
                loop {
                    if let Some(outcome) = pooled.remove(&k) {
                        break outcome;
                    }
                    let (done, outcome) = receiver.recv().expect("the pool renders every concurrent phrase");
                    pooled.insert(done, outcome);
                }
            } else {
                self.render_phrase(request, phrase, progress, token)
            };
            let Some(samples) = outcome.rendered? else {
                break;
            };
            planner.register_pcm(request.part, phrase.hash, request.phrase_offset_ms[i], request.phrase_estimated_length_ms[i], 1, samples);
            waveform.request(&*self.events);

            let mut updates = outcome.published;
            if updates.is_none() && phrase.renderer.supports_real_curve() {
                updates = Some(real_curve::load_phrase_updates(request.part_position, phrase)).filter(|u| !u.is_empty());
                if let Some(updates) = &updates {
                    self.events.real_curves_updated(request.part, updates);
                }
            }
            if let (true, Some(updates)) = (maintain_coverage, &updates) {
                coverage.entry(request.part).or_default().extend(updates.iter().filter(|u| u.is_valid()).map(|u| (u.start_tick, u.end_tick)));
            }
            self.events.phrase_render_state(request.part, phrase.position, phrase.end, true);
            completed[r] += 1;
            if completed[r] == request.phrases.len() {
                planner.mark_part_complete(request.part, request.phrases.iter().map(|p| p.hash));
                if let Some(ranges) = coverage.get(&request.part).filter(|r| !r.is_empty() && phrase.renderer.supports_real_curve()) {
                    self.events.real_curve_coverage(request.part, ranges);
                }
                self.events.part_rendered(request.part);
            }
        }
        Ok(())
    }

    /// Cross synthesis: renders the phrase and its oto2 variant and blends them by the xsy curve.
    /// `None` when cancelled.
    fn render_xsy(&self, phrase: &Arc<RenderPhrase>, context: &RenderContext, token: &CancellationToken) -> anyhow::Result<Option<Vec<f32>>> {
        let otos: Vec<String> = phrase
            .phones
            .iter()
            .map(|p| format!("{}:{}", p.oto2.as_ref().map_or("", |o| o.set.as_str()), p.oto2.as_ref().map_or("", |o| o.alias.as_str())))
            .collect();
        let key = format!("{:016x}|{}", phrase.hash, otos.join(","));
        if let Some(blended) = XSY_BLEND_CACHE.lock().get(&key) {
            return Ok(Some(blended.to_vec()));
        }
        let samples_a = phrase.renderer.render(phrase, context)?.samples.unwrap_or_default();
        if token.is_cancelled() {
            return Ok(None);
        }
        let variant = phrase.build_xsy_variant();
        let variant_context = RenderContext { phrase_events: None, ..*context };
        let samples_b = phrase.renderer.render(&variant, &variant_context)?.samples.unwrap_or_default();
        if token.is_cancelled() {
            return Ok(None);
        }

        const FFT_SIZE: usize = 2048;
        const HOP_SIZE: usize = 512;
        let total = samples_a.len().max(samples_b.len());
        let frame_count = (total.saturating_sub(FFT_SIZE) / HOP_SIZE + 1).max(1);
        let xsy = phrase.xsy.as_ref().expect("xsy phrases have the curve");
        let pitch_start = phrase.pitch_start_tick();
        let ratios: Vec<f32> = (0..frame_count)
            .map(|f| {
                let Some(&last) = xsy.last() else {
                    return 0.0;
                };
                let time_ms = phrase.position_ms - phrase.leading_ms + (f * HOP_SIZE) as f64 / 44100.0 * 1000.0;
                let tick = self.project.time_axis.ms_pos_to_tick_pos(time_ms) as f64;
                let index = ((tick - pitch_start as f64) / 5.0).max(0.0) as usize;
                (xsy.get(index).copied().unwrap_or(last) / 100.0).clamp(0.0, 1.0)
            })
            .collect();
        let blended = stft_blend(Some(&samples_a), Some(&samples_b), Some(&ratios), None, None);
        let mut cache = XSY_BLEND_CACHE.lock();
        if cache.len() > 1024 {
            cache.clear();
        }
        cache.insert(key, Arc::new(blended.clone()));
        Ok(Some(blended))
    }
}

fn phrase_specs(requests: &[RenderPartRequest]) -> Vec<SlotSpec> {
    let mut specs = Vec::new();
    for request in requests {
        for (i, phrase) in request.phrases.iter().enumerate() {
            specs.push(SlotSpec::new(
                request.part,
                request.track_no as i32,
                phrase.hash,
                request.phrase_offset_ms[i],
                request.phrase_estimated_length_ms[i],
                1,
            ));
        }
    }
    specs
}

/// The failure as the application shows it, by the kind of error.
pub fn failure_of(error: &anyhow::Error) -> RenderFailure {
    let detail = format!("{error:#}");
    if let Some(custom) = error.downcast_ref::<MessageCustomizableError>() {
        return RenderFailure {
            message: custom.message.clone(),
            translatable_message: custom.translatable_message.clone(),
            detail: custom.detail.clone().unwrap_or(detail),
            missing_tool: false,
        };
    }
    let translatable = if error.downcast_ref::<ResamplerFailedError>().is_some() {
        "<translate:errors.resampler.failed.message>"
    } else {
        "<translate:errors.failed.render>"
    };
    let missing_tool = error.downcast_ref::<NoResamplerError>().is_some() || error.downcast_ref::<NoWavtoolError>().is_some();
    RenderFailure { message: "Failed to render.".into(), translatable_message: translatable.into(), detail, missing_tool }
}

/// Coalesces progressive waveform repaints to about 10 Hz; the pass ends with a final repaint.
#[derive(Default)]
struct WaveformRefresh {
    last: Option<Instant>,
}

impl WaveformRefresh {
    const INTERVAL: Duration = Duration::from_millis(100);

    fn request(&mut self, events: &dyn RenderEvents) {
        let now = Instant::now();
        if self.last.map_or(true, |last| now - last >= Self::INTERVAL) {
            self.last = Some(now);
            events.waveform_ready();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decibel_to_volume_silences_minus_24_db_and_below() {
        assert_eq!(decibel_to_volume(-24.0), 0.0);
        assert_eq!(decibel_to_volume(0.0), 1.0);
    }

    #[test]
    fn decibel_to_volume_doubles_the_slope_below_minus_16_db() {
        assert_eq!(decibel_to_volume(-20.0), music_math::decibel_to_linear(-24.0) as f32);
    }

    #[test]
    fn failure_of_a_resampler_error_asks_to_check_the_resampler() {
        let error = anyhow::Error::from(ResamplerFailedError("exit code 1".into()));

        assert_eq!(failure_of(&error).translatable_message, "<translate:errors.resampler.failed.message>");
    }

    #[test]
    fn failure_of_a_missing_resampler_or_wavtool_is_a_missing_tool() {
        assert!(failure_of(&anyhow::Error::from(NoResamplerError)).missing_tool);
        assert!(failure_of(&anyhow::Error::from(NoWavtoolError)).missing_tool);
        assert!(!failure_of(&anyhow::anyhow!("boom")).missing_tool);
    }
}
