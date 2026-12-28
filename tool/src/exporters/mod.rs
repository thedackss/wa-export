pub mod html;
pub mod markdown;

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use anyhow::{Result, anyhow};
use serde::Serialize;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

use crate::config::{AppConfig, TranscribeMode};
use crate::lang::tr;
use crate::media::{MediaDownloadResult, download_chat_media, sanitize_filename};
use crate::store::WaStore;
use crate::transcribe::{
    cached_transcript, hash_file_sha256, http_client, is_server_unreachable, transcribe_media_file,
};
use crate::types::{
    ChatSummary, DateRange, ExportMeta, ExportedMedia, ExportedMessage, ExportedQuote,
    ExportedTranscript,
};
use crate::whatsapp::WhatsAppSession;

#[derive(Default)]
pub struct ExportOptions {
    pub include_media: bool,
    pub include_html: bool,
    pub include_markdown: bool,
    pub since_ts: Option<i64>,
    pub until_ts: Option<i64>,
    /// Files, by message, that a moment ago could not be downloaded, and why.
    pub known_errors: HashMap<String, String>,
}

pub struct ExportOutput {
    pub export_dir: PathBuf,
    pub html_path: Option<PathBuf>,
    pub markdown_path: Option<PathBuf>,
    pub json_path: PathBuf,
    pub meta: ExportMeta,
    pub media_failures: Failures,
    pub media_errors: HashMap<String, String>,
    pub transcript_failures: Failures,
}

/// How many items failed for each reason, most common first.
#[derive(Default)]
pub struct Failures(pub Vec<(usize, String)>);

impl Failures {
    fn collect<'a>(errors: impl Iterator<Item = &'a String>) -> Self {
        let mut reasons: Vec<(usize, String)> = Vec::new();
        for error in errors {
            match reasons.iter_mut().find(|(_, reason)| reason == error) {
                Some((count, _)) => *count += 1,
                None => reasons.push((1, error.clone())),
            }
        }
        let mut failures = Self(reasons);
        failures.sort();
        failures
    }

    fn sort(&mut self) {
        self.0.sort_by_key(|(count, _)| std::cmp::Reverse(*count));
    }

    /// Adds those of another chat.
    pub fn merge(&mut self, other: Self) {
        for (count, reason) in other.0 {
            match self.0.iter_mut().find(|(_, known)| *known == reason) {
                Some((total, _)) => *total += count,
                None => self.0.push((count, reason)),
            }
        }
        self.sort();
    }
}

#[derive(Serialize)]
struct JsonArchive<'a> {
    meta: &'a ExportMeta,
    messages: &'a [ExportedMessage],
}

pub fn build_export_folder_name(chat: &ChatSummary) -> String {
    let safe_name = sanitize_filename(&chat.display_name);
    let safe_name = if safe_name.is_empty() {
        "chat".to_string()
    } else {
        safe_name
    };
    // The phone number stays the same if the chat's JID changes between phone and LID,
    // which would otherwise start a second folder and download all media again
    let id = chat
        .phone_number
        .as_deref()
        .map(|p| p.trim_start_matches('+'))
        .or_else(|| chat.jid.split('@').next())
        .unwrap_or("id");
    let clean_jid = sanitize_filename(id);
    let short_jid = if clean_jid.len() > 8 {
        &clean_jid[clean_jid.len() - 8..]
    } else if clean_jid.is_empty() {
        "id"
    } else {
        &clean_jid
    };
    format!("{safe_name}_{short_jid}")
}

pub async fn run_chat_export<FM, FT>(
    chat: &ChatSummary,
    store: &WaStore,
    config: &AppConfig,
    session: Option<&Arc<WhatsAppSession>>,
    opts: &ExportOptions,
    on_media_progress: FM,
    on_transcribe_progress: FT,
) -> Result<ExportOutput>
where
    FM: Fn(usize, usize) + Send + Sync + 'static,
    FT: Fn(usize, usize, &str) + Send + Sync + 'static,
{
    let stored_messages = store.get_messages(&chat.jid, opts.since_ts, opts.until_ts)?;

    let export_dir = config.out_dir.join(build_export_folder_name(chat));
    fs::create_dir_all(&export_dir)?;

    // 1. Download media
    let mut known_errors = store.gone_media(&chat.jid)?;
    known_errors.extend(opts.known_errors.clone());
    let media_map: HashMap<String, MediaDownloadResult> = if opts.include_media {
        download_chat_media(
            &stored_messages,
            &export_dir,
            session,
            store,
            &known_errors,
            6,
            on_media_progress,
        )
        .await
    } else {
        HashMap::new()
    };

    // 2. Transcribe voice notes, audio, and video
    let mut transcripts: HashMap<String, ExportedTranscript> = HashMap::new();
    let mut transcript_errors: HashMap<String, String> = HashMap::new();
    let engine = config.transcribe.effective_engine();

    if engine == TranscribeMode::Off {
        // Nothing new is transcribed, but exporting again must not lose existing transcripts
        for m in stored_messages.iter().filter(|m| m.kind.is_transcribable()) {
            if let Some(path) = media_map.get(&m.msg_id).and_then(|d| d.absolute_path.as_ref())
                && let Some((text, language, model)) =
                    store.latest_transcript(&hash_file_sha256(path)?)?
            {
                transcripts.insert(
                    m.msg_id.clone(),
                    ExportedTranscript { text, language, model: Some(model) },
                );
            }
        }
    } else if opts.include_media {
        let targets: Vec<_> = stored_messages
            .iter()
            .filter_map(|m| {
                if !m.kind.is_transcribable() {
                    return None;
                }
                let dl = media_map.get(&m.msg_id)?;
                let abs = dl.absolute_path.clone()?;
                let fname = dl.filename.clone().unwrap_or_default();
                Some((m.msg_id.clone(), m.kind, abs, fname))
            })
            .collect();

        let total = targets.len();
        if total > 0 {
            let concurrency = if engine == TranscribeMode::Api { 3 } else { 1 };
            let sem = Arc::new(Semaphore::new(concurrency));
            let http = Arc::new(http_client()?);
            let unreachable = Arc::new(AtomicBool::new(false));
            let on_tr = Arc::new(on_transcribe_progress);
            let done_ctr = Arc::new(AtomicUsize::new(0));

            on_tr(0, total, "");
            let mut tasks = JoinSet::new();
            for (msg_id, kind, abs_path, fname) in targets {
                let sem = Arc::clone(&sem);
                let http = Arc::clone(&http);
                let cfg = config.transcribe.clone();
                let store_c = store.clone();
                let on_tr = Arc::clone(&on_tr);
                let done_ctr = Arc::clone(&done_ctr);
                let unreachable = Arc::clone(&unreachable);

                tasks.spawn(async move {
                    let _permit = sem.acquire().await.expect("semaphore closed");
                    let res = if unreachable.load(Ordering::Relaxed) {
                        // Do not wait for a timeout per file when the server is off
                        cached_transcript(&abs_path, &cfg, &store_c).and_then(|hit| {
                            hit.map(Some)
                                .ok_or_else(|| anyhow!("transcription server is unreachable"))
                        })
                    } else {
                        transcribe_media_file(&http, &abs_path, kind, &cfg, Some(&store_c)).await
                    };
                    if res.as_ref().is_err_and(is_server_unreachable) {
                        unreachable.store(true, Ordering::Relaxed);
                    }
                    let done = done_ctr.fetch_add(1, Ordering::Relaxed) + 1;
                    on_tr(done, total, &fname);
                    (msg_id, res)
                });
            }

            while let Some(finished) = tasks.join_next().await {
                if let Ok((msg_id, res)) = finished {
                    match res {
                        Ok(Some(tr)) if !tr.text.is_empty() => {
                            transcripts.insert(
                                msg_id,
                                ExportedTranscript {
                                    text: tr.text,
                                    language: tr.language,
                                    model: Some(tr.model),
                                },
                            );
                        }
                        Ok(_) => {}
                        Err(e) => {
                            transcript_errors.insert(msg_id, format!("{e:#}"));
                        }
                    }
                }
            }
        }
    }

    // 3. Build ExportedMessage records
    let mut media_count = 0usize;
    let mut transcript_count = 0usize;
    let mut exported_messages = Vec::with_capacity(stored_messages.len());

    let aliases = store.chat_aliases(&chat.jid)?;
    let transcript_failures = Failures::collect(
        stored_messages.iter().filter_map(|m| transcript_errors.get(&m.msg_id)),
    );

    for m in &stored_messages {
        let sender_name = if m.from_me {
            tr!("You", "Tú").to_string()
        } else if !chat.is_group {
            chat.display_name.clone()
        } else {
            let jid_ref = m.sender_jid.as_deref().unwrap_or(&m.chat_jid);
            store.resolve_contact_name(Some(jid_ref), m.push_name.as_deref())
        };

        let quoted = match (&m.quoted_msg_id, &m.quoted_text) {
            (Some(qid), Some(qtext)) => Some(ExportedQuote {
                id: qid.clone(),
                sender_name: m
                    .quoted_sender_jid
                    .as_deref()
                    .map(|j| {
                        if !chat.is_group && aliases.contains(j) {
                            chat.display_name.clone()
                        } else {
                            store.resolve_contact_name(Some(j), None)
                        }
                    }),
                text: qtext.clone(),
            }),
            _ => None,
        };

        let (media, media_error) = match media_map.get(&m.msg_id) {
            Some(dl) if dl.relative_path.is_some() && dl.filename.is_some() => {
                media_count += 1;
                (
                    Some(ExportedMedia {
                        relative_path: dl.relative_path.clone().unwrap(),
                        filename: dl.filename.clone().unwrap(),
                        original_name: m.media_filename.clone(),
                        mime_type: m.media_mime.clone(),
                        duration_seconds: m.media_seconds,
                        size_bytes: dl.size_bytes,
                    }),
                    None,
                )
            }
            Some(dl) if dl.error.is_some() => (None, dl.error.clone()),
            _ => (None, None),
        };

        let transcript = transcripts.remove(&m.msg_id);
        if transcript.is_some() {
            transcript_count += 1;
        }
        let transcript_error = transcript_errors.remove(&m.msg_id);

        exported_messages.push(ExportedMessage {
            id: m.msg_id.clone(),
            timestamp: m.timestamp,
            from_me: m.from_me,
            sender_jid: m.sender_jid.clone(),
            sender_name,
            kind: m.kind,
            text: m.text.clone(),
            caption: m.caption.clone(),
            quoted,
            media,
            media_error,
            transcript,
            transcript_error,
        });
    }

    let media_failures =
        Failures::collect(exported_messages.iter().filter_map(|m| m.media_error.as_ref()));

    let media_errors = exported_messages
        .iter()
        .filter_map(|m| Some((m.id.clone(), m.media_error.clone()?)))
        .collect();

    let timestamps: Vec<i64> = exported_messages
        .iter()
        .map(|m| m.timestamp)
        .filter(|&t| t > 0)
        .collect();
    let date_range = match (timestamps.first(), timestamps.last()) {
        (Some(&first_ts), Some(&last_ts)) => Some(DateRange { first_ts, last_ts }),
        _ => None,
    };

    let meta = ExportMeta {
        chat_jid: chat.jid.clone(),
        chat_name: chat.display_name.clone(),
        phone_number: chat.phone_number.clone(),
        is_group: chat.is_group,
        exported_at: chrono::Utc::now().to_rfc3339(),
        message_count: exported_messages.len(),
        media_count,
        transcript_count,
        date_range,
    };

    // 4. Write output files
    let json_path = export_dir.join("messages.json");
    let json_bytes = serde_json::to_vec_pretty(&JsonArchive {
        meta: &meta,
        messages: &exported_messages,
    })?;
    fs::write(&json_path, json_bytes)?;

    let markdown_path = if opts.include_markdown {
        let p = export_dir.join("chat.md");
        fs::write(&p, markdown::render_markdown(&meta, &exported_messages))?;
        Some(p)
    } else {
        None
    };

    let html_path = if opts.include_html {
        let p = export_dir.join("index.html");
        fs::write(&p, html::render_html_viewer(&meta, &exported_messages))?;
        Some(p)
    } else {
        None
    };

    Ok(ExportOutput {
        export_dir,
        html_path,
        markdown_path,
        json_path,
        meta,
        media_failures,
        media_errors,
        transcript_failures,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failures_are_grouped_by_reason() {
        let errors = ["expired", "no answer", "expired"].map(String::from);
        let Failures(reasons) = Failures::collect(errors.iter());
        assert_eq!(reasons, [(2, "expired".to_string()), (1, "no answer".to_string())]);
    }
}
