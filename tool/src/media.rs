use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::types::{MessageKind, StoredMessage};
use crate::store::WaStore;
use crate::whatsapp::{Gone, WhatsAppSession};

pub fn extension_for_mime(
    mime: Option<&str>,
    kind: MessageKind,
    orig_name: Option<&str>,
) -> String {
    if let Some(name) = orig_name
        && let Some(ext) = Path::new(name).extension().and_then(|e| e.to_str())
    {
        let lower = ext.to_ascii_lowercase();
        if !lower.is_empty()
            && lower.len() <= 8
            && lower.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return lower;
        }
    }

    if let Some(raw) = mime {
        let clean = raw.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
        let mapped = match clean.as_str() {
            "image/jpeg" | "image/jpg" => Some("jpg"),
            "image/png" => Some("png"),
            "image/webp" => Some("webp"),
            "image/gif" => Some("gif"),
            "image/heic" => Some("heic"),
            "video/mp4" => Some("mp4"),
            "video/quicktime" => Some("mov"),
            "video/webm" => Some("webm"),
            "video/3gpp" => Some("3gp"),
            "audio/ogg" => Some("ogg"),
            "audio/mpeg" => Some("mp3"),
            "audio/mp4" => Some("m4a"),
            "audio/aac" => Some("aac"),
            "audio/wav" => Some("wav"),
            "audio/webm" => Some("webm"),
            "audio/amr" => Some("amr"),
            "application/pdf" => Some("pdf"),
            "application/zip" => Some("zip"),
            "application/msword" => Some("doc"),
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => Some("docx"),
            "application/vnd.ms-excel" => Some("xls"),
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet" => Some("xlsx"),
            "application/vnd.ms-powerpoint" => Some("ppt"),
            "application/vnd.openxmlformats-officedocument.presentationml.presentation" => {
                Some("pptx")
            }
            "text/plain" => Some("txt"),
            _ => None,
        };
        if let Some(ext) = mapped {
            return ext.to_string();
        }
        if let Some((_, sub)) = clean.split_once('/')
            && !sub.is_empty()
            && sub.len() <= 8
            && sub.chars().all(|c| c.is_ascii_alphanumeric())
        {
            return sub.to_string();
        }
    }

    match kind {
        MessageKind::Image => "jpg",
        MessageKind::Sticker => "webp",
        MessageKind::Video => "mp4",
        MessageKind::Voice | MessageKind::Audio => "ogg",
        _ => "bin",
    }
    .to_string()
}

pub fn sanitize_filename(name: &str) -> String {
    let mut out = String::with_capacity(name.len().min(60));
    let mut last_underscore = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '.' || ch == '-' || ch == '_' {
            out.push(ch);
            last_underscore = ch == '_';
        } else if !last_underscore {
            out.push('_');
            last_underscore = true;
        }
        if out.len() >= 60 {
            break;
        }
    }
    out.trim_matches('_').to_string()
}

pub fn format_file_timestamp(ts: i64) -> String {
    let dt = DateTime::<Utc>::from_timestamp(ts.max(0), 0).unwrap_or_default();
    dt.format("%Y%m%d-%H%M%S").to_string()
}

pub fn build_media_filename(msg: &StoredMessage) -> String {
    let stamp = format_file_timestamp(msg.timestamp);
    let clean_id = sanitize_filename(&msg.msg_id);
    let short_id = if clean_id.len() > 10 {
        &clean_id[clean_id.len() - 10..]
    } else if clean_id.is_empty() {
        "msg"
    } else {
        &clean_id
    };
    let ext = extension_for_mime(
        msg.media_mime.as_deref(),
        msg.kind,
        msg.media_filename.as_deref(),
    );

    if let Some(orig) = msg.media_filename.as_deref()
        && let Some(stem) = Path::new(orig).file_stem().and_then(|s| s.to_str())
    {
        let base = sanitize_filename(stem);
        if !base.is_empty() {
            return format!("{stamp}_{short_id}_{base}.{ext}");
        }
    }

    format!("{stamp}_{}_{short_id}.{ext}", msg.kind.as_str())
}

#[derive(Debug, Clone)]
pub struct MediaDownloadResult {
    pub absolute_path: Option<PathBuf>,
    pub relative_path: Option<String>,
    pub filename: Option<String>,
    pub size_bytes: Option<u64>,
    pub error: Option<String>,
}

impl MediaDownloadResult {
    fn saved(path: PathBuf, filename: String, size: u64) -> Self {
        Self {
            absolute_path: Some(path),
            relative_path: Some(format!("media/{filename}")),
            filename: Some(filename),
            size_bytes: Some(size),
            error: None,
        }
    }

    fn failed(error: String) -> Self {
        Self {
            absolute_path: None,
            relative_path: None,
            filename: None,
            size_bytes: None,
            error: Some(error),
        }
    }
}

/// Existing files are reused by later exports, so an interrupted write must never leave a
/// partial file under the final name.
fn write_atomically(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".part");
    let res = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if res.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    res
}

/// Downloads the files of the messages that are not in the export yet. Files whose reason in
/// `known_errors` is already known are not tried. Progress only counts what is tried.
pub async fn download_chat_media<F>(
    messages: &[StoredMessage],
    export_dir: &Path,
    session: Option<&Arc<WhatsAppSession>>,
    store: &WaStore,
    known_errors: &HashMap<String, String>,
    concurrency: usize,
    on_progress: F,
) -> HashMap<String, MediaDownloadResult>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let media_dir = export_dir.join("media");
    let mut results = HashMap::new();
    let mut pending = Vec::new();
    for msg in messages.iter().filter(|m| m.has_media) {
        let filename = build_media_filename(msg);
        let path = media_dir.join(&filename);
        let known = known_errors.get(&msg.msg_id);
        let result = match fs::metadata(&path) {
            Ok(meta) if meta.len() > 0 => MediaDownloadResult::saved(path, filename, meta.len()),
            _ if known.is_some() => MediaDownloadResult::failed(known.cloned().unwrap_or_default()),
            _ => {
                pending.push((msg.clone(), path, filename));
                continue;
            }
        };
        results.insert(msg.msg_id.clone(), result);
    }

    let total = pending.len();
    if total == 0 {
        return results;
    }
    let _ = fs::create_dir_all(&media_dir);
    on_progress(0, total);

    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let on_progress = Arc::new(on_progress);
    let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // Dropped with this future, which stops the downloads if the export is cancelled
    let mut tasks = JoinSet::new();

    for (msg, path, filename) in pending {
        let sem = Arc::clone(&sem);
        let session = session.cloned();
        let store = store.clone();
        let on_progress = Arc::clone(&on_progress);
        let completed = Arc::clone(&completed);

        tasks.spawn(async move {
            let _permit = sem.acquire().await.expect("semaphore closed");
            let result = match session {
                None => MediaDownloadResult::failed(
                    "Offline mode: media file not cached locally".to_string(),
                ),
                Some(session) => match session.download_media(&msg).await {
                    Ok(bytes) => match write_atomically(&path, &bytes) {
                        Ok(()) => MediaDownloadResult::saved(path, filename, bytes.len() as u64),
                        Err(e) => MediaDownloadResult::failed(format!("write failed: {e}")),
                    },
                    Err(e) => {
                        // Saved right away: a cancelled export keeps what it learned
                        if e.is::<Gone>() {
                            let _ = store.mark_media_gone(&msg, &e.to_string());
                        }
                        MediaDownloadResult::failed(e.to_string())
                    }
                },
            };
            let done = completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            on_progress(done, total);
            (msg.msg_id, result)
        });
    }

    while let Some(finished) = tasks.join_next().await {
        if let Ok((id, result)) = finished {
            results.insert(id, result);
        }
    }

    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[tokio::test]
    async fn only_tries_files_that_are_neither_here_nor_gone() {
        let tmp = tempfile::tempdir().unwrap();
        let store = WaStore::open_in_memory().unwrap();
        let message = |id: &str| StoredMessage {
            chat_jid: "1@lid".into(),
            msg_id: id.into(),
            sender_jid: None,
            push_name: None,
            from_me: false,
            timestamp: 1700000000,
            kind: MessageKind::Image,
            text: None,
            caption: None,
            has_media: true,
            media_mime: None,
            media_filename: None,
            media_seconds: None,
            quoted_msg_id: None,
            quoted_sender_jid: None,
            quoted_text: None,
            raw_proto: Vec::new(),
        };
        let messages = ["HERE", "GONE", "NEW"].map(message);
        fs::create_dir_all(tmp.path().join("media")).unwrap();
        fs::write(tmp.path().join("media").join(build_media_filename(&messages[0])), b"x").unwrap();
        store.mark_media_gone(&messages[1], "the phone no longer has the file").unwrap();
        let gone = store.gone_media("1@lid").unwrap();

        let seen = Arc::new(Mutex::new(Vec::new()));
        let progress = Arc::clone(&seen);
        let results = download_chat_media(&messages, tmp.path(), None, &store, &gone, 4, move |d, t| {
            progress.lock().unwrap().push((d, t));
        })
        .await;
        assert_eq!(*seen.lock().unwrap(), [(0, 1), (1, 1)], "only the new one is tried");
        assert_eq!(results["HERE"].size_bytes, Some(1));
        assert_eq!(results["GONE"].error.as_deref(), Some("the phone no longer has the file"));
        assert!(results["NEW"].error.is_some());

        store.forget_gone_media().unwrap();
        assert!(store.gone_media("1@lid").unwrap().is_empty());
    }
}
