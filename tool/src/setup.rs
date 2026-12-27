//! Installs the local transcription tool (faster-whisper) in its own Python environment.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use tokio::process::Command;

use crate::config::TranscribeConfig;
use crate::transcribe::{command_exists, find_python_with_faster_whisper};

/// faster-whisper 1.2.1 calls av.open() with an argument that PyAV 19 removed.
const PACKAGES: [&str; 2] = ["faster-whisper", "av<19"];

const TOOL_MB: usize = 400;

/// What local transcription still has to download.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Missing {
    /// The tool itself, and probably the speech model.
    Tool,
    /// Only the speech model of the chosen quality.
    Model,
}

pub fn tool_python(tools_dir: &Path) -> PathBuf {
    if cfg!(windows) {
        tools_dir.join("Scripts").join("python.exe")
    } else {
        tools_dir.join("bin").join("python")
    }
}

/// Rough download size, to tell the user before starting.
pub fn download_size_mb(missing: Missing, model: &str) -> usize {
    let model_mb = match model {
        "tiny" => 75,
        "base" => 145,
        "small" => 480,
        "medium" => 1500,
        _ => 3000,
    };
    match missing {
        Missing::Tool => TOOL_MB + model_mb,
        Missing::Model => model_mb,
    }
}

async fn run(cmd: &mut Command, doing: &str) -> Result<()> {
    let out = cmd
        .kill_on_drop(true)
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .with_context(|| format!("could not start: {doing}"))?;
    if out.status.success() {
        return Ok(());
    }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let reason = stderr
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .unwrap_or("unknown error");
    Err(anyhow!("{doing} failed: {}", reason.trim()))
}

async fn load_model(python: &Path, model: &str, only_if_present: bool) -> Result<()> {
    let script = "import sys\n\
        from faster_whisper import download_model\n\
        download_model(sys.argv[1], local_files_only=sys.argv[2] == '1')";
    let mut cmd = Command::new(python);
    cmd.args(["-c", script, model, if only_if_present { "1" } else { "0" }]);
    run(&mut cmd, "downloading the speech model").await
}

pub async fn missing(cfg: &TranscribeConfig) -> Option<Missing> {
    match find_python_with_faster_whisper(&cfg.tools_dir).await {
        Some(python) => match load_model(&python, &cfg.local_model, true).await {
            Ok(()) => None,
            Err(_) => Some(Missing::Model),
        },
        None if command_exists("whisper").await => None,
        None => Some(Missing::Tool),
    }
}

pub async fn install(cfg: &TranscribeConfig, on_step: impl Fn(&str)) -> Result<()> {
    let python = match find_python_with_faster_whisper(&cfg.tools_dir).await {
        Some(python) => python,
        None => {
            on_step("Downloading the transcription tool");
            install_tool(&cfg.tools_dir).await?;
            tool_python(&cfg.tools_dir)
        }
    };
    on_step("Downloading the speech model");
    load_model(&python, &cfg.local_model, false).await
}

async fn install_tool(dir: &Path) -> Result<()> {
    // Left over from an installation that was interrupted
    if dir.join("pyvenv.cfg").exists() {
        std::fs::remove_dir_all(dir)
            .with_context(|| format!("could not clear {}", dir.display()))?;
    }
    let python = tool_python(dir);
    let preparing = "preparing the transcription tool";
    let installing = "installing the transcription tool";

    if command_exists("uv").await {
        run(Command::new("uv").arg("venv").arg(dir), preparing).await?;
        let mut cmd = Command::new("uv");
        cmd.args(["pip", "install", "--python"]).arg(&python).args(PACKAGES);
        return run(&mut cmd, installing).await;
    }

    for system_python in ["python3", "python"] {
        let mut cmd = Command::new(system_python);
        cmd.args(["-m", "venv"]).arg(dir);
        if run(&mut cmd, preparing).await.is_ok() {
            let mut cmd = Command::new(&python);
            cmd.args(["-m", "pip", "install", "--disable-pip-version-check"])
                .args(PACKAGES);
            return run(&mut cmd, installing).await;
        }
    }
    Err(anyhow!(
        "installing it needs uv (https://docs.astral.sh/uv/) or Python with the venv module"
    ))
}
