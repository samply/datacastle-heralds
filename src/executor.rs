//! Executes an `ExecutionTaskDefinition`: its tasks run in order, one step
//! each. Every task gets a dataset folder `<run dir>/<task id>/`; local
//! `GatherData` tasks instead point at their folder in the data root.
//!
//! Container contract for `ExecInContainer`:
//! - each input dataset is mounted read-only at `/data/input/<input id>`
//! - the task writes its results to `/data/output`
//! - the container runs without network access

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{Context, bail};
use reqwest::Url;
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncRead, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::UnboundedSender;

use crate::datamodel::{
    AgentChatTask, DataSource, ExecInContainerTask, ExecutionTaskDefinition, GatherDataTask, InputDataSelection,
    Task, UploadDataTask, UploadTarget,
};
use crate::events::{SessionSpec, Stage};

pub const CONTAINER_INPUT_DIR: &str = "/data/input";
pub const CONTAINER_OUTPUT_DIR: &str = "/data/output";

/// What the executor reports while a definition executes.
#[derive(Debug, Clone)]
pub enum Update {
    /// Now at step `step` of `total_steps`, running task `task_id`. Sent when
    /// a step starts and again when its description changes.
    Step { step: u32, total_steps: u32, task_id: String, description: String },
    /// A line of output from podman, a container, or a network transfer.
    Log { task_id: String, stage: Stage, line: String },
    /// An `AgentChat` task prepared an agent session; whoever runs the
    /// executor starts it.
    SessionCreated { task_id: String, spec: SessionSpec },
}

pub type ProgressSender = UnboundedSender<Update>;

pub struct Executor {
    /// Root directory for local data. A selection resolves to
    /// `<data_root>/<data_source>/<version>/<data_path>`.
    pub data_root: PathBuf,
    http: reqwest::Client,
}

impl Executor {
    pub fn new(data_root: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .user_agent(concat!("datacastle-heralds/", env!("CARGO_PKG_VERSION")))
            .build()
            .expect("building HTTP client");
        Self { data_root, http }
    }

    /// Runs all tasks of `definition` in order. `run_id` names this execution
    /// in upload paths. Returns the files written, as `<task id>/<file>`.
    pub async fn run(
        &self,
        run_id: &str,
        task_dir: &Path,
        definition: &ExecutionTaskDefinition,
        run_dir: &Path,
        progress: &ProgressSender,
    ) -> anyhow::Result<Vec<String>> {
        definition.validate()?;
        std::fs::create_dir_all(run_dir).with_context(|| format!("creating {}", run_dir.display()))?;
        let run_dir = run_dir.canonicalize()?;
        let total_steps = definition.tasks.len() as u32;
        // Where each task's dataset lives on the host.
        let mut datasets: HashMap<String, PathBuf> = HashMap::new();

        for (i, task) in definition.tasks.iter().enumerate() {
            let r = Reporter { progress, step: i as u32 + 1, total_steps, task_id: task.id().to_string() };
            let out_dir = run_dir.join(task.id());
            let dataset = match task {
                Task::GatherData(t) => self.gather(t, &out_dir, &r).await,
                Task::ExecInContainer(t) => self.exec_in_container(t, task_dir, &datasets, &out_dir, &r).await,
                Task::AgentChat(t) => self.setup_agent_session(t, task_dir, &datasets, &out_dir, &r).await,
                Task::UploadData(t) => self.upload(t, run_id, &datasets, &out_dir, &r).await,
            }
            .with_context(|| format!("task {:?}", task.id()))?;
            datasets.insert(task.id().to_string(), dataset);
        }

        let mut outputs = list_files(&run_dir)?
            .into_iter()
            .map(|p| p.strip_prefix(&run_dir).unwrap_or(&p).to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        outputs.sort();
        Ok(outputs)
    }

    async fn gather(&self, task: &GatherDataTask, out_dir: &Path, r: &Reporter<'_>) -> anyhow::Result<PathBuf> {
        match &task.source {
            DataSource::Local(selection) => {
                r.step(format!(
                    "Selecting local data {}/{}/{}",
                    selection.data_source, selection.version, selection.data_path
                ));
                let path = self.resolve_local(selection)?;
                r.log(Stage::Gather, format!("using {}", path.display()));
                Ok(path)
            }
            DataSource::FhirSearch { base_url, query, max_resources } => {
                r.step(format!("Searching FHIR {query} (0/{max_resources} resources)"));
                create_fresh_dir(out_dir)?;
                let base = Url::parse(base_url).context("invalid base_url")?;
                let mut url = Url::parse(&format!("{}/{}", base_url.trim_end_matches('/'), query))?;
                let mut resources: Vec<Value> = Vec::new();
                loop {
                    let bundle: Value = self
                        .http
                        .get(url.clone())
                        .header("Accept", "application/fhir+json")
                        .send()
                        .await?
                        .error_for_status()?
                        .json()
                        .await?;
                    let entries = bundle["entry"].as_array().cloned().unwrap_or_default();
                    r.log(Stage::Gather, format!("GET {url} → {} entries", entries.len()));
                    for entry in entries {
                        if resources.len() >= *max_resources {
                            break;
                        }
                        resources.push(entry);
                    }
                    r.step(format!("Searching FHIR {query} ({}/{max_resources} resources)", resources.len()));
                    let next = bundle["link"]
                        .as_array()
                        .and_then(|links| links.iter().find(|l| l["relation"] == "next"))
                        .and_then(|l| l["url"].as_str());
                    match next {
                        Some(next) if resources.len() < *max_resources => {
                            let next = Url::parse(next)?;
                            if next.origin() != base.origin() {
                                bail!("FHIR server sent a next link to another origin: {next}");
                            }
                            url = next;
                        }
                        _ => break,
                    }
                }
                let bundle = json!({
                    "resourceType": "Bundle",
                    "type": "collection",
                    "total": resources.len(),
                    "entry": resources,
                });
                let file = out_dir.join(format!("{}.json", task.id));
                std::fs::write(&file, serde_json::to_vec_pretty(&bundle)?)?;
                r.log(Stage::Gather, format!("wrote {} resources to {}.json", resources.len(), task.id));
                Ok(out_dir.to_path_buf())
            }
            DataSource::HttpGet { url, file_name } => {
                r.step(format!("Fetching {url}"));
                create_fresh_dir(out_dir)?;
                let response = self.http.get(url).send().await?.error_for_status()?;
                let status = response.status();
                let body = response.bytes().await?;
                std::fs::write(out_dir.join(file_name), &body)?;
                r.log(Stage::Gather, format!("GET {url} → {status}, {} bytes → {file_name}", body.len()));
                Ok(out_dir.to_path_buf())
            }
        }
    }

    async fn exec_in_container(
        &self,
        task: &ExecInContainerTask,
        task_dir: &Path,
        datasets: &HashMap<String, PathBuf>,
        out_dir: &Path,
        r: &Reporter<'_>,
    ) -> anyhow::Result<PathBuf> {
        if let Some(build) = &task.build {
            build_image(&task.oci_image, &task_dir.join(build), r).await?;
        }
        r.step(format!("Running container {} (no network)", task.oci_image));
        create_fresh_dir(out_dir)?;
        let cmd = podman_run(&task.oci_image, &task.inputs, datasets, out_dir, false);
        run_streaming(cmd, Stage::Run, r).await?;
        Ok(out_dir.to_path_buf())
    }

    /// Prepares an agent session: builds the image and creates the session
    /// folder. The session itself runs in the background, outside the run
    /// (see `sessions`), so this step finishes right away.
    async fn setup_agent_session(
        &self,
        task: &AgentChatTask,
        task_dir: &Path,
        datasets: &HashMap<String, PathBuf>,
        out_dir: &Path,
        r: &Reporter<'_>,
    ) -> anyhow::Result<PathBuf> {
        if let Some(build) = &task.build {
            build_image(&task.oci_image, &task_dir.join(build), r).await?;
        }
        r.step(format!("Setting up agent session with {}", task.oci_image));
        create_fresh_dir(out_dir)?;
        let spec = SessionSpec {
            oci_image: task.oci_image.clone(),
            inputs: task.inputs.iter().map(|i| (i.clone(), datasets[i].clone())).collect(),
            session_dir: out_dir.to_path_buf(),
            idle_timeout_seconds: task.idle_timeout_seconds,
        };
        r.log(Stage::Chat, format!("session folder {}", out_dir.display()));
        let _ = r.progress.send(Update::SessionCreated { task_id: r.task_id.clone(), spec });
        Ok(out_dir.to_path_buf())
    }

    async fn upload(
        &self,
        task: &UploadDataTask,
        run_id: &str,
        datasets: &HashMap<String, PathBuf>,
        out_dir: &Path,
        r: &Reporter<'_>,
    ) -> anyhow::Result<PathBuf> {
        let UploadTarget::HttpPut { base_url } = &task.target;
        create_fresh_dir(out_dir)?;
        let mut files = Vec::new();
        for input in &task.inputs {
            let root = &datasets[input];
            for path in list_files(root)? {
                let rel = path.strip_prefix(root)?.to_string_lossy().replace('\\', "/");
                files.push((path, format!("{input}/{rel}")));
            }
        }

        let mut receipt = Vec::new();
        for (i, (path, rel)) in files.iter().enumerate() {
            r.step(format!("Uploading {rel} ({}/{})", i + 1, files.len()));
            let url = format!("{}/{run_id}/{rel}", base_url.trim_end_matches('/'));
            let body = tokio::fs::read(path).await?;
            let bytes = body.len();
            let status = self.http.put(&url).body(body).send().await?.error_for_status()?.status();
            r.log(Stage::Upload, format!("PUT {url} → {status}, {bytes} bytes"));
            receipt.push(json!({ "file": rel, "url": url, "bytes": bytes, "status": status.as_u16() }));
        }
        std::fs::write(out_dir.join("uploads.json"), serde_json::to_vec_pretty(&receipt)?)?;
        Ok(out_dir.to_path_buf())
    }

    fn resolve_local(&self, selection: &InputDataSelection) -> anyhow::Result<PathBuf> {
        let path = self
            .data_root
            .join(&selection.data_source)
            .join(&selection.version)
            .join(&selection.data_path);
        let path = path
            .canonicalize()
            .with_context(|| format!("{} not found", path.display()))?;
        let root = self.data_root.canonicalize()?;
        if !path.starts_with(&root) {
            bail!("local data resolves outside the data root");
        }
        Ok(path)
    }
}

/// Sends progress for one step.
struct Reporter<'a> {
    progress: &'a ProgressSender,
    step: u32,
    total_steps: u32,
    task_id: String,
}

impl Reporter<'_> {
    fn step(&self, description: String) {
        let _ = self.progress.send(Update::Step {
            step: self.step,
            total_steps: self.total_steps,
            task_id: self.task_id.clone(),
            description,
        });
    }

    fn log(&self, stage: Stage, line: String) {
        let _ = self.progress.send(Update::Log { task_id: self.task_id.clone(), stage, line });
    }
}

fn create_fresh_dir(dir: &Path) -> anyhow::Result<()> {
    if dir.exists() {
        std::fs::remove_dir_all(dir).with_context(|| format!("clearing {}", dir.display()))?;
    }
    std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))
}

/// All regular files below `dir`, recursively.
fn list_files(dir: &Path) -> anyhow::Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    if dir.is_file() {
        files.push(dir.to_path_buf());
        return Ok(files);
    }
    for entry in std::fs::read_dir(dir)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files.extend(list_files(&entry.path())?);
        } else if kind.is_file() {
            files.push(entry.path());
        }
    }
    Ok(files)
}

async fn build_image(tag: &str, context: &Path, r: &Reporter<'_>) -> anyhow::Result<()> {
    r.step(format!("Building container image {tag}"));
    let mut cmd = Command::new("podman");
    cmd.args(["build", "--tag", tag, "--file"])
        .arg(context.join("Containerfile"))
        .arg(context);
    run_streaming(cmd, Stage::Build, r).await
}

/// `podman run` without network, with input datasets read-only and the
/// task's own dataset as output.
fn podman_run(
    image: &str,
    inputs: &[String],
    datasets: &HashMap<String, PathBuf>,
    out_dir: &Path,
    interactive: bool,
) -> Command {
    let mut cmd = Command::new("podman");
    cmd.args(["run", "--rm", "--network=none"]);
    if interactive {
        cmd.arg("--interactive");
    }
    for input in inputs {
        cmd.arg("--volume")
            .arg(format!("{}:{CONTAINER_INPUT_DIR}/{input}:ro", datasets[input].display()));
    }
    cmd.arg("--volume")
        .arg(format!("{}:{CONTAINER_OUTPUT_DIR}", out_dir.display()));
    cmd.arg(image);
    cmd
}

/// Runs a command, sending the command line and each line of its stdout and
/// stderr as log updates.
async fn run_streaming(mut cmd: Command, stage: Stage, r: &Reporter<'_>) -> anyhow::Result<()> {
    r.log(stage, format!("$ {:?}", cmd.as_std()));
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = cmd.spawn().context("starting podman")?;
    let stdout = forward_lines(child.stdout.take(), stage, r.task_id.clone(), r.progress.clone());
    let stderr = forward_lines(child.stderr.take(), stage, r.task_id.clone(), r.progress.clone());
    let status = child.wait().await?;
    let _ = tokio::join!(stdout, stderr);
    if !status.success() {
        bail!("podman {} exited with {status}", if stage == Stage::Build { "build" } else { "run" });
    }
    Ok(())
}

fn forward_lines(
    pipe: Option<impl AsyncRead + Unpin + Send + 'static>,
    stage: Stage,
    task_id: String,
    progress: ProgressSender,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let Some(pipe) = pipe else { return };
        let mut lines = BufReader::new(pipe).lines();
        while let Ok(Some(line)) = lines.next_line().await {
            let _ = progress.send(Update::Log { task_id: task_id.clone(), stage, line });
        }
    })
}
