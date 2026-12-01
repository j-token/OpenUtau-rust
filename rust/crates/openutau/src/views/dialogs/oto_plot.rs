//! `OtoPlot`: the waveform, the mel spectrogram with the .frq pitch over it, and the oto
//! timing of the selected sample. W, S, A, D and F zoom and pan it, the wheel zooms at the
//! pointer and a left drag pans.
//!
//! The spectrogram is NWaves' `FilterbankExtractor` with triangular mel bands, rebuilt here:
//! Hann frames of 1024 samples centred by half a frame of padding, the unnormalized power
//! spectrum, and the log of each band floored at 1e-4.

use std::cell::RefCell;
use std::path::Path;
use std::sync::Arc;

use gpui::{point, px, size, App, Bounds, Hsla, PathBuilder, Pixels, RenderImage, Rgba, SharedString, Window};
use image::{Frame, RgbaImage};
use realfft::RealFftPlanner;

const FFT_SIZE: usize = 1024;
const MEL_SIZE: usize = 80;
const ZOOM_IN_MEL: usize = 8;
const MIN_SPAN_SECONDS: f64 = 0.1;
const LABEL_SIZE: f32 = 12.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct OtoTiming {
    pub cutoff: f64,
    pub offset: f64,
    pub consonant: f64,
    pub preutter: f64,
    pub overlap: f64,
}

/// NWaves' `WaveFile.Signals[0]`: the first channel, scaled to -1..1.
pub struct Wave {
    pub path: String,
    pub samples: Vec<f32>,
    pub sample_rate: u32,
}

impl Wave {
    pub fn load(path: &str) -> anyhow::Result<Wave> {
        let file = openutau_audio::format::open_file(Path::new(path))?;
        let channels = file.channels().max(1);
        let samples = file.read_samples()?.into_iter().step_by(channels).collect();
        Ok(Wave { path: path.to_string(), samples, sample_rate: file.sample_rate() })
    }

    pub fn duration(&self) -> f64 {
        self.samples.len() as f64 / self.sample_rate as f64
    }
}

/// The .frq pitch beside a sample: its hop size and the f0 of each hop.
pub fn load_f0(path: &str) -> Option<(i32, Vec<f64>)> {
    let frq = openutau_classic::frq::Frq::load(path).ok()??;
    Some((frq.hop_size, frq.f0))
}

/// NWaves' `Scale.HerzToMel`.
fn herz_to_mel(herz: f64) -> f64 {
    1127.0 * (herz / 700.0 + 1.0).ln()
}

fn mel_to_herz(mel: f64) -> f64 {
    ((mel / 1127.0).exp() - 1.0) * 700.0
}

/// `FilterBanks.Triangular(fftSize, rate, FilterBanks.MelBands(count, rate, highFreq: high))`.
fn mel_filter_bank(fft_size: usize, sample_rate: f64, high_freq: f64) -> Vec<Vec<f64>> {
    let low_mel = herz_to_mel(0.0);
    let step = (herz_to_mel(high_freq) - low_mel) / (MEL_SIZE + 1) as f64;
    let edges: Vec<f64> = (0..MEL_SIZE + 2).map(|i| mel_to_herz(low_mel + i as f64 * step)).collect();
    let resolution = sample_rate / fft_size as f64;
    (0..MEL_SIZE)
        .map(|band| {
            let (left, center, right) = (edges[band], edges[band + 1], edges[band + 2]);
            (0..=fft_size / 2)
                .map(|bin| {
                    let herz = bin as f64 * resolution;
                    if herz > left && herz <= center {
                        (herz - left) / (center - left)
                    } else if herz > center && herz < right {
                        (right - herz) / (right - center)
                    } else {
                        0.0
                    }
                })
                .collect()
        })
        .collect()
}

/// `OtoPlot.GetMel`: one column per hop of `rate / 400`, the lowest band in the bottom row.
pub fn mel_heatmap(wave: &Wave, zoom_in_mel: bool) -> (usize, usize, Vec<f64>) {
    let zoom_in = if zoom_in_mel { ZOOM_IN_MEL } else { 1 };
    let rate = wave.sample_rate as usize;
    let fft_size = FFT_SIZE * (zoom_in / 4).max(1);
    let hop = (rate / 400).max(1);
    let bank = mel_filter_bank(fft_size, rate as f64, (rate / 2 / zoom_in) as f64);
    let window: Vec<f64> =
        (0..fft_size).map(|i| 0.5 - 0.5 * (2.0 * std::f64::consts::PI * i as f64 / (fft_size - 1) as f64).cos()).collect();

    let mut padded = vec![0f32; fft_size / 2];
    padded.extend_from_slice(&wave.samples);
    padded.extend(std::iter::repeat_n(0f32, fft_size / 2));
    let columns = if padded.len() >= fft_size { (padded.len() - fft_size) / hop + 1 } else { 0 };

    let fft = RealFftPlanner::<f64>::new().plan_fft_forward(fft_size);
    let mut frame = fft.make_input_vec();
    let mut spectrum = fft.make_output_vec();
    let mut heatmap = vec![0.0; MEL_SIZE * columns];
    for column in 0..columns {
        let start = column * hop;
        for (i, value) in frame.iter_mut().enumerate() {
            *value = padded[start + i] as f64 * window[i];
        }
        if fft.process(&mut frame, &mut spectrum).is_err() {
            continue;
        }
        let power: Vec<f64> = spectrum.iter().map(|c| c.re * c.re + c.im * c.im).collect();
        for (band, filter) in bank.iter().enumerate() {
            let energy: f64 = filter.iter().zip(&power).map(|(f, p)| f * p).sum();
            heatmap[(MEL_SIZE - 1 - band) * columns + column] = energy.max(1e-4).ln();
        }
    }
    (columns, MEL_SIZE, heatmap)
}

/// `OtoPlot.UpdateMel`: the heatmap scaled to its own range and colored with Viridis.
fn mel_image(wave: &Wave, zoom_in_mel: bool) -> Option<Arc<RenderImage>> {
    let (width, height, heatmap) = mel_heatmap(wave, zoom_in_mel);
    if width == 0 {
        return None;
    }
    let min = heatmap.iter().copied().fold(f64::INFINITY, f64::min);
    let range = heatmap.iter().copied().fold(f64::NEG_INFINITY, f64::max) - min;
    let mut bgra = vec![0u8; width * height * 4];
    if range > 0.0 {
        for (pixel, value) in bgra.chunks_exact_mut(4).zip(&heatmap) {
            let intensity = ((value - min) / range * 255.0).clamp(0.0, 255.0) as u8;
            let (r, g, b) = viridis(intensity);
            pixel.copy_from_slice(&[b, g, r, 0xFF]);
        }
    }
    bgra_image(width as u32, height as u32, bgra)
}

fn bgra_image(width: u32, height: u32, bgra: Vec<u8>) -> Option<Arc<RenderImage>> {
    let buffer = RgbaImage::from_raw(width, height, bgra)?;
    Some(Arc::new(RenderImage::new(vec![Frame::new(buffer)])))
}

/// `OtoPlot.UpdateWav`: the waveform as blue pixels, one min-max column per pixel when a
/// pixel spans more than 64 samples, else a line through the samples.
pub fn wave_pixels(samples: &[f32], duration: f64, x_start: f64, x_span: f64, width: usize, height: usize) -> Vec<bool> {
    let mut pixels = vec![false; width * height];
    if samples.is_empty() || width == 0 || height == 0 {
        return pixels;
    }
    let last = (samples.len() - 1) as f64;
    let start_sample = (x_start / duration * samples.len() as f64).clamp(0.0, last) as usize;
    let end_sample = ((x_start + x_span) / duration * samples.len() as f64).clamp(0.0, last) as usize;
    // The original divides two ints here, so a pixel spans a whole number of samples.
    let samples_per_pixel = ((end_sample - start_sample) / width) as f64;
    let max_y = (height - 1) as f64;
    let y_of = |sample: f64| (max_y * (0.5 - sample / 2.0)).clamp(0.0, max_y);
    if samples_per_pixel > 64.0 {
        for x in 0..width {
            let from = start_sample + (samples_per_pixel * x as f64) as usize;
            let to = start_sample + (samples_per_pixel * (x + 1) as f64) as usize;
            let (min, max) = samples[from..to.min(samples.len())]
                .iter()
                .fold((0.0f64, 0.0f64), |(min, max), &s| (min.min(s as f64), max.max(s as f64)));
            for y in y_of(max) as usize..=y_of(min) as usize {
                pixels[y * width + x] = true;
            }
        }
        return pixels;
    }
    let (mut last_x, mut last_y) = (0.0, 0.0);
    for i in start_sample..end_sample {
        let x = ((i - start_sample) as f64 / samples_per_pixel).clamp(0.0, (width - 1) as f64);
        let y = y_of(samples[i] as f64);
        if i > start_sample {
            let (dx, dy) = if x - last_x > (y - last_y).abs() {
                (1.0, (y - last_y) / (x - last_x))
            } else {
                ((x - last_x) / (y - last_y).abs(), (y - last_y).signum())
            };
            let (mut xx, mut yy) = (last_x, last_y);
            while xx < x {
                let index = yy.round_ties_even() as usize * width + xx.round_ties_even() as usize;
                if let Some(pixel) = pixels.get_mut(index) {
                    *pixel = true;
                }
                xx += dx;
                yy += dy;
            }
        }
        last_x = x;
        last_y = y;
    }
    pixels
}

fn viridis(value: u8) -> (u8, u8, u8) {
    let color = VIRIDIS[value as usize];
    ((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

#[derive(Clone, Copy, PartialEq)]
struct WaveImageKey {
    width: usize,
    height: usize,
    x_start: f64,
    x_span: f64,
}

pub struct OtoPlot {
    wave: Option<Arc<Wave>>,
    pub f0: Option<(i32, Vec<f64>)>,
    pub timing: OtoTiming,
    zoom_in_mel: bool,
    x_start: f64,
    x_span: f64,
    pointer_x: f32,
    pan_from: Option<f32>,
    mel: Option<Arc<RenderImage>>,
    wave_image: RefCell<Option<(WaveImageKey, Arc<RenderImage>)>>,
    stale_images: RefCell<Vec<Arc<RenderImage>>>,
    pub bounds: RefCell<Option<Bounds<Pixels>>>,
}

impl Default for OtoPlot {
    fn default() -> Self {
        OtoPlot {
            wave: None,
            f0: None,
            timing: OtoTiming::default(),
            zoom_in_mel: false,
            x_start: 0.0,
            x_span: 0.0,
            pointer_x: 0.0,
            pan_from: None,
            mel: None,
            wave_image: RefCell::new(None),
            stale_images: RefCell::new(Vec::new()),
            bounds: RefCell::new(None),
        }
    }
}

impl OtoPlot {
    pub fn wave(&self) -> Option<&Arc<Wave>> {
        self.wave.as_ref()
    }

    pub fn zoom_in_mel(&self) -> bool {
        self.zoom_in_mel
    }

    pub fn set_wave(&mut self, wave: Option<Arc<Wave>>) {
        self.x_start = 0.0;
        if let Some(wave) = &wave {
            self.x_span = wave.duration();
        }
        self.wave = wave;
        self.update_mel();
    }

    pub fn set_zoom_in_mel(&mut self, zoom_in_mel: bool) {
        self.zoom_in_mel = zoom_in_mel;
        self.update_mel();
    }

    fn update_mel(&mut self) {
        if let Some(old) = self.mel.take() {
            self.stale_images.borrow_mut().push(old);
        }
        self.mel = self.wave.as_ref().and_then(|wave| mel_image(wave, self.zoom_in_mel));
    }

    fn width(&self) -> f64 {
        self.bounds.borrow().map_or(0.0, |b| f32::from(b.size.width) as f64)
    }

    pub fn pan(&mut self, delta: f64) {
        let Some(duration) = self.wave.as_ref().map(|w| w.duration()) else {
            return;
        };
        self.x_start += delta * self.x_span;
        self.x_span = self.x_span.min(duration);
        self.x_start = self.x_start.max(0.0).min(duration - self.x_span);
    }

    pub fn zoom(&mut self, mult: f64, center: f64) {
        let Some(duration) = self.wave.as_ref().map(|w| w.duration()) else {
            return;
        };
        let x_center = self.x_start + self.x_span * center;
        self.x_span = (self.x_span * mult).max(MIN_SPAN_SECONDS).min(duration);
        self.x_start = (x_center - self.x_span * center).max(0.0).min(duration - self.x_span);
    }

    /// `GetPointerMs`: the time under the last pointer position.
    pub fn pointer_ms(&self) -> f64 {
        let width = self.width();
        if width <= 0.0 {
            return self.x_start * 1000.0;
        }
        (self.pointer_x as f64 / width * self.x_span + self.x_start) * 1000.0
    }

    pub fn pointer_down(&mut self, x: f32) {
        self.pointer_x = x;
        self.pan_from = Some(x);
    }

    pub fn pointer_up(&mut self) {
        self.pan_from = None;
    }

    /// Returns whether the plot moved.
    pub fn pointer_move(&mut self, x: f32, left_pressed: bool) -> bool {
        self.pointer_x = x;
        let Some(from) = self.pan_from.filter(|_| left_pressed) else {
            self.pan_from = None;
            return false;
        };
        let width = self.width();
        if width > 0.0 {
            self.pan((from - x) as f64 / width);
        }
        self.pan_from = Some(x);
        true
    }

    pub fn wheel(&mut self, x: f32, delta_y: f32) {
        let width = self.width();
        if width > 0.0 && delta_y != 0.0 {
            self.zoom(1.0 - 0.25 * delta_y.signum() as f64, x as f64 / width);
        }
    }

    pub fn paint(&self, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        *self.bounds.borrow_mut() = Some(bounds);
        for image in self.stale_images.borrow_mut().drain(..) {
            let _ = window.drop_image(image);
        }
        let width = f32::from(bounds.size.width);
        let height = f32::from(bounds.size.height);
        let Some(wave) = &self.wave else {
            return;
        };
        window.with_content_mask(Some(gpui::ContentMask { bounds }), |window| {
            if let Some(image) = self.wave_image(wave, width as usize, (height / 3.0) as usize) {
                let wave_bounds = Bounds { origin: bounds.origin, size: size(px(width), px(height / 3.0)) };
                let _ = window.paint_image(wave_bounds, Default::default(), image, 0, false);
            }
            if let Some(mel) = &self.mel {
                let duration = wave.duration();
                let full_width = width as f64 * duration / self.x_span;
                let left = -(self.x_start / self.x_span) * width as f64;
                let mel_bounds = Bounds {
                    origin: bounds.origin + point(px(left as f32), px(height / 3.0)),
                    size: size(px(full_width as f32), px(height * 2.0 / 3.0)),
                };
                let _ = window.paint_image(mel_bounds, Default::default(), mel.clone(), 0, false);
                self.paint_f0(wave, bounds, window);
            }
            self.paint_timing(wave, bounds, window, cx);
        });
    }

    fn wave_image(&self, wave: &Wave, width: usize, height: usize) -> Option<Arc<RenderImage>> {
        let key = WaveImageKey { width, height, x_start: self.x_start, x_span: self.x_span };
        if let Some((cached_key, image)) = &*self.wave_image.borrow() {
            if *cached_key == key {
                return Some(image.clone());
            }
        }
        let pixels = wave_pixels(&wave.samples, wave.duration(), self.x_start, self.x_span, width, height);
        let mut bgra = vec![0u8; width * height * 4];
        for (pixel, on) in bgra.chunks_exact_mut(4).zip(pixels) {
            if on {
                pixel.copy_from_slice(&[0xFF, 0, 0, 0xFF]);
            }
        }
        let image = bgra_image(width as u32, height as u32, bgra)?;
        if let Some((_, old)) = self.wave_image.borrow_mut().replace((key, image.clone())) {
            self.stale_images.borrow_mut().push(old);
        }
        Some(image)
    }

    fn paint_f0(&self, wave: &Wave, bounds: Bounds<Pixels>, window: &mut Window) {
        let Some((hop_size, f0)) = &self.f0 else {
            return;
        };
        let width = f32::from(bounds.size.width) as f64;
        let height = f32::from(bounds.size.height) as f64;
        let zoom_in = if self.zoom_in_mel { ZOOM_IN_MEL } else { 1 } as u32;
        let rate = wave.sample_rate as f64;
        let high = herz_to_mel((wave.sample_rate / 2 / zoom_in) as f64);
        let low = herz_to_mel(0.0);
        let mut builder = PathBuilder::stroke(px(1.0));
        for (i, herz) in f0.iter().enumerate() {
            let seconds = i as f64 * *hop_size as f64 / rate;
            let x = (seconds - self.x_start) * width / self.x_span;
            let y = height - herz_to_mel(*herz) / (high - low) * (height * 2.0 / 3.0);
            let at = bounds.origin + point(px(x as f32), px(y as f32));
            if i == 0 {
                builder.move_to(at);
            } else {
                builder.line_to(at);
            }
        }
        if let Ok(path) = builder.build() {
            window.paint_path(path, gpui::white());
        }
    }

    fn paint_timing(&self, wave: &Wave, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
        let width = (f32::from(bounds.size.width) as i32) as f64;
        let height = (f32::from(bounds.size.height) / 3.0) as i32 as f64;
        let full_height = f32::from(bounds.size.height) as f64;
        let t = self.timing;
        let ms_to_x = 0.001 / self.x_span * width;
        let x_offset = self.x_start / self.x_span * width;
        let total_ms = wave.duration() * 1000.0;
        let cutoff = if t.cutoff >= 0.0 { total_ms - t.cutoff } else { t.offset - t.cutoff };
        let offset_x = t.offset * ms_to_x - x_offset;
        let consonant_x = (t.offset + t.consonant) * ms_to_x - x_offset;
        let preutter_x = (t.offset + t.preutter) * ms_to_x - x_offset;
        let overlap_x = (t.offset + t.overlap) * ms_to_x - x_offset;
        let cutoff_x = cutoff * ms_to_x - x_offset;

        let blue_fill = Rgba { r: 173.0 / 255.0, g: 216.0 / 255.0, b: 230.0 / 255.0, a: 0.5 };
        let pink_fill = Rgba { r: 1.0, g: 192.0 / 255.0, b: 203.0 / 255.0, a: 0.5 };
        let fill = |window: &mut Window, x: f64, w: f64, color: Rgba| {
            let rect = Bounds { origin: bounds.origin + point(px(x as f32), px(0.0)), size: size(px(w as f32), px(height as f32)) };
            window.paint_quad(gpui::fill(rect, color));
        };
        if offset_x > 0.0 {
            fill(window, 0.0, offset_x, blue_fill);
        }
        if consonant_x > offset_x {
            fill(window, offset_x, consonant_x - offset_x, pink_fill);
        }
        if cutoff_x <= width {
            fill(window, cutoff_x, width - cutoff_x, blue_fill);
        }

        let line = |window: &mut Window, points: &[(f64, f64)], thickness: f32, color: Rgba| {
            let mut builder = PathBuilder::stroke(px(thickness));
            for (i, (x, y)) in points.iter().enumerate() {
                let at = bounds.origin + point(px(*x as f32), px(*y as f32));
                if i == 0 {
                    builder.move_to(at);
                } else {
                    builder.line_to(at);
                }
            }
            if let Ok(path) = builder.build() {
                window.paint_path(path, color);
            }
        };
        let envelope = gpui::rgb(0x4EA6EA);
        line(window, &[(offset_x, height), (overlap_x, 1.0), (cutoff_x, 1.0), (cutoff_x, height)], 2.0, envelope);
        let lime = gpui::rgb(0x00FF00);
        let red = gpui::rgb(0xFF0000);
        line(window, &[(overlap_x + 0.5, 0.0), (overlap_x + 0.5, full_height)], 1.0, lime);
        line(window, &[(preutter_x + 0.5, 0.0), (preutter_x + 0.5, full_height)], 1.0, red);
        paint_label(window, cx, "OVL", bounds.origin + point(px(overlap_x as f32), px(height as f32)), lime);
        paint_label(window, cx, "PRE", bounds.origin + point(px(preutter_x as f32), px(height as f32)), red);
    }
}

fn paint_label(window: &mut Window, cx: &mut App, text: &'static str, origin: gpui::Point<Pixels>, color: Rgba) {
    let run = gpui::TextRun {
        len: text.len(),
        font: window.text_style().font(),
        color: Hsla::from(color),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window.text_system().shape_line(SharedString::from(text), px(LABEL_SIZE), &[run], None);
    let line_height = crate::theme::line_height(LABEL_SIZE).round();
    let _ = line.paint(origin, px(line_height), window, cx);
}

const VIRIDIS: [u32; 256] = [
    0x440154, 0x440255, 0x440357, 0x450558, 0x45065A, 0x45085B, 0x46095C, 0x460B5E,
    0x460C5F, 0x460E61, 0x470F62, 0x471163, 0x471265, 0x471466, 0x471567, 0x471669,
    0x47186A, 0x48196B, 0x481A6C, 0x481C6E, 0x481D6F, 0x481E70, 0x482071, 0x482172,
    0x482273, 0x482374, 0x472575, 0x472676, 0x472777, 0x472878, 0x472A79, 0x472B7A,
    0x472C7B, 0x462D7C, 0x462F7C, 0x46307D, 0x46317E, 0x45327F, 0x45347F, 0x453580,
    0x453681, 0x443781, 0x443982, 0x433A83, 0x433B83, 0x433C84, 0x423D84, 0x423E85,
    0x424085, 0x414186, 0x414286, 0x404387, 0x404487, 0x3F4587, 0x3F4788, 0x3E4888,
    0x3E4989, 0x3D4A89, 0x3D4B89, 0x3D4C89, 0x3C4D8A, 0x3C4E8A, 0x3B508A, 0x3B518A,
    0x3A528B, 0x3A538B, 0x39548B, 0x39558B, 0x38568B, 0x38578C, 0x37588C, 0x37598C,
    0x365A8C, 0x365B8C, 0x355C8C, 0x355D8C, 0x345E8D, 0x345F8D, 0x33608D, 0x33618D,
    0x32628D, 0x32638D, 0x31648D, 0x31658D, 0x31668D, 0x30678D, 0x30688D, 0x2F698D,
    0x2F6A8D, 0x2E6B8E, 0x2E6C8E, 0x2E6D8E, 0x2D6E8E, 0x2D6F8E, 0x2C708E, 0x2C718E,
    0x2C728E, 0x2B738E, 0x2B748E, 0x2A758E, 0x2A768E, 0x2A778E, 0x29788E, 0x29798E,
    0x287A8E, 0x287A8E, 0x287B8E, 0x277C8E, 0x277D8E, 0x277E8E, 0x267F8E, 0x26808E,
    0x26818E, 0x25828E, 0x25838D, 0x24848D, 0x24858D, 0x24868D, 0x23878D, 0x23888D,
    0x23898D, 0x22898D, 0x228A8D, 0x228B8D, 0x218C8D, 0x218D8C, 0x218E8C, 0x208F8C,
    0x20908C, 0x20918C, 0x1F928C, 0x1F938B, 0x1F948B, 0x1F958B, 0x1F968B, 0x1E978A,
    0x1E988A, 0x1E998A, 0x1E998A, 0x1E9A89, 0x1E9B89, 0x1E9C89, 0x1E9D88, 0x1E9E88,
    0x1E9F88, 0x1EA087, 0x1FA187, 0x1FA286, 0x1FA386, 0x20A485, 0x20A585, 0x21A685,
    0x21A784, 0x22A784, 0x23A883, 0x23A982, 0x24AA82, 0x25AB81, 0x26AC81, 0x27AD80,
    0x28AE7F, 0x29AF7F, 0x2AB07E, 0x2BB17D, 0x2CB17D, 0x2EB27C, 0x2FB37B, 0x30B47A,
    0x32B57A, 0x33B679, 0x35B778, 0x36B877, 0x38B976, 0x39B976, 0x3BBA75, 0x3DBB74,
    0x3EBC73, 0x40BD72, 0x42BE71, 0x44BE70, 0x45BF6F, 0x47C06E, 0x49C16D, 0x4BC26C,
    0x4DC26B, 0x4FC369, 0x51C468, 0x53C567, 0x55C666, 0x57C665, 0x59C764, 0x5BC862,
    0x5EC961, 0x60C960, 0x62CA5F, 0x64CB5D, 0x67CC5C, 0x69CC5B, 0x6BCD59, 0x6DCE58,
    0x70CE56, 0x72CF55, 0x74D054, 0x77D052, 0x79D151, 0x7CD24F, 0x7ED24E, 0x81D34C,
    0x83D34B, 0x86D449, 0x88D547, 0x8BD546, 0x8DD644, 0x90D643, 0x92D741, 0x95D73F,
    0x97D83E, 0x9AD83C, 0x9DD93A, 0x9FD938, 0xA2DA37, 0xA5DA35, 0xA7DB33, 0xAADB32,
    0xADDC30, 0xAFDC2E, 0xB2DD2C, 0xB5DD2B, 0xB7DD29, 0xBADE27, 0xBDDE26, 0xBFDF24,
    0xC2DF22, 0xC5DF21, 0xC7E01F, 0xCAE01E, 0xCDE01D, 0xCFE11C, 0xD2E11B, 0xD4E11A,
    0xD7E219, 0xDAE218, 0xDCE218, 0xDFE318, 0xE1E318, 0xE4E318, 0xE7E419, 0xE9E419,
    0xECE41A, 0xEEE51B, 0xF1E51C, 0xF3E51E, 0xF6E61F, 0xF8E621, 0xFAE622, 0xFDE724,
];

#[cfg(test)]
mod tests {
    use super::*;

    fn plot_of(duration_seconds: f64, width: f32) -> OtoPlot {
        let mut plot = OtoPlot::default();
        let wave = Wave { path: String::new(), samples: vec![0.0; (duration_seconds * 1000.0) as usize], sample_rate: 1000 };
        plot.wave = Some(Arc::new(wave));
        plot.x_span = duration_seconds;
        *plot.bounds.borrow_mut() = Some(Bounds { origin: point(px(0.0), px(0.0)), size: size(px(width), px(100.0)) });
        plot
    }

    #[test]
    fn zooming_in_keeps_the_centre_and_stops_at_a_tenth_of_a_second() {
        let mut plot = plot_of(2.0, 1000.0);

        plot.zoom(0.5, 0.5);
        assert_eq!((plot.x_start, plot.x_span), (0.5, 1.0));

        plot.zoom(0.01, 0.5);
        assert_eq!((plot.x_start, plot.x_span), (0.95, 0.1));
    }

    #[test]
    fn panning_stops_at_the_end_of_the_sample() {
        let mut plot = plot_of(2.0, 1000.0);
        plot.zoom(0.5, 0.0);

        plot.pan(5.0);

        assert_eq!((plot.x_start, plot.x_span), (1.0, 1.0));
    }

    #[test]
    fn the_pointer_time_follows_zoom_and_pan() {
        let mut plot = plot_of(2.0, 1000.0);
        plot.zoom(0.5, 0.0);
        plot.pan(0.5);

        plot.pointer_move(250.0, false);

        assert_eq!(plot.pointer_ms(), 750.0);
    }

    #[test]
    fn mel_bands_are_triangles_between_mel_spaced_edges() {
        let bank = mel_filter_bank(1024, 44100.0, 22050.0);

        assert_eq!(bank.len(), 80);
        assert_eq!(bank[0].len(), 513);
        let peak = bank[10].iter().copied().fold(0.0, f64::max);
        assert!(peak > 0.5 && peak <= 1.0);
    }

    #[test]
    fn a_quiet_sample_draws_a_flat_line_through_the_middle() {
        let samples = vec![0.0f32; 1000];

        let pixels = wave_pixels(&samples, 1.0, 0.0, 1.0, 10, 5);

        let lit_rows: Vec<usize> = (0..5).filter(|y| pixels[y * 10..y * 10 + 10].iter().any(|p| *p)).collect();
        assert_eq!(lit_rows, vec![2]);
    }

    #[test]
    fn the_spectrogram_has_one_column_per_hop() {
        let wave = Wave { path: String::new(), samples: vec![0.0; 4410], sample_rate: 44100 };

        let (columns, rows, _) = mel_heatmap(&wave, false);

        assert_eq!((columns, rows), (41, 80));
    }
}
