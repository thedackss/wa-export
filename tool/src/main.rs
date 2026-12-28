mod config;
mod exporters;
mod lang;
mod media;
mod parser;
mod phone;
mod recover;
mod search;
mod setup;
mod store;
mod transcribe;
mod tui;
mod types;
mod update;
mod whatsapp;
mod worker;

use std::fmt;
use std::fs;
use std::io::{self, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use anyhow::{Result, anyhow};
use chrono::{DateTime, Local, NaiveDate, TimeZone, Utc};
use clap::{Args, Parser, Subcommand};
use inquire::Select;

use crate::config::{AppConfig, ConfigOverrides, TranscribeMode, load_config};
use crate::lang::{tr, trf};
use crate::exporters::{ExportOptions, run_chat_export};
use crate::recover::MissingFiles;
use crate::search::{ChatInfo, Search, one_line};
use crate::store::{WaStore, fold_for_search};
use crate::types::ChatSummary;
use crate::whatsapp::{Reporter, SessionEvent, WhatsAppSession};

#[derive(Parser)]
#[command(
    name = "wa-export",
    version,
    about = "Exports your WhatsApp chats, with photos, audio, files and transcripts, to pages you can read offline.",
    after_help = "Made by zar.software. Not affiliated with WhatsApp."
)]
struct Cli {
    #[command(flatten)]
    common: CommonFlags,

    /// Without a command, opens the interactive app
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Args, Clone, Default)]
struct CommonFlags {
    /// Directory for session credentials and local SQLite cache
    #[arg(long, global = true)]
    data_dir: Option<PathBuf>,

    /// Export output directory
    #[arg(short = 'o', long, global = true)]
    out: Option<PathBuf>,

    /// Use already-synced local SQLite store without connecting to WhatsApp
    #[arg(long, global = true)]
    offline: bool,

    /// Seconds to wait for history sync chunks after connecting
    #[arg(long, global = true)]
    wait: Option<u64>,

    /// Transcription mode: auto | api | local | off
    #[arg(long, global = true)]
    transcribe: Option<String>,

    /// OpenAI-compatible /v1/audio/transcriptions URL (e.g. http://my-gpu-pc:8000/v1/audio/transcriptions)
    #[arg(long, global = true)]
    transcribe_url: Option<String>,

    /// Bearer API key if required by transcription server
    #[arg(long, global = true)]
    transcribe_key: Option<String>,

    /// Whisper model name for API server
    #[arg(long, global = true)]
    transcribe_model: Option<String>,

    /// Optional ISO-639-1 language hint (e.g. en, es)
    #[arg(long, global = true)]
    language: Option<String>,

    /// Local CPU Whisper model (tiny, base, small, medium). Default: small
    #[arg(long, global = true)]
    local_model: Option<String>,
}

#[derive(Subcommand)]
enum Commands {
    /// Link WhatsApp via terminal QR code and sync initial chat history
    Login {
        /// Seconds to wait for history sync chunks
        #[arg(long, default_value_t = 45)]
        wait_secs: u64,
    },
    /// Connect and refresh the local SQLite chat and message cache
    Sync {
        /// Seconds to wait for history sync chunks
        #[arg(long, default_value_t = 25)]
        wait_secs: u64,
    },
    /// List or search synced chats in the local SQLite store
    Chats {
        /// Filter by contact name, group title, or phone number
        #[arg(short = 's', long)]
        search: Option<String>,

        /// Maximum chats to print. Default: 40, or all of them with --json
        #[arg(short = 'n', long)]
        limit: Option<usize>,

        /// Include threads that hold no messages, which WhatsApp does not show
        #[arg(short = 'a', long)]
        all: bool,

        /// Print JSON, for scripts and AI agents
        #[arg(long)]
        json: bool,
    },
    /// Find messages in the saved chats, also in transcripts, without connecting
    Search {
        /// Words that the message has to contain, in any order and ignoring accents
        #[arg(required = true)]
        words: Vec<String>,

        /// Only in the chats that match this name, phone number or id
        #[arg(short = 'c', long)]
        chat: Option<String>,

        /// Only messages on or after YYYY-MM-DD
        #[arg(long)]
        since: Option<String>,

        /// Only messages on or before YYYY-MM-DD
        #[arg(long)]
        until: Option<String>,

        /// Maximum messages to print, the newest first
        #[arg(short = 'n', long, default_value_t = 50)]
        limit: usize,

        /// Also print this many messages before and after each one
        #[arg(short = 'C', long, default_value_t = 0)]
        context: usize,

        /// Print JSON, for scripts and AI agents
        #[arg(long)]
        json: bool,
    },
    /// Export a chat by name/phone query (or interactive search if omitted)
    Export {
        /// Contact name, group title, phone number (or part of them), or id
        query: Option<String>,

        /// Skip media downloads
        #[arg(long)]
        no_media: bool,

        /// Skip HTML viewer output
        #[arg(long)]
        no_html: bool,

        /// Skip Markdown output
        #[arg(long)]
        no_markdown: bool,

        /// Request N batches (~50 messages each) of older history from phone
        #[arg(long, default_value_t = 0)]
        backfill: usize,

        /// Only export messages on or after YYYY-MM-DD
        #[arg(long)]
        since: Option<String>,

        /// Only export messages on or before YYYY-MM-DD
        #[arg(long)]
        until: Option<String>,

        /// Look for missing files in this folder, such as a copy of the phone's WhatsApp/Media
        #[arg(long, value_name = "PATH")]
        media_folder: Option<PathBuf>,
    },
    /// Delete saved WhatsApp session credentials
    Logout {
        /// Also delete the local SQLite message and transcript cache
        #[arg(long)]
        all: bool,
    },
}

fn chat_table_header() -> &'static str {
    tr!(
        "LAST MESSAGE  MESSAGES  FILES  PHONE             NAME",
        "ÚLTIMO MSJ    MENSAJES  ARCH.  TELÉFONO          NOMBRE"
    )
}

/// One aligned table row. The name goes last: emoji and combining characters have
/// unpredictable widths and would push any column after them out of line.
fn chat_row(chat: &ChatSummary) -> String {
    format!(
        "{:<12}  {:>8}  {:>5}  {:<16}  {}",
        format_short_date(chat.last_message_ts),
        chat.message_count,
        chat.media_count,
        chat.phone_label(),
        chat.name_label(),
    )
}

fn print_chat_table(chats: &[ChatSummary]) {
    let (archived, active): (Vec<_>, Vec<_>) = chats.iter().partition(|c| c.archived);
    for (title, group) in [("CHATS", active), (tr!("ARCHIVED", "ARCHIVADOS"), archived)] {
        if group.is_empty() {
            continue;
        }
        println!("\n{title} ({})\n", group.len());
        println!("  {}", chat_table_header());
        for chat in group {
            println!("  {}", chat_row(chat));
        }
    }
}

struct ChatChoice(ChatSummary);

impl fmt::Display for ChatChoice {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let archived = if self.0.archived { "  [archived]" } else { "" };
        write!(f, "{}{archived}", chat_row(&self.0))
    }
}

fn format_short_date(ts: i64) -> String {
    if ts <= 0 {
        return "-".to_string();
    }
    DateTime::<Utc>::from_timestamp(ts, 0)
        .map(|d| d.with_timezone(&Local).format("%Y-%m-%d").to_string())
        .unwrap_or_else(|| "-".to_string())
}

/// Reads a date in local time, the same one the exports show.
fn parse_date_flag(val: Option<&str>, end_of_day: bool) -> Result<Option<i64>> {
    let Some(raw) = val else {
        return Ok(None);
    };
    let date = NaiveDate::parse_from_str(raw.trim(), "%Y-%m-%d")
        .map_err(|_| anyhow!("Invalid date '{raw}'. Expected YYYY-MM-DD."))?;
    // A DST change can skip midnight itself: take the first hour that exists
    let start_of = |d: NaiveDate| {
        (0..24)
            .filter_map(|h| d.and_hms_opt(h, 0, 0))
            .find_map(|dt| Local.from_local_datetime(&dt).earliest())
            .map(|dt| dt.timestamp())
            .ok_or_else(|| anyhow!("Invalid date '{raw}'."))
    };
    Ok(Some(if end_of_day {
        let next = date.succ_opt().ok_or_else(|| anyhow!("Invalid date '{raw}'."))?;
        start_of(next)? - 1
    } else {
        start_of(date)?
    }))
}

fn render_progress(label: &str, done: usize, total: usize, extra: Option<&str>) {
    // In a script every step would be one more line
    if done < total && !io::stdout().is_terminal() {
        return;
    }
    let pct = if total > 0 { (done * 100) / total } else { 100 };
    let width = 22usize;
    let filled = (pct * width) / 100;
    let bar = format!("{}{}", "#".repeat(filled), "-".repeat(width - filled));
    let suffix = extra
        .map(|s| {
            let clipped: String = s.chars().take(36).collect();
            format!(" {clipped}")
        })
        .unwrap_or_default();
    print!("\r  {label} [{bar}] {done}/{total} ({pct}%){suffix}   ");
    if done >= total {
        println!();
    }
    let _ = io::stdout().flush();
}

fn build_config(flags: &CommonFlags) -> AppConfig {
    load_config(ConfigOverrides {
        data_dir: flags.data_dir.clone(),
        out_dir: flags.out.clone(),
        transcribe_mode: flags.transcribe.as_deref().map(TranscribeMode::parse),
        transcribe_url: flags.transcribe_url.clone(),
        transcribe_api_key: flags.transcribe_key.clone(),
        transcribe_model: flags.transcribe_model.clone(),
        transcribe_language: flags.language.clone(),
        local_whisper_model: flags.local_model.clone(),
    })
}

fn print_session_event(event: SessionEvent) {
    match event {
        SessionEvent::QrCode(code) => println!(
            "\nScan this QR code in WhatsApp (Linked Devices -> Link a Device):\n\n{code}"
        ),
        SessionEvent::PairingFailed(error) => eprintln!("Pairing failed: {error}"),
        SessionEvent::HistoryProgress(now, percent) => {
            let percent = percent.map(|p| format!(" ({p}%)")).unwrap_or_default();
            eprint!(
                "\r  Syncing history: {} chunks, {} chats, {} messages{percent}   ",
                now.chunks, now.chats, now.messages
            );
        }
    }
}

/// Opens the database and uses the language saved in it.
fn open_store(config: &AppConfig) -> Result<WaStore> {
    let store = WaStore::open(&config.store_db_path)?;
    lang::set(lang::choose(store.setting(lang::SETTING)?.as_deref()));
    Ok(store)
}

/// Deletes the saved link to WhatsApp. True if there was one.
fn remove_session(config: &AppConfig) -> io::Result<bool> {
    let mut removed = false;
    for ext in ["", "-wal", "-shm"] {
        let path = PathBuf::from(format!("{}{ext}", config.session_db_path.display()));
        if path.exists() {
            fs::remove_file(&path)?;
            removed = true;
        }
    }
    Ok(removed)
}

async fn connect_and_sync(
    config: &AppConfig,
    store: &WaStore,
    wait_override: Option<u64>,
) -> Result<Arc<WhatsAppSession>> {
    println!("Connecting to WhatsApp...");
    let session = WhatsAppSession::connect(
        &config.session_db_path,
        store.clone(),
        Arc::new(print_session_event) as Reporter,
    )
    .await?;
    println!("Connected to WhatsApp.");

    let wait_secs = wait_override.unwrap_or(if session.shown_qr() { 35 } else { 15 });
    if wait_secs > 0 {
        if session.shown_qr() {
            println!(
                "  Receiving history from your phone. This can take several minutes: keep WhatsApp open on it."
            );
        } else {
            println!("  Waiting up to {wait_secs}s for history sync chunks...");
        }
        let counters = session.wait_for_sync(wait_secs, wait_override.is_none()).await;
        if counters.chunks > 0 {
            eprintln!();
        }
    }

    if let Some(err) = session.save_error() {
        session.shutdown().await;
        return Err(anyhow!("received data could not be saved to the local database: {err}"));
    }

    let stats = store.get_stats()?;
    println!(
        "Local store ready: {} chats, {} messages, {} contacts, {} cached transcripts.\n",
        stats.chats, stats.messages, stats.contacts, stats.transcripts
    );

    Ok(Arc::new(session))
}

/// The chats a name, number or id can mean.
fn matching_chats(store: &WaStore, query: &str) -> Result<Vec<ChatSummary>> {
    let mut matches = store.search_chats(query)?;
    if matches.iter().any(ChatSummary::is_listed_on_phone) {
        matches.retain(ChatSummary::is_listed_on_phone);
    }
    Ok(matches)
}

/// Without a keyboard there is no menu to choose from.
fn can_ask() -> bool {
    io::stdin().is_terminal() && io::stdout().is_terminal()
}

/// What to say when there is no menu: the ids are never repeated, so any of them works.
fn too_many_matches(query: &str, chats: &[ChatSummary]) -> anyhow::Error {
    const SHOWN: usize = 25;
    let mut text = trf!(
        "{} chats match \"{query}\". Run it again with the id of one of them:",
        "{} chats coinciden con \"{query}\". Repite el comando con el id de uno de ellos:",
        chats.len()
    );
    for chat in chats.iter().take(SHOWN) {
        text += &format!("\n  {:<34}  {}", chat.jid, chat_row(chat));
    }
    if chats.len() > SHOWN {
        text += &trf!("\n  ... and {} more", "\n  ... y {} más", chats.len() - SHOWN);
    }
    anyhow!(text)
}

fn pick_chat_interactive(store: &WaStore) -> Result<Option<ChatSummary>> {
    let mut chats = store.list_chats()?;
    chats.retain(ChatSummary::is_listed_on_phone);
    if chats.is_empty() {
        println!("No chats synced yet. Try running 'wa-export sync --wait-secs 45' first.");
        return Ok(None);
    }

    let choices: Vec<ChatChoice> = chats.into_iter().map(ChatChoice).collect();
    let chosen = Select::new(
        "Search chat (type name, group title, or phone number):",
        choices,
    )
    .with_page_size(12)
    .with_scorer(&|input, option, text, idx| {
        Select::<ChatChoice>::DEFAULT_SCORER(
            &fold_for_search(input),
            option,
            &fold_for_search(text),
            idx,
        )
    })
    .prompt_skippable()?;

    Ok(chosen.map(|c| c.0))
}

async fn run_single_export(
    chat: &ChatSummary,
    store: &WaStore,
    session: Option<&Arc<WhatsAppSession>>,
    config: &AppConfig,
    opts: &ExportOptions,
    backfill_batches: usize,
    media_folder: Option<&Path>,
) -> Result<()> {
    if let Some(sess) = session
        && backfill_batches > 0
    {
        println!("\nRequesting up to {backfill_batches} older history batches from phone...");
        let result = sess
            .fetch_older_history(&chat.jid, backfill_batches, 50, |b, add, total| {
                println!("  Batch {b}: +{add} messages (total {total})");
            })
            .await?;
        if let Some(err) = sess.save_error() {
            return Err(anyhow!("older messages could not be saved: {err}"));
        }
        let why = result.end.explain();
        println!("Backfill: +{} older messages ({why}).\n", result.added);
    }

    if let Some(folder) = media_folder.filter(|_| opts.include_media) {
        let mut missing =
            MissingFiles::of_chats(store, &config.out_dir, std::slice::from_ref(chat), &Default::default())?;
        let wanted = missing.len();
        let found = missing.find_in_folder(folder)?;
        println!("Found {found} of {wanted} files in {}.", folder.display());
    }

    let engine = config.transcribe.effective_engine();
    if opts.include_media && engine != TranscribeMode::Off {
        match engine {
            TranscribeMode::Api => {
                println!(
                    "  Transcription backend: API/GPU ({}, model={})",
                    config.transcribe.url.as_deref().unwrap_or("unset"),
                    config.transcribe.model
                );
            }
            TranscribeMode::Local => {
                println!(
                    "  Transcription backend: Local CPU ({})",
                    config.transcribe.local_model
                );
            }
            _ => {}
        }
    }

    println!("\nExporting \"{}\"...", chat.display_name);
    let out = run_chat_export(
        chat,
        store,
        config,
        session,
        opts,
        |done, total| render_progress("Media     ", done, total, None),
        |done, total, file| render_progress("Transcribe", done, total, Some(file)),
    )
    .await?;

    println!("\nExport finished.");
    println!("  Folder:    {}", out.export_dir.display());
    if let Some(p) = &out.html_path {
        println!("  HTML view: {}", p.display());
    }
    if let Some(p) = &out.markdown_path {
        println!("  Markdown:  {}", p.display());
    }
    println!("  JSON data: {}", out.json_path.display());
    println!(
        "  Totals:    {} messages, {} media files, {} transcripts",
        out.meta.message_count, out.meta.media_count, out.meta.transcript_count
    );
    for (what, failures) in [
        ("media file(s) could not be downloaded", &out.media_failures),
        ("transcription(s) failed", &out.transcript_failures),
    ] {
        for (count, reason) in &failures.0 {
            println!("  WARNING:   {count} {what}: {reason}");
        }
    }
    println!();
    Ok(())
}

#[tokio::main]
async fn main() -> Result<()> {
    let cli = Cli::parse();
    let config = build_config(&cli.common);

    match cli.command {
        None => {
            if !io::stdin().is_terminal() || !io::stdout().is_terminal() {
                return Err(anyhow!(
                    "the interactive app needs a terminal. See 'wa-export --help' for commands to use in scripts."
                ));
            }
            let store = open_store(&config)?;
            tui::run(config, store, cli.common.offline).await?;
        }
        Some(Commands::Login { wait_secs }) => {
            let store = open_store(&config)?;
            let sess = connect_and_sync(&config, &store, Some(wait_secs)).await?;
            if let Ok(owned) = Arc::try_unwrap(sess) {
                owned.shutdown().await;
            }
        }
        Some(Commands::Sync { wait_secs }) => {
            let store = open_store(&config)?;
            let sess = connect_and_sync(&config, &store, Some(wait_secs)).await?;
            if let Ok(owned) = Arc::try_unwrap(sess) {
                owned.shutdown().await;
            }
        }
        Some(Commands::Chats { search, limit, all, json }) => {
            let store = open_store(&config)?;
            let chats = match search.as_deref() {
                Some(q) => store.search_chats(q)?,
                None => store.list_chats()?,
            };
            let found = chats.len();
            let chats: Vec<_> = chats
                .into_iter()
                .filter(|c| all || c.is_listed_on_phone())
                .collect();
            if json {
                let limit = limit.unwrap_or(usize::MAX);
                let list: Vec<_> = chats.iter().take(limit).map(ChatInfo::from).collect();
                println!("{}", serde_json::to_string_pretty(&list)?);
                return Ok(());
            }
            let limit = limit.unwrap_or(40);
            let hidden = found - chats.len();
            if chats.is_empty() {
                println!("{}", tr!("No matching chats found.", "Ningún chat coincide."));
            }
            print_chat_table(&chats[..chats.len().min(limit)]);
            if chats.len() > limit {
                println!(
                    "\n... and {} more. Use --limit to see them or --search to narrow.",
                    chats.len() - limit
                );
            }
            if hidden > 0 {
                println!(
                    "\n{}",
                    trf!(
                        "{hidden} empty chats hidden. Use --all to include them.",
                        "{hidden} chats vacíos ocultos. Usa --all para incluirlos."
                    )
                );
            }
        }
        Some(Commands::Search { words, chat, since, until, limit, context, json }) => {
            let search = Search {
                words,
                since: parse_date_flag(since.as_deref(), false)?,
                until: parse_date_flag(until.as_deref(), true)?,
                limit: Some(limit),
                context,
            };
            let store = open_store(&config)?;
            let chats = match chat.as_deref() {
                Some(query) => matching_chats(&store, query)?,
                None => store.list_chats()?,
            };
            if let Some(query) = chat.filter(|_| chats.is_empty()) {
                return Err(anyhow!("No chats matched \"{query}\"."));
            }
            let results = search.run(&store, &chats)?;
            if json {
                println!("{}", serde_json::to_string_pretty(&results.matches)?);
                let shown = results.matches.len();
                if results.total > shown {
                    eprintln!("The {shown} newest of {} messages. Use --limit to see more.", results.total);
                }
                return Ok(());
            }
            for found in &results.matches {
                println!("{}", one_line(&found.chat));
                for line in &found.before {
                    println!("    {line}");
                }
                println!("  > {}", found.message);
                for line in &found.after {
                    println!("    {line}");
                }
                println!();
            }
            let shown = results.matches.len();
            if results.total == 0 {
                println!("{}", tr!("No messages found.", "No se encontraron mensajes."));
            } else if results.total > shown {
                println!("{}", trf!(
                    "The {shown} newest of {} messages. Use --limit to see more.",
                    "Los {shown} más nuevos de {} mensajes. Usa --limit para ver más.",
                    results.total
                ));
            } else {
                println!("{}", trf!("Messages found: {shown}", "Mensajes encontrados: {shown}"));
            }
        }
        Some(Commands::Export {
            query,
            no_media,
            no_html,
            no_markdown,
            backfill,
            since,
            until,
            media_folder,
        }) => {
            let since_ts = parse_date_flag(since.as_deref(), false)?;
            let until_ts = parse_date_flag(until.as_deref(), true)?;
            let store = open_store(&config)?;
            if !can_ask() {
                // Before connecting, which takes a while
                let Some(query) = query.as_deref() else {
                    return Err(anyhow!("say which chat to export. 'wa-export chats' lists them."));
                };
                let matches = matching_chats(&store, query)?;
                if matches.len() > 1 {
                    return Err(too_many_matches(query, &matches));
                }
            }
            let session = if !cli.common.offline {
                Some(connect_and_sync(&config, &store, cli.common.wait).await?)
            } else {
                None
            };

            let chat = match query.as_deref() {
                Some(q) => {
                    let matches = matching_chats(&store, q)?;
                    if matches.is_empty() {
                        return Err(anyhow!("No chats matched \"{q}\"."));
                    } else if matches.len() == 1 {
                        Some(matches.into_iter().next().unwrap())
                    } else if !can_ask() {
                        return Err(too_many_matches(q, &matches));
                    } else {
                        let choices: Vec<ChatChoice> =
                            matches.into_iter().take(25).map(ChatChoice).collect();
                        Select::new(&format!("Multiple chats matched \"{q}\". Select one:"), choices)
                            .prompt_skippable()?
                            .map(|c| c.0)
                    }
                }
                None => pick_chat_interactive(&store)?,
            };

            if let Some(ch) = chat {
                let opts = ExportOptions {
                    include_media: !no_media,
                    include_html: !no_html,
                    include_markdown: !no_markdown,
                    since_ts,
                    until_ts,
                    ..ExportOptions::default()
                };
                run_single_export(&ch, &store, session.as_ref(), &config, &opts, backfill, media_folder.as_deref())
                    .await?;
            }

            if let Some(sess) = session
                && let Ok(owned) = Arc::try_unwrap(sess)
            {
                owned.shutdown().await;
            }
        }
        Some(Commands::Logout { all }) => {
            let removed = remove_session(&config)?;
            if removed {
                println!("Removed WhatsApp session at {}", config.session_db_path.display());
            } else {
                println!("No saved session found.");
            }
            if all {
                for ext in ["", "-wal", "-shm"] {
                    let p = PathBuf::from(format!("{}{ext}", config.store_db_path.display()));
                    if p.exists() {
                        fs::remove_file(&p)?;
                    }
                }
                println!("Removed local SQLite store at {}", config.store_db_path.display());
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exporters::html::render_html_viewer;
    use crate::exporters::markdown::render_markdown;
    use crate::parser::parse_message_parts;
    use crate::transcribe::{transcribe_media_file, transcribe_via_api};
    use crate::types::{ExportMeta, ExportedMessage, MessageKind};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;
    use waproto::whatsapp as wa;

    #[test]
    fn parses_text_voice_video_and_quoted_messages() {
        use waproto::proto;
        use waproto::protobuf::MessageField;

        let text_wa = proto!(wa::Message {
            conversation: "Hola!",
        });
        let m1 = parse_message_parts(
            "5215512345678@s.whatsapp.net",
            "m1",
            Some("5215512345678@s.whatsapp.net"),
            Some("Ana"),
            false,
            1700000000,
            &text_wa,
        )
        .unwrap();
        assert_eq!(m1.kind, MessageKind::Text);
        assert_eq!(m1.text.as_deref(), Some("Hola!"));
        assert!(!m1.has_media);

        let voice_wa = proto!(wa::Message {
            audio_message: MessageField::some(proto!(wa::message::AudioMessage {
                ptt: Some(true),
                seconds: Some(14),
                mimetype: "audio/ogg; codecs=opus",
            })),
        });
        let m2 = parse_message_parts(
            "5215512345678@s.whatsapp.net",
            "m2",
            None,
            None,
            false,
            1700000060,
            &voice_wa,
        )
        .unwrap();
        assert_eq!(m2.kind, MessageKind::Voice);
        assert!(m2.has_media);
        assert_eq!(m2.media_seconds, Some(14));

        let video_ephemeral = proto!(wa::Message {
            ephemeral_message: MessageField::some(proto!(wa::message::FutureProofMessage {
                message: MessageField::some(proto!(wa::Message {
                    video_message: MessageField::some(proto!(wa::message::VideoMessage {
                        caption: "Check this clip",
                        seconds: Some(8),
                        mimetype: "video/mp4",
                    })),
                })),
            })),
        });
        let m3 = parse_message_parts(
            "5215512345678@s.whatsapp.net",
            "m3",
            None,
            None,
            true,
            1700000120,
            &video_ephemeral,
        )
        .unwrap();
        assert_eq!(m3.kind, MessageKind::Video);
        assert_eq!(m3.caption.as_deref(), Some("Check this clip"));
        assert!(m3.has_media);

        let reply_wa = proto!(wa::Message {
            extended_text_message: MessageField::some(proto!(wa::message::ExtendedTextMessage {
                text: "Sounds good!",
                context_info: MessageField::some(proto!(wa::ContextInfo {
                    stanza_id: "m1",
                    participant: "5215512345678@s.whatsapp.net",
                    quoted_message: MessageField::some(proto!(wa::Message {
                        conversation: "Hola!",
                    })),
                })),
            })),
        });
        let m4 = parse_message_parts(
            "5215512345678@s.whatsapp.net",
            "m4",
            None,
            None,
            true,
            1700000180,
            &reply_wa,
        )
        .unwrap();
        assert_eq!(m4.quoted_msg_id.as_deref(), Some("m1"));
        assert_eq!(m4.quoted_text.as_deref(), Some("Hola!"));
    }

    #[test]
    fn store_resolves_lid_and_searches_by_name_or_phone() {
        let store = WaStore::open_in_memory().unwrap();
        store
            .upsert_lid_mapping("999888777@lid", "5215512345678@s.whatsapp.net")
            .unwrap();
        store
            .upsert_contact(
                "5215512345678@s.whatsapp.net",
                None,
                None,
                Some("Carlos Mendoza"),
                Some("Carlitos"),
            )
            .unwrap();
        store
            .upsert_chat("999888777@lid", None, Some(false), 1700000500, 0, false)
            .unwrap();
        store
            .upsert_chat(
                "120363000111222@g.us",
                Some("Family Trip 2026"),
                Some(true),
                1700000900,
                0,
                false,
            )
            .unwrap();

        let by_name = store.search_chats("carlos").unwrap();
        assert_eq!(by_name.len(), 1);
        assert_eq!(by_name[0].display_name, "Carlos Mendoza");
        assert_eq!(by_name[0].phone_number.as_deref(), Some("+5215512345678"));

        let by_phone = store.search_chats("551-234-5678").unwrap();
        assert_eq!(by_phone.len(), 1);
        assert_eq!(by_phone[0].jid, "999888777@lid");

        let by_group = store.search_chats("family").unwrap();
        assert_eq!(by_group.len(), 1);
        assert!(by_group[0].is_group);
    }

    #[tokio::test]
    async fn api_transcription_caches_in_sqlite_and_escapes_html() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hits = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let hits_srv = Arc::clone(&hits);

        let srv = tokio::spawn(async move {
            for _ in 0..2 {
                let Ok((mut sock, _)) = listener.accept().await else {
                    break;
                };
                hits_srv.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let mut buf = vec![0u8; 8192];
                let _ = sock.read(&mut buf).await;
                let body = r#"{"text":"Remember the <script>alert(1)</script> charger!","language":"en"}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = sock.write_all(resp.as_bytes()).await;
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let mp3 = tmp.path().join("sample.mp3");
        fs::write(&mp3, b"ID3-fake-audio").unwrap();

        let url = format!("http://{addr}/v1/audio/transcriptions");
        let http = reqwest::Client::new();
        let direct = transcribe_via_api(&http, &mp3, &url, Some("tok"), "large-v3-turbo", None)
            .await
            .unwrap();
        assert!(direct.text.contains("charger!"));
        assert_eq!(direct.language.as_deref(), Some("en"));

        let store = WaStore::open(&tmp.path().join("store.sqlite")).unwrap();
        let cfg = crate::config::TranscribeConfig {
            mode: TranscribeMode::Api,
            url: Some(url),
            api_key: Some("tok".to_string()),
            model: "large-v3-turbo".to_string(),
            language: None,
            local_model: "base".to_string(),
            tools_dir: tmp.path().join("whisper"),
            worker: Arc::default(),
        };

        let first = transcribe_media_file(&http, &mp3, MessageKind::Audio, &cfg, Some(&store))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(first.engine, "api");

        let second = transcribe_media_file(&http, &mp3, MessageKind::Audio, &cfg, Some(&store))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(second.engine, "cache");
        assert_eq!(hits.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Already transcribed: nothing to do, also when no language is asked for
        for (language, pending) in [(None, false), (Some("es"), true)] {
            let cfg = crate::config::TranscribeConfig {
                language: language.map(str::to_string),
                ..cfg.clone()
            };
            let needed =
                crate::transcribe::needs_transcription(&mp3, MessageKind::Audio, &cfg, &store);
            assert_eq!(needed.await.unwrap(), pending, "{language:?}");
        }

        srv.abort();

        let meta = ExportMeta {
            chat_jid: "123@s.whatsapp.net".to_string(),
            chat_name: "Elena".to_string(),
            phone_number: Some("+123".to_string()),
            is_group: false,
            exported_at: "2026-12-24T00:00:00Z".to_string(),
            message_count: 1,
            media_count: 0,
            transcript_count: 1,
            date_range: None,
        };
        let msgs = vec![ExportedMessage {
            id: "m1".to_string(),
            timestamp: 1700000000,
            from_me: false,
            sender_jid: Some("123@s.whatsapp.net".to_string()),
            sender_name: "Elena".to_string(),
            kind: MessageKind::Text,
            text: Some("Hello </script> world!".to_string()),
            caption: None,
            quoted: None,
            media: None,
            media_error: None,
            transcript: Some(crate::types::ExportedTranscript {
                text: first.text,
                language: Some("en".to_string()),
                model: Some("large-v3-turbo".to_string()),
            }),
            transcript_error: None,
        }];

        let md = render_markdown(&meta, &msgs);
        assert!(md.contains("# Elena"));
        assert!(md.contains("**Transcript (en):**"));

        let html = render_html_viewer(&meta, &msgs);
        assert!(!html.contains("Hello </script> world!"));
        assert!(html.contains(r"Hello \u003c/script\u003e world!"));
    }

    fn parse_group_message(msg: &wa::Message) -> Option<crate::types::StoredMessage> {
        parse_message_parts(
            "120363000111222@g.us",
            "m1",
            Some("5215512345678@s.whatsapp.net"),
            None,
            false,
            1700000000,
            msg,
        )
    }

    #[test]
    fn keeps_messages_that_used_to_be_dropped() {
        use waproto::proto;
        use waproto::protobuf::MessageField;

        let key = || {
            MessageField::some(proto!(wa::message::SenderKeyDistributionMessage {
                group_id: "120363000111222@g.us",
            }))
        };
        let with_text = proto!(wa::Message {
            conversation: "Hola grupo",
            sender_key_distribution_message: key(),
        });
        let m = parse_group_message(&with_text).unwrap();
        assert_eq!(m.text.as_deref(), Some("Hola grupo"));
        let key_only = proto!(wa::Message { sender_key_distribution_message: key() });
        assert!(parse_group_message(&key_only).is_none());

        let round_video = proto!(wa::Message {
            ptv_message: MessageField::some(proto!(wa::message::VideoMessage { seconds: Some(5) })),
        });
        let m = parse_group_message(&round_video).unwrap();
        assert_eq!((m.kind, m.media_seconds), (MessageKind::Video, Some(5)));
        assert!(crate::parser::extract_media_ref(&round_video).is_some());

        let poll = || {
            MessageField::some(proto!(wa::message::PollCreationMessage { name: "Cena?" }))
        };
        for msg in [
            proto!(wa::Message { poll_creation_message_v5: poll() }),
            proto!(wa::Message { poll_creation_message_v6: poll() }),
            proto!(wa::Message {
                poll_creation_message_v4: MessageField::some(proto!(wa::message::FutureProofMessage {
                    message: MessageField::some(proto!(wa::Message { poll_creation_message: poll() })),
                })),
            }),
        ] {
            let m = parse_group_message(&msg).unwrap();
            assert_eq!(m.kind, MessageKind::Poll);
            assert_eq!(m.text.as_deref(), Some("Poll: Cena?"));
        }

        let buttons = proto!(wa::Message {
            buttons_message: MessageField::some(proto!(wa::message::ButtonsMessage {
                content_text: "Tu pedido va en camino",
            })),
        });
        let m = parse_group_message(&buttons).unwrap();
        assert_eq!(m.text.as_deref(), Some("Tu pedido va en camino"));
    }

    #[test]
    fn date_flags_cover_the_local_day() {
        let start = parse_date_flag(Some("2026-12-26"), false).unwrap().unwrap();
        let end = parse_date_flag(Some("2026-12-26"), true).unwrap().unwrap();
        let expected = Local.with_ymd_and_hms(2026, 12, 26, 0, 0, 0).unwrap();
        assert_eq!(start, expected.timestamp());
        assert_eq!(end, start + 24 * 3600 - 1);
        assert!(parse_date_flag(Some("26/12/2026"), false).is_err());
    }

    #[test]
    fn chat_rows_line_up() {
        let chat = |name: &str, phone: Option<&str>, is_group: bool, count: usize| ChatSummary {
            jid: "1@lid".to_string(),
            display_name: name.to_string(),
            phone_number: phone.map(str::to_string),
            is_group,
            message_count: count,
            media_count: 0,
            last_message_ts: 1700000000,
            archived: false,
            has_conversation: true,
        };
        let name_column = chat_table_header().find("NAME").unwrap();
        for (chat, name) in [
            (chat("Ana  🐾\nPérez", Some("+5215512345678"), false, 107), "Ana 🐾 Pérez"),
            (chat("+5215512345678", Some("+5215512345678"), false, 1), "(no name)"),
            (chat("Familia", None, true, 12345), "Familia"),
            (chat("197117574422546", None, false, 1), "197117574422546"),
        ] {
            assert_eq!(&chat_row(&chat)[name_column..], name);
        }
    }

    #[test]
    fn threads_with_only_notices_are_not_listed() {
        let store = WaStore::open_in_memory().unwrap();
        let message = |jid: &str, kind: MessageKind| {
            let text = waproto::proto!(wa::Message { conversation: "hola" });
            let mut m = parse_group_message(&text).unwrap();
            m.chat_jid = jid.to_string();
            m.kind = kind;
            m
        };
        store
            .upsert_messages(&[
                message("1@lid", MessageKind::System),
                message("2@lid", MessageKind::Text),
                message("3@lid", MessageKind::System),
                message("4@g.us", MessageKind::System),
            ])
            .unwrap();
        store.upsert_chat("3@lid", None, None, 0, 0, true).unwrap();

        let mut listed: Vec<_> = store
            .list_chats()
            .unwrap()
            .into_iter()
            .filter(ChatSummary::is_listed_on_phone)
            .map(|c| c.jid)
            .collect();
        listed.sort();
        assert_eq!(listed, ["2@lid", "3@lid", "4@g.us"]);
    }

    #[test]
    fn chat_search_ignores_case_and_accents() {
        let store = WaStore::open_in_memory().unwrap();
        // The second name uses combining accents
        for (jid, name) in [("1@g.us", "ÁNGEL Muñoz"), ("2@g.us", "A\u{301}ngel Mun\u{303}oz")] {
            store.upsert_chat(jid, Some(name), None, 1, 0, false).unwrap();
        }
        for q in ["ángel", "angel", "ÁNGEL", "munoz"] {
            assert_eq!(store.search_chats(q).unwrap().len(), 2, "{q}");
        }
    }

    #[tokio::test]
    async fn unreachable_server_is_told_apart_from_other_errors() {
        // Port 1 refuses connections
        let tmp = tempfile::tempdir().unwrap();
        let mp3 = tmp.path().join("a.mp3");
        fs::write(&mp3, b"x").unwrap();
        let http = crate::transcribe::http_client().unwrap();
        let err = transcribe_via_api(&http, &mp3, "http://127.0.0.1:1/x", None, "m", None)
            .await
            .unwrap_err();
        assert!(crate::transcribe::is_server_unreachable(&err));
        assert!(!crate::transcribe::is_server_unreachable(&anyhow!("HTTP 500")));
    }

    #[test]
    fn outdated_messages_table_is_replaced_only_when_empty() {
        let tmp = tempfile::tempdir().unwrap();
        let old_db = |name: &str, extra: &str| {
            let path = tmp.path().join(name);
            let conn = rusqlite::Connection::open(&path).unwrap();
            conn.execute_batch(&format!(
                "CREATE TABLE messages (chat_jid TEXT NOT NULL, msg_id TEXT NOT NULL,
                    timestamp INTEGER NOT NULL DEFAULT 0, raw_json TEXT NOT NULL,
                    PRIMARY KEY (chat_jid, msg_id));
                 CREATE INDEX idx_messages_chat_ts ON messages(chat_jid, timestamp); {extra}"
            ))
            .unwrap();
            path
        };

        let store = WaStore::open(&old_db("empty.sqlite", "")).unwrap();
        let text = waproto::proto!(wa::Message { conversation: "hola" });
        let msg = parse_group_message(&text).unwrap();
        store.upsert_messages(&[msg]).unwrap();
        assert_eq!(store.get_stats().unwrap().messages, 1);

        let used = old_db("used.sqlite", "INSERT INTO messages VALUES ('c', 'm', 1, '{}')");
        let err = WaStore::open(&used).err().unwrap().to_string();
        assert!(err.contains("older version"), "{err}");
    }

    #[cfg(unix)]
    #[test]
    fn databases_are_private_to_the_owner() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("store.sqlite");
        fs::write(&path, b"").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        let _store = WaStore::open(&path).unwrap();
        for entry in fs::read_dir(tmp.path()).unwrap() {
            let entry = entry.unwrap();
            let mode = entry.metadata().unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "{:?}", entry.file_name());
        }
    }
}
