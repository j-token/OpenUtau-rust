//! WORLD's codec.cpp, decoders only: worldline exports no encoder.

use super::common::{
    InverseComplexFft, CEIL_FREQUENCY, F0_MEL, FLOOR_FREQUENCY, FREQUENCY_INTERVAL, M0,
    MY_SAFE_GUARD_MINIMUM, PI, UPPER_LIMIT,
};
use super::fft::Complex;
use super::matlab::interp1;

pub fn get_number_of_aperiodicities(fs: i32) -> usize {
    let half_fs_band = fs as f64 / 2.0 - FREQUENCY_INTERVAL;
    ((if UPPER_LIMIT < half_fs_band {
        UPPER_LIMIT
    } else {
        half_fs_band
    }) / FREQUENCY_INTERVAL) as usize
}

fn frequency_to_mel(frequency: f64) -> f64 {
    M0 * (frequency / F0_MEL + 1.0).ln()
}

fn mel_to_frequency(mel: f64) -> f64 {
    F0_MEL * ((mel / M0).exp() - 1.0)
}

/// `coded_aperiodicity` holds rows of `get_number_of_aperiodicities(fs)` values and
/// `aperiodicity` rows of `fft_size / 2 + 1`, one per frame.
pub fn decode_aperiodicity(
    coded_aperiodicity: &[f64],
    f0_length: usize,
    fs: i32,
    fft_size: usize,
    aperiodicity: &mut [f64],
) {
    let ap_size = fft_size / 2 + 1;
    aperiodicity[..f0_length * ap_size].fill(1.0 - MY_SAFE_GUARD_MINIMUM);
    let number_of_aperiodicities = get_number_of_aperiodicities(fs);
    let frequency_axis: Vec<f64> = (0..ap_size)
        .map(|i| fs as f64 / fft_size as f64 * i as f64)
        .collect();

    let mut coarse_frequency_axis = vec![0.0; number_of_aperiodicities + 2];
    for (i, v) in coarse_frequency_axis
        .iter_mut()
        .enumerate()
        .take(number_of_aperiodicities + 1)
    {
        *v = i as f64 * FREQUENCY_INTERVAL;
    }
    coarse_frequency_axis[number_of_aperiodicities + 1] = fs as f64 / 2.0;

    let mut coarse_aperiodicity = vec![0.0; number_of_aperiodicities + 2];
    coarse_aperiodicity[0] = -60.0;
    coarse_aperiodicity[number_of_aperiodicities + 1] = -MY_SAFE_GUARD_MINIMUM;

    let mut index = Vec::new();
    for i in 0..f0_length {
        let coded =
            &coded_aperiodicity[i * number_of_aperiodicities..(i + 1) * number_of_aperiodicities];
        let mut mean = 0.0;
        for (j, &v) in coded.iter().enumerate() {
            mean += v;
            coarse_aperiodicity[j + 1] = v;
        }
        mean /= number_of_aperiodicities as f64;
        let is_unvoiced = mean > -0.5;
        if is_unvoiced {
            continue;
        }
        let row = &mut aperiodicity[i * ap_size..(i + 1) * ap_size];
        interp1(
            &coarse_frequency_axis,
            &coarse_aperiodicity,
            &frequency_axis,
            row,
            &mut index,
        );
        for v in row.iter_mut() {
            *v = 10.0f64.powf(*v / 20.0);
        }
    }
}

/// `coded` holds rows of `number_of_dimensions` values and `spectrogram` rows of
/// `fft_size / 2 + 1`, one per frame.
pub fn decode_spectral_envelope(
    coded: &[f64],
    f0_length: usize,
    fs: i32,
    fft_size: usize,
    number_of_dimensions: usize,
    spectrogram: &mut [f64],
) {
    let max_dimension = fft_size / 2;
    let sp_size = fft_size / 2 + 1;
    let ceil_frequency = if fs as f64 / 2.0 < CEIL_FREQUENCY {
        fs as f64 / 2.0
    } else {
        CEIL_FREQUENCY
    };
    let floor_mel = frequency_to_mel(FLOOR_FREQUENCY);
    let ceil_mel = frequency_to_mel(ceil_frequency);

    let sqrt_fft_size = (fft_size as f64).sqrt();
    let mut weight: Vec<Complex> = vec![[0.0; 2]; max_dimension.max(number_of_dimensions)];
    for (i, w) in weight.iter_mut().enumerate().take(number_of_dimensions) {
        let angle = i as f64 * PI / fft_size as f64;
        *w = [angle.cos() * sqrt_fft_size, angle.sin() * sqrt_fft_size];
    }
    weight[0][0] /= 2.0f64.sqrt();

    let mut mel_axis = vec![0.0; max_dimension + 2];
    for i in 0..max_dimension {
        mel_axis[i + 1] =
            mel_to_frequency((ceil_mel - floor_mel) * i as f64 / max_dimension as f64 + floor_mel);
    }
    mel_axis[0] = 0.0;
    mel_axis[max_dimension + 1] = fs as f64 / 2.0;
    let frequency_axis: Vec<f64> = (0..sp_size)
        .map(|i| i as f64 * fs as f64 / fft_size as f64)
        .collect();

    let mut icfft = InverseComplexFft::new(max_dimension);
    let normalization = (icfft.fft_size as f64).sqrt();
    let mut mel_spectrum = vec![0.0; max_dimension + 2];
    let mut index = Vec::new();
    for frame in 0..f0_length {
        let mel_cepstrum = &coded[frame * number_of_dimensions..(frame + 1) * number_of_dimensions];
        for i in 0..number_of_dimensions {
            icfft.input[i] = [
                mel_cepstrum[i] * weight[i][0] * normalization,
                -mel_cepstrum[i] * weight[i][1] * normalization,
            ];
        }
        for c in icfft
            .input
            .iter_mut()
            .take(max_dimension)
            .skip(number_of_dimensions)
        {
            *c = [0.0, 0.0];
        }
        icfft.execute();
        for i in 0..max_dimension / 2 {
            mel_spectrum[1 + i * 2] = icfft.output[i][0];
            mel_spectrum[1 + i * 2 + 1] = icfft.output[max_dimension - i - 1][0];
        }
        mel_spectrum[0] = mel_spectrum[1];
        mel_spectrum[max_dimension + 1] = mel_spectrum[max_dimension];

        let row = &mut spectrogram[frame * sp_size..(frame + 1) * sp_size];
        interp1(&mel_axis, &mel_spectrum, &frequency_axis, row, &mut index);
        for v in row.iter_mut() {
            *v = (*v / max_dimension as f64).exp();
        }
    }
}
