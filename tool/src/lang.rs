//! English and Spanish. Each text is written in both languages where it is used.

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Lang {
    En,
    Es,
}

pub const SETTING: &str = "language";

impl Lang {
    pub fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::Es => "es",
        }
    }

    /// From codes such as es, es-MX or es_MX.UTF-8.
    fn from_code(code: &str) -> Self {
        let code = code.trim().to_lowercase();
        if code == "es" || code.starts_with("es-") || code.starts_with("es_") { Self::Es } else { Self::En }
    }
}

/// What the user chose, or else the language of the computer.
pub fn choose(saved: Option<&str>) -> Lang {
    let forced = std::env::var("WA_EXPORT_LANG").ok().filter(|code| !code.trim().is_empty());
    match forced.as_deref().or(saved) {
        Some(code) => Lang::from_code(code),
        None => Lang::from_code(&sys_locale::get_locale().unwrap_or_default()),
    }
}

#[cfg(not(test))]
mod current {
    use super::Lang;
    use std::sync::atomic::{AtomicBool, Ordering};

    static SPANISH: AtomicBool = AtomicBool::new(false);

    pub fn set(lang: Lang) {
        SPANISH.store(lang == Lang::Es, Ordering::Relaxed);
    }

    pub fn lang() -> Lang {
        if SPANISH.load(Ordering::Relaxed) { Lang::Es } else { Lang::En }
    }
}

/// Tests run at the same time, so each one has its own language.
#[cfg(test)]
mod current {
    use super::Lang;
    use std::cell::Cell;

    thread_local!(static LANG: Cell<Lang> = const { Cell::new(Lang::En) });

    pub fn set(lang: Lang) {
        LANG.set(lang);
    }

    pub fn lang() -> Lang {
        LANG.get()
    }
}

pub use current::{lang, set};

/// The text in the current language: `tr!("Yes", "Sí")`.
macro_rules! tr {
    ($en:expr, $es:expr) => {
        match $crate::lang::lang() {
            $crate::lang::Lang::En => $en,
            $crate::lang::Lang::Es => $es,
        }
    };
}

/// Like `format!`, with the text in both languages.
macro_rules! trf {
    ($en:literal, $es:literal $(, $arg:expr)* $(,)?) => {
        match $crate::lang::lang() {
            $crate::lang::Lang::En => format!($en $(, $arg)*),
            $crate::lang::Lang::Es => format!($es $(, $arg)*),
        }
    };
}

pub(crate) use {tr, trf};

/// Translates the reasons that are saved, always in English, with each file.
pub fn reason(text: &str) -> String {
    const REASONS: [(&str, &str); 15] = [
        ("expired on WhatsApp's servers, and", "WhatsApp ya los borró de sus servidores, y"),
        ("the phone no longer has the file", "el teléfono ya no los tiene"),
        ("the phone sent a copy locked with a key it does not share", "el teléfono envió una copia cifrada con una clave que no comparte"),
        ("the phone could not send it again", "el teléfono no pudo enviarlos otra vez"),
        ("the phone did not answer in time", "el teléfono no respondió a tiempo"),
        ("the phone did not send a new copy", "el teléfono no envió otra copia"),
        (
            "only on the phone: WhatsApp did not send linked devices what is needed to download it, as with view-once photos",
            "solo están en el teléfono: WhatsApp no envió a los dispositivos vinculados lo necesario para descargarlos, como pasa con las fotos de una sola vez",
        ),
        ("Offline mode: media file not cached locally", "sin conexión, y no se habían descargado antes"),
        ("transcription server is unreachable", "no se puede llegar al servidor de transcripción"),
        ("No QR code was scanned in time. Run the command again to get new ones.", "No se escaneó ningún código QR a tiempo."),
        ("WhatsApp session was logged out. Run 'wa-export logout' and scan the QR code again.", "Esta computadora ya no está vinculada a WhatsApp."),
        ("this computer is not connected to a network", "esta computadora no está conectada a una red"),
        ("cannot open", "no se puede abrir"),
        ("the download was cut off", "la descarga se cortó"),
        ("could not write to the disk", "no se pudo escribir en el disco"),
    ];
    let mut text = text.to_string();
    if lang() == Lang::Es {
        for (en, es) in REASONS {
            text = text.replace(en, es);
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_choice_and_then_the_computer() {
        assert_eq!(choose(Some("es")), Lang::Es);
        assert_eq!(choose(Some("en")), Lang::En);
        for code in ["es", "es-MX", "es_MX.UTF-8", "ES-419"] {
            assert_eq!(Lang::from_code(code), Lang::Es, "{code}");
        }
        for code in ["en-US", "est", "pt-BR", "", "C"] {
            assert_eq!(Lang::from_code(code), Lang::En, "{code}");
        }
    }

    #[test]
    fn translates_saved_reasons() {
        let saved = "expired on WhatsApp's servers, and the phone no longer has the file";
        assert_eq!(reason(saved), saved);
        set(Lang::Es);
        assert_eq!(reason(saved), "WhatsApp ya los borró de sus servidores, y el teléfono ya no los tiene");
        assert_eq!(reason("something else"), "something else");
    }
}
