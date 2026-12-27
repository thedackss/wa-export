//! Installs the local transcription tool (faster-whisper) inside the data folder, without
//! needing anything on the computer. Everything can be deleted by deleting that folder.

use std::ffi::OsString;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail, ensure};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::config::TranscribeConfig;
use crate::lang::tr;
use crate::transcribe::{command_exists, find_python_with_faster_whisper};

/// uv installs Python and the packages. The hash is the one GitHub publishes for the file.
const UV: Option<(&str, &str)> = if cfg!(all(windows, target_arch = "x86_64")) {
    Some((
        "https://github.com/astral-sh/uv/releases/download/0.14.0/uv-x86_64-pc-windows-msvc.zip",
        "4599e5fcab7f4eb1c1524c2ead0a95f825971b5d32015cdc22477193b4b7e27f",
    ))
} else if cfg!(all(target_os = "linux", target_arch = "x86_64")) {
    Some((
        "https://github.com/astral-sh/uv/releases/download/0.14.0/uv-x86_64-unknown-linux-gnu.tar.gz",
        "5ef099434875a9c9178db4c6d058b829f9b0619aaf9258ee38dec848acc216b9",
    ))
} else {
    None
};

/// faster-whisper 1.2.1 calls av.open() with an argument that PyAV 19 removed.
const PACKAGES: [&str; 2] = ["faster-whisper==1.2.1", "av<19"];
const GPU_PACKAGES: [&str; 2] = ["nvidia-cublas-cu12", "nvidia-cudnn-cu12==9.*"];
const PACKAGES_FROM: &str = "https://pypi.org/project/faster-whisper";
const GPU_PACKAGES_FROM: &str = "https://pypi.org/project/nvidia-cudnn-cu12";

// Space on disk, which is what can be measured while uv works
const TOOL_MB: u64 = 530;
const GPU_MB: u64 = 1900;

const MB: u64 = 1_000_000;

/// What local transcription still has to download.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Missing {
    /// The tool itself, and probably the speech model.
    Tool {
        /// There is an NVIDIA graphics card, which needs its own libraries.
        gpu: bool,
        /// The speech model is not here yet either.
        model: bool,
    },
    /// Only the speech model of the chosen quality.
    Model,
}

/// How a download goes, for whoever shows it.
#[derive(Debug, Clone, Default)]
pub struct Download {
    pub label: String,
    pub source: String,
    pub done_mb: u64,
    /// Approximate for the tool. 0 when unknown.
    pub total_mb: u64,
}

pub fn tool_python(tools_dir: &Path) -> PathBuf {
    let env = tools_dir.join("env");
    if cfg!(windows) { env.join("Scripts").join("python.exe") } else { env.join("bin").join("python") }
}

/// The environment has the full path of its Python written in it, so it stops working when
/// the folder is moved. Writes the new one, if the Python came along.
pub fn repair_if_moved(tools_dir: &Path) -> Option<()> {
    let config = tools_dir.join("env").join("pyvenv.cfg");
    let text = fs::read_to_string(&config).ok()?;
    let old = text.lines().find_map(|line| line.strip_prefix("home")?.trim().strip_prefix('='))?.trim();
    if Path::new(old).is_dir() {
        return None;
    }
    // From the old path, only what is inside our own folder: cpython-3.12.../bin
    let parts: Vec<&str> = old.split(['/', '\\']).collect();
    let first = parts.iter().position(|part| part.starts_with("cpython-"))?;
    let pythons = std::path::absolute(tools_dir).ok()?.join("python");
    let inside = |version: &Path| parts[first + 1..].iter().fold(version.to_path_buf(), |p, part| p.join(part));
    let same = inside(&pythons.join(parts[first]));
    let new = if same.is_dir() {
        same
    } else {
        // It can be a shortcut to the exact version that did not survive the move
        let name = parts[first].splitn(3, '-').nth(1)?;
        fs::read_dir(&pythons)
            .ok()?
            .flatten()
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(&format!("cpython-{name}")))
            .map(|entry| inside(&entry.path()))
            .find(|path| path.is_dir())?
    };
    fs::write(&config, text.replace(old, new.to_str()?)).ok()?;

    #[cfg(unix)]
    for entry in fs::read_dir(tools_dir.join("env").join("bin")).ok()?.flatten() {
        let link = entry.path();
        if let Ok(target) = fs::read_link(&link)
            && target.is_absolute()
            && !target.exists()
            && let Some(name) = target.file_name()
        {
            fs::remove_file(&link).ok()?;
            std::os::unix::fs::symlink(new.join(name), &link).ok()?;
        }
    }
    Some(())
}

fn model_dir(cfg: &TranscribeConfig) -> PathBuf {
    cfg.tools_dir.join("models").join(&cfg.local_model)
}

/// Written when a model is complete.
fn model_mark(cfg: &TranscribeConfig) -> PathBuf {
    model_dir(cfg).join("complete")
}

/// The downloaded model, or its name for faster-whisper to find it by itself.
pub fn model_argument(cfg: &TranscribeConfig) -> OsString {
    if model_mark(cfg).exists() {
        std::path::absolute(model_dir(cfg)).unwrap_or_else(|_| model_dir(cfg)).into()
    } else {
        cfg.local_model.clone().into()
    }
}

/// Makes the libraries of the graphics card visible to the tool.
pub fn library_path(tools_dir: &Path) -> Option<(&'static str, OsString)> {
    let env = tools_dir.join("env");
    let (packages, folder, variable) = if cfg!(windows) {
        (env.join("Lib").join("site-packages"), "bin", "PATH")
    } else {
        let python = fs::read_dir(env.join("lib")).ok()?.flatten().next()?.path();
        (python.join("site-packages"), "lib", "LD_LIBRARY_PATH")
    };
    let mut paths: Vec<PathBuf> = fs::read_dir(packages.join("nvidia"))
        .ok()?
        .flatten()
        .map(|package| package.path().join(folder))
        .filter(|path| path.is_dir())
        .filter_map(|path| std::path::absolute(path).ok())
        .collect();
    if let Some(current) = std::env::var_os(variable) {
        paths.extend(std::env::split_paths(&current));
    }
    Some((variable, std::env::join_paths(paths).ok()?))
}

pub fn model_mb(model: &str) -> u64 {
    match model {
        "tiny" => 75,
        "base" => 145,
        "small" => 485,
        "medium" => 1530,
        _ => 3090,
    }
}

/// What has to be downloaded and where it comes from, to tell the user before starting.
pub fn downloads(missing: Missing, model: &str) -> Vec<(String, u64, String)> {
    let mut list = Vec::new();
    if let Missing::Tool { gpu, .. } = missing {
        list.push((tr!("Transcription tool", "Herramienta de transcripción").to_string(), TOOL_MB, PACKAGES_FROM.to_string()));
        if gpu {
            let name = tr!("To use your NVIDIA graphics card", "Para tu tarjeta gráfica NVIDIA").to_string();
            list.push((name, GPU_MB, GPU_PACKAGES_FROM.to_string()));
        }
    }
    if !matches!(missing, Missing::Tool { model: false, .. }) {
        let name = tr!("Speech model", "Modelo de voz").to_string();
        list.push((name, model_mb(model), model_page(model)));
    }
    list
}

fn model_page(model: &str) -> String {
    format!("https://huggingface.co/Systran/faster-whisper-{model}")
}

pub async fn missing(cfg: &TranscribeConfig) -> Option<Missing> {
    match find_python_with_faster_whisper(&cfg.tools_dir).await {
        Some(python) if model_mark(cfg).exists() || hub_has_model(&python, cfg).await => None,
        Some(_) => Some(Missing::Model),
        None if command_exists("whisper").await => None,
        None => Some(Missing::Tool {
            gpu: has_nvidia_card().await,
            model: !model_mark(cfg).exists(),
        }),
    }
}

async fn has_nvidia_card() -> bool {
    let mut cmd = Command::new("nvidia-smi");
    cmd.arg("-L");
    output(&mut cmd, "looking for a graphics card").await.is_ok()
}

/// Whether faster-whisper had already downloaded the model on its own.
async fn hub_has_model(python: &Path, cfg: &TranscribeConfig) -> bool {
    let script = "import sys\n\
        from faster_whisper import download_model\n\
        download_model(sys.argv[1], local_files_only=True)";
    let mut cmd = Command::new(python);
    cmd.args(["-c", script, &cfg.local_model]);
    output(&mut cmd, "looking for the speech model").await.is_ok()
}

pub async fn install(cfg: &TranscribeConfig, report: impl Fn(Download)) -> Result<()> {
    if find_python_with_faster_whisper(&cfg.tools_dir).await.is_none() {
        install_tool(&cfg.tools_dir, &report).await?;
    }
    download_model(cfg, &report).await
}

async fn install_tool(tools: &Path, report: &impl Fn(Download)) -> Result<()> {
    fs::create_dir_all(tools)?;
    // The tools are started from here, so a relative path would do, but uv changes folder
    let tools = &std::path::absolute(tools)?;
    let uv = get_uv(tools, report).await?;
    let gpu = has_nvidia_card().await;

    let env = tools.join("env");
    let mut cmd = uv_command(&uv, tools);
    cmd.args(["venv", "--clear", "--python", "3.12"]).arg(&env);
    let step = Download {
        label: tr!("Installing the transcription tool", "Instalando la herramienta de transcripción").to_string(),
        source: PACKAGES_FROM.to_string(),
        done_mb: 0,
        total_mb: TOOL_MB,
    };
    watch(&mut cmd, "preparing the transcription tool", tools, &step, report).await?;

    let python = tool_python(tools);
    let mut cmd = uv_command(&uv, tools);
    cmd.args(["pip", "install", "--python"]).arg(&python).args(PACKAGES);
    watch(&mut cmd, "installing the transcription tool", tools, &step, report).await?;

    if gpu {
        let step = Download {
            label: tr!("Getting your NVIDIA graphics card ready", "Preparando tu tarjeta gráfica NVIDIA").to_string(),
            source: GPU_PACKAGES_FROM.to_string(),
            done_mb: 0,
            total_mb: GPU_MB,
        };
        let mut cmd = uv_command(&uv, tools);
        cmd.args(["pip", "install", "--python"]).arg(&python).args(GPU_PACKAGES);
        // Without it everything still works on the processor, only slower
        let _ = watch(&mut cmd, "installing the graphics card libraries", tools, &step, report).await;
    }
    let _ = fs::remove_dir_all(tools.join("cache"));
    Ok(())
}

/// Keeps everything uv does inside `tools`.
fn uv_command(uv: &Path, tools: &Path) -> Command {
    let mut cmd = Command::new(uv);
    cmd.arg("--no-config")
        .env("UV_CACHE_DIR", tools.join("cache"))
        .env("UV_PYTHON_INSTALL_DIR", tools.join("python"))
        .env("UV_PYTHON_PREFERENCE", "only-managed")
        // Links are faster and take no extra space, but do not work on every disk
        .env("UV_LINK_MODE", "copy")
        .env("UV_NO_PROGRESS", "1")
        .env_remove("VIRTUAL_ENV");
    cmd
}

async fn get_uv(tools: &Path, report: &impl Fn(Download)) -> Result<PathBuf> {
    let name = if cfg!(windows) { "uv.exe" } else { "uv" };
    let installed = tools.join(name);
    if installed.exists() {
        return Ok(installed);
    }
    let Some((url, hash)) = UV else {
        // Not prepared for this system: use the one the user may have
        if command_exists("uv").await {
            return Ok(PathBuf::from("uv"));
        }
        bail!("on this system it needs uv: https://docs.astral.sh/uv/");
    };
    let folder = tools.join("unpack");
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder)?;
    let archive = folder.join(url.rsplit('/').next().unwrap_or("uv"));
    let label = tr!("Downloading the installer", "Descargando el instalador");
    download(url, &archive, None, Some(hash), |done, total| {
        report(progress(label, url, done, total));
    })
    .await?;
    // Windows has had tar, which also opens zip files, since 2018
    let tar = match std::env::var_os("SystemRoot") {
        Some(root) if cfg!(windows) => PathBuf::from(root).join("System32").join("tar.exe"),
        _ => PathBuf::from("tar"),
    };
    let mut cmd = Command::new(tar);
    cmd.arg("-xf").arg(&archive).arg("-C").arg(&folder);
    output(&mut cmd, "opening the installer").await?;
    let unpacked = [folder.join(name), folder.join("uv-x86_64-unknown-linux-gnu").join(name)]
        .into_iter()
        .find(|path| path.exists())
        .ok_or_else(|| anyhow!("the installer does not contain {name}"))?;
    fs::rename(unpacked, &installed)?;
    let _ = fs::remove_dir_all(&folder);
    Ok(installed)
}

fn progress(label: &str, source: &str, done: u64, total: u64) -> Download {
    Download {
        label: label.to_string(),
        source: source.to_string(),
        done_mb: done / MB,
        total_mb: total.div_ceil(MB),
    }
}

/// Runs an installation and reports it by how much the folder grows.
async fn watch(
    cmd: &mut Command,
    doing: &str,
    folder: &Path,
    step: &Download,
    report: &impl Fn(Download),
) -> Result<()> {
    let before = if doing.starts_with("installing the graphics") { size_of(folder) } else { 0 };
    let work = output(cmd, doing);
    tokio::pin!(work);
    let mut tick = tokio::time::interval(Duration::from_millis(700));
    loop {
        tokio::select! {
            result = &mut work => return result,
            _ = tick.tick() => {
                let done = size_of(folder).saturating_sub(before) / MB;
                // The total is an estimate: never announce the end before it comes
                report(Download { done_mb: done.min(step.total_mb * 99 / 100), ..step.clone() });
            }
        }
    }
}

/// Bytes in a folder, without the models, which are downloaded apart.
fn size_of(folder: &Path) -> u64 {
    let Ok(entries) = fs::read_dir(folder) else { return 0 };
    entries
        .flatten()
        .filter(|entry| entry.file_name() != "models")
        .map(|entry| match entry.metadata() {
            Ok(meta) if meta.is_dir() => size_of(&entry.path()),
            Ok(meta) => meta.len(),
            Err(_) => 0,
        })
        .sum()
}

async fn output(cmd: &mut Command, doing: &str) -> Result<()> {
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
    let reason = stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("unknown error");
    Err(anyhow!("{doing} failed: {}", reason.trim()))
}

#[derive(Deserialize)]
struct HubFile {
    path: String,
    size: u64,
    lfs: Option<HubLfs>,
}

#[derive(Deserialize)]
struct HubLfs {
    /// SHA-256 of the file.
    oid: String,
}

async fn download_model(cfg: &TranscribeConfig, report: &impl Fn(Download)) -> Result<()> {
    if model_mark(cfg).exists() {
        return Ok(());
    }
    let page = model_page(&cfg.local_model);
    let list = page.replace("huggingface.co/", "huggingface.co/api/models/") + "/tree/main";
    let files: Vec<HubFile> = client()?
        .get(&list)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .with_context(|| format!("could not reach {page}"))?
        .json()
        .await?;
    let files: Vec<_> = files
        .into_iter()
        // Plain names only: they become paths on this computer
        .filter(|f| !f.path.starts_with('.') && !f.path.contains(['/', '\\']) && f.path != "README.md")
        .collect();
    ensure!(files.iter().any(|f| f.path == "model.bin"), "{page} has no speech model");

    let folder = model_dir(cfg);
    fs::create_dir_all(&folder)?;
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut before = 0;
    for file in &files {
        let url = format!("{page}/resolve/main/{}", file.path);
        let hash = file.lfs.as_ref().map(|lfs| lfs.oid.as_str());
        download(&url, &folder.join(&file.path), Some(file.size), hash, |done, _| {
            report(progress(tr!("Downloading the speech model", "Descargando el modelo de voz"), &page, before + done, total));
        })
        .await?;
        before += file.size;
    }
    fs::write(model_mark(cfg), "")?;
    Ok(())
}

fn client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .user_agent("wa-export")
        .connect_timeout(Duration::from_secs(20))
        .read_timeout(Duration::from_secs(60))
        .build()?)
}

/// Downloads to a temporary name, continues a download that was cut off, and only gives the
/// file its name when size and hash are right.
async fn download(
    url: &str,
    target: &Path,
    size: Option<u64>,
    hash: Option<&str>,
    report: impl Fn(u64, u64),
) -> Result<()> {
    if target.exists() {
        return Ok(());
    }
    let mut name = target.as_os_str().to_owned();
    name.push(".part");
    let part = PathBuf::from(name);

    let mut hasher = Sha256::new();
    let mut done = 0;
    if let Ok(mut existing) = fs::File::open(&part) {
        done = std::io::copy(&mut existing, &mut hasher)?;
    }
    if size.is_none_or(|size| done < size) {
        let mut request = client()?.get(url);
        if done > 0 {
            request = request.header("Range", format!("bytes={done}-"));
        }
        let mut response = request
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .with_context(|| format!("could not download {url}"))?;
        let continues = response.status() == reqwest::StatusCode::PARTIAL_CONTENT;
        if !continues {
            (hasher, done) = (Sha256::new(), 0);
        }
        let total = size.or(response.content_length().map(|rest| done + rest)).unwrap_or(0);
        let mut file =
            fs::OpenOptions::new().create(true).write(true).append(continues).truncate(!continues).open(&part)?;
        report(done, total);
        let mut shown = done / MB;
        while let Some(chunk) =
            response.chunk().await.with_context(|| format!("the download was cut off: {url}"))?
        {
            file.write_all(&chunk).context("could not write to the disk")?;
            hasher.update(&chunk);
            done += chunk.len() as u64;
            if done / MB != shown {
                shown = done / MB;
                report(done, total);
            }
        }
    }
    let right_size = size.is_none_or(|size| size == done);
    if !right_size || hash.is_some_and(|hash| hash != hex::encode(hasher.finalize())) {
        let _ = fs::remove_file(&part);
        bail!("the file from {url} is damaged. Try again.");
    }
    fs::rename(&part, target)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    /// Serves "0123456789", also from the middle.
    async fn server() -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/file", listener.local_addr().unwrap());
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut buffer = [0u8; 2048];
                let n = socket.read(&mut buffer).await.unwrap();
                let request = String::from_utf8_lossy(&buffer[..n]).to_lowercase();
                let from = request
                    .split_once("range: bytes=")
                    .and_then(|(_, r)| r.split('-').next()?.parse::<usize>().ok());
                let body = &"0123456789"[from.unwrap_or(0)..];
                let status = if from.is_some() { "206 Partial Content" } else { "200 OK" };
                let head = format!("HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = socket.write_all((head + body).as_bytes()).await;
            }
        });
        url
    }

    #[tokio::test]
    async fn downloads_continue_and_are_verified() {
        let tmp = tempfile::tempdir().unwrap();
        let url = server().await;
        let hash = hex::encode(Sha256::digest(b"0123456789"));
        let target = tmp.path().join("whole");
        download(&url, &target, Some(10), Some(&hash), |_, _| {}).await.unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"0123456789");

        let target = tmp.path().join("cut");
        fs::write(tmp.path().join("cut.part"), b"0123").unwrap();
        let first = std::sync::Mutex::new(None);
        let report = |done, total| {
            first.lock().unwrap().get_or_insert((done, total));
        };
        download(&url, &target, Some(10), Some(&hash), report).await.unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"0123456789");
        assert_eq!(*first.lock().unwrap(), Some((4, 10)), "continued from the middle");

        // Leftovers of another file are not accepted, and the next try starts again
        let target = tmp.path().join("bad");
        fs::write(tmp.path().join("bad.part"), b"XXXX").unwrap();
        assert!(download(&url, &target, Some(10), Some(&hash), |_, _| {}).await.is_err());
        assert!(!target.exists() && !tmp.path().join("bad.part").exists());
        download(&url, &target, Some(10), Some(&hash), |_, _| {}).await.unwrap();
    }

    #[test]
    fn announces_only_what_is_missing() {
        let total = |missing| downloads(missing, "medium").iter().map(|d| d.1).sum::<u64>();
        assert_eq!(total(Missing::Model), 1530);
        assert_eq!(total(Missing::Tool { gpu: false, model: true }), 1530 + TOOL_MB);
        assert_eq!(total(Missing::Tool { gpu: true, model: true }), 1530 + TOOL_MB + GPU_MB);
        assert_eq!(total(Missing::Tool { gpu: true, model: false }), TOOL_MB + GPU_MB);
        let sources = downloads(Missing::Model, "medium");
        assert_eq!(sources[0].2, "https://huggingface.co/Systran/faster-whisper-medium");
    }

    #[test]
    fn follows_its_python_when_the_folder_is_moved() {
        let tmp = tempfile::tempdir().unwrap();
        let tools = tmp.path().join("whisper");
        let version = "cpython-3.12.11-windows-x86_64-none";
        fs::create_dir_all(tools.join("env").join("bin")).unwrap();
        fs::create_dir_all(tools.join("python").join(version)).unwrap();
        let config = tools.join("env").join("pyvenv.cfg");
        let write = |home: &str| fs::write(&config, format!("home = {home}\nversion_info = 3.12.11\n"));

        let new = tools.join("python").join(version);
        for old in [version, "cpython-3.12-windows-x86_64-none"] {
            write(&format!("S:\\Downloads\\data\\whisper\\python\\{old}")).unwrap();
            assert!(repair_if_moved(&tools).is_some(), "{old}");
            let text = fs::read_to_string(&config).unwrap();
            assert_eq!(text, format!("home = {}\nversion_info = 3.12.11\n", new.display()));
        }
        // Nothing to do when it is where it says, or when Python is not there
        assert!(repair_if_moved(&tools).is_none());
        write("S:\\whisper\\python\\cpython-3.9.1-windows-x86_64-none").unwrap();
        assert!(repair_if_moved(&tools).is_none());
    }
}
