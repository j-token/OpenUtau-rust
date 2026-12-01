//! External wavtools (C# `Classic/ExeWavtool.cs`, `Classic/UnixWavtool.cs`).

use std::path::{Path, PathBuf};
use std::time::Duration;

use once_cell::sync::Lazy;
use openutau_audio::format::{get_mono_samples, open_file};
use openutau_classic::text::relative_path;
use openutau_classic::tools_manager::ExternalTool;
use openutau_core::util::music_math;
use openutau_core::util::path_manager::PathManager;
use parking_lot::Mutex;
use regex::Regex;

use super::{base64_encode_int12, process, ResamplerItem, Wavtool};
use crate::dotnet_fmt;
use crate::renderer::CancellationToken;
use crate::renderers::cache_lock;

const TIMEOUT: Duration = Duration::from_secs(5 * 60);
const NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// Every external wavtool render writes the same `temp.bat`.
static TEMP_BAT_LOCK: Mutex<()> = parking_lot::const_mutex(());

/// A Windows wavtool run through a UTAU-style batch script, through wine off Windows.
pub struct ExeWavtool {
    name: String,
    file_path: PathBuf,
    wine_path: Option<String>,
}

impl ExeWavtool {
    pub fn new(tool: &ExternalTool, wine_path: &str) -> Self {
        let wine_path = (!wine_path.is_empty()).then(|| wine_path.to_string());
        Self { name: tool.name.clone(), file_path: tool.file_path.clone(), wine_path }
    }

    fn prepare_helper(cache_path: &Path) -> anyhow::Result<()> {
        let helper = cache_path.join("temp_helper.bat");
        let lock = cache_lock(&helper.to_string_lossy());
        let _guard = lock.lock();
        if !helper.is_file() {
            let script = [
                "@if exist %temp% goto A",
                "@\"%resamp%\" %1 %temp% %2 %vel% %flag% %5 %6 %7 %8 %params%",
                ":A",
                "@\"%tool%\" \"%output%\" %temp% %stp% %3 %env%",
            ];
            std::fs::write(&helper, encode_script(&lines(&script.map(String::from))))?;
        }
        Ok(())
    }

    fn script(&self, items: &[ResamplerItem], temp_path: &Path, cache_path: &Path) -> Vec<String> {
        let relative = |path: &Path| convert_if_needed(&relative_path(cache_path, path));
        let cache_dir = convert_if_needed(&cache_path.to_string_lossy());
        let mut script = vec![
            "@rem project=".to_string(),
            "@set loadmodule=".to_string(),
            format!("@set tempo={}", dotnet_fmt::double(items[0].tempo)),
            "@set samples=44100".to_string(),
            format!("@set oto={cache_dir}"),
            format!("@set tool={}", convert_if_needed(&self.file_path.to_string_lossy())),
            format!("@set output={}", relative(temp_path)),
            "@set helper=temp_helper.bat".to_string(),
            format!("@set cachedir={cache_dir}"),
            "@set flag=\"\"".to_string(),
            "@set env=0 5 35 0 100 100 0".to_string(),
            "@set stp=0".to_string(),
            String::new(),
            "@del \"%output%\" 2>nul".to_string(),
            "@mkdir \"%cachedir%\" 2>nul".to_string(),
            String::new(),
        ];
        for (index, item) in items.iter().enumerate() {
            let resampler_path = item.resampler.file_path().map(|p| convert_if_needed(&p.to_string_lossy())).unwrap_or_default();
            let input = relative(&item.input_temp);
            script.push(format!("@set resamp={resampler_path}"));
            script.push(format!(
                "@set params={} {} !{} {}",
                item.volume,
                item.modulation,
                dotnet_fmt::g999(item.tempo),
                base64_encode_int12(&item.pitches)
            ));
            script.push(format!("@set flag=\"{}\"", escape_flags(&item.flags_string())));
            script.push(format!("@set env={}", envelope_args(item)));
            script.push(format!("@set stp={}", dotnet_fmt::double(item.skip_over)));
            script.push(format!("@set vel={}", item.velocity));
            script.push(format!("@set temp=\"%cachedir%\\{}\"", relative(&item.output_file)));
            script.push(format!("@echo {}", progress_bar(index + 1, items.len())));
            if item.phone.direct {
                script.push(format!(
                    "@\"%tool%\" \"%output%\" \"%oto%\\{input}\" {} {} %env%",
                    dotnet_fmt::double(item.offset),
                    dotnet_fmt::f1(item.phone.duration_ms)
                ));
            } else {
                script.push(format!(
                    "@call %helper% \"%oto%\\{input}\" {} {} {} {} {} {} {} {index}",
                    music_math::get_tone_name(item.tone),
                    duration_arg(item),
                    dotnet_fmt::float(item.preutter),
                    dotnet_fmt::double(item.offset),
                    dotnet_fmt::double(item.dur_required),
                    dotnet_fmt::double(item.consonant),
                    dotnet_fmt::double(item.cutoff),
                ));
            }
        }
        script.extend(
            [
                "@if not exist \"%output%.whd\" goto E",
                "@if not exist \"%output%.dat\" goto E",
                "copy /Y \"%output%.whd\" /B + \"%output%.dat\" /B \"%output%\"",
                "del \"%output%.whd\"",
                "del \"%output%.dat\"",
                ":E",
            ]
            .map(String::from),
        );
        script
    }
}

impl Wavtool for ExeWavtool {
    fn name(&self) -> &str {
        &self.name
    }

    fn concatenate(&self, items: &[ResamplerItem], temp_path: &Path, cancellation: &CancellationToken) -> anyhow::Result<Option<Vec<f32>>> {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        // In-process and native Unix resamplers cannot be called from the batch script.
        // The wavtool cuts the phrase short at a phone with no wav, and the result is cached,
        // so stop instead of concatenating an ending that stays silent until the note is edited.
        for item in items {
            if cancellation.is_cancelled() {
                return Ok(None);
            }
            if item.resampler.no_wrapper_script() && !item.output_file.is_file() {
                let lock = cache_lock(&item.output_file.to_string_lossy());
                let _guard = lock.lock();
                item.resampler.do_resampler_returns_file(item)?;
            }
        }
        let cache_path = PathManager::inst().cache_path.clone();
        Self::prepare_helper(&cache_path)?;
        let bat_path = cache_path.join("temp.bat");
        {
            let _guard = TEMP_BAT_LOCK.lock();
            std::fs::write(&bat_path, encode_script(&lines(&self.script(items, temp_path, &cache_path))))?;
            match &self.wine_path {
                Some(wine) => process::run_wine(wine, &bat_path, "", Some(&cache_path), TIMEOUT)?,
                None => process::run(&bat_path, "", Some(&cache_path), TIMEOUT)?,
            };
        }
        read_output(temp_path)
    }
}

/// A native macOS or Linux wavtool, run once per item.
pub struct UnixWavtool {
    name: String,
    file_path: PathBuf,
}

impl UnixWavtool {
    pub fn new(tool: &ExternalTool) -> Self {
        Self { name: tool.name.clone(), file_path: tool.file_path.clone() }
    }

    fn arguments(item: &ResamplerItem, temp_path: &Path) -> String {
        let (temp, output) = (temp_path.display(), item.output_file.display());
        if item.phone.direct {
            return format!(
                "\"{temp}\" \"{output}\" {} {} {}",
                dotnet_fmt::double(item.offset),
                dotnet_fmt::f1(item.phone.duration_ms),
                envelope_args(item)
            );
        }
        format!("\"{temp}\" \"{output}\" {} {} {}", dotnet_fmt::double(item.skip_over), duration_arg(item), envelope_args(item))
    }
}

impl Wavtool for UnixWavtool {
    fn name(&self) -> &str {
        &self.name
    }

    fn concatenate(&self, items: &[ResamplerItem], temp_path: &Path, cancellation: &CancellationToken) -> anyhow::Result<Option<Vec<f32>>> {
        if cancellation.is_cancelled() {
            return Ok(None);
        }
        let _ = std::fs::remove_file(temp_path);
        let cache_path = PathManager::inst().cache_path.clone();
        for item in items {
            if !item.output_file.is_file() {
                let lock = cache_lock(&item.output_file.to_string_lossy());
                let _guard = lock.lock();
                item.resampler.do_resampler_returns_file(item)?;
            }
            process::run(&self.file_path, &Self::arguments(item, temp_path), Some(&cache_path), TIMEOUT)?;
        }

        let whd = PathBuf::from(format!("{}.whd", temp_path.display()));
        let dat = PathBuf::from(format!("{}.dat", temp_path.display()));
        if whd.is_file() && dat.is_file() {
            let mut wav = std::fs::read(&whd)?;
            wav.extend(std::fs::read(&dat)?);
            std::fs::write(temp_path, wav)?;
            std::fs::remove_file(&whd)?;
            std::fs::remove_file(&dat)?;
        }
        read_output(temp_path)
    }

    #[cfg(unix)]
    fn check_permissions(&self) {
        use std::os::unix::fs::PermissionsExt;
        if self.file_path.is_file() {
            let _ = std::fs::set_permissions(&self.file_path, std::fs::Permissions::from_mode(0o755));
        }
    }
}

/// A wavtool that wrote nothing yields silence rather than an error, like the C#.
fn read_output(temp_path: &Path) -> anyhow::Result<Option<Vec<f32>>> {
    if !temp_path.is_file() {
        return Ok(Some(Vec::new()));
    }
    Ok(Some(get_mono_samples(&open_file(temp_path)?)?))
}

/// The wavtool envelope arguments: `p1 p2 p3 v1 v2 v3 v4 overlap p4 p5 v5`.
fn envelope_args(item: &ResamplerItem) -> String {
    let env = &item.phone.envelope;
    [
        env[0].0 - env[0].0,
        env[1].0 - env[0].0,
        env[4].0 - env[3].0,
        env[0].1,
        env[1].1,
        env[3].1,
        env[4].1,
        item.overlap,
        env[4].0 - env[4].0,
        env[2].0 - env[1].0,
        env[2].1,
    ]
    .map(dotnet_fmt::float)
    .join(" ")
}

/// `length@tempo+correction`, the UTAU wavtool duration.
fn duration_arg(item: &ResamplerItem) -> String {
    let sign = if item.dur_correction >= 0.0 { "+" } else { "" };
    format!("{}@{}{sign}{}", item.phone.duration, dotnet_fmt::g999(item.phone.adjusted_tempo), dotnet_fmt::double(item.dur_correction))
}

fn progress_bar(index: usize, total: usize) -> String {
    const WIDTH: usize = 40;
    let fill = index * WIDTH / total;
    format!("{}{}({index}/{total})", "#".repeat(fill), "-".repeat(WIDTH - fill))
}

/// Closes the command-line injection that also exists in UTAU: drops special characters (with
/// the character after each), one trailing executable extension of each kind, and a URL scheme.
fn escape_flags(flags: &str) -> String {
    static SPECIAL: Lazy<Regex> = Lazy::new(|| Regex::new(r#"[&/\\|<>"'!:#\n\t]."#).unwrap());
    const EXTENSIONS: [&str; 24] = [
        ".exe", ".py", ".app", ".bat", ".cmd", ".sh", ".vbs", ".js", ".wsf", ".msi", ".com", ".pif", ".scr", ".hta", ".cpl", ".jar", ".ps1",
        ".psm1", ".msh", ".msh1", ".msh2", ".mshxml", ".msh1xml", ".msh2xml",
    ];
    let mut flags = SPECIAL.replace_all(flags, "").into_owned();
    for ext in EXTENSIONS {
        if flags.len() >= ext.len() && flags.is_char_boundary(flags.len() - ext.len()) && flags[flags.len() - ext.len()..].eq_ignore_ascii_case(ext) {
            flags.truncate(flags.len() - ext.len());
        }
    }
    for scheme in ["https://", "http://"] {
        if flags.len() >= scheme.len() && flags.is_char_boundary(scheme.len()) && flags[..scheme.len()].eq_ignore_ascii_case(scheme) {
            return flags[scheme.len()..].to_string();
        }
    }
    flags
}

fn convert_if_needed(path: &str) -> String {
    if cfg!(windows) {
        path.to_string()
    } else {
        convert_to_windows_path(path)
    }
}

/// A Unix path as wine sees it: unescaped spaces, backslashes, and `/` mounted at `Z:`.
fn convert_to_windows_path(path: &str) -> String {
    let unescaped = path.replace("\\ ", " ");
    let windows_path = unescaped.replace('/', "\\");
    if path.starts_with('/') {
        format!("Z:{windows_path}")
    } else {
        windows_path
    }
}

fn lines(script: &[String]) -> String {
    script.iter().map(|line| format!("{line}{NEW_LINE}")).collect()
}

/// The system ANSI code page on Windows, which cmd.exe reads batch files in; UTF-8 without BOM
/// elsewhere, since wine rejects the BOM.
fn encode_script(text: &str) -> Vec<u8> {
    let (bytes, _, _) = script_encoding().encode(text);
    bytes.into_owned()
}

#[cfg(windows)]
fn script_encoding() -> &'static encoding_rs::Encoding {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetACP() -> u32;
    }
    // SAFETY: GetACP takes no arguments and only reads process state.
    let code_page = unsafe { GetACP() };
    match code_page {
        874 => encoding_rs::WINDOWS_874,
        932 => encoding_rs::SHIFT_JIS,
        936 => encoding_rs::GBK,
        949 => encoding_rs::EUC_KR,
        950 => encoding_rs::BIG5,
        1250..=1258 => encoding_rs::Encoding::for_label(format!("windows-{code_page}").as_bytes()).unwrap_or(encoding_rs::UTF_8),
        _ => encoding_rs::UTF_8,
    }
}

#[cfg(not(windows))]
fn script_encoding() -> &'static encoding_rs::Encoding {
    encoding_rs::UTF_8
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_flags_drops_each_special_character_with_the_one_after_it() {
        assert_eq!(escape_flags("g-5&calc|xY"), "g-5alcY");
    }

    #[test]
    fn escape_flags_drops_executable_extensions_case_insensitively() {
        assert_eq!(escape_flags("B50EVIL.EXE"), "B50EVIL");
    }

    #[test]
    fn unix_paths_map_to_the_wine_z_drive_with_spaces_unescaped() {
        assert_eq!(convert_to_windows_path("/home/a\\ b/out.wav"), "Z:\\home\\a b\\out.wav");
    }

    #[test]
    fn progress_bar_fills_in_proportion_to_the_items_done() {
        assert_eq!(progress_bar(1, 4), "##########------------------------------(1/4)");
    }
}
