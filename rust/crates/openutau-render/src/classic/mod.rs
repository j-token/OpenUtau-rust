//! The UTAU resampler + wavtool pipeline (C# `Classic/*`).

mod classic_renderer;
mod exe_resampler;
mod exe_wavtool;
mod process;
mod resampler_item;
mod sharp_wavtool;
mod tools;
mod worldline_renderer;
mod worldline_resampler;

use std::path::{Path, PathBuf};

use openutau_classic::resampler_manifest::ResamplerManifest;

pub use classic_renderer::ClassicRenderer;
pub use exe_resampler::ExeResampler;
pub use exe_wavtool::{ExeWavtool, UnixWavtool};
pub use process::DEBUG_SWITCH;
pub use resampler_item::ResamplerItem;
pub use sharp_wavtool::SharpWavtool;
pub use tools::ToolsManager;
pub use worldline_renderer::{
    register_harmonic_separator, register_worldline_r2_vocoder, HarmonicSeparator, WorldlineR2Vocoder, WorldlineRenderer, WorldlineVersion,
    HNSEP_PACKAGE_ID, R2_VOCODER_PACKAGE_ID,
};
pub use worldline_resampler::WorldlineResampler;

use crate::renderer::CancellationToken;

pub const FALLBACK_RESAMPLER: &str = "worldline";
pub const FALLBACK_WAVTOOL: &str = "convergence";
pub const WORLDLINE_RESAMPLER: &str = "worldline";
/// Reserved for the resampler in openutau-ml; an external tool by this name is not loaded.
pub const HIFISAMPLER_RESAMPLER: &str = "hifisampler";

/// A resampler (C# `IResampler`).
pub trait Resampler: Send + Sync {
    /// Also written into resampler item hashes.
    fn name(&self) -> &str;
    fn file_path(&self) -> Option<&Path> {
        None
    }
    /// A built-in resampler reads the voicebank file directly, so its source is not copied.
    fn is_built_in(&self) -> bool {
        false
    }
    /// Whether resampler items carry the phrase's tension, breathiness, voicing and gender.
    fn uses_curves(&self) -> bool {
        false
    }
    /// Whether resampler items also carry the growl curve.
    fn uses_growl(&self) -> bool {
        false
    }
    fn supports_flag(&self, abbr: &str) -> bool;
    /// Whether a batch-script wavtool must run this resampler itself instead of calling it
    /// from the script: true for in-process and native Unix resamplers.
    fn no_wrapper_script(&self) -> bool {
        true
    }
    fn manifest(&self) -> Option<&ResamplerManifest> {
        None
    }
    fn do_resampler(&self, item: &ResamplerItem) -> anyhow::Result<Vec<f32>>;
    /// Renders into `item.output_file` and returns it.
    fn do_resampler_returns_file(&self, item: &ResamplerItem) -> anyhow::Result<PathBuf>;
    fn check_permissions(&self) {}
}

/// A wavtool (C# `IWavtool`).
pub trait Wavtool: Send + Sync {
    fn name(&self) -> &str;
    /// Built-in wavtools mix in memory; external ones run a batch through a temp file.
    fn is_internal(&self) -> bool {
        false
    }
    /// `None` when cancelled.
    fn concatenate(&self, items: &[ResamplerItem], temp_path: &Path, cancellation: &CancellationToken) -> anyhow::Result<Option<Vec<f32>>>;
    fn check_permissions(&self) {}
}

const INT_TO_BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64_int12(value: i32) -> [u8; 2] {
    let value = if value < 0 { value + 4096 } else { value };
    [INT_TO_BASE64[((value >> 6) & 0x3f) as usize], INT_TO_BASE64[(value & 0x3f) as usize]]
}

/// UTAU's pitch-bend encoding: two base64 digits per 12-bit value, with runs of a repeated
/// value written once followed by `#count#`.
pub fn base64_encode_int12(data: &[i32]) -> String {
    let mut out = String::new();
    let mut last: Option<[u8; 2]> = None;
    let mut dups = 0;
    for &value in data {
        let encoded = base64_int12(value);
        if last == Some(encoded) {
            dups += 1;
        } else {
            if dups != 0 {
                out.push_str(&format!("#{dups}#"));
                dups = 0;
            }
            out.push(encoded[0] as char);
            out.push(encoded[1] as char);
        }
        last = Some(encoded);
    }
    if dups != 0 {
        out.push_str(&format!("#{dups}#"));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_int12_collapses_repeated_values_into_a_count() {
        assert_eq!(base64_encode_int12(&[0, 0, 0, 1, -1, 64]), "AA#2#AB//BA");
    }

    #[test]
    fn base64_int12_ends_with_the_count_of_a_trailing_run() {
        assert_eq!(base64_encode_int12(&[5, 5]), "AF#1#");
    }

    #[test]
    fn base64_int12_of_nothing_is_empty() {
        assert_eq!(base64_encode_int12(&[]), "");
    }
}
