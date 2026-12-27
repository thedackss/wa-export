//! Draws the app.

use std::time::Duration;

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span, Text};
use ratatui::widgets::{Block, Clear, Gauge, Padding, Paragraph, Row as TableRow, Table, TableState, Wrap};

use super::app::{App, Connection, DoneButton, OLDER, Row, Screen};
use crate::config::TranscribeMode;
use crate::format_short_date;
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
        Screen::Link | Screen::Chats | Screen::Phone => {}
    }
    draw_footer(frame, app, footer);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let status = match &app.connection {
        Connection::Offline => dim("Offline"),
        Connection::Connecting if app.qr.is_some() => dim("Not linked"),
        Connection::Connecting => Span::raw(format!("{} Connecting", spinner(app))).yellow(),
        Connection::Syncing(0) => Span::raw(format!("{} Connected, syncing", spinner(app))).yellow(),
        Connection::Syncing(n) => {
            Span::raw(format!("{} Receiving messages: {n}", spinner(app))).yellow()
        }
        Connection::Online => Span::raw("Connected").fg(ACCENT),
        Connection::Failed(_) => Span::raw("Not connected").red(),
    };
    // A letter that looks like the zar logo: the emoji has a different width in each terminal
    let title = Line::from(vec![
        Span::raw(" wa-export").bold().fg(ACCENT),
        dim("  by "),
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
        frame.render_widget(Line::from(format!(" {text}")).yellow(), message);
    }

    let failed = matches!(app.connection, Connection::Failed(_));
    let hints: Vec<(&str, &str)> = match app.screen {
        Screen::Link => {
            let mut hints = if failed { vec![("Enter", "get a new code")] } else { vec![] };
            hints.push(("Esc", if app.total_chats() > 0 { "back" } else { "quit" }));
            hints
        }
        Screen::Chats => {
            let mut hints = vec![("Up/Down", "move"), ("Enter", "export"), ("Type", "search")];
            if failed {
                hints.push(("Ctrl+R", "reconnect"));
            } else if app.connection == Connection::Online {
                hints.push(("Ctrl+R", "sync"));
            }
            hints.push(("Esc", if app.search.is_empty() { "quit" } else { "clear" }));
            hints
        }
        Screen::Options => vec![
            ("Up/Down", "move"),
            ("Left/Right", "change"),
            ("Enter", if app.row < app.choices.rows().len() { "next" } else { "start export" }),
            ("Esc", "back"),
        ],
        Screen::ConfirmTool => vec![("Left/Right", "choose"), ("Enter", "accept"), ("Esc", "back")],
        Screen::Running => vec![("Esc", "cancel")],
        Screen::Done if app.done_buttons().len() > 1 => {
            vec![("Left/Right", "choose"), ("Enter", "accept"), ("Esc", "back to chats")]
        }
        Screen::Done => vec![("Enter", "back to chats"), ("Ctrl+C", "quit")],
        Screen::Phone if app.phone.recovered > 0 => vec![("Enter", "finish the export")],
        Screen::Phone if app.phone.addresses > 1 && !app.phone.opened => {
            vec![("Left/Right", "other address"), ("Esc", "back")]
        }
        Screen::Phone => vec![("Esc", "back")],
        Screen::Folder => vec![("Enter", "search"), ("Ctrl+U", "clear"), ("Esc", "back")],
    };
    let mut spans = vec![Span::raw(" ")];
    for (key, what) in hints {
        spans.extend([Span::raw(key).bold(), dim(format!(" {what}   "))]);
    }
    frame.render_widget(Line::from(spans), keys);
}

fn draw_link(frame: &mut Frame, app: &App, area: Rect) {
    let mut lines = Vec::new();
    if let Some(error) = &app.link_error {
        lines.extend([Line::from(error.clone()).yellow(), Line::default()]);
    }
    let Some(code) = &app.qr else {
        lines.push(match app.connection {
            Connection::Failed(_) => Line::from(button("Get a new QR code", true)),
            _ => Line::from(format!("{} Getting a QR code", spinner(app))),
        });
        frame.render_widget(Paragraph::new(lines).centered().wrap(Wrap { trim: true }), area);
        return;
    };

    // Said before linking, which is when it matters
    lines.push(Line::from(dim(
        "Not affiliated with WhatsApp, whose terms do not allow unofficial apps.",
    )));
    lines.push(Line::from("On your phone: WhatsApp > Linked devices > Link a device"));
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
            Line::from("The QR code does not fit: make this window bigger or the text smaller.").yellow(),
            Line::from(dim(format!(
                "It needs {width} x {}, and this window is {} x {}.",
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
            Line::from("Scan this with your phone's camera (Android only)").bold(),
            Line::from("It has to be in the same network as this computer."),
            if phone.addresses > 1 {
                let which = format!("Address {} of {}", phone.address + 1, phone.addresses);
                Line::from(vec![
                    Span::raw(format!("{which}. If it does not open, press ")),
                    Span::raw("Right").bold(),
                    Span::raw(" to try another."),
                ])
            } else {
                Line::default()
            },
            Line::from(dim(phone.url.clone())),
            Line::default(),
        ];
        return draw_code(frame, area, lines, code);
    }

    let recovered = format!("{} of {} files recovered", phone.recovered, phone.total);
    let (title, text, button) = if let Some(error) = &phone.error {
        ("Cannot receive files", vec![Line::from(error.clone()).yellow()], "Back")
    } else if let Some(checked) = phone.checked {
        let checked = Line::from(format!("Your phone checked {}.", plural(checked, "file", "files")));
        if phone.recovered > 0 {
            let more = Line::from(dim("You can still choose another folder on your phone."));
            ("Your phone is done", vec![Line::from(recovered).bold(), checked, more], "Finish the export")
        } else {
            let hint = "It may no longer have them. You can try another folder on your phone.";
            ("No missing files there", vec![checked, Line::from(hint)], "Back")
        }
    } else if let Some((done, total)) = phone.sending {
        let sending = format!("{} Receiving {done} of {total}", spinner(app));
        ("Receiving files", vec![Line::from(sending), Line::from(recovered)], "Esc: stop")
    } else if let Some((done, total)) = phone.checking {
        let checking = format!("{} Your phone checked {done} of {total} files", spinner(app));
        ("Looking for the missing files", vec![Line::from(checking), Line::from(recovered)], "Esc: stop")
    } else if phone.opened {
        let waiting = format!("{} Follow the steps on your phone", spinner(app));
        ("Your phone is connected", vec![Line::from(waiting)], "Esc: back")
    } else {
        ("Get missing files from your phone", vec![Line::from("Preparing")], "Esc: back")
    };
    let focused = !button.starts_with("Esc");
    let inner = popup(frame, area, title.to_string(), 4, &[(button, focused)]);
    frame.render_widget(Paragraph::new(text).wrap(Wrap { trim: true }), inner);
}

fn draw_folder(frame: &mut Frame, app: &App, area: Rect) {
    let status = if app.searching {
        Line::from(format!("{} Searching", spinner(app)))
    } else {
        Line::from(dim("For example, a copy of the WhatsApp/Media folder of your phone."))
    };
    let lines = vec![
        Line::from("Folder on this computer. It is only read, file names do not matter."),
        Line::default(),
        Line::from(vec![Span::raw("> ").fg(ACCENT), Span::raw(format!("{}_", app.folder)).bold()]),
        Line::default(),
        status,
    ];
    let button = if app.searching { ("Esc: stop", false) } else { ("Search", true) };
    let inner = popup(frame, area, "Look for missing files in a folder".to_string(), 5, &[button]);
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
            Line::from(vec![Span::raw("Search: ").bold(), dim("type a name or number")])
        } else {
            Line::from(vec![Span::raw("Search: ").bold(), Span::raw(format!("{}_", app.search))])
        },
        search,
    );

    if visible.is_empty() {
        let text = if app.total_chats() > 0 {
            "No chat matches."
        } else if app.connection == Connection::Offline {
            "No saved chats. Run without --offline to link your WhatsApp."
        } else {
            "No chats yet. They appear here as WhatsApp sends them."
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
            let title = format!("ARCHIVED ({archived})");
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
    let header = TableRow::new(["LAST MESSAGE", "MESSAGES", "FILES", "PHONE", "NAME"]).dark_gray();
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
        (1, _) => "Export this chat".to_string(),
        (n, true) => format!("Export all {n} chats"),
        (n, false) => format!("Export these {n} chats"),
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

fn quality_name(model: &str) -> &str {
    match model {
        "base" => "Fast",
        "small" => "Balanced",
        "medium" => "Best",
        other => other,
    }
}

fn target_title(app: &App) -> String {
    match app.target.as_slice() {
        [chat] if chat.name_label() == "(no name)" => chat.phone_label().to_string(),
        [chat] => chat.name_label(),
        chats => format!("{} chats", chats.len()),
    }
}

fn draw_options(frame: &mut Frame, app: &App, area: Rect) {
    let choices = &app.choices;
    let mut lines = Vec::new();
    for (i, row) in choices.rows().into_iter().enumerate() {
        let (label, value) = match row {
            Row::Older => ("Fetch older messages", OLDER[choices.older].0.to_string()),
            Row::Media => ("Photos, audio and files", if choices.media { "Yes" } else { "No" }.into()),
            Row::Transcribe => (
                "Turn audio into text",
                match choices.engine() {
                    TranscribeMode::Local => "On this computer".to_string(),
                    TranscribeMode::Api => {
                        format!("Server: {}", app.server.as_deref().unwrap_or("unknown"))
                    }
                    _ => "No".to_string(),
                },
            ),
            Row::Quality => (
                "Quality",
                match (quality_name(choices.model()), choices.model()) {
                    (name, model) if name == model => model.to_string(),
                    (name, model) => format!("{name} ({model})"),
                },
            ),
            Row::Language => (
                "Audio language",
                match choices.languages[choices.language].as_deref() {
                    None => "Detect".to_string(),
                    Some("es") => "Spanish".to_string(),
                    Some("en") => "English".to_string(),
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
            "Not connected: only messages and files already saved will be exported."
        }
        None => "Press Enter to start.",
        Some(row) => match row {
        Row::Older => "Asks your phone. Keep WhatsApp open on it. New messages are always included.",
        Row::Media => "Files you already downloaded are not downloaded again.",
        Row::Transcribe if choices.engine() == TranscribeMode::Api => "The audio is sent to that server.",
        Row::Transcribe => "Voice notes, audio and videos. On this computer, nothing is sent out.",
        Row::Quality => "Better quality takes longer and needs a bigger download the first time.",
        Row::Language => "Choosing the language gives better results than detecting it.",
        },
    };
    // Problems go here, where the person is looking
    lines.push(match &app.notice {
        Some(notice) => Line::from(notice.clone()).yellow(),
        None => Line::from(dim(hint)),
    });
    let title = format!("Export {}", target_title(app));
    let on_button = app.row >= rows.len();
    // A long problem takes several lines
    let width = area.width.min(POPUP_WIDTH).saturating_sub(6).max(1) as usize;
    let height = lines.iter().map(|l| l.width().div_ceil(width).max(1)).sum::<usize>() as u16;
    let inner = popup(frame, area, title, height, &[("Start export", on_button)]);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn draw_confirm_tool(frame: &mut Frame, app: &App, area: Rect) {
    let model = app.choices.model();
    let quality = quality_name(model);
    let (title, reason) = match app.missing {
        Missing::Tool { .. } => (
            "Download the transcription tool?".to_string(),
            "Turning audio into text needs these downloads, only once:".to_string(),
        ),
        Missing::Model => (
            format!("Download the \"{quality}\" speech model?"),
            format!("You have the tool, but \"{quality}\" quality uses its own speech model:"),
        ),
    };
    let list = downloads(app.missing, model);
    let mut lines = vec![Line::from(reason), Line::default()];
    for (name, size, source) in &list {
        lines.push(Line::from(vec![
            Span::raw(format!("{name:<34}")).bold(),
            Span::raw(format!("about {}", megabytes(*size))),
        ]));
        lines.push(Line::from(dim(format!("  {source}"))));
    }
    lines.push(Line::default());
    if list.len() > 1 {
        let total = list.iter().map(|(_, size, _)| size).sum();
        lines.push(Line::from(format!("It uses about {} of your disk.", megabytes(total))));
    }
    lines.push(Line::from("After that it works without internet, and your audio stays on this computer."));
    let inner = popup(
        frame,
        area,
        title,
        lines.len() as u16,
        &[("Download", app.accept_tool), ("Not now", !app.accept_tool)],
    );
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}

fn megabytes(mb: u64) -> String {
    if mb < 1000 { format!("{mb} MB") } else { format!("{:.1} GB", mb as f64 / 1000.0) }
}

/// Rounded, because it is an estimate.
fn about(left: Duration) -> String {
    match left.as_secs() {
        0..=59 => "less than a minute left".to_string(),
        s @ 60..=5399 => format!("about {} min left", s.div_ceil(60)),
        s => format!("about {:.0} hours left", s as f64 / 3600.0),
    }
}

fn draw_running(frame: &mut Frame, app: &App, area: Rect) {
    let progress = &app.progress;
    // Names its key and is not focused: a second Enter on "Start export" must not cancel
    let title = format!("Exporting {}", target_title(app));
    let inner = popup(frame, area, title, 5, &[("Esc: cancel", false)]);
    let [chat, _, step, bar, below] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(inner);
    if app.target.len() > 1 && !progress.chat_name.is_empty() {
        let position = format!("Chat {} of {}: ", progress.chat_index + 1, app.target.len());
        frame.render_widget(
            Line::from(vec![Span::raw(position), Span::raw(progress.chat_name.clone()).bold()]),
            chat,
        );
    }
    let label = if progress.step.is_empty() { "Starting" } else { &progress.step };
    let left = progress.time_left().map(|left| format!("   {}", about(left))).unwrap_or_default();
    frame.render_widget(
        Line::from(vec![Span::raw(format!("{} {label}", spinner(app))), dim(left)]),
        step,
    );
    if let Some(source) = &progress.source {
        frame.render_widget(Line::from(dim(format!("from {source}"))), below);
    }
    if let Some((done, total)) = progress.count {
        frame.render_widget(
            Gauge::default()
                .gauge_style(Style::new().fg(ACCENT).bg(Color::DarkGray))
                .ratio(if total == 0 { 0.0 } else { (done as f64 / total as f64).min(1.0) })
                .label(format!("{done} of {total}{}", progress.unit)),
            bar,
        );
    }
}

fn draw_done(frame: &mut Frame, app: &App, area: Rect) {
    let summary = &app.summary;
    let mut totals = vec![
        plural(summary.chats, "chat", "chats"),
        plural(summary.messages, "message", "messages"),
        plural(summary.media, "file", "files"),
    ];
    if summary.transcripts > 0 {
        totals.push(plural(summary.transcripts, "transcript", "transcripts"));
    }
    let mut lines = vec![Line::from(totals.join(", "))];
    lines.extend(summary.info.iter().map(|text| Line::from(text.clone())));
    lines.extend([
        Line::default(),
        Line::from(dim(if app.target.len() == 1 { "Open in a browser:" } else { "Saved in:" })),
        Line::from(summary.path.display().to_string()).fg(ACCENT),
    ]);
    if !summary.notes.is_empty() {
        lines.push(Line::default());
        lines.extend(summary.notes.iter().map(|n| Line::from(format!("- {n}")).yellow()));
    }
    let title = if summary.chats == 0 { "Nothing was exported" } else { "Export finished" };
    let width = area.width.min(POPUP_WIDTH).saturating_sub(6).max(1) as usize;
    let height: usize = lines.iter().map(|l| l.width().div_ceil(width).max(1)).sum();
    let buttons: Vec<_> = app
        .done_buttons()
        .into_iter()
        .enumerate()
        .map(|(i, button)| {
            let label = match button {
                DoneButton::Phone => "Get from phone (Android only)",
                DoneButton::Folder => "Look in a folder",
                DoneButton::Back => "Back to chats",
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
        screens.extend([Screen::Options, Screen::Done]);
        for shown in screens {
            app.screen = shown;
            for (width, height) in [(1, 1), (20, 5), (40, 12), (80, 24), (200, 60)] {
                screen(&app, width, height);
            }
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
            (Screen::Done, vec!["[ Back to chats ]"]),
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
        app.missing = Missing::Tool { gpu: true };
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
    fn missing_files_offer_the_phone_and_follow_it() {
        let mut app = app(true);
        press(&mut app, KeyCode::Enter);
        let summary = Summary { chats: 1, missing: 10, ..Summary::default() };
        app.on_job(JobEvent::Finished(summary));
        let shown = screen(&app, 80, 24);
        for button in ["[ Get from phone (Android only) ]", "[ Look in a folder ]", "[ Back to chats ]"] {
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
        app.on_job(JobEvent::Phone(PhoneEvent::Finished { checked: 333, business: None }));
        let shown = screen(&app, 80, 30);
        assert!(shown.contains("2 of 10 files recovered") && shown.contains("[ Finish the export ]"));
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
