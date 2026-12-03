//! Audio file decoding and WAV writing (`OpenUtau.Core/Format/Wave.cs` and its readers).

mod opus_ogg;
mod symphonia_reader;
mod wav;
mod wave;
mod wdl_resampler;

pub use wav::{write_wav16, write_wav16_from_provider, write_wav_float, write_wav_float_from_provider};
pub use wave::{
    correct_sample_scale, get_mono_samples, get_samples, get_stereo_samples, open_file, read_info, write_mono16_wav, AudioInfo, WaveEncoding,
    WaveFile, WaveFormat,
};
pub use wdl_resampler::WdlResampler;
