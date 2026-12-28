//! Draws the app.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Clear, Gauge, Padding, Paragraph, Row as TableRow, Table, TableState, Wrap};

use super::app::{App, Connection, DoneButton, OLDER, Row, Screen};
use super::job::INDENT;
use crate::config::TranscribeMode;
use crate::format_short_date;
use crate::lang::{lang, Lang, reason, tr, trf};
use crate::update;
use crate::setup::{Missing, downloads};
use crate::types::ChatSummary;

const ACCENT: Color = Color::Green;
const POPUP_WIDTH: u16 = 100;
const SPINNER: [&str; 4] = ["|", "/", "-", "\\"];

fn dim(text: impl Into<String>) -> Span<'static> {
    Span::raw(text.into()).dark_gray()
}

fn selected_style() -> Style {
    Style::new().bg(ACCENT).fg(Color::Black).add_modifier(Modifier::BOLD)
}

fn spinner(app: &App) -> &'static str {
    SPINNER[app.ticks / 2 % SPINNER.len()]
}

fn plural(count: usize, one: &str, many: &str) -> String {
    format!("{count} {}", if count == 1 { one } else { many })
}

pub fn draw(frame: &mut Frame, app: &App) {
    let [header, body, footer] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(0), Constraint::Length(2)])
            .areas(frame.area());
    draw_header(frame, app, header);
    match app.screen {
        Screen::Link => draw_link(frame, app, body),
        Screen::Phone => draw_phone(frame, app, body),
        _ => draw_chats(frame, app, body),
    }
    match app.screen {
        Screen::Options => draw_options(frame, app, body),
        Screen::ConfirmTool => draw_confirm_tool(frame, app, body),
        Screen::Running => draw_running(frame, app, body),
        Screen::Done => draw_done(frame, app, body),
        Screen::Folder => draw_folder(frame, app, body),
        Screen::Update => draw_update(frame, app, body),
        Screen::Link | Screen::Chats | Screen::Phone => {}
    }
    draw_footer(frame, app, footer);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let status = match &app.connection {
        Connection::Offline => dim(tr!("Offline", "Sin conexión")),
        Connection::Connecting if app.qr.is_some() => dim(tr!("Not linked", "Sin vincular")),
        Connection::Connecting => Span::raw(trf!("{} Connecting", "{} Conectando", spinner(app))).yellow(),
        Connection::Syncing(0) => Span::raw(trf!("{} Connected, syncing", "{} Conectado, sincronizando", spinner(app))).yellow(),
        Connection::Syncing(n) => {
            Span::raw(trf!("{} Receiving messages: {n}", "{} Recibiendo mensajes: {n}", spinner(app))).yellow()
        }
        Connection::Online => Span::raw(tr!("Connected", "Conectado")).fg(ACCENT),
        Connection::Failed(_) => Span::raw(tr!("Not connected", "Sin conexión con WhatsApp")).red(),
    };
    // A letter that looks like the zar logo: the emoji has a different width in each terminal
    let title = Line::from(vec![
        Span::raw(" wa-export").bold().fg(ACCENT),
        dim(tr!("  by ", "  por ")),
        Span::raw("\u{3df} ").yellow(),
        dim("zar.software"),
    ]);
    frame.render_widget(title, area);
    frame.render_widget(Line::from(vec![status, Span::raw(" ")]).right_aligned(), area);
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let [message, keys] =
        Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(area);
    let failure = match (&app.connection, app.screen) {
        (Connection::Failed(e), Screen::Chats | Screen::Options) => Some(e.clone()),
        _ => None,
    };
    let notice = app.notice.clone().filter(|_| app.screen != Screen::Options);
    if let Some(text) = notice.or(failure) {
        frame.render_widget(Line::from(format!(" {}", reason(&text))).yellow(), message);
    } else if let Some(version) = app.new_version.as_ref().filter(|_| app.screen == Screen::Chats) {
        let line = vec![
            Span::raw(trf!(" Version {version} is available.  ", " Ya hay una versión {version}.  ")).fg(ACCENT),
            Span::raw("Ctrl+U").bold(),
            dim(tr!(" how to update", " cómo actualizar")),
        ];
        frame.render_widget(Line::from(line), message);
    }

    let failed = matches!(app.connection, Connection::Failed(_));
    let hints: Vec<(&str, &str)> = match app.screen {
        Screen::Link => {
            let mut hints = if failed { vec![("Enter", tr!("get a new code", "pedir otro código"))] } else { vec![] };
            hints.push(("Esc", if app.total_chats() > 0 { tr!("back", "volver") } else { tr!("quit", "salir") }));
            hints
        }
        Screen::Chats => {
            let mut hints = vec![(tr!("Up/Down", "Flechas"), tr!("move", "mover")), ("Enter", tr!("export", "exportar")), (tr!("Type", "Escribe"), tr!("search", "buscar"))];
            if failed {
                hints.push(("Ctrl+R", tr!("reconnect", "reconectar")));
            } else if app.connection == Connection::Online {
                hints.push(("Ctrl+R", tr!("sync", "sincronizar")));
            }
            hints.push(("Esc", if app.search.is_empty() { tr!("quit", "salir") } else { tr!("clear", "borrar") }));
            // The name of the other language, in that language
            hints.push(("Ctrl+L", if lang() == Lang::En { "Espa\u{f1}ol" } else { "Engl\u{69}sh" }));
            hints
        }
        Screen::Options => vec![
            (tr!("Up/Down", "Flechas"), tr!("move", "mover")),
            (tr!("Left/Right", "Izq/Der"), tr!("change", "cambiar")),
            ("Enter", if app.row < app.choices.rows().len() { tr!("next", "seguir") } else { tr!("start export", "empezar") }),
            ("Esc", tr!("back", "volver")),
        ],
        Screen::Update | Screen::ConfirmTool => vec![(tr!("Left/Right", "Izq/Der"), tr!("choose", "elegir")), ("Enter", tr!("accept", "aceptar")), ("Esc", tr!("back", "volver"))],
        Screen::Running => vec![("Esc", tr!("cancel", "cancelar"))],
        Screen::Done if app.done_buttons().len() > 1 => {
            vec![(tr!("Left/Right", "Izq/Der"), tr!("choose", "elegir")), ("Enter", tr!("accept", "aceptar")), ("Esc", tr!("back to chats", "volver a los chats"))]
        }
        Screen::Done => vec![("Enter", tr!("back to chats", "volver a los chats")), ("Ctrl+C", tr!("quit", "salir"))],
        Screen::Phone if app.phone.recovered > 0 => vec![("Enter", tr!("finish the export", "terminar la exportación"))],
        Screen::Phone if app.phone.addresses > 1 && !app.phone.opened => {
            vec![(tr!("Left/Right", "Izq/Der"), tr!("other address", "otra dirección")), ("Esc", tr!("back", "volver"))]
        }
        Screen::Phone => vec![("Esc", tr!("back", "volver"))],
        Screen::Folder => vec![("Enter", tr!("search", "buscar")), ("Ctrl+U", tr!("clear", "borrar")), ("Esc", tr!("back", "volver"))],
    };
    // Closer together when they would not fit
    let letters: usize = hints.iter().map(|(k, w)| k.chars().count() + w.chars().count() + 1).sum();
    let gap = if letters + hints.len() * 3 < area.width as usize { "   " } else { "  " };
    let mut spans = vec![Span::raw(" ")];
    let mut used = 1;
    for (key, what) in hints {
        // Whole or not at all: the most useful ones come first
        used += key.chars().count() + 1 + what.chars().count();
        if used > area.width as usize {
            break;
        }
        used += gap.len();
        spans.extend([Span::raw(key).bold(), dim(format!(" {what}{gap}"))]);
    }
    frame.render_widget(Line::from(spans), keys);
}

fn draw_link(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines = Vec::new();
    if let Some(error) = &app.link_error {
        lines.extend([Line::from(reason(error)).yellow(), Line::default()]);
    }
    let Some(code) = &app.qr else {
        lines.push(match app.connection {
            Connection::Failed(_) => Line::from(button(tr!("Get a new QR code", "Pedir otro código QR"), true)),
            _ => Line::from(trf!("{} Getting a QR code", "{} Pidiendo un código QR", spinner(app))),
        });
        frame.render_widget(Paragraph::new(lines).centered().wrap(Wrap { trim: true }), area);
        return;
    };

    // Said before linking, which is when it matters
    lines.push(Line::from(dim(
        tr!("Not affiliated with WhatsApp, whose terms do not allow unofficial apps.", "Sin relación con WhatsApp, cuyos términos no permiten apps no oficiales."),
    )));
    lines.push(Line::from(tr!("On your phone: WhatsApp > Linked devices > Link a device", "En tu teléfono: WhatsApp > Dispositivos vinculados > Vincular dispositivo")));
    draw_code(frame, area, lines, code);
}

/// Draws `lines` and a QR code under them, or how big the window has to be for it.
fn draw_code(frame: &mut Frame, area: Rect, mut lines: Vec<Line>, code: &str) {
    let text_height = lines.len() as u16;
    let qr = Text::raw(code);
    let (width, height) = (qr.width() as u16, qr.height() as u16);
    if area.width < width || area.height < height + text_height {
        lines.extend([
            Line::default(),
            Line::from(tr!("The QR code does not fit: make this window bigger or the text smaller.", "El código QR no cabe: agranda esta ventana o achica el texto.")).yellow(),
            Line::from(dim(trf!("It needs {width} x {}, and this window is {} x {}.", "Necesita {width} x {}, y esta ventana mide {} x {}.",
                height + text_height + 4,
                frame.area().width,
                frame.area().height
            ))),
        ]);
        frame.render_widget(Paragraph::new(lines).centered().wrap(Wrap { trim: true }), area);
        return;
    }
    let [text, code_area] =
        Layout::vertical([Constraint::Length(text_height), Constraint::Min(0)]).areas(area);
    frame.render_widget(Paragraph::new(lines).centered(), text);
    // Fixed black and white: theme colors can make the code unreadable for the phone
    let style = Style::new().fg(Color::Indexed(231)).bg(Color::Indexed(16));
    let x = code_area.x + (code_area.width - width) / 2;
    frame.render_widget(Paragraph::new(qr).style(style), Rect::new(x, code_area.y, width, height));
}

fn draw_phone(frame: &mut Frame, app: &App, area: Rect) {
    let phone = &app.phone;
    if let Some(code) = phone.qr.as_deref().filter(|_| !phone.opened && phone.error.is_none()) {
        let lines = vec![
            Line::from(tr!("Scan this with your phone's camera (Android only)", "Escanéalo con la cámara de tu teléfono (solo Android)")).bold(),
            Line::from(tr!("It has to be in the same network as this computer, and better plugged in.", "Conéctalo a la misma red que esta computadora, y de preferencia a su cargador.")),
            if phone.addresses > 1 {
                let which = trf!("Address {} of {}", "Dirección {} de {}", phone.address + 1, phone.addresses);
                Line::from(vec![
                    Span::raw(trf!("{which}. If it does not open, press ", "{which}. Si no abre, presiona ")),
                    Span::raw(tr!("Right", "Derecha")).bold(),
                    Span::raw(tr!(" to try another.", " para probar otra.")),
                ])
            } else {
                Line::default()
            },
            Line::from(dim(phone.url.clone())),
            Line::default(),
        ];
        return draw_code(frame, area, lines, code);
    }

    let recovered = trf!("{} of {} files recovered", "{} de {} archivos recuperados", phone.recovered, phone.total);
    // The same code again: the phone may have been turned off, and the link still works
    if let Some(code) = phone.qr.as_deref().filter(|_| phone.is_lost()) {
        let lines = vec![
            Line::from(tr!("No news from your phone for over a minute", "Sin noticias de tu teléfono desde hace más de un minuto")).bold().yellow(),
            Line::from(tr!("If it is still reading the folder, wait. If it turned off, scan this again.", "Si sigue leyendo la carpeta, espera. Si se apagó, vuelve a escanear esto.")),
            if phone.recovered > 0 { Line::from(recovered) } else { Line::default() },
            Line::from(dim(phone.url.clone())),
            Line::default(),
        ];
        return draw_code(frame, area, lines, code);
    }
    let (title, text, button) = if let Some(error) = &phone.error {
        (tr!("Cannot receive files", "No se pueden recibir archivos"), vec![Line::from(reason(error)).yellow()], tr!("Back", "Volver"))
    } else if let Some(checked) = phone.checked {
        let checked = Line::from(trf!("Your phone checked {}.", "Tu teléfono revisó {}.", plural(checked, tr!("file", "archivo"), tr!("files", "archivos"))));
        if phone.recovered > 0 {
            let more = Line::from(dim(tr!("You can still choose another folder on your phone.", "Todavía puedes elegir otra carpeta en tu teléfono.")));
            (tr!("Your phone is done", "Tu teléfono terminó"), vec![Line::from(recovered).bold(), checked, more], tr!("Finish the export", "Terminar la exportación"))
        } else {
            let hint = tr!("It may no longer have them. You can try another folder on your phone.", "Quizá ya no los tiene. Puedes probar otra carpeta en tu teléfono.");
            (tr!("No missing files there", "Ahí no hay archivos faltantes"), vec![checked, Line::from(hint)], tr!("Back", "Volver"))
        }
    } else if let Some((done, total)) = phone.sending {
        let sending = trf!("{} Receiving {done} of {total}", "{} Recibiendo {done} de {total}", spinner(app));
        (tr!("Receiving files", "Recibiendo archivos"), vec![Line::from(sending), Line::from(recovered)], tr!("Esc: stop", "Esc: detener"))
    } else if let Some((done, total)) = phone.checking {
        let checking = trf!("{} Your phone checked {done} of {total} files", "{} Tu teléfono revisó {done} de {total} archivos", spinner(app));
        (tr!("Looking for the missing files", "Buscando los archivos faltantes"), vec![Line::from(checking), Line::from(recovered)], tr!("Esc: stop", "Esc: detener"))
    } else if phone.opened {
        let waiting = trf!("{} Follow the steps on your phone", "{} Sigue los pasos en tu teléfono", spinner(app));
        let title = tr!("Your phone is connected", "Tu teléfono está conectado");
        if phone.recovered > 0 {
            (title, vec![Line::from(waiting), Line::from(recovered)], tr!("Finish the export", "Terminar la exportación"))
        } else {
            (title, vec![Line::from(waiting)], tr!("Esc: back", "Esc: volver"))
        }
    } else {
        (tr!("Get missing files from your phone", "Traer archivos faltantes de tu teléfono"), vec![Line::from(tr!("Preparing", "Preparando"))], tr!("Esc: back", "Esc: volver"))
    };
    let focused = !button.starts_with("Esc");
    let inner = popup(frame, area, title.to_string(), 4, &[(button, focused)]);
    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), inner);
}

fn draw_folder(frame: &mut Frame, app: &App, area: Rect) {
    let status = if app.searching {
        Line::from(trf!("{} Searching", "{} Buscando", spinner(app)))
    } else {
        Line::from(dim(tr!("For example, a copy of the WhatsApp/Media folder of your phone.", "Por ejemplo, una copia de la carpeta WhatsApp/Media de tu teléfono.")))
    };
    let lines = vec![
        Line::from(tr!("Folder on this computer. It is only read, file names do not matter.", "Carpeta en esta computadora. Solo se lee, y no importan los nombres.")),
        Line::default(),
        Line::from(vec![Span::raw("> ").fg(ACCENT), Span::raw(format!("{}_", app.folder)).bold()]),
        Line::default(),
        status,
    ];
    let button = if app.searching { (tr!("Esc: stop", "Esc: detener"), false) } else { (tr!("Search", "Buscar"), true) };
    let inner = popup(frame, area, tr!("Look for missing files in a folder", "Buscar archivos faltantes en una carpeta").to_string(), 5, &[button]);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: true }), inner);
}

fn chat_cells(chat: &ChatSummary) -> [String; 5] {
    [
        format_short_date(chat.last_message_ts),
        format!("{:>8}", chat.message_count),
        format!("{:>5}", chat.media_count),
        chat.phone_label().to_string(),
        chat.name_label(),
    ]
}

fn draw_chats(frame: &mut Frame, app: &App, area: Rect) {
    let [search, list, button_area] =
        Layout::vertical([Constraint::Length(2), Constraint::Min(0), Constraint::Length(2)])
            .horizontal_margin(1)
            .areas(area);

    let visible = app.visible();
    frame.render_widget(
        if app.search.is_empty() {
            Line::from(vec![Span::raw(tr!("Search: ", "Buscar: ")).bold(), dim(tr!("type a name or number", "escribe un nombre o número"))])
        } else {
            Line::from(vec![Span::raw(tr!("Search: ", "Buscar: ")).bold(), Span::raw(format!("{}_", app.search))])
        },
        search,
    );

    if visible.is_empty() {
        let text = if app.total_chats() > 0 {
            tr!("No chat matches.", "Ningún chat coincide.")
        } else if app.connection == Connection::Offline {
            tr!("No saved chats. Run without --offline to link your WhatsApp.", "No hay chats guardados. Ábrela sin --offline para vincular tu WhatsApp.")
        } else {
            tr!("No chats yet. They appear here as WhatsApp sends them.", "Todavía no hay chats. Aparecen aquí conforme WhatsApp los envía.")
        };
        frame.render_widget(Line::from(dim(text)), list);
        return;
    }

    let mut rows = Vec::new();
    let mut table = TableState::default();
    let archived = visible.iter().filter(|c| c.archived).count();
    for (i, chat) in visible.iter().enumerate() {
        if chat.archived && (i == 0 || !visible[i - 1].archived) {
            if i > 0 {
                rows.push(TableRow::default());
            }
            let title = trf!("ARCHIVED ({archived})", "ARCHIVADOS ({archived})");
            rows.push(TableRow::new([String::new(), String::new(), String::new(), title]).dark_gray());
        }
        if i == app.selected {
            table.select(Some(rows.len()));
        }
        rows.push(TableRow::new(chat_cells(chat)));
    }
    let widths = [
        Constraint::Length(12),
        Constraint::Length(8),
        Constraint::Length(5),
        Constraint::Length(16),
        Constraint::Min(10),
    ];
    let header = TableRow::new([tr!("LAST MESSAGE", "ÚLTIMO MSJ"), tr!("MESSAGES", "MENSAJES"), tr!("FILES", "ARCH."), tr!("PHONE", "TELÉFONO"), tr!("NAME", "NOMBRE")]).dark_gray();
    // The table scrolls just enough to show the selection; the button is below all chats
    if app.selected >= visible.len() {
        *table.offset_mut() = rows.len().saturating_sub(list.height.saturating_sub(1) as usize);
    }
    frame.render_stateful_widget(
        Table::new(rows, widths)
            .header(header)
            .column_spacing(2)
            .row_highlight_style(selected_style()),
        list,
        &mut table,
    );

    let label = match (visible.len(), app.search.is_empty()) {
        (1, _) => tr!("Export this chat", "Exportar este chat").to_string(),
        (n, true) => trf!("Export all {n} chats", "Exportar los {n} chats"),
        (n, false) => trf!("Export these {n} chats", "Exportar estos {n} chats"),
    };
    let [_, line] = Layout::vertical([Constraint::Length(1), Constraint::Length(1)]).areas(button_area);
    frame.render_widget(Line::from(button(&label, app.selected >= visible.len())), line);
}

fn button(label: &str, focused: bool) -> Span<'static> {
    let style = if focused { selected_style() } else { Style::new().fg(ACCENT) };
    Span::styled(format!("[ {label} ]"), style)
}

/// Clears a centered box, draws its buttons (label, focused) at the bottom and returns
/// the area left for the content.
fn popup(
    frame: &mut Frame,
    area: Rect,
    title: String,
    content_height: u16,
    buttons: &[(&str, bool)],
) -> Rect {
    // Let the box stand out from what is behind it
    frame.buffer_mut().set_style(area, Style::new().fg(Color::DarkGray).bg(Color::Reset));
    let width = area.width.min(POPUP_WIDTH);
    let height = (content_height + 6).min(area.height);
    let rect = Rect::new(
        area.x + (area.width - width) / 2,
        area.y + (area.height - height) / 2,
        width,
        height,
    );
    let block = Block::bordered()
        .border_style(Style::new().fg(ACCENT))
        .title(Line::from(format!(" {title} ")).bold())
        .padding(Padding::new(2, 2, 1, 1));
    let inner = block.inner(rect);
    frame.render_widget(Clear, rect);
    frame.buffer_mut().set_style(rect, Style::reset());
    frame.render_widget(block, rect);
    let [content, _, bottom] = Layout::vertical([
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    // Closer together when the box is narrow
    let labels: usize = buttons.iter().map(|(label, _)| label.chars().count() + 4).sum();
    let room = (bottom.width as usize).saturating_sub(labels) / buttons.len().max(1);
    let gap = " ".repeat(room.clamp(1, 5));
    let mut spans = Vec::new();
    for (i, (label, focused)) in buttons.iter().enumerate() {
        if i > 0 {
            spans.push(Span::raw(gap.clone()));
        }
        spans.push(button(label, *focused));
    }
    frame.render_widget(Line::from(spans).centered(), bottom);
    content
}

fn older_label(choice: usize) -> &'static str {
    let (en, es, _) = OLDER[choice];
    match lang() {
        Lang::En => en,
        Lang::Es => es,
    }
}

fn quality_name(model: &str) -> &str {
    match model {
        "base" => tr!("Fast", "Rápida"),
        "small" => tr!("Balanced", "Equilibrada"),
        "medium" => tr!("Best", "La mejor"),
        other => other,
    }
}

fn target_title(app: &App) -> String {
    match app.target.as_slice() {
        [chat] if !chat.has_name() => chat.phone_label().to_string(),
        [chat] => chat.name_label(),
        chats => format!("{} chats", chats.len()),
    }
}

fn draw_options(frame: &mut Frame, app: &App, area: Rect) {
    let choices = &app.choices;
    let mut lines = Vec::new();
    for (i, row) in choices.rows().into_iter().enumerate() {
        let (label, value) = match row {
            Row::Older => (tr!("Fetch older messages", "Pedir mensajes viejos"), older_label(choices.older).to_string()),
            Row::Media => (tr!("Photos, audio and files", "Fotos, audios y archivos"), if choices.media { tr!("Yes", "Sí") } else { "No" }.into()),
            Row::Transcribe => (
                tr!("Turn audio into text", "Pasar audios a texto"),
                match choices.engine() {
                    TranscribeMode::Local => tr!("On this computer", "En esta computadora").to_string(),
                    TranscribeMode::Api => {
                        trf!("Server: {}", "Servidor: {}", app.server.as_deref().unwrap_or(tr!("unknown", "desconocido")))
                    }
                    _ => "No".to_string(),
                },
            ),
            Row::Quality => (
                tr!("Quality", "Calidad"),
                match (quality_name(choices.model()), choices.model()) {
                    (name, model) if name == model => model.to_string(),
                    (name, model) => format!("{name} ({model})"),
                },
            ),
            Row::Language => (
                tr!("Audio language", "Idioma de los audios"),
                match choices.languages[choices.language].as_deref() {
                    None => tr!("Detect", "Detectar").to_string(),
                    Some("es") => tr!("Spanish", "Español").to_string(),
                    Some("en") => tr!("English", "Inglés").to_string(),
                    Some(other) => other.to_string(),
                },
            ),
        };
        let current = i == app.row;
        let value = format!(" < {value} > ");
        lines.push(Line::from(vec![
            Span::raw(if current { "> " } else { "  " }).fg(ACCENT),
            Span::raw(format!("{label:<26}")),
            if current { Span::styled(value, selected_style()) } else { Span::raw(value) },
        ]));
    }
    lines.push(Line::default());
    let rows = choices.rows();
    let hint = match rows.get(app.row) {
        _ if !app.is_connected() => {
            tr!("Not connected: only messages and files already saved will be exported.", "Sin conexión: solo se exporta lo que ya está guardado.")
        }
        None => tr!("Press Enter to start.", "Presiona Enter para empezar."),
        Some(row) => match row {
        Row::Older => tr!("Asks your phone. Keep WhatsApp open on it. New messages are always included.", "Se los pide a tu teléfono: deja WhatsApp abierto ahí. Los nuevos siempre se incluyen."),
        Row::Media => tr!("Files you already downloaded are not downloaded again.", "Los archivos que ya descargaste no se descargan otra vez."),
        Row::Transcribe if choices.engine() == TranscribeMode::Api => tr!("The audio is sent to that server.", "Los audios se envían a ese servidor."),
        Row::Transcribe => tr!("Voice notes, audio and videos. On this computer, nothing is sent out.", "Notas de voz, audios y videos. En esta computadora, nada sale de ella."),
        Row::Quality => tr!("Better quality takes longer and needs a bigger download the first time.", "Con mejor calidad tarda más, y la primera descarga es más grande."),
        Row::Language => tr!("Choosing the language gives better results than detecting it.", "Elegir el idioma da mejor resultado que detectarlo."),
        },
    };
    // Problems go here, where the person is looking
    lines.push(match &app.notice {
        Some(notice) => Line::from(reason(notice)).yellow(),
        None => Line::from(dim(hint)),
    });
    let title = trf!("Export {}", "Exportar {}", target_title(app));
    let on_button = app.row >= rows.len();
    // A long problem takes several lines
    let width = area.width.min(POPUP_WIDTH).saturating_sub(6).max(1) as usize;
    let height = lines.iter().map(|l| l.width().div_ceil(width).max(1)).sum::<usize>() as u16;
    let inner = popup(frame, area, title, height, &[(tr!("Start export", "Empezar"), on_button)]);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_update(frame: &mut Frame, app: &App, area: Rect) {
    let version = app.new_version.as_deref().unwrap_or_default();
    let title = trf!("Update to version {version}", "Actualizar a la versión {version}");
    let terminal = if cfg!(windows) { "PowerShell" } else { tr!("a terminal", "una terminal") };
    let lines = vec![
        Line::from(trf!("You have version {}.", "Tienes la versión {}.", env!("CARGO_PKG_VERSION"))),
        Line::default(),
        Line::from(trf!("Close this app and run this in {terminal}:", "Cierra esta app y usa esto en {terminal}:")),
        Line::from(update::COMMAND).fg(ACCENT),
        Line::default(),
        Line::from(tr!("Your chats and your session stay as they are.", "Tus chats y tu sesión se quedan como están.")),
    ];
    let labels = [
        tr!("Copy the command", "Copiar el comando"),
        tr!("Stop looking for updates", "Ya no avisar"),
        tr!("Back", "Volver"),
    ];
    let buttons: Vec<_> =
        labels.into_iter().enumerate().map(|(i, label)| (label, i == app.update_button)).collect();
    let inner = popup(frame, area, title, lines.len() as u16, &buttons);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_confirm_tool(frame: &mut Frame, app: &App, area: Rect) {
    let model = app.choices.model();
    let quality = quality_name(model);
    let (title, reason) = match app.missing {
        Missing::Tool { .. } => (
            tr!("Download the transcription tool?", "¿Descargar la herramienta de transcripción?").to_string(),
            tr!("Turning audio into text needs these downloads, only once:", "Pasar audios a texto necesita estas descargas, una sola vez:").to_string(),
        ),
        Missing::Model => (
            trf!("Download the \"{quality}\" speech model?", "¿Descargar el modelo de voz \"{quality}\"?"),
            trf!("You have the tool, but \"{quality}\" quality uses its own speech model:", "Ya tienes la herramienta, pero la calidad \"{quality}\" usa su propio modelo de voz:"),
        ),
    };
    let list = downloads(app.missing, model);
    let mut lines = vec![Line::from(reason), Line::default()];
    for (name, size, source) in &list {
        lines.push(Line::from(vec![
            Span::raw(format!("{name:<34}")).bold(),
            Span::raw(trf!("about {}", "unos {}", megabytes(*size))),
        ]));
        lines.push(Line::from(dim(format!("  {source}"))));
    }
    lines.push(Line::default());
    if list.len() > 1 {
        let total = list.iter().map(|(_, size, _)| size).sum();
        lines.push(Line::from(trf!("It uses about {} of your disk.", "Ocupa unos {} de tu disco.", megabytes(total))));
    }
    lines.push(Line::from(tr!("After that it works without internet, and your audio stays on this computer.", "Después funciona sin internet, y tus audios se quedan en esta computadora.")));
    let inner = popup(
        frame,
        area,
        title,
        lines.len() as u16,
        &[(tr!("Download", "Descargar"), app.accept_tool), (tr!("Not now", "Ahora no"), !app.accept_tool)],
    );
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn megabytes(mb: u64) -> String {
    if mb < 1000 { format!("{mb} MB") } else { format!("{:.1} GB", mb as f64 / 1000.0) }
}

/// Rounded, because it is an estimate.
fn about(left: Duration) -> String {
    match left.as_secs() {
        0..=59 => tr!("less than a minute left", "falta menos de un minuto").to_string(),
        s @ 60..=5399 => trf!("about {} min left", "faltan unos {} min", s.div_ceil(60)),
        s => trf!("about {:.0} hours left", "faltan unas {:.0} horas", s as f64 / 3600.0),
    }
}

fn draw_running(frame: &mut Frame, app: &App, area: Rect) {
    let progress = &app.progress;
    // Names its key and is not focused: a second Enter on tr!("Start export", "Empezar") must not cancel
    let title = trf!("Exporting {}", "Exportando {}", target_title(app));
    let inner = popup(frame, area, title, 5, &[(tr!("Esc: cancel", "Esc: cancelar"), false)]);
    let [chat, _, step, bar, below] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    if app.target.len() > 1 && !progress.chat_name.is_empty() {
        let position = trf!("Chat {} of {}: ", "Chat {} de {}: ", progress.chat_index + 1, app.target.len());
        frame.render_widget(
            Line::from(vec![Span::raw(position), Span::raw(progress.chat_name.clone()).bold()]),
            chat,
        );
    }
    let label = if progress.step.is_empty() { tr!("Starting", "Empezando") } else { &progress.step };
    let left = progress.time_left().map(|left| format!("   {}", about(left))).unwrap_or_default();
    frame.render_widget(
        Line::from(vec![Span::raw(format!("{} {label}", spinner(app))), dim(left)]),
        step,
    );
    if let Some(source) = &progress.source {
        frame.render_widget(Line::from(dim(trf!("from {source}", "desde {source}"))), below);
    }
    if let Some((done, total)) = progress.count {
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::new().fg(ACCENT).bg(Color::DarkGray))
                .ratio(if total == 0 { 0.0 } else { (done as f64 / total as f64).min(1.0) })
                .label(trf!("{done} of {total}{}", "{done} de {total}{}", progress.unit)),
            bar,
        );
    }
}

/// Splits a note into lines, with the following ones under the text of the first.
fn wrap_note(text: &str, width: usize) -> Vec<String> {
    let (start, text) = match text.strip_prefix(INDENT) {
        Some(rest) => (INDENT.repeat(2), rest),
        None => ("- ".to_string(), text),
    };
    let next = "\u{a0}".repeat(start.chars().count());
    let mut lines = vec![start];
    let mut empty = true;
    for word in text.split_whitespace() {
        let used = lines.last().map_or(0, |line| Line::raw(line.as_str()).width());
        if !empty && used + 1 + Line::raw(word).width() > width {
            lines.push(next.clone());
            empty = true;
        }
        let line = lines.last_mut().expect("it starts with one");
        if !empty {
            line.push(' ');
        }
        line.push_str(word);
        empty = false;
    }
    lines
}

fn draw_done(frame: &mut Frame, app: &App, area: Rect) {
    let summary = &app.summary;
    let mut totals = vec![
        plural(summary.chats, "chat", "chats"),
        plural(summary.messages, tr!("message", "mensaje"), tr!("messages", "mensajes")),
        plural(summary.media, tr!("file", "archivo"), tr!("files", "archivos")),
    ];
    if summary.transcripts > 0 {
        totals.push(plural(summary.transcripts, tr!("transcript", "transcripción"), tr!("transcripts", "transcripciones")));
    }
    let mut lines = vec![Line::from(totals.join(", "))];
    lines.extend(summary.info.iter().map(|text| Line::from(text.clone())));
    lines.extend([
        Line::default(),
        Line::from(dim(if app.target.len() == 1 { tr!("Open in a browser:", "Ábrelo en un navegador:") } else { tr!("Saved in:", "Guardado en:") })),
        Line::from(summary.path.display().to_string()).fg(ACCENT),
    ]);
    let title = if summary.chats == 0 { tr!("Nothing was exported", "No se exportó nada") } else { tr!("Export finished", "Exportación terminada") };
    let width = area.width.min(POPUP_WIDTH).saturating_sub(6).max(1) as usize;
    let height_of = |lines: &[Line]| -> usize {
        lines.iter().map(|l| l.width().div_ceil(width).max(1)).sum()
    };
    if !summary.notes.is_empty() {
        lines.push(Line::default());
        // The border, the padding and the buttons take 6
        let room = (area.height as usize).saturating_sub(6 + height_of(&lines));
        let mut notes: Vec<_> = summary.notes.iter().flat_map(|n| wrap_note(&reason(n), width)).collect();
        if notes.len() > room {
            notes.truncate(room.saturating_sub(1));
            notes.push(tr!("Make the window taller to see the rest", "Agranda la ventana para ver el resto").to_string());
        }
        lines.extend(notes.into_iter().map(|note| Line::from(note).yellow()));
    }
    let height = height_of(&lines);
    let buttons: Vec<_> = app
        .done_buttons()
        .into_iter()
        .enumerate()
        .map(|(i, button)| {
            let label = match button {
                DoneButton::Open => tr!("Open", "Abrir"),
                DoneButton::Phone => tr!("Get from phone (Android only)", "Del teléfono (solo Android)"),
                DoneButton::Folder => tr!("Look in a folder", "Buscar en carpeta"),
                DoneButton::Back => tr!("Back", "Volver"),
            };
            (label, i == app.done_button)
        })
        .collect();
    let inner = popup(frame, area, title.to_string(), height as u16, &buttons);
    frame.render_widget(
        Paragraph::new(lines).alignment(Alignment::Left).wrap(Wrap { trim: true }),
        inner,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tui::app::tests::{app, press};
    use crate::phone::PhoneEvent;
    use crate::setup::Download;
    use crate::tui::job::{JobEvent, Summary};
    use crate::whatsapp::{SessionEvent, render_terminal_qr};
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;
    use ratatui::crossterm::event::KeyCode;

    fn screen(app: &App, width: u16, height: u16) -> String {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| draw(frame, app)).unwrap();
        terminal.backend().to_string()
    }

    #[test]
    fn every_screen_fits_any_window() {
        let mut app = app(true);
        let mut screens = vec![Screen::Chats, Screen::ConfirmTool, Screen::Running, Screen::Link];
        press(&mut app, KeyCode::Enter);
        app.on_job(JobEvent::Progress { label: "Downloading files", done: 1, total: 2 });
        screens.extend([Screen::Options, Screen::Done, Screen::Update]);
        for shown in screens {
            app.screen = shown;
            for (width, height) in [(1, 1), (20, 5), (40, 12), (80, 24), (200, 60)] {
                screen(&app, width, height);
            }
        }
    }

    #[test]
    fn a_new_version_is_announced() {
        let mut app = app(true);
        app.new_version = Some("9.0.0".to_string());
        let shown = screen(&app, 80, 24);
        assert!(shown.contains("Version 9.0.0 is available.  Ctrl+U how to update"), "{shown}");
        app.notice = Some("something more important".to_string());
        assert!(!screen(&app, 80, 24).contains("9.0.0"));
        app.screen = Screen::Update;
        for language in [Lang::En, Lang::Es] {
            crate::lang::set(language);
            let shown = screen(&app, 80, 24);
            assert!(shown.contains(update::COMMAND) && shown.contains(tr!("[ Back ]", "[ Volver ]")), "{shown}");
        }
    }

    #[test]
    fn list_scrolls_down_to_the_selection() {
        let mut app = app(true);
        app.set_chats(
            (0..50)
                .map(|i| crate::tui::app::tests::chat(&format!("Chat-{i}-"), &format!("52{i:03}"), i > 30))
                .collect(),
        );
        let shown = screen(&app, 80, 20);
        assert!(shown.contains("Chat-0-") && shown.contains("by \u{3df} zar.software"));
        for _ in 0..49 {
            press(&mut app, KeyCode::Down);
        }
        assert!(screen(&app, 80, 20).contains("Chat-49-"));
        press(&mut app, KeyCode::Down);
        let last = screen(&app, 80, 20);
        assert!(last.contains("Chat-49-") && last.contains("Export all 50 chats"));
    }

    #[test]
    fn qr_code_is_never_shown_cut_off() {
        let mut app = app(false);
        let code = render_terminal_qr(&"x".repeat(230)).unwrap();
        let first_line = code.lines().nth(4).unwrap().to_string();
        app.on_session(SessionEvent::QrCode(code));
        assert!(screen(&app, 80, 24).contains("does not fit"));
        assert!(screen(&app, 120, 60).contains("Not affiliated with WhatsApp"));
        assert!(screen(&app, 120, 60).contains(&first_line));
    }

    #[test]
    fn every_box_shows_what_to_press() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        for (shown, buttons) in [
            (Screen::Options, vec!["[ Start export ]"]),
            (Screen::ConfirmTool, vec!["[ Download ]", "[ Not now ]"]),
            (Screen::Running, vec!["[ Esc: cancel ]"]),
            (Screen::Done, vec!["[ Back ]"]),
            (Screen::Folder, vec!["[ Search ]"]),
        ] {
            app.screen = shown;
            for (width, height) in [(80, 24), (120, 40)] {
                let shown = screen(&app, width, height);
                for button in &buttons {
                    assert!(shown.contains(button), "{button} at {width}x{height}");
                }
            }
        }
    }

    #[test]
    fn download_box_names_what_is_missing() {
        let mut app = app(true);
        app.screen = Screen::ConfirmTool;
        app.choices.model = 0;
        let shown = screen(&app, 100, 30);
        assert!(shown.contains("transcription tool?") && shown.contains("https://pypi.org"));
        app.missing = Missing::Tool { gpu: true, model: true };
        let shown = screen(&app, 80, 24);
        assert!(shown.contains("NVIDIA") && shown.contains("[ Download ]"));
        app.missing = Missing::Model;
        let shown = screen(&app, 100, 30);
        assert!(shown.contains("\"Fast\" speech model?") && shown.contains("145 MB"));
        assert!(shown.contains("https://huggingface.co/Systran/faster-whisper-base"));

        app.screen = Screen::Running;
        app.on_job(JobEvent::Download(Download {
            label: "Downloading the speech model".to_string(),
            source: "https://huggingface.co/x".to_string(),
            done_mb: 612,
            total_mb: 1530,
        }));
        let shown = screen(&app, 100, 30);
        for text in ["612 of 1530 MB", "from https://huggingface.co/x", "Downloading the speech model"] {
            assert!(shown.contains(text), "{text}");
        }

        app.on_job(JobEvent::ToolFailed("no space left on the disk".to_string()));
        assert!(screen(&app, 100, 30).contains("no space left on the disk"));
    }

    #[test]
    fn spanish_fits_a_normal_window() {
        crate::lang::set(Lang::Es);
        let mut app = app(false);
        app.on_connected();
        app.on_synced(None);
        let chats = screen(&app, 80, 24);
        for text in ["ÚLTIMO MSJ", "ARCHIVADOS (1)", "[ Exportar los 3 chats ]", "Esc salir"] {
            assert!(chats.contains(text), "{text}\n{chats}");
        }
        press(&mut app, KeyCode::Enter);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Right);
        let options = screen(&app, 80, 24);
        for text in ["Pasar audios a texto", "En esta computadora", "Equilibrada (small)", "[ Empezar ]", "Esc volver"] {
            assert!(options.contains(text), "{text}\n{options}");
        }
        app.missing = Missing::Tool { gpu: true, model: true };
        app.screen = Screen::ConfirmTool;
        let tool = screen(&app, 80, 24);
        for text in ["¿Descargar la herramienta", "tarjeta gráfica NVIDIA", "[ Descargar ]", "[ Ahora no ]"] {
            assert!(tool.contains(text), "{text}\n{tool}");
        }
        app.can_open = true;
        app.on_job(JobEvent::Finished(Summary {
            chats: 1,
            missing: 3,
            notes: vec!["3 archivo(s) sin descargar: the phone did not answer in time".to_string()],
            ..Summary::default()
        }));
        let done = screen(&app, 80, 24);
        for text in ["[ Del teléfono (solo Android) ]", "[ Abrir ]", "[ Buscar en carpeta ]", "[ Volver ]", "no respondió a tiempo"] {
            assert!(done.contains(text), "{text}\n{done}");
        }
    }

    #[test]
    fn missing_files_offer_the_phone_and_follow_it() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        let summary = Summary { chats: 1, missing: 10, ..Summary::default() };
        app.on_job(JobEvent::Finished(summary));
        let shown = screen(&app, 80, 24);
        for button in ["[ Get from phone (Android only) ]", "[ Look in a folder ]", "[ Back ]"] {
            assert!(shown.contains(button), "{button}");
        }

        app.on_receiving(10);
        let url = "http://192.168.0.10:45577/0123456789abcdef0123456789abcdef".to_string();
        app.on_job(JobEvent::Phone(PhoneEvent::Ready { url: url.clone() }));
        let shown = screen(&app, 80, 30);
        assert!(shown.contains(&url) && shown.contains("Android only"));
        // The code disappears as soon as it is no longer needed
        app.on_job(JobEvent::Phone(PhoneEvent::Opened));
        let shown = screen(&app, 80, 30);
        assert!(!shown.contains(&url) && shown.contains("Your phone is connected"));
        app.on_job(JobEvent::Phone(PhoneEvent::Checking { done: 900, total: 13000 }));
        assert!(screen(&app, 80, 30).contains("checked 900 of 13000 files"));
        app.on_job(JobEvent::Phone(PhoneEvent::Sending { done: 3, total: 10 }));
        app.on_job(JobEvent::Phone(PhoneEvent::Recovered(2)));
        assert!(screen(&app, 80, 30).contains("Receiving 3 of 10"));
        // It ran out of battery: what arrived is still there, and the same code works
        app.phone.last_heard = std::time::Instant::now().checked_sub(std::time::Duration::from_secs(90));
        let shown = screen(&app, 80, 30);
        for text in ["No news from your phone", "2 of 10 files recovered", &url, "finish the export"] {
            assert!(shown.contains(text), "{text}\n{shown}");
        }
        app.on_job(JobEvent::Phone(PhoneEvent::Opened));
        let shown = screen(&app, 80, 30);
        assert!(shown.contains("Follow the steps") && shown.contains("[ Finish the export ]"));
        app.on_job(JobEvent::Phone(PhoneEvent::Finished { checked: 333, business: None }));
        let shown = screen(&app, 80, 30);
        assert!(shown.contains("2 of 10 files recovered") && shown.contains("[ Finish the export ]"));
    }

    #[test]
    fn many_reasons_fit_or_say_that_there_are_more() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        app.can_open = true;
        let mut notes = vec!["288 file(s) expired on WhatsApp's servers:".to_string()];
        for (count, why) in [
            (190, "the phone sent a copy locked with a key it does not share"),
            (60, "the phone no longer has the file"),
            (37, "the phone did not answer in time"),
        ] {
            notes.push(format!("{INDENT}{count}: {why}"));
        }
        notes.push("1 file(s) not downloaded: only on the phone: WhatsApp did not send linked devices what is needed to download it, as with view-once photos".to_string());
        let path = "/exports".into();
        app.on_job(JobEvent::Finished(Summary { chats: 5, missing: 288, path, notes, ..Summary::default() }));
        let shown = screen(&app, 80, 24);
        for text in ["288 file(s) expired", "190: the phone sent", "37: the phone did not answer", "view-once photos", "[ Open ]", "[ Back ]"] {
            assert!(shown.contains(text), "{text}\n{shown}");
        }
        let small = screen(&app, 80, 18);
        assert!(small.contains("Make the window taller") && small.contains("[ Back ]"), "{small}");
    }

    #[test]
    fn summary_shows_the_path_and_what_failed() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        app.on_job(JobEvent::Finished(Summary {
            chats: 1,
            messages: 107,
            media: 13,
            path: "/exports/ana/index.html".into(),
            notes: vec!["2 files not downloaded: expired".to_string()],
            ..Summary::default()
        }));
        let shown = screen(&app, 100, 30);
        for text in ["107 messages", "/exports/ana/index.html", "2 files not downloaded"] {
            assert!(shown.contains(text), "{text}");
        }
    }
}
