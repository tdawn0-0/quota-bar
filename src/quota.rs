//! Quota collectors: each source runs its CLI or API and returns what it
//! read as data. Nothing here is display text: `i18n` says it in the
//! panel's language when it is shown, so a language switch, the passing of
//! time, or a label change never leaves stale or mixed words behind.

use std::future::Future;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nsh_core::prelude::{HttpRequest, blocking, fetch};
use nsh_core::time::unix_ms;
use serde_json::{Value, json};

use crate::dates::{parse_rfc3339, rfc3339_ms};
use crate::i18n::Text;

/// What span of time (or which product) a quota window covers.
#[derive(Clone, Debug, PartialEq)]
pub enum Window {
    /// Claude Code's session, a five-hour window.
    Session,
    FiveHour,
    /// OpenCode Go's rolling window.
    Rolling,
    Daily,
    Weekly,
    Monthly,
    /// A window of another length, in minutes (Codex reports any length).
    Minutes(i64),
    /// An allowance with no stated period.
    Unspecified,
    /// One product's share of a shared allowance (`Grok Build`).
    Product(String),
    /// A window name the provider sent that this app does not know.
    Other(String),
}

impl Window {
    /// The short window of the menu bar's top line: five-hour, session or
    /// rolling.
    pub fn is_short(&self) -> bool {
        matches!(self, Self::Session | Self::FiveHour | Self::Rolling)
    }

    /// The window of the menu bar's bottom line.
    pub fn is_weekly(&self) -> bool {
        matches!(self, Self::Weekly)
    }

    /// A window `minutes` long, by its name when it has one.
    pub fn of_minutes(minutes: i64) -> Self {
        match minutes {
            300 => Self::FiveHour,
            10_080 => Self::Weekly,
            minutes => Self::Minutes(minutes.max(1)),
        }
    }
}

/// When a window comes back, or why it will not.
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reset {
    /// The provider did not say.
    #[default]
    Unknown,
    /// At this Unix time, said as a countdown (`2 天 15 小时后重置`).
    In(i64),
    /// At this Unix time, said as a local date (`重置 11-16 08:00`).
    At(i64),
    /// The provider's own words for the time (`Dec 2 3:10pm`).
    Said(String),
    /// The provider is refusing requests until it resets.
    RateLimited,
    /// Nothing is left until it resets.
    Exhausted,
    /// The window does not apply to this account.
    NotApplicable,
}

/// One quota window of a source.
#[derive(Clone, Debug, PartialEq)]
pub struct Metric {
    pub window: Window,
    /// The model group it belongs to, shown before the window (`3P`).
    pub group: Option<String>,
    /// What it covers, in the provider's words, shown after the window
    /// (`(all models)`).
    pub scope: Option<String>,
    /// Remaining percent, 0–100. `None` when the window does not apply.
    pub remaining: Option<f64>,
    pub reset: Reset,
}

impl Metric {
    pub fn new(window: Window, remaining: Option<f64>, reset: Reset) -> Self {
        Self {
            window,
            group: None,
            scope: None,
            remaining,
            reset,
        }
    }
}

/// One item of a card's final line.
#[derive(Clone, Debug, PartialEq)]
pub enum Note {
    /// Shown as is: a plan's name (`Plus`, `SuperGrok`) or a balance in the
    /// provider's words (`AI credits 1200`).
    Plain(String),
    /// A credit balance (`credits 12`).
    Credits(String),
    UnlimitedCredits,
    /// When the stored login expires, in Unix seconds.
    LoginExpires(i64),
}

/// What a collector read: its windows and its notes, or why it could not.
type Collected = Result<(Vec<Metric>, Vec<Note>), Text>;

/// Remaining percent from a used one.
fn left(used: f64) -> f64 {
    (100.0 - used).max(0.0)
}

/// Everything the panel and the menu bar need about one tool.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Source {
    /// Two-letter label used in the menu bar.
    pub short: &'static str,
    pub title: String,
    pub metrics: Vec<Metric>,
    pub notes: Vec<Note>,
    /// Why the last fetch failed. The metrics may still be the ones before.
    pub error: Option<Text>,
}

impl Source {
    pub fn empty(short: &'static str, title: &str) -> Self {
        Self {
            short,
            title: title.to_owned(),
            ..Self::default()
        }
    }

    /// A source from what its collector read.
    fn collected(short: &'static str, title: &str, collected: Collected) -> Self {
        let mut source = Self::empty(short, title);
        match collected {
            Ok((metrics, notes)) => {
                source.metrics = metrics;
                source.notes = notes;
            }
            Err(error) => source.error = Some(error),
        }
        source
    }

    /// The tightest remaining window, which is what runs out first.
    pub fn headline(&self) -> Option<f64> {
        self.metrics
            .iter()
            .filter_map(|m| m.remaining)
            .reduce(f64::min)
    }
}

// --------------------------------------------------------------- providers

/// One source the app knows how to read.
pub struct Provider {
    /// Stable id in the config file; it never changes.
    pub id: &'static str,
    /// Two-letter label used in the menu bar.
    pub short: &'static str,
    pub title: &'static str,
    pub kind: Kind,
    /// Whether the tool shows up on this machine, so a missing one starts
    /// hidden instead of showing an error.
    pub detect: fn() -> bool,
}

/// How a provider gets its numbers.
pub enum Kind {
    /// Runs a CLI, which blocks its thread until it answers.
    Blocking(fn() -> Source),
    /// Fetches over the network.
    Async(fn() -> Pin<Box<dyn Future<Output = Source>>>),
}

/// Every provider in the order the menu bar and the panel show them. Adding
/// one here is all it takes for the config file and the menu to know it.
pub const PROVIDERS: &[Provider] = &[
    Provider {
        id: "antigravity",
        short: "ag",
        title: "Antigravity",
        kind: Kind::Blocking(antigravity),
        detect: || program_exists("agy"),
    },
    Provider {
        id: "claude",
        short: "cc",
        title: "Claude Code",
        kind: Kind::Blocking(claude),
        detect: || program_exists("claude"),
    },
    Provider {
        id: "codex",
        short: "cx",
        title: "Codex",
        kind: Kind::Async(|| Box::pin(codex())),
        detect: || codex_home().join("auth.json").is_file() || program_exists("codex"),
    },
    Provider {
        id: "grok",
        short: "gk",
        title: "Grok Build",
        kind: Kind::Async(|| Box::pin(grok())),
        detect: || grok_home().join("auth.json").is_file(),
    },
    Provider {
        id: "grokbot",
        short: "gb",
        title: "Grok Bot",
        kind: Kind::Async(|| Box::pin(grok_bot())),
        // Only the file: reading the token runs `sqlite3`, which must not
        // block the engine thread at startup.
        detect: || cursor_state_db().is_file(),
    },
    Provider {
        id: "opencode",
        short: "oc",
        title: "OpenCode Go",
        kind: Kind::Async(|| Box::pin(opencode())),
        detect: || program_exists("opencode"),
    },
];

impl Provider {
    pub fn detected(&self) -> bool {
        (self.detect)()
    }

    pub fn by_short(short: &str) -> Option<&'static Self> {
        PROVIDERS.iter().find(|provider| provider.short == short)
    }

    /// Its place in the menu bar and the panel.
    pub fn position(short: &str) -> usize {
        PROVIDERS
            .iter()
            .position(|provider| provider.short == short)
            .unwrap_or(usize::MAX)
    }
}

// ------------------------------------------------------------------ helpers

fn run(program: &str, args: &[&str]) -> Result<String, Text> {
    // A CLI that hung (a network stall, an update prompt, an interactive
    // login) must not leave the app busy forever.
    let mut child = command(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| Text::plain(format!("{program}: {e}")))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let out = stdout.map(|mut out| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = std::io::copy(&mut out, &mut bytes);
            bytes
        })
    });
    let err = stderr.map(|mut err| {
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let _ = std::io::copy(&mut err, &mut bytes);
            bytes
        })
    });
    let deadline = Instant::now() + CLI_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() < deadline => {
                std::thread::sleep(Duration::from_millis(25));
            }
            Ok(None) => {
                let _ = child.kill();
                let _ = child.wait();
                let secs = CLI_TIMEOUT.as_secs();
                return Err(Text::new(
                    format!("{program}: 超时未响应（{secs} 秒）"),
                    format!("{program}: timed out ({secs} s)"),
                ));
            }
            Err(error) => return Err(Text::plain(format!("{program}: {error}"))),
        }
    };
    let stdout = out
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let stderr = err
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if !status.success() {
        let detail = String::from_utf8_lossy(&stderr);
        let line = detail.lines().last().unwrap_or("").trim().to_owned();
        return Err(Text::plain(format!(
            "{program}: exited {}{}",
            status.code().map(|c| c.to_string()).unwrap_or_default(),
            if line.is_empty() {
                String::new()
            } else {
                format!(" ({line})")
            }
        )));
    }
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn home(relative: &str) -> String {
    let dir = std::env::var("HOME").unwrap_or_default();
    format!("{dir}/{relative}")
}

/// A CLI ready to run: no color, and a `PATH` that also holds the usual
/// install locations. A GUI app started from Finder or as a login item gets
/// launchd's `/usr/bin:/bin:/usr/sbin:/sbin`, where an npm launcher's
/// `#!/usr/bin/env node` finds no `node`.
fn command(program: &str) -> Command {
    let mut command = Command::new(program);
    command.env("NO_COLOR", "1");
    let mut dirs = Vec::new();
    // A program given by path (`CODEX_BIN`) may need its own siblings.
    if let Some(parent) = std::path::Path::new(program)
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        dirs.push(parent.to_path_buf());
    }
    dirs.extend(search_dirs());
    if let Ok(path) = std::env::join_paths(dedup(dirs)) {
        command.env("PATH", path);
    }
    command
}

/// Where CLIs are looked for, in order: the usual install locations that
/// exist on this machine, then the inherited `PATH`, then the system dirs.
fn search_dirs() -> Vec<PathBuf> {
    let home = std::env::var_os("HOME")
        .filter(|home| !home.is_empty())
        .map(PathBuf::from);
    search_dirs_in(home.as_deref(), std::env::var_os("PATH"))
}

fn search_dirs_in(home: Option<&Path>, path: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(home) = home {
        for relative in [
            ".local/bin",
            ".opencode/bin",
            ".claude/local",
            ".npm-global/bin",
            ".bun/bin",
            ".volta/bin",
            ".local/share/pnpm",
            "Library/pnpm",
            ".local/share/fnm/aliases/default/bin",
            "Library/Application Support/fnm/aliases/default/bin",
            ".local/share/mise/shims",
            ".asdf/shims",
            ".cargo/bin",
        ] {
            dirs.push(home.join(relative));
        }
        dirs.extend(nvm_bins(home));
    }
    for dir in ["/opt/homebrew/bin", "/usr/local/bin"] {
        dirs.push(PathBuf::from(dir));
    }
    let mut dirs: Vec<PathBuf> = dirs.into_iter().filter(|dir| dir.is_dir()).collect();
    if let Some(path) = path {
        dirs.extend(std::env::split_paths(&path));
    }
    for dir in ["/usr/bin", "/bin", "/usr/sbin", "/sbin"] {
        dirs.push(PathBuf::from(dir));
    }
    dedup(dirs)
}

/// nvm's node versions, newest first: a CLI installed with `npm i -g` lives
/// beside the node it was installed with.
fn nvm_bins(home: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(home.join(".nvm/versions/node")) else {
        return Vec::new();
    };
    let mut versions: Vec<(Vec<u64>, PathBuf)> = entries
        .filter_map(Result::ok)
        .map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            let version = name
                .trim_start_matches('v')
                .split('.')
                .map(|part| part.parse().unwrap_or(0))
                .collect();
            (version, entry.path().join("bin"))
        })
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    versions.into_iter().map(|(_, bin)| bin).collect()
}

fn dedup(dirs: Vec<PathBuf>) -> Vec<PathBuf> {
    let mut seen = std::collections::HashSet::new();
    dirs.into_iter()
        .filter(|dir| !dir.as_os_str().is_empty() && seen.insert(dir.clone()))
        .collect()
}

/// The CLI's full path, searched the way [`command`] sets `PATH`. `None`
/// when it is not installed.
fn find_program(name: &str) -> Option<String> {
    search_dirs()
        .into_iter()
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
        .map(|candidate| candidate.to_string_lossy().into_owned())
}

fn program(name: &str) -> String {
    find_program(name).unwrap_or_else(|| name.to_owned())
}

fn program_exists(name: &str) -> bool {
    find_program(name).is_some()
}

/// An RFC 3339 reset time as a countdown; unknown when it does not parse.
fn reset_in(timestamp: &str) -> Reset {
    parse_rfc3339(timestamp).map_or(Reset::Unknown, Reset::In)
}

/// An RFC 3339 reset time as a local date; unknown when it does not parse.
fn reset_at(timestamp: &str) -> Reset {
    parse_rfc3339(timestamp).map_or(Reset::Unknown, Reset::At)
}

/// Antigravity's window names.
fn antigravity_window(window: &str) -> Window {
    match window {
        "weekly" => Window::Weekly,
        "5h" => Window::FiveHour,
        "rolling" => Window::Rolling,
        "monthly" => Window::Monthly,
        other => Window::Other(other.to_owned()),
    }
}

// ------------------------------------------------------------- antigravity

pub fn antigravity() -> Source {
    Source::collected("ag", "Antigravity", collect_antigravity())
}

fn collect_antigravity() -> Collected {
    let agy = program("agy");
    let quota = run(&agy, &["-p", "/quota", "--output-format", "json"])?;
    let quota: Value =
        serde_json::from_str(&quota).map_err(|e| Text::plain(format!("agy: {e}")))?;
    let metrics = antigravity_from_quota(&quota)?;
    let notes = run(&agy, &["-p", "/credits", "--output-format", "json"])
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|value| antigravity_credits(&value))
        .into_iter()
        .collect();
    Ok((metrics, notes))
}

/// `agy /quota`'s answer as quota windows. Gemini buckets stand alone; the
/// third-party model group is marked `3P`.
fn antigravity_from_quota(quota: &Value) -> Result<Vec<Metric>, Text> {
    if quota.get("status").and_then(Value::as_str) != Some("SUCCESS") {
        return Err(Text::plain(format!(
            "agy: status {}",
            quota
                .get("status")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
        )));
    }

    let mut metrics = Vec::new();
    let empty = Vec::new();
    let groups = quota
        .pointer("/command/data/groups")
        .and_then(Value::as_array)
        .unwrap_or(&empty);
    for group in groups {
        let name = group.get("name").and_then(Value::as_str).unwrap_or("");
        let third_party = !name.to_ascii_lowercase().contains("gemini");
        for bucket in group
            .get("buckets")
            .and_then(Value::as_array)
            .unwrap_or(&empty)
        {
            let disabled = bucket
                .get("disabled")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let remaining = bucket
                .get("remaining_fraction")
                .and_then(Value::as_f64)
                .map(|f| f * 100.0);
            let window = bucket.get("window").and_then(Value::as_str).unwrap_or("");
            let reset = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .unwrap_or("");
            let mut metric = if disabled {
                Metric::new(antigravity_window(window), None, Reset::NotApplicable)
            } else {
                Metric::new(antigravity_window(window), remaining, reset_in(reset))
            };
            metric.group = third_party.then(|| "3P".to_owned());
            metrics.push(metric);
        }
    }
    if metrics.is_empty() {
        return Err(Text::new("agy: 没有额度数据", "agy: no quota buckets"));
    }
    Ok(metrics)
}

/// `agy /credits`'s balance as a note.
fn antigravity_credits(value: &Value) -> Option<Note> {
    value
        .pointer("/command/data/remaining_credits")
        .and_then(Value::as_i64)
        .map(|credits| Note::Plain(format!("AI credits {credits}")))
}

// ------------------------------------------------------------------ claude

pub fn claude() -> Source {
    Source::collected("cc", "Claude Code", collect_claude())
}

fn collect_claude() -> Collected {
    let claude = program("claude");
    let text = run(&claude, &["-p", "/usage", "--output-format", "json"])?;
    claude_from_output(&text)
}

/// `claude -p /usage --output-format json`: a JSON envelope whose `result`
/// is the CLI's text summary. Only its `Current …: N% used · resets …`
/// lines are limits.
fn claude_from_output(text: &str) -> Collected {
    let envelope: Value =
        serde_json::from_str(text).map_err(|e| Text::plain(format!("claude: {e}")))?;
    let body = envelope.get("result").and_then(Value::as_str).unwrap_or("");
    if envelope
        .get("is_error")
        .and_then(Value::as_bool)
        .unwrap_or(false)
    {
        return Err(Text::plain(format!("claude: {}", body.trim())));
    }

    let mut metrics = Vec::new();
    for line in body.lines() {
        let line = line.trim();
        let Some(rest) = line.strip_prefix("Current ") else {
            continue;
        };
        let Some((label, detail)) = rest.split_once(':') else {
            continue;
        };
        let used = detail.find('%').and_then(|index| {
            let head = &detail[..index];
            let start = head
                .rfind(|c: char| !c.is_ascii_digit() && c != '.')
                .map(|i| i + 1)
                .unwrap_or(0);
            head[start..].parse::<f64>().ok()
        });
        // `session`, `week (all models)`, `week (Sonnet only)`.
        let (name, scope) = label
            .split_once(' ')
            .map(|(name, scope)| (name, Some(scope.trim().to_owned())))
            .unwrap_or((label, None));
        let window = match name {
            "session" => Window::Session,
            "week" => Window::Weekly,
            "month" => Window::Monthly,
            _ => Window::Other(label.to_owned()),
        };
        let reset = detail
            .split_once("resets ")
            .map(|(_, tail)| {
                let tail = tail.trim();
                let tail = tail.split_once(" (").map(|(head, _)| head).unwrap_or(tail);
                Reset::Said(tail.replace(" at ", " "))
            })
            .unwrap_or_default();
        let mut metric = Metric::new(window, used.map(left), reset);
        if matches!(metric.window, Window::Other(_)) {
            metric.scope = None;
        } else {
            metric.scope = scope;
        }
        metrics.push(metric);
    }
    if metrics.is_empty() {
        return Err(Text::new(
            "claude: 输出里没有额度",
            "claude: no limits in output",
        ));
    }

    let notes = envelope
        .get("credential_expires_at")
        .and_then(Value::as_str)
        .and_then(parse_rfc3339)
        .map(Note::LoginExpires)
        .into_iter()
        .collect();
    Ok((metrics, notes))
}

// -------------------------------------------------------------------- codex

/// Codex's quota as its own CLI reads it: the account's usage endpoint when
/// the stored login still works, otherwise the CLI's app server, which can
/// refresh that login without starting a model turn.
pub async fn codex() -> Source {
    let collected = match fetch_codex().await {
        Ok(outcome) => Ok(outcome),
        Err(failure) if failure.use_cli => {
            let cli = match blocking(collect_codex_cli).await {
                Ok(outcome) => outcome,
                Err(error) => Err(Text::plain(format!("codex: {error}"))),
            };
            cli.map_err(|error| {
                Text::new(
                    format!("{}；CLI: {}", failure.message.zh(), error.zh()),
                    format!("{}; CLI: {}", failure.message.en(), error.en()),
                )
            })
        }
        Err(failure) => Err(failure.message),
    };
    Source::collected("cx", "Codex", collected)
}

struct CodexFailure {
    message: Text,
    /// The CLI refreshes a stale login itself, so it is worth a try.
    use_cli: bool,
}

impl CodexFailure {
    fn cli(message: impl Into<Text>) -> Self {
        Self {
            message: message.into(),
            use_cli: true,
        }
    }

    fn other(message: impl Into<Text>) -> Self {
        Self {
            message: message.into(),
            use_cli: false,
        }
    }
}

/// How long a CLI may take before it is killed.
const CLI_TIMEOUT: Duration = Duration::from_secs(25);

const CODEX_USAGE_URL: &str = "https://chatgpt.com/backend-api/wham/usage";

fn codex_signed_out() -> Text {
    Text::new(
        "codex: 未登录（执行 codex login）",
        "codex: not signed in (run codex login)",
    )
}

async fn fetch_codex() -> Result<(Vec<Metric>, Vec<Note>), CodexFailure> {
    let (token, account) = codex_credentials()?;
    let mut request = HttpRequest::get(CODEX_USAGE_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json")
        .header("originator", "codex_cli_rs")
        .header("OpenAI-Beta", "responses=experimental");
    if let Some(account) = account {
        request = request.header("chatgpt-account-id", account);
    }
    let response = fetch(request)
        .await
        .map_err(|e| CodexFailure::other(format!("codex: {e}")))?;
    let status = response.status();
    let body = response.text();
    if status == 401 || status == 403 {
        return Err(CodexFailure::cli(Text::new(
            "codex: 登录已过期（重新执行 codex login）",
            "codex: login expired (run codex login again)",
        )));
    }
    if !(200..300).contains(&status) {
        return Err(CodexFailure::other(format!("codex: HTTP {status}")));
    }
    let value: Value =
        serde_json::from_str(&body).map_err(|e| CodexFailure::other(format!("codex: {e}")))?;
    codex_from_direct(&value).map_err(CodexFailure::other)
}

fn codex_credentials() -> Result<(String, Option<String>), CodexFailure> {
    let path = codex_home().join("auth.json");
    let text = std::fs::read_to_string(&path)
        .map_err(|e| CodexFailure::cli(format!("codex: {}: {e}", path.display())))?;
    let value: Value = serde_json::from_str(&text)
        .map_err(|e| CodexFailure::other(format!("codex: {}: {e}", path.display())))?;
    let Some(tokens) = value.get("tokens").and_then(Value::as_object) else {
        if value
            .get("OPENAI_API_KEY")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.trim().is_empty())
        {
            return Err(CodexFailure::other(Text::new(
                "codex: API key 登录没有 ChatGPT 额度可查",
                "codex: an API key login has no ChatGPT quota",
            )));
        }
        return Err(CodexFailure::cli(codex_signed_out()));
    };
    let token = tokens
        .get("access_token")
        .and_then(Value::as_str)
        .filter(|token| !token.trim().is_empty())
        .ok_or_else(|| CodexFailure::cli(codex_signed_out()))?;
    let account = tokens
        .get("account_id")
        .and_then(Value::as_str)
        .map(str::to_owned);
    Ok((token.to_owned(), account))
}

fn codex_home() -> std::path::PathBuf {
    std::env::var_os("CODEX_HOME")
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(home(".codex")))
}

fn codex_no_quota() -> Text {
    Text::new(
        "codex: 响应里没有额度窗口",
        "codex: no quota windows in the response",
    )
}

fn codex_from_direct(data: &Value) -> Collected {
    let limit = data
        .get("rate_limit")
        .filter(|value| value.is_object())
        .ok_or_else(codex_no_quota)?;
    let limited = limit
        .get("limit_reached")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut metrics = Vec::new();
    for (key, fallback) in [
        ("primary_window", Window::FiveHour),
        ("secondary_window", Window::Weekly),
    ] {
        let Some(window) = limit.get(key).filter(|value| value.is_object()) else {
            continue;
        };
        metrics.push(codex_metric(
            window.get("used_percent").and_then(Value::as_f64),
            window
                .get("limit_window_seconds")
                .and_then(Value::as_i64)
                .map(|seconds| seconds / 60),
            window.get("reset_at").and_then(Value::as_i64),
            limited,
            fallback,
        ));
    }
    if metrics.is_empty() {
        return Err(codex_no_quota());
    }
    Ok((
        metrics,
        codex_notes(
            data.get("plan_type").and_then(Value::as_str),
            data.get("credits"),
        ),
    ))
}

fn codex_from_cli(result: &Value) -> Collected {
    let snapshot = result
        .pointer("/rateLimitsByLimitId/codex")
        .or_else(|| result.get("rateLimits"))
        .filter(|value| value.is_object())
        .ok_or_else(codex_no_quota)?;
    let limited = snapshot
        .get("rateLimitReachedType")
        .is_some_and(|value| !value.is_null());
    let mut metrics = Vec::new();
    for (key, fallback) in [("primary", Window::FiveHour), ("secondary", Window::Weekly)] {
        let Some(window) = snapshot.get(key).filter(|value| value.is_object()) else {
            continue;
        };
        metrics.push(codex_metric(
            window.get("usedPercent").and_then(Value::as_f64),
            window.get("windowDurationMins").and_then(Value::as_i64),
            window.get("resetsAt").and_then(Value::as_i64),
            limited,
            fallback,
        ));
    }
    if metrics.is_empty() {
        return Err(codex_no_quota());
    }
    Ok((
        metrics,
        codex_notes(
            snapshot.get("planType").and_then(Value::as_str),
            snapshot.get("credits"),
        ),
    ))
}

fn codex_metric(
    used: Option<f64>,
    window_minutes: Option<i64>,
    reset_at: Option<i64>,
    limited: bool,
    fallback: Window,
) -> Metric {
    Metric::new(
        window_minutes.map_or(fallback, Window::of_minutes),
        used.map(left),
        if limited {
            Reset::RateLimited
        } else {
            reset_at.map_or(Reset::Unknown, Reset::At)
        },
    )
}

fn codex_notes(plan: Option<&str>, credits: Option<&Value>) -> Vec<Note> {
    let mut notes = Vec::new();
    if let Some(plan) = plan {
        notes.push(Note::Plain(codex_plan(plan)));
    }
    if let Some(credits) = codex_credits(credits) {
        notes.push(credits);
    }
    notes
}

fn codex_plan(plan: &str) -> String {
    match plan {
        "prolite" => "Pro Lite".to_owned(),
        "promax" => "Pro Max".to_owned(),
        other => {
            let mut text = other.replace('_', " ");
            if let Some(first) = text.get_mut(0..1) {
                first.make_ascii_uppercase();
            }
            text
        }
    }
}

fn codex_credits(credits: Option<&Value>) -> Option<Note> {
    let credits = credits?;
    if credits.get("unlimited").and_then(Value::as_bool) == Some(true) {
        return Some(Note::UnlimitedCredits);
    }
    credits
        .get("balance")
        .and_then(Value::as_str)
        .map(|balance| Note::Credits(balance.to_owned()))
}

/// Asks a fresh app server for the same snapshot over JSON-RPC. It never
/// starts a turn; it only initializes, reads the rate limits, and exits.
fn collect_codex_cli() -> Collected {
    let mut child = command(&codex_program())
        .args(["app-server", "--listen", "stdio://"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| format!("codex: {e}"))?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| "codex: app-server stdin".to_owned())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "codex: app-server stdout".to_owned())?;
    let mut reader = BufReader::new(stdout);

    // The app server can wait on the network; a watchdog ends it so a bad
    // login or a dropped connection cannot hold a refresh forever.
    let done = Arc::new(AtomicBool::new(false));
    let timed_out = Arc::new(AtomicBool::new(false));
    let watchdog = {
        let done = Arc::clone(&done);
        let timed_out = Arc::clone(&timed_out);
        std::thread::spawn(move || {
            let deadline = Instant::now() + Duration::from_secs(15);
            while !done.load(Ordering::Relaxed) {
                if Instant::now() >= deadline {
                    timed_out.store(true, Ordering::Relaxed);
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
            let _ = child.kill();
            let _ = child.wait();
        })
    };

    let result = codex_app_server_read(&mut stdin, &mut reader);
    done.store(true, Ordering::Relaxed);
    let _ = watchdog.join();
    if result.is_err() && timed_out.load(Ordering::Relaxed) {
        return Err(Text::new("codex: 查询超时", "codex: query timed out"));
    }
    result
}

fn codex_app_server_read(stdin: &mut ChildStdin, reader: &mut BufReader<ChildStdout>) -> Collected {
    codex_send(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {"clientInfo": {"name": "quota-bar", "version": "0.1.0"}},
        }),
    )?;
    codex_response(reader, 1)?;
    codex_send(stdin, &json!({"jsonrpc": "2.0", "method": "initialized"}))?;
    codex_send(
        stdin,
        &json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "account/rateLimits/read",
            "params": {"excludeResetCreditDetails": true},
        }),
    )?;
    let result = codex_response(reader, 2)?;
    codex_from_cli(&result)
}

fn codex_send(stdin: &mut ChildStdin, value: &Value) -> Result<(), String> {
    writeln!(stdin, "{value}").map_err(|e| format!("codex: app-server: {e}"))?;
    stdin.flush().map_err(|e| format!("codex: app-server: {e}"))
}

fn codex_response(reader: &mut BufReader<ChildStdout>, id: u64) -> Result<Value, Text> {
    let mut line = String::new();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|e| format!("codex: app-server: {e}"))?;
        if read == 0 {
            return Err(Text::new(
                "codex: app-server 提前退出",
                "codex: app-server exited early",
            ));
        }
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value.get("id").and_then(Value::as_u64) != Some(id) {
            continue;
        }
        if let Some(error) = value.get("error") {
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("unknown error");
            return Err(Text::plain(format!("codex: {message}")));
        }
        return Ok(value.get("result").cloned().unwrap_or(Value::Null));
    }
}

fn codex_program() -> String {
    if let Ok(path) = std::env::var("CODEX_BIN")
        && !path.trim().is_empty()
    {
        return path;
    }
    program("codex")
}

// --------------------------------------------------------------------- grok

/// Grok Build's quota, read from the same billing endpoint its CLI uses.
/// `grok usage --json` currently refuses outside the TUI, but the OIDC login
/// in `~/.grok/auth.json` calls the endpoint directly; an expired access
/// token is refreshed with the stored refresh token and written back.
pub async fn grok() -> Source {
    Source::collected("gk", "Grok Build", fetch_grok().await)
}

fn grok_signed_out() -> Text {
    Text::new(
        "grok: 未登录（grok login）",
        "grok: not signed in (grok login)",
    )
}

fn grok_expired() -> Text {
    Text::new(
        "grok: 登录已过期（grok login）",
        "grok: login expired (grok login)",
    )
}

const GROK_BILLING_URL: &str = "https://cli-chat-proxy.grok.com/v1/billing?format=credits";
const GROK_TOKEN_URL: &str = "https://auth.x.ai/oauth2/token";

struct GrokAuth {
    path: std::path::PathBuf,
    entry: String,
    issuer: String,
    client_id: String,
    key: String,
    refresh_token: Option<String>,
}

async fn fetch_grok() -> Collected {
    let mut auth = read_grok_auth()?;
    let (mut status, mut body) = grok_billing(&auth.key).await?;
    if status == 401 || status == 403 {
        refresh_grok(&mut auth).await?;
        (status, body) = grok_billing(&auth.key).await?;
    }
    if status == 401 || status == 403 {
        return Err(grok_expired());
    }
    if !(200..300).contains(&status) {
        return Err(Text::plain(format!("grok: HTTP {status}")));
    }
    let value: Value = serde_json::from_str(&body).map_err(|e| format!("grok: {e}"))?;
    grok_from_billing(&value)
}

fn grok_home() -> std::path::PathBuf {
    std::env::var_os("GROK_HOME")
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(home(".grok")))
}

fn read_grok_auth() -> Result<GrokAuth, Text> {
    let path = grok_home().join("auth.json");
    let text = std::fs::read_to_string(&path).map_err(|e| {
        Text::new(
            format!("grok: {}: {e}（grok login）", path.display()),
            format!("grok: {}: {e} (grok login)", path.display()),
        )
    })?;
    let value: Value =
        serde_json::from_str(&text).map_err(|e| format!("grok: {}: {e}", path.display()))?;
    let entries = value.as_object().ok_or_else(|| {
        Text::new(
            format!("grok: {} 格式不对", path.display()),
            format!("grok: {} is not in the expected format", path.display()),
        )
    })?;

    let mut chosen: Option<(&String, &Value)> = None;
    for (route, entry) in entries {
        let has_key = entry
            .get("key")
            .and_then(Value::as_str)
            .is_some_and(|key| !key.trim().is_empty());
        if !has_key {
            continue;
        }
        let issuer = entry
            .get("oidc_issuer")
            .and_then(Value::as_str)
            .unwrap_or("");
        let created = entry
            .get("create_time")
            .and_then(Value::as_str)
            .unwrap_or("");
        let better = chosen.is_none_or(|(_, old)| {
            let old_issuer = old.get("oidc_issuer").and_then(Value::as_str).unwrap_or("");
            let old_created = old.get("create_time").and_then(Value::as_str).unwrap_or("");
            (issuer == "https://auth.x.ai", created)
                > (old_issuer == "https://auth.x.ai", old_created)
        });
        if better {
            chosen = Some((route, entry));
        }
    }

    let Some((entry, value)) = chosen else {
        return Err(grok_signed_out());
    };
    let key = value
        .get("key")
        .and_then(Value::as_str)
        .ok_or_else(grok_signed_out)?
        .to_owned();
    Ok(GrokAuth {
        path,
        entry: entry.clone(),
        issuer: value
            .get("oidc_issuer")
            .and_then(Value::as_str)
            .unwrap_or("https://auth.x.ai")
            .to_owned(),
        client_id: value
            .get("oidc_client_id")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_owned(),
        refresh_token: value
            .get("refresh_token")
            .and_then(Value::as_str)
            .map(str::to_owned),
        key,
    })
}

async fn grok_billing(token: &str) -> Result<(u16, String), String> {
    let request = HttpRequest::get(GROK_BILLING_URL)
        .header("Authorization", format!("Bearer {token}"))
        .header("Accept", "application/json");
    let response = fetch(request).await.map_err(|e| format!("grok: {e}"))?;
    Ok((response.status(), response.text()))
}

async fn refresh_grok(auth: &mut GrokAuth) -> Result<(), Text> {
    let Some(refresh) = auth.refresh_token.clone() else {
        return Err(grok_expired());
    };
    if auth.issuer != "https://auth.x.ai" || auth.client_id.is_empty() {
        return Err(grok_expired());
    }
    let body = format!(
        "grant_type=refresh_token&refresh_token={}&client_id={}",
        url_encode(&refresh),
        url_encode(&auth.client_id)
    );
    let request = HttpRequest::post(GROK_TOKEN_URL, body)
        .header("Content-Type", "application/x-www-form-urlencoded")
        .header("Accept", "application/json");
    let response = fetch(request).await.map_err(|e| {
        Text::new(
            format!("grok: 刷新登录: {e}"),
            format!("grok: refreshing the login: {e}"),
        )
    })?;
    let status = response.status();
    let text = response.text();
    if !(200..300).contains(&status) {
        return Err(Text::new(
            format!("grok: 刷新登录失败（HTTP {status}）"),
            format!("grok: refreshing the login failed (HTTP {status})"),
        ));
    }
    let value: Value = serde_json::from_str(&text).map_err(|e| {
        Text::new(
            format!("grok: 刷新登录: {e}"),
            format!("grok: refreshing the login: {e}"),
        )
    })?;
    let access = value
        .get("access_token")
        .and_then(Value::as_str)
        .ok_or_else(|| {
            Text::new(
                "grok: 刷新登录没有返回 token",
                "grok: the login refresh returned no token",
            )
        })?;
    let refresh = value.get("refresh_token").and_then(Value::as_str);
    let expires_in = value.get("expires_in").and_then(Value::as_i64);
    save_grok_auth(&auth.path, &auth.entry, access, refresh, expires_in)?;
    auth.key = access.to_owned();
    if let Some(refresh) = refresh {
        auth.refresh_token = Some(refresh.to_owned());
    }
    Ok(())
}

/// Writes the refreshed login back to the CLI's `auth.json`, so the CLI stays
/// signed in too (a refresh can rotate the refresh token).
fn save_grok_auth(
    path: &std::path::Path,
    entry: &str,
    access: &str,
    refresh: Option<&str>,
    expires_in: Option<i64>,
) -> Result<(), Text> {
    let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let mut value: Value =
        serde_json::from_str(&text).map_err(|e| format!("{}: {e}", path.display()))?;
    let entry = value
        .get_mut(entry)
        .and_then(Value::as_object_mut)
        .ok_or_else(|| {
            Text::new(
                "auth.json 里找不到登录条目",
                "auth.json has no such login entry",
            )
        })?;
    entry.insert("key".to_owned(), json!(access));
    if let Some(refresh) = refresh {
        entry.insert("refresh_token".to_owned(), json!(refresh));
    }
    if let Some(seconds) = expires_in {
        let at = unix_ms() as i64 + seconds.saturating_mul(1000);
        entry.insert("expires_at".to_owned(), json!(rfc3339_ms(at.max(0) as u64)));
    }
    let text = serde_json::to_string_pretty(&value).map_err(|e| e.to_string())? + "\n";
    Ok(write_private(path, &text)?)
}

/// Replaces `path` with `text` atomically. The temporary file is made
/// owner-only from the start, so the tokens are never readable by others,
/// and is named per write, so two writes in one process cannot collide.
fn write_private(path: &std::path::Path, text: &str) -> Result<(), String> {
    static WRITES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let name = path
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    let temp = path.with_file_name(format!(
        ".{name}.quota-bar.{}.{}",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let written = options
        .open(&temp)
        .and_then(|mut file| {
            file.write_all(text.as_bytes())?;
            file.sync_all()
        })
        .and_then(|()| std::fs::rename(&temp, path));
    if let Err(error) = written {
        let _ = std::fs::remove_file(&temp);
        return Err(format!("{}: {error}", path.display()));
    }
    Ok(())
}

fn url_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char);
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn grok_from_billing(data: &Value) -> Collected {
    let config = data
        .get("config")
        .filter(|value| value.is_object())
        .ok_or_else(grok_no_quota)?;
    let period = config
        .get("currentPeriod")
        .filter(|value| value.is_object());
    let window = match period
        .and_then(|period| period.get("type"))
        .and_then(Value::as_str)
    {
        Some("USAGE_PERIOD_TYPE_WEEKLY") => Window::Weekly,
        Some("USAGE_PERIOD_TYPE_MONTHLY") => Window::Monthly,
        Some("USAGE_PERIOD_TYPE_DAILY") => Window::Daily,
        _ => Window::Unspecified,
    };
    let mut metrics = Vec::new();
    if let Some(used) = config.get("creditUsagePercent").and_then(Value::as_f64) {
        let reset = period
            .and_then(|period| period.get("end"))
            .and_then(Value::as_str)
            .map(reset_in)
            .unwrap_or_default();
        metrics.push(Metric::new(window, Some(left(used)), reset));
    }
    if let Some(products) = config.get("productUsage").and_then(Value::as_array) {
        for product in products {
            let Some(used) = product.get("usagePercent").and_then(Value::as_f64) else {
                continue;
            };
            let name = product
                .get("product")
                .and_then(Value::as_str)
                .unwrap_or("Grok");
            metrics.push(Metric::new(
                Window::Product(grok_product(name)),
                Some(left(used)),
                Reset::Unknown,
            ));
        }
    }
    if metrics.is_empty() {
        return Err(grok_no_quota());
    }
    Ok((metrics, Vec::new()))
}

fn grok_no_quota() -> Text {
    Text::new(
        "grok: 响应里没有额度窗口",
        "grok: no quota windows in the response",
    )
}

fn grok_product(name: &str) -> String {
    match name.to_ascii_lowercase().as_str() {
        "grokbuild" => "Grok Build".to_owned(),
        "grokchat" => "Grok Chat".to_owned(),
        _ => name.to_owned(),
    }
}

// ----------------------------------------------------------------- grok bot

/// Grok Bot is Cursor's product: its app signs in through Cursor, and
/// Cursor's dashboard reports the weekly allowance. The token is the Cursor
/// app's login, read from its local state database.
pub async fn grok_bot() -> Source {
    Source::collected("gb", "Grok Bot", fetch_grok_bot().await)
}

fn cursor_signed_out() -> Text {
    Text::new(
        "grok bot: Cursor 未登录（打开 Cursor 登录）",
        "grok bot: Cursor is signed out (sign in in Cursor)",
    )
}

const GROK_BOT_USAGE_URL: &str =
    "https://api2.cursor.sh/aiserver.v1.DashboardService/GetSandUsageStatus";

async fn fetch_grok_bot() -> Collected {
    // `sqlite3` is a subprocess: keep it off the engine thread.
    let token = blocking(cursor_access_token)
        .await
        .map_err(|e| Text::plain(format!("grok bot: {e}")))??;
    let request = HttpRequest::post(GROK_BOT_USAGE_URL, "{}")
        .header("Authorization", format!("Bearer {token}"))
        .header("Content-Type", "application/json")
        .header("Connect-Protocol-Version", "1")
        .header("x-cursor-client-type", "grok-bot")
        .header("x-ghost-mode", "true");
    let response = fetch(request).await.map_err(|e| format!("grok bot: {e}"))?;
    let status = response.status();
    let body = response.text();
    if status == 401 || status == 403 {
        return Err(Text::new(
            "grok bot: Cursor 登录已过期（打开 Cursor 登录）",
            "grok bot: the Cursor login expired (sign in in Cursor)",
        ));
    }
    if !(200..300).contains(&status) {
        return Err(Text::plain(format!("grok bot: HTTP {status}")));
    }
    let value: Value = serde_json::from_str(&body).map_err(|e| format!("grok bot: {e}"))?;
    grok_bot_from_usage(&value)
}

fn cursor_access_token() -> Result<String, Text> {
    let path = cursor_state_db();
    if !path.is_file() {
        return Err(Text::new(
            format!("grok bot: {} 不存在（打开 Cursor 登录）", path.display()),
            format!(
                "grok bot: {} does not exist (sign in in Cursor)",
                path.display()
            ),
        ));
    }
    let path = path.to_string_lossy();
    let text = run(
        &program("sqlite3"),
        &[
            "-readonly",
            "-noheader",
            path.as_ref(),
            "select value from ItemTable where key='cursorAuth/accessToken';",
        ],
    )
    .map_err(|e| {
        Text::new(
            format!("grok bot: 读取 Cursor 登录: {}", e.zh()),
            format!("grok bot: reading the Cursor login: {}", e.en()),
        )
    })?;
    let text = text.trim();
    if text.is_empty() {
        return Err(cursor_signed_out());
    }
    let token =
        serde_json::from_str::<String>(text).unwrap_or_else(|_| text.trim_matches('"').to_owned());
    if token.trim().is_empty() {
        return Err(cursor_signed_out());
    }
    Ok(token)
}

fn cursor_state_db() -> std::path::PathBuf {
    if let Some(path) = std::env::var_os("CURSOR_STATE_VSCDB").filter(|path| !path.is_empty()) {
        return std::path::PathBuf::from(path);
    }
    default_cursor_state_db()
}

#[cfg(target_os = "macos")]
fn default_cursor_state_db() -> std::path::PathBuf {
    std::path::PathBuf::from(home(
        "Library/Application Support/Cursor/User/globalStorage/state.vscdb",
    ))
}

#[cfg(target_os = "linux")]
fn default_cursor_state_db() -> std::path::PathBuf {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .filter(|path| !path.is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from(home(".config")));
    base.join("Cursor/User/globalStorage/state.vscdb")
}

fn grok_bot_from_usage(data: &Value) -> Collected {
    if data
        .get("usesPooledEnterpriseAllowance")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return Err(Text::new(
            "grok bot: 企业共享额度，没有个人周额度",
            "grok bot: a pooled enterprise allowance has no personal weekly quota",
        ));
    }
    if data.get("hasNonZeroIncludedLimit").and_then(Value::as_bool) == Some(false) {
        return Err(Text::new(
            "grok bot: 当前套餐没有个人周额度",
            "grok bot: this plan has no personal weekly quota",
        ));
    }
    let used = data
        .get("usagePercent")
        .and_then(Value::as_f64)
        .ok_or_else(|| Text::plain("grok bot: no usagePercent in the response"))?;
    let available = data
        .get("hasAvailableUsage")
        .and_then(Value::as_bool)
        .unwrap_or(true);
    let reset = if available {
        data.get("nextResetTimestampUtc")
            .and_then(Value::as_str)
            .map(reset_in)
            .unwrap_or_default()
    } else {
        Reset::Exhausted
    };
    let notes = data
        .get("grokPlanLabel")
        .and_then(Value::as_str)
        .filter(|plan| !plan.is_empty())
        .map(|plan| Note::Plain(plan.to_owned()))
        .into_iter()
        .collect();
    Ok((
        vec![Metric::new(Window::Weekly, Some(left(used)), reset)],
        notes,
    ))
}

// ---------------------------------------------------------------- opencode

pub async fn opencode() -> Source {
    Source::collected("oc", "OpenCode Go", fetch_opencode().await)
}

async fn fetch_opencode() -> Collected {
    // `opencode auth export` is a subprocess: keep it off the engine thread.
    let key = blocking(opencode_key)
        .await
        .map_err(|e| Text::plain(format!("opencode: {e}")))??;
    let request = HttpRequest::get("https://opencode.ai/zen/go/v1/usage")
        .header("Authorization", format!("Bearer {key}"))
        .header("Accept", "application/json");
    let response = fetch(request).await.map_err(|e| format!("opencode: {e}"))?;
    let status = response.status();
    let body = response.text();
    if status == 401 {
        return Err(Text::new(
            "opencode: key 无效（401），重新执行 opencode auth login",
            "opencode: invalid key (401), run opencode auth login again",
        ));
    }
    if status == 403 {
        return Err(Text::new(
            "opencode: key 没有额度接口权限（403）",
            "opencode: the key may not read usage (403)",
        ));
    }
    if !(200..300).contains(&status) {
        return Err(Text::plain(format!("opencode: HTTP {status}")));
    }
    let value: Value = serde_json::from_str(&body).map_err(|e| format!("opencode: {e}"))?;
    opencode_from_usage(&value)
}

/// `GET /zen/go/v1/usage`: each window's `percent` is the share used.
fn opencode_from_usage(value: &Value) -> Collected {
    let mut metrics = Vec::new();
    for (key, name) in [
        ("rolling", Window::Rolling),
        ("weekly", Window::Weekly),
        ("monthly", Window::Monthly),
    ] {
        let Some(window) = value.pointer(&format!("/usage/{key}")) else {
            continue;
        };
        let used = window.get("percent").and_then(Value::as_f64);
        let limited = window.get("status").and_then(Value::as_str) == Some("rate-limited");
        let reset = if limited {
            Reset::RateLimited
        } else {
            window
                .get("resetsAt")
                .and_then(Value::as_str)
                .map(reset_at)
                .unwrap_or_default()
        };
        metrics.push(Metric::new(name, used.map(left), reset));
    }
    if metrics.is_empty() {
        return Err(Text::new(
            "opencode: 响应里没有额度窗口",
            "opencode: no windows in the response",
        ));
    }
    Ok((metrics, Vec::new()))
}

fn opencode_key() -> Result<String, Text> {
    if let Ok(key) = std::env::var("OPENCODE_GO_KEY")
        && !key.trim().is_empty()
    {
        return Ok(key.trim().to_owned());
    }
    let exported = run(&program("opencode"), &["auth", "export"])?;
    let creds: Value =
        serde_json::from_str(&exported).map_err(|e| format!("opencode auth: {e}"))?;
    opencode_key_from_export(&creds).ok_or_else(|| {
        Text::new(
            "opencode: 没有可用的 key（opencode auth login 或设置 OPENCODE_GO_KEY）",
            "opencode: no key (opencode auth login, or set OPENCODE_GO_KEY)",
        )
    })
}

/// The first OpenCode API key in `opencode auth export`'s list.
fn opencode_key_from_export(creds: &Value) -> Option<String> {
    let empty = Vec::new();
    for cred in creds.as_array().unwrap_or(&empty) {
        let integration = cred
            .get("integrationID")
            .and_then(Value::as_str)
            .unwrap_or("");
        if !integration.contains("opencode") {
            continue;
        }
        let value = cred.get("value").unwrap_or(&Value::Null);
        if value.get("type").and_then(Value::as_str) != Some("key") {
            continue;
        }
        if let Some(key) = value.get("key").and_then(Value::as_str) {
            return Some(key.to_owned());
        }
    }
    None
}

/// The newest release tag on GitHub, for the update hint.
pub async fn latest_release() -> Result<String, String> {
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
pub fn is_newer(tag: &str, current: &str) -> bool {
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

    const NOW: i64 = 1_800_000_000;

    fn at(offset_secs: i64) -> String {
        rfc3339_ms(((NOW + offset_secs) * 1000) as u64)
    }

    fn metric(window: Window, remaining: Option<f64>, reset: Reset) -> Metric {
        Metric::new(window, remaining, reset)
    }

    #[test]
    fn reset_times_keep_the_instant_not_words() {
        assert_eq!(reset_in(&at(3600)), Reset::In(NOW + 3600));
        assert_eq!(reset_at(&at(3600)), Reset::At(NOW + 3600));
        assert_eq!(reset_in("garbage"), Reset::Unknown);
        assert_eq!(reset_at(""), Reset::Unknown);
    }

    #[test]
    fn windows_of_known_lengths_get_their_names() {
        assert_eq!(Window::of_minutes(300), Window::FiveHour);
        assert_eq!(Window::of_minutes(10_080), Window::Weekly);
        assert_eq!(Window::of_minutes(1440), Window::Minutes(1440));
        assert_eq!(Window::of_minutes(0), Window::Minutes(1));
        assert!(Window::Session.is_short() && Window::Rolling.is_short());
        assert!(!Window::Product("Grok Build".to_owned()).is_short());
        assert!(Window::Weekly.is_weekly() && !Window::Monthly.is_weekly());
    }

    #[test]
    fn release_tags_compare_as_numbers() {
        assert!(is_newer("v1.2.0", "1.0.0"));
        assert!(is_newer("1.0.10", "1.0.9"));
        assert!(is_newer("v2", "1.9.9"));
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(!is_newer("v1.0", "1.0.0"));
        assert!(!is_newer("0.9.9", "1.0.0"));
    }

    fn claude_output(result: &str, is_error: bool) -> String {
        json!({
            "type": "result",
            "is_error": is_error,
            "result": result,
            "credential_expires_at": "2026-12-09T08:00:00.000Z",
        })
        .to_string()
    }

    #[test]
    fn claude_usage_reads_the_current_limits_only() {
        let text = claude_output(
            "You are currently using your subscription to power your Claude Code usage\n\n\
             Current session: 26% used · resets Dec 2 at 3:10pm (Asia/Singapore)\n\
             Current week (all models): 97.5% used · resets Dec 2 at 1pm (Asia/Singapore)\n\n\
             What's contributing to your usage?\n\
             Last 24h · 198 requests · 2 sessions\n  \
             77%  Start fresh when you switch tasks · run /clear\n",
            false,
        );
        let (metrics, notes) = claude_from_output(&text).unwrap();
        assert_eq!(
            metrics,
            vec![
                metric(
                    Window::Session,
                    Some(74.0),
                    Reset::Said("Dec 2 3:10pm".to_owned())
                ),
                Metric {
                    scope: Some("(all models)".to_owned()),
                    ..metric(
                        Window::Weekly,
                        Some(2.5),
                        Reset::Said("Dec 2 1pm".to_owned())
                    )
                },
            ]
        );
        assert_eq!(
            notes,
            vec![Note::LoginExpires(
                parse_rfc3339("2026-12-09T08:00:00Z").unwrap()
            )]
        );
    }

    #[test]
    fn claude_errors_and_empty_summaries_are_errors() {
        let error = claude_from_output(&claude_output("Not logged in", true)).unwrap_err();
        assert_eq!(error, Text::plain("claude: Not logged in"));
        let error = claude_from_output(&claude_output("Nothing here", false)).unwrap_err();
        assert_eq!(error.en(), "claude: no limits in output");
        assert!(claude_from_output("not json").is_err());
    }

    #[test]
    fn claude_usage_over_the_limit_is_zero_and_unknown_names_stay() {
        let text = claude_output(
            "Current session: 104% used · resets 5pm\nCurrent fortnight: 10% used",
            false,
        );
        let (metrics, _) = claude_from_output(&text).unwrap();
        assert_eq!(metrics[0].remaining, Some(0.0));
        assert_eq!(metrics[0].reset, Reset::Said("5pm".to_owned()));
        assert_eq!(metrics[1].window, Window::Other("fortnight".to_owned()));
        assert_eq!(metrics[1].reset, Reset::Unknown);
    }

    #[test]
    fn antigravity_quota_maps_groups_and_buckets() {
        let quota = json!({
            "status": "SUCCESS",
            "command": {"data": {"groups": [
                {"name": "Gemini Models", "buckets": [
                    {"window": "weekly", "remaining_fraction": 0.8, "reset_time": at(90_000)},
                    {"window": "5h", "remaining_fraction": 0.5, "reset_time": at(7200)}
                ]},
                {"name": "Claude and GPT", "buckets": [
                    {"window": "5h", "remaining_fraction": 0.25, "disabled": true},
                    {"window": "yearly", "remaining_fraction": 1.0}
                ]}
            ]}}
        });
        let metrics = antigravity_from_quota(&quota).unwrap();
        let third_party = |m: Metric| Metric {
            group: Some("3P".to_owned()),
            ..m
        };
        assert_eq!(
            metrics,
            vec![
                metric(Window::Weekly, Some(80.0), Reset::In(NOW + 90_000)),
                metric(Window::FiveHour, Some(50.0), Reset::In(NOW + 7200)),
                third_party(metric(Window::FiveHour, None, Reset::NotApplicable)),
                third_party(metric(
                    Window::Other("yearly".to_owned()),
                    Some(100.0),
                    Reset::Unknown
                )),
            ]
        );
    }

    #[test]
    fn antigravity_failures_are_errors() {
        let error = antigravity_from_quota(&json!({"status": "ERROR"})).unwrap_err();
        assert_eq!(error, Text::plain("agy: status ERROR"));
        let empty = json!({"status": "SUCCESS", "command": {"data": {"groups": []}}});
        assert!(antigravity_from_quota(&empty).is_err());
    }

    #[test]
    fn antigravity_credits_are_a_note() {
        let value = json!({"command": {"data": {"remaining_credits": 1200}}});
        assert_eq!(
            antigravity_credits(&value),
            Some(Note::Plain("AI credits 1200".to_owned()))
        );
        assert_eq!(antigravity_credits(&json!({})), None);
    }

    #[test]
    fn opencode_usage_maps_windows_in_order() {
        let value = json!({"usage": {
            "weekly": {"percent": 40, "status": "rate-limited", "resetsAt": at(3600)},
            "rolling": {"percent": 12, "status": "ok", "resetsAt": at(3600)}
        }});
        let (metrics, notes) = opencode_from_usage(&value).unwrap();
        assert_eq!(
            metrics,
            vec![
                metric(Window::Rolling, Some(88.0), Reset::At(NOW + 3600)),
                metric(Window::Weekly, Some(60.0), Reset::RateLimited),
            ]
        );
        assert!(notes.is_empty());
        assert!(opencode_from_usage(&json!({"usage": {}})).is_err());
    }

    #[test]
    fn opencode_key_is_the_first_opencode_api_key() {
        let creds = json!([
            {"integrationID": "anthropic", "value": {"type": "key", "key": "not-this-one"}},
            {"integrationID": "opencode", "value": {"type": "oauth", "key": "nor-this"}},
            {"integrationID": "opencode-go", "value": {"type": "key", "key": "oc_sk_test"}}
        ]);
        assert_eq!(
            opencode_key_from_export(&creds).as_deref(),
            Some("oc_sk_test")
        );
        assert_eq!(opencode_key_from_export(&json!([])), None);
        assert_eq!(opencode_key_from_export(&json!({})), None);
    }

    #[test]
    fn private_writes_are_owner_only_and_leave_no_temp_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("quota-bar-write-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("auth.json");
        std::fs::write(&path, "old").unwrap();
        write_private(&path, "{\"a\":1}\n").unwrap();
        write_private(&path, "{\"a\":2}\n").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        let entries = std::fs::read_dir(&dir).unwrap().count();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(text, "{\"a\":2}\n");
        assert_eq!(mode, 0o600);
        assert_eq!(entries, 1);
    }

    #[test]
    fn search_dirs_cover_installers_and_keep_path_order() {
        let home = std::env::temp_dir().join(format!("quota-bar-search-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&home);
        for dir in [
            ".opencode/bin",
            ".nvm/versions/node/v9.11.2/bin",
            ".nvm/versions/node/v22.3.0/bin",
            ".nvm/versions/node/v18.20.1/bin",
        ] {
            std::fs::create_dir_all(home.join(dir)).unwrap();
        }
        let dirs = search_dirs_in(Some(&home), Some("/custom/bin:/usr/bin".into()));
        let _ = std::fs::remove_dir_all(&home);

        let index = |dir: &Path| dirs.iter().position(|d| d == dir);
        assert!(index(&home.join(".opencode/bin")).is_some());
        // A missing install location is left out.
        assert!(index(&home.join(".bun/bin")).is_none());
        // nvm: newest version first, by number rather than by name.
        let v22 = index(&home.join(".nvm/versions/node/v22.3.0/bin")).unwrap();
        let v18 = index(&home.join(".nvm/versions/node/v18.20.1/bin")).unwrap();
        let v9 = index(&home.join(".nvm/versions/node/v9.11.2/bin")).unwrap();
        assert!(v22 < v18 && v18 < v9);
        // The inherited PATH follows, then the system dirs, each once.
        let custom = index(Path::new("/custom/bin")).unwrap();
        assert!(v9 < custom);
        assert_eq!(
            dirs.iter().filter(|d| *d == Path::new("/usr/bin")).count(),
            1
        );
        assert_eq!(dirs.last().map(PathBuf::as_path), Some(Path::new("/sbin")));
    }

    #[test]
    fn a_command_gets_the_search_path() {
        let path = command("/opt/tools/codex")
            .get_envs()
            .find(|(key, _)| *key == "PATH")
            .and_then(|(_, value)| value)
            .map(|value| value.to_owned())
            .unwrap();
        let dirs: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            dirs.first().map(PathBuf::as_path),
            Some(Path::new("/opt/tools"))
        );
        assert!(dirs.iter().any(|dir| dir == Path::new("/usr/bin")));
    }

    #[test]
    fn codex_direct_usage_maps_windows_and_credits() {
        let value = json!({
            "plan_type": "plus",
            "rate_limit": {
                "limit_reached": false,
                "primary_window": {
                    "used_percent": 25,
                    "limit_window_seconds": 18000,
                    "reset_at": 1794423674
                },
                "secondary_window": {
                    "used_percent": 9,
                    "limit_window_seconds": 604800,
                    "reset_at": 1794883835
                }
            },
            "credits": {"has_credits": false, "unlimited": false, "balance": "0"}
        });
        let (metrics, notes) = codex_from_direct(&value).unwrap();
        assert_eq!(
            metrics,
            vec![
                metric(Window::FiveHour, Some(75.0), Reset::At(1794423674)),
                metric(Window::Weekly, Some(91.0), Reset::At(1794883835)),
            ]
        );
        assert_eq!(
            notes,
            vec![
                Note::Plain("Plus".to_owned()),
                Note::Credits("0".to_owned())
            ]
        );
    }

    #[test]
    fn codex_cli_usage_maps_the_same_windows() {
        let value = json!({
            "rateLimitsByLimitId": {
                "codex": {
                    "planType": "prolite",
                    "rateLimitReachedType": null,
                    "primary": {"usedPercent": 18, "windowDurationMins": 300, "resetsAt": 1794423674},
                    "secondary": {"usedPercent": 8, "windowDurationMins": 10080, "resetsAt": 1794883835},
                    "credits": {"hasCredits": false, "unlimited": true}
                }
            }
        });
        let (metrics, notes) = codex_from_cli(&value).unwrap();
        assert_eq!(
            metrics,
            vec![
                metric(Window::FiveHour, Some(82.0), Reset::At(1794423674)),
                metric(Window::Weekly, Some(92.0), Reset::At(1794883835)),
            ]
        );
        assert_eq!(
            notes,
            vec![Note::Plain("Pro Lite".to_owned()), Note::UnlimitedCredits]
        );
    }

    #[test]
    fn codex_marks_a_reached_limit_and_odd_windows() {
        let value = json!({
            "rate_limit": {
                "limit_reached": true,
                "primary_window": {"used_percent": 100, "limit_window_seconds": 7200},
                "secondary_window": {"used_percent": 30}
            }
        });
        let (metrics, notes) = codex_from_direct(&value).unwrap();
        assert_eq!(
            metrics,
            vec![
                metric(Window::Minutes(120), Some(0.0), Reset::RateLimited),
                metric(Window::Weekly, Some(70.0), Reset::RateLimited),
            ]
        );
        assert!(notes.is_empty());
    }

    #[test]
    fn codex_usage_without_windows_is_an_error() {
        assert!(codex_from_direct(&json!({"rate_limit": {}})).is_err());
        assert!(codex_from_cli(&json!({})).is_err());
    }

    #[test]
    fn grok_billing_maps_the_weekly_credit_and_products() {
        let value = json!({
            "config": {
                "currentPeriod": {
                    "type": "USAGE_PERIOD_TYPE_WEEKLY",
                    "start": "2026-11-06T03:41:51.334138+00:00",
                    "end": "2026-11-13T03:41:51.334138+00:00"
                },
                "creditUsagePercent": 17.0,
                "productUsage": [
                    {"product": "GrokBuild", "usagePercent": 10.0},
                    {"product": "GrokChat", "usagePercent": 7.0}
                ]
            }
        });
        let (metrics, notes) = grok_from_billing(&value).unwrap();
        let end = parse_rfc3339("2026-11-13T03:41:51Z").unwrap();
        assert_eq!(
            metrics,
            vec![
                metric(Window::Weekly, Some(83.0), Reset::In(end)),
                metric(
                    Window::Product("Grok Build".to_owned()),
                    Some(90.0),
                    Reset::Unknown
                ),
                metric(
                    Window::Product("Grok Chat".to_owned()),
                    Some(93.0),
                    Reset::Unknown
                ),
            ]
        );
        assert!(notes.is_empty());
    }

    #[test]
    fn grok_billing_periods_and_missing_usage() {
        let daily = json!({"config": {
            "currentPeriod": {"type": "USAGE_PERIOD_TYPE_DAILY"},
            "creditUsagePercent": 50.0
        }});
        assert_eq!(
            grok_from_billing(&daily).unwrap().0[0].window,
            Window::Daily
        );
        let unknown = json!({"config": {"creditUsagePercent": 50.0}});
        assert_eq!(
            grok_from_billing(&unknown).unwrap().0[0].window,
            Window::Unspecified
        );
        assert!(grok_from_billing(&json!({"config": {}})).is_err());
        assert!(grok_from_billing(&json!({})).is_err());
    }

    #[test]
    fn grok_form_values_are_percent_encoded() {
        assert_eq!(url_encode("a-b_c.d~e"), "a-b_c.d~e");
        assert_eq!(url_encode("a b+c/d"), "a%20b%2Bc%2Fd");
    }

    #[test]
    fn grok_bot_usage_maps_the_weekly_percentage() {
        let value = json!({
            "usagePercent": 7.5,
            "nextResetTimestampUtc": at(86_400),
            "grokPlanLabel": "SuperGrok",
            "hasNonZeroIncludedLimit": true,
            "hasAvailableUsage": true
        });
        let (metrics, notes) = grok_bot_from_usage(&value).unwrap();
        assert_eq!(
            metrics,
            vec![metric(Window::Weekly, Some(92.5), Reset::In(NOW + 86_400))]
        );
        assert_eq!(notes, vec![Note::Plain("SuperGrok".to_owned())]);

        let used_up = json!({"usagePercent": 100.0, "hasAvailableUsage": false});
        assert_eq!(
            grok_bot_from_usage(&used_up).unwrap().0[0].reset,
            Reset::Exhausted
        );
    }

    #[test]
    fn grok_bot_without_an_individual_allowance_is_an_error() {
        assert!(grok_bot_from_usage(&json!({"hasNonZeroIncludedLimit": false})).is_err());
        assert!(grok_bot_from_usage(&json!({"usesPooledEnterpriseAllowance": true})).is_err());
        assert!(grok_bot_from_usage(&json!({})).is_err());
    }

    #[test]
    fn errors_say_both_languages() {
        // Every Chinese message has an English one; no English one keeps CJK.
        for error in [
            codex_signed_out(),
            codex_no_quota(),
            grok_signed_out(),
            grok_expired(),
            grok_no_quota(),
            cursor_signed_out(),
        ] {
            assert_ne!(error.zh(), error.en());
            assert!(
                !error.en().chars().any(|c| c > '\u{2e80}'),
                "{}",
                error.en()
            );
        }
    }

    #[test]
    fn a_failed_collector_keeps_its_error() {
        let source = Source::collected("cx", "Codex", Err(codex_signed_out()));
        assert!(source.metrics.is_empty());
        assert_eq!(source.error, Some(codex_signed_out()));
    }
}
