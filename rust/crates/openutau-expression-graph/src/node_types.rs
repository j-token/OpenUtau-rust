use std::f64::consts::PI;

use openutau_core::ustx::{abbr, UExpressionDescriptor, UExpressionType, UProject};

use crate::anchors::AnchorInterpolation;
use crate::context::GraphContext;
use crate::graph::parse_int;
use crate::pitch::PitchSource;
use crate::program::CompiledNode;
use crate::types::*;

/// What a node computes from, at each tick of the grid.
pub struct NodeArgs<'a> {
    pub inputs: &'a [&'a [f32]],
    pub node: &'a CompiledNode,
    pub context: &'a GraphContext<'a>,
    /// Part-relative ticks.
    pub ticks: &'a [i32],
    /// When the grid is the phonemes' own positions: the phoneme at each tick.
    pub phoneme_indices: Option<&'a [usize]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphNodeRole {
    Input,
    Process,
    CurveOutput,
    PhonemeOutput,
    PitchOutput,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GraphParameterKind {
    Number,
    Bool,
    Choice,
    Text,
    Expression,
    Slider,
}

/// A node parameter the editor shows. Input ports' fallback values are not listed here.
#[derive(Debug)]
pub struct GraphNodeParameter {
    pub name: &'static str,
    pub kind: GraphParameterKind,
    /// The value a new node gets; `None` leaves it unset.
    pub default: Option<&'static str>,
    pub options: &'static [&'static str],
    /// Whether the editor labels it. Unlabeled ones are named by their node's title.
    pub labeled: bool,
    pub minimum: f64,
    pub maximum: f64,
    pub step: f64,
}

/// A node type. An unconnected input port takes the node's parameter of the same name, else the port's default.
pub struct GraphNodeType {
    pub name: &'static str,
    pub role: GraphNodeRole,
    pub ports: &'static [&'static str],
    pub port_defaults: &'static [f32],
    /// Output ports; output nodes have none.
    pub outputs: &'static [&'static str],
    /// One array per output; output nodes return the one value they output.
    evaluate: fn(&NodeArgs) -> Vec<Vec<f32>>,
}

impl std::fmt::Debug for GraphNodeType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name)
    }
}

impl GraphNodeType {
    /// The index of an output port; an unnamed one is the first.
    pub fn output_index(&self, port: Option<&str>) -> Option<usize> {
        match port {
            None => (!self.outputs.is_empty()).then_some(0),
            Some(port) => self.outputs.iter().position(|o| *o == port),
        }
    }

    pub fn port_index(&self, port: Option<&str>) -> Option<usize> {
        self.ports.iter().position(|p| Some(*p) == port)
    }

    pub fn is_output(&self) -> bool {
        matches!(self.role, GraphNodeRole::CurveOutput | GraphNodeRole::PhonemeOutput | GraphNodeRole::PitchOutput)
    }

    /// Reads or drives an expression, named by the "abbr" parameter.
    pub fn needs_abbr(&self) -> bool {
        matches!(self.role, GraphNodeRole::CurveOutput | GraphNodeRole::PhonemeOutput)
            || matches!(self.name, CURVE_INPUT | PHONEME_INPUT | MASKED_CURVE_INPUT)
    }

    pub(crate) fn evaluate(&self, args: &NodeArgs) -> Vec<Vec<f32>> {
        (self.evaluate)(args)
    }
}

const NONE: &[&str] = &[];
const ONE: &[&str] = &[OUT];
const VALUE_PORT: &[&str] = &[VALUE];
const AB: &[&str] = &["a", "b"];

const fn node(
    name: &'static str,
    role: GraphNodeRole,
    ports: &'static [&'static str],
    port_defaults: &'static [f32],
    evaluate: fn(&NodeArgs) -> Vec<Vec<f32>>,
) -> GraphNodeType {
    let outputs = match role {
        GraphNodeRole::CurveOutput | GraphNodeRole::PhonemeOutput | GraphNodeRole::PitchOutput => NONE,
        GraphNodeRole::Input | GraphNodeRole::Process => ONE,
    };
    GraphNodeType { name, role, ports, port_defaults, outputs, evaluate }
}

const fn binary(name: &'static str, defaults: &'static [f32], evaluate: fn(&NodeArgs) -> Vec<Vec<f32>>) -> GraphNodeType {
    node(name, GraphNodeRole::Process, AB, defaults, evaluate)
}

use GraphNodeRole::{CurveOutput as CurveOut, Input, PhonemeOutput as PhonemeOut, PitchOutput as PitchOut, Process};

/// Every node type, in the original's order.
pub static NODE_TYPES: [GraphNodeType; 31] = [
    node(CONSTANT, Input, NONE, &[], |a| vec![fill(a, a.node.get_float("value", 0.0))]),
    node(CURVE_INPUT, Input, NONE, &[], |a| {
        let abbr = a.node.get_string("abbr");
        vec![map(a, |tick| a.context.sample_curve(abbr, tick))]
    }),
    node(CURVE_OUTPUT, CurveOut, VALUE_PORT, &[0.0], |a| vec![a.inputs[0].to_vec()]),
    // The curve where it has a value, else the fallback; and 1 where it has a value, else 0.
    GraphNodeType {
        name: MASKED_CURVE_INPUT,
        role: Input,
        ports: &["fallback"],
        port_defaults: &[0.0],
        outputs: &[VALUE, "mask"],
        evaluate: masked_curve_input,
    },
    node(PHONEME_INPUT, Input, NONE, &[], phoneme_input),
    node(PHONEME_OUTPUT, PhonemeOut, VALUE_PORT, &[0.0], |a| vec![a.inputs[0].to_vec()]),
    node(PITCH_INPUT, Input, NONE, &[], |a| {
        // Compiling refuses unknown sources.
        let source = PitchSource::parse(a.node.get_string("source")).unwrap_or(PitchSource::PitchBend);
        vec![map(a, |tick| a.context.pitch.map_or(0.0, |pitch| pitch.sample(source, tick)))]
    }),
    node(PITCH_OUTPUT, PitchOut, VALUE_PORT, &[0.0], |a| vec![a.inputs[0].to_vec()]),
    binary(ADD, &[0.0, 0.0], |a| vec![zip(a, |x, y| x + y)]),
    binary(SUBTRACT, &[0.0, 0.0], |a| vec![zip(a, |x, y| x - y)]),
    binary(MULTIPLY, &[1.0, 1.0], |a| vec![zip(a, |x, y| x * y)]),
    binary(DIVIDE, &[0.0, 1.0], |a| vec![zip(a, |x, y| if y == 0.0 { 0.0 } else { x / y })]),
    binary(MIN, &[0.0, 0.0], |a| vec![zip(a, dotnet_min)]),
    binary(MAX, &[0.0, 0.0], |a| vec![zip(a, dotnet_max)]),
    binary(AND, &[0.0, 0.0], |a| vec![zip(a, |x, y| if x != 0.0 && y != 0.0 { 1.0 } else { 0.0 })]),
    binary(OR, &[0.0, 0.0], |a| vec![zip(a, |x, y| if x != 0.0 || y != 0.0 { 1.0 } else { 0.0 })]),
    node(NOT, Process, VALUE_PORT, &[0.0], |a| vec![unary(a, |x| if x == 0.0 { 1.0 } else { 0.0 })]),
    node(COMPARE, Process, AB, &[0.0, 0.0], compare),
    node(IF_ELSE, Process, &["condition", "then", "else"], &[0.0, 1.0, 0.0], |a| {
        let picked = (0..a.ticks.len()).map(|i| if a.inputs[0][i] != 0.0 { a.inputs[1][i] } else { a.inputs[2][i] });
        vec![picked.collect()]
    }),
    node(SMOOTH, Process, VALUE_PORT, &[0.0], smooth),
    node(SLEW, Process, &[VALUE, "speed"], &[0.0, 100.0], slew),
    node(RANDOM_RANGE, Input, &["min", "max"], &[0.0, 1.0], random_range),
    // A to B by the factor, held within 0 to 1: e.g. a 0/1 mask picks one input or the other.
    node(MIX, Process, &["a", "b", "factor"], &[0.0, 0.0, 0.5], |a| {
        let (x, y, t) = (a.inputs[0], a.inputs[1], a.inputs[2]);
        vec![(0..a.ticks.len()).map(|i| x[i] + (y[i] - x[i]) * dotnet_clamp(t[i], 0.0, 1.0)).collect()]
    }),
    node(ABS, Process, VALUE_PORT, &[0.0], |a| vec![unary(a, f32::abs)]),
    node(MAP_RANGE, Process, VALUE_PORT, &[0.0], map_range),
    node(CLAMP, Process, VALUE_PORT, &[0.0], |a| {
        let min = a.node.get_float("min", f32::NEG_INFINITY);
        let max = a.node.get_float("max", f32::INFINITY);
        vec![unary(a, |x| dotnet_max(min, dotnet_min(max, x)))]
    }),
    node(LFO, Input, NONE, &[], lfo),
    node(TIME, Input, NONE, &[], |a| {
        let context = a.context;
        let beats = a.node.get_string("unit") == Some("beat");
        vec![map(a, |tick| {
            if beats {
                ((context.part_position() as f64 + tick as f64) / context.resolution() as f64) as f32
            } else {
                (context.tick_ms(tick) / 1000.0) as f32
            }
        })]
    }),
    node(NOTE_POSITION, Input, NONE, &[], |a| {
        let context = a.context;
        vec![map(a, |tick| context.note_at(tick).map_or(0.0, |n| (tick - n.position) as f32 / n.duration as f32))]
    }),
    GraphNodeType {
        name: PHRASE_NOTES,
        role: Input,
        ports: NONE,
        port_defaults: &[],
        outputs: &["index", "count"],
        evaluate: phrase_notes,
    },
    node(NOTE_ENVELOPE, Input, NONE, &[], note_envelope),
];

/// Node types by category, in the order the editor offers them.
pub static CATEGORIES: [(&str, &[&str]); 5] = [
    (INPUT_CATEGORY, &[CURVE_INPUT, MASKED_CURVE_INPUT, PHONEME_INPUT, PITCH_INPUT, CONSTANT]),
    (MATH_CATEGORY, &[ADD, SUBTRACT, MULTIPLY, DIVIDE, MIX, MIN, MAX, ABS, MAP_RANGE, CLAMP]),
    (TIME_CATEGORY, &[TIME, LFO, RANDOM_RANGE, NOTE_POSITION, PHRASE_NOTES, NOTE_ENVELOPE, SMOOTH, SLEW]),
    (LOGIC_CATEGORY, &[COMPARE, AND, OR, NOT, IF_ELSE]),
    (OUTPUT_CATEGORY, &[CURVE_OUTPUT, PHONEME_OUTPUT, PITCH_OUTPUT]),
];

pub fn node_type(name: Option<&str>) -> Option<&'static GraphNodeType> {
    let name = name?;
    NODE_TYPES.iter().find(|t| t.name == name)
}

const fn parameter(
    name: &'static str,
    kind: GraphParameterKind,
    default: Option<&'static str>,
    options: &'static [&'static str],
) -> GraphNodeParameter {
    GraphNodeParameter { name, kind, default, options, labeled: true, minimum: 0.0, maximum: 100.0, step: 1.0 }
}

const fn number(name: &'static str, default: Option<&'static str>) -> GraphNodeParameter {
    parameter(name, GraphParameterKind::Number, default, &[])
}

const fn choice(name: &'static str, default: &'static str, options: &'static [&'static str]) -> GraphNodeParameter {
    parameter(name, GraphParameterKind::Choice, Some(default), options)
}

const ABBR: GraphNodeParameter = GraphNodeParameter { labeled: false, ..parameter("abbr", GraphParameterKind::Expression, None, &[]) };
const ABBR_ONLY: &[GraphNodeParameter] = &[ABBR];

static PARAMETERS: [(&str, &[GraphNodeParameter]); 16] = [
    (CONSTANT, &[number("value", Some("0"))]),
    (CURVE_INPUT, ABBR_ONLY),
    (MASKED_CURVE_INPUT, ABBR_ONLY),
    (CURVE_OUTPUT, ABBR_ONLY),
    (PHONEME_INPUT, &[ABBR, choice("interpolation", "step", &["step", "linear", "cubic"])]),
    (PHONEME_OUTPUT, ABBR_ONLY),
    (
        PITCH_INPUT,
        &[GraphNodeParameter {
            labeled: false,
            ..choice("source", "pitch_bend", &["pitch_bend", "vibrato", "mod_plus", "notes"])
        }],
    ),
    (
        MAP_RANGE,
        &[
            number("in_min", Some("0")),
            number("in_max", Some("1")),
            number("out_min", Some("0")),
            number("out_max", Some("1")),
            parameter("clamp", GraphParameterKind::Bool, Some("false"), &[]),
        ],
    ),
    (CLAMP, &[number("min", None), number("max", None)]),
    (
        LFO,
        &[
            choice("shape", "sine", &["sine", "triangle", "square", "saw"]),
            number("rate", Some("5")),
            choice("unit", "hz", &["hz", "beat"]),
            number("phase", Some("0")),
            number("amplitude", Some("1")),
            number("offset", Some("0")),
        ],
    ),
    (NOTE_ENVELOPE, &[number("attack_ms", Some("0")), number("release_ms", Some("0"))]),
    (TIME, &[choice("unit", "seconds", &["seconds", "beat"])]),
    (SMOOTH, &[number("attack_ms", Some("20")), number("release_ms", Some("20"))]),
    (
        SLEW,
        &[
            GraphNodeParameter { maximum: 1000.0, ..parameter("speed", GraphParameterKind::Slider, Some("100"), &[]) },
            choice("easing", "linear", &["linear", "cubic"]),
        ],
    ),
    (RANDOM_RANGE, &[number("rate", Some("5")), number("seed", Some("0")), choice("unit", "hz", &["hz", "beat"])]),
    (
        COMPARE,
        &[choice("operator", "less", &["less", "less_equal", "greater", "greater_equal", "equal", "not_equal"])],
    ),
];

/// The parameters the editor shows for a node type, besides its input ports.
pub fn parameters_of(kind: Option<&str>) -> &'static [GraphNodeParameter] {
    kind.and_then(|kind| PARAMETERS.iter().find(|(name, _)| *name == kind)).map_or(&[], |(_, parameters)| parameters)
}

/// Expressions that change phonemizing or phoneme timing, which happen before the graph runs.
/// A graph can read them but not drive them.
pub const TIMING_EXPRESSIONS: [&str; 3] = [abbr::ALT, abbr::SHFT, abbr::VEL];

/// What the graph needs to know of a renderer (`IRenderer`).
pub trait RendererCapabilities {
    fn supports_render_pitch(&self) -> bool;
    fn supports_expression(&self, descriptor: &UExpressionDescriptor) -> bool;
}

/// Whether a graph can drive a per-phoneme expression on a renderer.
pub fn can_drive_phoneme_expression(descriptor: &UExpressionDescriptor, renderer: Option<&dyn RendererCapabilities>) -> bool {
    descriptor.kind == UExpressionType::Numerical
        && !TIMING_EXPRESSIONS.contains(&descriptor.abbr.as_str())
        && (!descriptor.flag().is_empty() || renderer.map_or(true, |r| r.supports_expression(descriptor)))
}

/// Whether a graph can drive a curve on a renderer. PITD is driven through the pitch output.
pub fn can_drive_curve(descriptor: &UExpressionDescriptor, renderer: Option<&dyn RendererCapabilities>) -> bool {
    descriptor.kind == UExpressionType::Curve
        && descriptor.abbr != abbr::PITD
        && renderer.map_or(true, |r| r.supports_expression(descriptor))
}

/// The expressions a node's "abbr" parameter can name, for a graph targeting a renderer
/// (`None` when it has none or it can't be created).
pub fn expression_choices<'p>(
    project: &'p UProject,
    kind: Option<&str>,
    renderer: Option<&dyn RendererCapabilities>,
) -> Vec<&'p UExpressionDescriptor> {
    let all = project.expressions.values();
    match kind {
        Some(CURVE_INPUT) => all.filter(|d| d.kind == UExpressionType::Curve).collect(),
        Some(MASKED_CURVE_INPUT) => all.filter(|d| d.kind == UExpressionType::MaskedCurve).collect(),
        Some(CURVE_OUTPUT) => all.filter(|d| can_drive_curve(d, renderer)).collect(),
        Some(PHONEME_INPUT) => all.filter(|d| d.kind == UExpressionType::Numerical).collect(),
        Some(PHONEME_OUTPUT) => all.filter(|d| can_drive_phoneme_expression(d, renderer)).collect(),
        _ => Vec::new(),
    }
}

fn fill(a: &NodeArgs, value: f32) -> Vec<f32> {
    vec![value; a.ticks.len()]
}

fn map(a: &NodeArgs, f: impl Fn(i32) -> f32) -> Vec<f32> {
    a.ticks.iter().map(|&tick| f(tick)).collect()
}

fn unary(a: &NodeArgs, op: impl Fn(f32) -> f32) -> Vec<f32> {
    a.inputs[0][..a.ticks.len()].iter().map(|&x| op(x)).collect()
}

fn zip(a: &NodeArgs, op: impl Fn(f32, f32) -> f32) -> Vec<f32> {
    (0..a.ticks.len()).map(|i| op(a.inputs[0][i], a.inputs[1][i])).collect()
}

/// `Math.Min(float, float)`: NaN wins, and -0 is less than 0.
fn dotnet_min(x: f32, y: f32) -> f32 {
    if x != y {
        if x.is_nan() {
            return x;
        }
        return if x < y { x } else { y };
    }
    if x.is_sign_negative() {
        x
    } else {
        y
    }
}

/// `Math.Max(float, float)`: NaN wins, and 0 is greater than -0.
fn dotnet_max(x: f32, y: f32) -> f32 {
    if x != y {
        if x.is_nan() {
            return x;
        }
        return if y < x { x } else { y };
    }
    if y.is_sign_negative() {
        x
    } else {
        y
    }
}

fn dotnet_max_f64(x: f64, y: f64) -> f64 {
    if x != y {
        if x.is_nan() {
            return x;
        }
        return if y < x { x } else { y };
    }
    if y.is_sign_negative() {
        x
    } else {
        y
    }
}

fn dotnet_min_f64(x: f64, y: f64) -> f64 {
    if x != y {
        if x.is_nan() {
            return x;
        }
        return if x < y { x } else { y };
    }
    if x.is_sign_negative() {
        x
    } else {
        y
    }
}

/// `Math.Clamp`, which unlike `f32::clamp` doesn't panic on a NaN bound.
fn dotnet_clamp(value: f32, min: f32, max: f32) -> f32 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

fn dotnet_clamp_f64(value: f64, min: f64, max: f64) -> f64 {
    if value < min {
        min
    } else if value > max {
        max
    } else {
        value
    }
}

fn sign(value: f64) -> f64 {
    if value > 0.0 {
        1.0
    } else if value < 0.0 {
        -1.0
    } else {
        0.0
    }
}

fn masked_curve_input(a: &NodeArgs) -> Vec<Vec<f32>> {
    let abbr = a.node.get_string("abbr");
    let fallback = a.inputs[0];
    let mut values = vec![0.0; a.ticks.len()];
    let mut mask = vec![0.0; a.ticks.len()];
    for (i, &tick) in a.ticks.iter().enumerate() {
        match a.context.try_sample_masked_curve(abbr, tick) {
            Some(y) => {
                values[i] = y;
                mask[i] = 1.0;
            }
            None => values[i] = fallback[i],
        }
    }
    vec![values, mask]
}

fn phoneme_input(a: &NodeArgs) -> Vec<Vec<f32>> {
    let anchors = a.context.phonemes();
    let abbr = a.node.get_string("abbr");
    if let Some(indices) = a.phoneme_indices {
        return vec![indices.iter().map(|&index| anchors.at(abbr, index)).collect()];
    }
    let mode = match a.node.get_string("interpolation") {
        Some("linear") => AnchorInterpolation::Linear,
        Some("cubic") => AnchorInterpolation::Cubic,
        _ => AnchorInterpolation::Step,
    };
    vec![map(a, |tick| anchors.sample(abbr, tick, mode))]
}

fn compare(a: &NodeArgs) -> Vec<Vec<f32>> {
    let op = a.node.get_string("operator");
    vec![zip(a, |x, y| {
        let is_match = match op {
            Some("less_equal") => x <= y,
            Some("greater") => x > y,
            Some("greater_equal") => x >= y,
            Some("equal") => x == y,
            Some("not_equal") => x != y,
            _ => x < y,
        };
        if is_match {
            1.0
        } else {
            0.0
        }
    })]
}

// Starts at the first input, without inventing history outside this evaluation grid.
fn smooth(a: &NodeArgs) -> Vec<Vec<f32>> {
    let mut result = a.inputs[0][..a.ticks.len()].to_vec();
    let attack = a.node.get_float("attack_ms", 20.0) as f64;
    let release = a.node.get_float("release_ms", 20.0) as f64;
    for i in 1..result.len() {
        let dt = a.context.tick_ms(a.ticks[i]) - a.context.tick_ms(a.ticks[i - 1]);
        let tau = if result[i] > result[i - 1] { attack } else { release };
        let amount = if tau > 0.0 { 1.0 - (-dotnet_max_f64(0.0, dt) / tau).exp() } else { 1.0 };
        result[i] = (result[i - 1] as f64 + (result[i] - result[i - 1]) as f64 * amount) as f32;
    }
    vec![result]
}

// Local evaluation state only, like smooth. A changed target restarts the transition from the last output,
// preserving cubic velocity for moving targets. Zero speed holds it. Cubic uses monotone Hermite easing.
fn slew(a: &NodeArgs) -> Vec<Vec<f32>> {
    let input = a.inputs[0];
    let mut result = vec![0.0f32; a.ticks.len()];
    if result.is_empty() {
        return vec![result];
    }
    let cubic = a.node.get_string("easing") == Some("cubic");
    // Cubic smoothstep's maximum slope is 1.5; durations scale by it so speed stays a hard limit.
    let max_slope = if cubic { 1.5 } else { 1.0 };
    let mut start = input[0] as f64;
    let mut target = input[0] as f64;
    let mut progress = 1.0f64;
    let mut velocity = 0.0f64;
    let mut tangent = 0.0f64;
    result[0] = input[0];
    for i in 1..result.len() {
        let speed = a.inputs[1][i] as f64;
        let speed = if speed.is_finite() { dotnet_max_f64(0.0, speed) } else { 0.0 };
        if input[i] as f64 != target {
            start = result[i - 1] as f64;
            target = input[i] as f64;
            progress = 0.0;
            // A normalized Hermite tangent in [0, 1.5] stays monotone with a derivative of at most 1.5,
            // keeping motion toward a moving target instead of restarting from zero velocity each sample.
            tangent = if speed > 0.0 {
                dotnet_clamp_f64(velocity * sign(target - start) * 1.5 / speed, 0.0, 1.5)
            } else {
                0.0
            };
        }
        let dt = dotnet_max_f64(0.0, a.context.tick_ms(a.ticks[i]) - a.context.tick_ms(a.ticks[i - 1])) / 1000.0;
        let distance = (target - start).abs();
        progress = if distance == 0.0 {
            1.0
        } else {
            dotnet_min_f64(1.0, progress + dt * speed / (distance * max_slope))
        };
        let t = if cubic {
            progress * progress * (3.0 - 2.0 * progress) + tangent * progress * (1.0 - progress) * (1.0 - progress)
        } else {
            progress
        };
        result[i] = (start + (target - start) * t) as f32;
        let slope = if cubic {
            6.0 * progress * (1.0 - progress) + tangent * (1.0 - 4.0 * progress + 3.0 * progress * progress)
        } else {
            1.0
        };
        velocity = if progress >= 1.0 { 0.0 } else { sign(target - start) * speed * slope / max_slope };
    }
    vec![result]
}

fn random_range(a: &NodeArgs) -> Vec<Vec<f32>> {
    let rate = a.node.get_float("rate", 5.0) as f64;
    let rate = if !rate.is_finite() || rate < 0.0 { 0.0 } else { rate };
    let seed = a.node.get_string("seed").and_then(parse_int).unwrap_or(0);
    let beats = a.node.get_string("unit") == Some("beat");
    let context = a.context;
    let values = (0..a.ticks.len()).map(|i| {
        let time = if beats {
            (context.part_position() as f64 + a.ticks[i] as f64) / context.resolution() as f64
        } else {
            context.tick_ms(a.ticks[i]) / 1000.0
        };
        // A fixed hash of the time bucket: independent of evaluation order and phrase splitting.
        let bucket = (time * rate).floor() as i64;
        let random = random_unit(bucket, seed);
        let (x, y) = (a.inputs[0][i] as f64, a.inputs[1][i] as f64);
        let lo = dotnet_min_f64(x, y);
        let hi = dotnet_max_f64(x, y);
        (lo + (hi - lo) * random) as f32
    });
    vec![values.collect()]
}

fn random_unit(bucket: i64, seed: i32) -> f64 {
    const GOLDEN: u64 = 0x9E37_79B9_7F4A_7C15;
    let mut x = (bucket as u64).wrapping_add((seed as u32 as u64).wrapping_mul(GOLDEN));
    x = x.wrapping_add(GOLDEN);
    x = (x ^ (x >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    x ^= x >> 31;
    (x >> 11) as f64 * (1.0 / 9007199254740992.0)
}

fn map_range(a: &NodeArgs) -> Vec<Vec<f32>> {
    let in_min = a.node.get_float("in_min", 0.0);
    let in_max = a.node.get_float("in_max", 1.0);
    let out_min = a.node.get_float("out_min", 0.0);
    let out_max = a.node.get_float("out_max", 1.0);
    let clamp = a.node.get_bool("clamp");
    let lo = dotnet_min(out_min, out_max);
    let hi = dotnet_max(out_min, out_max);
    vec![unary(a, |x| {
        let y = if in_max == in_min { out_min } else { out_min + (x - in_min) * (out_max - out_min) / (in_max - in_min) };
        if clamp {
            dotnet_clamp(y, lo, hi)
        } else {
            y
        }
    })]
}

// Phase counts from the start of the project, so it doesn't depend on how notes group into phrases.
fn lfo(a: &NodeArgs) -> Vec<Vec<f32>> {
    let rate = a.node.get_float("rate", 5.0);
    let per_beat = a.node.get_string("unit") == Some("beat");
    let phase = a.node.get_float("phase", 0.0) as f64;
    let amplitude = a.node.get_float("amplitude", 1.0);
    let offset = a.node.get_float("offset", 0.0);
    let shape = a.node.get_string("shape");
    let context = a.context;
    vec![map(a, |tick| {
        let abs_tick = context.part_position() + tick;
        let cycles = if per_beat {
            abs_tick as f64 / context.resolution() as f64 * rate as f64
        } else {
            context.tick_ms(tick) / 1000.0 * rate as f64
        };
        let mut p = cycles + phase;
        p -= p.floor();
        let wave = match shape {
            Some("triangle") => 1.0 - 4.0 * (p - 0.5).abs(),
            Some("square") => {
                if p < 0.5 {
                    1.0
                } else {
                    -1.0
                }
            }
            Some("saw") => 2.0 * p - 1.0,
            _ => (2.0 * PI * (cycles + phase)).sin(),
        };
        offset + amplitude * wave as f32
    })]
}

fn phrase_notes(a: &NodeArgs) -> Vec<Vec<f32>> {
    let mut indices = vec![0.0; a.ticks.len()];
    let mut counts = vec![0.0; a.ticks.len()];
    for (i, &tick) in a.ticks.iter().enumerate() {
        let phoneme = a.phoneme_indices.map(|p| p[i]);
        let (index, count) = a.context.phrase_note_at(tick, phoneme);
        indices[i] = index as f32;
        counts[i] = count as f32;
    }
    vec![indices, counts]
}

fn note_envelope(a: &NodeArgs) -> Vec<Vec<f32>> {
    let attack = a.node.get_float("attack_ms", 0.0) as f64;
    let release = a.node.get_float("release_ms", 0.0) as f64;
    let context = a.context;
    vec![map(a, |tick| {
        let Some(note) = context.note_at(tick) else {
            return 0.0;
        };
        let ms = context.tick_ms(tick);
        let start = context.tick_ms(note.position);
        let end = context.tick_ms(note.end);
        let mut y = 1.0f64;
        if attack > 0.0 {
            y = dotnet_min_f64(y, (ms - start) / attack);
        }
        if release > 0.0 {
            y = dotnet_min_f64(y, (end - ms) / release);
        }
        dotnet_clamp_f64(y, 0.0, 1.0) as f32
    })]
}
