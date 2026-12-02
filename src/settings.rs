//! Changes the user makes in the panel or the tray menu, saved to the config
//! file.

use crate::panel::{close_panel, open_panel};
use crate::refresh::{prune, refresh};
use crate::{Store, config, i18n, quota};

pub(crate) fn save_config(store: Store, config: config::Config) {
    if let Err(error) = config.save() {
        eprintln!("[quota-bar] config: {error}");
    }
    store.config.set(config);
}

pub(crate) fn set_notify(store: Store, notify: config::Notify) {
    let mut config = store.config.get();
    config.set_notify(notify);
    save_config(store, config);
}

pub(crate) fn set_language(store: Store, language: config::Language) {
    let mut config = store.config.get();
    config.set_language(language);
    save_config(store, config);
    i18n::choose(match language {
        config::Language::Zh => Some(i18n::Lang::Zh),
        config::Language::En => Some(i18n::Lang::En),
        config::Language::Auto => None,
    });
    // Every string was made in the old language: make them again.
    let pinned = store.pinned.get();
    close_panel(store);
    open_panel(store, None, pinned);
}

/// Puts one provider in or out of the menu bar, starting from "everything"
/// when there is no explicit choice yet.
pub(crate) fn set_menu_bar_provider(store: Store, short: &'static str, on: bool) {
    let mut config = store.config.get();
    if config.menu_bar_default() {
        let shorts: Vec<&'static str> = quota::PROVIDERS
            .iter()
            .filter(|provider| config.enabled(provider.id))
            .map(|provider| provider.short)
            .collect();
        for short in shorts {
            config.set_menu_bar_short(short, true);
        }
    }
    config.set_menu_bar_short(short, on);
    // Everything enabled is the default: keep the file (and the choice) small.
    let all = quota::PROVIDERS
        .iter()
        .filter(|provider| config.enabled(provider.id))
        .all(|provider| config.menu_bar_shows(provider.short));
    if all {
        config.clear_menu_bar();
    }
    save_config(store, config);
}

/// Turns one provider on or off, saves the choice, and updates what shows.
pub(crate) fn set_provider(store: Store, id: &'static str, on: bool) {
    let mut config = store.config.get();
    config.set_enabled(id, on);
    if let Err(error) = config.save() {
        eprintln!("[quota-bar] config: {error}");
    }
    store.config.set(config);
    if on {
        refresh(store);
    } else {
        prune(store);
    }
}
