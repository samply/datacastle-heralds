//! Data model for distributed data science task definitions.

/// A task to run: which data goes in, and which container image processes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TaskDefinition {
    pub input_data_selections: Vec<InputDataSelection>,
    /// OCI image reference, e.g. `registry.example.org/team/analysis:1.2.0`.
    pub oci_image: String,
}

/// Selects a piece of input data for a task.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputDataSelection {
    pub name: String,
    pub data_source: String,
    pub data_path: String,
    pub version: String,
}

/// A concrete set of input data.
// TODO: define fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct InputDataSet {}

/// Describes the output data a task produces.
// TODO: define fields.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OutputDataDefinition {}
