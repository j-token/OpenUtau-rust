//! C# `PlaybackManager.HoldPreRender`, reachable from the crates below the application: work
//! that competes with the background pre-render for the ONNX models keeps it off until done.

use std::sync::{Arc, RwLock, Weak};

/// The application's playback, which owns the pre-render pass.
pub trait PreRenderGate: Send + Sync {
    fn hold(&self);
    fn release(&self);
}

static GATE: RwLock<Option<Weak<dyn PreRenderGate>>> = RwLock::new(None);

/// The playback that new holds reach. A dropped playback leaves holds without effect.
pub fn set_pre_render_gate(gate: Weak<dyn PreRenderGate>) {
    *GATE.write().unwrap_or_else(|e| e.into_inner()) = Some(gate);
}

/// Released on drop, like disposing the original's token.
#[must_use = "the hold ends when dropped"]
pub struct PreRenderHold(Option<Arc<dyn PreRenderGate>>);

pub fn hold_pre_render() -> PreRenderHold {
    let gate = GATE.read().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(Weak::upgrade);
    if let Some(gate) = &gate {
        gate.hold();
    }
    PreRenderHold(gate)
}

impl Drop for PreRenderHold {
    fn drop(&mut self) {
        if let Some(gate) = self.0.take() {
            gate.release();
        }
    }
}
