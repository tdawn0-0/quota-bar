//! The tray item: its title (two compact lines on macOS, text runs on Linux)
//! and its menu.

#[cfg(target_os = "macos")]
use std::time::Duration;

use nsh_core::desktop::TrayTitleRun;
use nsh_core::element::desktop::{MenuItem, quit, set_tray, tray};
#[cfg(target_os = "macos")]
use nsh_core::prelude::*;

use crate::i18n::tr;
#[cfg(target_os = "macos")]
use crate::macos_tray;
use crate::panel::toggle_panel;
use crate::quota::Source;
use crate::refresh::refresh;
use crate::settings::{save_config, set_menu_bar_provider, set_provider};
use crate::{Store, config, quota};

/// The menu bar item's picture. On macOS its title carries the item, so a
/// 1×1 transparent icon leaves it text-only; Linux needs a visible icon.
#[cfg(target_os = "macos")]
const TRAY_ICON: &str = "data:image/svg+xml,%3Csvg xmlns=%27http://www.w3.org/2000/svg%27 width=%271%27 height=%271%27/%3E";

#[cfg(target_os = "linux")]
const TRAY_ICON: &str = "data:image/svg+xml,%3Csvg xmlns=%27http://www.w3.org/2000/svg%27 viewBox=%270 0 16 16%27%3E%3Crect x=%272.5%27 y=%279%27 width=%272.5%27 height=%275%27 rx=%271%27/%3E%3Crect x=%276.75%27 y=%275.5%27 width=%272.5%27 height=%278.5%27 rx=%271%27/%3E%3Crect x=%2711%27 y=%272%27 width=%272.5%27 height=%2712%27 rx=%271%27/%3E%3C/svg%3E";

/// Two compact lines: each provider's 5-hour value above its weekly one.
/// MacOS only; the status item is styled with it after NSH sets the tray.
#[cfg(target_os = "macos")]
pub(crate) fn macos_tray_title(store: Store) -> String {
    let sources = store.sources.get();
    let forced = std::env::var_os("QUOTA_BAR_FORCE_CRITICAL").is_some();
    let columns: Vec<TrayColumn> = shown_providers(store)
        .into_iter()
        .map(|provider| {
            let source = sources.iter().find(|source| source.short == provider.short);
            TrayColumn {
                short: provider.short,
                five: source.and_then(|source| window_remaining(source, true)),
                week: source.and_then(|source| window_remaining(source, false)),
                low: forced
                    || source
                        .and_then(Source::headline)
                        .is_some_and(|left| left < 15.0),
            }
        })
        .collect();
    tray_title_lines(&columns).unwrap_or_else(|| tr("额度", "Quota").to_owned())
}

/// One provider's column in the macOS menu bar title.
#[cfg(target_os = "macos")]
struct TrayColumn {
    short: &'static str,
    five: Option<f64>,
    week: Option<f64>,
    /// Some window is under 15%: a red dot under the provider's name.
    low: bool,
}

/// The two lines, `None` when there is no column.
#[cfg(target_os = "macos")]
fn tray_title_lines(columns: &[TrayColumn]) -> Option<String> {
    let mut top = Vec::new();
    let mut bottom = Vec::new();
    for column in columns {
        let mut segment = format!("{}{}", column.short, tray_value(column.five));
        let weekly = tray_value(column.week);
        // The dot goes in the second line's empty first cells, under the
        // provider's name. When the weekly number fills the column, both
        // lines get one more cell so the dot does not shift the next one.
        if column.low && weekly.chars().count() >= segment.chars().count() {
            segment.push(' ');
        }
        let width = segment.chars().count();
        let mut weekly = format!("{weekly:>width$}");
        if column.low {
            weekly.replace_range(0..1, "●");
        }
        top.push(format!("{segment:<width$}"));
        bottom.push(weekly);
    }
    if top.is_empty() {
        return None;
    }
    Some(format!("{}\n{}", top.join(" "), bottom.join(" ")))
}

#[cfg(target_os = "macos")]
fn tray_value(value: Option<f64>) -> String {
    value
        .map(|value| format!("{value:.0}"))
        .unwrap_or_else(|| "-".to_owned())
}

/// The tightest 5-hour (or rolling) window, or the tightest weekly one.
pub(crate) fn window_remaining(source: &Source, five_hour: bool) -> Option<f64> {
    source
        .metrics
        .iter()
        .filter(|metric| {
            if five_hour {
                metric.window.is_short()
            } else {
                metric.window.is_weekly()
            }
        })
        .filter_map(|metric| metric.remaining)
        .reduce(f64::min)
}

#[cfg(target_os = "linux")]
fn tray_runs(store: Store) -> Vec<TrayTitleRun> {
    if !store.tray_ready.get() {
        return Vec::new();
    }
    let sources = store.sources.get();
    let mut runs = Vec::new();
    for provider in shown_providers(store) {
        if !runs.is_empty() {
            runs.push(TrayTitleRun::new("  "));
        }
        let source = sources.iter().find(|source| source.short == provider.short);
        let warning = source
            .and_then(Source::headline)
            .is_some_and(|remaining| remaining < 15.0);
        match source.and_then(Source::headline) {
            Some(remaining) => {
                runs.push(TrayTitleRun::new(format!(
                    "{}{} {:.0}%",
                    provider.short,
                    if warning { "!" } else { "" },
                    remaining
                )));
            }
            None => runs.push(TrayTitleRun::new(provider.short.to_owned())),
        }
    }
    // An empty title would leave no menu bar item to click.
    if runs.is_empty() {
        runs.push(TrayTitleRun::new(tr("额度", "Quota")));
    }
    runs
}

/// `ag · cc`, for the footer and the tooltip.
pub(crate) fn enabled_shorts(config: &config::Config) -> String {
    let shorts: Vec<&str> = quota::PROVIDERS
        .iter()
        .filter(|provider| config.enabled(provider.id))
        .map(|provider| provider.short)
        .collect();
    shorts.join(" · ")
}

/// The providers the menu bar shows: the ones chosen in the settings (all
/// enabled ones by default), or every enabled one when the choice names none.
fn shown_providers(store: Store) -> Vec<&'static quota::Provider> {
    let config = store.config.get();
    let mut shown: Vec<&'static quota::Provider> = quota::PROVIDERS
        .iter()
        .filter(|provider| config.enabled(provider.id))
        .filter(|provider| config.menu_bar_shows(provider.short))
        .collect();
    // A choice that names only disabled providers would leave no item at
    // all: every enabled provider is the safer fallback.
    if shown.is_empty() {
        shown = quota::PROVIDERS
            .iter()
            .filter(|provider| config.enabled(provider.id))
            .collect();
    }
    shown
}

fn menu_bar_menu(store: Store) -> MenuItem {
    let config = store.config.get();
    let enabled: Vec<&quota::Provider> = quota::PROVIDERS
        .iter()
        .filter(|provider| config.enabled(provider.id))
        .collect();
    let mut items = vec![
        MenuItem::new(tr("显示全部", "Show all")).on_select(move || {
            let mut config = store.config.get();
            config.clear_menu_bar();
            save_config(store, config);
        }),
    ];
    items.push(MenuItem::separator());
    for provider in enabled {
        let on = config.menu_bar_shows(provider.short);
        items.push(
            MenuItem::new(format!("{}  {}", provider.short, provider.title))
                .checked(on)
                .on_select(move || set_menu_bar_provider(store, provider.short, !on)),
        );
    }
    MenuItem::submenu(tr("菜单栏", "Menu bar"), items)
}

fn provider_menu(store: Store) -> MenuItem {
    let config = store.config.get();
    MenuItem::submenu(
        tr("显示", "Show"),
        quota::PROVIDERS
            .iter()
            .map(|provider| {
                let on = config.enabled(provider.id);
                MenuItem::new(provider.title)
                    .checked(on)
                    .on_select(move || set_provider(store, provider.id, !on))
            })
            .collect::<Vec<_>>(),
    )
}

pub(crate) fn set_tray_menu(store: Store) {
    let config = store.config.get();
    #[cfg(target_os = "macos")]
    let macos_title = macos_tray_title(store);
    #[cfg(target_os = "macos")]
    if std::env::var_os("QUOTA_BAR_DEBUG").is_some() {
        eprintln!("[quota-bar] tray title {macos_title:?}");
    }
    // macOS gets no title from NSH: its menu bar font is much larger than
    // the two compact lines, so every refresh would show it grow and shrink
    // before the AppKit pass replaced it. The image below is the only title.
    #[cfg(target_os = "macos")]
    let title: Vec<TrayTitleRun> = Vec::new();
    #[cfg(not(target_os = "macos"))]
    let title = tray_runs(store);
    set_tray(
        tray()
            .icon(TRAY_ICON)
            .title(title)
            .tooltip(format!(
                "{}：{}",
                tr("AI 额度", "AI quota"),
                match enabled_shorts(&config).as_str() {
                    "" => tr("没有来源", "no providers"),
                    shorts => shorts,
                }
            ))
            .on_click(move |event| toggle_panel(store, event.bounds, false))
            .menu([
                MenuItem::new(tr("刷新", "Refresh")).on_select(move || refresh(store)),
                provider_menu(store),
                menu_bar_menu(store),
                MenuItem::new(tr("面板", "Panel"))
                    .on_select(move || toggle_panel(store, None, false)),
                MenuItem::separator(),
                MenuItem::new(tr("退出", "Quit")).on_select(quit),
            ]),
    );
    // NSH sets the two-line title and transparent icon first; AppKit gets
    // the compact monospaced, right-aligned, icon-less item right after.
    // The AppKit item is restyled twice: once right after NSH's update,
    // once after its icon load (which draws over the image) can finish.
    #[cfg(target_os = "macos")]
    for delay in [60_u64, 320] {
        let title = macos_title.clone();
        set_timeout(Duration::from_millis(delay), move || {
            // The task is queued; dropping the future only drops its result.
            drop(run_on_main_thread(move || macos_tray::apply(&title)));
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::Window::{FiveHour, Monthly, Product, Rolling, Session, Weekly};
    use crate::test_support::source;

    #[test]
    fn window_remaining_finds_each_providers_windows() {
        let claude = source("cc", &[(Session, 74.0), (Weekly, 3.0)]);
        assert_eq!(window_remaining(&claude, true), Some(74.0));
        assert_eq!(window_remaining(&claude, false), Some(3.0));

        let codex = source("cx", &[(FiveHour, 60.0), (Weekly, 90.0)]);
        assert_eq!(window_remaining(&codex, true), Some(60.0));
        assert_eq!(window_remaining(&codex, false), Some(90.0));

        // Antigravity: the tightest of the Gemini and third-party windows.
        let agy = source(
            "ag",
            &[
                (Weekly, 80.0),
                (FiveHour, 50.0),
                (Weekly, 70.0),
                (FiveHour, 20.0),
            ],
        );
        assert_eq!(window_remaining(&agy, true), Some(20.0));
        assert_eq!(window_remaining(&agy, false), Some(70.0));

        let opencode = source("oc", &[(Rolling, 88.0), (Weekly, 60.0), (Monthly, 10.0)]);
        assert_eq!(window_remaining(&opencode, true), Some(88.0));
        assert_eq!(window_remaining(&opencode, false), Some(60.0));

        // Grok Build has no 5-hour window; its products are not weeks.
        let grok = source(
            "gk",
            &[(Weekly, 83.0), (Product("Grok Build".to_owned()), 5.0)],
        );
        assert_eq!(window_remaining(&grok, true), None);
        assert_eq!(window_remaining(&grok, false), Some(83.0));
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn tray_title_aligns_columns_and_places_the_dot() {
        let column = |short, five, week, low| TrayColumn {
            short,
            five,
            week,
            low,
        };
        assert_eq!(tray_title_lines(&[]), None);
        assert_eq!(
            tray_title_lines(&[
                column("cc", Some(74.0), Some(3.0), true),
                column("gk", None, Some(83.0), false),
            ])
            .unwrap(),
            "cc74 gk-\n●  3  83"
        );
        // A weekly number as wide as the column gets one more cell for the dot.
        assert_eq!(
            tray_title_lines(&[column("cx", None, Some(100.0), true)]).unwrap(),
            "cx- \n●100"
        );
    }
}
