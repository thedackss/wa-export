//! Finds out whether there is a newer version. It only asks GitHub for the number of the
//! latest one, at most once a day, and sends nothing about the user.

use std::time::Duration;

use anyhow::{Context, Result};

use crate::store::WaStore;

const LATEST: &str = "https://api.github.com/repos/thedackss/wa-export/releases/latest";
const CHECKED: &str = "update_checked";
const FOUND: &str = "update_latest";
const SWITCH: &str = "update_check";
const A_DAY: i64 = 24 * 60 * 60;

/// What installs the latest version over this one.
pub const COMMAND: &str = if cfg!(windows) {
    "irm https://wa.zar.software/install.ps1 | iex"
} else {
    "curl -fsSL https://wa.zar.software/install.sh | sh"
};

/// The newer version, if there is one. Any problem only means that nothing is said.
pub async fn newer_version(store: &WaStore, now: i64) -> Option<String> {
    let choice = std::env::var("WA_EXPORT_UPDATE_CHECK").ok();
    if !is_on(choice.as_deref(), store.setting(SWITCH).ok()?.as_deref()) {
        return None;
    }
    let last = store.setting(CHECKED).ok()?.and_then(|ts| ts.parse().ok());
    if is_due(last, now) {
        // Also when it fails, so a computer without internet does not wait every time
        store.set_setting(CHECKED, &now.to_string()).ok()?;
        if let Ok(version) = ask().await {
            store.set_setting(FOUND, &version).ok()?;
        }
    }
    store.setting(FOUND).ok()?.filter(|found| is_newer(found, env!("CARGO_PKG_VERSION")))
}

/// Never asks again, unless the environment variable says so.
pub fn turn_off(store: &WaStore) -> Result<()> {
    store.set_setting(SWITCH, "off")
}

fn is_on(variable: Option<&str>, saved: Option<&str>) -> bool {
    let choice = variable.map(str::trim).filter(|v| !v.is_empty()).or(saved);
    !choice.is_some_and(|v| ["off", "0", "false", "no"].contains(&v.to_lowercase().as_str()))
}

fn is_due(last: Option<i64>, now: i64) -> bool {
    // A date in the future comes from a clock that was wrong
    last.is_none_or(|last| last > now || now - last >= A_DAY)
}

async fn ask() -> Result<String> {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
    }
    // GitHub refuses requests without a name of the program
    let http = reqwest::Client::builder()
        .user_agent("wa-export")
        .timeout(Duration::from_secs(10))
        .build()?;
    let release: Release = http.get(LATEST).send().await?.error_for_status()?.json().await?;
    let version = release.tag_name.trim_start_matches('v').to_string();
    numbers(&version).context("not a version")?;
    Ok(version)
}

fn numbers(version: &str) -> Option<[u32; 3]> {
    let mut parts = version.split('.').map(|part| part.parse().ok());
    let numbers = [parts.next()??, parts.next()??, parts.next()??];
    parts.next().is_none().then_some(numbers)
}

fn is_newer(found: &str, current: &str) -> bool {
    matches!((numbers(found), numbers(current)), (Some(found), Some(current)) if found > current)
}

/// Asks the terminal to put the text in the clipboard. Not all of them do it, and they do
/// not say whether they did.
pub fn copy_sequence(text: &str) -> String {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut encoded = String::new();
    for bytes in text.as_bytes().chunks(3) {
        let all = bytes.iter().fold(0u32, |all, b| all << 8 | u32::from(*b)) << (8 * (3 - bytes.len()));
        for i in 0..4 {
            let letter = LETTERS[(all >> (18 - 6 * i) & 63) as usize] as char;
            encoded.push(if i <= bytes.len() { letter } else { '=' });
        }
    }
    format!("\u{1b}]52;c;{encoded}\u{7}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions_by_their_numbers() {
        assert!(is_newer("0.10.0", "0.9.9") && is_newer("1.0.0", "0.9.9"));
        for not_newer in ["0.3.0", "0.2.9", "", "nightly", "0.4", "0.4.0.1", "0.4.0-beta"] {
            assert!(!is_newer(not_newer, "0.3.0"), "{not_newer}");
        }
        assert!(numbers(env!("CARGO_PKG_VERSION")).is_some());
    }

    #[test]
    fn asks_once_a_day_and_only_if_allowed() {
        assert!(is_due(None, 1000) && is_due(Some(5000), 1000));
        assert!(!is_due(Some(1000), 1000 + A_DAY - 1) && is_due(Some(1000), 1000 + A_DAY));
        assert!(is_on(None, None) && is_on(Some(""), None) && is_on(Some("on"), Some("off")));
        assert!(!is_on(None, Some("off")) && !is_on(Some("0"), None) && !is_on(Some("Off"), None));
    }

    #[tokio::test]
    async fn remembers_what_it_found_without_asking_again() {
        let store = WaStore::open_in_memory().unwrap();
        store.set_setting(CHECKED, "1000").unwrap();
        assert_eq!(newer_version(&store, 1001).await, None);
        store.set_setting(FOUND, "99.0.0").unwrap();
        assert_eq!(newer_version(&store, 1001).await.as_deref(), Some("99.0.0"));
        store.set_setting(FOUND, env!("CARGO_PKG_VERSION")).unwrap();
        assert_eq!(newer_version(&store, 1001).await, None, "it was updated");
        store.set_setting(FOUND, "99.0.0").unwrap();
        turn_off(&store).unwrap();
        assert_eq!(newer_version(&store, 1001).await, None);
    }

    #[test]
    fn copies_through_the_terminal() {
        let copied = |text| copy_sequence(text).replace("\u{1b}]52;c;", "").replace('\u{7}', "");
        assert_eq!([copied("a"), copied("ab"), copied("abc"), copied("abcd")], ["YQ==", "YWI=", "YWJj", "YWJjZA=="]);
    }
}
