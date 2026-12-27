use serde::Serialize;

use crate::lang::lang;

use crate::types::{ExportMeta, ExportedMessage};

fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn safe_json_for_script<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value)
        .unwrap_or_else(|_| "{}".to_string())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

#[derive(Serialize)]
struct HtmlPayload<'a> {
    meta: &'a ExportMeta,
    messages: &'a [ExportedMessage],
}

pub fn render_html_viewer(meta: &ExportMeta, messages: &[ExportedMessage]) -> String {
    let title = escape_html(&meta.chat_name);
    let payload = safe_json_for_script(&HtmlPayload { meta, messages });

    include_str!("viewer.html")
        .replace("__LANG__", lang().code())
        .replace("__TITLE__", &title)
        .replace("__PAYLOAD__", &payload)
}
