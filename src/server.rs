//! HTTP API and event viewer.
//!
//! - `GET  /`                                  event viewer (HTML)
//! - `GET  /api/me`                            who is calling and what they may do
//! - `GET  /api/tasks`                         available task definitions
//! - `POST /api/commands/execute-task`         `{"task_name": "…"}` → appends an `ExecutionTaskCommand`
//! - `POST /api/commands/{command_id}/chat`     `{"text": "…", "session_id": …}` → appends a `UserChatMessage`
//! - `POST /api/commands/{command_id}/sessions/{session_id}/resume` → appends an `AgentSessionResumeRequested`
//! - `GET  /api/events?after=<id>&limit=<n>`   events in append order
//! - `GET  /api/outputs/{command_id}/{task_id}/{file}`   download an output file
//!
//! With an ACL configured, every `/api` request needs a valid access token and
//! each handler checks its action against the ACL (see `auth`).

use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Path, Query, Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::middleware::{self, Next};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::auth::{Auth, Principal, Resource};
use crate::datamodel::{ExecutionTaskDefinition, TASK_DEFINITION_FILE, is_safe_name};
use crate::events::{AgentSessionResumeRequested, Event, ExecutionTaskCommand, RequestedBy, UserChatMessage};
use crate::store::EventStore;

pub struct AppState {
    pub store: EventStore,
    pub tasks_dir: PathBuf,
    pub output_root: PathBuf,
    /// `None` means no authentication: everything is allowed.
    pub auth: Option<Arc<Auth>>,
}

type Caller = Option<Extension<Principal>>;

pub fn router(state: Arc<AppState>) -> Router {
    let api = Router::new()
        .route("/me", get(me))
        .route("/tasks", get(list_tasks))
        .route("/commands/execute-task", post(execute_task))
        .route("/commands/{command_id}/chat", post(send_chat_message))
        .route("/commands/{command_id}/sessions/{session_id}/resume", post(resume_session))
        .route("/events", get(list_events))
        .route("/outputs/{command_id}/{task_id}/{file}", get(get_output))
        .layer(middleware::from_fn_with_state(state.clone(), authenticate));
    Router::new()
        .route("/", get(|| async { Html(include_str!("ui/index.html")) }))
        .nest("/api", api)
        .with_state(state)
}

/// Verifies the caller's access token, if authentication is enabled.
async fn authenticate(State(state): State<Arc<AppState>>, mut req: Request, next: Next) -> Response {
    if let Some(auth) = &state.auth {
        let Some(token) = bearer_token(req.headers()) else {
            return AppError(StatusCode::UNAUTHORIZED, "not logged in".into()).into_response();
        };
        match auth.verify(&token).await {
            Ok(principal) => {
                req.extensions_mut().insert(principal);
            }
            Err(e) => {
                eprintln!("auth: rejected token: {e:#}");
                return AppError(StatusCode::UNAUTHORIZED, "invalid token".into()).into_response();
            }
        }
    }
    next.run(req).await
}

/// oauth2-proxy forwards the session's access token in
/// `X-Forwarded-Access-Token`; API clients send `Authorization: Bearer`.
fn bearer_token(headers: &HeaderMap) -> Option<String> {
    if let Some(v) = headers.get("x-forwarded-access-token").and_then(|v| v.to_str().ok()) {
        return Some(v.to_string());
    }
    let v = headers.get(header::AUTHORIZATION)?.to_str().ok()?;
    v.strip_prefix("Bearer ").map(str::to_string)
}

impl AppState {
    /// Checks `action` on `resource` for the caller against the ACL and
    /// returns the name of the rule that allowed it (`None` without ACL).
    fn authorize(&self, caller: &Caller, action: &str, resource: Resource) -> Result<Option<String>, AppError> {
        let Some(auth) = &self.auth else { return Ok(None) };
        let Some(Extension(principal)) = caller else {
            return Err(AppError(StatusCode::UNAUTHORIZED, "not logged in".into()));
        };
        let target = [resource.task, resource.dataset].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>();
        match auth.allowing_rule(principal, action, &resource) {
            Some(rule) => {
                if action == "tasks:execute" {
                    eprintln!("acl: {} {action} {target:?} allowed by {rule:?}", principal.username());
                }
                Ok(Some(rule.to_string()))
            }
            None => {
                eprintln!("acl: {} {action} {target:?} denied", principal.username());
                Err(AppError(
                    StatusCode::FORBIDDEN,
                    format!("no ACL rule allows {action} {}", target.join(" ")).trim_end().to_string(),
                ))
            }
        }
    }

    fn task_names(&self) -> anyhow::Result<Vec<String>> {
        let mut names = Vec::new();
        for entry in std::fs::read_dir(&self.tasks_dir)? {
            let path = entry?.path();
            if path.join(TASK_DEFINITION_FILE).is_file() {
                names.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned());
            }
        }
        names.sort();
        Ok(names)
    }
}

#[derive(Serialize)]
struct Me {
    auth_enabled: bool,
    username: Option<String>,
    name: Option<String>,
    logout_url: Option<String>,
    /// Realm roles and groups from the token, for display.
    roles: Vec<String>,
    groups: Vec<String>,
    can_read_tasks: bool,
    can_read_events: bool,
    /// Tasks this caller may execute.
    can_execute: Vec<String>,
}

async fn me(State(state): State<Arc<AppState>>, caller: Caller) -> Result<Json<Me>, AppError> {
    let allowed =
        |action: &str, task: &str| state.authorize(&caller, action, Resource { task, ..Default::default() }).is_ok();
    let mut can_execute = Vec::new();
    for task in state.task_names()? {
        if allowed("tasks:execute", task.as_str()) {
            can_execute.push(task);
        }
    }
    let claims = caller.as_ref().map(|Extension(p)| &p.claims);
    Ok(Json(Me {
        auth_enabled: state.auth.is_some(),
        username: caller.as_ref().map(|Extension(p)| p.username().to_string()),
        name: claims.and_then(|c| c["name"].as_str()).map(str::to_string),
        logout_url: state.auth.as_ref().and_then(|a| a.logout_url.clone()),
        roles: strings(claims.map(|c| &c["realm_access"]["roles"])),
        groups: strings(claims.map(|c| &c["groups"])),
        can_read_tasks: allowed("tasks:read", ""),
        can_read_events: allowed("events:read", ""),
        can_execute,
    }))
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default()
}

#[derive(Serialize)]
struct TaskInfo {
    name: String,
    definition: ExecutionTaskDefinition,
}

async fn list_tasks(State(state): State<Arc<AppState>>, caller: Caller) -> Result<Json<Vec<TaskInfo>>, AppError> {
    state.authorize(&caller, "tasks:read", Resource::default())?;
    let mut tasks = Vec::new();
    for name in state.task_names()? {
        let definition = ExecutionTaskDefinition::load_from_dir(&state.tasks_dir.join(&name))?;
        tasks.push(TaskInfo { name, definition });
    }
    Ok(Json(tasks))
}

#[derive(Deserialize)]
struct ExecuteTaskRequest {
    task_name: String,
}

#[derive(Serialize)]
struct ExecuteTaskResponse {
    command_id: Uuid,
}

async fn execute_task(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Json(req): Json<ExecuteTaskRequest>,
) -> Result<(StatusCode, Json<ExecuteTaskResponse>), AppError> {
    if !is_safe_name(&req.task_name) {
        return Err(AppError::bad_request("invalid task name"));
    }
    let acl_rule =
        state.authorize(&caller, "tasks:execute", Resource { task: &req.task_name, ..Default::default() })?;
    let task_dir = state.tasks_dir.join(&req.task_name);
    if !task_dir.join(TASK_DEFINITION_FILE).is_file() {
        return Err(AppError::not_found("no such task"));
    }
    let definition = ExecutionTaskDefinition::load_from_dir(&task_dir)?;
    let requested_by = requested_by(&caller).map(|r| RequestedBy {
        claims: caller.as_ref().map(|Extension(p)| p.claims.clone()),
        acl_rule,
        ..r
    });
    let event = Event::ExecutionTaskCommand(ExecutionTaskCommand { task_name: req.task_name, definition, requested_by });
    let command_id = state.store.append(&event).await?;
    Ok((StatusCode::ACCEPTED, Json(ExecuteTaskResponse { command_id })))
}

fn requested_by(caller: &Caller) -> Option<RequestedBy> {
    caller.as_ref().map(|Extension(p)| RequestedBy {
        subject: p.subject().to_string(),
        username: p.username().to_string(),
        claims: None,
        acl_rule: None,
    })
}

/// The command event an execution started from.
async fn load_command(state: &AppState, command_id: Uuid) -> Result<ExecutionTaskCommand, AppError> {
    let stored = state.store.get(command_id).await?;
    match stored.map(|s| serde_json::from_value::<Event>(s.event)) {
        Some(Ok(Event::ExecutionTaskCommand(cmd))) => Ok(cmd),
        _ => Err(AppError::not_found("no such execution")),
    }
}

#[derive(Deserialize)]
struct ChatRequest {
    text: String,
    #[serde(default)]
    session_id: Option<Uuid>,
}

async fn send_chat_message(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path(command_id): Path<Uuid>,
    Json(req): Json<ChatRequest>,
) -> Result<StatusCode, AppError> {
    let text = req.text.trim();
    if text.is_empty() || text.len() > 4000 {
        return Err(AppError::bad_request("message must be 1–4000 characters"));
    }
    let cmd = load_command(&state, command_id).await?;
    let by = cmd.requested_by.as_ref().map(|r| r.subject.as_str()).unwrap_or("");
    state.authorize(&caller, "chat:write", Resource { task: &cmd.task_name, requested_by: by, ..Default::default() })?;
    let event = Event::UserChatMessage(UserChatMessage {
        command_id,
        session_id: req.session_id,
        text: text.to_string(),
        author: requested_by(&caller),
    });
    state.store.append(&event).await?;
    Ok(StatusCode::ACCEPTED)
}

/// Restarts a suspended agent session on its session folder.
async fn resume_session(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path((command_id, session_id)): Path<(Uuid, Uuid)>,
) -> Result<StatusCode, AppError> {
    let cmd = load_command(&state, command_id).await?;
    match state.store.get(session_id).await?.map(|s| serde_json::from_value::<Event>(s.event)) {
        Some(Ok(Event::AgentSessionCreated(c))) if c.command_id == command_id => {}
        _ => return Err(AppError::not_found("no such session")),
    }
    let by = cmd.requested_by.as_ref().map(|r| r.subject.as_str()).unwrap_or("");
    state.authorize(&caller, "chat:write", Resource { task: &cmd.task_name, requested_by: by, ..Default::default() })?;
    let event = Event::AgentSessionResumeRequested(AgentSessionResumeRequested {
        command_id,
        session_id,
        by: requested_by(&caller),
    });
    state.store.append(&event).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
struct EventsQuery {
    after: Option<Uuid>,
    limit: Option<u64>,
}

#[derive(Serialize)]
struct EventEnvelope {
    id: Uuid,
    /// Append time, taken from the UUIDv7 id.
    unix_ms: Option<u64>,
    event: Value,
}

async fn list_events(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Query(q): Query<EventsQuery>,
) -> Result<Json<Vec<EventEnvelope>>, AppError> {
    state.authorize(&caller, "events:read", Resource::default())?;
    let limit = q.limit.unwrap_or(1000).min(5000);
    let events = state.store.list_after(q.after, limit).await?;
    Ok(Json(
        events
            .into_iter()
            .map(|e| EventEnvelope {
                id: e.id,
                unix_ms: e.id.get_timestamp().map(|t| {
                    let (secs, nanos) = t.to_unix();
                    secs * 1000 + u64::from(nanos) / 1_000_000
                }),
                event: e.event,
            })
            .collect(),
    ))
}

async fn get_output(
    State(state): State<Arc<AppState>>,
    caller: Caller,
    Path((command_id, task_id, file)): Path<(Uuid, String, String)>,
) -> Result<Response, AppError> {
    if !is_safe_name(&task_id) || !is_safe_name(&file) {
        return Err(AppError::bad_request("invalid path"));
    }
    let cmd = load_command(&state, command_id).await?;
    let by = cmd.requested_by.as_ref().map(|r| r.subject.as_str()).unwrap_or("");
    state.authorize(
        &caller,
        "outputs:read",
        Resource { task: &cmd.task_name, dataset: &task_id, requested_by: by },
    )?;
    let path = state.output_root.join(command_id.to_string()).join(&task_id).join(&file);
    let bytes = tokio::fs::read(&path).await.map_err(|_| AppError::not_found("no such output"))?;
    let content_type = match path.extension().and_then(|e| e.to_str()) {
        Some("pdf") => "application/pdf",
        Some("json") => "application/json",
        Some("txt" | "csv" | "log") => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    };
    Ok(([(header::CONTENT_TYPE, content_type)], bytes).into_response())
}

struct AppError(StatusCode, String);

impl AppError {
    fn bad_request(msg: &str) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    fn not_found(msg: &str) -> Self {
        Self(StatusCode::NOT_FOUND, msg.into())
    }
}

impl<E: Into<anyhow::Error>> From<E> for AppError {
    fn from(e: E) -> Self {
        let e = e.into();
        eprintln!("server error: {e:#}");
        Self(StatusCode::INTERNAL_SERVER_ERROR, "internal error".into())
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}
