//! Exports one or more chats in the background and reports how it goes.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use crate::config::{AppConfig, TranscribeMode};
use crate::exporters::{ExportOptions, Failures, build_export_folder_name, run_chat_export};
use crate::lang::{tr, trf};
use crate::media::download_chat_media;
use crate::phone::PhoneEvent;
use crate::recover::MissingFiles;
use crate::setup::{self, Download, Missing};
use crate::store::WaStore;
use crate::transcribe::needs_transcription;
use crate::types::ChatSummary;
use crate::whatsapp::{BackfillEnd, WhatsAppSession};

const BATCH_SIZE: i32 = 50;

pub struct JobRequest {
    pub chats: Vec<ChatSummary>,
    pub backfill: usize,
    pub include_media: bool,
    pub config: AppConfig,
    /// The user agreed to download what local transcription needs.
    pub install_tool: bool,
    /// Continues a job that stopped to ask about the download; older messages are fetched.
    pub so_far: Option<Summary>,
    pub known_errors: HashMap<String, String>,
    pub session: Option<Arc<WhatsAppSession>>,
    pub store: WaStore,
}

pub enum JobEvent {
    /// Local transcription needs a download first. The job ended without exporting.
    NeedsTool { missing: Missing, so_far: Summary },
    ToolFailed(String),
    Chat { index: usize, name: String },
    /// A step without a known length.
    Step(String),
    Progress { label: &'static str, done: usize, total: usize },
    Download(Download),
    Finished(Summary),
    Phone(PhoneEvent),
    /// Files found in the folder the user typed, or why it could not be searched.
    FolderSearched(Result<usize, String>),
}

#[derive(Default)]
pub struct Summary {
    pub chats: usize,
    pub messages: usize,
    pub media: usize,
    pub transcripts: usize,
    pub older: usize,
    /// What to open: the page of the chat, or the folder with all of them.
    pub path: PathBuf,
    /// Good to know, as opposed to `notes`, which are problems.
    pub info: Vec<String>,
    pub notes: Vec<String>,
    /// Files that are not in the export, and the reason by message.
    pub missing: usize,
    pub media_errors: HashMap<String, String>,
}

impl JobRequest {
    fn is_single(&self) -> bool {
        self.chats.len() == 1
    }

    /// A note about one chat, which names it when there are several.
    fn note(&self, chat: &ChatSummary, text: String) -> String {
        if self.is_single() { text } else { format!("{}: {text}", title(chat)) }
    }

    /// Whether some audio of these chats has no transcript yet. Downloads the audio that
    /// is not here: a file that can no longer be downloaded must not count.
    async fn has_pending_audio(&self) -> bool {
        for chat in &self.chats {
            let Ok(messages) = self.store.get_messages(&chat.jid, None, None) else { continue };
            let audio: Vec<_> =
                messages.into_iter().filter(|m| m.has_media && m.kind.is_transcribable()).collect();
            let folder = self.config.out_dir.join(build_export_folder_name(chat));
            let mut known_errors = self.store.gone_media(&chat.jid).unwrap_or_default();
            known_errors.extend(self.known_errors.clone());
            let files =
                download_chat_media(
                    &audio,
                    &folder,
                    self.session.as_ref(),
                    &self.store,
                    &known_errors,
                    6,
                    |_, _| {},
                )
                .await;
            for message in &audio {
                let path = files.get(&message.msg_id).and_then(|f| f.absolute_path.as_ref());
                if let Some(path) = path
                    && needs_transcription(path, message.kind, &self.config.transcribe, &self.store)
                        .await
                        .unwrap_or(true)
                {
                    return true;
                }
            }
        }
        false
    }
}

fn title(chat: &ChatSummary) -> String {
    if !chat.has_name() {
        chat.phone_label().to_string()
    } else {
        chat.name_label()
    }
}

pub async fn run(mut request: JobRequest, send: impl Fn(JobEvent) + Clone + Send + Sync + 'static) {
    if let Some(session) = &request.session {
        session.expect_answers();
    }
    let mut summary = match request.so_far.take() {
        Some(summary) => summary,
        None => fetch_older(&request, &send).await,
    };

    let transcribe = &request.config.transcribe;
    if request.include_media && transcribe.effective_engine() == TranscribeMode::Local {
        if request.install_tool {
            let report = |download| send(JobEvent::Download(download));
            if let Err(e) = setup::install(transcribe, report).await {
                return send(JobEvent::ToolFailed(format!("{e:#}")));
            }
        } else {
            send(JobEvent::Step(tr!("Checking what has to be transcribed", "Viendo qué hay que transcribir").to_string()));
            if let Some(missing) = setup::missing(transcribe).await
                && request.has_pending_audio().await
            {
                return send(JobEvent::NeedsTool { missing, so_far: summary });
            }
        }
    }

    export(&request, &send, &mut summary).await;
    // The speech model takes a lot of memory
    request.config.transcribe.worker.stop().await;
    if request.include_media {
        summary.missing =
            MissingFiles::of_chats(&request.store, &request.config.out_dir, &request.chats, &summary.media_errors)
                .map_or(0, |m| m.len());
    }
    if request.session.as_ref().is_some_and(|s| s.phone_is_silent()) {
        summary.info.push(
            tr!(
                "Your phone did not answer. Open WhatsApp on it and export again, or get the files from it.",
                "Tu teléfono no respondió. Abre WhatsApp ahí y exporta otra vez, o trae los archivos desde él."
            )
            .to_string(),
        );
    }
    if summary.older > 0 {
        summary.info.insert(0, trf!("{} older messages added.", "{} mensajes viejos agregados.", summary.older));
    }
    send(JobEvent::Finished(summary));
}

async fn fetch_older(request: &JobRequest, send: &(impl Fn(JobEvent) + Clone)) -> Summary {
    let mut summary = Summary::default();
    let Some(session) = request.session.as_ref().filter(|_| request.backfill > 0) else {
        return summary;
    };
    for (index, chat) in request.chats.iter().enumerate() {
        send(JobEvent::Chat { index, name: title(chat) });
        send(JobEvent::Step(tr!("Asking your phone for older messages", "Pidiendo mensajes viejos a tu teléfono").to_string()));
        let mut received = 0;
        let result = session
            .fetch_older_history(&chat.jid, request.backfill, BATCH_SIZE, |_, added, _| {
                received += added;
                send(JobEvent::Step(trf!("Older messages received: {received}", "Mensajes viejos recibidos: {received}")));
            })
            .await;
        match result {
            Ok(backfill) => {
                summary.older += backfill.added;
                match backfill.end {
                    BackfillEnd::NoAnswer => {
                        // The end of the job says it. It would not answer for the next chats either
                        break;
                    }
                    BackfillEnd::NoOlderMessages if request.is_single() => {
                        summary.info.push(tr!("Your phone has no older messages to send.", "Tu teléfono no tiene mensajes más viejos.").to_string());
                    }
                    BackfillEnd::LimitReached if request.is_single() => {
                        summary.info.push(tr!("Your phone may have more older messages.", "Tu teléfono quizá tiene más mensajes viejos.").to_string());
                    }
                    _ => {}
                }
            }
            Err(e) => summary.notes.push(request.note(chat, format!("{e:#}"))),
        }
    }
    if let Some(e) = session.save_error() {
        summary.notes.push(trf!("Some messages could not be saved: {e}", "Algunos mensajes no se pudieron guardar: {e}"));
    }
    summary
}

async fn export(
    request: &JobRequest,
    send: &(impl Fn(JobEvent) + Clone + Send + Sync + 'static),
    summary: &mut Summary,
) {
    let absolute = |p: PathBuf| std::path::absolute(&p).unwrap_or(p);
    summary.path = absolute(request.config.out_dir.clone());
    for (index, chat) in request.chats.iter().enumerate() {
        send(JobEvent::Chat { index, name: title(chat) });
        send(JobEvent::Step(tr!("Preparing", "Preparando").to_string()));
        let options = ExportOptions {
            include_media: request.include_media,
            include_html: true,
            include_markdown: true,
            known_errors: request.known_errors.clone(),
            ..ExportOptions::default()
        };
        let (on_media, on_transcript) = (send.clone(), send.clone());
        let result = run_chat_export(
            chat,
            &request.store,
            &request.config,
            request.session.as_ref(),
            &options,
            {
                let session = request.session.clone();
                move |done, total| {
                    let label = if session.as_ref().is_some_and(|s| s.phone_is_silent()) {
                        tr!(
                            "Your phone is not answering: open WhatsApp on it",
                            "Tu teléfono no responde: abre WhatsApp ahí"
                        )
                    } else {
                        tr!("Downloading files that are not here yet", "Descargando los archivos que faltan")
                    };
                    on_media(JobEvent::Progress { label, done, total });
                }
            },
            {
                let worker = Arc::clone(&request.config.transcribe.worker);
                move |done, total, _| {
                    let label = match worker.device() {
                        None => tr!("Getting ready to transcribe", "Preparando la transcripción"),
                        Some(device) if device.graphics_card => {
                            tr!("Transcribing with your graphics card", "Transcribiendo con tu tarjeta gráfica")
                        }
                        Some(_) => tr!("Transcribing with the processor", "Transcribiendo con el procesador"),
                    };
                    on_transcript(JobEvent::Progress { label, done, total });
                }
            },
        )
        .await;

        match result {
            Ok(out) => {
                summary.chats += 1;
                summary.media_errors.extend(out.media_errors);
                summary.messages += out.meta.message_count;
                summary.media += out.meta.media_count;
                summary.transcripts += out.meta.transcript_count;
                if request.is_single() && let Some(page) = out.html_path {
                    summary.path = absolute(page);
                }
                let failed = |failures: &Failures, what: &str| -> Vec<String> {
                    let text = |(count, reason): &(usize, String)| {
                        request.note(chat, format!("{count} {what}: {reason}"))
                    };
                    failures.0.iter().map(text).collect()
                };
                summary.notes.extend(failed(&out.media_failures, tr!("file(s) not downloaded", "archivo(s) sin descargar")));
                summary.notes.extend(failed(&out.transcript_failures, tr!("transcription(s) failed", "transcripción(es) con error")));
            }
            Err(e) => summary.notes.push(request.note(chat, trf!("not exported: {e:#}", "no se exportó: {e:#}"))),
        }
    }
}
