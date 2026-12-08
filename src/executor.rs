//! Runs task definitions as podman containers.
//!
//! Container contract:
//! - each input selection is mounted read-only at `/data/input/<name>`
//! - the task writes its results to `/data/output`
//! - the container runs without network access

use std::path::{Path, PathBuf};
use std::process::Command;

use anyhow::{Context, bail};

use crate::datamodel::{InputDataSelection, TaskDefinition};

pub const CONTAINER_INPUT_DIR: &str = "/data/input";
pub const CONTAINER_OUTPUT_DIR: &str = "/data/output";

pub struct PodmanExecutor {
    /// Root directory for the `local` data source. A selection resolves to
    /// `<data_root>/<data_source>/<version>/<data_path>`.
    pub data_root: PathBuf,
}

impl PodmanExecutor {
    /// Builds the task image if the task folder has a `Containerfile`,
    /// then runs it with inputs and output mounted.
    pub fn run_task(&self, task_dir: &Path, task: &TaskDefinition, output_dir: &Path) -> anyhow::Result<()> {
        if task_dir.join("Containerfile").is_file() {
            self.build_image(task_dir, &task.oci_image)?;
        }

        std::fs::create_dir_all(output_dir)
            .with_context(|| format!("creating output dir {}", output_dir.display()))?;
        let output_dir = output_dir.canonicalize()?;

        let mut cmd = Command::new("podman");
        cmd.args(["run", "--rm", "--network=none"]);
        for selection in &task.input_data_selections {
            let host_path = self.resolve_input(selection)?;
            cmd.arg("--volume").arg(format!(
                "{}:{CONTAINER_INPUT_DIR}/{}:ro",
                host_path.display(),
                selection.name
            ));
        }
        cmd.arg("--volume")
            .arg(format!("{}:{CONTAINER_OUTPUT_DIR}", output_dir.display()));
        cmd.arg(&task.oci_image);

        run(cmd)
    }

    fn build_image(&self, task_dir: &Path, tag: &str) -> anyhow::Result<()> {
        let mut cmd = Command::new("podman");
        cmd.args(["build", "--tag", tag, "--file"])
            .arg(task_dir.join("Containerfile"))
            .arg(task_dir);
        run(cmd)
    }

    fn resolve_input(&self, selection: &InputDataSelection) -> anyhow::Result<PathBuf> {
        if selection.name.is_empty() || selection.name.contains(['/', ':']) || selection.name.starts_with('.') {
            bail!("invalid input name {:?}", selection.name);
        }
        let path = self
            .data_root
            .join(&selection.data_source)
            .join(&selection.version)
            .join(&selection.data_path);
        let path = path
            .canonicalize()
            .with_context(|| format!("input {:?}: {} not found", selection.name, path.display()))?;
        let root = self.data_root.canonicalize()?;
        if !path.starts_with(&root) {
            bail!("input {:?} resolves outside the data root", selection.name);
        }
        Ok(path)
    }
}

fn run(mut cmd: Command) -> anyhow::Result<()> {
    eprintln!("+ {cmd:?}");
    let status = cmd.status().with_context(|| "starting podman")?;
    if !status.success() {
        bail!("podman exited with {status}");
    }
    Ok(())
}
