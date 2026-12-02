//! The update hint: the newest GitHub release, compared with this build.

use std::time::Duration;

use nsh_core::prelude::*;
use serde_json::Value;

use crate::Store;

pub(crate) const RELEASES_URL: &str = "https://github.com/tdawn0-0/quota-bar/releases/latest";

pub(crate) fn app_version() -> String {
    serde_json::from_str::<serde_json::Value>(include_str!("../nsh.json"))
        .ok()
        .and_then(|value| {
            value
                .get("version")
                .and_then(|version| version.as_str())
                .map(str::to_owned)
        })
        .unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_owned())
}

pub(crate) fn open_url(url: &'static str) {
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(url).spawn();
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("xdg-open").arg(url).spawn();
}

/// Asks GitHub for the newest release a little after launch, and shows it
/// in the footer when it is newer than this build.
pub(crate) fn check_later(store: Store) {
    set_timeout(Duration::from_secs(8), move || {
        spawn(async move {
            if let Ok(tag) = latest_release().await
                && is_newer(&tag, &app_version())
            {
                store.update.set(Some(tag));
            }
        });
    });
}

/// The newest release tag on GitHub, for the update hint.
async fn latest_release() -> Result<String, String> {
    let request =
        HttpRequest::get("https://api.github.com/repos/tdawn0-0/quota-bar/releases/latest")
            .header("Accept", "application/vnd.github+json")
            .header("User-Agent", "quota-bar");
    let response = fetch(request)
        .await
        .map_err(|error| format!("update: {error}"))?;
    let status = response.status();
    if !(200..300).contains(&status) {
        return Err(format!("update: HTTP {status}"));
    }
    let value: Value =
        serde_json::from_str(&response.text()).map_err(|error| format!("update: {error}"))?;
    value
        .get("tag_name")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "update: no tag_name".to_owned())
}

/// Whether release `tag` is newer than the running `current` version.
fn is_newer(tag: &str, current: &str) -> bool {
    fn parts(text: &str) -> Vec<u64> {
        text.trim()
            .trim_start_matches('v')
            .split('.')
            .map(|part| {
                part.chars()
                    .take_while(char::is_ascii_digit)
                    .collect::<String>()
                    .parse()
                    .unwrap_or(0)
            })
            .collect()
    }
    let (new, old) = (parts(tag), parts(current));
    for index in 0..new.len().max(old.len()) {
        let (new, old) = (
            new.get(index).copied().unwrap_or(0),
            old.get(index).copied().unwrap_or(0),
        );
        if new != old {
            return new > old;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn release_tags_compare_as_numbers() {
        assert!(is_newer("v1.2.0", "1.0.0"));
        assert!(is_newer("1.0.10", "1.0.9"));
        assert!(is_newer("v2", "1.9.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("v1.0", "1.0.0"));
        assert!(!is_newer("0.9.9", "1.0.0"));
    }
}
