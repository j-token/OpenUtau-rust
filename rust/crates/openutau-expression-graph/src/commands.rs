use indexmap::IndexMap;
use openutau_core::ustx::{abbr, UProject, ValidateOptions};
use openutau_doc::{DocManager, UCommand};

use crate::graph::{graphs_to_value, project_graphs, UExpressionGraph, UGraphLink, UGraphNode};
use crate::node_types::{node_type, parameters_of};
use crate::program::would_create_cycle;
use crate::types::*;

/// A copy of everything about expression graphs a project stores: the library, the default graph of each
/// renderer and each track's override. Never changed once captured.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ExpressionGraphState {
    pub graphs: Vec<UExpressionGraph>,
    pub defaults: IndexMap<String, String>,
    pub track_overrides: Vec<Option<String>>,
}

impl ExpressionGraphState {
    pub fn capture(project: &UProject) -> Self {
        ExpressionGraphState {
            graphs: project_graphs(project),
            defaults: project.default_expression_graphs.clone().unwrap_or_default(),
            track_overrides: project.tracks.iter().map(|t| t.expression_graph.clone()).collect(),
        }
    }

    /// Puts copies into the project; an empty library is stored as none.
    pub fn apply_to(&self, project: &mut UProject) {
        project.expression_graphs = (!self.graphs.is_empty()).then(|| graphs_to_value(&self.graphs));
        project.default_expression_graphs = (!self.defaults.is_empty()).then(|| self.defaults.clone());
        for (track, graph) in project.tracks.iter_mut().zip(&self.track_overrides) {
            track.expression_graph = graph.clone();
        }
    }

    /// Whether the two differ only in where nodes sit on the canvas, which doesn't change any render.
    /// Compares what would be saved, as the original compares serialized text.
    pub fn same_except_layout(&self, other: &ExpressionGraphState) -> bool {
        self.graphs.len() == other.graphs.len()
            && self.graphs.iter().zip(&other.graphs).all(|(a, b)| same_graph_content(a, b))
            && self.defaults.iter().eq(other.defaults.iter())
            && self.track_overrides == other.track_overrides
    }
}

fn saved_parameters(node: &UGraphNode) -> Vec<(&String, &String)> {
    node.parameters.iter().filter(|(key, _)| !UGraphNode::is_reserved_key(key)).collect()
}

fn same_graph_content(a: &UExpressionGraph, b: &UExpressionGraph) -> bool {
    let same_node = |x: &UGraphNode, y: &UGraphNode| {
        x.id == y.id
            && x.kind.as_deref().unwrap_or("") == y.kind.as_deref().unwrap_or("")
            && saved_parameters(x) == saved_parameters(y)
    };
    a.id == b.id
        && a.name == b.name
        && a.renderer == b.renderer
        && a.preferred_pitch_curve == b.preferred_pitch_curve
        && a.links == b.links
        && a.nodes.len() == b.nodes.len()
        && a.nodes.iter().zip(&b.nodes).all(|(x, y)| same_node(x, y))
}

/// Replaces the project's expression graphs with a new state, undoably. Every graph edit goes through it:
/// the editor builds the new state from a copy and executes this.
pub struct SetExpressionGraphsCommand {
    before: ExpressionGraphState,
    after: ExpressionGraphState,
    layout_only: bool,
}

impl SetExpressionGraphsCommand {
    pub fn new(project: &UProject, after: ExpressionGraphState) -> Self {
        let before = ExpressionGraphState::capture(project);
        let layout_only = before.same_except_layout(&after);
        SetExpressionGraphsCommand { before, after, layout_only }
    }

    /// Moving nodes doesn't change any render: the original's `ImpactSet.None`; otherwise every render
    /// is affected (`ImpactSet.All`).
    pub fn is_layout_only(&self) -> bool {
        self.layout_only
    }
}

impl UCommand for SetExpressionGraphsCommand {
    fn execute(&mut self, project: &mut UProject) {
        self.after.apply_to(project);
    }

    fn unexecute(&mut self, project: &mut UProject) {
        self.before.apply_to(project);
    }

    fn validate_options(&self) -> ValidateOptions {
        ValidateOptions { skip_timing: true, skip_phonemizer: true, skip_phoneme: true, ..Default::default() }
    }

    fn description(&self) -> String {
        "Edit expression graphs".into()
    }
}

/// A mutable copy of the project's graphs, defaults and overrides.
#[derive(Clone, Debug)]
pub struct Draft {
    pub graphs: Vec<UExpressionGraph>,
    pub defaults: IndexMap<String, String>,
    pub track_overrides: Vec<Option<String>>,
}

impl Draft {
    pub fn new(project: &UProject) -> Self {
        let state = ExpressionGraphState::capture(project);
        Draft { graphs: state.graphs, defaults: state.defaults, track_overrides: state.track_overrides }
    }

    pub fn find(&mut self, id: &str) -> Option<&mut UExpressionGraph> {
        self.graphs.iter_mut().find(|g| g.id == id)
    }

    pub fn to_state(&self) -> ExpressionGraphState {
        ExpressionGraphState {
            graphs: self.graphs.clone(),
            defaults: self.defaults.clone(),
            track_overrides: self.track_overrides.clone(),
        }
    }

    /// An id not used by any graph, based on a name.
    pub fn new_id(&self, name: &str) -> String {
        let lowered: String = name.chars().flat_map(char::to_lowercase).collect();
        let replaced: String = lowered.chars().map(|c| if c.is_alphanumeric() { c } else { '_' }).collect();
        let base = match replaced.trim_matches('_') {
            "" => "graph",
            trimmed => trimmed,
        };
        let mut id = base.to_string();
        let mut i = 2;
        while self.graphs.iter().any(|g| g.id == id) {
            id = format!("{base}_{i}");
            i += 1;
        }
        id
    }

    /// Removes a graph and every reference to it.
    pub fn remove(&mut self, id: &str) {
        self.graphs.retain(|g| g.id != id);
        self.defaults.retain(|_, graph| graph != id);
        for graph in self.track_overrides.iter_mut().filter(|g| g.as_deref() == Some(id)) {
            *graph = None;
        }
    }
}

/// Applies an edit to a copy of the project's graphs and executes it as one undoable step.
pub fn apply_edit(doc: &mut DocManager, edit: impl FnOnce(&mut Draft)) {
    let mut draft = Draft::new(doc.project());
    edit(&mut draft);
    let command = SetExpressionGraphsCommand::new(doc.project(), draft.to_state());
    doc.start_undo_group(Some("command.expressiongraph.edit"), false);
    doc.execute(Box::new(command));
    doc.end_undo_group();
}

/// Links an output into a node's input port, replacing any link already into that port.
/// Returns false, changing nothing, if the link would close a cycle or a port doesn't exist.
pub fn try_link(graph: &mut UExpressionGraph, from: i32, to: i32, port: &str, from_port: Option<&str>) -> bool {
    let node_kind = |id: i32| graph.nodes.iter().find(|n| n.id == id).and_then(|n| node_type(n.kind.as_deref()));
    let (Some(target), Some(source)) = (node_kind(to), node_kind(from)) else {
        return false;
    };
    if !target.ports.contains(&port) || source.output_index(from_port).is_none() || would_create_cycle(graph, from, to) {
        return false;
    }
    graph.links.retain(|l| !(l.to == to && l.to_port.as_deref() == Some(port)));
    // The only output of a node needs no name.
    let from_port = (source.outputs.len() > 1).then(|| from_port.unwrap_or(source.outputs[0]).to_string());
    graph.links.push(UGraphLink { from, from_port, to, to_port: Some(port.to_string()) });
    true
}

/// Removes a node and its links.
pub fn remove_node(graph: &mut UExpressionGraph, id: i32) {
    graph.nodes.retain(|n| n.id != id);
    graph.links.retain(|l| l.from != id && l.to != id);
}

/// A copy of some nodes and the links among them, to paste with `paste_nodes`.
pub fn copy_nodes(graph: &UExpressionGraph, ids: &[i32]) -> UExpressionGraph {
    UExpressionGraph {
        renderer: graph.renderer.clone(),
        nodes: graph.nodes.iter().filter(|n| ids.contains(&n.id)).cloned().collect(),
        links: graph.links.iter().filter(|l| ids.contains(&l.from) && ids.contains(&l.to)).cloned().collect(),
        ..Default::default()
    }
}

fn next_node_id(graph: &UExpressionGraph) -> i32 {
    graph.nodes.iter().map(|n| n.id).max().map_or(1, |max| max + 1)
}

/// Adds copied nodes under new ids, moved by (dx, dy), with the links among them. Returns the new ids.
pub fn paste_nodes(graph: &mut UExpressionGraph, copied: &UExpressionGraph, dx: f32, dy: f32) -> Vec<i32> {
    let mut next = next_node_id(graph);
    let mut ids: IndexMap<i32, i32> = IndexMap::new();
    for node in &copied.nodes {
        let mut copy = node.clone();
        copy.id = next;
        ids.insert(node.id, next);
        next += 1;
        copy.x += dx;
        copy.y += dy;
        graph.nodes.push(copy);
    }
    for link in &copied.links {
        if let (Some(&from), Some(&to)) = (ids.get(&link.from), ids.get(&link.to)) {
            graph.links.push(UGraphLink { from, to, ..link.clone() });
        }
    }
    ids.into_values().collect()
}

/// A new graph for a renderer, drawing and loading pitch into the pitch override (PITO), which replaces the
/// pitch wherever it has a value. Underneath it: for a renderer that renders pitch (`renders_pitch`, the
/// renderer's `SupportsRenderPitch`, false when it can't be created), the rendered pitch (RPIT) where stored,
/// else the notes, plus PITD; for any other, today's pitch: pitch bends, vibrato, MOD+ and PITD added up.
pub fn create_default(id: &str, name: &str, renderer: &str, renders_pitch: bool) -> UExpressionGraph {
    let mut graph = UExpressionGraph {
        id: id.to_string(),
        name: Some(name.to_string()),
        renderer: Some(renderer.to_string()),
        preferred_pitch_curve: Some(abbr::PITO.to_string()),
        ..Default::default()
    };
    fn pitch(graph: &mut UExpressionGraph, source: &str, x: f32, y: f32) -> i32 {
        let node = add_node(graph, PITCH_INPUT, x, y);
        node.set("source", source);
        node.id
    }
    fn curve(graph: &mut UExpressionGraph, kind: &str, abbr: &str, x: f32, y: f32) -> i32 {
        let node = add_node(graph, kind, x, y);
        node.set("abbr", abbr);
        node.id
    }
    fn add(graph: &mut UExpressionGraph, a: i32, b: i32, x: f32, y: f32) -> i32 {
        let id = add_node(graph, ADD, x, y).id;
        try_link(graph, a, id, "a", None);
        try_link(graph, b, id, "b", None);
        id
    }
    let underneath = if renders_pitch {
        let notes = pitch(&mut graph, "notes", 20.0, 40.0);
        let rendered = curve(&mut graph, MASKED_CURVE_INPUT, abbr::RPIT, 160.0, 40.0);
        try_link(&mut graph, notes, rendered, "fallback", None);
        let pitd = curve(&mut graph, CURVE_INPUT, abbr::PITD, 160.0, 160.0);
        add(&mut graph, rendered, pitd, 390.0, 100.0)
    } else {
        let bend = pitch(&mut graph, "pitch_bend", 20.0, 20.0);
        let vibrato = pitch(&mut graph, "vibrato", 20.0, 110.0);
        let sum = add(&mut graph, bend, vibrato, 160.0, 60.0);
        let mod_plus = pitch(&mut graph, "mod_plus", 20.0, 200.0);
        let sum = add(&mut graph, sum, mod_plus, 270.0, 130.0);
        let pitd = curve(&mut graph, CURVE_INPUT, abbr::PITD, 20.0, 290.0);
        add(&mut graph, sum, pitd, 380.0, 200.0)
    };
    let overrides = curve(&mut graph, MASKED_CURVE_INPUT, abbr::PITO, 500.0, 100.0);
    try_link(&mut graph, underneath, overrides, "fallback", None);
    let output = add_node(&mut graph, PITCH_OUTPUT, 740.0, 100.0).id;
    try_link(&mut graph, overrides, output, VALUE, Some(VALUE));
    graph
}

/// Adds a node of a type with its parameters' defaults, returning it.
pub fn add_node<'g>(graph: &'g mut UExpressionGraph, kind: &str, x: f32, y: f32) -> &'g mut UGraphNode {
    let mut node = UGraphNode { id: next_node_id(graph), kind: Some(kind.to_string()), x, y, ..Default::default() };
    for parameter in parameters_of(Some(kind)) {
        if let Some(default) = parameter.default {
            node.set(parameter.name, default);
        }
    }
    graph.nodes.push(node);
    graph.nodes.last_mut().unwrap()
}
