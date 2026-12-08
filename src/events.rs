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
    UserChatMessage(UserChatMessage),
    AgentChatMessage(AgentChatMessage),
    AgentSessionCreated(AgentSessionCreated),
    AgentSessionStarted(AgentSessionStarted),
    AgentSessionStopped(AgentSessionStopped),
    AgentSessionResumeRequested(AgentSessionResumeRequested),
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
    /// All claims of the verified access token the request was made with
    /// (the token itself is not stored). Recorded on commands.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claims: Option<serde_json::Value>,
    /// Name of the ACL rule that allowed the request.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub acl_rule: Option<String>,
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
    /// Chatting with an agent container.
    Chat,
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

/// A user's message to an agent session. It is stored first and then
/// delivered (resuming the session if it is suspended), so the log holds the
/// whole dialogue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserChatMessage {
    pub command_id: Uuid,
    /// The session it is for; without it, the command's latest session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub author: Option<RequestedBy>,
}

/// A message from the agent of an `AgentChat` task.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentChatMessage {
    pub command_id: Uuid,
    pub task_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<Uuid>,
    pub text: String,
}

/// An `AgentChat` task set up an agent session. The id of this event is the
/// session id. The session then lives on after the run has finished: its
/// container is started, suspended when idle, and resumed on demand.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionCreated {
    pub command_id: Uuid,
    pub task_id: String,
    pub spec: SessionSpec,
}

/// How to (re)start a session's container.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSpec {
    pub oci_image: String,
    /// Input datasets: name → host path, mounted read-only at `/data/input/<name>`.
    pub inputs: Vec<(String, std::path::PathBuf)>,
    /// Host folder mounted read-write at `/data/session`; the agent keeps its
    /// memory here, the herald the transcript.
    pub session_dir: std::path::PathBuf,
    pub idle_timeout_seconds: u64,
}

/// The session's container started: fresh (`resumed: false`) or on an
/// existing session folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionStarted {
    pub command_id: Uuid,
    pub session_id: Uuid,
    pub resumed: bool,
}

/// The session's container stopped; the session can be resumed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionStopped {
    pub command_id: Uuid,
    pub session_id: Uuid,
    /// e.g. "agent ended the session", "idle for 600 s", "herald restarted"
    pub reason: String,
}

/// Someone asked to resume a suspended session without sending a message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AgentSessionResumeRequested {
    pub command_id: Uuid,
    pub session_id: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub by: Option<RequestedBy>,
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
