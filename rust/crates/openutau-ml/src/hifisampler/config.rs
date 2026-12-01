// Ported from hifisampler's config.py and config.default.yaml (https://github.com/openhachimi/hifisampler),
// licensed under the Apache License 2.0; see LICENSE in OpenUtau.Core/Classic/Hifisampler.
// Modified for OpenUtau: translated to Rust, reading OpenUtau's resampler arguments.

use anyhow::bail;

use crate::vocoder_config::DsVocoderConfig;

/// config.py / config.default.yaml (C# `HifiSamplerConfig`). The audio settings must match the
/// vocoder; the processing settings are config.default.yaml's. Loop mode is the e flag, per
/// note, rather than a global setting; P is Worldline's auto gain rather than loudness
/// normalization.
#[derive(Clone, Debug, PartialEq)]
pub struct HifiSamplerConfig {
    pub sample_rate: i32,
    pub win_size: usize,
    pub hop_size: usize,
    /// The analysis hop before the mel is interpolated to `hop_size`.
    pub origin_hop_size: usize,
    pub n_mels: usize,
    pub n_fft: usize,
    pub mel_fmin: f64,
    pub mel_fmax: f64,
    /// Mel frames kept beyond the note on each side, for the vocoder's context.
    pub fill: usize,
    pub peak_limit: f64,
}

impl Default for HifiSamplerConfig {
    fn default() -> Self {
        Self {
            sample_rate: 44100,
            win_size: 2048,
            hop_size: 512,
            origin_hop_size: 128,
            n_mels: 128,
            n_fft: 2048,
            mel_fmin: 40.0,
            mel_fmax: 16000.0,
            fill: 6,
            peak_limit: 1.0,
        }
    }
}

impl HifiSamplerConfig {
    /// Fails when the vocoder was trained with other mel settings.
    pub fn validate(&self, vocoder: &DsVocoderConfig) -> anyhow::Result<()> {
        let checks: [(bool, &str, String, String); 9] = [
            (vocoder.sample_rate == self.sample_rate, "sample_rate", self.sample_rate.to_string(), vocoder.sample_rate.to_string()),
            (vocoder.hop_size as usize == self.hop_size, "hop_size", self.hop_size.to_string(), vocoder.hop_size.to_string()),
            (vocoder.win_size as usize == self.win_size, "win_size", self.win_size.to_string(), vocoder.win_size.to_string()),
            (vocoder.fft_size as usize == self.n_fft, "fft_size", self.n_fft.to_string(), vocoder.fft_size.to_string()),
            (vocoder.num_mel_bins as usize == self.n_mels, "num_mel_bins", self.n_mels.to_string(), vocoder.num_mel_bins.to_string()),
            (vocoder.mel_fmin == self.mel_fmin, "mel_fmin", self.mel_fmin.to_string(), vocoder.mel_fmin.to_string()),
            (vocoder.mel_fmax == self.mel_fmax, "mel_fmax", self.mel_fmax.to_string(), vocoder.mel_fmax.to_string()),
            (vocoder.mel_base == "e", "mel_base", "e".into(), vocoder.mel_base.clone()),
            (vocoder.mel_scale == "slaney", "mel_scale", "slaney".into(), vocoder.mel_scale.clone()),
        ];
        for (ok, what, expected, actual) in checks {
            if !ok {
                bail!("Vocoder \"{}\" {what} is {actual}, hifisampler needs {expected}.", vocoder.name);
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_vocoder_with_another_mel_base_is_rejected() {
        let vocoder = DsVocoderConfig { name: "v".into(), mel_base: "10".into(), ..Default::default() };

        let error = HifiSamplerConfig::default().validate(&vocoder).unwrap_err();

        assert_eq!(error.to_string(), "Vocoder \"v\" mel_base is 10, hifisampler needs e.");
        assert!(HifiSamplerConfig::default().validate(&DsVocoderConfig { mel_base: "e".into(), ..Default::default() }).is_ok());
    }
}
