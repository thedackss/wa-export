use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use chrono::{DateTime, Utc};
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::types::{MessageKind, StoredMessage};
use crate::whatsapp::WhatsAppSession;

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

pub async fn download_chat_media<F>(
    messages: &[StoredMessage],
    export_dir: &Path,
    session: Option<&Arc<WhatsAppSession>>,
    known_errors: &HashMap<String, String>,
    concurrency: usize,
    on_progress: F,
) -> HashMap<String, MediaDownloadResult>
where
    F: Fn(usize, usize) + Send + Sync + 'static,
{
    let media_msgs: Vec<StoredMessage> = messages.iter().filter(|m| m.has_media).cloned().collect();
    let total = media_msgs.len();
    let mut results = HashMap::new();
    if total == 0 {
        return results;
    }

    let media_dir = export_dir.join("media");
    let _ = fs::create_dir_all(&media_dir);

    let sem = Arc::new(Semaphore::new(concurrency.max(1)));
    let on_progress = Arc::new(on_progress);
    let completed = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    // Dropped with this future, which stops the downloads if the export is cancelled
    let mut tasks = JoinSet::new();

    for msg in media_msgs {
        let sem = Arc::clone(&sem);
        let media_dir = media_dir.clone();
        let session = session.cloned();
        let on_progress = Arc::clone(&on_progress);
        let completed = Arc::clone(&completed);
        let known_error = known_errors.get(&msg.msg_id).cloned();

        tasks.spawn(async move {
            let _permit = sem.acquire().await.expect("semaphore closed");
            let filename = build_media_filename(&msg);
            let abs_path = media_dir.join(&filename);
            let rel_path = format!("media/{filename}");

            let res = if let Ok(meta) = fs::metadata(&abs_path)
                && meta.len() > 0
            {
                MediaDownloadResult {
                    absolute_path: Some(abs_path),
                    relative_path: Some(rel_path),
                    filename: Some(filename),
                    size_bytes: Some(meta.len()),
                    error: None,
                }
            } else if known_error.is_some() {
                MediaDownloadResult {
                    absolute_path: None,
                    relative_path: None,
                    filename: None,
                    size_bytes: None,
                    error: known_error,
                }
            } else if let Some(sess) = session {
                match sess.download_media(&msg).await {
                    Ok(bytes) => {
                        let size = bytes.len() as u64;
                        match write_atomically(&abs_path, &bytes) {
                            Ok(()) => MediaDownloadResult {
                                absolute_path: Some(abs_path),
                                relative_path: Some(rel_path),
                                filename: Some(filename),
                                size_bytes: Some(size),
                                error: None,
                            },
                            Err(e) => MediaDownloadResult {
                                absolute_path: None,
                                relative_path: None,
                                filename: None,
                                size_bytes: None,
                                error: Some(format!("write failed: {e}")),
                            },
                        }
                    }
                    Err(e) => MediaDownloadResult {
                        absolute_path: None,
                        relative_path: None,
                        filename: None,
                        size_bytes: None,
                        error: Some(e.to_string()),
                    },
                }
            } else {
                MediaDownloadResult {
                    absolute_path: None,
                    relative_path: None,
                    filename: None,
                    size_bytes: None,
                    error: Some("Offline mode: media file not cached locally".to_string()),
                }
            };

            let done = completed.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
            on_progress(done, total);
            (msg.msg_id, res)
        });
    }

    while let Some(finished) = tasks.join_next().await {
        if let Ok((id, res)) = finished {
            results.insert(id, res);
        }
    }

    results
}
