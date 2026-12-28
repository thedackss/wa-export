//! What the app shows and how keys change it. No terminal or network access here.

use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use super::job::{JobEvent, Summary};
use crate::config::{AppConfig, TranscribeMode};
use crate::lang::{self, Lang, tr, trf};
use crate::phone::{PhoneApp, PhoneEvent, addresses};
use crate::recover::typed_path;
use crate::setup::Missing;
use crate::store::fold_for_search;
use crate::types::ChatSummary;
use crate::update;
use crate::whatsapp::{LOGGED_OUT, SessionEvent, render_terminal_qr};

/// After this long, exporting saved chats is allowed even if WhatsApp has not connected.
const CONNECT_PATIENCE: Duration = Duration::from_secs(15);
const PAGE: usize = 10;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Screen {
    Link,
    Chats,
    Options,
    ConfirmTool,
    Running,
    Done,
    /// Receiving missing files from the phone.
    Phone,
    /// Typing the folder to search for missing files.
    Folder,
    /// How to install the new version.
    Update,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Connection {
    Offline,
    Connecting,
    /// Connected and receiving messages; how many so far.
    Syncing(usize),
    Online,
    Failed(String),
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Quit,
    Connect,
    LinkAgain,
    Start { install_tool: bool },
    Cancel,
    /// The language changed and has to be remembered.
    SaveLanguage(&'static str),
    ReceiveFromPhone,
    SearchFolder(PathBuf),
    /// With the program that the system uses for it.
    Open(PathBuf),
    Copy(&'static str),
    StopUpdateChecks,
}

pub const UPDATE_BUTTONS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum DoneButton {
    Open,
    Phone,
    Folder,
    Back,
}

/// Without any sign of the phone for this long, it may be off. Reading a folder with
/// thousands of files can also keep the page quiet for a while.
const PHONE_PATIENCE: Duration = Duration::from_secs(60);

#[derive(Default)]
pub struct PhoneState {
    /// Which address of this computer is shown, and how many there are.
    pub address: usize,
    pub addresses: usize,
    pub url: String,
    pub qr: Option<String>,
    pub opened: bool,
    pub checking: Option<(usize, usize)>,
    pub sending: Option<(usize, usize)>,
    pub recovered: usize,
    pub total: usize,
    /// Files the phone looked at, once it went through them.
    pub checked: Option<usize>,
    pub error: Option<String>,
    pub last_heard: Option<Instant>,
}

impl PhoneState {
    /// It opened the page and disappeared before finishing.
    pub fn is_lost(&self) -> bool {
        self.checked.is_none()
            && self.error.is_none()
            && self.last_heard.is_some_and(|last| last.elapsed() >= PHONE_PATIENCE)
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Row {
    Older,
    Media,
    Transcribe,
    Quality,
    Language,
}

/// In English, in Spanish, and how many batches to ask for.
pub const OLDER: [(&str, &str, usize); 4] = [
    ("No", "No", 0),
    ("Up to 250", "Hasta 250", 5),
    ("Up to 1,000", "Hasta 1,000", 20),
    // Stops by itself when the phone has no more
    ("Everything", "Todos", 100_000),
];

#[derive(Debug, Clone)]
pub struct Choices {
    pub older: usize,
    pub media: bool,
    pub engine: usize,
    pub engines: Vec<TranscribeMode>,
    pub model: usize,
    pub models: Vec<String>,
    pub language: usize,
    pub languages: Vec<Option<String>>,
}

impl Choices {
    fn new(config: &AppConfig) -> Self {
        let cfg = &config.transcribe;
        let mut engines = vec![TranscribeMode::Off, TranscribeMode::Local];
        if cfg.url.is_some() {
            engines.push(TranscribeMode::Api);
        }
        let mut models: Vec<String> = ["base", "small", "medium"].map(String::from).into();
        if !models.contains(&cfg.local_model) {
            models.push(cfg.local_model.clone());
        }
        let mut languages = vec![None, Some("es".to_string()), Some("en".to_string())];
        if !languages.contains(&cfg.language) {
            languages.push(cfg.language.clone());
        }
        Self {
            older: 0,
            media: true,
            engine: 0,
            engines,
            model: models.iter().position(|m| *m == cfg.local_model).unwrap_or(0),
            models,
            language: languages.iter().position(|l| *l == cfg.language).unwrap_or(0),
            languages,
        }
    }

    pub fn engine(&self) -> TranscribeMode {
        // Without files there is nothing to transcribe
        if self.media { self.engines[self.engine] } else { TranscribeMode::Off }
    }

    pub fn model(&self) -> &str {
        &self.models[self.model]
    }

    pub fn backfill_batches(&self) -> usize {
        OLDER[self.older].2
    }

    pub fn rows(&self) -> Vec<Row> {
        let mut rows = vec![Row::Older, Row::Media];
        if self.media {
            rows.push(Row::Transcribe);
        }
        match self.engine() {
            TranscribeMode::Local => rows.extend([Row::Quality, Row::Language]),
            TranscribeMode::Api => rows.push(Row::Language),
            _ => {}
        }
        rows
    }

    fn change(&mut self, row: Row, forward: bool) {
        let step = |value: usize, len: usize| {
            if forward { (value + 1) % len } else { (value + len - 1) % len }
        };
        match row {
            Row::Older => self.older = step(self.older, OLDER.len()),
            Row::Media => self.media = !self.media,
            Row::Transcribe => self.engine = step(self.engine, self.engines.len()),
            Row::Quality => self.model = step(self.model, self.models.len()),
            Row::Language => self.language = step(self.language, self.languages.len()),
        }
    }

    pub fn apply_to(&self, config: &AppConfig) -> AppConfig {
        let mut config = config.clone();
        config.transcribe.mode = self.engine();
        config.transcribe.local_model = self.model().to_string();
        config.transcribe.language = self.languages[self.language].clone();
        config
    }
}

#[derive(Default)]
pub struct Progress {
    pub chat_index: usize,
    pub chat_name: String,
    pub step: String,
    pub count: Option<(usize, usize)>,
    /// What `count` counts, when it is not files.
    pub unit: &'static str,
    /// Where a download comes from.
    pub source: Option<String>,
    /// When this step began and how far it was then.
    began: Option<(Instant, usize)>,
}

impl Progress {
    fn advance(&mut self, step: &str, done: usize, total: usize) {
        if self.step != step || self.began.is_none() {
            self.began = Some((Instant::now(), done));
        }
        self.step = step.to_string();
        self.count = Some((done, total));
    }

    /// Only once there is enough to tell.
    pub fn time_left(&self) -> Option<Duration> {
        let ((since, first), (done, total)) = (self.began?, self.count?);
        let (elapsed, advanced) = (since.elapsed(), done.checked_sub(first)?);
        (elapsed > Duration::from_secs(8) && advanced > 0 && done < total)
            .then(|| elapsed.mul_f64((total - done) as f64 / advanced as f64))
    }
}

pub struct App {
    pub screen: Screen,
    pub connection: Connection,
    connecting_since: Instant,
    pub qr: Option<String>,
    pub link_error: Option<String>,
    chats: Vec<ChatSummary>,
    pub search: String,
    /// Position in `visible()`; one past the end is the "export all" button.
    pub selected: usize,
    pub choices: Choices,
    /// Position in the options; one past the last row is the start button.
    pub row: usize,
    /// Whether "Download" is the chosen button, as opposed to "Not now".
    pub accept_tool: bool,
    pub missing: Missing,
    /// Results of the job that stopped to ask about the download.
    pub so_far: Option<Summary>,
    /// Why files could not be downloaded, to not try again right after recovering others.
    pub known_errors: HashMap<String, String>,
    pub done_button: usize,
    /// Whether this computer has a desktop to open files in. Not through SSH, for example.
    pub can_open: bool,
    pub phone: PhoneState,
    pub phone_app: PhoneApp,
    pub folder: String,
    pub searching: bool,
    /// Chats the options and the running job are about.
    pub target: Vec<ChatSummary>,
    pub progress: Progress,
    pub summary: Summary,
    pub notice: Option<String>,
    pub new_version: Option<String>,
    pub update_button: usize,
    pub server: Option<String>,
    pub ticks: usize,
}

impl App {
    pub fn new(config: &AppConfig, chats: Vec<ChatSummary>, offline: bool) -> Self {
        let mut app = Self {
            screen: Screen::Chats,
            connection: if offline { Connection::Offline } else { Connection::Connecting },
            connecting_since: Instant::now(),
            qr: None,
            link_error: None,
            chats: Vec::new(),
            search: String::new(),
            selected: 0,
            choices: Choices::new(config),
            row: 0,
            accept_tool: true,
            missing: Missing::Tool { gpu: false, model: true },
            so_far: None,
            known_errors: HashMap::new(),
            done_button: 0,
            can_open: false,
            phone: PhoneState::default(),
            phone_app: PhoneApp::default(),
            folder: String::new(),
            searching: false,
            target: Vec::new(),
            progress: Progress::default(),
            summary: Summary::default(),
            notice: None,
            new_version: None,
            update_button: 0,
            server: config.transcribe.url.as_deref().map(host_of),
            ticks: 0,
        };
        app.set_chats(chats);
        app
    }

    /// Replaces the list and keeps the same chat selected, even if it moved.
    pub fn set_chats(&mut self, mut chats: Vec<ChatSummary>) {
        chats.retain(ChatSummary::is_listed_on_phone);
        // Active chats first; both halves stay ordered by date
        chats.sort_by_key(|c| c.archived);
        let was_empty = self.chats.is_empty();
        let on_button = self.selected >= self.visible().len();
        let current = self.visible().get(self.selected).map(|c| c.jid.clone());
        self.chats = chats;
        let len = self.visible().len();
        self.selected = match current {
            Some(jid) => self
                .visible()
                .iter()
                .position(|c| c.jid == jid)
                .unwrap_or(self.selected.min(len)),
            None if on_button && !was_empty => len,
            None => 0,
        };
    }

    pub fn total_chats(&self) -> usize {
        self.chats.len()
    }

    pub fn visible(&self) -> Vec<&ChatSummary> {
        let query = fold_for_search(self.search.trim());
        let digits: String = query.chars().filter(char::is_ascii_digit).collect();
        let is_number = !digits.is_empty()
            && query.chars().all(|c| c.is_ascii_digit() || " +-()".contains(c));
        self.chats
            .iter()
            .filter(|c| {
                let name = fold_for_search(&c.display_name);
                query.split_whitespace().all(|word| name.contains(word))
                    || (is_number
                        && c.phone_number.as_deref().is_some_and(|p| p.contains(&digits)))
            })
            .collect()
    }

    pub fn is_connected(&self) -> bool {
        matches!(self.connection, Connection::Syncing(_) | Connection::Online)
    }

    pub fn on_tick(&mut self) {
        self.ticks = self.ticks.wrapping_add(1);
    }

    pub fn on_connecting(&mut self) {
        self.connection = Connection::Connecting;
        self.connecting_since = Instant::now();
        self.qr = None;
        self.link_error = None;
    }

    pub fn on_session(&mut self, event: SessionEvent) {
        match event {
            SessionEvent::QrCode(code) => {
                self.qr = Some(code);
                self.link_error = None;
                self.screen = Screen::Link;
            }
            SessionEvent::PairingFailed(error) => {
                self.link_error = Some(trf!("Linking failed: {error}", "No se pudo vincular: {error}"));
            }
            SessionEvent::HistoryProgress(now, _) => {
                if let Connection::Syncing(count) = &mut self.connection {
                    *count = now.messages;
                }
            }
        }
    }

    pub fn on_connected(&mut self) {
        self.connection = Connection::Syncing(0);
        self.qr = None;
        self.link_error = None;
        if self.screen == Screen::Link {
            self.screen = Screen::Chats;
        }
    }

    pub fn on_synced(&mut self, save_error: Option<String>) {
        self.connection = match save_error {
            None => Connection::Online,
            Some(e) => Connection::Failed(trf!("messages could not be saved: {e}", "no se pudieron guardar los mensajes: {e}")),
        };
    }

    pub fn on_connect_failed(&mut self, error: String) {
        let needs_link = error == LOGGED_OUT || self.qr.is_some();
        self.qr = None;
        if needs_link {
            self.screen = Screen::Link;
        }
        self.link_error = Some(if error == LOGGED_OUT {
            tr!("This computer is no longer linked to WhatsApp.", "Esta computadora ya no está vinculada a WhatsApp.").to_string()
        } else {
            error.clone()
        });
        self.connection = Connection::Failed(error);
    }

    pub fn on_job(&mut self, event: JobEvent) -> Option<Action> {
        match event {
            JobEvent::NeedsTool { missing, so_far } => {
                self.accept_tool = true;
                self.missing = missing;
                self.so_far = Some(so_far);
                self.screen = Screen::ConfirmTool;
            }
            JobEvent::ToolFailed(error) => {
                self.notice = Some(error);
                self.screen = Screen::Options;
            }
            JobEvent::Chat { index, name } => {
                self.progress =
                    Progress { chat_index: index, chat_name: name, ..Progress::default() };
            }
            JobEvent::Log(_) => {}
            JobEvent::Step(step) => {
                self.progress = Progress {
                    chat_index: self.progress.chat_index,
                    chat_name: std::mem::take(&mut self.progress.chat_name),
                    step,
                    ..Progress::default()
                };
            }
            JobEvent::Progress { label, done, total } => {
                self.progress.unit = "";
                self.progress.source = None;
                self.progress.advance(label, done, total);
            }
            JobEvent::Download(download) => {
                self.progress.unit = " MB";
                self.progress.source = Some(download.source);
                let (done, total) = (download.done_mb as usize, download.total_mb as usize);
                self.progress.advance(&download.label, done, total);
            }
            JobEvent::Finished(summary) => {
                self.summary = summary;
                // Something that does no harm when Enter is pressed by accident
                let buttons = self.done_buttons();
                self.done_button = if buttons[0] == DoneButton::Open { 0 } else { buttons.len() - 1 };
                self.screen = Screen::Done;
            }
            JobEvent::Phone(event) => self.on_phone(event),
            JobEvent::FolderSearched(result) => {
                self.searching = false;
                match result {
                    Ok(0) => self.notice = Some(tr!("None of the missing files are there.", "Ahí no está ninguno de los archivos faltantes.").to_string()),
                    Ok(count) => return self.export_again(count, tr!("your folder", "tu carpeta")),
                    Err(e) => self.notice = Some(e),
                }
            }
        }
        None
    }

    fn on_phone(&mut self, event: PhoneEvent) {
        let phone = &mut self.phone;
        if !matches!(event, PhoneEvent::Ready { .. }) {
            phone.last_heard = Some(Instant::now());
        }
        match event {
            PhoneEvent::Ready { url } => {
                phone.qr = render_terminal_qr(&url).ok();
                phone.url = url;
            }
            PhoneEvent::Opened => {
                phone.opened = true;
                // Opened again: whatever it was doing starts over
                (phone.checking, phone.sending, phone.checked) = (None, None, None);
            }
            // Only for the log
            PhoneEvent::Here | PhoneEvent::Back | PhoneEvent::Picked { .. } | PhoneEvent::Group { .. } => {}
            PhoneEvent::Checking { done, total } => {
                phone.checked = None;
                phone.sending = None;
                phone.checking = Some((done, total));
            }
            PhoneEvent::Sending { done, total } => {
                phone.checked = None;
                phone.sending = Some((done, total));
            }
            PhoneEvent::Recovered(count) => phone.recovered = count,
            PhoneEvent::Finished { checked, .. } => {
                (phone.checking, phone.sending) = (None, None);
                phone.checked = Some(checked);
            }
            PhoneEvent::Failed(error) => phone.error = Some(error),
        }
    }

    pub fn on_receiving(&mut self, total: usize) {
        let address = self.phone.address;
        self.phone =
            PhoneState { total, address, addresses: addresses().len(), ..PhoneState::default() };
        self.screen = Screen::Phone;
    }

    pub fn done_buttons(&self) -> Vec<DoneButton> {
        let mut buttons = Vec::new();
        if self.can_open && self.summary.chats > 0 {
            buttons.push(DoneButton::Open);
        }
        if self.summary.missing > 0 {
            // iPhones do not let anyone open the folder of WhatsApp
            if self.phone_app.iphone != Some(true) {
                buttons.push(DoneButton::Phone);
            }
            buttons.push(DoneButton::Folder);
        }
        buttons.push(DoneButton::Back);
        buttons
    }

    /// Exports the same chats again to include files that were just recovered.
    fn export_again(&mut self, recovered: usize, from: &str) -> Option<Action> {
        self.known_errors = std::mem::take(&mut self.summary.media_errors);
        let info = vec![match recovered {
            1 => trf!("1 file recovered from {from}.", "1 archivo recuperado de {from}."),
            n => trf!("{n} files recovered from {from}.", "{n} archivos recuperados de {from}."),
        }];
        self.so_far = Some(Summary { info, ..Summary::default() });
        self.progress = Progress::default();
        self.screen = Screen::Running;
        Some(Action::Start { install_tool: false })
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Option<Action> {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        if ctrl && key.code == KeyCode::Char('c') {
            return Some(Action::Quit);
        }
        self.notice = None;
        match self.screen {
            Screen::Link => self.on_link_key(key.code),
            Screen::Chats => self.on_chats_key(key.code, ctrl),
            Screen::Options => self.on_options_key(key.code),
            Screen::ConfirmTool => match key.code {
                KeyCode::Left | KeyCode::Right | KeyCode::Tab | KeyCode::BackTab => {
                    self.accept_tool = !self.accept_tool;
                    None
                }
                KeyCode::Enter if self.accept_tool => self.start(true),
                KeyCode::Enter | KeyCode::Esc => self.show(Screen::Options),
                _ => None,
            },
            Screen::Running => (key.code == KeyCode::Esc).then(|| {
                self.screen = Screen::Chats;
                self.notice = Some(tr!("Cancelled. Files already downloaded are kept.", "Cancelado. Lo que ya se descargó se conserva.").to_string());
                Action::Cancel
            }),
            Screen::Done => self.on_done_key(key.code),
            Screen::Phone => match key.code {
                // Another network of this computer, while no phone is using this one
                KeyCode::Right | KeyCode::Left
                    if !self.phone.opened && self.phone.addresses > 1 =>
                {
                    let count = self.phone.addresses;
                    let step = if key.code == KeyCode::Right { 1 } else { count - 1 };
                    self.phone.address = (self.phone.address + step) % count;
                    Some(Action::ReceiveFromPhone)
                }
                KeyCode::Enter | KeyCode::Esc if self.phone.recovered > 0 => {
                    self.export_again(self.phone.recovered, tr!("your phone", "tu teléfono"))
                }
                KeyCode::Enter | KeyCode::Esc => {
                    self.screen = Screen::Done;
                    Some(Action::Cancel)
                }
                _ => None,
            },
            Screen::Folder => self.on_folder_key(key.code, ctrl),
            Screen::Update => self.on_update_key(key.code),
        }
    }

    fn show(&mut self, screen: Screen) -> Option<Action> {
        self.screen = screen;
        None
    }

    fn on_update_key(&mut self, key: KeyCode) -> Option<Action> {
        match (key, self.update_button) {
            (KeyCode::Left | KeyCode::BackTab, at) => {
                self.update_button = (at + UPDATE_BUTTONS - 1) % UPDATE_BUTTONS;
                None
            }
            (KeyCode::Right | KeyCode::Tab, at) => {
                self.update_button = (at + 1) % UPDATE_BUTTONS;
                None
            }
            (KeyCode::Enter, 0) => {
                self.notice = Some(tr!("Copied. If it does not paste, copy it from the box.", "Copiado. Si no se pega, cópialo del cuadro.").to_string());
                Some(Action::Copy(update::COMMAND))
            }
            (KeyCode::Enter, 1) => {
                self.new_version = None;
                self.screen = Screen::Chats;
                self.notice = Some(tr!("It will not look for new versions again.", "Ya no buscará versiones nuevas.").to_string());
                Some(Action::StopUpdateChecks)
            }
            (KeyCode::Enter | KeyCode::Esc, _) => self.show(Screen::Chats),
            _ => None,
        }
    }

    fn on_done_key(&mut self, key: KeyCode) -> Option<Action> {
        let buttons = self.done_buttons();
        match key {
            KeyCode::Left | KeyCode::BackTab => {
                self.done_button = (self.done_button + buttons.len() - 1) % buttons.len();
                None
            }
            KeyCode::Right | KeyCode::Tab => {
                self.done_button = (self.done_button + 1) % buttons.len();
                None
            }
            KeyCode::Esc => self.show(Screen::Chats),
            KeyCode::Enter => match buttons[self.done_button] {
                DoneButton::Open => Some(Action::Open(self.summary.path.clone())),
                DoneButton::Phone => Some(Action::ReceiveFromPhone),
                DoneButton::Folder => self.show(Screen::Folder),
                DoneButton::Back => self.show(Screen::Chats),
            },
            _ => None,
        }
    }

    fn on_folder_key(&mut self, key: KeyCode, ctrl: bool) -> Option<Action> {
        match key {
            KeyCode::Esc => {
                self.searching = false;
                self.screen = Screen::Done;
                return Some(Action::Cancel);
            }
            _ if self.searching => {}
            KeyCode::Enter if !self.folder.trim().is_empty() => {
                self.searching = true;
                return Some(Action::SearchFolder(typed_path(&self.folder)));
            }
            KeyCode::Char('u') if ctrl => self.folder.clear(),
            KeyCode::Char(c) if !ctrl => self.folder.push(c),
            KeyCode::Backspace => {
                self.folder.pop();
            }
            _ => {}
        }
        None
    }

    fn on_link_key(&mut self, key: KeyCode) -> Option<Action> {
        match (key, &self.connection) {
            (KeyCode::Enter, Connection::Failed(e)) if e == LOGGED_OUT => Some(Action::LinkAgain),
            (KeyCode::Enter, Connection::Failed(_)) => Some(Action::Connect),
            // Saved chats can still be exported without a link
            (KeyCode::Esc, _) if !self.chats.is_empty() => self.show(Screen::Chats),
            (KeyCode::Esc, _) => Some(Action::Quit),
            _ => None,
        }
    }

    fn on_chats_key(&mut self, key: KeyCode, ctrl: bool) -> Option<Action> {
        let len = self.visible().len();
        // The button takes one more position, when there is something to export
        let positions = if len == 0 { 1 } else { len + 1 };
        match key {
            KeyCode::Up => self.selected = (self.selected + positions - 1) % positions,
            KeyCode::Down => self.selected = (self.selected + 1) % positions,
            KeyCode::PageUp => self.selected = self.selected.saturating_sub(PAGE),
            KeyCode::PageDown => self.selected = (self.selected + PAGE).min(positions - 1),
            KeyCode::Home => self.selected = 0,
            KeyCode::End => self.selected = positions - 1,
            KeyCode::Enter if len > 0 => {
                self.target = match self.visible().get(self.selected) {
                    Some(chat) => vec![(*chat).clone()],
                    None => self.visible().into_iter().cloned().collect(),
                };
                self.row = 0;
                self.screen = Screen::Options;
            }
            KeyCode::Char('r') if ctrl => {
                if matches!(self.connection, Connection::Failed(_) | Connection::Online) {
                    if self.connection == Connection::Failed(LOGGED_OUT.to_string()) {
                        self.screen = Screen::Link;
                        return None;
                    }
                    return Some(Action::Connect);
                }
            }
            KeyCode::Char('u') if ctrl && self.new_version.is_some() => {
                self.update_button = 0;
                self.screen = Screen::Update;
            }
            KeyCode::Char('l') if ctrl => {
                let other = if lang::lang() == Lang::En { Lang::Es } else { Lang::En };
                lang::set(other);
                return Some(Action::SaveLanguage(other.code()));
            }
            KeyCode::Char(c) if !ctrl => {
                self.search.push(c);
                self.selected = 0;
            }
            KeyCode::Backspace => {
                self.search.pop();
                self.selected = 0;
            }
            KeyCode::Esc if self.search.is_empty() => return Some(Action::Quit),
            KeyCode::Esc => {
                self.search.clear();
                self.selected = 0;
            }
            _ => {}
        }
        None
    }

    fn on_options_key(&mut self, key: KeyCode) -> Option<Action> {
        let rows = self.choices.rows();
        let positions = rows.len() + 1;
        let row = rows.get(self.row).copied();
        match (key, row) {
            (KeyCode::Up | KeyCode::BackTab, _) => self.row = (self.row + positions - 1) % positions,
            (KeyCode::Down | KeyCode::Tab, _) => self.row = (self.row + 1) % positions,
            (KeyCode::Left, Some(row)) => self.choices.change(row, false),
            (KeyCode::Right | KeyCode::Char(' '), Some(row)) => self.choices.change(row, true),
            // From an option, Enter goes to the button instead of starting right away
            (KeyCode::Enter, Some(_)) => self.row = rows.len(),
            (KeyCode::Esc, _) => self.screen = Screen::Chats,
            (KeyCode::Enter, None) => {
                if self.connection == Connection::Connecting
                    && self.connecting_since.elapsed() < CONNECT_PATIENCE
                {
                    self.notice = Some(tr!("Still connecting to WhatsApp, try in a moment.", "Todavía se está conectando a WhatsApp, intenta en un momento.").to_string());
                    return None;
                }
                return self.start(false);
            }
            _ => {}
        }
        None
    }

    fn start(&mut self, install_tool: bool) -> Option<Action> {
        if !install_tool {
            self.so_far = None;
            self.known_errors.clear();
        }
        self.progress = Progress::default();
        self.screen = Screen::Running;
        Some(Action::Start { install_tool })
    }
}

fn host_of(url: &str) -> String {
    reqwest::Url::parse(url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_else(|| url.to_string())
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::config::{ConfigOverrides, load_config};
    use crate::whatsapp::SyncCounters;

    pub fn chat(name: &str, phone: &str, archived: bool) -> ChatSummary {
        ChatSummary {
            jid: format!("{phone}@s.whatsapp.net"),
            display_name: name.to_string(),
            phone_number: Some(format!("+{phone}")),
            is_group: false,
            message_count: 3,
            media_count: 1,
            last_message_ts: 1700000000,
            archived,
            has_conversation: true,
        }
    }

    pub fn app(offline: bool) -> App {
        let mut config = load_config(ConfigOverrides::default());
        config.transcribe.url = None;
        config.transcribe.language = None;
        config.transcribe.local_model = "small".to_string();
        let chats = vec![
            chat("Archivada", "5211111111111", true),
            chat("Ángel Muñoz", "5212222222222", false),
            chat("Beatriz", "5213333333333", false),
        ];
        App::new(&config, chats, offline)
    }

    pub fn press(app: &mut App, code: KeyCode) -> Option<Action> {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            assert_eq!(press(app, KeyCode::Char(c)), None);
        }
    }

    fn names(app: &App) -> Vec<String> {
        app.visible().iter().map(|c| c.display_name.clone()).collect()
    }

    #[test]
    fn arrows_reach_every_chat_and_the_export_all_button() {
        let mut app = app(true);
        assert_eq!(names(&app), ["Ángel Muñoz", "Beatriz", "Archivada"]);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Options);
        assert_eq!(app.target.len(), 1);
        assert_eq!(app.target[0].display_name, "Beatriz");

        press(&mut app, KeyCode::Esc);
        press(&mut app, KeyCode::Home);
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.target.len(), 3);
    }

    #[test]
    fn search_matches_words_and_numbers() {
        let mut app = app(true);
        type_text(&mut app, "munoz angel");
        assert_eq!(names(&app), ["Ángel Muñoz"]);
        assert_eq!(press(&mut app, KeyCode::Esc), None);
        type_text(&mut app, "+52 1333");
        assert_eq!(names(&app), ["Beatriz"]);
        press(&mut app, KeyCode::Esc);
        type_text(&mut app, "zzz");
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.screen, Screen::Chats, "nothing to export");
        press(&mut app, KeyCode::Esc);
        assert_eq!(press(&mut app, KeyCode::Esc), Some(Action::Quit));
    }

    #[test]
    fn the_same_chat_stays_selected_when_the_list_changes() {
        let mut app = app(true);
        press(&mut app, KeyCode::Down);
        let mut chats: Vec<_> = app.visible().into_iter().cloned().collect();
        chats.insert(0, chat("Nueva", "5214444444444", false));
        app.set_chats(chats);
        assert_eq!(app.visible()[app.selected].display_name, "Beatriz");
    }

    #[test]
    fn transcription_rows_follow_the_choices() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        assert_eq!(app.choices.rows(), [Row::Older, Row::Media, Row::Transcribe]);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.choices.engine(), TranscribeMode::Local);
        assert_eq!(app.choices.rows().len(), 5);
        // Without files there is nothing to transcribe
        press(&mut app, KeyCode::Up);
        press(&mut app, KeyCode::Right);
        assert_eq!(app.choices.engine(), TranscribeMode::Off);
        assert_eq!(app.choices.rows(), [Row::Older, Row::Media]);
    }

    fn needs_model() -> JobEvent {
        let so_far = Summary { older: 7, ..Summary::default() };
        JobEvent::NeedsTool { missing: Missing::Model, so_far }
    }

    #[test]
    fn missing_tool_is_confirmed_before_downloading() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        assert_eq!(press(&mut app, KeyCode::Enter), None, "moves to the button");
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::Start { install_tool: false }));
        app.on_job(needs_model());
        assert_eq!(app.screen, Screen::ConfirmTool);
        press(&mut app, KeyCode::Right);
        assert_eq!(press(&mut app, KeyCode::Enter), None, "not now");
        assert_eq!(app.screen, Screen::Options);
        app.on_job(needs_model());
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::Start { install_tool: true }));
        assert_eq!(app.so_far.as_ref().map(|s| s.older), Some(7), "older messages are not lost");
        app.on_job(JobEvent::ToolFailed("no network".to_string()));
        assert_eq!(app.screen, Screen::Options);
        assert_eq!(app.notice.as_deref(), Some("no network"));
    }

    #[test]
    fn export_waits_for_the_connection_but_not_forever() {
        let mut app = app(false);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Up);
        assert_eq!(press(&mut app, KeyCode::Enter), None);
        assert!(app.notice.is_some());
        app.connecting_since = Instant::now().checked_sub(CONNECT_PATIENCE).unwrap();
        assert!(press(&mut app, KeyCode::Enter).is_some());
        assert_eq!(press(&mut app, KeyCode::Enter), None, "a second Enter must not cancel");
        assert_eq!(press(&mut app, KeyCode::Esc), Some(Action::Cancel));
        assert_eq!(app.screen, Screen::Chats);
    }

    #[test]
    fn linking_shows_the_code_and_recovers_from_problems() {
        let mut app = app(false);
        app.on_session(SessionEvent::QrCode("QR".to_string()));
        assert_eq!(app.screen, Screen::Link);
        app.on_connect_failed("codes expired".to_string());
        assert_eq!(app.screen, Screen::Link);
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::Connect));

        app.on_connecting();
        app.on_session(SessionEvent::QrCode("QR".to_string()));
        app.on_connected();
        assert_eq!(app.screen, Screen::Chats);
        let now = SyncCounters { messages: 40, ..SyncCounters::default() };
        app.on_session(SessionEvent::HistoryProgress(now, None));
        assert_eq!(app.connection, Connection::Syncing(40));
        app.on_synced(None);
        assert!(app.is_connected());

        // Unlinked from the phone: only then is the saved link discarded
        app.on_connect_failed(LOGGED_OUT.to_string());
        assert_eq!(app.screen, Screen::Link);
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::LinkAgain));
    }

    #[test]
    fn a_new_version_can_be_seen_and_ignored() {
        let mut app = app(true);
        let ctrl_u = KeyEvent::new(KeyCode::Char('u'), KeyModifiers::CONTROL);
        app.on_key(ctrl_u);
        assert!(app.screen == Screen::Chats && app.search.is_empty(), "there is none");
        app.new_version = Some("9.0.0".to_string());
        app.on_key(ctrl_u);
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::Copy(update::COMMAND)));
        assert_eq!(app.screen, Screen::Update);
        press(&mut app, KeyCode::Right);
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::StopUpdateChecks));
        assert!(app.screen == Screen::Chats && app.new_version.is_none());
    }

    #[test]
    fn the_language_can_be_changed() {
        let mut app = app(true);
        let ctrl_l = KeyEvent::new(KeyCode::Char('l'), KeyModifiers::CONTROL);
        assert_eq!(app.on_key(ctrl_l), Some(Action::SaveLanguage("es")));
        assert_eq!(lang::lang(), Lang::Es);
        assert_eq!(app.on_key(ctrl_l), Some(Action::SaveLanguage("en")));
        assert!(app.search.is_empty(), "it is not typed in the search");
    }

    #[test]
    fn losing_the_network_keeps_saved_chats_usable() {
        let mut app = app(false);
        app.on_connect_failed("no network".to_string());
        assert_eq!(app.screen, Screen::Chats);
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Enter);
        assert!(press(&mut app, KeyCode::Enter).is_some());
    }

    #[test]
    fn recovered_files_are_exported_without_asking_for_the_rest_again() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        let errors = HashMap::from([("m1".to_string(), "expired".to_string())]);
        let summary = Summary { missing: 2, media_errors: errors.clone(), ..Summary::default() };
        app.on_job(JobEvent::Finished(summary));
        assert_eq!(app.done_buttons()[app.done_button], DoneButton::Back, "nothing by accident");
        press(&mut app, KeyCode::Right);
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::ReceiveFromPhone));

        app.phone_app = PhoneApp::from_platform(Some("smbi"));
        assert_eq!(app.done_buttons(), [DoneButton::Folder, DoneButton::Back]);
        app.on_receiving(2);
        assert_eq!(press(&mut app, KeyCode::Esc), Some(Action::Cancel));
        assert_eq!(app.screen, Screen::Done);
        app.on_receiving(2);
        app.phone.addresses = 3;
        assert_eq!(press(&mut app, KeyCode::Left), Some(Action::ReceiveFromPhone));
        assert_eq!(app.phone.address, 2);
        app.on_job(JobEvent::Phone(PhoneEvent::Opened));
        assert_eq!(press(&mut app, KeyCode::Right), None, "a phone is using it");
        app.on_job(JobEvent::Phone(PhoneEvent::Recovered(1)));
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::Start { install_tool: false }));
        assert_eq!(app.known_errors, errors);
        assert_eq!(app.so_far.as_ref().unwrap().info, ["1 file recovered from your phone."]);

        // A new export tries everything again
        app.screen = Screen::Options;
        app.row = app.choices.rows().len();
        press(&mut app, KeyCode::Enter);
        assert!(app.known_errors.is_empty() && app.so_far.is_none());
    }

    #[test]
    fn the_export_can_be_opened_where_there_is_a_desktop() {
        let mut app = app(true);
        app.can_open = true;
        let finish = |app: &mut App, chats| {
            let path = PathBuf::from("/exports/ana/index.html");
            app.on_job(JobEvent::Finished(Summary { chats, path, missing: 1, ..Summary::default() }));
        };
        finish(&mut app, 0);
        assert!(!app.done_buttons().contains(&DoneButton::Open), "there is nothing to open");
        finish(&mut app, 1);
        let open = Some(Action::Open(PathBuf::from("/exports/ana/index.html")));
        assert_eq!(press(&mut app, KeyCode::Enter), open);
        assert_eq!(app.screen, Screen::Done, "the other buttons are still there");
        press(&mut app, KeyCode::Right);
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Action::ReceiveFromPhone));
    }

    #[test]
    fn notices_when_the_phone_disappears() {
        let mut app = app(true);
        app.on_receiving(5);
        app.on_job(JobEvent::Phone(PhoneEvent::Ready { url: "http://192.168.0.10/a".to_string() }));
        assert!(!app.phone.is_lost(), "nobody opened the page yet");
        let long_ago = Instant::now().checked_sub(PHONE_PATIENCE).unwrap();
        app.on_job(JobEvent::Phone(PhoneEvent::Opened));
        app.on_job(JobEvent::Phone(PhoneEvent::Checking { done: 900, total: 13000 }));
        assert!(!app.phone.is_lost());
        app.phone.last_heard = Some(long_ago);
        assert!(app.phone.is_lost());
        app.on_job(JobEvent::Phone(PhoneEvent::Here));
        assert!(!app.phone.is_lost() && app.phone.checking.is_some());

        // The page was opened again after the phone was off
        app.phone.last_heard = Some(long_ago);
        app.on_job(JobEvent::Phone(PhoneEvent::Opened));
        assert!(!app.phone.is_lost() && app.phone.checking.is_none());

        app.on_job(JobEvent::Phone(PhoneEvent::Finished { checked: 9, business: None }));
        app.phone.last_heard = Some(long_ago);
        assert!(!app.phone.is_lost(), "it can be turned off when it is done");
    }

    #[test]
    fn folder_search_takes_a_typed_path() {
        let mut app = app(true);
        app.summary.missing = 1;
        app.screen = Screen::Folder;
        assert_eq!(press(&mut app, KeyCode::Enter), None, "nothing typed yet");
        type_text(&mut app, "/a b/Media");
        let search = Some(Action::SearchFolder(PathBuf::from("/a b/Media")));
        assert_eq!(press(&mut app, KeyCode::Enter), search);
        assert_eq!(app.on_job(JobEvent::FolderSearched(Ok(0))), None);
        assert!(app.notice.is_some() && app.screen == Screen::Folder);
        assert!(app.on_job(JobEvent::FolderSearched(Ok(3))).is_some());
        assert_eq!(app.screen, Screen::Running);
    }
}
