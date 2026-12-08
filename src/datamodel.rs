//! Data model for distributed data science task definitions.
//!
//! Task definitions are shared as one folder per task, containing a
//! `TASK-DEFINITION.yaml` file and any container build folders it refers to.
//!
//! A definition is a list of tasks that run in order. Every task writes its
//! results to its own dataset, named by the task's `id`; later tasks list
//! those ids as `inputs`. Only `GatherData` and `UploadData` tasks touch the
//! network, and they do so from the herald itself. Containers run offline.

use std::collections::HashSet;
use std::path::{Component, Path};

use anyhow::{Context, bail};
use serde::{Deserialize, Serialize};

/// Name of the definition file inside a task folder.
pub const TASK_DEFINITION_FILE: &str = "TASK-DEFINITION.yaml";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutionTaskDefinition {
    /// Short name shown to users, e.g. "Patient cohort report".
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// What the task does and what comes out, for users choosing a task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    pub tasks: Vec<Task>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Task {
    GatherData(GatherDataTask),
    ExecInContainer(ExecInContainerTask),
    AgentChat(AgentChatTask),
    UploadData(UploadDataTask),
}

/// Brings data into the run, from a local data root or over the network.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GatherDataTask {
    pub id: String,
    pub source: DataSource,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum DataSource {
    /// A folder or file below the herald's local data root.
    Local(InputDataSelection),
    /// A FHIR search, following `next` links until `max_resources` are collected.
    /// Writes one `collection` Bundle named `<id>.json`.
    FhirSearch {
        /// e.g. `http://127.0.0.1:8080/fhir`
        base_url: String,
        /// e.g. `Patient?_count=50`
        query: String,
        max_resources: usize,
    },
    /// A single HTTP GET, saved as `file_name`.
    HttpGet { url: String, file_name: String },
}

/// Selects a piece of local data: `<data_root>/<data_source>/<version>/<data_path>`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputDataSelection {
    pub data_source: String,
    pub data_path: String,
    pub version: String,
}

/// Runs a container without network access. Each input dataset is mounted
/// read-only at `/data/input/<input id>`, this task's dataset at `/data/output`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecInContainerTask {
    pub id: String,
    /// OCI image reference, e.g. `registry.example.org/team/analysis:1.2.0`.
    pub oci_image: String,
    /// Folder (relative to the task folder) with a `Containerfile` to build
    /// `oci_image` from. Without it, the image is pulled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
}

/// Runs an agent in a container without network access and lets users chat
/// with it. Inputs and output are mounted as for `ExecInContainer`.
///
/// Protocol: the herald writes one JSON object per line to the container's
/// stdin, `{"type": "user", "text": "…", "author": "…"}`, and reads the same
/// from its stdout, `{"type": "agent", "text": "…"}`. Other output lines are
/// logged. The chat ends when the agent exits, or after `idle_timeout_seconds`
/// without a user message (then stdin is closed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentChatTask {
    pub id: String,
    pub oci_image: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    #[serde(default)]
    pub inputs: Vec<String>,
    #[serde(default = "default_idle_timeout")]
    pub idle_timeout_seconds: u64,
}

fn default_idle_timeout() -> u64 {
    900
}

/// Sends the files of its input datasets to an external store.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UploadDataTask {
    pub id: String,
    pub inputs: Vec<String>,
    pub target: UploadTarget,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum UploadTarget {
    /// HTTP PUT of every file to `<base_url>/<command id>/<input id>/<file>`.
    HttpPut { base_url: String },
}

/// A concrete set of input data.
// TODO: define fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InputDataSet {}

/// Describes the output data a task produces.
// TODO: define fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OutputDataDefinition {}

impl Task {
    pub fn id(&self) -> &str {
        match self {
            Task::GatherData(t) => &t.id,
            Task::ExecInContainer(t) => &t.id,
            Task::AgentChat(t) => &t.id,
            Task::UploadData(t) => &t.id,
        }
    }

    pub fn inputs(&self) -> &[String] {
        match self {
            Task::GatherData(_) => &[],
            Task::ExecInContainer(t) => &t.inputs,
            Task::AgentChat(t) => &t.inputs,
            Task::UploadData(t) => &t.inputs,
        }
    }
}

impl ExecutionTaskDefinition {
    /// Loads and validates `TASK-DEFINITION.yaml` from a task folder.
    pub fn load_from_dir(task_dir: &Path) -> anyhow::Result<Self> {
        let path = task_dir.join(TASK_DEFINITION_FILE);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        let definition: Self =
            serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
        definition
            .validate()
            .with_context(|| format!("validating {}", path.display()))?;
        Ok(definition)
    }

    /// Checks ids, that inputs refer to earlier tasks, and that paths stay
    /// inside their folders.
    pub fn validate(&self) -> anyhow::Result<()> {
        if self.tasks.is_empty() {
            bail!("no tasks defined");
        }
        let mut seen = HashSet::new();
        for task in &self.tasks {
            let id = task.id();
            if !is_safe_name(id) {
                bail!("invalid task id {id:?}");
            }
            for input in task.inputs() {
                if !seen.contains(input.as_str()) {
                    bail!("task {id:?}: input {input:?} is not an earlier task");
                }
            }
            let build = match task {
                Task::ExecInContainer(t) => t.build.as_deref(),
                Task::AgentChat(t) => t.build.as_deref(),
                _ => None,
            };
            if let Some(build) = build
                && !is_relative_inside(build)
            {
                bail!("task {id:?}: build path {build:?} must stay inside the task folder");
            }
            match task {
                Task::GatherData(GatherDataTask { source: DataSource::HttpGet { file_name, .. }, .. })
                    if !is_safe_name(file_name) =>
                {
                    bail!("task {id:?}: invalid file_name {file_name:?}");
                }
                Task::GatherData(GatherDataTask { source: DataSource::Local(sel), .. })
                    if ![&sel.data_source, &sel.version, &sel.data_path].iter().all(|p| is_relative_inside(p)) =>
                {
                    bail!("task {id:?}: local data paths must stay inside the data root");
                }
                _ => {}
            }
            if !seen.insert(id) {
                bail!("duplicate task id {id:?}");
            }
        }
        Ok(())
    }
}

/// A single path component without traversal or hidden files.
pub fn is_safe_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// A relative path that never goes up (`.` is allowed).
fn is_relative_inside(path: &str) -> bool {
    Path::new(path)
        .components()
        .all(|c| matches!(c, Component::Normal(_) | Component::CurDir))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn demo_definitions_parse_and_validate() {
        for dir in ["demo/tasks/fhir2pdf", "demo/tasks/patient-report", "demo/tasks/data-chat"] {
            ExecutionTaskDefinition::load_from_dir(Path::new(dir)).unwrap();
        }
    }

    #[test]
    fn rejects_unknown_fields_and_bad_references() {
        let bad = [
            "tasks: [{type: GatherData, id: a, source: {type: http_get, url: x, file_name: f, extra: 1}}]",
            "tasks: [{type: ExecInContainer, id: a, oci_image: x, inputs: [b]}]",
            "tasks: [{type: ExecInContainer, id: a, oci_image: x, build: ../elsewhere}]",
            "tasks: [{type: GatherData, id: a, source: {type: local, data_source: .., data_path: x, version: v}}]",
            "tasks: [{type: GatherData, id: ../a, source: {type: http_get, url: x, file_name: f}}]",
        ];
        for yaml in bad {
            let parsed = serde_yaml_ng::from_str::<ExecutionTaskDefinition>(yaml);
            assert!(parsed.is_err() || parsed.unwrap().validate().is_err(), "accepted: {yaml}");
        }
    }
}
