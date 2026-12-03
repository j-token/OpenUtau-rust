//! Registry packages: where they are installed (C# `PackageManager.GetInstalledPath`), the error
//! for a missing one (`Util/MissingPackageException.cs`) and which ones an engine needs
//! (`PackageRequirements.cs`).

use std::path::PathBuf;

use openutau_core::util::path_manager::PathManager;
use openutau_render::classic::{HIFISAMPLER_RESAMPLER, HNSEP_PACKAGE_ID, R2_VOCODER_PACKAGE_ID};
use openutau_render::renderer::MessageCustomizableError;
use openutau_render::renderers::{CLASSIC, WORLDLINE_R11, WORLDLINE_R2};

pub use openutau_render::renderer::{missing_package, MISSING_PACKAGE_KEY};

pub const GAME_PACKAGE_ID: &str = "game";
pub const RMVPE_PACKAGE_ID: &str = "rmvpe";

/// The registry packages the app may install itself.
pub const INSTALLABLE: [&str; 4] = [HNSEP_PACKAGE_ID, R2_VOCODER_PACKAGE_ID, GAME_PACKAGE_ID, RMVPE_PACKAGE_ID];

/// The package's folder under the dependency path, when it exists.
pub fn installed_path(id: &str) -> Option<PathBuf> {
    let path = PathManager::inst().dependency_path().join(id);
    path.is_dir().then_some(path)
}

/// C# `MissingPackageException.Collect`: the missing packages anywhere in an error chain, without
/// duplicates. Matched by message, so a rewrapped error still counts.
pub fn collect_missing_packages(error: &anyhow::Error) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for cause in error.chain() {
        let Some(custom) = cause.downcast_ref::<MessageCustomizableError>() else {
            continue;
        };
        if custom.translatable_message != MISSING_PACKAGE_KEY {
            continue;
        }
        let Some(joined) = custom.message.strip_prefix("Package \"").and_then(|m| m.strip_suffix("\" not found")) else {
            continue;
        };
        for id in joined.split(", ") {
            if !ids.iter().any(|known| known == id) {
                ids.push(id.to_string());
            }
        }
    }
    ids
}

/// C# `PackageRequirements.For`: the packages a track's renderer (and resampler) needs.
/// hifisampler needs hnsep only for its curves.
pub fn required_packages(renderer: Option<&str>, resampler: Option<&str>) -> Vec<&'static str> {
    match renderer {
        Some(WORLDLINE_R11) => vec![HNSEP_PACKAGE_ID],
        Some(WORLDLINE_R2) => vec![R2_VOCODER_PACKAGE_ID],
        Some(CLASSIC) if resampler == Some(HIFISAMPLER_RESAMPLER) => vec![R2_VOCODER_PACKAGE_ID, HNSEP_PACKAGE_ID],
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn engines_need_their_packages() {
        assert_eq!(required_packages(Some(WORLDLINE_R11), None), vec!["hnsep_240512"]);
        assert_eq!(required_packages(Some(WORLDLINE_R2), None), vec!["pc_nsf_hifigan_44.1k_hop512_128bin_2025.02"]);
        assert_eq!(
            required_packages(Some(CLASSIC), Some("hifisampler")),
            vec!["pc_nsf_hifigan_44.1k_hop512_128bin_2025.02", "hnsep_240512"]
        );
        assert!(required_packages(Some(CLASSIC), Some("worldline")).is_empty());
        assert!(required_packages(Some("WORLDLINE-R"), None).is_empty());
    }

    #[test]
    fn engine_packages_are_installable() {
        for id in ["hnsep_240512", "pc_nsf_hifigan_44.1k_hop512_128bin_2025.02", "game", "rmvpe"] {
            assert!(INSTALLABLE.contains(&id), "{id}");
        }
    }

    #[test]
    fn collect_finds_missing_packages_anywhere_in_the_chain() {
        let rewrapped = missing_package(&["c", "a"]).context("Failed");
        let nested = anyhow::anyhow!("x").context(MessageCustomizableError::new("Failed", "<translate:errors.failed.render>", None));
        let deep = missing_package(&["b"]).context("other").context(MessageCustomizableError::new("Failed", "<translate:errors.failed.render>", None));

        assert_eq!(collect_missing_packages(&missing_package(&["a"])), vec!["a"]);
        assert_eq!(collect_missing_packages(&rewrapped), vec!["c", "a"]);
        assert_eq!(collect_missing_packages(&deep), vec!["b"]);
        assert!(collect_missing_packages(&nested).is_empty());
    }
}
