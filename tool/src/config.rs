use std::env;
use std::path::PathBuf;
use std::sync::Arc;

use crate::worker::Worker;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TranscribeMode {
    Auto,
    Api,
    Local,
    Off,
}

impl TranscribeMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "api" => Self::Api,
            "local" => Self::Local,
            "off" | "none" => Self::Off,
            _ => Self::Auto,
        }
    }
}

#[derive(Debug, Clone)]
pub struct TranscribeConfig {
    pub mode: TranscribeMode,
    pub url: Option<String>,
    pub api_key: Option<String>,
    pub model: String,
    pub language: Option<String>,
    pub local_model: String,
    /// Where the local transcription tool gets installed.
    pub tools_dir: PathBuf,
    /// The running local transcription tool, shared by the copies of this configuration.
    pub worker: Arc<Worker>,
}

impl TranscribeConfig {
    pub fn effective_engine(&self) -> TranscribeMode {
        match self.mode {
            TranscribeMode::Auto => {
                if self.url.is_some() {
                    TranscribeMode::Api
                } else {
                    TranscribeMode::Local
                }
            }
            other => other,
        }
    }
}

#[derive(Debug, Clone)]
pub struct AppConfig {
    pub session_db_path: PathBuf,
    pub store_db_path: PathBuf,
    pub out_dir: PathBuf,
    pub transcribe: TranscribeConfig,
}

#[derive(Debug, Default, Clone)]
pub struct ConfigOverrides {
    pub data_dir: Option<PathBuf>,
    pub out_dir: Option<PathBuf>,
    pub transcribe_mode: Option<TranscribeMode>,
    pub transcribe_url: Option<String>,
    pub transcribe_api_key: Option<String>,
    pub transcribe_model: Option<String>,
    pub transcribe_language: Option<String>,
    pub local_whisper_model: Option<String>,
}

fn env_non_empty(key: &str) -> Option<String> {
    env::var(key).ok().and_then(|v| {
        let t = v.trim().to_string();
        if t.is_empty() { None } else { Some(t) }
    })
}

pub fn load_config(overrides: ConfigOverrides) -> AppConfig {
    let _ = dotenvy::dotenv();

    let data_dir = overrides
        .data_dir
        .or_else(|| env_non_empty("WA_EXPORT_DATA_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("./data"));

    let out_dir = overrides
        .out_dir
        .or_else(|| env_non_empty("WA_EXPORT_OUT_DIR").map(PathBuf::from))
        .unwrap_or_else(|| PathBuf::from("./exports"));

    let api_key = overrides
        .transcribe_api_key
        .or_else(|| env_non_empty("TRANSCRIBE_API_KEY"))
        .or_else(|| env_non_empty("OPENAI_API_KEY"));

    let mut url = overrides
        .transcribe_url
        .or_else(|| env_non_empty("TRANSCRIBE_URL"));
    if url.is_none() && api_key.is_some() {
        url = Some("https://api.openai.com/v1/audio/transcriptions".to_string());
    }

    let mode = overrides.transcribe_mode.unwrap_or_else(|| {
        env_non_empty("TRANSCRIBE_MODE")
            .map(|v| TranscribeMode::parse(&v))
            .unwrap_or(TranscribeMode::Auto)
    });

    let default_model = match url.as_deref() {
        Some(u) if u.contains("api.groq.com") => "whisper-large-v3-turbo",
        Some(u) if u.contains("api.openai.com") => "whisper-1",
        _ => "large-v3-turbo",
    };

    let model = overrides
        .transcribe_model
        .or_else(|| env_non_empty("TRANSCRIBE_MODEL"))
        .unwrap_or_else(|| default_model.to_string());

    let language = overrides
        .transcribe_language
        .or_else(|| env_non_empty("TRANSCRIBE_LANGUAGE"));

    let local_model = overrides
        .local_whisper_model
        .or_else(|| env_non_empty("LOCAL_WHISPER_MODEL"))
        .unwrap_or_else(|| "small".to_string());

    let tools_dir = data_dir.join("whisper");
    let session_db_path = data_dir.join("session.sqlite");
    let store_db_path = data_dir.join("store.sqlite");

    AppConfig {
        session_db_path,
        store_db_path,
        out_dir,
        transcribe: TranscribeConfig {
            mode,
            url,
            api_key,
            model,
            language,
            local_model,
            tools_dir,
            worker: Arc::default(),
        },
    }
}
