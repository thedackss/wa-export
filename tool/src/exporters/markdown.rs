use chrono::{DateTime, Local, Utc};

use crate::types::{ExportMeta, ExportedMessage, MessageKind};

fn format_date_heading(ts: i64) -> String {
    if ts <= 0 {
        return "Unknown Date".to_string();
    }
    let dt = DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&Local))
        .unwrap_or_else(|| Local::now());
    dt.format("%Y-%m-%d").to_string()
}

fn format_time(ts: i64) -> String {
    if ts <= 0 {
        return "--:--:--".to_string();
    }
    let dt = DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&Local))
        .unwrap_or_else(|| Local::now());
    dt.format("%H:%M:%S").to_string()
}

fn format_duration(seconds: Option<u32>) -> String {
    match seconds {
        Some(s) if s > 0 => format!("{}:{:02}", s / 60, s % 60),
        _ => String::new(),
    }
}

fn escape_md_link(path: &str) -> String {
    path.replace(' ', "%20")
}

fn quote_block(text: &str) -> String {
    text.lines()
        .map(|line| format!("> {line}"))
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn render_markdown(meta: &ExportMeta, messages: &[ExportedMessage]) -> String {
    let mut lines: Vec<String> = Vec::new();

    lines.push("---".to_string());
    lines.push(format!(
        "chat: {}",
        serde_json::to_string(&meta.chat_name).unwrap_or_else(|_| "\"\"".to_string())
    ));
    lines.push(format!(
        "jid: {}",
        serde_json::to_string(&meta.chat_jid).unwrap_or_else(|_| "\"\"".to_string())
    ));
    if let Some(phone) = &meta.phone_number {
        lines.push(format!(
            "phone: {}",
            serde_json::to_string(phone).unwrap_or_else(|_| "\"\"".to_string())
        ));
    }
    lines.push(format!(
        "type: {}",
        if meta.is_group { "group" } else { "direct" }
    ));
    lines.push(format!(
        "exported_at: {}",
        serde_json::to_string(&meta.exported_at).unwrap_or_else(|_| "\"\"".to_string())
    ));
    lines.push(format!("messages: {}", meta.message_count));
    lines.push(format!("media: {}", meta.media_count));
    lines.push(format!("transcripts: {}", meta.transcript_count));
    lines.push("---".to_string());
    lines.push(String::new());

    lines.push(format!("# {}", meta.chat_name));
    lines.push(String::new());

    let mut summary_bits = Vec::new();
    if let Some(phone) = &meta.phone_number {
        summary_bits.push(format!("**Phone:** {phone}"));
    }
    summary_bits.push(format!("**Messages:** {}", meta.message_count));
    summary_bits.push(format!("**Media:** {}", meta.media_count));
    if meta.transcript_count > 0 {
        summary_bits.push(format!("**Transcripts:** {}", meta.transcript_count));
    }
    summary_bits.push(format!("**Exported:** {}", meta.exported_at));
    lines.push(summary_bits.join(" | "));
    lines.push(String::new());

    let mut current_date = String::new();

    for m in messages {
        let date_str = format_date_heading(m.timestamp);
        if date_str != current_date {
            current_date = date_str.clone();
            lines.push(format!("## {date_str}"));
            lines.push(String::new());
        }

        let time_str = format_time(m.timestamp);
        let sender_label = if m.from_me {
            format!("{} (You)", m.sender_name)
        } else {
            m.sender_name.clone()
        };
        lines.push(format!("**[{time_str}] {sender_label}**"));

        if let Some(q) = &m.quoted {
            let q_sender = q
                .sender_name
                .as_deref()
                .map(|s| format!("{s}: "))
                .unwrap_or_default();
            lines.push(quote_block(&format!("Replying to {q_sender}{}", q.text)));
            lines.push(String::new());
        }

        if let Some(media) = &m.media {
            let href = escape_md_link(&media.relative_path);
            let dur = format_duration(media.duration_seconds);
            let dur_suffix = if dur.is_empty() {
                String::new()
            } else {
                format!(" ({dur})")
            };

            match m.kind {
                MessageKind::Image | MessageKind::Sticker => {
                    let alt = if m.kind == MessageKind::Sticker {
                        "Sticker"
                    } else {
                        "Photo"
                    };
                    lines.push(format!("![{alt}]({href})"));
                }
                MessageKind::Video => {
                    lines.push(format!("[Video{dur_suffix}: {}]({href})", media.filename));
                }
                MessageKind::Voice => {
                    lines.push(format!(
                        "[Voice Note{dur_suffix}: {}]({href})",
                        media.filename
                    ));
                }
                MessageKind::Audio => {
                    lines.push(format!("[Audio{dur_suffix}: {}]({href})", media.filename));
                }
                MessageKind::Document => {
                    lines.push(format!("[Document: {}]({href})", media.filename));
                }
                _ => {
                    lines.push(format!("[Attachment: {}]({href})", media.filename));
                }
            }
        } else if let Some(err) = &m.media_error {
            lines.push(format!("*[{} unavailable: {err}]*", m.kind.as_str()));
        }

        if let Some(text) = &m.text {
            lines.push(text.clone());
        }
        if let Some(caption) = &m.caption {
            lines.push(caption.clone());
        }

        if let Some(tr) = &m.transcript
            && !tr.text.is_empty()
        {
            let lang_tag = tr
                .language
                .as_deref()
                .map(|l| format!(" ({l})"))
                .unwrap_or_default();
            lines.push(String::new());
            lines.push(quote_block(&format!("**Transcript{lang_tag}:** {}", tr.text)));
        } else if let Some(err) = &m.transcript_error {
            lines.push(String::new());
            lines.push(quote_block(&format!("*Transcription skipped: {err}*")));
        }

        lines.push(String::new());
    }

    lines.join("\n")
}
