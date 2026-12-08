//! Data model for distributed data science task definitions.
//!
//! Task definitions are shared as one folder per task, containing a
//! `TASK-DEFINITION.yaml` file (and optionally a `Containerfile`).

use std::path::Path;

use anyhow::Context;
use serde::{Deserialize, Serialize};

/// Name of the definition file inside a task folder.
pub const TASK_DEFINITION_FILE: &str = "TASK-DEFINITION.yaml";

/// A task to run: which data goes in, and which container image processes it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskDefinition {
    pub input_data_selections: Vec<InputDataSelection>,
    /// OCI image reference, e.g. `registry.example.org/team/analysis:1.2.0`.
    pub oci_image: String,
}

impl TaskDefinition {
    /// Loads `TASK-DEFINITION.yaml` from a task folder.
    pub fn load_from_dir(task_dir: &Path) -> anyhow::Result<Self> {
        let path = task_dir.join(TASK_DEFINITION_FILE);
        let text = std::fs::read_to_string(&path)
            .with_context(|| format!("reading {}", path.display()))?;
        serde_yaml_ng::from_str(&text).with_context(|| format!("parsing {}", path.display()))
    }
}

/// Selects a piece of input data for a task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputDataSelection {
    /// Name under which the data is made available to the task
    /// (mounted at `/data/input/<name>` in the container).
    pub name: String,
    pub data_source: String,
    pub data_path: String,
    pub version: String,
}

/// A concrete set of input data.
// TODO: define fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct InputDataSet {}

/// Describes the output data a task produces.
// TODO: define fields.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct OutputDataDefinition {}
