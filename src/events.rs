//! Event types stored in the event store.
//!
//! Every event is stored as JSON with a `type` field naming its variant, e.g.
//! `{"type": "TaskOutputLog", "command_id": "…", "task_id": "report", "stage": "run", "line": "…"}`.

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::datamodel::ExecutionTaskDefinition;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum Event {
    ExecutionTaskCommand(ExecutionTaskCommand),
    TaskProgress(TaskProgress),
    TaskOutputLog(TaskOutputLog),
    TaskResult(TaskResult),
}

/// Request to execute a task. The id of this event identifies the execution;
/// all `TaskProgress`, `TaskOutputLog` and `TaskResult` events refer back to it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExecutionTaskCommand {
    /// Name of the task folder.
    pub task_name: String,
    /// Snapshot of the task's definition at the time the command was issued.
    pub definition: ExecutionTaskDefinition,
    /// Who issued the command (absent when authentication is off).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requested_by: Option<RequestedBy>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RequestedBy {
    /// The token's `sub` claim.
    pub subject: String,
    pub username: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Stage {
    /// Fetching data for a `GatherData` task.
    Gather,
    /// Building a container image.
    Build,
    /// Running a container.
    Run,
    /// Sending data for an `UploadData` task.
    Upload,
}

/// The execution moved on to a new step (one step per task in the
/// definition), or reports progress within the current step.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskProgress {
    pub command_id: Uuid,
    /// Id of the task in the definition that this step runs.
    pub task_id: String,
    /// Current step, counting from 1.
    pub step: u32,
    pub total_steps: u32,
    /// What is happening now, e.g. "Building container image".
    pub description: String,
    /// Estimated seconds until the task finishes, based on the last successful
    /// execution of the same task. Absent when there is no estimate.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eta_seconds: Option<u64>,
}

/// One line of output from podman or the task's container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskOutputLog {
    pub command_id: Uuid,
    pub task_id: String,
    pub stage: Stage,
    pub line: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum TaskStatus {
    Succeeded,
    Failed,
}

/// Final outcome of an execution. Exactly one per command.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskResult {
    pub command_id: Uuid,
    pub status: TaskStatus,
    /// Files written by the tasks, as `<task id>/<file>`.
    pub outputs: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}
