//! The OpenUtau render pipeline: phrase building, renderers, the mix render pass and playback.
//!
//! The crate does not depend on the document layer. The application calls in with project
//! snapshots and receives progress and results through [`RenderEvents`].

mod dotnet_fmt;
mod hash;
mod spline;

pub mod classic;
pub mod engine;
pub mod phrase;
pub mod pipeline;
pub mod playback;
mod priority;
pub mod real_curve;
pub mod renderer;
pub mod renderers;
pub mod sine;

#[cfg(test)]
mod tests;

pub use phrase::{PhraseLayout, RenderNote, RenderPhone, RenderPhrase};
pub use pipeline::PhraseSource;
pub use real_curve::RealCurveUpdate;
pub use renderer::{
    CancellationToken, NoResamplerError, NoWavtoolError, Progress, RenderContext, RenderEvents, RenderFailure, RenderPitchResult,
    RenderRealCurveResult, RenderResult, Renderer,
};
pub use sine::SineRenderer;

use std::sync::Arc;

use openutau_core::ustx::{UProject, UTrack, UVoicePart};

/// Synchronous snapshot and build of a part's phrases, with the track's current renderer.
pub fn phrases_from_part(project: &UProject, track: &UTrack, part: &UVoicePart) -> Vec<Arc<RenderPhrase>> {
    PhraseSource::from_part(project, track, part, 0, renderers::renderer_for(track)).map(|s| s.build_phrases()).unwrap_or_default()
}
