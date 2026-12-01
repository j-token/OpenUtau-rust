use std::collections::{BTreeMap, HashMap, HashSet};

use indexmap::IndexMap;
use openutau_core::ustx::{abbr, UProject, UTrack};

use crate::context::GraphContext;
use crate::graph::{parse_float, project_graphs, UExpressionGraph, UGraphNode};
use crate::node_types::{node_type, GraphNodeRole, GraphNodeType, NodeArgs};
use crate::pitch::PitchSource;
use crate::types::PITCH_INPUT;

/// A node with its parameters copied out of the document.
#[derive(Debug)]
pub struct CompiledNode {
    pub id: i32,
    pub kind: &'static GraphNodeType,
    parameters: IndexMap<String, String>,
    /// For each port: the index of the node feeding it in evaluation order and which of its outputs;
    /// `None` for a constant.
    sources: Vec<Option<(usize, usize)>>,
    constants: Vec<f32>,
}

impl CompiledNode {
    fn new(node: &UGraphNode, kind: &'static GraphNodeType) -> Self {
        let mut compiled = CompiledNode {
            id: node.id,
            kind,
            parameters: node.parameters.clone(),
            sources: vec![None; kind.ports.len()],
            constants: Vec::new(),
        };
        compiled.constants =
            kind.ports.iter().zip(kind.port_defaults).map(|(port, &default)| compiled.get_float(port, default)).collect();
        compiled
    }

    pub fn get_string(&self, key: &str) -> Option<&str> {
        self.parameters.get(key).map(String::as_str)
    }

    pub fn get_float(&self, key: &str, fallback: f32) -> f32 {
        self.parameters.get(key).and_then(|text| parse_float(text)).unwrap_or(fallback)
    }

    pub fn get_bool(&self, key: &str) -> bool {
        matches!(self.get_string(key), Some("true" | "True" | "1"))
    }
}

/// The nodes feeding one kind of output, in evaluation order, and each output's node.
#[derive(Debug)]
struct Plan {
    order: Vec<CompiledNode>,
    outputs: IndexMap<String, usize>,
}

impl Plan {
    fn evaluate(&self, context: &GraphContext, ticks: &[i32], phoneme_indices: Option<&[usize]>) -> IndexMap<String, Vec<f32>> {
        let mut values: Vec<Vec<Vec<f32>>> = Vec::with_capacity(self.order.len());
        for node in &self.order {
            let constants: Vec<Vec<f32>> = node
                .sources
                .iter()
                .zip(&node.constants)
                .map(|(source, &constant)| if source.is_some() { Vec::new() } else { vec![constant; ticks.len()] })
                .collect();
            let inputs: Vec<&[f32]> = node
                .sources
                .iter()
                .zip(&constants)
                .map(|(source, constant)| match source {
                    Some((from, output)) => values[*from][*output].as_slice(),
                    None => constant.as_slice(),
                })
                .collect();
            let args = NodeArgs { inputs: &inputs, node, context, ticks, phoneme_indices };
            let outputs = node.kind.evaluate(&args);
            values.push(outputs);
        }
        self.outputs.iter().map(|(abbr, &index)| (abbr.clone(), std::mem::take(&mut values[index][0]))).collect()
    }
}

const PITCH_KEY: &str = "pitch";

/// Port links by target node: the node and output feeding each input port, by port index.
type Incoming = HashMap<i32, BTreeMap<usize, (i32, usize)>>;
type Nodes<'g> = IndexMap<i32, (&'g UGraphNode, &'static GraphNodeType)>;

/// A validated graph, ready to evaluate off the UI thread. Immutable once compiled.
#[derive(Debug)]
pub struct ExpressionGraphProgram {
    curves: Plan,
    phonemes: Plan,
    pitch: Plan,
}

impl ExpressionGraphProgram {
    /// Whether the graph drives the pitch.
    pub fn drives_pitch(&self) -> bool {
        !self.pitch.outputs.is_empty()
    }

    /// The driven pitch in cents at the given part-relative ticks, or `None` when the graph doesn't drive it.
    pub fn evaluate_pitch(&self, context: &GraphContext, ticks: &[i32]) -> Option<Vec<f32>> {
        if !self.drives_pitch() {
            return None;
        }
        self.pitch.evaluate(context, ticks, None).shift_remove(PITCH_KEY)
    }

    /// The curves this graph drives. Every other curve reaches the renderer as drawn.
    pub fn curve_outputs(&self) -> impl Iterator<Item = &str> {
        self.curves.outputs.keys().map(String::as_str)
    }

    /// The per-phoneme expressions this graph drives.
    pub fn phoneme_outputs(&self) -> impl Iterator<Item = &str> {
        self.phonemes.outputs.keys().map(String::as_str)
    }

    pub fn has_phoneme_outputs(&self) -> bool {
        !self.phonemes.outputs.is_empty()
    }

    pub fn drives_curve(&self, abbr: &str) -> bool {
        self.curves.outputs.contains_key(abbr)
    }

    /// Evaluates every driven curve at the given part-relative ticks.
    pub fn evaluate(&self, context: &GraphContext, ticks: &[i32]) -> IndexMap<String, Vec<f32>> {
        self.curves.evaluate(context, ticks, None)
    }

    /// Evaluates every driven per-phoneme expression at each phoneme's own position, one value per phoneme.
    /// Per-phoneme inputs read each phoneme's exact value there, without interpolating.
    pub fn evaluate_phonemes(&self, context: &GraphContext) -> IndexMap<String, Vec<f32>> {
        let anchors = context.phonemes();
        let indices: Vec<usize> = (0..anchors.ticks.len()).collect();
        self.phonemes.evaluate(context, &anchors.ticks, Some(&indices))
    }

    /// Checks a graph and prepares it for evaluation. Fails with the reason when the graph can't run:
    /// an unknown node type, a broken link, two outputs for the same target, or a cycle.
    pub fn compile(graph: &UExpressionGraph) -> Result<ExpressionGraphProgram, String> {
        let mut nodes: Nodes = IndexMap::new();
        for node in &graph.nodes {
            let Some(kind) = node_type(node.kind.as_deref()) else {
                return Err(format!("Node {} has unknown type \"{}\".", node.id, node.kind.as_deref().unwrap_or("")));
            };
            if nodes.contains_key(&node.id) {
                return Err(format!("Two nodes have id {}.", node.id));
            }
            nodes.insert(node.id, (node, kind));
            if kind.needs_abbr() && node.get_string("abbr").map_or(true, str::is_empty) {
                return Err(format!("Node {} has no expression.", node.id));
            }
            if kind.name == PITCH_INPUT && PitchSource::parse(node.get_string("source")).is_none() {
                return Err(format!(
                    "Node {} has unknown pitch source \"{}\".",
                    node.id,
                    node.get_string("source").unwrap_or("")
                ));
            }
        }

        let mut incoming: Incoming = nodes.keys().map(|&id| (id, BTreeMap::new())).collect();
        for link in &graph.links {
            let Some(&(_, source)) = nodes.get(&link.from) else {
                return Err(format!("A link connects missing node {}.", link.from));
            };
            let Some(&(_, target)) = nodes.get(&link.to) else {
                return Err(format!("A link connects missing node {}.", link.to));
            };
            let Some(output) = source.output_index(link.from_port.as_deref()) else {
                return Err(format!("Node {} has no output \"{}\".", link.from, link.from_port.as_deref().unwrap_or("")));
            };
            let Some(port) = target.port_index(link.to_port.as_deref()) else {
                return Err(format!("Node {} has no input \"{}\".", link.to, link.to_port.as_deref().unwrap_or("")));
            };
            let ports = incoming.get_mut(&link.to).unwrap();
            if ports.contains_key(&port) {
                return Err(format!(
                    "Input \"{}\" of node {} has two links.",
                    link.to_port.as_deref().unwrap_or(""),
                    link.to
                ));
            }
            ports.insert(port, (link.from, output));
        }
        if has_cycle(nodes.keys().copied(), &incoming) {
            return Err("The graph has a cycle.".into());
        }

        // Each plan is built even after one fails, so the reason given is the last one, as in the original.
        let plans = [GraphNodeRole::CurveOutput, GraphNodeRole::PhonemeOutput, GraphNodeRole::PitchOutput]
            .map(|role| plan_for(role, &nodes, &incoming));
        if let Some(Err(error)) = plans.iter().rev().find(|plan| plan.is_err()) {
            return Err(error.clone());
        }
        let [curves, phonemes, pitch] = plans.map(Result::unwrap);
        // Pitch is computed per phrase, after the per-phoneme values are resolved for the whole part.
        if phonemes.order.iter().any(|n| n.kind.name == PITCH_INPUT) {
            return Err("Per-phoneme outputs can't read pitch.".into());
        }
        Ok(ExpressionGraphProgram { curves, phonemes, pitch })
    }
}

/// The outputs of one kind that have a connected value, and everything they depend on.
fn plan_for(role: GraphNodeRole, nodes: &Nodes, incoming: &Incoming) -> Result<Plan, String> {
    let mut outputs: IndexMap<String, i32> = IndexMap::new();
    for (node, _) in nodes.values().filter(|(_, kind)| kind.role == role) {
        let key = if role == GraphNodeRole::PitchOutput { PITCH_KEY } else { node.get_string("abbr").unwrap_or("") };
        if outputs.contains_key(key) {
            return Err(format!("Two outputs drive \"{key}\"."));
        }
        outputs.insert(key.to_string(), node.id);
    }
    outputs.retain(|_, id| !incoming[id].is_empty());

    let mut ordered: Vec<i32> = Vec::new();
    let mut visited: HashSet<i32> = HashSet::new();
    fn visit(id: i32, incoming: &Incoming, visited: &mut HashSet<i32>, ordered: &mut Vec<i32>) {
        if !visited.insert(id) {
            return;
        }
        for &(from, _) in incoming[&id].values() {
            visit(from, incoming, visited, ordered);
        }
        ordered.push(id);
    }
    let mut roots: Vec<i32> = outputs.values().copied().collect();
    roots.sort_unstable();
    for id in roots {
        visit(id, incoming, &mut visited, &mut ordered);
    }

    let index_of: HashMap<i32, usize> = ordered.iter().enumerate().map(|(i, &id)| (id, i)).collect();
    let mut order: Vec<CompiledNode> = ordered.iter().map(|id| CompiledNode::new(nodes[id].0, nodes[id].1)).collect();
    for (compiled, id) in order.iter_mut().zip(&ordered) {
        for (&port, &(from, output)) in &incoming[id] {
            compiled.sources[port] = Some((index_of[&from], output));
        }
    }
    let outputs = outputs.into_iter().map(|(key, id)| (key, index_of[&id])).collect();
    Ok(Plan { order, outputs })
}

fn has_cycle(ids: impl Iterator<Item = i32>, incoming: &Incoming) -> bool {
    #[derive(Clone, Copy, PartialEq)]
    enum State {
        Visiting,
        Done,
    }
    fn visit(id: i32, incoming: &Incoming, state: &mut HashMap<i32, State>) -> bool {
        match state.get(&id) {
            Some(State::Visiting) => return true,
            Some(State::Done) => return false,
            None => {}
        }
        state.insert(id, State::Visiting);
        if incoming[&id].values().any(|&(from, _)| visit(from, incoming, state)) {
            return true;
        }
        state.insert(id, State::Done);
        false
    }
    let mut state = HashMap::new();
    ids.into_iter().any(|id| visit(id, incoming, &mut state))
}

/// Whether linking `from` into `to` would close a cycle: it would if `to` already feeds `from`.
pub fn would_create_cycle(graph: &UExpressionGraph, from: i32, to: i32) -> bool {
    if from == to {
        return true;
    }
    let mut stack = vec![from];
    let mut seen = HashSet::new();
    while let Some(id) = stack.pop() {
        if id == to {
            return true;
        }
        if !seen.insert(id) {
            continue;
        }
        stack.extend(graph.links.iter().filter(|l| l.to == id).map(|l| l.from));
    }
    false
}

/// `Renderers.GetExpressionGraphSlot`: every Worldline version shares the WORLDLINE-R graphs; any other
/// renderer id, known or not, is its own slot.
pub fn expression_graph_slot(renderer: &str) -> &str {
    if renderer.starts_with("WORLDLINE") {
        "WORLDLINE-R"
    } else {
        renderer
    }
}

/// The graph a track renders with: its override, else the project's default for its renderer.
/// A graph made for another renderer is not used.
pub fn effective_graph(project: &UProject, track: &UTrack) -> Option<UExpressionGraph> {
    let renderer = track.renderer_settings.renderer.as_deref().filter(|r| !r.is_empty())?;
    let graphs = project_graphs(project);
    if graphs.is_empty() {
        return None;
    }
    let slot = expression_graph_slot(renderer);
    let id = track
        .expression_graph
        .as_deref()
        .or_else(|| project.default_expression_graphs.as_ref()?.get(slot).map(String::as_str))?;
    let graph = graphs.into_iter().find(|g| g.id == id)?;
    let made_for_slot = graph.renderer.as_deref().is_some_and(|r| expression_graph_slot(r) == slot);
    made_for_slot.then_some(graph)
}

/// Whether the track draws and loads pitch into the pitch override (PITO) instead of PITD: its graph,
/// one that runs, prefers PITO. PITD otherwise, as without a graph.
pub fn prefers_pitch_override(project: &UProject, track: &UTrack) -> bool {
    effective_graph(project, track).is_some_and(|graph| {
        graph.preferred_pitch_curve.as_deref() == Some(abbr::PITO) && ExpressionGraphProgram::compile(&graph).is_ok()
    })
}

/// Compiles the track's effective graph, or `None` when it has none or it can't run.
pub fn for_track(project: &UProject, track: &UTrack) -> Option<ExpressionGraphProgram> {
    ExpressionGraphProgram::compile(&effective_graph(project, track)?).ok()
}

/// Logs every graph in the project that can't run.
pub fn log_problems(project: &UProject) {
    for graph in project_graphs(project) {
        if let Err(error) = ExpressionGraphProgram::compile(&graph) {
            let name = graph.name.as_deref().unwrap_or(&graph.id);
            log::warn!("Expression graph \"{name}\" is ignored: {error}");
        }
    }
}
