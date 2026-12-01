//! Port of `OpenUtau.Core/ExpressionGraph`: node graphs that derive renderer expressions from the curves
//! the user edits.

mod anchors;
#[cfg(feature = "doc")]
mod commands;
mod context;
#[cfg(feature = "doc")]
mod file;
mod graph;
mod node_types;
mod pitch;
mod program;

pub use anchors::{AnchorInterpolation, PhonemeAnchors};
#[cfg(feature = "doc")]
pub use commands::{
    add_node, apply_edit, copy_nodes, create_default, paste_nodes, remove_node, try_link, Draft, ExpressionGraphState,
    SetExpressionGraphsCommand,
};
pub use context::{CurveSource, GraphContext, GraphInputs, NoteSource};
#[cfg(feature = "doc")]
pub use file::{ExpressionGraphFile, GraphFileError, ImportResult};
pub use graph::{
    graphs_to_value, parse_float, parse_int, project_graphs, UExpressionGraph, UGraphLink, UGraphNode,
};
pub use node_types::{
    can_drive_curve, can_drive_phoneme_expression, expression_choices, node_type, parameters_of, GraphNodeParameter,
    GraphNodeRole, GraphNodeType, GraphParameterKind, NodeArgs, RendererCapabilities, CATEGORIES, NODE_TYPES,
    TIMING_EXPRESSIONS,
};
pub use pitch::{PhrasePitch, PitchSource};
pub use program::{
    effective_graph, expression_graph_slot, for_track, log_problems, prefers_pitch_override, would_create_cycle,
    CompiledNode, ExpressionGraphProgram,
};

/// Node type names, as stored in `UGraphNode::kind`.
pub mod types {
    pub const CONSTANT: &str = "constant";
    pub const CURVE_INPUT: &str = "curve_input";
    pub const CURVE_OUTPUT: &str = "curve_output";
    pub const MASKED_CURVE_INPUT: &str = "masked_curve_input";
    pub const PHONEME_INPUT: &str = "phoneme_input";
    pub const PHONEME_OUTPUT: &str = "phoneme_output";
    pub const PITCH_INPUT: &str = "pitch_input";
    pub const PITCH_OUTPUT: &str = "pitch_output";
    pub const ADD: &str = "add";
    pub const SUBTRACT: &str = "subtract";
    pub const MULTIPLY: &str = "multiply";
    pub const DIVIDE: &str = "divide";
    pub const MIN: &str = "min";
    pub const MAX: &str = "max";
    pub const MIX: &str = "mix";
    pub const ABS: &str = "abs";
    pub const MAP_RANGE: &str = "map_range";
    pub const CLAMP: &str = "clamp";
    pub const LFO: &str = "lfo";
    pub const TIME: &str = "time";
    pub const SMOOTH: &str = "smooth";
    pub const RANDOM_RANGE: &str = "random_range";
    pub const SLEW: &str = "slew";
    pub const COMPARE: &str = "compare";
    pub const AND: &str = "and";
    pub const OR: &str = "or";
    pub const NOT: &str = "not";
    pub const IF_ELSE: &str = "if_else";
    pub const NOTE_POSITION: &str = "note_position";
    pub const PHRASE_NOTES: &str = "phrase_notes";
    pub const NOTE_ENVELOPE: &str = "note_envelope";

    /// The port of single-input nodes.
    pub const VALUE: &str = "value";
    /// The output of nodes with one; a link from it may leave its port unnamed.
    pub const OUT: &str = "out";

    pub const INPUT_CATEGORY: &str = "input";
    pub const MATH_CATEGORY: &str = "math";
    pub const TIME_CATEGORY: &str = "time";
    pub const LOGIC_CATEGORY: &str = "logic";
    pub const OUTPUT_CATEGORY: &str = "output";
}

#[cfg(all(test, feature = "doc"))]
mod tests;
