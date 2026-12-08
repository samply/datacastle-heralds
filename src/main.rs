mod auth;
mod datamodel;
mod events;
mod executor;
mod server;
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
                while let Some(update) = rx.recv().await {
                    match update {
                        executor::Update::Step { step, total_steps, task_id, description } => {
                            eprintln!("[{step}/{total_steps}] {task_id}: {description}")
                        }
                        executor::Update::Log { line, .. } => eprintln!("      {line}"),
                    }
                }
            });
            let run_id = uuid::Uuid::now_v7().to_string();
            let outcome = Executor::new(data_root).run(&run_id, &task_dir, &task, &output, &tx).await;
            drop(tx);
            printer.await?;
            let outputs = outcome?;
            eprintln!("done, {} file(s) in {}", outputs.len(), output.display());
        }
    }
    Ok(())
}
