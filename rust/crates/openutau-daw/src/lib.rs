//! DAW integration (`OpenUtau.Core/DawIntegration`): the bridge-plugin protocol, discovery,
//! audio exchange, the sync manager and the bridge installer.

pub mod audio;
pub mod bridge_installer;
pub mod json;
pub mod manager;
pub mod messages;
pub mod server_finder;
pub mod transport;

pub use messages::{DawApiVersion, DawError, DawResult};
