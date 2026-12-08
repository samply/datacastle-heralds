mod auth;
mod datamodel;
mod events;
mod executor;
mod server;
mod sessions;
mod store;
mod worker;

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Context;
use clap::{Parser, Subcommand};

use datamodel::ExecutionTaskDefinition;
use executor::Executor;

#[derive(Parser)]
#[command(version, about = "Event-sourced execution of data science tasks")]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the web server and the task worker against the event store.
    Serve {
        #[arg(long, env = "DATABASE_URL")]
        database_url: String,
        #[arg(long, default_value = "127.0.0.1:3000")]
        bind: String,
        /// Folder containing one subfolder per task.
        #[arg(long, default_value = "demo/tasks")]
        tasks: PathBuf,
        #[arg(long, default_value = "demo/data")]
        data_root: PathBuf,
        /// Each execution writes to `<output>/<command id>/`.
        #[arg(long, default_value = "demo/output")]
        output: PathBuf,
        /// ACL file; enables token authentication. Without it, everything is open.
        #[arg(long, env = "HERALDS_ACL")]
        acl: Option<PathBuf>,
    },
    /// Run one task definition directly, without the event store.
    Run {
        task_dir: PathBuf,
        #[arg(long)]
        data_root: PathBuf,
        #[arg(long)]
        output: PathBuf,
    },
}

/// Runs an agent session in the foreground: one message per line from stdin.
async fn chat_in_terminal(spec: &events::SessionSpec, session_id: uuid::Uuid) -> anyhow::Result<()> {
    eprintln!("\nagent session {session_id}: type a message per line, end with \"bye\" or Ctrl-D\n");
    let (in_tx, mut in_rx) = tokio::sync::mpsc::unbounded_channel();
    std::thread::spawn(move || {
        for line in std::io::stdin().lines() {
            let Ok(text) = line else { break };
            if !text.trim().is_empty() {
                let _ = in_tx.send(sessions::SessionInput::Message { text, author: None });
            }
        }
        let _ = in_tx.send(sessions::SessionInput::End);
    });
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel();
    let printer = tokio::spawn(async move {
        while let Some(out) = out_rx.recv().await {
            match out {
                sessions::SessionOutput::Agent(text) => {
                    eprintln!("agent ›\n{}\n", text.lines().map(|l| format!("  {l}")).collect::<Vec<_>>().join("\n"))
                }
                sessions::SessionOutput::Log(line) => eprintln!("      {line}"),
            }
        }
    });
    let resumed = spec.session_dir.join("history.jsonl").exists();
    let reason = sessions::run_once(spec, &session_id.to_string(), resumed, vec![], &mut in_rx, &out_tx).await?;
    drop(out_tx);
    printer.await?;
    eprintln!("session stopped: {reason}");
    Ok(())
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Cmd::Serve { database_url, bind, tasks, data_root, output, acl } => {
            let auth = match &acl {
                Some(path) => Some(auth::Auth::load(path)?),
                None => {
                    eprintln!("warning: no --acl given, the API is open to anyone who can reach it");
                    None
                }
            };
            let store = store::EventStore::connect(&database_url)
                .await
                .context("connecting to the event store")?;
            let worker = worker::Worker {
                store: store.clone(),
                executor: Arc::new(Executor::new(data_root)),
                tasks_dir: tasks.clone(),
                output_root: output.clone(),
            };
            tokio::spawn(worker.run());

            let app = server::router(Arc::new(server::AppState { store, tasks_dir: tasks, output_root: output, auth }));
            let listener = tokio::net::TcpListener::bind(&bind).await?;
            eprintln!("listening on http://{bind}");
            axum::serve(listener, app).await?;
        }
        Cmd::Run { task_dir, data_root, output } => {
            let task = ExecutionTaskDefinition::load_from_dir(&task_dir)?;
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
            let printer = tokio::spawn(async move {
                let mut sessions = Vec::new();
                while let Some(update) = rx.recv().await {
                    match update {
                        executor::Update::Step { step, total_steps, task_id, description } => {
                            eprintln!("[{step}/{total_steps}] {task_id}: {description}")
                        }
                        executor::Update::Log { line, .. } => eprintln!("      {line}"),
                        executor::Update::SessionCreated { spec, .. } => sessions.push(spec),
                    }
                }
                sessions
            });
            let run_id = uuid::Uuid::now_v7();
            let outcome = Executor::new(data_root).run(&run_id.to_string(), &task_dir, &task, &output, &tx).await;
            drop(tx);
            let sessions = printer.await?;
            let outputs = outcome?;
            eprintln!("done, {} file(s) in {}", outputs.len(), output.display());
            for spec in sessions {
                chat_in_terminal(&spec, run_id).await?;
            }
        }
    }
    Ok(())
}
