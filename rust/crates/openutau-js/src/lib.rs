//! JavaScript phonemizers shipped in oudep packages (`OpenUtau.Core/Js`), run in QuickJS.

mod factory;
mod package;
mod phonemizer;
mod sandbox;
#[cfg(test)]
mod tests;

pub use factory::{
    create_package, create_package_in, load_package, register_all, register_installed_in, JsPhonemizerFactory,
    LOADER_NAME,
};
pub use package::{entrypoints, installed_entrypoints, is_valid_package_name, InstalledEntrypoint};
pub use phonemizer::{JsPhonemizer, HOST_MODULE};
pub use sandbox::{JsSandboxError, JsSandboxErrorKind, MAX_READ_SIZE, MAX_STACK_SIZE, MEMORY_LIMIT, TIMEOUT};
