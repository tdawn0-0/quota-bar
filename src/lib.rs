//! Quota Bar: a menu bar app showing the remaining quota of the local AI CLIs.
//!
//! Resource budget: no busy loop. Data is fetched at launch, every five
//! minutes, whenever the refresh control or menu item asks, and when a
//! provider is turned back on; opening the panel only reads what is already in
//! memory. On macOS the popup closes on blur; on Linux it stays mapped so
//! the compositor preserves the position chosen by dragging it.

mod alerts;
mod autostart;
mod config;
mod dates;
mod i18n;
#[cfg(target_os = "macos")]
mod macos_tray;
mod panel;
mod quota;
mod refresh;
mod settings;
mod tray;
mod ui;
mod update;

use std::cell::Cell;
use std::time::Duration;

use crate::autostart::autostart_enabled;
#[cfg(target_os = "macos")]
use crate::panel::close_panel;
use crate::panel::{show_panel, toggle_panel};
use crate::quota::Source;
use crate::refresh::refresh;
#[cfg(target_os = "macos")]
use crate::tray::macos_tray_title;
use crate::tray::set_tray_menu;
#[cfg(target_os = "macos")]
use nsh_core::platform::Lifecycle;
use nsh_core::prelude::*;
use nsh_core::time::unix_ms;

/// The single-instance socket, made before the app starts.
#[cfg(unix)]
static INSTANCE: std::sync::Mutex<Option<std::os::unix::net::UnixListener>> =
    std::sync::Mutex::new(None);

thread_local! {
    /// When the background refresh last ran, to notice a slept machine.
    static LAST_TICK: Cell<f64> = const { Cell::new(0.0) };
}

/// The signals the app shares between its tray handler and its panel.
#[derive(Clone, Copy)]
pub(crate) struct Store {
    pub(crate) sources: Signal<Vec<Source>>,
    pub(crate) updated: Signal<f64>,
    pub(crate) busy: Signal<bool>,
    /// Set when a refresh was asked for while one was running.
    pub(crate) pending: Signal<bool>,
    pub(crate) config: Signal<config::Config>,
    /// A pinned panel stays open when another app comes forward.
    pub(crate) pinned: Signal<bool>,
    /// Bumped whenever `sources` changes. A window's content is made once,
    /// so the open panel's cards follow this instead of the list itself.
    pub(crate) revision: Signal<u64>,
    /// Whether the panel shows the settings instead of the cards.
    pub(crate) settings: Signal<bool>,
    /// A newer release, when the update check found one.
    pub(crate) update: Signal<Option<String>>,
    /// Whether the login item is installed.
    pub(crate) autostart: Signal<bool>,
    /// Linux tray hosts can miss a label set before they start; the label is
    /// sent once more after startup.
    #[cfg(target_os = "linux")]
    pub(crate) tray_ready: Signal<bool>,
}

#[native_module("quota-bar/native")]
fn native(registry: &mut Registry) {
    registry.register::<App>();
}

#[component]
pub fn App() -> impl IntoElement {
    let config = load_config();
    i18n::choose(match config.language() {
        config::Language::Zh => Some(i18n::Lang::Zh),
        config::Language::En => Some(i18n::Lang::En),
        config::Language::Auto => None,
    });
    let store = Store {
        sources: signal(Vec::<Source>::new()),
        updated: signal(0.0_f64),
        busy: signal(false),
        pending: signal(false),
        config: signal(config),
        pinned: signal(false),
        revision: signal(0_u64),
        settings: signal(false),
        update: signal(None::<String>),
        autostart: signal(autostart_enabled()),
        #[cfg(target_os = "linux")]
        tray_ready: signal(false),
    };

    // One fetch at launch, then only on demand.
    refresh(store);

    // A second launch opens the running instance's panel instead of adding a
    // second tray item (where the platform reports it).
    spawn(async move {
        loop {
            let _launch = next_second_instance().await;
            show_panel(store);
        }
    });

    // And where it doesn't (a second copy of the binary exits on the lock),
    // its connection is the request to show the panel.
    #[cfg(unix)]
    if let Some(listener) = instance_listener() {
        let listener = std::sync::Arc::new(listener);
        spawn(async move {
            loop {
                let listener = std::sync::Arc::clone(&listener);
                match blocking(move || listener.accept()).await {
                    Ok(_) => show_panel(store),
                    Err(_) => break,
                }
            }
        });
    }

    // A first run has no config and no window: show the panel once, so
    // double-clicking the app does not look like nothing happened.
    if !config::Config::exists() && std::env::var_os("QUOTA_BAR_OPEN_PANEL").is_none() {
        set_timeout(Duration::from_millis(1200), move || show_panel(store));
    }

    // A newer release matters most when an upstream endpoint changes.
    if std::env::var_os("QUOTA_BAR_NO_UPDATE").is_none() {
        update::check_later(store);
    }

    effect(move || set_tray_menu(store));

    // GNOME's AppIndicator extension can miss the first label; sending an
    // empty one first and the real one shortly after makes it show.
    #[cfg(target_os = "linux")]
    set_timeout(Duration::from_secs(2), move || store.tray_ready.set(true));

    // Switching to another app closes the panel. The delay lets the
    // activation that follows a tray click land first. On Linux the app
    // reports Background while its hidden main window is unmapped, so there
    // the platform's `closeOnBlur` does this instead.
    #[cfg(target_os = "macos")]
    effect(move || {
        if lifecycle() == Lifecycle::Active {
            // Waking or coming back from another app: the status item's
            // image may have gone with the old appearance; draw it again.
            let title = macos_tray_title(store);
            drop(run_on_main_thread(move || macos_tray::apply(&title)));
            return;
        }
        if store.pinned.get() {
            return;
        }
        set_timeout(Duration::from_millis(400), move || {
            let age = unix_ms() - panel::opened_at();
            if lifecycle() != Lifecycle::Active && age > 900.0 && !store.pinned.get() {
                close_panel(store);
            }
        });
    });

    // Steady background refresh; opening the panel only reads what is there.
    let interval = std::env::var("QUOTA_BAR_REFRESH_SECS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
        .filter(|secs| *secs >= 5)
        .unwrap_or(300);
    LAST_TICK.with(|tick| tick.set(unix_ms()));
    set_interval(Duration::from_secs(interval), move || {
        // A long gap means the machine slept (or the app was suspended):
        // give Wi-Fi a moment before asking the network again.
        let now = unix_ms();
        let gap = now - LAST_TICK.with(|tick| tick.replace(now));
        if gap > (interval as f64 * 1.5 + 15.0) * 1000.0 {
            set_timeout(Duration::from_secs(4), move || refresh(store));
        } else {
            refresh(store);
        }
    });

    // `QUOTA_BAR_OPEN_PANEL=1` opens the panel at launch, for screenshots;
    // `QUOTA_BAR_OPEN_DELAY_MS` waits for the first fetch before opening it.
    if std::env::var_os("QUOTA_BAR_OPEN_PANEL").is_some() {
        let pinned = std::env::var_os("QUOTA_BAR_PIN_PANEL").is_some();
        let delay = std::env::var("QUOTA_BAR_OPEN_DELAY_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .unwrap_or(700);
        set_timeout(Duration::from_millis(delay), move || {
            toggle_panel(store, None, pinned)
        });
    }

    // The main window stays hidden (`nsh.json` `defaultVisible: false`); it
    // only exists so the tray has an owner. The panel is a popup of its own.
    view().w_full().h_full()
}

/// Ends this process when another copy already owns the tray item: two
/// copies would put two status items in the menu bar. A Unix socket in the
/// data directory is the lock; the first process keeps it for its lifetime.
pub fn ensure_single_instance() {
    #[cfg(unix)]
    {
        use std::os::unix::net::{UnixListener, UnixStream};
        let Some(dir) = config::dir() else {
            return;
        };
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("instance.sock");
        if UnixStream::connect(&path).is_ok() {
            eprintln!("[quota-bar] already running");
            std::process::exit(0);
        }
        let _ = std::fs::remove_file(&path);
        match UnixListener::bind(&path) {
            Ok(listener) => {
                // Kept for the process's life; the app takes it to open its
                // panel when someone launches it again.
                if let Ok(mut slot) = INSTANCE.lock() {
                    *slot = Some(listener);
                }
            }
            Err(error) => eprintln!("[quota-bar] instance lock: {error}"),
        }
    }
}

/// The lock's socket, for the app to accept later launches from.
#[cfg(unix)]
pub fn instance_listener() -> Option<std::os::unix::net::UnixListener> {
    INSTANCE.lock().ok().and_then(|mut slot| slot.take())
}

/// Reads the config, then hides providers this machine does not have unless
/// the file names them explicitly.
fn load_config() -> config::Config {
    let mut config = config::Config::load().unwrap_or_else(|error| {
        eprintln!("[quota-bar] config: {error}; using defaults");
        config::Config::default()
    });
    detect_providers(&mut config);
    if std::env::var_os("QUOTA_BAR_DEBUG").is_some() {
        let on: Vec<&str> = quota::PROVIDERS
            .iter()
            .filter(|provider| config.enabled(provider.id))
            .map(|provider| provider.short)
            .collect();
        eprintln!("[quota-bar] providers on: {}", on.join(" "));
    }
    config
}

fn detect_providers(config: &mut config::Config) {
    for provider in quota::PROVIDERS {
        if !config.declared(provider.id) && !provider.detected() {
            config.hide(provider.id);
        }
    }
}

/// Test helpers shared by the modules' tests.
#[cfg(test)]
pub(crate) mod test_support {
    use crate::quota;

    pub(crate) fn metric(remaining: Option<f64>) -> quota::Metric {
        quota::Metric::new(quota::Window::Weekly, remaining, quota::Reset::Unknown)
    }

    pub(crate) fn source(short: &'static str, metrics: &[(quota::Window, f64)]) -> quota::Source {
        let mut source = quota::Source::empty(short, short);
        source.metrics = metrics
            .iter()
            .map(|(window, remaining)| {
                quota::Metric::new(window.clone(), Some(*remaining), quota::Reset::Unknown)
            })
            .collect();
        source
    }
}
