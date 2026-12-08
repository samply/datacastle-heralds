//! Follows the event store and executes every `ExecutionTaskCommand` that has
//! no `TaskResult` yet, appending `TaskProgress`, `TaskOutputLog` and
//! `TaskResult` events.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use uuid::Uuid;

use crate::events::{Event, ExecutionTaskCommand, TaskOutputLog, TaskProgress, TaskResult, TaskStatus};
use crate::executor::{Executor, Update};
use crate::store::EventStore;

const POLL_INTERVAL: Duration = Duration::from_millis(500);
const BATCH: u64 = 500;

pub struct Worker {
    pub store: EventStore,
    pub executor: Arc<Executor>,
    pub tasks_dir: PathBuf,
    pub output_root: PathBuf,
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
                match serde_json::from_value::<Event>(stored.event) {
                    Ok(Event::ExecutionTaskCommand(cmd)) => {
                        task_of.insert(stored.id, cmd.task_name.clone());
                        if !handled.contains(&stored.id) {
                            pending.insert(stored.id, cmd);
                        }
                    }
                    Ok(Event::TaskResult(result)) => {
                        pending.remove(&result.command_id);
                        handled.insert(result.command_id);
                        if result.status == TaskStatus::Succeeded
                            && let Some(task) = task_of.get(&result.command_id)
                            && let (Some(start), Some(end)) = (unix_ms(result.command_id), unix_ms(stored.id))
                        {
                            last_duration_ms.insert(task.clone(), end.saturating_sub(start));
                        }
                    }
                    Ok(_) => {}
                    Err(e) => eprintln!("worker: skipping event {}: {e}", stored.id),
                }
            }
            // Only start work once we have read up to the end of the log, so
            // commands that already have a result further on are not re-run.
            if caught_up {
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
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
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
                };
                if let Err(e) = store.append(&event).await {
                    eprintln!("worker: appending event failed: {e:#}");
                }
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
        if let Err(e) = self.store.append(&Event::TaskResult(result)).await {
            eprintln!("worker: appending result for {command_id} failed: {e:#}");
        }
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
