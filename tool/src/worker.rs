//! Runs faster-whisper in a process that keeps the speech model loaded.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex as StdMutex;

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, Lines};
use tokio::process::{Child, ChildStdin, ChildStdout, Command};
use tokio::sync::Mutex;

use crate::config::TranscribeConfig;
use crate::setup;
use crate::transcribe::find_python_with_faster_whisper;

const SCRIPT: &str = include_str!("whisper_worker.py");

/// Shared by all the files of an export. Starts with the first one.
#[derive(Default)]
pub struct Worker {
    running: Mutex<Option<Process>>,
    device: StdMutex<Option<Device>>,
    python: Mutex<Option<PathBuf>>,
}

struct Process {
    // Ends the process when dropped
    _child: Child,
    input: ChildStdin,
    output: Lines<BufReader<ChildStdout>>,
    model: String,
}

/// What the speech model runs on.
#[derive(Clone, Debug)]
pub struct Device {
    pub graphics_card: bool,
    /// Why not on the graphics card, when there is one.
    pub problem: Option<String>,
}

#[derive(Deserialize)]
struct Answer {
    device: Option<String>,
    problem: Option<String>,
    text: Option<String>,
    language: Option<String>,
    error: Option<String>,
}

pub struct Spoken {
    pub text: String,
    pub language: Option<String>,
}

impl std::fmt::Debug for Worker {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Worker")
    }
}

impl Worker {
    /// None until a file needs the speech model: most may have a transcript already.
    pub fn device(&self) -> Option<Device> {
        self.device.lock().unwrap().clone()
    }

    /// The Python that has the tool. Looking for it takes a second, so it is remembered.
    pub async fn python(&self, cfg: &TranscribeConfig) -> Option<PathBuf> {
        let mut known = self.python.lock().await;
        if known.is_none() {
            *known = find_python_with_faster_whisper(&cfg.tools_dir).await;
        }
        known.clone()
    }

    /// None when the file has no audio.
    pub async fn transcribe(
        &self,
        python: &Path,
        cfg: &TranscribeConfig,
        file: &Path,
    ) -> Result<Option<Spoken>> {
        let mut slot = self.running.lock().await;
        // Taken out while it works: if this is cancelled halfway, the process ends with it
        // and does not leave an answer that the next file would take for its own
        let mut process = match slot.take() {
            Some(process) if process.model == cfg.local_model => process,
            _ => {
                let (process, device) = Process::start(python, cfg).await?;
                *self.device.lock().unwrap() = Some(device);
                process
            }
        };
        let request = serde_json::json!({ "path": file, "language": cfg.language });
        process.input.write_all(format!("{request}\n").as_bytes()).await?;
        process.input.flush().await?;
        let answer = process.answer().await?;
        *slot = Some(process);
        if let Some(error) = answer.error {
            bail!("{error}");
        }
        Ok(answer.text.map(|text| Spoken { text, language: answer.language }))
    }

    /// Frees the memory of the model.
    pub async fn stop(&self) {
        self.running.lock().await.take();
        self.python.lock().await.take();
        self.device.lock().unwrap().take();
    }
}

impl Process {
    async fn start(python: &Path, cfg: &TranscribeConfig) -> Result<(Self, Device)> {
        // As a file: it starts itself again to try the graphics card
        std::fs::create_dir_all(&cfg.tools_dir)?;
        let script = cfg.tools_dir.join("worker.py");
        std::fs::write(&script, SCRIPT)?;
        let mut child = Command::new(python)
            .arg(&script)
            .arg(setup::model_argument(cfg))
            .envs(setup::library_path(&cfg.tools_dir))
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .context("could not start the transcription tool")?;
        let input = child.stdin.take().expect("piped");
        let output = BufReader::new(child.stdout.take().expect("piped")).lines();
        let mut process =
            Self { _child: child, input, output, model: cfg.local_model.clone() };
        let ready = process.answer().await?;
        match ready.error {
            Some(error) => Err(anyhow!("the speech model did not load: {error}")),
            None => {
                let graphics_card = ready.device.as_deref() == Some("cuda");
                Ok((process, Device { graphics_card, problem: ready.problem }))
            }
        }
    }

    async fn answer(&mut self) -> Result<Answer> {
        // Libraries can print lines of their own
        while let Some(line) = self.output.next_line().await? {
            if let Ok(answer) = serde_json::from_str(&line) {
                return Ok(answer);
            }
        }
        Err(anyhow!("the transcription tool stopped unexpectedly"))
    }
}
