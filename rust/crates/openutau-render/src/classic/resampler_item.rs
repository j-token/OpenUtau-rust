use std::path::PathBuf;
use std::sync::Arc;

use openutau_core::ustx::abbr;
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;

use super::tools::{voicebank_files, ToolsManager};
use super::Resampler;
use crate::hash::{xxh32_hex, HashWriter};
use crate::phrase::{RenderPhone, RenderPhrase};

/// One resampler call for one phone (C# `Classic/ResamplerItem.cs`).
#[derive(Clone)]
pub struct ResamplerItem {
    pub phrase: Arc<RenderPhrase>,
    pub phone: Arc<RenderPhone>,

    pub resampler: Arc<dyn Resampler>,
    pub input_file: String,
    pub input_temp: PathBuf,
    pub output_file: PathBuf,
    pub tone: i32,

    /// `(flag, value, abbr)`, only those the resampler supports.
    pub flags: Vec<(String, Option<i32>, String)>,
    pub velocity: i32,
    pub volume: i32,
    pub modulation: i32,

    pub preutter: f32,
    pub overlap: f32,
    pub offset: f64,
    pub dur_required: f64,
    pub dur_correction: f64,
    pub consonant: f64,
    pub cutoff: f64,
    pub skip_over: f64,

    pub tempo: f64,
    pub pitches: Vec<i32>,
    pub tension: Option<Vec<f32>>,
    pub breathiness: Option<Vec<f32>>,
    pub voicing: Option<Vec<f32>>,
    pub gender: Option<Vec<f32>>,
    pub growl: Option<Vec<f32>>,

    pub hash: u64,
}

impl ResamplerItem {
    /// Fails when the phone has no oto.
    pub fn new(phrase: &Arc<RenderPhrase>, phone: &Arc<RenderPhone>) -> anyhow::Result<Self> {
        let oto = phone.oto.as_ref().ok_or_else(|| anyhow::anyhow!("Phone \"{}\" has no oto.", phone.phoneme))?;
        let singer_id = phrase.singer.as_ref().map(|s| s.id()).unwrap_or_default();
        let resampler = ToolsManager::inst().get_resampler(phone.resampler.as_deref());
        let input_temp = voicebank_files().get_source_temp_path(&singer_id, oto, Some(".wav"));

        let flags: Vec<_> = phone.flags.iter().filter(|f| resampler.supports_flag(&f.2)).cloned().collect();
        let velocity = (phone.velocity * 100.0) as i32;
        let volume = (phone.volume * 100.0) as i32;
        let modulation = (phone.modulation * 100.0) as i32;

        let stretch_ratio = 2f64.powf(1.0 - velocity as f64 * 0.01);
        // A preutter past the oto's pulls in the audio before its offset, down to the start of
        // the file, as if the offset were moved earlier: the consonant's end and a negative cutoff
        // keep their place in the file. Rounded so float noise does not change the hash.
        let pulled_ms = round_ties_even_digits(phone.leading_ms / stretch_ratio - oto.preutter, 3).clamp(0.0, oto.offset.max(0.0));
        let offset = oto.offset - pulled_ms;
        let pitch_leading_ms = (oto.preutter + pulled_ms) * stretch_ratio;
        let skip_over = pitch_leading_ms - phone.leading_ms;
        let consonant = oto.consonant + pulled_ms;
        let cutoff = if oto.cutoff < 0.0 { oto.cutoff - pulled_ms } else { oto.cutoff };
        let dur_required = (phone.end_ms - phone.position_ms + phone.dur_correction_ms + skip_over).max(consonant);
        let dur_required = (dur_required / 50.0 + 0.5).ceil() * 50.0;

        let tempo = phone.adjusted_tempo;
        let envelope_end_ms = phone.envelope.get(4).map_or(0.0, |p| p.0 as f64);
        let pitch_count_ms = (phone.position_ms + envelope_end_ms) - (phone.position_ms - pitch_leading_ms);
        let pitch_count = ((music_math::tempo_ms_to_tick(tempo, pitch_count_ms) / 5.0).ceil() as i32).max(0) as usize;

        let axis = &phrase.time_axis;
        let phrase_pitch_start_ms = phrase.position_ms - phrase.leading_ms;
        let phrase_pitch_start_tick = axis.ms_pos_to_non_exact_tick_pos(phrase_pitch_start_ms).floor() as i32;
        let pitch_interval_ms = music_math::tempo_tick_to_ms(tempo, 5);
        let pitch_sample_start_ms = phone.position_ms - pitch_leading_ms;

        let uses_curves = resampler.uses_curves();
        let phrase_growl =
            if resampler.uses_growl() { phrase.curves.iter().find(|c| c.0 == abbr::GRWC).map(|c| c.1.as_slice()) } else { None };
        let new_curve = |curve: Option<&[f32]>| (uses_curves && curve.is_some()).then(|| vec![0f32; pitch_count]);
        let phrase_tension = phrase.tension.as_deref().map(Vec::as_slice);
        let phrase_breathiness = phrase.breathiness.as_deref().map(Vec::as_slice);
        let phrase_voicing = phrase.voicing.as_deref().map(Vec::as_slice);
        let phrase_gender = phrase.gender.as_deref().map(Vec::as_slice);
        let mut tension = new_curve(phrase_tension);
        let mut breathiness = new_curve(phrase_breathiness);
        let mut voicing = new_curve(phrase_voicing);
        let mut gender = new_curve(phrase_gender);
        let mut growl = new_curve(phrase_growl);

        let mut pitches = vec![0i32; pitch_count];
        let last_index = phrase.pitches.len() as f64 - 1.0;
        for i in 0..pitch_count {
            let sample_pos_ms = pitch_sample_start_ms + pitch_interval_ms * i as f64;
            let sample_pos_tick = axis.ms_pos_to_non_exact_tick_pos(sample_pos_ms).floor() as i32;
            let sample_interval = axis.tick_pos_to_ms_pos((sample_pos_tick + 5) as f64) - axis.tick_pos_to_ms_pos(sample_pos_tick as f64);
            let sample_index = ((sample_pos_tick - phrase_pitch_start_tick) as f64 / 5.0).clamp(0.0, last_index);
            let start = sample_index.floor() as usize;
            let end = sample_index.ceil() as usize;
            let diff_pitch_ms = sample_pos_ms - axis.tick_pos_to_ms_pos((phrase_pitch_start_tick + start as i32 * 5) as f64);
            let alpha = diff_pitch_ms / sample_interval;
            let lerp = |curve: &[f32]| curve[start] as f64 + (curve[end] - curve[start]) as f64 * alpha;

            pitches[i] = (lerp(&phrase.pitches) - (phone.tone * 100) as f64).round_ties_even() as i32;
            for (target, source) in [
                (&mut tension, phrase_tension),
                (&mut breathiness, phrase_breathiness),
                (&mut voicing, phrase_voicing),
                (&mut gender, phrase_gender),
                (&mut growl, phrase_growl),
            ] {
                if let (Some(target), Some(source)) = (target.as_mut(), source) {
                    target[i] = lerp(source) as f32;
                }
            }
        }

        let mut item = Self {
            phrase: phrase.clone(),
            phone: phone.clone(),
            resampler,
            input_file: oto.file.clone(),
            input_temp,
            output_file: PathBuf::new(),
            tone: phone.tone,
            flags,
            velocity,
            volume,
            modulation,
            preutter: phone.preutter_ms as f32,
            overlap: phone.overlap_ms as f32,
            offset,
            dur_required,
            dur_correction: phone.dur_correction_ms,
            consonant,
            cutoff,
            skip_over,
            tempo,
            pitches,
            tension,
            breathiness,
            voicing,
            gender,
            growl,
            hash: 0,
        };
        item.hash = item.compute_hash();
        item.output_file = PathManager::inst().cache_path.join(format!("res-{}-{:016x}.wav", xxh32_hex(&singer_id), item.hash));
        phrase.add_cache_file(&item.input_temp);
        phrase.add_cache_file(&item.output_file);
        Ok(item)
    }

    pub fn flags_string(&self) -> String {
        let mut out = String::new();
        for (flag, value, _) in &self.flags {
            out.push_str(flag);
            if let Some(value) = value {
                out.push_str(&value.to_string());
            }
        }
        out
    }

    fn compute_hash(&self) -> u64 {
        let mut writer = HashWriter::new();
        writer.string(self.resampler.name());
        writer.string(&self.input_file);
        writer.i32(self.tone);
        for (flag, value, _) in &self.flags {
            writer.string(flag);
            if let Some(value) = value {
                writer.i32(*value);
            }
        }
        writer.i32(self.velocity);
        writer.i32(self.volume);
        writer.i32(self.modulation);
        writer.f64(self.offset);
        writer.f64(self.dur_required);
        writer.f64(self.consonant);
        writer.f64(self.cutoff);
        writer.f64(self.skip_over);
        writer.f64(self.tempo);
        for &pitch in &self.pitches {
            writer.i32(pitch);
        }
        for curve in [&self.tension, &self.breathiness, &self.voicing, &self.gender, &self.growl].into_iter().flatten() {
            curve.iter().for_each(|&v| writer.f32(v));
        }
        writer.digest()
    }

    /// The phone envelope with x in samples from the start of the resampled audio, and y as gain.
    pub fn envelope_ms_to_samples(&self) -> Vec<(f32, f32)> {
        let skip_over_samples = (self.skip_over * 44100.0 / 1000.0) as i32;
        let Some(&(first_x, _)) = self.phone.envelope.first() else {
            return Vec::new();
        };
        let shift = -(first_x as f64);
        self.phone
            .envelope
            .iter()
            .map(|&(x, y)| (((x as f64 + shift) * 44100.0 / 1000.0) as f32 + skip_over_samples as f32, y / 100.0))
            .collect()
    }

    pub fn apply_envelope(&self, samples: &mut [f32]) {
        let envelope = self.envelope_ms_to_samples();
        let (Some(&first), Some(&last)) = (envelope.first(), envelope.last()) else {
            return;
        };
        let mut next_point = 0;
        for (i, sample) in samples.iter_mut().enumerate() {
            while next_point < envelope.len() && i as f32 > envelope[next_point].0 {
                next_point += 1;
            }
            let gain = if next_point == 0 {
                first.1
            } else if next_point >= envelope.len() {
                last.1
            } else {
                let p0 = envelope[next_point - 1];
                let p1 = envelope[next_point];
                if p0.0 >= p1.0 {
                    p0.1
                } else {
                    p0.1 + (p1.1 - p0.1) * (i as f32 - p0.0) / (p1.0 - p0.0)
                }
            };
            *sample *= gain;
        }
    }
}

/// C# `Math.Round(value, digits)`: banker's rounding at a decimal digit.
fn round_ties_even_digits(value: f64, digits: i32) -> f64 {
    let scale = 10f64.powi(digits);
    (value * scale).round_ties_even() / scale
}
