//! Agent sessions: long-lived conversations with an agent in a container.
//!
//! A session outlives the run that created it. Its container is started on
//! demand, suspended (stopped) after `idle_timeout_seconds` without messages or
//! when the agent exits, and resumed later on the same session folder, where
//! the agent keeps its memory. This module runs one container lifetime.
//!
//! Protocol: the herald writes `{"type": "user", "text": …, "author": …}` lines
//! to the agent's stdin and reads `{"type": "agent", "text": …}` lines from its
//! stdout; other output is logged. The container has no network and sees:
//!
//! - `/data/input/<name>`  input datasets, read-only
//! - `/data/session`       the session folder, read-write
//! - `HERALDS_SESSION_ID`, `HERALDS_RESUMED` (`0`/`1`) in its environment

use std::io::Write;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{Context, bail};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender};

use crate::events::SessionSpec;

#[derive(Debug, Clone)]
pub enum SessionInput {
    Message { text: String, author: Option<String> },
    /// Start the container if it is not running; nothing else.
    Resume,
    /// No more input: close the agent's stdin.
    End,
}

#[derive(Debug, Clone)]
pub enum SessionOutput {
    Agent(String),
    Log(String),
}

/// Runs the session's container until the agent exits or the session idles
/// out. `initial` is delivered first. Returns why it stopped.
pub async fn run_once(
    spec: &SessionSpec,
    session_id: &str,
    resumed: bool,
    initial: Vec<SessionInput>,
    inbox: &mut UnboundedReceiver<SessionInput>,
    out: &UnboundedSender<SessionOutput>,
) -> anyhow::Result<String> {
    let name = format!("heralds-session-{session_id}");
    // A container left over from a herald that died mid-session.
    let _ = Command::new("podman").args(["rm", "--force", "--ignore", &name]).output().await;

    let mut cmd = Command::new("podman");
    cmd.args(["run", "--rm", "--interactive", "--network=none", "--name", &name]);
    cmd.arg("--env").arg(format!("HERALDS_SESSION_ID={session_id}"));
    cmd.arg("--env").arg(format!("HERALDS_RESUMED={}", u8::from(resumed)));
    for (input, path) in &spec.inputs {
        cmd.arg("--volume").arg(format!("{}:/data/input/{input}:ro", path.display()));
    }
    cmd.arg("--volume").arg(format!("{}:/data/session", spec.session_dir.display()));
    cmd.arg(&spec.oci_image);
    let _ = out.send(SessionOutput::Log(format!("$ {:?}", cmd.as_std())));
    cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).kill_on_drop(true);

    let mut child = cmd.spawn().context("starting podman")?;
    let mut stdin = child.stdin.take();
    let mut stdout = BufReader::new(child.stdout.take().context("no stdout")?).lines();
    let mut stderr = BufReader::new(child.stderr.take().context("no stderr")?).lines();
    let mut stderr_open = true;

    let idle = Duration::from_secs(spec.idle_timeout_seconds);
    let mut deadline = tokio::time::Instant::now() + idle;
    let mut reason = "agent ended the session".to_string();
    let mut transcript = Transcript::open(&spec.session_dir, session_id, resumed);

    for input in initial {
        deliver(input, &mut stdin, &mut transcript, &mut reason).await;
    }
    loop {
        tokio::select! {
            line = stdout.next_line() => {
                let Some(line) = line? else { break };
                match serde_json::from_str::<Value>(&line) {
                    Ok(msg) if msg["type"] == "agent" => {
                        let text = msg["text"].as_str().unwrap_or_default().to_string();
                        transcript.write("agent", &text);
                        let _ = out.send(SessionOutput::Agent(text));
                    }
                    _ => { let _ = out.send(SessionOutput::Log(line)); }
                }
            }
            line = stderr.next_line(), if stderr_open => match line {
                Ok(Some(line)) => { let _ = out.send(SessionOutput::Log(line)); }
                _ => stderr_open = false,
            },
            input = inbox.recv(), if stdin.is_some() => match input {
                Some(SessionInput::Resume) => {}
                Some(input) => {
                    deadline = tokio::time::Instant::now() + idle;
                    deliver(input, &mut stdin, &mut transcript, &mut reason).await;
                }
                None => { stdin = None; reason = "the herald stopped".into(); }
            },
            _ = tokio::time::sleep_until(deadline), if stdin.is_some() => {
                reason = format!("idle for {} s", idle.as_secs());
                stdin = None;
            }
        }
    }
    drop(stdin);
    let status = child.wait().await?;
    if !status.success() {
        bail!("agent container exited with {status}");
    }
    Ok(reason)
}

async fn deliver(
    input: SessionInput,
    stdin: &mut Option<tokio::process::ChildStdin>,
    transcript: &mut Transcript,
    reason: &mut String,
) {
    match input {
        SessionInput::Message { text, author } => {
            transcript.write(author.as_deref().unwrap_or("user"), &text);
            let mut line = serde_json::to_vec(&json!({ "type": "user", "text": text, "author": author }))
                .expect("serializing a message");
            line.push(b'\n');
            if let Some(pipe) = stdin.as_mut()
                && (pipe.write_all(&line).await.is_err() || pipe.flush().await.is_err())
            {
                *stdin = None; // the agent has exited; its stdout will end too
            }
        }
        SessionInput::End => {
            *stdin = None;
            *reason = "input ended".into();
        }
        SessionInput::Resume => {}
    }
}

/// `transcript.md` in the session folder, appended to across resumes.
struct Transcript(Option<std::fs::File>);

impl Transcript {
    fn open(dir: &std::path::Path, session_id: &str, resumed: bool) -> Self {
        let path = dir.join("transcript.md");
        let new = !path.exists();
        let file = std::fs::OpenOptions::new().create(true).append(true).open(path).ok();
        let mut t = Self(file);
        if new {
            t.raw(&format!("# Agent session {session_id}\n\n"));
        } else if resumed {
            t.raw("---\n\n*session resumed*\n\n");
        }
        t
    }

    fn write(&mut self, who: &str, text: &str) {
        self.raw(&format!("**{who}:**\n\n{text}\n\n"));
    }

    fn raw(&mut self, s: &str) {
        if let Some(f) = self.0.as_mut() {
            let _ = f.write_all(s.as_bytes());
        }
    }
}
