use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use reqwest::multipart::{Form, Part};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use tokio::process::Command;

use crate::config::{TranscribeConfig, TranscribeMode};
use crate::store::WaStore;
use crate::types::{MessageKind, TranscriptResult};

pub fn hash_file_sha256(path: &Path) -> Result<String> {
    let bytes = fs::read(path).with_context(|| format!("failed to read {}", path.display()))?;
    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    Ok(hex::encode(hasher.finalize()))
}

pub fn find_ffmpeg_bin() -> PathBuf {
    if let Ok(p) = env::var("FFMPEG_PATH")
        && !p.trim().is_empty()
    {
        return PathBuf::from(p);
    }
    let bin_name = if cfg!(windows) { "ffmpeg.exe" } else { "ffmpeg" };
    if let Ok(exe) = env::current_exe()
        && let Some(dir) = exe.parent()
    {
        let candidate = dir.join(bin_name);
        if candidate.exists() {
            return candidate;
        }
    }
    if let Ok(cwd) = env::current_dir() {
        let candidate = cwd.join(bin_name);
        if candidate.exists() {
            return candidate;
        }
    }
    PathBuf::from("ffmpeg")
}

pub async fn is_ffmpeg_available() -> bool {
    Command::new(find_ffmpeg_bin())
        .arg("-version")
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

struct TempAudio {
    dir: PathBuf,
    audio_path: PathBuf,
}

impl Drop for TempAudio {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// Extracts and normalizes audio from voice notes, audio files, or videos into 16kHz mono.
/// Returns Ok(None) for muted videos with no audio track.
async fn extract_audio_for_whisper(input_path: &Path, format: &str) -> Result<Option<TempAudio>> {
    let nonce = format!(
        "wa-export-audio-{}-{}",
        std::process::id(),
        chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
    );
    let tmp_dir = env::temp_dir().join(nonce);
    fs::create_dir_all(&tmp_dir)?;
    let audio_path = tmp_dir.join(format!("audio.{format}"));

    let mut cmd = Command::new(find_ffmpeg_bin());
    cmd.arg("-y").arg("-i").arg(input_path).arg("-vn").arg("-ac").arg("1").arg("-ar").arg("16000");
    if format == "wav" {
        cmd.arg("-c:a").arg("pcm_s16le");
    } else {
        cmd.arg("-b:a").arg("64k");
    }
    cmd.arg(&audio_path);

    let output = cmd
        .kill_on_drop(true)
        .output()
        .await
        .context("failed to execute ffmpeg")?;
    if !output.status.success() {
        let _ = fs::remove_dir_all(&tmp_dir);
        let stderr = String::from_utf8_lossy(&output.stderr);
        if stderr.contains("does not contain any stream")
            || stderr.contains("matches no streams")
        {
            return Ok(None);
        }
        let tail: String = stderr.chars().rev().take(300).collect::<String>().chars().rev().collect();
        return Err(anyhow!("ffmpeg audio extraction failed: {}", tail.trim()));
    }

    let size = fs::metadata(&audio_path).map(|m| m.len()).unwrap_or(0);
    if size == 0 {
        let _ = fs::remove_dir_all(&tmp_dir);
        return Ok(None);
    }

    Ok(Some(TempAudio {
        dir: tmp_dir,
        audio_path,
    }))
}

#[derive(Deserialize)]
struct ApiTranscriptJson {
    text: Option<String>,
    language: Option<String>,
}

pub async fn transcribe_via_api(
    http: &reqwest::Client,
    audio_path: &Path,
    url: &str,
    api_key: Option<&str>,
    model: &str,
    language: Option<&str>,
) -> Result<TranscriptResult> {
    let bytes = fs::read(audio_path)
        .with_context(|| format!("failed to read audio file {}", audio_path.display()))?;
    let ext = audio_path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("mp3");
    let mime = match ext {
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        _ => "audio/mpeg",
    };

    let file_part = Part::bytes(bytes)
        .file_name(format!("audio.{ext}"))
        .mime_str(mime)?;

    let mut form = Form::new()
        .part("file", file_part)
        .text("model", model.to_string())
        .text("response_format", "verbose_json");

    if let Some(lang) = language {
        form = form.text("language", lang.to_string());
    }

    let mut req = http.post(url).multipart(form);
    if let Some(key) = api_key {
        req = req.bearer_auth(key);
    }

    let resp = req
        .send()
        .await
        .with_context(|| format!("failed to contact transcription API at {url}"))?;
    let status = resp.status();
    let content_type = resp
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let body = resp.text().await.unwrap_or_default();

    if !status.is_success() {
        let snippet: String = body.chars().take(300).collect();
        return Err(anyhow!("Transcription API HTTP {}: {}", status.as_u16(), snippet));
    }

    if content_type.contains("application/json")
        && let Ok(parsed) = serde_json::from_str::<ApiTranscriptJson>(&body)
    {
        return Ok(TranscriptResult {
            text: parsed.text.unwrap_or_default().trim().to_string(),
            language: parsed.language.or_else(|| language.map(str::to_string)),
            model: model.to_string(),
            engine: "api".to_string(),
        });
    }

    Ok(TranscriptResult {
        text: body.trim().to_string(),
        language: language.map(str::to_string),
        model: model.to_string(),
        engine: "api".to_string(),
    })
}

/// The environment set up by this program first, then whatever is on PATH.
pub async fn find_python_with_faster_whisper(tools_dir: &Path) -> Option<PathBuf> {
    for py in [
        crate::setup::tool_python(tools_dir),
        PathBuf::from("python3"),
        PathBuf::from("python"),
    ] {
        let ok = Command::new(&py)
            .args(["-c", "import faster_whisper"])
            .output()
            .await
            .map(|o| o.status.success())
            .unwrap_or(false);
        if ok {
            return Some(py);
        }
    }
    None
}

pub async fn command_exists(cmd: &str) -> bool {
    let probe = if cfg!(windows) { "where" } else { "which" };
    Command::new(probe)
        .arg(cmd)
        .output()
        .await
        .map(|o| o.status.success())
        .unwrap_or(false)
}

async fn transcribe_via_local(
    audio_path: &Path,
    model: &str,
    language: Option<&str>,
    tools_dir: &Path,
) -> Result<TranscriptResult> {
    if let Some(py) = find_python_with_faster_whisper(tools_dir).await {
        let script = r#"
import json, sys
from faster_whisper import WhisperModel
audio_path, model_name, lang = sys.argv[1], sys.argv[2], sys.argv[3] or None
model = WhisperModel(model_name, device="auto", compute_type="int8")
segments, info = model.transcribe(audio_path, language=lang, vad_filter=True)
text = " ".join(s.text.strip() for s in segments).strip()
print(json.dumps({"text": text, "language": getattr(info, "language", lang)}))
"#;
        let out = Command::new(py)
            .arg("-c")
            .arg(script.trim())
            .arg(audio_path)
            .arg(model)
            .arg(language.unwrap_or(""))
            .kill_on_drop(true)
            .output()
            .await?;

        if !out.status.success() {
            return Err(anyhow!(
                "faster-whisper failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }

        let stdout = String::from_utf8_lossy(&out.stdout);
        let last_line = stdout.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("{}");
        let parsed: ApiTranscriptJson = serde_json::from_str(last_line)?;
        return Ok(TranscriptResult {
            text: parsed.text.unwrap_or_default().trim().to_string(),
            language: parsed.language.or_else(|| language.map(str::to_string)),
            model: format!("faster-whisper:{model}"),
            engine: "local".to_string(),
        });
    }

    if command_exists("whisper").await {
        let out_dir = env::temp_dir().join(format!(
            "wa-export-whisper-{}-{}",
            std::process::id(),
            chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0)
        ));
        fs::create_dir_all(&out_dir)?;

        let mut cmd = Command::new("whisper");
        cmd.arg(audio_path)
            .arg("--model")
            .arg(model)
            .arg("--output_format")
            .arg("json")
            .arg("--output_dir")
            .arg(&out_dir);
        if let Some(lang) = language {
            cmd.arg("--language").arg(lang);
        }

        let out = cmd.kill_on_drop(true).output().await;
        let res = match out {
            Ok(o) if o.status.success() => {
                let stem = audio_path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("audio");
                let json_path = out_dir.join(format!("{stem}.json"));
                let content = fs::read_to_string(&json_path)?;
                let parsed: ApiTranscriptJson = serde_json::from_str(&content)?;
                Ok(TranscriptResult {
                    text: parsed.text.unwrap_or_default().trim().to_string(),
                    language: parsed.language.or_else(|| language.map(str::to_string)),
                    model: format!("whisper:{model}"),
                    engine: "local".to_string(),
                })
            }
            Ok(o) => Err(anyhow!(
                "whisper CLI failed: {}",
                String::from_utf8_lossy(&o.stderr).trim()
            )),
            Err(e) => Err(anyhow!("failed to run whisper CLI: {e}")),
        };
        let _ = fs::remove_dir_all(&out_dir);
        return res;
    }

    Err(anyhow!(
        "the transcription tool is not installed. Run wa-export without arguments and choose to transcribe: it installs the tool for you"
    ))
}

pub fn http_client() -> Result<reqwest::Client> {
    Ok(reqwest::Client::builder()
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(30 * 60))
        .build()?)
}

/// True when the server could not be reached at all, so other files would fail too.
pub fn is_server_unreachable(err: &anyhow::Error) -> bool {
    err.chain()
        .filter_map(|e| e.downcast_ref::<reqwest::Error>())
        .any(reqwest::Error::is_connect)
}

fn transcript_cache_key(file_path: &Path, cfg: &TranscribeConfig) -> Result<String> {
    let hash = hash_file_sha256(file_path)?;
    Ok(format!("{hash}:{}", cfg.language.as_deref().unwrap_or("auto")))
}

pub fn cached_transcript(
    file_path: &Path,
    cfg: &TranscribeConfig,
    store: &WaStore,
) -> Result<Option<TranscriptResult>> {
    let saved = if cfg.language.is_some() {
        store.get_transcript(&transcript_cache_key(file_path, cfg)?)?
    } else {
        // Any language will do when none was asked for
        store.latest_transcript(&hash_file_sha256(file_path)?)?
    };
    Ok(saved
        .map(|(text, language, model)| TranscriptResult {
            text,
            language,
            model,
            engine: "cache".to_string(),
        }))
}

/// Whether a downloaded file still has to go through the transcription tool.
pub async fn needs_transcription(
    file_path: &Path,
    kind: MessageKind,
    cfg: &TranscribeConfig,
    store: &WaStore,
) -> Result<bool> {
    if cached_transcript(file_path, cfg, store)?.is_some() {
        return Ok(false);
    }
    // Videos without sound have nothing to transcribe
    if kind == MessageKind::Video && is_ffmpeg_available().await {
        return Ok(extract_audio_for_whisper(file_path, "wav").await?.is_some());
    }
    Ok(true)
}

pub async fn transcribe_media_file(
    http: &reqwest::Client,
    file_path: &Path,
    kind: MessageKind,
    cfg: &TranscribeConfig,
    store: Option<&WaStore>,
) -> Result<Option<TranscriptResult>> {
    let engine = cfg.effective_engine();
    if engine == TranscribeMode::Off {
        return Ok(None);
    }

    if let Some(s) = store
        && let Some(hit) = cached_transcript(file_path, cfg, s)?
    {
        return Ok(Some(hit));
    }

    let needs_extract = kind == MessageKind::Video
        || file_path.extension().and_then(|e| e.to_str()) != Some("mp3");

    let mut temp_audio: Option<TempAudio> = None;
    let prepared_path: PathBuf = if needs_extract {
        if is_ffmpeg_available().await {
            let fmt = if engine == TranscribeMode::Api { "mp3" } else { "wav" };
            match extract_audio_for_whisper(file_path, fmt).await? {
                Some(t) => {
                    let p = t.audio_path.clone();
                    temp_audio = Some(t);
                    p
                }
                None => return Ok(None), // muted video with no audio stream
            }
        } else if kind == MessageKind::Video {
            return Err(anyhow!(
                "ffmpeg is required to extract audio from video files for transcription"
            ));
        } else {
            file_path.to_path_buf()
        }
    } else {
        file_path.to_path_buf()
    };

    let result = match engine {
        TranscribeMode::Api => {
            let url = cfg.url.as_deref().ok_or_else(|| {
                anyhow!("Transcription mode is 'api' but TRANSCRIBE_URL / --transcribe-url is not set")
            })?;
            transcribe_via_api(
                http,
                &prepared_path,
                url,
                cfg.api_key.as_deref(),
                &cfg.model,
                cfg.language.as_deref(),
            )
            .await?
        }
        TranscribeMode::Local => {
            transcribe_via_local(
                &prepared_path,
                &cfg.local_model,
                cfg.language.as_deref(),
                &cfg.tools_dir,
            )
            .await?
        }
        _ => return Ok(None),
    };

    drop(temp_audio);

    if let Some(s) = store
        && !result.text.is_empty()
    {
        let _ = s.save_transcript(
            &transcript_cache_key(file_path, cfg)?,
            &result.text,
            &result.model,
            result.language.as_deref(),
        );
    }

    Ok(Some(result))
}
