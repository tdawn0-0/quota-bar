//! The popup panel window: opening, closing, pinning, and remembering its size.

use std::cell::{Cell, RefCell};
use std::time::Duration;

use nsh_core::desktop::{WindowAttributes, WindowKind, WindowLevel, WindowPosition};
use nsh_core::element::desktop::{WindowRef, current_window, open_window, window};
use nsh_core::geometry::{Bounds, Points, point, px, size};
use nsh_core::prelude::*;
use nsh_core::time::unix_ms;

use crate::tray::set_tray_menu;
use crate::ui::panel_view;
use crate::{Store, config, quota};

const PANEL_WIDTH: f32 = 344.0;

const PANEL_MAX_HEIGHT: f32 = 656.0;

/// The bounds a resize may take the panel to.
const PANEL_MIN_WIDTH: f32 = 280.0;

const PANEL_MIN_HEIGHT: f32 = 220.0;

const PANEL_MAX_SIZE: f32 = 1200.0;

thread_local! {
    /// The open panel, so a second tray click closes it.
    static PANEL: RefCell<Option<WindowRef>> = const { RefCell::new(None) };
    /// When it opened, so activation that arrives late does not close it.
    static OPENED_AT: std::cell::Cell<f64> = const { std::cell::Cell::new(0.0) };
    /// The first size the panel reports is the one it opened at; only a
    /// later one is a resize worth keeping.
    static PANEL_SIZE_SEEN: Cell<bool> = const { Cell::new(false) };
    static PANEL_SIZE_LAST: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    /// The newest resize wins: an older debounce does not save.
    static PANEL_SIZE_SEQ: Cell<u64> = const { Cell::new(0) };
    /// What the window was asked to open at, and the window manager's border
    /// around the content (a GTK window's state leaves it out).
    static PANEL_REQUEST: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
    static PANEL_BORDER: Cell<Option<(f32, f32)>> = const { Cell::new(None) };
}

/// Brings the panel forward, opening it when it is closed.
pub(crate) fn show_panel(store: Store) {
    // A second launch is also a chance to put a status item that the menu
    // bar hid or cleared back.
    set_tray_menu(store);
    if let Some(panel) = PANEL.with(|slot| slot.borrow().clone())
        && panel.state().map(|state| state.visible).unwrap_or(false)
    {
        panel.focus();
        return;
    }
    open_panel(store, None, false);
}

fn panel_close_on_blur(pinned: bool) -> bool {
    // GTK 4 cannot restore a toplevel's position on Wayland. Keep the
    // Linux panel mapped when focus changes instead of discarding it.
    cfg!(target_os = "macos") && !pinned
}

fn glass_attributes(pinned: bool) -> WindowAttributes {
    let mut attributes = WindowAttributes::default();
    attributes.transparent = Some(true);
    // No popover material: NSH 0.5 puts macOS's NSVisualEffectView behind
    // the whole rectangular window, so it shows as a square layer outside
    // the sheet's rounded corners. The sheet's own fill is the material.
    attributes.close_on_blur = Some(panel_close_on_blur(pinned));
    attributes.level = Some(if pinned {
        WindowLevel::Floating
    } else {
        WindowLevel::Normal
    });
    attributes.activate = Some(true);
    // A popup is not resizable by default; the sheet's edges resize it.
    attributes.resizable = Some(true);
    attributes.min_size = Some(Some(size(px(PANEL_MIN_WIDTH), px(PANEL_MIN_HEIGHT))));
    attributes
}

/// A tray click closes an open panel and opens a closed one; a pinned panel
/// stays and comes forward instead.
pub(crate) fn toggle_panel(store: Store, bounds: Option<Bounds<Points>>, pinned: bool) {
    if let Some(panel) = PANEL.with(|slot| slot.borrow().clone())
        && panel.state().map(|state| state.visible).unwrap_or(false)
    {
        if store.pinned.get() {
            panel.focus();
            return;
        }
        panel.close();
        PANEL.with(|slot| *slot.borrow_mut() = None);
        store.pinned.set(false);
        return;
    }
    open_panel(store, bounds, pinned);
}

pub(crate) fn close_panel(store: Store) {
    if let Some(panel) = PANEL.with(|slot| slot.borrow().clone()) {
        panel.close();
        PANEL.with(|slot| *slot.borrow_mut() = None);
        store.pinned.set(false);
    }
}

/// Keeps the panel open (and above other windows) until it is unpinned.
pub(crate) fn toggle_pin(store: Store) {
    let pinned = !store.pinned.get();
    store.pinned.set(pinned);
    if let Some(panel) = PANEL.with(|slot| slot.borrow().clone()) {
        let mut attributes = WindowAttributes::default();
        attributes.close_on_blur = Some(panel_close_on_blur(pinned));
        attributes.level = Some(if pinned {
            WindowLevel::Floating
        } else {
            WindowLevel::Normal
        });
        panel.set(attributes);
    }
}

/// Keeps the size the user resizes the panel to, once a drag settles.
pub(crate) fn track_panel_size(store: Store) {
    let window = current_window();
    effect(move || {
        let Some(state) = window.state() else {
            return;
        };
        if !state.visible {
            return;
        }
        let bounds = (state.bounds.size.width.0, state.bounds.size.height.0);
        // `default_size` is the outer size; a GTK window reports its content,
        // without the window manager's border. Add that back, or each open
        // would shrink the panel by it.
        let border = PANEL_BORDER.with(Cell::get).unwrap_or_else(|| {
            let request = PANEL_REQUEST.with(Cell::get).unwrap_or(bounds);
            let border = (
                (request.0 - bounds.0).max(0.0).round(),
                (request.1 - bounds.1).max(0.0).round(),
            );
            PANEL_BORDER.with(|slot| slot.set(Some(border)));
            border
        });
        let size = ((bounds.0 + border.0).round(), (bounds.1 + border.1).round());
        if PANEL_SIZE_LAST.with(Cell::get) == Some(size) {
            return;
        }
        if !PANEL_SIZE_SEEN.with(|seen| seen.replace(true)) {
            // What it opened at, not a resize.
            PANEL_SIZE_LAST.with(|last| last.set(Some(size)));
            return;
        }
        let sequence = PANEL_SIZE_SEQ.with(|seq| {
            seq.set(seq.get().wrapping_add(1));
            seq.get()
        });
        set_timeout(Duration::from_millis(700), move || {
            if PANEL_SIZE_SEQ.with(Cell::get) != sequence {
                return;
            }
            PANEL_SIZE_LAST.with(|last| last.set(Some(size)));
            save_panel_size(store, size);
        });
    });
}

fn save_panel_size(store: Store, (width, height): (f32, f32)) {
    if !(PANEL_MIN_WIDTH..=PANEL_MAX_SIZE).contains(&width)
        || !(PANEL_MIN_HEIGHT..=PANEL_MAX_SIZE).contains(&height)
    {
        return;
    }
    let mut config = store.config.get();
    let panel = config::PanelSize { width, height };
    if config.panel() == Some(panel) {
        return;
    }
    config.set_panel(panel);
    if let Err(error) = config.save() {
        eprintln!("[quota-bar] config: {error}");
        return;
    }
    store.config.set(config);
}

/// Tall enough for one card per enabled provider, never taller than before.
fn panel_height(store: Store) -> f32 {
    let config = store.config.get();
    let count = quota::PROVIDERS
        .iter()
        .filter(|provider| config.enabled(provider.id))
        .count();
    (104.0 + count as f32 * 184.0).clamp(220.0, PANEL_MAX_HEIGHT)
}

/// The size the panel opens with: the one it was left at, else the one the
/// enabled providers ask for.
fn opening_size(store: Store) -> (f32, f32) {
    match store.config.get().panel() {
        Some(saved) => (
            saved.width.clamp(PANEL_MIN_WIDTH, PANEL_MAX_SIZE),
            saved.height.clamp(PANEL_MIN_HEIGHT, PANEL_MAX_SIZE),
        ),
        None => (PANEL_WIDTH, panel_height(store)),
    }
}

pub(crate) fn open_panel(store: Store, bounds: Option<Bounds<Points>>, pinned: bool) {
    store.pinned.set(pinned);
    PANEL_SIZE_SEEN.with(|seen| seen.set(false));
    PANEL_SIZE_LAST.with(|last| last.set(None));
    PANEL_BORDER.with(|border| border.set(None));
    let (width, height) = opening_size(store);
    PANEL_REQUEST.with(|request| request.set(Some((width, height))));
    let position = bounds.map(|icon| {
        let x = icon.origin.x.0 + icon.size.width.0 / 2.0 - width / 2.0;
        let y = icon.origin.y.0 + icon.size.height.0 + 6.0;
        WindowPosition::At(point(px(x.max(8.0)), px(y)))
    });

    let debug_at = std::env::var("QUOTA_BAR_PANEL_AT").ok().and_then(|value| {
        let (x, y) = value.split_once(',')?;
        Some(WindowPosition::At(point(
            px(x.trim().parse().ok()?),
            px(y.trim().parse().ok()?),
        )))
    });

    let mut builder = window()
        .id("panel")
        .kind(WindowKind::Popup)
        .attributes(glass_attributes(pinned))
        .default_size(size(px(width), px(height)))
        .on_open_change(move |change| {
            if !change.open {
                PANEL.with(|slot| *slot.borrow_mut() = None);
                store.pinned.set(false);
            }
        })
        .content(move || panel_view(store));
    if let Some(position) = debug_at.or(position) {
        builder = builder.default_position(position);
    }
    match open_window(builder) {
        Some(panel) => {
            PANEL.with(|slot| *slot.borrow_mut() = Some(panel.clone()));
            OPENED_AT.with(|at| at.set(unix_ms()));
            panel.focus();
            // macOS may turn the first activation down; asking again once the
            // window exists takes the keyboard from the app in front.
            #[cfg(target_os = "macos")]
            {
                let again = panel.clone();
                set_timeout(Duration::from_millis(180), move || {
                    again.focus();
                });
            }
        }
        None => eprintln!("[quota-bar] panel window was refused"),
    }
}

/// When the panel last opened, in Unix milliseconds: activation that
/// arrives late must not close a panel that just opened.
#[cfg(target_os = "macos")]
pub(crate) fn opened_at() -> f64 {
    OPENED_AT.with(Cell::get)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[test]
    fn linux_panel_stays_open_when_focus_moves_to_another_app() {
        for pinned in [false, true] {
            assert_eq!(glass_attributes(pinned).close_on_blur, Some(false));
        }
    }
}
