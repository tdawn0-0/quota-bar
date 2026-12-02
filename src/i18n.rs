//! The panel's text in the two languages it speaks: Chinese as written, and
//! English for the rest of the world.
//!
//! The choice comes from `QUOTA_BAR_LANG` (`zh` / `en`), else the config
//! file's `language`, else the system's UI language: English when that is
//! English, Chinese otherwise (the app's first audience). Changing it in the
//! settings writes the config and reopens the panel, so every string is made
//! again in the new language.

use std::sync::atomic::{AtomicU8, Ordering};

use nsh_core::time::unix_ms;

use crate::dates;
use crate::quota::{Metric, Note, Reset, Window};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Zh,
    En,
}

/// 0: not chosen yet, 1: Chinese, 2: English.
static CHOSEN: AtomicU8 = AtomicU8::new(0);

/// Fixes the language for this run: an explicit choice, else what the system
/// says, else Chinese.
pub fn choose(explicit: Option<Lang>) {
    let lang = explicit.unwrap_or_else(detect);
    CHOSEN.store(
        match lang {
            Lang::Zh => 1,
            Lang::En => 2,
        },
        Ordering::Relaxed,
    );
}

pub fn lang() -> Lang {
    match CHOSEN.load(Ordering::Relaxed) {
        2 => Lang::En,
        _ => Lang::Zh,
    }
}

pub fn is_english() -> bool {
    lang() == Lang::En
}

/// `zh` or `en` in `QUOTA_BAR_LANG`, for screenshots and tests.
fn from_env() -> Option<Lang> {
    let value = std::env::var("QUOTA_BAR_LANG").ok()?;
    let value = value.trim().to_ascii_lowercase();
    if value.starts_with("en") {
        Some(Lang::En)
    } else if value.starts_with("zh") {
        Some(Lang::Zh)
    } else {
        None
    }
}

fn detect() -> Lang {
    if let Some(lang) = from_env() {
        return lang;
    }
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|key| std::env::var(key).ok().filter(|value| !value.is_empty()));
    if let Some(locale) = locale {
        let locale = locale.to_ascii_lowercase();
        if locale.starts_with("en") {
            return Lang::En;
        }
        if locale.starts_with("zh") {
            return Lang::Zh;
        }
    }
    // macOS GUI apps usually have no LANG; its list of preferred languages
    // is one cheap read.
    #[cfg(target_os = "macos")]
    if let Ok(output) = std::process::Command::new("defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
    {
        let text = String::from_utf8_lossy(&output.stdout).to_ascii_lowercase();
        if let Some(first) = text.split('"').nth(1) {
            if first.starts_with("en") {
                return Lang::En;
            }
            if first.starts_with("zh") {
                return Lang::Zh;
            }
        }
    }
    Lang::Zh
}

/// The Chinese text, or the English one.
pub fn tr(zh: &'static str, en: &'static str) -> &'static str {
    if is_english() { en } else { zh }
}

/// `22 秒前` said the way a person would: 刚刚, 3 分钟前, 1 小时前.
pub fn ago(at_ms: f64) -> String {
    let seconds = ((unix_ms() - at_ms) / 1000.0).max(0.0);
    if seconds < 45.0 {
        return tr("刚刚", "just now").to_owned();
    }
    let minutes = (seconds / 60.0).round() as u64;
    if minutes < 60 {
        return if is_english() {
            format!("{minutes} min ago")
        } else {
            format!("{minutes} 分钟前")
        };
    }
    let hours = (seconds / 3600.0).round() as u64;
    if hours < 24 {
        return if is_english() {
            format!("{hours} h ago")
        } else {
            format!("{hours} 小时前")
        };
    }
    let days = (seconds / 86_400.0).round() as u64;
    if is_english() {
        format!("{days} d ago")
    } else {
        format!("{days} 天前")
    }
}

/// Words in both languages, said in whichever the panel speaks when they
/// are shown. Made off the UI thread (errors), shown on it later, so a
/// language switch never leaves an old error in the old language.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Text {
    zh: String,
    en: String,
}

impl Text {
    pub fn new(zh: impl Into<String>, en: impl Into<String>) -> Self {
        Self {
            zh: zh.into(),
            en: en.into(),
        }
    }

    /// The same words in both languages: a program's own message, a path,
    /// an HTTP status.
    pub fn plain(text: impl Into<String>) -> Self {
        let text = text.into();
        Self {
            zh: text.clone(),
            en: text,
        }
    }

    pub fn zh(&self) -> &str {
        &self.zh
    }

    pub fn en(&self) -> &str {
        &self.en
    }

    /// In the panel's language.
    pub fn get(&self) -> &str {
        if is_english() { &self.en } else { &self.zh }
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::plain(text)
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self::plain(text)
    }
}

/// A window's label: `3P 5 小时`, `本周额度 (all models)`, `This week`.
pub fn window_label(metric: &Metric) -> String {
    let mut label = window_name(&metric.window);
    if let Some(group) = &metric.group {
        label = format!("{group} {label}");
    }
    if let Some(scope) = &metric.scope {
        label = format!("{label} {scope}");
    }
    label
}

fn window_name(window: &Window) -> String {
    let english = is_english();
    match window {
        Window::Session => tr("会话", "Session").to_owned(),
        Window::FiveHour => tr("5 小时", "5 hours").to_owned(),
        Window::Rolling => tr("滚动窗口", "Rolling window").to_owned(),
        Window::Daily => tr("今日额度", "Today").to_owned(),
        Window::Weekly => tr("本周额度", "This week").to_owned(),
        Window::Monthly => tr("本月额度", "This month").to_owned(),
        Window::Unspecified => tr("额度", "Quota").to_owned(),
        Window::Minutes(minutes) => {
            let (count, zh, en) = if minutes % 1440 == 0 {
                (minutes / 1440, "天", "day")
            } else if minutes % 60 == 0 {
                (minutes / 60, "小时", "hour")
            } else {
                (*minutes, "分钟", "minute")
            };
            if english {
                format!("{count} {en}{}", if count == 1 { "" } else { "s" })
            } else {
                format!("{count} {zh}")
            }
        }
        Window::Product(name) | Window::Other(name) => name.clone(),
    }
}

/// When a window comes back, said at `now` (Unix seconds): a countdown is
/// worked out when it is shown, so kept numbers never show a stale one.
pub fn reset_text(reset: &Reset, now: i64) -> String {
    let english = is_english();
    match reset {
        Reset::Unknown => String::new(),
        Reset::In(at) => countdown(*at - now),
        Reset::At(at) => {
            let stamp = dates::local_stamp_secs(*at);
            if english {
                format!("resets {stamp}")
            } else {
                format!("重置 {stamp}")
            }
        }
        Reset::Said(words) => {
            if english {
                format!("resets {words}")
            } else {
                format!("重置 {words}")
            }
        }
        Reset::RateLimited => tr("已限流", "rate limited").to_owned(),
        Reset::Exhausted => tr("已用完", "used up").to_owned(),
        Reset::NotApplicable => tr("当前不适用", "not applicable").to_owned(),
    }
}

/// `2 天 15 小时后重置` / `resets in 2d 15h`.
fn countdown(seconds: i64) -> String {
    if seconds <= 0 {
        return tr("即将重置", "resetting").to_owned();
    }
    let minutes = seconds / 60;
    let days = minutes / 1440;
    let hours = (minutes % 1440) / 60;
    let english = is_english();
    if days > 0 {
        if english {
            format!("resets in {days}d {hours}h")
        } else {
            format!("{days} 天 {hours} 小时后重置")
        }
    } else if hours > 0 {
        if english {
            format!("resets in {hours}h")
        } else {
            format!("{hours} 小时后重置")
        }
    } else {
        let minutes = minutes.max(1);
        if english {
            format!("resets in {minutes}m")
        } else {
            format!("{minutes} 分钟后重置")
        }
    }
}

/// A card's final line: `Plus · credits 0`, `登录凭据 11-16 08:00 到期`.
pub fn notes_text(notes: &[Note]) -> String {
    let english = is_english();
    notes
        .iter()
        .map(|note| match note {
            Note::Plain(text) => text.clone(),
            Note::Credits(balance) => format!("credits {balance}"),
            Note::UnlimitedCredits => tr("credits 无限", "unlimited credits").to_owned(),
            Note::LoginExpires(at) => {
                let stamp = dates::local_stamp_secs(*at);
                if english {
                    format!("Login expires {stamp}")
                } else {
                    format!("登录凭据 {stamp} 到期")
                }
            }
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    // The language is process-wide, so one test owns it.
    #[test]
    fn texts_follow_the_chosen_language() {
        choose(Some(Lang::Zh));
        assert_eq!(tr("额度", "Quota"), "额度");
        assert_eq!(ago(unix_ms()), "刚刚");
        assert_eq!(ago(unix_ms() - 180_000.0), "3 分钟前");
        let error = Text::new("未登录", "signed out");
        assert_eq!(error.get(), "未登录");
        assert_eq!(Text::from("HTTP 500").get(), "HTTP 500");
        for (zh, en) in labels() {
            assert_eq!(zh, en.0, "{}", en.1);
        }
        for (reset, zh, _) in resets() {
            assert_eq!(reset_text(&reset, NOW), zh);
        }
        assert_eq!(notes_text(&notes()), "Plus · credits 0 · credits 无限");

        choose(Some(Lang::En));
        assert_eq!(tr("额度", "Quota"), "Quota");
        assert_eq!(ago(unix_ms()), "just now");
        assert_eq!(ago(unix_ms() - 180_000.0), "3 min ago");
        assert_eq!(ago(unix_ms() - 7_200_000.0), "2 h ago");
        assert_eq!(error.get(), "signed out");
        for (_, en) in labels() {
            assert_eq!(window_label(&en.2), en.1);
        }
        for (reset, _, en) in resets() {
            assert_eq!(reset_text(&reset, NOW), en);
        }
        assert_eq!(notes_text(&notes()), "Plus · credits 0 · unlimited credits");
        // Nothing the panel shows for a window keeps a Chinese character.
        for (_, en) in labels() {
            assert!(!window_label(&en.2).chars().any(|c| c > '\u{2e80}'));
        }
    }

    const NOW: i64 = 1_800_000_000;

    fn metric(window: Window) -> Metric {
        Metric::new(window, Some(50.0), Reset::Unknown)
    }

    /// (Chinese label, (it again, English label, metric)), worked out in
    /// the language chosen when called.
    fn labels() -> Vec<(String, (String, &'static str, Metric))> {
        let mut third_party = metric(Window::FiveHour);
        third_party.group = Some("3P".to_owned());
        let mut claude_week = metric(Window::Weekly);
        claude_week.scope = Some("(all models)".to_owned());
        [
            (metric(Window::Session), "会话", "Session"),
            (third_party, "3P 5 小时", "3P 5 hours"),
            (metric(Window::Rolling), "滚动窗口", "Rolling window"),
            (metric(Window::Daily), "今日额度", "Today"),
            (
                claude_week,
                "本周额度 (all models)",
                "This week (all models)",
            ),
            (metric(Window::Monthly), "本月额度", "This month"),
            (metric(Window::Unspecified), "额度", "Quota"),
            (metric(Window::Minutes(1440)), "1 天", "1 day"),
            (metric(Window::Minutes(120)), "2 小时", "2 hours"),
            (metric(Window::Minutes(30)), "30 分钟", "30 minutes"),
            (
                metric(Window::Product("Grok Build".to_owned())),
                "Grok Build",
                "Grok Build",
            ),
        ]
        .into_iter()
        .map(|(metric, zh, en)| (window_label(&metric), (zh.to_owned(), en, metric)))
        .collect()
    }

    fn resets() -> Vec<(Reset, &'static str, &'static str)> {
        vec![
            (Reset::Unknown, "", ""),
            (
                Reset::In(NOW + 2 * 86_400 + 15 * 3600 + 60),
                "2 天 15 小时后重置",
                "resets in 2d 15h",
            ),
            (
                Reset::In(NOW + 3 * 3600 + 59),
                "3 小时后重置",
                "resets in 3h",
            ),
            (Reset::In(NOW + 30), "1 分钟后重置", "resets in 1m"),
            (Reset::In(NOW - 5), "即将重置", "resetting"),
            (
                Reset::Said("Dec 2 3:10pm".to_owned()),
                "重置 Dec 2 3:10pm",
                "resets Dec 2 3:10pm",
            ),
            (Reset::RateLimited, "已限流", "rate limited"),
            (Reset::Exhausted, "已用完", "used up"),
            (Reset::NotApplicable, "当前不适用", "not applicable"),
        ]
    }

    fn notes() -> Vec<Note> {
        vec![
            Note::Plain("Plus".to_owned()),
            Note::Credits("0".to_owned()),
            Note::UnlimitedCredits,
        ]
    }
}
