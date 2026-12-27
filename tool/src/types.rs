use serde::{Deserialize, Serialize};

use crate::lang::tr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MessageKind {
    Text,
    Image,
    Video,
    Audio,
    Voice,
    Document,
    Sticker,
    Location,
    Contact,
    Poll,
    System,
    Unknown,
}

impl MessageKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Image => "image",
            Self::Video => "video",
            Self::Audio => "audio",
            Self::Voice => "voice",
            Self::Document => "document",
            Self::Sticker => "sticker",
            Self::Location => "location",
            Self::Contact => "contact",
            Self::Poll => "poll",
            Self::System => "system",
            Self::Unknown => "unknown",
        }
    }

    pub fn from_str(s: &str) -> Self {
        match s {
            "text" => Self::Text,
            "image" => Self::Image,
            "video" => Self::Video,
            "audio" => Self::Audio,
            "voice" => Self::Voice,
            "document" => Self::Document,
            "sticker" => Self::Sticker,
            "location" => Self::Location,
            "contact" => Self::Contact,
            "poll" => Self::Poll,
            "system" => Self::System,
            _ => Self::Unknown,
        }
    }

    pub fn is_transcribable(&self) -> bool {
        matches!(self, Self::Voice | Self::Audio | Self::Video)
    }
}

#[derive(Debug, Clone)]
pub struct ChatSummary {
    pub jid: String,
    pub display_name: String,
    pub phone_number: Option<String>,
    pub is_group: bool,
    pub message_count: usize,
    pub media_count: usize,
    pub last_message_ts: i64,
    pub archived: bool,
    /// Has something other than automatic notices such as "messages are encrypted".
    pub has_conversation: bool,
}

impl ChatSummary {
    /// Whether WhatsApp gave a name, and not only the number.
    pub fn has_name(&self) -> bool {
        self.phone_number.as_deref() != Some(self.display_name.as_str())
    }

    pub fn phone_label(&self) -> &str {
        match &self.phone_number {
            _ if self.is_group => tr!("group", "grupo"),
            Some(phone) => phone,
            None => "-",
        }
    }

    /// Name on one line, without control characters that could affect the terminal.
    pub fn name_label(&self) -> String {
        if !self.has_name() {
            return tr!("(no name)", "(sin nombre)").to_string();
        }
        let words: Vec<_> = self.display_name.split_whitespace().collect();
        words.join(" ").replace(char::is_control, "")
    }

    /// WhatsApp also syncs threads without a single message, which the phone does not list.
    pub fn is_listed_on_phone(&self) -> bool {
        self.has_conversation || self.archived || self.is_group
    }
}

#[derive(Debug, Clone)]
pub struct StoredMessage {
    pub chat_jid: String,
    pub msg_id: String,
    pub sender_jid: Option<String>,
    pub push_name: Option<String>,
    pub from_me: bool,
    pub timestamp: i64,
    pub kind: MessageKind,
    pub text: Option<String>,
    pub caption: Option<String>,
    pub has_media: bool,
    pub media_mime: Option<String>,
    pub media_filename: Option<String>,
    pub media_seconds: Option<u32>,
    pub quoted_msg_id: Option<String>,
    pub quoted_sender_jid: Option<String>,
    pub quoted_text: Option<String>,
    pub raw_proto: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TranscriptResult {
    pub text: String,
    pub language: Option<String>,
    pub model: String,
    pub engine: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedQuote {
    pub id: String,
    pub sender_name: Option<String>,
    pub text: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedMedia {
    pub relative_path: String,
    pub filename: String,
    /// Name the sender's file had; `filename` is the sanitized one on disk.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub original_name: Option<String>,
    pub mime_type: Option<String>,
    pub duration_seconds: Option<u32>,
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedTranscript {
    pub text: String,
    pub language: Option<String>,
    pub model: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportedMessage {
    pub id: String,
    pub timestamp: i64,
    pub from_me: bool,
    pub sender_jid: Option<String>,
    pub sender_name: String,
    pub kind: MessageKind,
    pub text: Option<String>,
    pub caption: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quoted: Option<ExportedQuote>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media: Option<ExportedMedia>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub media_error: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<ExportedTranscript>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DateRange {
    pub first_ts: i64,
    pub last_ts: i64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ExportMeta {
    pub chat_jid: String,
    pub chat_name: String,
    pub phone_number: Option<String>,
    pub is_group: bool,
    pub exported_at: String,
    pub message_count: usize,
    pub media_count: usize,
    pub transcript_count: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub date_range: Option<DateRange>,
}
