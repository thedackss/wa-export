//! The full-screen app that opens when `wa-export` runs without a command.

mod app;
mod job;
mod log;
mod ui;

use std::io::Write;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use anyhow::Result;
use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event as TerminalEvent, KeyEventKind};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;

use crate::config::AppConfig;
use crate::lang::{self, tr};
use crate::phone::{self, PLATFORM_SETTING, PhoneApp, PhoneEvent};
use crate::recover::MissingFiles;
use crate::store::WaStore;
use crate::update;
use crate::whatsapp::{SessionEvent, WhatsAppSession};
use app::{Action, App};
use job::{JobEvent, JobRequest};
use log::Log;

pub enum Event {
    Terminal(TerminalEvent),
    Session(SessionEvent),
    Connected(Arc<WhatsAppSession>),
    ConnectFailed(String),
    /// First sync after connecting ended, with the error if data could not be saved.
    Synced(Option<String>),
    NewVersion(String),
    /// The number tells apart events of a cancelled job that were still queued.
    Job(u64, JobEvent),
}

pub async fn run(config: AppConfig, store: WaStore, offline: bool) -> Result<()> {
    let mut app = App::new(&config, store.list_chats()?, offline);
    let (tx, rx) = unbounded_channel();

    let mut terminal = ratatui::init();
    // Reading keys blocks, so it gets a thread of its own; it ends with the process
    let keys = tx.clone();
    std::thread::spawn(move || {
        while let Ok(event) = event::read() {
            if keys.send(Event::Terminal(event)).is_err() {
                break;
            }
        }
    });

    let data_dir = config.store_db_path.parent().map(PathBuf::from).unwrap_or_default();
    let log = Log::open(&data_dir);
    let mut runner = Runner { log, config, store, tx, connection: None, session: None, job: None, job_id: 0 };
    app.phone_app = runner.phone_app();
    app.can_open = has_desktop();
    if !offline {
        runner.connect();
        let (tx, store) = (runner.tx.clone(), runner.store.clone());
        tokio::spawn(async move {
            if let Some(version) = update::newer_version(&store, chrono::Utc::now().timestamp()).await {
                let _ = tx.send(Event::NewVersion(version));
            }
        });
    }
    let result = runner.event_loop(&mut terminal, &mut app, rx).await;
    ratatui::restore();
    runner.shutdown().await;
    result
}

fn has_desktop() -> bool {
    cfg!(any(windows, target_os = "macos"))
        || ["DISPLAY", "WAYLAND_DISPLAY"].iter().any(|key| std::env::var_os(key).is_some())
}

struct Runner {
    log: Log,
    config: AppConfig,
    store: WaStore,
    tx: UnboundedSender<Event>,
    connection: Option<JoinHandle<()>>,
    session: Option<Arc<WhatsAppSession>>,
    job: Option<JoinHandle<()>>,
    job_id: u64,
}

impl Runner {
    async fn event_loop(
        &mut self,
        terminal: &mut DefaultTerminal,
        app: &mut App,
        mut rx: UnboundedReceiver<Event>,
    ) -> Result<()> {
        let mut tick = tokio::time::interval(Duration::from_millis(120));
        loop {
            terminal.draw(|frame| ui::draw(frame, app))?;
            tokio::select! {
                _ = tick.tick() => app.on_tick(),
                Some(event) = rx.recv() => {
                    let mut next = Some(event);
                    // Handle everything that is waiting before drawing again
                    while let Some(event) = next {
                        if self.handle(app, event).await? {
                            return Ok(());
                        }
                        next = rx.try_recv().ok();
                    }
                }
            }
        }
    }

    /// Returns true when the user asked to quit.
    async fn handle(&mut self, app: &mut App, event: Event) -> Result<bool> {
        if !matches!(event, Event::Job(id, _) if id != self.job_id) {
            self.log.event(&event);
        }
        match event {
            Event::Terminal(TerminalEvent::Key(key)) if key.kind != KeyEventKind::Release => {
                let action = app.on_key(key);
                return self.perform(app, action).await;
            }
            Event::Terminal(_) => {}
            Event::Session(event) => {
                if matches!(event, SessionEvent::HistoryProgress(..)) {
                    app.set_chats(self.store.list_chats()?);
                }
                app.on_session(event);
            }
            Event::Connected(session) => {
                app.phone_app = self.phone_app();
                self.session = Some(session);
                app.on_connected();
            }
            Event::ConnectFailed(error) => app.on_connect_failed(error),
            Event::Synced(error) => {
                app.set_chats(self.store.list_chats()?);
                app.on_synced(error);
            }
            Event::NewVersion(version) => app.new_version = Some(version),
            Event::Job(id, event) if id == self.job_id => {
                if matches!(event, JobEvent::Finished(_)) {
                    app.set_chats(self.store.list_chats()?);
                }
                // Linked before the platform was saved: learn it from the folder that had files
                if let JobEvent::Phone(PhoneEvent::Finished { business: Some(business), .. }) = &event
                    && app.phone.recovered > 0
                    && self.phone_app().business.is_none()
                {
                    let platform = if *business { "smba" } else { "android" };
                    self.store.set_setting(PLATFORM_SETTING, platform)?;
                }
                let action = app.on_job(event);
                return self.perform(app, action).await;
            }
            Event::Job(..) => {}
        }
        Ok(false)
    }

    /// Returns true when the user asked to quit.
    async fn perform(&mut self, app: &mut App, action: Option<Action>) -> Result<bool> {
        match action {
            Some(Action::Quit) => return Ok(true),
            Some(Action::Connect) => {
                app.on_connecting();
                self.disconnect().await;
                self.connect();
            }
            Some(Action::LinkAgain) => {
                app.on_connecting();
                self.disconnect().await;
                crate::remove_session(&self.config)?;
                self.connect();
            }
            Some(Action::Start { install_tool }) => self.start_job(app, install_tool),
            Some(Action::Cancel) => self.stop_job(),
            Some(Action::SaveLanguage(code)) => self.store.set_setting(lang::SETTING, code)?,
            Some(Action::ReceiveFromPhone) => self.receive_from_phone(app)?,
            Some(Action::SearchFolder(folder)) => self.search_folder(app, folder)?,
            Some(Action::Copy(text)) => {
                let mut out = std::io::stdout();
                let _ = write!(out, "{}", update::copy_sequence(text)).and_then(|()| out.flush());
            }
            Some(Action::StopUpdateChecks) => update::turn_off(&self.store)?,
            Some(Action::Open(path)) => {
                if open::that_detached(path).is_err() {
                    let text = tr!(
                        "It could not be opened from here. Its path is in the box.",
                        "No se pudo abrir desde aquí. La ruta está en el cuadro."
                    );
                    app.notice = Some(text.to_string());
                }
            }
            None => {}
        }
        Ok(false)
    }

    fn phone_app(&self) -> PhoneApp {
        PhoneApp::from_platform(self.store.setting(PLATFORM_SETTING).ok().flatten().as_deref())
    }

    fn connect(&mut self) {
        let (path, store, tx) =
            (self.config.session_db_path.clone(), self.store.clone(), self.tx.clone());
        self.connection = Some(tokio::spawn(async move {
            let report_tx = tx.clone();
            let report = Arc::new(move |event| {
                let _ = report_tx.send(Event::Session(event));
            });
            match WhatsAppSession::connect(&path, store, report).await {
                Ok(session) => {
                    let session = Arc::new(session);
                    let _ = tx.send(Event::Connected(Arc::clone(&session)));
                    let wait_secs = if session.shown_qr() { 45 } else { 15 };
                    session.wait_for_sync(wait_secs, true).await;
                    let _ = tx.send(Event::Synced(session.save_error()));
                }
                Err(e) => {
                    let _ = tx.send(Event::ConnectFailed(format!("{e:#}")));
                }
            }
        }));
    }

    fn start_job(&mut self, app: &mut App, install_tool: bool) {
        self.stop_job();
        let request = JobRequest {
            chats: app.target.clone(),
            backfill: app.choices.backfill_batches(),
            include_media: app.choices.media,
            config: app.choices.apply_to(&self.config),
            install_tool,
            so_far: app.so_far.take(),
            known_errors: app.known_errors.clone(),
            session: self.session.clone(),
            store: self.store.clone(),
        };
        let (tx, id) = (self.tx.clone(), self.job_id);
        self.job = Some(tokio::spawn(job::run(request, move |event| {
            let _ = tx.send(Event::Job(id, event));
        })));
    }

    fn receive_from_phone(&mut self, app: &mut App) -> Result<()> {
        self.stop_job();
        let missing = MissingFiles::of_chats(&self.store, &self.config.out_dir, &app.target, &app.summary.media_errors)?;
        app.on_receiving(missing.len());
        let (tx, id) = (self.tx.clone(), self.job_id);
        let send = move |event| {
            let _ = tx.send(Event::Job(id, JobEvent::Phone(event)));
        };
        self.job = Some(tokio::spawn(phone::serve(
            missing,
            self.config.out_dir.clone(),
            self.phone_app(),
            app.phone.address,
            send,
        )));
        Ok(())
    }

    fn search_folder(&mut self, app: &App, folder: PathBuf) -> Result<()> {
        self.stop_job();
        let mut missing = MissingFiles::of_chats(&self.store, &self.config.out_dir, &app.target, &app.summary.media_errors)?;
        let (tx, id) = (self.tx.clone(), self.job_id);
        self.job = Some(tokio::task::spawn_blocking(move || {
            let found = missing.find_in_folder(&folder).map_err(|e| format!("{e:#}"));
            let _ = tx.send(Event::Job(id, JobEvent::FolderSearched(found)));
        }));
        Ok(())
    }

    fn stop_job(&mut self) {
        self.job_id += 1;
        if let Some(job) = self.job.take() {
            job.abort();
        }
    }

    async fn disconnect(&mut self) {
        self.stop_job();
        if let Some(connection) = self.connection.take() {
            connection.abort();
            let _ = connection.await;
        }
        if let Some(session) = self.session.take()
            && let Ok(session) = Arc::try_unwrap(session)
        {
            let _ = tokio::time::timeout(Duration::from_secs(5), session.shutdown()).await;
        }
    }

    async fn shutdown(mut self) {
        if let Some(job) = self.job.take() {
            job.abort();
            let _ = job.await;
        }
        self.disconnect().await;
    }
}
