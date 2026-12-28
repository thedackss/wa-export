use std::path::Path;
use std::str::FromStr;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result, anyhow};
use qrcode::QrCode;
use qrcode::render::unicode;
use tokio::sync::Notify;
use wacore::download::MediaDecryptionError;
use wacore::media_retry::MediaRetryResult;
use wacore::store::DevicePropsOverride;
use wacore::types::events::Event;
use wacore::types::message_ref::{MessageId, MessageRef};
use wacore_binary::Jid;
use waproto::protobuf::Message as ProtoMessage;
use waproto::whatsapp as wa;
use whatsapp_rust::bot::{Bot, BotHandle};
use whatsapp_rust::client::Client;
use whatsapp_rust::download::{DownloadLimits, DownloadParams};
use whatsapp_rust::features::{MediaReuploadError, MediaReuploadRequest};
use whatsapp_rust_sqlite_storage::SqliteStore;

use crate::parser::{
    MediaRef, extract_media_ref, is_group_jid, normalize_jid, parse_message_parts, parse_web_message_info,
};
use crate::lang::tr;
use crate::phone::PLATFORM_SETTING;
use crate::store::{WaStore, restrict_to_owner};
use crate::types::StoredMessage;

#[derive(Debug, Clone, Default)]
pub struct SyncCounters {
    pub chunks: usize,
    pub chats: usize,
    pub messages: usize,
}

const ONLY_ON_PHONE: &str = "only on the phone: WhatsApp did not send linked devices what is \
    needed to download it, as with view-once photos";

/// A file that asking again will not bring back.
#[derive(Debug)]
pub struct Gone(String);

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Gone {}

/// How long the phone gets to answer a request for older messages.
const ON_DEMAND_TIMEOUT: Duration = Duration::from_secs(40);

/// What a session has to tell the user, for whichever interface is showing it.
pub enum SessionEvent {
    /// Scan this. Replaces any earlier code.
    QrCode(String),
    PairingFailed(String),
    HistoryProgress(SyncCounters, Option<u32>),
}

pub type Reporter = Arc<dyn Fn(SessionEvent) + Send + Sync>;

pub const LOGGED_OUT: &str =
    "WhatsApp session was logged out. Run 'wa-export logout' and scan the QR code again.";

/// How the reason starts when the file is no longer on the servers; what the phone did follows.
pub const EXPIRED: &str = "expired on WhatsApp's servers, and ";
const NOT_ON_PHONE: &str = "the phone no longer has the file";
const PHONE_FAILED: &str = "the phone could not send it again";

/// Whether the phone itself said that it cannot give the file, so looking there is useless.
pub fn is_not_on_phone(reason: &str) -> bool {
    reason.contains(NOT_ON_PHONE) || reason.contains(PHONE_FAILED)
}

#[derive(Debug, PartialEq)]
pub enum BackfillEnd {
    /// Every requested batch was received; there may be more.
    LimitReached,
    /// The phone answered with nothing new.
    NoOlderMessages,
    NoAnswer,
    /// The chat has no message to ask from.
    NoStartingPoint,
}

impl BackfillEnd {
    pub fn explain(&self) -> &'static str {
        match self {
            Self::LimitReached => tr!("the phone may have more", "el teléfono quizá tiene más"),
            Self::NoOlderMessages => tr!("the phone has no older messages to send", "el teléfono no tiene mensajes más viejos"),
            Self::NoAnswer => {
                tr!("the phone did not answer: open WhatsApp on it, check its connection, and try again", "el teléfono no respondió: abre WhatsApp ahí, revisa su conexión e intenta otra vez")
            }
            Self::NoStartingPoint => tr!("this chat has no messages yet to start from", "este chat todavía no tiene mensajes desde donde empezar"),
        }
    }
}

pub struct Backfill {
    pub added: usize,
    pub end: BackfillEnd,
}

/// How long a first sync may go without a new chunk before it counts as finished.
const FRESH_LINK_QUIET_MS: u64 = 60_000;
/// Longest a first sync may run while history keeps arriving.
const FRESH_LINK_CAP_MS: u64 = 10 * 60 * 1000;

/// Time allowed for the next QR code to replace an expired one, or for a scan to go through.
const QR_GRACE_MS: u64 = 10_000;
const QR_NOT_SCANNED: &str =
    "No QR code was scanned in time. Run the command again to get new ones.";

struct SyncProgress {
    /// Linked by QR in this run, so the phone is about to send the initial history.
    fresh_link: bool,
    /// Stop early when nothing arrives and there is already something to work with.
    may_skip: bool,
    chunks: usize,
    complete: bool,
    elapsed_ms: u64,
    /// Time since the last history chunk, or since the wait began.
    quiet_ms: u64,
}

impl SyncProgress {
    fn should_stop(&self, max_ms: u64) -> bool {
        if self.fresh_link {
            // WhatsApp sends most of the history only now, with pauses between chunks:
            // while it keeps coming, go past `max_ms` instead of cutting it off.
            if self.chunks == 0 {
                return self.elapsed_ms >= max_ms;
            }
            // 100% does not end it either: recent and full history report it separately.
            return self.quiet_ms >= FRESH_LINK_QUIET_MS
                || self.elapsed_ms >= max_ms.max(FRESH_LINK_CAP_MS);
        }

        self.elapsed_ms >= max_ms
            || (self.complete && self.quiet_ms >= 2_000)
            || (self.chunks > 0 && self.quiet_ms >= 4_000)
            || (self.chunks == 0 && self.may_skip && self.elapsed_ms >= 4_000)
    }
}

struct SyncState {
    connected: AtomicBool,
    /// Why the connection can never succeed, once that is known.
    fatal: Mutex<Option<String>>,
    /// First error hit while saving received data.
    save_error: Mutex<Option<String>>,
    shown_qr: AtomicBool,
    /// When the QR code on screen stops working; 0 when none is waiting to be scanned.
    qr_expires_ms: AtomicU64,
    chunks: AtomicUsize,
    /// Answers to our own requests for older messages.
    on_demand_chunks: AtomicUsize,
    chats: AtomicUsize,
    messages: AtomicUsize,
    complete: AtomicBool,
    last_history_ms: AtomicU64,
    connected_notify: Notify,
    history_notify: Notify,
}

impl SyncState {
    fn new() -> Self {
        Self {
            connected: AtomicBool::new(false),
            fatal: Mutex::new(None),
            save_error: Mutex::new(None),
            shown_qr: AtomicBool::new(false),
            qr_expires_ms: AtomicU64::new(0),
            chunks: AtomicUsize::new(0),
            on_demand_chunks: AtomicUsize::new(0),
            chats: AtomicUsize::new(0),
            messages: AtomicUsize::new(0),
            complete: AtomicBool::new(false),
            last_history_ms: AtomicU64::new(0),
            connected_notify: Notify::new(),
            history_notify: Notify::new(),
        }
    }

    /// True once the last code expired and no new one replaced it.
    fn qr_codes_ran_out(&self, now_ms: u64) -> bool {
        let expires = self.qr_expires_ms.load(Ordering::SeqCst);
        expires > 0 && now_ms > expires + QR_GRACE_MS
    }

    /// Waits until more than `seen` on-demand answers were stored. False on timeout.
    async fn wait_for_on_demand(&self, seen: usize, timeout: Duration) -> bool {
        let deadline = tokio::time::Instant::now() + timeout;
        while self.on_demand_chunks.load(Ordering::SeqCst) <= seen {
            if tokio::time::Instant::now() >= deadline {
                return false;
            }
            tokio::select! {
                _ = self.history_notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
            }
        }
        true
    }

    /// WhatsApp does not send history twice, so a failed save must reach the user.
    fn check_saved<T>(&self, result: Result<T>) -> Option<T> {
        result
            .map_err(|e| {
                self.save_error.lock().unwrap().get_or_insert(format!("{e:#}"));
            })
            .ok()
    }

    fn fail(&self, reason: impl Into<String>) {
        self.fatal.lock().unwrap().get_or_insert(reason.into());
        self.connected_notify.notify_waiters();
    }

    fn snapshot(&self) -> SyncCounters {
        SyncCounters {
            chunks: self.chunks.load(Ordering::Relaxed),
            chats: self.chats.load(Ordering::Relaxed),
            messages: self.messages.load(Ordering::Relaxed),
        }
    }
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub fn render_terminal_qr(code: &str) -> Result<String> {
    let qr = QrCode::new(code.as_bytes()).context("failed to encode QR code")?;
    Ok(qr
        .render::<unicode::Dense1x2>()
        .dark_color(unicode::Dense1x2::Light)
        .light_color(unicode::Dense1x2::Dark)
        .quiet_zone(true)
        .build())
}

/// Stops asking a phone that does not answer. Each question takes half a minute, which for
/// hundreds of files is hours of waiting for nothing.
#[derive(Default)]
struct Patience {
    unanswered: AtomicUsize,
    last_try_ms: AtomicU64,
}

impl Patience {
    /// In a row, and without any answer in between.
    const LIMIT: usize = 6;
    /// After that, one question from time to time, in case the phone woke up.
    const RETRY_MS: u64 = 30_000;

    fn is_over(&self) -> bool {
        self.unanswered.load(Ordering::SeqCst) >= Self::LIMIT
    }

    fn may_ask(&self, now_ms: u64) -> bool {
        let last = self.last_try_ms.load(Ordering::SeqCst);
        if self.is_over() && now_ms < last + Self::RETRY_MS {
            return false;
        }
        // When several arrive at once after the limit, only one of them asks
        self.last_try_ms.compare_exchange(last, now_ms, Ordering::SeqCst, Ordering::SeqCst).is_ok()
            || !self.is_over()
    }

    fn heard(&self, answered: bool) {
        if answered {
            self.unanswered.store(0, Ordering::SeqCst);
        } else {
            self.unanswered.fetch_add(1, Ordering::SeqCst);
        }
    }

    fn give_up(&self, now_ms: u64) {
        self.last_try_ms.store(now_ms, Ordering::SeqCst);
        self.unanswered.store(Self::LIMIT, Ordering::SeqCst);
    }
}

pub struct WhatsAppSession {
    patience: Patience,
    handle: BotHandle,
    client: Arc<Client>,
    store: WaStore,
    state: Arc<SyncState>,
}

impl WhatsAppSession {
    pub async fn connect(
        session_db_path: &Path,
        store: WaStore,
        report: Reporter,
    ) -> Result<Self> {
        if let Some(parent) = session_db_path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }

        let db_str = session_db_path
            .to_str()
            .ok_or_else(|| anyhow!("session path is not valid UTF-8"))?;
        // Holds the keys of the linked device
        restrict_to_owner(session_db_path)?;
        let backend = SqliteStore::open(db_str)
            .await
            .context("failed to open WhatsApp session database")?;

        let state = Arc::new(SyncState::new());
        let ev_state = Arc::clone(&state);
        let ev_store = store.clone();

        let device_props = DevicePropsOverride::new()
            .with_os("macOS")
            .with_platform_type(wa::device_props::PlatformType::Desktop)
            .with_require_full_sync(true);

        let bot = Bot::builder()
            .with_backend(backend)
            .with_device_props(device_props)
            .on_event(move |event, client| {
                let state = Arc::clone(&ev_state);
                let store = ev_store.clone();
                let report = Arc::clone(&report);
                async move {
                    match &*event {
                        Event::PairingQrCode(qr) => {
                            state.shown_qr.store(true, Ordering::Relaxed);
                            state.qr_expires_ms.store(
                                now_millis() + qr.timeout.as_millis() as u64,
                                Ordering::SeqCst,
                            );
                            let code = render_terminal_qr(&qr.code)
                                .unwrap_or_else(|_| format!("QR string: {}", qr.code));
                            report(SessionEvent::QrCode(code));
                        }
                        Event::Connected(_) => {
                            state.connected.store(true, Ordering::SeqCst);
                            state.connected_notify.notify_waiters();

                            // Populate participating group titles in background
                            let store_g = store.clone();
                            let client_g = Arc::clone(&client);
                            tokio::spawn(async move {
                                if let Ok(groups) = client_g.groups().list_participating().await {
                                    for g in groups {
                                        let _ = store_g.upsert_chat(
                                            &g.id.to_string(),
                                            g.subject.as_deref(),
                                            Some(true),
                                            0,
                                            0,
                                            false,
                                        );
                                    }
                                }
                            });
                        }
                        Event::LoggedOut(_) => {
                            state.fail(LOGGED_OUT);
                        }
                        Event::PairSuccess(paired) => {
                            state.check_saved(store.set_setting(PLATFORM_SETTING, &paired.platform));
                            state.check_saved(store.forget_gone_media());
                            state.qr_expires_ms.store(0, Ordering::SeqCst);
                        }
                        Event::ClientOutdated(_) => {
                            state.fail("WhatsApp rejected this client version as outdated. Update the whatsapp-rust dependency.");
                        }
                        Event::TemporaryBan(ban) => {
                            state.fail(format!(
                                "WhatsApp temporarily banned this account ({:?}, {} minutes).",
                                ban.code,
                                ban.expire.as_secs() / 60
                            ));
                        }
                        Event::PairError(err) => {
                            report(SessionEvent::PairingFailed(err.error.clone()));
                        }
                        Event::ContactUpdate(cu) => {
                            let jid = cu.jid.to_string();
                            let full_name = cu.action.full_name.as_deref();
                            let first_name = cu.action.first_name.as_deref();
                            let name = full_name.or(first_name);
                            let _ = store.upsert_contact(&jid, None, None, name, None);
                        }
                        Event::Messages(batch) => {
                            let mut parsed = Vec::new();
                            for item in batch.messages.iter() {
                                let chat_jid = item.info.source.chat.to_string();
                                let sender_jid = item.info.source.sender.to_string();
                                let msg_id = item.info.id.as_str();
                                let from_me = item.info.source.is_from_me;
                                let ts = item.info.timestamp.as_secs();
                                let push = item.info.push_name.as_str();
                                let source = &item.info.source;
                                if let Some(alt) = &source.sender_alt {
                                    let _ = store.link_identities(&sender_jid, &alt.to_string());
                                }
                                if let Some(alt) = &source.recipient_alt {
                                    let _ = store.link_identities(&chat_jid, &alt.to_string());
                                }
                                if let Some(sm) = parse_message_parts(
                                    &chat_jid,
                                    msg_id,
                                    Some(&sender_jid),
                                    if push.is_empty() { None } else { Some(push) },
                                    from_me,
                                    ts,
                                    &item.message,
                                ) {
                                    parsed.push(sm);
                                }
                            }
                            if !parsed.is_empty() {
                                state.check_saved(store.upsert_messages(&parsed));
                            }
                        }
                        Event::HistorySync(lazy_hs) => {
                            let progress = lazy_hs.progress();
                            // Small sets such as push names report their own 100%
                            let is_history = [wa::history_sync::HistorySyncType::FULL, wa::history_sync::HistorySyncType::RECENT]
                                .iter()
                                .any(|t| *t as i32 == lazy_hs.sync_type());
                            let is_on_demand = lazy_hs.sync_type()
                                == wa::history_sync::HistorySyncType::ON_DEMAND as i32;
                            let cloned = lazy_hs.as_ref().clone();
                            let store_bg = store.clone();
                            let state_bg = Arc::clone(&state);

                            let _ = tokio::task::spawn_blocking(move || {
                                if let Some(hs) = cloned.get() {
                                    ingest_history_sync(&store_bg, hs, &state_bg);
                                    report(SessionEvent::HistoryProgress(state_bg.snapshot(), progress));
                                    if is_on_demand {
                                        state_bg.on_demand_chunks.fetch_add(1, Ordering::SeqCst);
                                    }
                                    if is_history && progress == Some(100) {
                                        state_bg.complete.store(true, Ordering::Relaxed);
                                    }
                                }
                            })
                            .await;
                        }
                        _ => {}
                    }
                }
            })
            .build()
            .await
            .context("failed to initialize WhatsApp client")?;

        let mut handle = bot.spawn();
        let client = handle.client();

        // Wait for connection or a failure that retrying cannot fix
        loop {
            if state.connected.load(Ordering::SeqCst) {
                break;
            }
            // The library announces that the codes ran out, but stops delivering events
            // before that one arrives, so track their expiry here
            if state.qr_codes_ran_out(now_millis()) {
                state.fail(QR_NOT_SCANNED);
            }
            let fatal = state.fatal.lock().unwrap().clone();
            if let Some(reason) = fatal {
                let _ = tokio::time::timeout(Duration::from_secs(10), handle.shutdown()).await;
                return Err(anyhow!(reason));
            }
            tokio::select! {
                _ = state.connected_notify.notified() => {}
                _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                outcome = &mut handle => {
                    let known = state.fatal.lock().unwrap().clone();
                    return Err(match known {
                        Some(reason) => anyhow!(reason),
                        None if state.qr_expires_ms.load(Ordering::SeqCst) > 0 => anyhow!(QR_NOT_SCANNED),
                        None => anyhow!("The WhatsApp client stopped before connecting ({outcome:?})."),
                    });
                }
            }
        }

        Ok(Self {
            patience: Patience::default(),
            handle,
            client,
            store,
            state,
        })
    }

    pub fn shown_qr(&self) -> bool {
        self.state.shown_qr.load(Ordering::Relaxed)
    }

    pub fn save_error(&self) -> Option<String> {
        self.state.save_error.lock().unwrap().clone()
    }

    /// With `may_skip`, a quick connection is enough when messages are already stored.
    pub async fn wait_for_sync(&self, max_wait_secs: u64, may_skip: bool) -> SyncCounters {
        let start = now_millis();
        loop {
            let now = now_millis();
            let last_chunk = self.state.last_history_ms.load(Ordering::Relaxed);
            let progress = SyncProgress {
                fresh_link: self.shown_qr(),
                // Messages, not chats: the group list alone creates chats
                may_skip: may_skip && self.store.get_stats().is_ok_and(|s| s.messages > 0),
                chunks: self.state.chunks.load(Ordering::Relaxed),
                complete: self.state.complete.load(Ordering::Relaxed),
                elapsed_ms: now.saturating_sub(start),
                quiet_ms: now.saturating_sub(last_chunk.max(start)),
            };
            if progress.should_stop(max_wait_secs * 1000) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }

        self.state.snapshot()
    }

    pub async fn fetch_older_history<F>(
        &self,
        chat_jid: &str,
        max_batches: usize,
        batch_size: i32,
        mut on_batch: F,
    ) -> Result<Backfill>
    where
        F: FnMut(usize, usize, usize),
    {
        let mut total_added = 0usize;

        for batch in 1..=max_batches {
            let Some(oldest) = self.store.get_oldest_message(chat_jid)? else {
                return Ok(Backfill { added: total_added, end: BackfillEnd::NoStartingPoint });
            };
            // Ask under the address the phone filed that message under
            let jid = Jid::from_str(&oldest.chat_jid)
                .with_context(|| format!("invalid chat JID: {}", oldest.chat_jid))?;
            let before = self.store.get_messages(chat_jid, None, None)?.len();
            let prev_answers = self.state.on_demand_chunks.load(Ordering::SeqCst);

            self.client
                .fetch_message_history(
                    &jid,
                    &oldest.msg_id,
                    oldest.from_me,
                    oldest.timestamp * 1000,
                    batch_size,
                )
                .await
                .context("could not ask the phone for older messages")?;

            if !self
                .state
                .wait_for_on_demand(prev_answers, ON_DEMAND_TIMEOUT)
                .await
            {
                self.patience.give_up(now_millis());
                return Ok(Backfill { added: total_added, end: BackfillEnd::NoAnswer });
            }

            let after = self.store.get_messages(chat_jid, None, None)?.len();
            let added = after.saturating_sub(before);
            total_added += added;
            on_batch(batch, added, after);
            if added == 0 {
                return Ok(Backfill { added: total_added, end: BackfillEnd::NoOlderMessages });
            }
        }

        Ok(Backfill { added: total_added, end: BackfillEnd::LimitReached })
    }

    pub async fn download_media(&self, msg: &StoredMessage) -> Result<Vec<u8>> {
        if msg.raw_proto.is_empty() {
            return Err(anyhow!("no stored media protobuf for message {}", msg.msg_id));
        }

        let mut slice = msg.raw_proto.as_slice();
        let wa_msg = wa::Message::decode(&mut slice)
            .context("failed to decode stored media protobuf")?;
        let media = extract_media_ref(&wa_msg)
            .ok_or_else(|| anyhow!("message {} has no downloadable media", msg.msg_id))?;
        // Without these nothing can be opened, and the phone cannot be asked either
        if media.media_key.is_none() || media.file_sha256.is_none() {
            return Err(Gone(ONLY_ON_PHONE.to_string()).into());
        }

        match self
            .client
            .download(media.downloadable, DownloadLimits::default())
            .await
        {
            Ok(bytes) => Ok(bytes),
            Err(first_err) => {
                // Old files expire on the CDN; the phone can upload its own copy again
                self.download_reuploaded(msg, &media).await.map_err(|e| {
                    let first = first_err.to_string();
                    if first.contains("rejected the media reference") {
                        let reason = format!("{EXPIRED}{e:#}");
                        if e.is::<Gone>() { Gone(reason).into() } else { anyhow!(reason) }
                    } else {
                        anyhow!("{first} (asked the phone for a new copy: {e:#})")
                    }
                })
            }
        }
    }

    async fn download_reuploaded(&self, msg: &StoredMessage, media: &MediaRef<'_>) -> Result<Vec<u8>> {
        let (Some(key), Some(sha)) = (media.media_key, media.file_sha256) else {
            return Err(anyhow!("the message lacks the data needed to ask for a new copy"));
        };
        let key = <[u8; 32]>::try_from(key).context("the message has an invalid media key")?;
        let chat = Jid::from_str(&msg.chat_jid)?;
        let sender = reupload_participant(msg).map(Jid::from_str).transpose()?;
        let target = MessageRef::new(
            &chat,
            MessageId::new(&msg.msg_id)?,
            sender.as_ref(),
            msg.from_me,
        )?;
        if !self.patience.may_ask(now_millis()) {
            return Err(anyhow!("the phone did not answer in time"));
        }
        let answer = self
            .client
            .media_reupload()
            .request(&MediaReuploadRequest { target, media_key: &key })
            .await;
        self.patience.heard(!matches!(answer, Err(MediaReuploadError::Timeout { .. })));
        let answer = answer.map_err(|e| match e {
                MediaReuploadError::Timeout { .. } => anyhow!("the phone did not answer in time"),
                e => anyhow!("the phone did not send a new copy: {e}"),
            })?;
        let direct_path = match answer {
            MediaRetryResult::Success { direct_path, .. } => direct_path,
            MediaRetryResult::NotFound => {
                return Err(Gone(NOT_ON_PHONE.to_string()).into());
            }
            _ => return Err(anyhow!(PHONE_FAILED)),
        };
        let params =
            DownloadParams::reupload(direct_path, &key, sha, media.file_length, media.media_type)
                .map_err(|e| anyhow!("the phone's new copy is not usable: {e}"))?;
        self.client
            .download(&params, DownloadLimits::default())
            .await
            .map_err(|e| match failed_verification(&e) {
                // Some phones encrypt the copy with a new key and never tell linked devices,
                // so nothing can open it: github.com/oxidezap/whatsapp-rust/issues/2133
                Some(MediaDecryptionError::InvalidMac) => {
                    Gone("the phone sent a copy locked with a key it does not share".to_string()).into()
                }
                Some(check) => anyhow!("the new copy from the phone is not valid: {check}"),
                None => anyhow!("the phone's new copy could not be downloaded: {e}"),
            })
    }

    pub fn phone_is_silent(&self) -> bool {
        self.patience.is_over()
    }

    /// For a new export: the user may have opened WhatsApp in the meantime.
    pub fn expect_answers(&self) {
        self.patience.heard(true);
    }

    pub async fn shutdown(self) {
        let _ = self.handle.shutdown().await;
    }
}

/// The integrity check a download failed, which the library's own message leaves out.
fn failed_verification<'a>(
    error: &'a (dyn std::error::Error + 'static),
) -> Option<&'a MediaDecryptionError> {
    std::iter::successors(Some(error), |e| e.source()).find_map(|e| e.downcast_ref())
}

/// Only group messages name their author when asking for media again; in a direct chat
/// the chat itself already says whose message it is.
fn reupload_participant(msg: &StoredMessage) -> Option<&str> {
    msg.sender_jid.as_deref().filter(|_| is_group_jid(&msg.chat_jid))
}

fn ingest_history_sync(
    store: &WaStore,
    hs: &wa::HistorySync,
    state: &SyncState,
) {
    for mapping in &hs.phone_number_to_lid_mappings {
        if let (Some(lid), Some(pn)) = (mapping.lid_jid.as_deref(), mapping.pn_jid.as_deref()) {
            state.check_saved(store.upsert_lid_mapping(lid, pn));
        }
    }

    for p in &hs.pushnames {
        if let (Some(id), Some(name)) = (p.id.as_deref(), p.pushname.as_deref()) {
            state.check_saved(store.upsert_contact(id, None, None, None, Some(name)));
        }
    }

    let mut parsed_msgs = Vec::new();
    let mut chat_count = 0usize;

    for conv in &hs.conversations {
        let chat_jid = normalize_jid(&conv.id);
        if chat_jid.is_empty()
            || chat_jid == "status@broadcast"
            || chat_jid.ends_with("@newsletter")
        {
            continue;
        }
        chat_count += 1;

        let ts = conv
            .conversation_timestamp
            .or(conv.last_msg_timestamp)
            .unwrap_or(0) as i64;
        let name = conv
            .name
            .as_deref()
            .or(conv.display_name.as_deref())
            .filter(|s| !s.is_empty());

        state.check_saved(store.upsert_chat(
            &chat_jid,
            name,
            Some(is_group_jid(&chat_jid)),
            ts,
            conv.unread_count.unwrap_or(0),
            conv.archived.unwrap_or(false),
        ));

        let addresses = [Some(chat_jid.as_str()), conv.pn_jid.as_deref(), conv.lid_jid.as_deref()];
        for (i, a) in addresses.iter().enumerate() {
            for b in &addresses[i + 1..] {
                if let (Some(a), Some(b)) = (a, b) {
                    state.check_saved(store.link_identities(a, b));
                }
            }
        }

        for hmsg in &conv.messages {
            if let Some(info) = hmsg.message.as_option()
                && let Some(sm) = parse_web_message_info(&chat_jid, info)
            {
                parsed_msgs.push(sm);
            }
        }
    }

    // Count what was saved, not what was received
    let msg_count = state
        .check_saved(store.upsert_messages(&parsed_msgs))
        .unwrap_or(0);

    state.last_history_ms.store(now_millis(), Ordering::Relaxed);
    state.chunks.fetch_add(1, Ordering::Relaxed);
    state.chats.fetch_add(chat_count, Ordering::Relaxed);
    state.messages.fetch_add(msg_count, Ordering::Relaxed);
    state.history_notify.notify_waiters();
}

#[cfg(test)]
mod tests {
    use super::*;
    use waproto::proto;
    use waproto::protobuf::MessageField;

    const LID: &str = "999888777@lid";
    const PN: &str = "5215512345678@s.whatsapp.net";

    fn history_msg(remote_jid: &str, id: &str, ts: u64) -> wa::HistorySyncMsg {
        let mut key = wa::MessageKey::default();
        key.remote_jid = Some(remote_jid.into());
        key.id = Some(id.into());
        key.from_me = Some(false);
        let mut info = wa::WebMessageInfo::default();
        info.key = key.into();
        info.message = MessageField::some(proto!(wa::Message { conversation: "hola" }));
        info.message_timestamp = Some(ts);
        let mut msg = wa::HistorySyncMsg::default();
        msg.message = MessageField::some(info);
        msg
    }

    #[test]
    fn history_split_across_phone_and_lid_is_one_chat() {
        let store = WaStore::open_in_memory().unwrap();
        let mut conv = wa::Conversation::default();
        conv.id = LID.into();
        conv.name = Some("Ana".into());
        // Only the other address is given; the conversation id is the LID
        conv.pn_jid = Some(PN.into());
        conv.messages = vec![
            history_msg(PN, "A", 1700000000),
            history_msg(LID, "B", 1700000100),
            history_msg(LID, "A", 1700000000),
        ];
        let mut hs = wa::HistorySync::default();
        hs.conversations = vec![conv];
        ingest_history_sync(&store, &hs, &SyncState::new());

        let chats = store.list_chats().unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(chats[0].display_name, "Ana");
        assert_eq!(chats[0].message_count, 2);
        assert_eq!(chats[0].phone_number.as_deref(), Some("+5215512345678"));

        for jid in [LID, PN] {
            let ids: Vec<_> = store
                .get_messages(jid, None, None)
                .unwrap()
                .into_iter()
                .map(|m| m.msg_id)
                .collect();
            assert_eq!(ids, ["A", "B"], "via {jid}");
            assert_eq!(store.get_oldest_message(jid).unwrap().unwrap().msg_id, "A");
        }
    }

    #[tokio::test]
    async fn backfill_waits_for_its_own_answer() {
        let state = Arc::new(SyncState::new());
        // Unrelated history does not count as the answer
        state.chunks.fetch_add(1, Ordering::SeqCst);
        assert!(!state.wait_for_on_demand(0, Duration::from_millis(300)).await);

        let phone = Arc::clone(&state);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(100)).await;
            phone.on_demand_chunks.fetch_add(1, Ordering::SeqCst);
        });
        assert!(state.wait_for_on_demand(0, Duration::from_secs(5)).await);
    }

    #[test]
    fn only_group_media_requests_name_the_sender() {
        let parse = |chat: &str| {
            let msg = proto!(wa::Message { conversation: "x" });
            parse_message_parts(chat, "A", Some(LID), None, false, 1700000000, &msg).unwrap()
        };
        assert_eq!(reupload_participant(&parse("1@g.us")), Some(LID));
        assert_eq!(reupload_participant(&parse(LID)), None);
    }

    #[test]
    fn failed_saves_are_reported_and_not_counted() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("store.sqlite");
        let store = WaStore::open(&path).unwrap();
        rusqlite::Connection::open(&path)
            .unwrap()
            .execute_batch("DROP TABLE messages")
            .unwrap();
        let mut conv = wa::Conversation::default();
        conv.id = PN.into();
        conv.messages = vec![history_msg(PN, "A", 1700000000)];
        let mut hs = wa::HistorySync::default();
        hs.conversations = vec![conv];
        let state = SyncState::new();
        ingest_history_sync(&store, &hs, &state);
        assert_eq!(state.snapshot().messages, 0);
        let err = state.save_error.lock().unwrap().clone().unwrap();
        assert!(err.contains("messages"), "{err}");
    }

    #[test]
    fn stops_asking_a_silent_phone_but_tries_now_and_then() {
        let phone = Patience::default();
        for i in 0..Patience::LIMIT as u64 {
            assert!(phone.may_ask(1_000 + i), "at first everything is asked");
        }
        for _ in 0..Patience::LIMIT - 1 {
            phone.heard(false);
        }
        assert!(!phone.is_over());
        phone.heard(false);
        assert!(phone.is_over() && !phone.may_ask(5_000));

        let later = 5_000 + Patience::RETRY_MS;
        assert!(phone.may_ask(later), "one question to see if it woke up");
        assert!(!phone.may_ask(later), "and only one");
        phone.heard(true);
        assert!(!phone.is_over() && phone.may_ask(later) && phone.may_ask(later));
    }

    #[test]
    fn qr_codes_run_out_only_when_not_replaced_or_scanned() {
        let state = SyncState::new();
        assert!(!state.qr_codes_ran_out(1_000_000));
        state.qr_expires_ms.store(60_000, Ordering::SeqCst);
        assert!(!state.qr_codes_ran_out(60_000 + QR_GRACE_MS));
        assert!(state.qr_codes_ran_out(60_001 + QR_GRACE_MS));
        // A new code, then a successful scan
        state.qr_expires_ms.store(80_000, Ordering::SeqCst);
        assert!(!state.qr_codes_ran_out(75_000));
        state.qr_expires_ms.store(0, Ordering::SeqCst);
        assert!(!state.qr_codes_ran_out(1_000_000));
    }

    fn progress(fresh_link: bool) -> SyncProgress {
        SyncProgress {
            fresh_link,
            may_skip: false,
            chunks: 0,
            complete: false,
            elapsed_ms: 5_000,
            quiet_ms: 5_000,
        }
    }

    #[test]
    fn first_sync_waits_for_history() {
        let max = 45_000;
        // Nothing yet, even with messages left over from an earlier link
        assert!(!SyncProgress { may_skip: true, ..progress(true) }.should_stop(max));
        assert!(SyncProgress { elapsed_ms: 45_000, ..progress(true) }.should_stop(max));

        // Chunks still arriving after the limit
        let flowing = SyncProgress { chunks: 9, elapsed_ms: 120_000, ..progress(true) };
        assert!(!flowing.should_stop(max));
        assert!(SyncProgress { quiet_ms: FRESH_LINK_QUIET_MS, ..flowing }.should_stop(max));

        let recent_done = SyncProgress { chunks: 9, complete: true, quiet_ms: 30_000, ..progress(true) };
        assert!(!recent_done.should_stop(max));
        let endless = SyncProgress { chunks: 9, elapsed_ms: FRESH_LINK_CAP_MS, ..progress(true) };
        assert!(endless.should_stop(max));
    }

    #[test]
    fn later_syncs_stop_early_only_when_messages_exist() {
        let max = 15_000;
        assert!(!progress(false).should_stop(max));
        assert!(SyncProgress { may_skip: true, ..progress(false) }.should_stop(max));
        assert!(SyncProgress { elapsed_ms: 15_000, ..progress(false) }.should_stop(max));
    }
}
