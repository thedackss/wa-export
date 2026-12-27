use wacore::download::{Downloadable, MediaType};
use waproto::protobuf::Message as ProtoMessage;
use waproto::whatsapp as wa;

use crate::types::{MessageKind, StoredMessage};

pub fn normalize_jid(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some((user_part, server)) = trimmed.split_once('@') {
        let clean_user = user_part.split(':').next().unwrap_or(user_part);
        format!("{clean_user}@{server}")
    } else {
        trimmed.to_string()
    }
}

pub fn is_group_jid(jid: &str) -> bool {
    jid.ends_with("@g.us")
}

pub fn jid_to_phone(jid: &str) -> Option<String> {
    let norm = normalize_jid(jid);
    let (user, server) = norm.split_once('@')?;
    if (server == "s.whatsapp.net" || server == "c.us")
        && !user.is_empty()
        && user != "0" // WhatsApp's own official account
        && user.chars().all(|c| c.is_ascii_digit())
    {
        Some(format!("+{user}"))
    } else {
        None
    }
}

/// Unwraps envelopes (ephemeral, view-once, edited, ...) down to the message they carry.
pub fn unwrap_message(msg: &wa::Message) -> &wa::Message {
    let mut cur = msg;
    for _ in 0..6 {
        if let Some(inner) = cur
            .ephemeral_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .view_once_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .view_once_message_v2
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .view_once_message_v2_extension
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .document_with_caption_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .edited_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .group_mentioned_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .associated_child_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .lottie_sticker_message
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        if let Some(inner) = cur
            .poll_creation_message_v4
            .as_option()
            .and_then(|f| f.message.as_option())
        {
            cur = inner;
            continue;
        }
        break;
    }
    cur
}

fn summarize_quoted_message(msg: &wa::Message) -> Option<String> {
    let m = unwrap_message(msg);
    if let Some(t) = m.conversation.as_deref().filter(|s| !s.is_empty()) {
        return Some(t.to_string());
    }
    if let Some(ext) = m.extended_text_message.as_option()
        && let Some(t) = ext.text.as_deref().filter(|s| !s.is_empty())
    {
        return Some(t.to_string());
    }
    if let Some(img) = m.image_message.as_option() {
        return Some(
            img.caption
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|c| format!("[Photo] {c}"))
                .unwrap_or_else(|| "[Photo]".to_string()),
        );
    }
    if let Some(vid) = m.video_message.as_option().or(m.ptv_message.as_option()) {
        return Some(
            vid.caption
                .as_deref()
                .filter(|s| !s.is_empty())
                .map(|c| format!("[Video] {c}"))
                .unwrap_or_else(|| "[Video]".to_string()),
        );
    }
    if m.audio_message.is_set() {
        return Some("[Audio]".to_string());
    }
    if let Some(doc) = m.document_message.as_option() {
        let name = doc.file_name.as_deref().unwrap_or("Document");
        return Some(format!("[File: {name}]"));
    }
    if m.sticker_message.is_set() {
        return Some("[Sticker]".to_string());
    }
    if m.location_message.is_set() || m.live_location_message.is_set() {
        return Some("[Location]".to_string());
    }
    None
}

fn extract_quote(ctx: Option<&wa::ContextInfo>) -> (Option<String>, Option<String>, Option<String>) {
    let Some(c) = ctx else {
        return (None, None, None);
    };
    let id = c.stanza_id.clone().filter(|s| !s.is_empty());
    let sender = c.participant.as_deref().map(normalize_jid);
    let text = c
        .quoted_message
        .as_option()
        .and_then(summarize_quoted_message);
    (id, sender, text)
}

/// Body text of the interactive formats businesses and bots send.
fn business_message_text(m: &wa::Message) -> Option<String> {
    let template = m
        .template_message
        .as_option()
        .and_then(|t| t.hydrated_template.as_option())
        .and_then(|t| t.hydrated_content_text.clone());
    let buttons = || m.buttons_message.as_option().and_then(|b| b.content_text.clone());
    let list = || {
        m.list_message
            .as_option()
            .and_then(|l| l.description.clone().or_else(|| l.title.clone()))
    };
    let interactive = || {
        m.interactive_message
            .as_option()
            .and_then(|i| i.body.as_option())
            .and_then(|b| b.text.clone())
    };
    template
        .or_else(buttons)
        .or_else(list)
        .or_else(interactive)
        .filter(|s| !s.is_empty())
}

pub fn parse_message_parts(
    chat_jid: &str,
    msg_id: &str,
    sender_jid: Option<&str>,
    push_name: Option<&str>,
    from_me: bool,
    timestamp: i64,
    wa_msg: &wa::Message,
) -> Option<StoredMessage> {
    let chat_norm = normalize_jid(chat_jid);
    if chat_norm == "status@broadcast" || chat_norm.ends_with("@newsletter") {
        return None;
    }

    let inner = unwrap_message(wa_msg);

    // Ignore pure protocol/sync/reaction housekeeping messages. A sender key distribution
    // is not one of them: it can ride along with a real group message, and when it comes
    // alone the message has no content and falls through to `None` below.
    if inner.protocol_message.is_set()
        || inner.reaction_message.is_set()
        || inner.enc_reaction_message.is_set()
    {
        return None;
    }

    let kind;
    let mut text: Option<String> = None;
    let mut caption: Option<String> = None;
    let mut has_media = false;
    let mut media_mime: Option<String> = None;
    let mut media_filename: Option<String> = None;
    let mut media_seconds: Option<u32> = None;
    let mut ctx_info: Option<&wa::ContextInfo> = None;

    if let Some(conv) = inner.conversation.as_deref() {
        kind = MessageKind::Text;
        text = Some(conv.to_string());
    } else if let Some(ext) = inner.extended_text_message.as_option() {
        kind = MessageKind::Text;
        text = ext.text.clone();
        ctx_info = ext.context_info.as_option();
    } else if let Some(img) = inner.image_message.as_option() {
        kind = MessageKind::Image;
        caption = img.caption.clone().filter(|s| !s.is_empty());
        has_media = true;
        media_mime = img
            .mimetype
            .clone()
            .or_else(|| Some("image/jpeg".to_string()));
        ctx_info = img.context_info.as_option();
    } else if let Some(vid) = inner
        .video_message
        .as_option()
        .or(inner.ptv_message.as_option())
    {
        kind = MessageKind::Video;
        caption = vid.caption.clone().filter(|s| !s.is_empty());
        has_media = true;
        media_mime = vid
            .mimetype
            .clone()
            .or_else(|| Some("video/mp4".to_string()));
        media_seconds = vid.seconds;
        ctx_info = vid.context_info.as_option();
    } else if let Some(aud) = inner.audio_message.as_option() {
        kind = if aud.ptt.unwrap_or(false) {
            MessageKind::Voice
        } else {
            MessageKind::Audio
        };
        has_media = true;
        media_mime = aud
            .mimetype
            .clone()
            .or_else(|| Some("audio/ogg; codecs=opus".to_string()));
        media_seconds = aud.seconds;
        ctx_info = aud.context_info.as_option();
    } else if let Some(doc) = inner.document_message.as_option() {
        kind = MessageKind::Document;
        caption = doc.caption.clone().filter(|s| !s.is_empty());
        has_media = true;
        media_mime = doc
            .mimetype
            .clone()
            .or_else(|| Some("application/octet-stream".to_string()));
        media_filename = doc.file_name.clone().filter(|s| !s.is_empty());
        ctx_info = doc.context_info.as_option();
    } else if let Some(stk) = inner.sticker_message.as_option() {
        kind = MessageKind::Sticker;
        has_media = true;
        media_mime = stk
            .mimetype
            .clone()
            .or_else(|| Some("image/webp".to_string()));
        ctx_info = stk.context_info.as_option();
    } else if let Some(loc) = inner.location_message.as_option() {
        kind = MessageKind::Location;
        let mut parts = Vec::new();
        if let Some(n) = loc.name.as_deref().filter(|s| !s.is_empty()) {
            parts.push(n.to_string());
        }
        if let Some(a) = loc.address.as_deref().filter(|s| !s.is_empty()) {
            parts.push(a.to_string());
        }
        if let (Some(lat), Some(lng)) = (loc.degrees_latitude, loc.degrees_longitude) {
            parts.push(format!("https://maps.google.com/?q={lat},{lng}"));
        }
        text = Some(if parts.is_empty() {
            "[Location]".to_string()
        } else {
            parts.join(" - ")
        });
        ctx_info = loc.context_info.as_option();
    } else if let Some(loc) = inner.live_location_message.as_option() {
        kind = MessageKind::Location;
        if let (Some(lat), Some(lng)) = (loc.degrees_latitude, loc.degrees_longitude) {
            text = Some(format!(
                "Live location: https://maps.google.com/?q={lat},{lng}"
            ));
        } else {
            text = Some("[Live location]".to_string());
        }
        ctx_info = loc.context_info.as_option();
    } else if let Some(c) = inner.contact_message.as_option() {
        kind = MessageKind::Contact;
        let name = c.display_name.as_deref().unwrap_or("Unknown");
        text = Some(format!("Contact: {name}"));
    } else if let Some(c) = inner.contacts_array_message.as_option() {
        kind = MessageKind::Contact;
        let name = c.display_name.as_deref().unwrap_or("Multiple contacts");
        text = Some(format!("Contacts: {name}"));
    } else if let Some(poll) = inner
        .poll_creation_message
        .as_option()
        .or(inner.poll_creation_message_v2.as_option())
        .or(inner.poll_creation_message_v3.as_option())
        .or(inner.poll_creation_message_v5.as_option())
        .or(inner.poll_creation_message_v6.as_option())
    {
        kind = MessageKind::Poll;
        let title = poll.name.as_deref().unwrap_or("Poll");
        let opts: Vec<String> = poll
            .options
            .iter()
            .filter_map(|o| o.option_name.as_deref())
            .map(|o| format!("- {o}"))
            .collect();
        text = Some(if opts.is_empty() {
            format!("Poll: {title}")
        } else {
            format!("Poll: {title}\n{}", opts.join("\n"))
        });
    } else if let Some(event) = inner.event_message.as_option() {
        kind = MessageKind::Text;
        let name = event.name.as_deref().unwrap_or("Untitled");
        text = Some(match event.description.as_deref().filter(|s| !s.is_empty()) {
            Some(d) => format!("Event: {name}\n{d}"),
            None => format!("Event: {name}"),
        });
    } else if let Some(body) = business_message_text(inner) {
        kind = MessageKind::Text;
        text = Some(body);
    } else {
        return None;
    }

    let (quoted_msg_id, quoted_sender_jid, quoted_text) = extract_quote(ctx_info);
    let raw_proto = if has_media {
        wa_msg.encode_to_vec()
    } else {
        Vec::new()
    };

    Some(StoredMessage {
        chat_jid: chat_norm,
        msg_id: msg_id.to_string(),
        sender_jid: sender_jid.map(normalize_jid),
        push_name: push_name.map(|s| s.to_string()).filter(|s| !s.is_empty()),
        from_me,
        timestamp,
        kind,
        text,
        caption,
        has_media,
        media_mime,
        media_filename,
        media_seconds,
        quoted_msg_id,
        quoted_sender_jid,
        quoted_text,
        raw_proto,
    })
}

pub fn parse_web_message_info(
    fallback_chat_jid: &str,
    info: &wa::WebMessageInfo,
) -> Option<StoredMessage> {
    let key = &info.key;
    let chat_jid = key
        .remote_jid
        .as_deref()
        .filter(|s| !s.is_empty())
        .unwrap_or(fallback_chat_jid);
    let msg_id = key.id.as_deref().filter(|s| !s.is_empty())?;
    let from_me = key.from_me.unwrap_or(false);
    let sender = key
        .participant
        .as_deref()
        .or(info.participant.as_deref())
        .or(if from_me { None } else { Some(chat_jid) });
    let timestamp = info.message_timestamp.unwrap_or(0) as i64;
    let push_name = info.push_name.as_deref();

    if let Some(wa_msg) = info.message.as_option() {
        return parse_message_parts(
            chat_jid, msg_id, sender, push_name, from_me, timestamp, wa_msg,
        );
    }

    if let Some(stub) = info.message_stub_type {
        let params = info.message_stub_parameters.join(", ");
        let label = if params.is_empty() {
            format!("[System event #{stub:?}]")
        } else {
            format!("[System event #{stub:?}: {params}]")
        };
        return Some(StoredMessage {
            chat_jid: normalize_jid(chat_jid),
            msg_id: msg_id.to_string(),
            sender_jid: sender.map(normalize_jid),
            push_name: push_name.map(|s| s.to_string()),
            from_me,
            timestamp,
            kind: MessageKind::System,
            text: Some(label),
            caption: None,
            has_media: false,
            media_mime: None,
            media_filename: None,
            media_seconds: None,
            quoted_msg_id: None,
            quoted_sender_jid: None,
            quoted_text: None,
            raw_proto: Vec::new(),
        });
    }

    None
}

pub struct MediaRef<'a> {
    pub downloadable: &'a dyn Downloadable,
    pub media_key: Option<&'a [u8]>,
    pub file_sha256: Option<&'a [u8]>,
    pub file_length: u64,
    pub media_type: MediaType,
}

pub fn extract_media_ref(wa_msg: &wa::Message) -> Option<MediaRef<'_>> {
    let inner = unwrap_message(wa_msg);
    if let Some(m) = inner.image_message.as_option() {
        return Some(MediaRef {
            downloadable: m,
            media_key: m.media_key.as_deref(),
            file_sha256: m.file_sha256.as_deref(),
            file_length: m.file_length.unwrap_or(0),
            media_type: MediaType::Image,
        });
    }
    if let Some(m) = inner
        .video_message
        .as_option()
        .or(inner.ptv_message.as_option())
    {
        return Some(MediaRef {
            downloadable: m,
            media_key: m.media_key.as_deref(),
            file_sha256: m.file_sha256.as_deref(),
            file_length: m.file_length.unwrap_or(0),
            media_type: MediaType::Video,
        });
    }
    if let Some(m) = inner.audio_message.as_option() {
        return Some(MediaRef {
            downloadable: m,
            media_key: m.media_key.as_deref(),
            file_sha256: m.file_sha256.as_deref(),
            file_length: m.file_length.unwrap_or(0),
            media_type: MediaType::Audio,
        });
    }
    if let Some(m) = inner.document_message.as_option() {
        return Some(MediaRef {
            downloadable: m,
            media_key: m.media_key.as_deref(),
            file_sha256: m.file_sha256.as_deref(),
            file_length: m.file_length.unwrap_or(0),
            media_type: MediaType::Document,
        });
    }
    if let Some(m) = inner.sticker_message.as_option() {
        return Some(MediaRef {
            downloadable: m,
            media_key: m.media_key.as_deref(),
            file_sha256: m.file_sha256.as_deref(),
            file_length: m.file_length.unwrap_or(0),
            media_type: MediaType::Sticker,
        });
    }
    None
}
