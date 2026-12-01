use std::path::{Path, PathBuf};

use openutau_audio::format::{get_mono_samples, open_file};
use openutau_classic::resampler_manifest::ResamplerManifest;
use openutau_classic::tools_manager::{ExternalTool, ToolKind};
use openutau_core::util::music_math;

use super::process;
use super::{base64_encode_int12, ResamplerItem, Resampler};
use crate::dotnet_fmt;
use crate::renderer::ResamplerFailedError;

/// An external UTAU resampler executable (C# `Classic/ExeResampler.cs`).
pub struct ExeResampler {
    name: String,
    file_path: PathBuf,
    is_windows_executable: bool,
    wine_path: Option<String>,
    manifest: ResamplerManifest,
}

impl ExeResampler {
    pub fn new(tool: &ExternalTool, wine_path: &str) -> Self {
        let manifest = load_manifest(&tool.file_path);
        if tool.file_path.file_stem().is_some_and(|s| s == "moresampler") {
            if let Err(e) = fix_more_config(&tool.file_path.with_file_name("moreconfig.txt")) {
                log::error!("Failed fixing moreconfig.txt for {}: {e}", tool.file_path.display());
            }
        }
        // Linux and macOS native resamplers cannot run in wine, so only Windows tools use it.
        let is_windows_executable = tool.kind == ToolKind::WindowsExecutable;
        let wine_path = (is_windows_executable && !wine_path.is_empty()).then(|| wine_path.to_string());
        Self { name: tool.name.clone(), file_path: tool.file_path.clone(), is_windows_executable, wine_path, manifest }
    }

    /// The resampler's command line, in invariant culture.
    pub fn arguments(item: &ResamplerItem) -> String {
        format!(
            "\"{}\" \"{}\" {} {} \"{}\" {} {} {} {} {} {} !{} {}",
            item.input_temp.display(),
            item.output_file.display(),
            music_math::get_tone_name(item.tone),
            item.velocity,
            item.flags_string(),
            dotnet_fmt::double(item.offset),
            dotnet_fmt::double(item.dur_required),
            dotnet_fmt::double(item.consonant),
            dotnet_fmt::double(item.cutoff),
            item.volume,
            item.modulation,
            dotnet_fmt::double(item.tempo),
            base64_encode_int12(&item.pitches),
        )
    }
}

fn load_manifest(file_path: &Path) -> ResamplerManifest {
    let path = file_path.with_extension("yaml");
    if !path.is_file() {
        return ResamplerManifest::default();
    }
    ResamplerManifest::load(&path).unwrap_or_else(|e| {
        log::error!("Failed loading resampler manifest {}: {e}", path.display());
        ResamplerManifest::default()
    })
}

/// Moresampler needs `resampler-compatibility on` to accept UTAU arguments.
fn fix_more_config(path: &Path) -> std::io::Result<()> {
    const COMPATIBILITY: &str = "resampler-compatibility on";
    let mut lines: Vec<String> = if path.is_file() { std::fs::read_to_string(path)?.lines().map(str::to_string).collect() } else { Vec::new() };
    match lines.iter().position(|l| l.starts_with("resampler-compatibility")) {
        Some(i) if lines[i] == COMPATIBILITY => return Ok(()),
        Some(i) => lines[i] = COMPATIBILITY.to_string(),
        None => lines.push(COMPATIBILITY.to_string()),
    }
    std::fs::write(path, lines.iter().map(|l| format!("{l}{}", line_ending())).collect::<String>())
}

fn line_ending() -> &'static str {
    if cfg!(windows) {
        "\r\n"
    } else {
        "\n"
    }
}

impl Resampler for ExeResampler {
    fn name(&self) -> &str {
        &self.name
    }

    fn file_path(&self) -> Option<&Path> {
        Some(&self.file_path)
    }

    fn supports_flag(&self, abbr: &str) -> bool {
        !self.manifest.expression_filter || self.manifest.expressions.contains_key(abbr)
    }

    fn no_wrapper_script(&self) -> bool {
        !self.is_windows_executable
    }

    fn manifest(&self) -> Option<&ResamplerManifest> {
        Some(&self.manifest)
    }

    fn do_resampler(&self, item: &ResamplerItem) -> anyhow::Result<Vec<f32>> {
        let file = self.do_resampler_returns_file(item)?;
        get_mono_samples(&open_file(&file)?)
    }

    fn do_resampler_returns_file(&self, item: &ResamplerItem) -> anyhow::Result<PathBuf> {
        let args = Self::arguments(item);
        log::info!(" > {} {args}", self.file_path.display());
        let output = match &self.wine_path {
            Some(wine) => process::run_wine(wine, &self.file_path, &args, None, process::DEFAULT_TIMEOUT)?,
            None => process::run(&self.file_path, &args, None, process::DEFAULT_TIMEOUT)?,
        };
        if !item.output_file.is_file() {
            return Err(ResamplerFailedError(format!(" > {}\n{output}", self.file_path.display())).into());
        }
        Ok(item.output_file.clone())
    }

    #[cfg(unix)]
    fn check_permissions(&self) {
        use std::os::unix::fs::PermissionsExt;
        if self.file_path.is_file() {
            let _ = std::fs::set_permissions(&self.file_path, std::fs::Permissions::from_mode(0o755));
        }
    }
}
