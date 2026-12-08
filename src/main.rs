mod datamodel;
mod executor;

use std::path::PathBuf;

use anyhow::bail;

use datamodel::TaskDefinition;
use executor::PodmanExecutor;

const USAGE: &str = "usage: datacastle-heralds run <task-dir> --data-root <dir> --output <dir>";

fn main() -> anyhow::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (task_dir, data_root, output) = match args.as_slice() {
        [cmd, task_dir, rest @ ..] if cmd == "run" => {
            let mut data_root = None;
            let mut output = None;
            let mut it = rest.iter();
            while let Some(flag) = it.next() {
                let value = it.next().map(PathBuf::from);
                match flag.as_str() {
                    "--data-root" => data_root = value,
                    "--output" => output = value,
                    _ => bail!("unknown argument {flag}\n{USAGE}"),
                }
            }
            match (data_root, output) {
                (Some(d), Some(o)) => (PathBuf::from(task_dir), d, o),
                _ => bail!(USAGE),
            }
        }
        _ => bail!(USAGE),
    };

    let task = TaskDefinition::load_from_dir(&task_dir)?;
    PodmanExecutor { data_root }.run_task(&task_dir, &task, &output)?;
    eprintln!("done, output in {}", output.display());
    Ok(())
}
