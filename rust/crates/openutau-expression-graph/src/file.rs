use std::path::{Path, PathBuf};

use openutau_core::format::expression_graph_yaml::ExpressionGraphYaml;
use openutau_core::format::yaml_writer;
use openutau_core::ustx::{UExpressionDescriptor, UProject};
use openutau_doc::commands::ConfigureExpressionsCommand;
use openutau_doc::DocManager;
use serde::{Deserialize, Serialize};

use crate::commands::{Draft, SetExpressionGraphsCommand};
use crate::graph::UExpressionGraph;
use crate::node_types::{parameters_of, GraphParameterKind};
use crate::program::expression_graph_slot;

#[derive(Debug, thiserror::Error)]
pub enum GraphFileError {
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("Not an expression graph file: {}", path.display())]
    Invalid { path: PathBuf },
    #[error("Expression graph file version {version} is newer than this OpenUtau supports: {}", path.display())]
    Newer { path: PathBuf, version: i32 },
}

impl GraphFileError {
    /// The string key of the message the original shows, followed by ": " and the path.
    pub fn translate_key(&self) -> Option<&'static str> {
        match self {
            GraphFileError::Io(_) => None,
            GraphFileError::Invalid { .. } => Some("expressiongraph.import.invalid"),
            GraphFileError::Newer { .. } => Some("expressiongraph.import.newer"),
        }
    }
}

/// What an import added and what it left alone.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportResult {
    pub graph_id: String,
    pub added_expressions: Vec<String>,
    /// Expressions the project already defines differently; the project's definitions were kept.
    pub conflicting_expressions: Vec<String>,
}

/// One expression graph as a standalone file, bundled with the definitions of the expressions its nodes read
/// or write, so it can be shared between projects.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(default)]
pub struct ExpressionGraphFile {
    pub format: Option<String>,
    pub version: i32,
    pub graph: Option<UExpressionGraph>,
    pub expressions: Vec<UExpressionDescriptor>,
}

#[derive(Serialize)]
struct FileYaml<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    format: Option<&'a str>,
    version: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    graph: Option<ExpressionGraphYaml<'a>>,
    expressions: &'a [UExpressionDescriptor],
}

impl ExpressionGraphFile {
    pub const FORMAT_NAME: &'static str = "openutau_expression_graph";
    pub const CURRENT_VERSION: i32 = 1;

    /// The abbreviations a graph's nodes name, in node order.
    pub fn referenced_expressions(graph: &UExpressionGraph) -> Vec<String> {
        let mut abbrs: Vec<String> = Vec::new();
        for node in &graph.nodes {
            let expression_parameters =
                parameters_of(node.kind.as_deref()).iter().filter(|p| p.kind == GraphParameterKind::Expression);
            for parameter in expression_parameters {
                match node.get_string(parameter.name) {
                    Some(abbr) if !abbr.is_empty() && !abbrs.iter().any(|a| a == abbr) => abbrs.push(abbr.to_string()),
                    _ => {}
                }
            }
        }
        abbrs
    }

    /// A graph of the project with the project's definitions of the expressions it uses.
    pub fn create(project: &UProject, graph: &UExpressionGraph) -> Self {
        ExpressionGraphFile {
            format: Some(Self::FORMAT_NAME.to_string()),
            version: Self::CURRENT_VERSION,
            graph: Some(graph.clone()),
            expressions: Self::referenced_expressions(graph)
                .iter()
                .filter_map(|abbr| project.expressions.get(abbr).cloned())
                .collect(),
        }
    }

    pub fn to_yaml(&self) -> String {
        let graph = self.graph.as_ref().map(|graph| serde_yaml::to_value(graph).expect("graphs convert to YAML values"));
        let file = FileYaml {
            format: self.format.as_deref(),
            version: self.version,
            graph: graph.as_ref().map(ExpressionGraphYaml),
            expressions: &self.expressions,
        };
        yaml_writer::to_string(&file).expect("expression graph files always serialize")
    }

    pub fn save(&self, path: &Path) -> Result<(), GraphFileError> {
        std::fs::write(path, openutau_core::util::with_platform_newlines(&self.to_yaml()).as_bytes())?;
        Ok(())
    }

    /// Reads a file, failing if it isn't an expression graph file this version can read.
    pub fn load(path: &Path) -> Result<Self, GraphFileError> {
        let bytes = std::fs::read(path)?;
        let text = String::from_utf8_lossy(bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(&bytes)).into_owned();
        let invalid = || GraphFileError::Invalid { path: path.to_path_buf() };
        let file: ExpressionGraphFile = serde_yaml::from_str(&text).map_err(|_| invalid())?;
        if file.format.as_deref() != Some(Self::FORMAT_NAME) || file.graph.is_none() {
            return Err(invalid());
        }
        if file.version > Self::CURRENT_VERSION {
            return Err(GraphFileError::Newer { path: path.to_path_buf(), version: file.version });
        }
        Ok(file)
    }

    /// Adds the graph to the project, under a new id if its id is taken, plus the expressions the project
    /// doesn't define yet, as one undoable step. An expression the project defines differently keeps the
    /// project's definition. The graph becomes its renderer's default if that renderer has none.
    pub fn import_into(&self, doc: &mut DocManager) -> ImportResult {
        let project = doc.project();
        let mut result = ImportResult::default();
        let mut added = Vec::new();
        for descriptor in self.expressions.iter().filter(|d| !d.abbr.is_empty()) {
            match project.expressions.get(&descriptor.abbr) {
                None => {
                    added.push(descriptor.clone());
                    result.added_expressions.push(descriptor.abbr.clone());
                }
                Some(existing) if !same_definition(existing, descriptor) => {
                    result.conflicting_expressions.push(descriptor.abbr.clone());
                }
                Some(_) => {}
            }
        }

        let mut draft = Draft::new(project);
        let mut imported = self.graph.clone().unwrap_or_default();
        let id_taken = draft.graphs.iter().any(|g| g.id == imported.id);
        if imported.id.is_empty() || id_taken {
            let base = if imported.id.is_empty() { imported.name.clone().unwrap_or_else(|| "graph".into()) } else { imported.id.clone() };
            imported.id = draft.new_id(&base);
        }
        if let Some(renderer) = &imported.renderer {
            draft.defaults.entry(expression_graph_slot(renderer).to_string()).or_insert_with(|| imported.id.clone());
        }
        result.graph_id = imported.id.clone();
        draft.graphs.push(imported);

        doc.start_undo_group(Some("command.expressiongraph.import"), false);
        if !added.is_empty() {
            let descriptors = doc.project().expressions.values().cloned().chain(added).collect();
            let command = ConfigureExpressionsCommand::new(doc.project(), descriptors);
            doc.execute(Box::new(command));
        }
        let command = SetExpressionGraphsCommand::new(doc.project(), draft.to_state());
        doc.execute(Box::new(command));
        doc.end_undo_group();
        result
    }
}

// Compared as saved, so every field counts, including ones added later.
fn same_definition(a: &UExpressionDescriptor, b: &UExpressionDescriptor) -> bool {
    yaml_writer::to_string(a).ok() == yaml_writer::to_string(b).ok()
}
