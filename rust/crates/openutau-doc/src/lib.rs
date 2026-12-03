//! Document management: commands, undo/redo, notifications and the phonemizer runner.

mod command;
pub mod commands;
mod doc_manager;
pub mod editing;
mod notification;
pub mod phonemizer_runner;

pub use command::{UCommand, UCommandGroup};
pub use doc_manager::{DocEvent, DocManager, DocSender, SubscriberId};
pub use notification::{Notification, Warning};
pub use phonemizer_runner::{PhonemizerHooks, PhonemizerPaths, PhonemizerRunner, RunnerEvent, Waker};

#[cfg(test)]
mod tests;
