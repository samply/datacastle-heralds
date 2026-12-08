//! Follows the event store and reacts to it:
//!
//! - executes every `ExecutionTaskCommand` that has no `TaskResult` yet,
//!   appending `TaskProgress`, `TaskOutputLog` and `TaskResult` events;
//! - runs agent sessions (`AgentSessionCreated`): starts their container,
//!   delivers `UserChatMessage`s, appends `AgentChatMessage`s, suspends them
//!   when idle and resumes them on the next message or resume request.
//!
//! On startup it first reads the whole log, so finished work is not redone,
//! messages that arrived while a session was suspended are delivered, and
//! sessions that were running when the herald stopped are marked stopped.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use uuid::Uuid;

use crate::events::{
    AgentChatMessage, AgentSessionCreated, AgentSessionStarted, AgentSessionStopped, Event, ExecutionTaskCommand,
    SessionSpec, Stage, TaskOutputLog, TaskProgress, TaskResult, TaskStatus,
};
use crate::executor::{Executor, Update};
use crate::sessions::{self, SessionInput, SessionOutput};
use crate::store::EventStore;

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const BATCH: u64 = 500;

pub struct Worker {
    pub store: EventStore,
    pub executor: Arc<Executor>,
    pub tasks_dir: PathBuf,
    pub output_root: PathBuf,
}

/// What reading the log so far says about a session (before going live).
struct SessionRecord {
    created: AgentSessionCreated,
    started_once: bool,
    running: bool,
    /// Input that arrived while it was not running: not delivered yet.
    pending: Vec<SessionInput>,
}

impl Worker {
    pub async fn run(self) {
        let this = Arc::new(self);
        let mut cursor: Option<Uuid> = None;
        // Commands seen without a result, and commands already handled.
        let mut pending: HashMap<Uuid, ExecutionTaskCommand> = HashMap::new();
        let mut handled: HashSet<Uuid> = HashSet::new();
        // For ETAs: task name per command, and the last successful duration per task.
        let mut task_of: HashMap<Uuid, String> = HashMap::new();
        let mut last_duration_ms: HashMap<String, u64> = HashMap::new();
        // Sessions: while catching up, records; once live, running session tasks.
        let mut live = false;
        let mut records: HashMap<Uuid, SessionRecord> = HashMap::new();
        let mut sessions: HashMap<Uuid, UnboundedSender<SessionInput>> = HashMap::new();
        let mut latest_session: HashMap<Uuid, Uuid> = HashMap::new();
        // Chat input for commands whose session does not exist yet.
        let mut early: HashMap<Uuid, Vec<SessionInput>> = HashMap::new();

        loop {
            let batch = match this.store.list_after(cursor, BATCH).await {
                Ok(batch) => batch,
                Err(e) => {
                    eprintln!("worker: reading events failed: {e:#}");
                    tokio::time::sleep(POLL_INTERVAL).await;
                    continue;
                }
            };
            let caught_up = (batch.len() as u64) < BATCH;
            for stored in batch {
                cursor = Some(stored.id);
                let event = match serde_json::from_value::<Event>(stored.event) {
                    Ok(event) => event,
                    Err(e) => {
                        eprintln!("worker: skipping event {}: {e}", stored.id);
                        continue;
                    }
                };
                match event {
                    Event::ExecutionTaskCommand(cmd) => {
                        task_of.insert(stored.id, cmd.task_name.clone());
                        if !handled.contains(&stored.id) {
                            pending.insert(stored.id, cmd);
                        }
                    }
                    Event::TaskResult(result) => {
                        pending.remove(&result.command_id);
                        handled.insert(result.command_id);
                        if !latest_session.contains_key(&result.command_id) {
                            early.remove(&result.command_id); // no session will come
                        }
                        if result.status == TaskStatus::Succeeded
                            && let Some(task) = task_of.get(&result.command_id)
                            && let (Some(start), Some(end)) = (unix_ms(result.command_id), unix_ms(stored.id))
                        {
                            last_duration_ms.insert(task.clone(), end.saturating_sub(start));
                        }
                    }
                    Event::AgentSessionCreated(created) => {
                        let sid = stored.id;
                        latest_session.insert(created.command_id, sid);
                        let waiting = early.remove(&created.command_id).unwrap_or_default();
                        if live {
                            let tx = spawn_session(this.store.clone(), sid, created, waiting, true, false);
                            sessions.insert(sid, tx);
                        } else {
                            records.insert(
                                sid,
                                SessionRecord { created, started_once: false, running: false, pending: waiting },
                            );
                        }
                    }
                    Event::AgentSessionStarted(started) if !live => {
                        if let Some(rec) = records.get_mut(&started.session_id) {
                            rec.started_once = true;
                            rec.running = true;
                            rec.pending.clear(); // delivered when it started
                        }
                    }
                    Event::AgentSessionStopped(stopped) if !live => {
                        if let Some(rec) = records.get_mut(&stopped.session_id) {
                            rec.running = false;
                        }
                    }
                    Event::UserChatMessage(msg) => {
                        let input = SessionInput::Message { text: msg.text, author: msg.author.map(|a| a.username) };
                        let sid = msg.session_id.or_else(|| latest_session.get(&msg.command_id).copied());
                        route(input, msg.command_id, sid, live, &sessions, &mut records, &mut early);
                    }
                    Event::AgentSessionResumeRequested(req) => {
                        route(SessionInput::Resume, req.command_id, Some(req.session_id), live, &sessions, &mut records, &mut early);
                    }
                    _ => {}
                }
            }
            if caught_up {
                if !live {
                    // Going live: sessions that were running when the herald
                    // stopped are stopped now; those with undelivered input resume.
                    live = true;
                    for (sid, rec) in records.drain() {
                        if rec.running {
                            // Its container may still be running without us.
                            let _ = tokio::process::Command::new("podman")
                                .args(["rm", "--force", "--ignore", &format!("heralds-session-{sid}")])
                                .output()
                                .await;
                            append(&this.store, &Event::AgentSessionStopped(AgentSessionStopped {
                                command_id: rec.created.command_id,
                                session_id: sid,
                                reason: "herald restarted".into(),
                            }))
                            .await;
                        }
                        let start = !rec.started_once || !rec.pending.is_empty();
                        let tx = spawn_session(this.store.clone(), sid, rec.created, rec.pending, start, rec.started_once);
                        sessions.insert(sid, tx);
                    }
                }
                // Only start work once we have read up to the end of the log, so
                // commands that already have a result further on are not re-run.
                for (id, cmd) in pending.drain() {
                    handled.insert(id);
                    let expected = last_duration_ms.get(&cmd.task_name).copied();
                    tokio::spawn(Arc::clone(&this).execute(id, cmd, expected));
                }
                tokio::time::sleep(POLL_INTERVAL).await;
            }
        }
    }

    async fn execute(self: Arc<Self>, command_id: Uuid, cmd: ExecutionTaskCommand, expected_ms: Option<u64>) {
        let (tx, mut rx) = unbounded_channel();
        let store = self.store.clone();
        let forwarder = tokio::spawn(async move {
            while let Some(update) = rx.recv().await {
                let event = match update {
                    Update::Step { step, total_steps, task_id, description } => {
                        let eta_seconds = eta_seconds(command_id, expected_ms);
                        Event::TaskProgress(TaskProgress {
                            command_id,
                            task_id,
                            step,
                            total_steps,
                            description,
                            eta_seconds,
                        })
                    }
                    Update::Log { task_id, stage, line } => {
                        Event::TaskOutputLog(TaskOutputLog { command_id, task_id, stage, line })
                    }
                    Update::SessionCreated { task_id, spec } => {
                        Event::AgentSessionCreated(AgentSessionCreated { command_id, task_id, spec })
                    }
                };
                append(&store, &event).await;
            }
        });

        let task_dir = self.tasks_dir.join(&cmd.task_name);
        let output_dir = self.output_root.join(command_id.to_string());
        let outcome = self
            .executor
            .run(&command_id.to_string(), &task_dir, &cmd.definition, &output_dir, &tx)
            .await;
        drop(tx);
        let _ = forwarder.await;

        let result = match outcome {
            Ok(outputs) => TaskResult { command_id, status: TaskStatus::Succeeded, outputs, error: None },
            Err(e) => TaskResult {
                command_id,
                status: TaskStatus::Failed,
                outputs: vec![],
                error: Some(format!("{e:#}")),
            },
        };
        append(&self.store, &Event::TaskResult(result)).await;
    }
}

/// Sends chat input to its session, or keeps it until the session exists or
/// (while catching up) until we know whether it was delivered.
fn route(
    input: SessionInput,
    command_id: Uuid,
    session_id: Option<Uuid>,
    live: bool,
    sessions: &HashMap<Uuid, UnboundedSender<SessionInput>>,
    records: &mut HashMap<Uuid, SessionRecord>,
    early: &mut HashMap<Uuid, Vec<SessionInput>>,
) {
    match session_id {
        Some(sid) if live => {
            if let Some(tx) = sessions.get(&sid) {
                let _ = tx.send(input);
            }
        }
        Some(sid) => {
            if let Some(rec) = records.get_mut(&sid)
                && !rec.running
            {
                rec.pending.push(input);
            }
            // While it was running, the message was delivered then.
        }
        None => early.entry(command_id).or_default().push(input),
    }
}

/// Starts the background task that owns a session for as long as the herald
/// runs: it starts the container when there is input (or `start`), and after
/// the container stops, waits for the next input to resume it.
fn spawn_session(
    store: EventStore,
    session_id: Uuid,
    created: AgentSessionCreated,
    pending: Vec<SessionInput>,
    start: bool,
    resumed: bool,
) -> UnboundedSender<SessionInput> {
    let (tx, rx) = unbounded_channel();
    tokio::spawn(session_task(store, session_id, created, rx, pending, start, resumed));
    tx
}

async fn session_task(
    store: EventStore,
    session_id: Uuid,
    created: AgentSessionCreated,
    mut inbox: UnboundedReceiver<SessionInput>,
    mut pending: Vec<SessionInput>,
    mut start: bool,
    mut resumed: bool,
) {
    let AgentSessionCreated { command_id, task_id, spec } = created;
    loop {
        if !start {
            match inbox.recv().await {
                Some(input) => pending.push(input),
                None => return,
            }
        }
        while let Ok(input) = inbox.try_recv() {
            pending.push(input);
        }
        append(&store, &Event::AgentSessionStarted(AgentSessionStarted { command_id, session_id, resumed })).await;
        let reason = run_container(&store, session_id, command_id, &task_id, &spec, resumed, &mut pending, &mut inbox).await;
        append(&store, &Event::AgentSessionStopped(AgentSessionStopped { command_id, session_id, reason: reason.clone() }))
            .await;
        resumed = true;
        // Input that came in while the container was shutting down resumes it.
        while let Ok(input) = inbox.try_recv() {
            pending.push(input);
        }
        start = pending.iter().any(|i| !matches!(i, SessionInput::End));
        if start && reason.starts_with("error") {
            tokio::time::sleep(Duration::from_secs(2)).await; // no tight restart loop
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn run_container(
    store: &EventStore,
    session_id: Uuid,
    command_id: Uuid,
    task_id: &str,
    spec: &SessionSpec,
    resumed: bool,
    pending: &mut Vec<SessionInput>,
    inbox: &mut UnboundedReceiver<SessionInput>,
) -> String {
    let (out_tx, mut out_rx) = unbounded_channel();
    let forward_store = store.clone();
    let task = task_id.to_string();
    let forwarder = tokio::spawn(async move {
        while let Some(output) = out_rx.recv().await {
            let event = match output {
                SessionOutput::Agent(text) => Event::AgentChatMessage(AgentChatMessage {
                    command_id,
                    task_id: task.clone(),
                    session_id: Some(session_id),
                    text,
                }),
                SessionOutput::Log(line) => Event::TaskOutputLog(TaskOutputLog {
                    command_id,
                    task_id: task.clone(),
                    stage: Stage::Chat,
                    line,
                }),
            };
            append(&forward_store, &event).await;
        }
    });
    let initial = std::mem::take(pending);
    let outcome = sessions::run_once(spec, &session_id.to_string(), resumed, initial, inbox, &out_tx).await;
    drop(out_tx);
    let _ = forwarder.await;
    match outcome {
        Ok(reason) => reason,
        Err(e) => format!("error: {e:#}"),
    }
}

async fn append(store: &EventStore, event: &Event) {
    if let Err(e) = store.append(event).await {
        eprintln!("worker: appending event failed: {e:#}");
    }
}

/// Milliseconds since the Unix epoch encoded in a UUIDv7.
fn unix_ms(id: Uuid) -> Option<u64> {
    let (secs, nanos) = id.get_timestamp()?.to_unix();
    Some(secs * 1000 + u64::from(nanos) / 1_000_000)
}

/// Seconds left if this run takes as long as the last successful one; `None`
/// without history or once that time has passed.
fn eta_seconds(command_id: Uuid, expected_ms: Option<u64>) -> Option<u64> {
    let start = unix_ms(command_id)?;
    let now = u64::try_from(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_millis()).ok()?;
    let remaining = (start + expected_ms?).checked_sub(now)?;
    Some(remaining.div_ceil(1000))
}
