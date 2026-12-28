//! Finds messages in all the saved chats: what was written, file names, and what was said in
//! voice notes and videos that have a transcript.

use anyhow::Result;
use chrono::{DateTime, Local, Utc};
use serde::Serialize;
use waproto::protobuf::Message as _;
use waproto::whatsapp as wa;

use crate::lang::tr;
use crate::parser::extract_media_ref;
use crate::store::{WaStore, fold_for_search};
use crate::types::{ChatSummary, MessageKind, StoredMessage};

#[derive(Default)]
pub struct Search {
    /// All of them have to be in the message, in any order.
    pub words: Vec<String>,
    pub since: Option<i64>,
    pub until: Option<i64>,
    pub limit: Option<usize>,
    /// Messages to include before and after each match.
    pub context: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ChatInfo {
    /// Works as the name of a chat in any command, and it is never repeated.
    pub id: String,
    /// None when WhatsApp gave only the number.
    pub name: Option<String>,
    pub phone: Option<String>,
    pub is_group: bool,
    pub archived: bool,
    pub messages: usize,
    pub files: usize,
    pub last_message: Option<String>,
}

impl From<&ChatSummary> for ChatInfo {
    fn from(chat: &ChatSummary) -> Self {
        Self {
            id: chat.jid.clone(),
            name: chat.has_name().then(|| chat.display_name.clone()),
            phone: chat.phone_number.clone(),
            is_group: chat.is_group,
            archived: chat.archived,
            messages: chat.message_count,
            files: chat.media_count,
            last_message: (chat.last_message_ts > 0).then(|| date(chat.last_message_ts)),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Line {
    pub id: String,
    #[serde(skip)]
    pub timestamp: i64,
    pub date: String,
    pub from_me: bool,
    pub sender: String,
    pub kind: MessageKind,
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub transcript: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Match {
    pub chat_id: String,
    pub chat: String,
    #[serde(flatten)]
    pub message: Line,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub before: Vec<Line>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub after: Vec<Line>,
}

pub struct Results {
    /// The newest first.
    pub matches: Vec<Match>,
    /// Including those over the limit.
    pub total: usize,
}

fn date(ts: i64) -> String {
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&Local).to_rfc3339())
        .unwrap_or_default()
}

impl Search {
    pub fn run(&self, store: &WaStore, chats: &[ChatSummary]) -> Result<Results> {
        let words: Vec<String> = self
            .words
            .iter()
            .flat_map(|text| text.split_whitespace())
            .map(fold_for_search)
            .filter(|word| !word.is_empty())
            .collect();
        anyhow::ensure!(!words.is_empty(), "nothing to search for");
        let transcripts = store.transcripts_by_file()?;
        let said = |message: &StoredMessage| -> Option<&String> {
            if transcripts.is_empty() || !message.kind.is_transcribable() {
                return None;
            }
            let proto = wa::Message::decode(&mut message.raw_proto.as_slice()).ok()?;
            transcripts.get(&hex::encode(extract_media_ref(&proto)?.file_sha256?))
        };

        // Only where they are, until it is known which ones are the newest
        let mut found = Vec::new();
        for (c, chat) in chats.iter().enumerate() {
            // Notices of WhatsApp are not part of the conversation
            let mut messages = store.get_messages(&chat.jid, None, None)?;
            messages.retain(|m| m.kind != MessageKind::System);
            let matches: Vec<usize> = (0..messages.len())
                .filter(|&i| {
                    let m = &messages[i];
                    if self.since.is_some_and(|ts| m.timestamp < ts)
                        || self.until.is_some_and(|ts| m.timestamp > ts)
                    {
                        return false;
                    }
                    let parts = [&m.text, &m.caption, &m.media_filename, &said(m).cloned()];
                    let all: Vec<&str> = parts.into_iter().flatten().map(String::as_str).collect();
                    let all = fold_for_search(&all.join("\n"));
                    words.iter().all(|word| all.contains(word))
                })
                .collect();
            for i in matches {
                let near = |range: std::ops::Range<usize>| -> Vec<Line> {
                    messages[range].iter().map(|m| line(store, chat, m, said(m))).collect()
                };
                found.push((c, Match {
                    chat_id: chat.jid.clone(),
                    chat: chat.display_name.clone(),
                    message: line(store, chat, &messages[i], said(&messages[i])),
                    before: near(i.saturating_sub(self.context)..i),
                    after: near(i + 1..(i + 1 + self.context).min(messages.len())),
                }));
            }
        }
        let total = found.len();
        found.sort_by_key(|(chat, m)| (std::cmp::Reverse(m.message.timestamp), *chat));
        found.truncate(self.limit.unwrap_or(usize::MAX));
        Ok(Results { matches: found.into_iter().map(|(_, m)| m).collect(), total })
    }
}

fn line(store: &WaStore, chat: &ChatSummary, m: &StoredMessage, said: Option<&String>) -> Line {
    let sender = if m.from_me {
        tr!("You", "Tú").to_string()
    } else if !chat.is_group {
        chat.display_name.clone()
    } else {
        let jid = m.sender_jid.as_deref().unwrap_or(&m.chat_jid);
        store.resolve_contact_name(Some(jid), m.push_name.as_deref())
    };
    Line {
        id: m.msg_id.clone(),
        timestamp: m.timestamp,
        date: date(m.timestamp),
        from_me: m.from_me,
        sender,
        kind: m.kind,
        text: m.text.clone().or_else(|| m.caption.clone()),
        file: m.media_filename.clone(),
        transcript: said.cloned(),
    }
}

impl std::fmt::Display for Line {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let time = DateTime::<Utc>::from_timestamp(self.timestamp, 0)
            .map(|d| d.with_timezone(&Local).format("%Y-%m-%d %H:%M").to_string())
            .unwrap_or_default();
        write!(f, "{time}  {}:", one_line(&self.sender))?;
        if self.kind != MessageKind::Text {
            write!(f, " [{}]", self.kind.as_str())?;
        }
        for part in [&self.file, &self.text, &self.transcript].into_iter().flatten() {
            write!(f, " {}", one_line(part))?;
        }
        Ok(())
    }
}

/// Other people wrote this: without control characters, which could change the terminal.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ").replace(char::is_control, "")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(id: &str, ts: i64, kind: MessageKind, text: Option<&str>) -> StoredMessage {
        StoredMessage {
            chat_jid: "1@g.us".into(),
            msg_id: id.into(),
            sender_jid: Some("7@lid".into()),
            push_name: Some("Ana".into()),
            from_me: false,
            timestamp: ts,
            kind,
            text: text.map(Into::into),
            caption: None,
            has_media: kind != MessageKind::Text,
            media_mime: None,
            media_filename: None,
            media_seconds: None,
            quoted_msg_id: None,
            quoted_sender_jid: None,
            quoted_text: None,
            raw_proto: Vec::new(),
        }
    }

    #[test]
    fn finds_words_in_messages_files_and_transcripts() {
        let store = WaStore::open_in_memory().unwrap();
        let mut voice = message("voice", 300, MessageKind::Voice, None);
        let mut audio = wa::message::AudioMessage::default();
        audio.file_sha256 = Some(vec![7; 32].into());
        let mut proto = wa::Message::default();
        proto.audio_message = Some(audio).into();
        voice.raw_proto = proto.encode_to_vec();
        store.save_transcript(&format!("{}:es", hex::encode([7; 32])), "La dirección es Reforma 12", "small", None).unwrap();
        let mut document = message("file", 400, MessageKind::Document, None);
        document.media_filename = Some("Dirección nueva.pdf".into());
        store
            .upsert_messages(&[
                message("old", 100, MessageKind::Text, Some("¿Cuál es tu DIRECCIÓN?\n\u{1b}[31mrojo")),
                message("other", 200, MessageKind::Text, Some("nos vemos")),
                voice,
                document,
                message("notice", 500, MessageKind::System, Some("[System event #direccion]")),
            ])
            .unwrap();
        let chats = store.list_chats().unwrap();
        let ids = |search: Search| {
            let results = search.run(&store, &chats).unwrap();
            (results.matches.iter().map(|m| m.message.id.clone()).collect::<Vec<_>>(), results.total)
        };
        let words = |text: &str| Search { words: vec![text.into()], ..Search::default() };

        assert_eq!(ids(words("direccion")), (vec!["file".into(), "voice".into(), "old".into()], 3));
        assert_eq!(ids(words("reforma dirección")).0, ["voice"], "all the words, in any order");
        assert_eq!(ids(Search { limit: Some(1), ..words("direccion") }), (vec!["file".into()], 3));
        assert_eq!(ids(Search { since: Some(200), until: Some(300), ..words("direccion") }).0, ["voice"]);
        assert!(words(" ").run(&store, &chats).is_err());

        let results = Search { context: 1, ..words("cual") }.run(&store, &chats).unwrap();
        let found = &results.matches[0];
        assert!(found.before.is_empty() && found.after[0].id == "other");
        let shown = found.message.to_string();
        assert!(shown.ends_with("Ana: ¿Cuál es tu DIRECCIÓN? [31mrojo"), "{shown:?}");
        let json = serde_json::to_value(found).unwrap();
        assert_eq!((&json["sender"], &json["kind"]), (&"Ana".into(), &"text".into()));
        assert_eq!(json["after"][0]["text"], "nos vemos");
    }
}
