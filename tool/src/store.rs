use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result, bail};
use rusqlite::{Connection, OptionalExtension, params};

use crate::parser::{is_group_jid, jid_to_phone, normalize_jid};
use crate::types::{ChatSummary, MessageKind, StoredMessage};

/// Every JID that identifies the same chat as ?1. WhatsApp addresses one person both by
/// phone number and by LID, and can file messages of a single chat under either.
const CHAT_ALIASES_SQL: &str = "
    SELECT ?1
    UNION SELECT pn FROM lid_mappings WHERE lid = ?1
    UNION SELECT lid FROM lid_mappings WHERE pn = ?1
    UNION SELECT b.lid FROM lid_mappings a JOIN lid_mappings b ON b.pn = a.pn WHERE a.lid = ?1";

/// Creates `path` if needed and makes it readable by its owner only. SQLite gives its
/// -wal and -shm files the permissions of the main database.
pub fn restrict_to_owner(path: &Path) -> Result<()> {
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .with_context(|| format!("failed to open {}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for ext in ["", "-wal", "-shm"] {
            let p = std::path::PathBuf::from(format!("{}{ext}", path.display()));
            if p.exists() {
                std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o600))
                    .with_context(|| format!("failed to restrict access to {}", p.display()))?;
            }
        }
    }
    Ok(())
}

/// Lowercases and strips Latin diacritics, so "angel" finds "ÁNGEL".
pub fn fold_for_search(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .filter(|c| !('\u{300}'..='\u{36f}').contains(c))
        .map(|c| match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' => 'a',
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' => 'e',
            'ì' | 'í' | 'î' | 'ï' | 'ī' => 'i',
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' => 'o',
            'ù' | 'ú' | 'û' | 'ü' | 'ū' => 'u',
            'ý' | 'ÿ' => 'y',
            'ñ' | 'ń' => 'n',
            'ç' | 'ć' | 'č' => 'c',
            'š' | 'ś' => 's',
            'ž' | 'ź' | 'ż' => 'z',
            other => other,
        })
        .collect()
}

#[derive(Clone)]
pub struct WaStore {
    conn: Arc<Mutex<Connection>>,
}

#[derive(Debug, Clone, Default)]
pub struct StoreStats {
    pub chats: usize,
    pub contacts: usize,
    pub messages: usize,
    pub transcripts: usize,
}

impl WaStore {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        restrict_to_owner(path)?;
        let conn = Connection::open(path)
            .with_context(|| format!("failed to open SQLite store at {}", path.display()))?;
        Self::from_connection(conn)
    }

    #[cfg(test)]
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        Self::from_connection(conn)
    }

    /// `CREATE TABLE IF NOT EXISTS` keeps a table from an older version as it is, and
    /// every insert would then fail. Replace it when empty, refuse to go on otherwise.
    fn replace_outdated_messages_table(conn: &Connection) -> Result<()> {
        let mut stmt = conn.prepare("SELECT name FROM pragma_table_info('messages')")?;
        let columns = stmt
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<HashSet<_>>>()?;
        if columns.is_empty() || columns.contains("raw_proto") {
            return Ok(());
        }
        let rows: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
        if rows > 0 {
            bail!(
                "the local database holds {rows} messages in a format from an older version. \
                 Move store.sqlite out of the data folder and try again."
            );
        }
        conn.execute_batch("DROP TABLE messages")?;
        Ok(())
    }

    fn from_connection(conn: Connection) -> Result<Self> {
        Self::replace_outdated_messages_table(&conn)?;
        conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;

            CREATE TABLE IF NOT EXISTS chats (
                jid TEXT PRIMARY KEY,
                name TEXT,
                is_group INTEGER NOT NULL DEFAULT 0,
                last_message_ts INTEGER NOT NULL DEFAULT 0,
                unread_count INTEGER NOT NULL DEFAULT 0,
                archived INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS contacts (
                jid TEXT PRIMARY KEY,
                lid TEXT,
                phone_number TEXT,
                name TEXT,
                notify TEXT
            );

            CREATE TABLE IF NOT EXISTS lid_mappings (
                lid TEXT PRIMARY KEY,
                pn TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_lid_mappings_pn ON lid_mappings(pn);

            CREATE TABLE IF NOT EXISTS messages (
                chat_jid TEXT NOT NULL,
                msg_id TEXT NOT NULL,
                sender_jid TEXT,
                push_name TEXT,
                from_me INTEGER NOT NULL DEFAULT 0,
                timestamp INTEGER NOT NULL DEFAULT 0,
                kind TEXT NOT NULL,
                text TEXT,
                caption TEXT,
                has_media INTEGER NOT NULL DEFAULT 0,
                media_mime TEXT,
                media_filename TEXT,
                media_seconds INTEGER,
                quoted_msg_id TEXT,
                quoted_sender_jid TEXT,
                quoted_text TEXT,
                raw_proto BLOB NOT NULL,
                PRIMARY KEY (chat_jid, msg_id)
            );

            CREATE INDEX IF NOT EXISTS idx_messages_chat_ts ON messages(chat_jid, timestamp);

            CREATE TABLE IF NOT EXISTS transcripts (
                cache_key TEXT PRIMARY KEY,
                text TEXT NOT NULL,
                language TEXT,
                model TEXT NOT NULL,
                created_at INTEGER NOT NULL
            );

            CREATE TABLE IF NOT EXISTS gone_media (
                chat_jid TEXT NOT NULL,
                msg_id TEXT NOT NULL,
                reason TEXT NOT NULL,
                PRIMARY KEY (chat_jid, msg_id)
            );

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            ",
        )?;

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
        })
    }

    /// Remembers a file that neither WhatsApp nor the phone can give any more.
    pub fn mark_media_gone(&self, message: &StoredMessage, reason: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT OR REPLACE INTO gone_media (chat_jid, msg_id, reason) VALUES (?1, ?2, ?3)",
            params![message.chat_jid, message.msg_id, reason],
        )?;
        Ok(())
    }

    /// Why each of those files of a chat cannot be downloaded, by message.
    pub fn gone_media(&self, chat_jid: &str) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT msg_id, reason FROM gone_media WHERE chat_jid IN ({CHAT_ALIASES_SQL})"
        ))?;
        let rows = stmt.query_map(params![normalize_jid(chat_jid)], |row| {
            Ok((row.get(0)?, row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Another phone may have the files that the previous one did not.
    pub fn forget_gone_media(&self) -> Result<()> {
        self.conn.lock().unwrap().execute("DELETE FROM gone_media", [])?;
        Ok(())
    }

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let sql = "SELECT value FROM settings WHERE key = ?1";
        Ok(conn.query_row(sql, params![key], |row| row.get(0)).optional()?)
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.conn.lock().unwrap().execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn upsert_lid_mapping(&self, lid: &str, pn: &str) -> Result<()> {
        if lid.is_empty() || pn.is_empty() {
            return Ok(());
        }
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO lid_mappings (lid, pn) VALUES (?1, ?2)
             ON CONFLICT(lid) DO UPDATE SET pn = excluded.pn",
            params![normalize_jid(lid), normalize_jid(pn)],
        )?;
        Ok(())
    }

    /// Records that two JIDs are the same person, if one is a LID and the other a phone JID.
    pub fn link_identities(&self, a: &str, b: &str) -> Result<()> {
        let (a, b) = (normalize_jid(a), normalize_jid(b));
        let is_lid = |j: &str| j.ends_with("@lid");
        let is_pn = |j: &str| j.ends_with("@s.whatsapp.net");
        if is_lid(&a) && is_pn(&b) {
            self.upsert_lid_mapping(&a, &b)
        } else if is_pn(&a) && is_lid(&b) {
            self.upsert_lid_mapping(&b, &a)
        } else {
            Ok(())
        }
    }

    pub fn chat_aliases(&self, chat_jid: &str) -> Result<HashSet<String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(CHAT_ALIASES_SQL)?;
        let rows = stmt.query_map(params![normalize_jid(chat_jid)], |row| row.get(0))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn upsert_chat(
        &self,
        jid: &str,
        name: Option<&str>,
        is_group: Option<bool>,
        last_message_ts: i64,
        unread_count: u32,
        archived: bool,
    ) -> Result<()> {
        let norm = normalize_jid(jid);
        if norm.is_empty() || norm == "status@broadcast" || norm.ends_with("@newsletter") {
            return Ok(());
        }
        let group_flag = is_group.unwrap_or_else(|| is_group_jid(&norm)) as i32;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO chats (jid, name, is_group, last_message_ts, unread_count, archived)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(jid) DO UPDATE SET
               name = COALESCE(NULLIF(excluded.name, ''), chats.name),
               is_group = MAX(chats.is_group, excluded.is_group),
               last_message_ts = MAX(chats.last_message_ts, excluded.last_message_ts),
               unread_count = excluded.unread_count,
               archived = MAX(chats.archived, excluded.archived)",
            params![
                norm,
                name.filter(|s| !s.is_empty()),
                group_flag,
                last_message_ts,
                unread_count as i64,
                archived as i32,
            ],
        )?;
        Ok(())
    }

    pub fn upsert_contact(
        &self,
        jid: &str,
        lid: Option<&str>,
        phone_number: Option<&str>,
        name: Option<&str>,
        notify: Option<&str>,
    ) -> Result<()> {
        let norm = normalize_jid(jid);
        if norm.is_empty() {
            return Ok(());
        }
        let norm_lid = lid.filter(|s| !s.is_empty()).map(normalize_jid);
        let norm_pn = phone_number.filter(|s| !s.is_empty()).map(normalize_jid);

        if let (Some(l), Some(p)) = (&norm_lid, &norm_pn) {
            self.upsert_lid_mapping(l, p)?;
        } else if norm.ends_with("@lid")
            && let Some(p) = &norm_pn
        {
            self.upsert_lid_mapping(&norm, p)?;
        } else if norm.ends_with("@s.whatsapp.net")
            && let Some(l) = &norm_lid
        {
            self.upsert_lid_mapping(l, &norm)?;
        }

        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO contacts (jid, lid, phone_number, name, notify)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(jid) DO UPDATE SET
               lid = COALESCE(excluded.lid, contacts.lid),
               phone_number = COALESCE(excluded.phone_number, contacts.phone_number),
               name = COALESCE(NULLIF(excluded.name, ''), contacts.name),
               notify = COALESCE(NULLIF(excluded.notify, ''), contacts.notify)",
            params![
                norm,
                norm_lid,
                norm_pn,
                name.filter(|s| !s.is_empty()),
                notify.filter(|s| !s.is_empty()),
            ],
        )?;
        Ok(())
    }

    pub fn upsert_messages(&self, messages: &[StoredMessage]) -> Result<usize> {
        if messages.is_empty() {
            return Ok(0);
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        {
            let mut insert_msg = tx.prepare_cached(
                "INSERT INTO messages (
                    chat_jid, msg_id, sender_jid, push_name, from_me, timestamp, kind,
                    text, caption, has_media, media_mime, media_filename, media_seconds,
                    quoted_msg_id, quoted_sender_jid, quoted_text, raw_proto
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                 ON CONFLICT(chat_jid, msg_id) DO UPDATE SET
                    sender_jid = COALESCE(excluded.sender_jid, messages.sender_jid),
                    push_name = COALESCE(excluded.push_name, messages.push_name),
                    timestamp = CASE WHEN excluded.timestamp > 0 THEN excluded.timestamp ELSE messages.timestamp END,
                    kind = CASE WHEN excluded.kind != 'unknown' THEN excluded.kind ELSE messages.kind END,
                    text = COALESCE(excluded.text, messages.text),
                    caption = COALESCE(excluded.caption, messages.caption),
                    has_media = MAX(messages.has_media, excluded.has_media),
                    media_mime = COALESCE(excluded.media_mime, messages.media_mime),
                    media_filename = COALESCE(excluded.media_filename, messages.media_filename),
                    media_seconds = COALESCE(excluded.media_seconds, messages.media_seconds),
                    quoted_msg_id = COALESCE(excluded.quoted_msg_id, messages.quoted_msg_id),
                    quoted_sender_jid = COALESCE(excluded.quoted_sender_jid, messages.quoted_sender_jid),
                    quoted_text = COALESCE(excluded.quoted_text, messages.quoted_text),
                    raw_proto = CASE WHEN length(excluded.raw_proto) > 0 THEN excluded.raw_proto ELSE messages.raw_proto END",
            )?;

            let mut touch_chat = tx.prepare_cached(
                "INSERT INTO chats (jid, name, is_group, last_message_ts, unread_count, archived)
                 VALUES (?1, NULL, ?2, ?3, 0, 0)
                 ON CONFLICT(jid) DO UPDATE SET
                   last_message_ts = MAX(chats.last_message_ts, excluded.last_message_ts)",
            )?;

            for m in messages {
                insert_msg.execute(params![
                    m.chat_jid,
                    m.msg_id,
                    m.sender_jid,
                    m.push_name,
                    m.from_me as i32,
                    m.timestamp,
                    m.kind.as_str(),
                    m.text,
                    m.caption,
                    m.has_media as i32,
                    m.media_mime,
                    m.media_filename,
                    m.media_seconds.map(|s| s as i64),
                    m.quoted_msg_id,
                    m.quoted_sender_jid,
                    m.quoted_text,
                    m.raw_proto,
                ])?;

                touch_chat.execute(params![
                    m.chat_jid,
                    is_group_jid(&m.chat_jid) as i32,
                    m.timestamp,
                ])?;
            }
        }
        tx.commit()?;
        Ok(messages.len())
    }

    pub fn resolve_contact_name(&self, jid: Option<&str>, fallback_push_name: Option<&str>) -> String {
        let Some(raw_jid) = jid else {
            return fallback_push_name.unwrap_or("Unknown").to_string();
        };
        let norm = normalize_jid(raw_jid);
        let conn = self.conn.lock().unwrap();

        let direct: Option<(Option<String>, Option<String>, Option<String>)> = conn
            .query_row(
                "SELECT name, notify, phone_number FROM contacts WHERE jid = ?1 OR lid = ?1 LIMIT 1",
                params![norm],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()
            .ok()
            .flatten();

        if let Some((name, notify, phone)) = direct {
            if let Some(n) = name.filter(|s| !s.is_empty()) {
                return n;
            }
            if let Some(n) = notify.filter(|s| !s.is_empty()) {
                return n;
            }
            if let Some(p) = fallback_push_name.filter(|s| !s.is_empty()) {
                return p.to_string();
            }
            if let Some(ph) = phone.and_then(|p| jid_to_phone(&p).or(Some(p))) {
                return ph;
            }
        }

        // Check LID -> PN mapping
        let mapped_pn: Option<String> = conn
            .query_row(
                "SELECT pn FROM lid_mappings WHERE lid = ?1 LIMIT 1",
                params![norm],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();

        if let Some(pn) = mapped_pn {
            let pn_row: Option<(Option<String>, Option<String>)> = conn
                .query_row(
                    "SELECT name, notify FROM contacts WHERE jid = ?1 LIMIT 1",
                    params![pn],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .ok()
                .flatten();
            if let Some((name, notify)) = pn_row {
                if let Some(n) = name.filter(|s| !s.is_empty()) {
                    return n;
                }
                if let Some(n) = notify.filter(|s| !s.is_empty()) {
                    return n;
                }
            }
            if let Some(p) = fallback_push_name.filter(|s| !s.is_empty()) {
                return p.to_string();
            }
            return jid_to_phone(&pn).unwrap_or(pn);
        }

        if let Some(p) = fallback_push_name.filter(|s| !s.is_empty()) {
            return p.to_string();
        }
        jid_to_phone(&norm).unwrap_or_else(|| norm.split('@').next().unwrap_or(&norm).to_string())
    }

    pub fn resolve_phone_number(&self, jid: &str) -> Option<String> {
        if let Some(p) = jid_to_phone(jid) {
            return Some(p);
        }
        let norm = normalize_jid(jid);
        let conn = self.conn.lock().unwrap();
        let mapped_pn: Option<String> = conn
            .query_row(
                "SELECT pn FROM lid_mappings WHERE lid = ?1 LIMIT 1",
                params![norm],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        if let Some(pn) = mapped_pn {
            return jid_to_phone(&pn);
        }
        let contact_pn: Option<String> = conn
            .query_row(
                "SELECT phone_number FROM contacts WHERE jid = ?1 OR lid = ?1 LIMIT 1",
                params![norm],
                |row| row.get(0),
            )
            .optional()
            .ok()
            .flatten();
        contact_pn.and_then(|p| jid_to_phone(&p))
    }

    pub fn list_chats(&self) -> Result<Vec<ChatSummary>> {
        let rows: Vec<(String, Option<String>, bool, i64, bool, usize, usize, i64, bool)> = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                // `person` is the phone JID when the LID is known, so both halves of a
                // chat split across the two addresses are listed as one.
                "WITH c AS (
                    SELECT chats.*,
                           COALESCE((SELECT pn FROM lid_mappings WHERE lid = chats.jid), jid) AS person
                    FROM chats
                    WHERE jid != 'status@broadcast' AND jid NOT LIKE '%@newsletter'
                 )
                 SELECT
                    COALESCE(MAX(CASE WHEN c.jid = c.person THEN c.jid END), MAX(c.jid)),
                    MAX(NULLIF(c.name, '')),
                    MAX(c.is_group),
                    MAX(c.last_message_ts),
                    MAX(c.archived),
                    COUNT(DISTINCT m.msg_id) AS msg_count,
                    COUNT(DISTINCT CASE WHEN m.has_media = 1 THEN m.msg_id END) AS media_count,
                    COALESCE(MAX(m.timestamp), 0) AS max_msg_ts,
                    COALESCE(MAX(m.kind != 'system'), 0) AS has_conversation
                 FROM c
                 LEFT JOIN messages m ON m.chat_jid = c.jid
                 GROUP BY c.person
                 ORDER BY MAX(MAX(c.last_message_ts), COALESCE(MAX(m.timestamp), 0)) DESC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, Option<String>>(1)?,
                    row.get::<_, i32>(2)? != 0,
                    row.get::<_, i64>(3)?,
                    row.get::<_, i32>(4)? != 0,
                    row.get::<_, i64>(5)? as usize,
                    row.get::<_, i64>(6)? as usize,
                    row.get::<_, i64>(7)?,
                    row.get::<_, i32>(8)? != 0,
                ))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()?
        };

        let mut summaries = Vec::with_capacity(rows.len());
        for (
            jid,
            chat_name,
            is_group,
            last_ts,
            archived,
            msg_count,
            media_count,
            max_ts,
            has_conversation,
        ) in rows
        {
            let phone_number = if is_group {
                None
            } else {
                self.resolve_phone_number(&jid)
            };
            let display_name = chat_name
                .map(|s| s.trim().to_string())
                // WhatsApp sends some hidden numbers as a name: +52\u{2219}\u{2219}\u{2219}61
                .filter(|s| !s.is_empty() && !s.contains('\u{2219}'))
                .unwrap_or_else(|| {
                    if is_group {
                        jid.split('@').next().unwrap_or(&jid).to_string()
                    } else {
                        self.resolve_contact_name(Some(&jid), None)
                    }
                });

            summaries.push(ChatSummary {
                jid,
                display_name,
                phone_number,
                is_group,
                message_count: msg_count,
                media_count,
                last_message_ts: last_ts.max(max_ts),
                archived,
                has_conversation,
            });
        }

        Ok(summaries)
    }

    pub fn search_chats(&self, query: &str) -> Result<Vec<ChatSummary>> {
        let all = self.list_chats()?;
        let q = fold_for_search(query.trim());
        if q.is_empty() {
            return Ok(all);
        }
        let digits: String = q.chars().filter(|c| c.is_ascii_digit()).collect();

        Ok(all
            .into_iter()
            .filter(|ch| {
                if fold_for_search(&ch.display_name).contains(&q) {
                    return true;
                }
                if ch.jid.to_ascii_lowercase().contains(&q) {
                    return true;
                }
                if let Some(phone) = &ch.phone_number {
                    if phone.to_ascii_lowercase().contains(&q) {
                        return true;
                    }
                    if digits.len() >= 3 {
                        let p_digits: String = phone.chars().filter(|c| c.is_ascii_digit()).collect();
                        if p_digits.contains(&digits) {
                            return true;
                        }
                    }
                }
                false
            })
            .collect())
    }

    pub fn get_messages(
        &self,
        chat_jid: &str,
        since_ts: Option<i64>,
        until_ts: Option<i64>,
    ) -> Result<Vec<StoredMessage>> {
        let norm = normalize_jid(chat_jid);
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(&format!(
            "SELECT
                chat_jid, msg_id, sender_jid, push_name, from_me, timestamp, kind,
                text, caption, has_media, media_mime, media_filename, media_seconds,
                quoted_msg_id, quoted_sender_jid, quoted_text, raw_proto
             FROM messages
             WHERE chat_jid IN ({CHAT_ALIASES_SQL})
               AND (?2 IS NULL OR timestamp >= ?2)
               AND (?3 IS NULL OR timestamp <= ?3)
             ORDER BY timestamp ASC, rowid ASC"
        ))?;

        let rows = stmt.query_map(params![norm, since_ts, until_ts], |row| {
            Ok(StoredMessage {
                chat_jid: row.get(0)?,
                msg_id: row.get(1)?,
                sender_jid: row.get(2)?,
                push_name: row.get(3)?,
                from_me: row.get::<_, i32>(4)? != 0,
                timestamp: row.get(5)?,
                kind: MessageKind::from_str(&row.get::<_, String>(6)?),
                text: row.get(7)?,
                caption: row.get(8)?,
                has_media: row.get::<_, i32>(9)? != 0,
                media_mime: row.get(10)?,
                media_filename: row.get(11)?,
                media_seconds: row.get::<_, Option<i64>>(12)?.map(|v| v as u32),
                quoted_msg_id: row.get(13)?,
                quoted_sender_jid: row.get(14)?,
                quoted_text: row.get(15)?,
                raw_proto: row.get(16)?,
            })
        })?;

        let mut messages = rows.collect::<rusqlite::Result<Vec<StoredMessage>>>()?;
        // The same message can be stored once per address of the chat
        let mut seen = HashSet::new();
        messages.retain(|m| seen.insert(m.msg_id.clone()));
        Ok(messages)
    }

    pub fn get_oldest_message(&self, chat_jid: &str) -> Result<Option<StoredMessage>> {
        let norm = normalize_jid(chat_jid);
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                &format!("SELECT
                    chat_jid, msg_id, sender_jid, push_name, from_me, timestamp, kind,
                    text, caption, has_media, media_mime, media_filename, media_seconds,
                    quoted_msg_id, quoted_sender_jid, quoted_text, raw_proto
                 FROM messages
                 WHERE chat_jid IN ({CHAT_ALIASES_SQL}) AND timestamp > 0
                 ORDER BY timestamp ASC, rowid ASC
                 LIMIT 1"),
                params![norm],
                |row| {
                    Ok(StoredMessage {
                        chat_jid: row.get(0)?,
                        msg_id: row.get(1)?,
                        sender_jid: row.get(2)?,
                        push_name: row.get(3)?,
                        from_me: row.get::<_, i32>(4)? != 0,
                        timestamp: row.get(5)?,
                        kind: MessageKind::from_str(&row.get::<_, String>(6)?),
                        text: row.get(7)?,
                        caption: row.get(8)?,
                        has_media: row.get::<_, i32>(9)? != 0,
                        media_mime: row.get(10)?,
                        media_filename: row.get(11)?,
                        media_seconds: row.get::<_, Option<i64>>(12)?.map(|v| v as u32),
                        quoted_msg_id: row.get(13)?,
                        quoted_sender_jid: row.get(14)?,
                        quoted_text: row.get(15)?,
                        raw_proto: row.get(16)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn get_stats(&self) -> Result<StoreStats> {
        let conn = self.conn.lock().unwrap();
        let chats: i64 = conn.query_row("SELECT COUNT(*) FROM chats", [], |r| r.get(0))?;
        let contacts: i64 = conn.query_row("SELECT COUNT(*) FROM contacts", [], |r| r.get(0))?;
        let messages: i64 = conn.query_row("SELECT COUNT(*) FROM messages", [], |r| r.get(0))?;
        let transcripts: i64 =
            conn.query_row("SELECT COUNT(*) FROM transcripts", [], |r| r.get(0))?;
        Ok(StoreStats {
            chats: chats as usize,
            contacts: contacts as usize,
            messages: messages as usize,
            transcripts: transcripts as usize,
        })
    }

    pub fn get_transcript(&self, cache_key: &str) -> Result<Option<(String, Option<String>, String)>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT text, language, model FROM transcripts WHERE cache_key = ?1 LIMIT 1",
                params![cache_key],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// The newest transcript of a file, whatever language it was made with.
    pub fn latest_transcript(&self, file_hash: &str) -> Result<Option<(String, Option<String>, String)>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT text, language, model FROM transcripts
                 WHERE cache_key LIKE ?1 || ':%' ORDER BY created_at DESC LIMIT 1",
                params![file_hash],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        Ok(row)
    }

    /// The latest text of each file, by its SHA-256.
    pub fn transcripts_by_file(&self) -> Result<HashMap<String, String>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT cache_key, text FROM transcripts ORDER BY created_at")?;
        let rows = stmt.query_map([], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))?;
        let mut texts = HashMap::new();
        for row in rows {
            let (key, text) = row?;
            texts.insert(key.split(':').next().unwrap_or_default().to_string(), text);
        }
        Ok(texts)
    }

    pub fn save_transcript(
        &self,
        cache_key: &str,
        text: &str,
        model: &str,
        language: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = chrono::Utc::now().timestamp();
        conn.execute(
            "INSERT INTO transcripts (cache_key, text, language, model, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(cache_key) DO UPDATE SET
               text = excluded.text,
               language = excluded.language,
               model = excluded.model,
               created_at = excluded.created_at",
            params![cache_key, text, language, model, now],
        )?;
        Ok(())
    }
}
