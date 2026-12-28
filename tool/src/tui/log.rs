//! A log to find out what was slow or went wrong. It has times and counts, never names,
//! numbers or messages, so it can be shared.

use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::Path;
use std::time::{Duration, Instant};

use chrono::Local;

use super::Event;
use super::job::{JobEvent, Summary};
use crate::phone::PhoneEvent;

const FILE_NAME: &str = "log.txt";
/// It starts over when it is bigger than this.
const MAX_BYTES: u64 = 500_000;
/// Things that change all the time are written once in a while.
const EVERY: Duration = Duration::from_secs(15);
/// The page says it is there every 5 seconds.
const QUIET: Duration = Duration::from_secs(20);

pub struct Log {
    file: Option<File>,
    /// What was written last of the things that change all the time, and when.
    last: Option<(String, Instant)>,
    phone: Option<Phone>,
}

struct Phone {
    opened: Instant,
    heard: Instant,
    recovered: usize,
}

impl Log {
    /// Works without a log if it cannot be written: nothing depends on it.
    pub fn open(folder: &Path) -> Self {
        let path = folder.join(FILE_NAME);
        let start_over = fs::metadata(&path).is_ok_and(|meta| meta.len() > MAX_BYTES);
        let file = OpenOptions::new()
            .create(true)
            .write(true)
            .append(!start_over)
            .truncate(start_over)
            .open(path)
            .ok();
        let mut log = Self { file, last: None, phone: None };
        log.write(&format!(
            "--- wa-export {} on {} {}, {}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            Local::now().format("%Y-%m-%d")
        ));
        log
    }

    fn write(&mut self, text: &str) {
        if let Some(file) = &mut self.file {
            let _ = writeln!(file, "{} {text}", Local::now().format("%H:%M:%S"));
        }
    }

    /// Writes when `what` changes, when it ends, and otherwise from time to time.
    fn progress(&mut self, what: &str, done: usize, total: usize) {
        let recent = self
            .last
            .as_ref()
            .is_some_and(|(last, when)| last == what && when.elapsed() < EVERY);
        if !recent || done == total {
            self.last = Some((what.to_string(), Instant::now()));
            self.write(&format!("{what}: {done} of {total}"));
        }
    }

    pub fn event(&mut self, event: &Event) {
        match event {
            Event::Terminal(_) | Event::Session(_) => {}
            Event::Connected(_) => self.write("connected"),
            Event::ConnectFailed(error) => self.write(&format!("not connected: {}", clean(error))),
            Event::NewVersion(version) => self.write(&format!("version {version} is available")),
            Event::Synced(None) => self.write("first sync done"),
            Event::Synced(Some(error)) => self.write(&format!("sync failed: {}", clean(error))),
            Event::Job(_, event) => self.job(event),
        }
    }

    fn job(&mut self, event: &JobEvent) {
        match event {
            JobEvent::Chat { index, .. } => self.write(&format!("chat {}", index + 1)),
            JobEvent::Step(_) => {}
            JobEvent::Log(text) => self.write(&clean(text)),
            JobEvent::Progress { label, done, total } => self.progress(label, *done, *total),
            JobEvent::Download(download) => {
                self.progress(&download.label, download.done_mb as usize, download.total_mb as usize);
            }
            JobEvent::NeedsTool { .. } => self.write("asks to download the transcription tool"),
            JobEvent::ToolFailed(error) => self.write(&format!("tool failed: {}", clean(error))),
            JobEvent::Finished(summary) => self.finished(summary),
            JobEvent::FolderSearched(Ok(found)) => self.write(&format!("folder searched: {found} found")),
            JobEvent::FolderSearched(Err(_)) => self.write("the folder could not be searched"),
            JobEvent::Phone(event) => self.phone(event),
        }
    }

    fn finished(&mut self, summary: &Summary) {
        self.write(&format!(
            "export finished: {} chats, {} messages, {} files, {} transcripts, {} older messages, {} files missing",
            summary.chats, summary.messages, summary.media, summary.transcripts, summary.older, summary.missing
        ));
        let mut reasons = BTreeMap::<String, usize>::new();
        for error in summary.media_errors.values() {
            *reasons.entry(clean(error)).or_default() += 1;
        }
        for (reason, count) in reasons {
            self.write(&format!("  {count} not downloaded: {reason}"));
        }
    }

    fn phone(&mut self, event: &PhoneEvent) {
        if matches!(event, PhoneEvent::Opened) || self.phone.is_none() {
            let now = Instant::now();
            // Opened again: the files it already sent still count
            let recovered = self.phone.as_ref().map_or(0, |phone| phone.recovered);
            self.phone = Some(Phone { opened: now, heard: now, recovered });
        }
        let Some(phone) = &mut self.phone else { return };
        let quiet = phone.heard.elapsed();
        phone.heard = Instant::now();
        let at = phone.opened.elapsed().as_secs();
        if quiet >= QUIET {
            self.write(&format!("phone +{at}s: was quiet for {} s", quiet.as_secs()));
        }
        let found = |log: &Self| log.phone.as_ref().map_or(0, |phone| phone.recovered);
        match event {
            PhoneEvent::Ready { .. } => {
                self.phone = None;
                self.write("phone: showing the code");
            }
            PhoneEvent::Opened => self.write("phone +0s: page opened"),
            PhoneEvent::Here => {}
            PhoneEvent::Back => self.write(&format!("phone +{at}s: back from choosing the folder")),
            PhoneEvent::Picked { files, seconds } => {
                self.write(&format!("phone +{at}s: chose {files} files, read in {seconds} s"));
            }
            PhoneEvent::Group { group, files, matches, seconds } => {
                let found = found(self);
                self.write(&format!(
                    "phone +{at}s: group {group} of 4, {files} files, {matches} of a wanted size, checked in {seconds} s, {found} recovered so far"
                ));
            }
            PhoneEvent::Checking { done, total } => {
                let what = format!("phone checking, {} recovered", found(self));
                self.progress(&what, *done, *total);
            }
            PhoneEvent::Sending { done, total } => self.progress("phone sending", *done, *total),
            PhoneEvent::Recovered(count) => {
                if let Some(phone) = &mut self.phone {
                    phone.recovered = *count;
                }
            }
            PhoneEvent::Finished { checked, .. } => {
                let found = found(self);
                self.write(&format!("phone +{at}s: finished, {checked} files checked, {found} recovered"));
            }
            PhoneEvent::Failed(error) => self.write(&format!("phone: failed: {}", clean(error))),
        }
    }
}

/// Errors come from many places: takes out what could be a phone number and the user's folder.
fn clean(error: &str) -> String {
    let home = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    let error = if home.len() > 1 { error.replace(&home, "~") } else { error.to_string() };
    let mut out = String::new();
    let mut digits = String::new();
    for c in error.chars().map(|c| if c.is_control() { ' ' } else { c }).chain(['\n']) {
        if c.is_ascii_digit() {
            digits.push(c);
            continue;
        }
        out.push_str(if digits.len() >= 7 { "#" } else { &digits });
        digits.clear();
        if c != '\n' {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn tells_what_happened_without_private_data() {
        let tmp = tempfile::tempdir().unwrap();
        let mut log = Log::open(tmp.path());
        let phone = |event| Event::Job(1, JobEvent::Phone(event));
        let secret = "http://192.168.0.10:4000/0123456789abcdef";
        for event in [
            Event::ConnectFailed("no answer from 5215500000001@s.whatsapp.net, code 503".to_string()),
            Event::Job(1, JobEvent::Chat { index: 0, name: "Ana".to_string() }),
            phone(PhoneEvent::Ready { url: secret.to_string() }),
            phone(PhoneEvent::Opened),
            phone(PhoneEvent::Picked { files: 13000, seconds: 62 }),
            phone(PhoneEvent::Checking { done: 5, total: 13000 }),
            phone(PhoneEvent::Checking { done: 6, total: 13000 }),
            phone(PhoneEvent::Recovered(2)),
            phone(PhoneEvent::Group { group: 1, files: 90, matches: 3, seconds: 4 }),
            Event::Job(1, JobEvent::Finished(Summary {
                chats: 1,
                notes: vec!["Ana: 2 files not downloaded".to_string()],
                media_errors: HashMap::from([("a".into(), "expired".into()), ("b".into(), "expired".into())]),
                ..Summary::default()
            })),
        ] {
            log.event(&event);
        }
        let text = fs::read_to_string(tmp.path().join(FILE_NAME)).unwrap();
        for expected in [
            "no answer from #@s.whatsapp.net, code 503",
            "chose 13000 files, read in 62 s",
            "group 1 of 4, 90 files, 3 of a wanted size, checked in 4 s, 2 recovered so far",
            "2 not downloaded: expired",
        ] {
            assert!(text.contains(expected), "{expected}\n{text}");
        }
        for private in ["Ana", "5215500000001", "0123456789abcdef"] {
            assert!(!text.contains(private), "{private}\n{text}");
        }
        assert_eq!(text.matches("phone checking").count(), 1, "not every change\n{text}");

        // It is kept between runs, but it does not grow forever
        drop(Log::open(tmp.path()));
        let path = tmp.path().join(FILE_NAME);
        assert_eq!(fs::read_to_string(&path).unwrap().matches("---").count(), 2);
        fs::write(&path, vec![b'x'; MAX_BYTES as usize + 1]).unwrap();
        drop(Log::open(tmp.path()));
        assert!(fs::metadata(&path).unwrap().len() < 200);
    }
}
