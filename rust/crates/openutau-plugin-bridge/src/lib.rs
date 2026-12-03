//! Runs external .NET phonemizer plugins in a .NET host process (`rust/dotnet/OpenUtau.PluginHost`)
//! and registers a proxy factory for each of them.

mod host;
mod locate;
mod protocol;
mod proxy;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use openutau_core::api::{find_factory, register_factories, PhonemizerFactory};

pub use host::CallError;
pub use locate::{dev_host_project_dir, find_dotnet, find_host, has_supported_runtime};
pub use proxy::PluginPhonemizer;

use host::{Bridge, LaunchSpec};
use protocol::FactoryInfo;

/// Host startup loads every plugin assembly before answering.
const LIST_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone, Debug, Default)]
pub struct BridgeConfig {
    /// The OpenUtau `Plugins` folder.
    pub plugins_dir: PathBuf,
    /// The OpenUtau data folder; defaults to the parent of `plugins_dir`, as in the C# PathManager.
    pub data_dir: Option<PathBuf>,
    /// Overrides the `dotnet` lookup.
    pub dotnet: Option<PathBuf>,
    /// Overrides the `OpenUtau.PluginHost.dll` lookup.
    pub host_dll: Option<PathBuf>,
    /// When true, starts the host even if `plugins_dir` has no external `.dll` files, so any
    /// unported C# phonemizers exposed by `OpenUtau.PluginHost` (builtin/Core/JS) can be bridged.
    pub include_host_builtins: bool,
}

/// Lists the external plugins and returns a proxy factory for each, without registering them.
/// Ok(empty) when there is nothing to load; Err when plugins exist but the host cannot run.
pub fn discover_plugins(config: &BridgeConfig) -> anyhow::Result<Vec<PhonemizerFactory>> {
    if !config.include_host_builtins && !locate::has_plugin_dlls(&config.plugins_dir) {
        return Ok(Vec::new());
    }
    let dotnet = match &config.dotnet {
        Some(path) if path.is_file() && has_supported_runtime(path) => path.clone(),
        Some(path) => anyhow::bail!("{} is not a dotnet with a .NET 10+ runtime", path.display()),
        None => find_dotnet().ok_or_else(|| anyhow::anyhow!("no dotnet with a .NET 10+ runtime found"))?,
    };
    let host_dll = match &config.host_dll {
        Some(path) if path.is_file() => path.clone(),
        Some(path) => anyhow::bail!("plugin host not found at {}", path.display()),
        None => find_host().ok_or_else(|| anyhow::anyhow!("OpenUtau.PluginHost.dll not found"))?,
    };
    let data_dir = config
        .data_dir
        .clone()
        .or_else(|| config.plugins_dir.parent().map(PathBuf::from))
        .unwrap_or_else(|| config.plugins_dir.clone());
    let bridge = Arc::new(Bridge::new(LaunchSpec {
        dotnet,
        host_dll,
        plugins_dir: config.plugins_dir.clone(),
        data_dir,
        include_host_builtins: config.include_host_builtins,
    }));

    let infos: Vec<FactoryInfo> = bridge.session(|session| session.call("list", &serde_json::json!({}), LIST_TIMEOUT))?;
    Ok(infos
        .into_iter()
        .map(|info| {
            let bridge = bridge.clone();
            let factory_id = info.id.clone();
            PhonemizerFactory::new(
                &info.id,
                &info.name,
                &info.tag,
                info.author.as_deref().unwrap_or_default(),
                info.language.as_deref().unwrap_or_default(),
                move || Box::new(PluginPhonemizer::new(bridge.clone(), factory_id.clone())),
            )
        })
        .collect())
}

/// Registers the external plugins of `config.plugins_dir`. Returns how many were registered.
/// Problems are logged and leave the built-in phonemizers as they are.
pub fn register_plugins(config: &BridgeConfig) -> usize {
    let factories = match discover_plugins(config) {
        Ok(factories) => factories,
        Err(e) => {
            log::warn!("External phonemizer plugins are unavailable: {e:#}");
            return 0;
        }
    };
    // The C# app loads the builtin plugin first, so a ported phonemizer keeps its id over a plugin copy.
    let (kept, shadowed): (Vec<_>, Vec<_>) = factories.into_iter().partition(|f| find_factory(&f.id).is_none());
    for factory in &shadowed {
        log::info!("Plugin phonemizer {} is already built in; keeping the built-in one.", factory.id);
    }
    let count = kept.len();
    for factory in &kept {
        log::info!("Registered plugin phonemizer {factory}");
    }
    register_factories(kept);
    count
}

/// Re-scans `config.plugins_dir` and registers any newly discovered plugin factories.
pub fn reload_plugins(config: &BridgeConfig) -> usize {
    register_plugins(config)
}
