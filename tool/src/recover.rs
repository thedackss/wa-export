//! Finds copies of media that WhatsApp's servers no longer have, by content and not by name.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use chrono::{DateTime, Local, Utc};
use sha2::{Digest, Sha256};
use waproto::protobuf::Message as _;
use waproto::whatsapp as wa;

use crate::exporters::build_export_folder_name;
use crate::media::build_media_filename;
use crate::parser::extract_media_ref;
use crate::store::WaStore;
use crate::types::{ChatSummary, MessageKind};
use crate::whatsapp::is_not_on_phone;

pub type FileHash = [u8; 32];

/// Files the exports lack, by content. One file can belong to several messages.
#[derive(Default)]
pub struct MissingFiles {
    files: HashMap<FileHash, Wanted>,
}

struct Wanted {
    size: u64,
    kind: MessageKind,
    timestamp: i64,
    destinations: Vec<PathBuf>,
    /// The phone did not say that it does not have it.
    hopeful: bool,
}

impl MissingFiles {
    /// `errors` is why each message has no file, where that is known.
    pub fn of_chats(
        store: &WaStore,
        out_dir: &Path,
        chats: &[ChatSummary],
        errors: &HashMap<String, String>,
    ) -> Result<Self> {
        let mut missing = Self::default();
        let mut hopeful = HashSet::new();
        for chat in chats {
            let folder = out_dir.join(build_export_folder_name(chat)).join("media");
            for msg in store.get_messages(&chat.jid, None, None)?.iter().filter(|m| m.has_media) {
                let path = folder.join(build_media_filename(msg));
                if path.exists() {
                    continue;
                }
                let Ok(proto) = wa::Message::decode(&mut msg.raw_proto.as_slice()) else { continue };
                if let Some(media) = extract_media_ref(&proto)
                    && let Some(hash) = media.file_sha256.and_then(|h| FileHash::try_from(h).ok())
                    && media.file_length > 0
                {
                    missing.add(hash, media.file_length, msg.kind, msg.timestamp, path);
                    // Enough with one: the same file can be in other messages
                    if !errors.get(&msg.msg_id).is_some_and(|reason| is_not_on_phone(reason)) {
                        hopeful.insert(hash);
                    }
                }
            }
        }
        for (hash, wanted) in &mut missing.files {
            wanted.hopeful = hopeful.contains(hash);
        }
        Ok(missing)
    }

    pub fn add(
        &mut self,
        hash: FileHash,
        size: u64,
        kind: MessageKind,
        timestamp: i64,
        destination: PathBuf,
    ) {
        self.files
            .entry(hash)
            .or_insert_with(|| Wanted { size, kind, timestamp, destinations: Vec::new(), hopeful: true })
            .destinations
            .push(destination);
    }

    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// How many the phone may still have.
    pub fn hopeful(&self) -> usize {
        self.files.values().filter(|wanted| wanted.hopeful).count()
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// How many of each kind are missing.
    pub fn kinds(&self) -> HashMap<&'static str, usize> {
        let mut kinds = HashMap::new();
        for wanted in self.files.values() {
            *kinds.entry(wanted.kind.as_str()).or_default() += 1;
        }
        kinds
    }

    /// Days of the messages, as WhatsApp writes them in file names: 20261207.
    pub fn days(&self) -> BTreeSet<String> {
        self.files
            .values()
            .filter_map(|wanted| DateTime::<Utc>::from_timestamp(wanted.timestamp, 0))
            .map(|date| date.with_timezone(&Local).format("%Y%m%d").to_string())
            .collect()
    }

    pub fn sizes(&self) -> HashSet<u64> {
        self.files.values().map(|w| w.size).collect()
    }

    /// Puts `file` where it was missing if its hash is one of the missing ones.
    pub fn accept(&mut self, hash: &FileHash, file: &Path) -> io::Result<bool> {
        let Some(wanted) = self.files.get(hash) else { return Ok(false) };
        for destination in &wanted.destinations {
            if let Some(folder) = destination.parent() {
                fs::create_dir_all(folder)?;
                // Under a temporary name until it is complete
                let mut copy = tempfile::Builder::new().suffix(".part").tempfile_in(folder)?;
                io::copy(&mut File::open(file)?, &mut copy)?;
                copy.persist(destination).map_err(|e| e.error)?;
            }
        }
        self.files.remove(hash);
        Ok(true)
    }

    /// Searches a folder and everything in it. The folder itself is only read.
    pub fn find_in_folder(&mut self, folder: &Path) -> Result<usize> {
        let mut found = 0;
        let mut folders = vec![folder.to_path_buf()];
        fs::read_dir(folder).with_context(|| format!("cannot open {}", folder.display()))?;
        while let Some(current) = folders.pop() {
            // Unreadable subfolders do not stop the search
            let Ok(entries) = fs::read_dir(&current) else { continue };
            for entry in entries.flatten() {
                let Ok(kind) = entry.file_type() else { continue };
                if kind.is_dir() {
                    folders.push(entry.path());
                } else if kind.is_file()
                    && let Ok(meta) = entry.metadata()
                    && self.files.values().any(|w| w.size == meta.len())
                    && let Ok(hash) = hash_file(&entry.path())
                    && self.accept(&hash, &entry.path())?
                {
                    found += 1;
                }
                if self.is_empty() {
                    return Ok(found);
                }
            }
        }
        Ok(found)
    }
}

fn hash_file(path: &Path) -> io::Result<FileHash> {
    let mut hasher = Sha256::new();
    io::copy(&mut File::open(path)?, &mut hasher)?;
    Ok(hasher.finalize().into())
}

/// Turns what a person types into a path: quotes from "copy as path" and `~`.
pub fn typed_path(text: &str) -> PathBuf {
    let text = text.trim().trim_matches(['"', '\'']);
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"));
    match (text.strip_prefix('~'), home) {
        (Some(rest), Some(home)) if rest.is_empty() || rest.starts_with(['/', '\\']) => {
            PathBuf::from(home).join(rest.trim_start_matches(['/', '\\']))
        }
        _ => PathBuf::from(text),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::StoredMessage;

    #[test]
    fn matches_by_content_and_leaves_the_folder_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let (phone, export) = (tmp.path().join("phone"), tmp.path().join("export/media"));
        fs::create_dir_all(phone.join("Voice Notes/202649")).unwrap();
        fs::write(phone.join("Voice Notes/202649/PTT-1.opus"), b"the voice").unwrap();
        // Same size, other content
        fs::write(phone.join("PTT-2.opus"), b"not voice").unwrap();

        let mut missing = MissingFiles::default();
        let hash = |bytes: &[u8]| FileHash::from(Sha256::digest(bytes));
        missing.add(hash(b"the voice"), 9, MessageKind::Voice, 1796688000, export.join("a.ogg"));
        missing.add(hash(b"the voice"), 9, MessageKind::Voice, 1796688000, export.join("b.ogg"));
        missing.add(hash(b"elsewhere"), 9, MessageKind::Voice, 1796688000, export.join("c.ogg"));
        assert_eq!(missing.len(), 2);
        assert_eq!(missing.kinds(), HashMap::from([("voice", 2)]));
        assert_eq!(missing.days().len(), 1);

        assert_eq!(missing.find_in_folder(&phone).unwrap(), 1);
        assert_eq!(missing.len(), 1);
        for name in ["a.ogg", "b.ogg"] {
            assert_eq!(fs::read(export.join(name)).unwrap(), b"the voice");
        }
        assert_eq!(fs::read_dir(&export).unwrap().count(), 2, "no partial files");
        assert!(phone.join("Voice Notes/202649/PTT-1.opus").exists());
        assert!(missing.find_in_folder(&tmp.path().join("nope")).is_err());
    }

    #[test]
    fn knows_which_files_the_phone_may_still_have() {
        let store = WaStore::open_in_memory().unwrap();
        // "again" is the same file as "gone", sent another time
        let messages: Vec<_> = [("gone", 1u8), ("again", 1), ("failed", 2), ("locked", 3), ("only gone", 4)]
            .into_iter()
            .map(|(id, content)| {
                let mut image = wa::message::ImageMessage::default();
                image.file_sha256 = Some(vec![content; 32].into());
                image.file_length = Some(9);
                let mut proto = wa::Message::default();
                proto.image_message = Some(image).into();
                StoredMessage {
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
                    raw_proto: proto.encode_to_vec(),
                }
            })
            .collect();
        store.upsert_messages(&messages).unwrap();
        let errors: HashMap<String, String> = [
            ("gone", "expired on WhatsApp's servers, and the phone no longer has the file"),
            ("again", "expired on WhatsApp's servers, and the phone did not answer in time"),
            ("failed", "expired on WhatsApp's servers, and the phone could not send it again"),
            ("locked", "the phone sent a copy locked with a key it does not share"),
            ("only gone", "the phone no longer has the file"),
        ]
        .map(|(id, reason)| (id.to_string(), reason.to_string()))
        .into();
        let chat = ChatSummary {
            jid: "1@lid".into(),
            display_name: "Ana".into(),
            phone_number: None,
            is_group: false,
            message_count: 5,
            media_count: 5,
            last_message_ts: 1700000000,
            archived: false,
            has_conversation: true,
        };
        let tmp = tempfile::tempdir().unwrap();
        let find = |errors| MissingFiles::of_chats(&store, tmp.path(), std::slice::from_ref(&chat), errors).unwrap();
        let missing = find(&errors);
        assert_eq!((missing.len(), missing.hopeful()), (4, 2));
        assert_eq!(find(&HashMap::new()).hopeful(), 4, "nothing is known: all may be there");
    }

    #[test]
    fn understands_typed_paths() {
        assert_eq!(typed_path(" \"/a b/Media\" "), PathBuf::from("/a b/Media"));
        assert!(typed_path("~/Media").ends_with("Media"));
        assert!(!typed_path("~/Media").starts_with("~"));
        assert_eq!(typed_path("~other"), PathBuf::from("~other"));
    }
}
