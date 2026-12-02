//! The panel's content: header, provider cards, settings page and footer.

use std::rc::Rc;

use nsh_base::theme;
use nsh_core::color::{rgb, rgba};
use nsh_core::desktop::ResizeEdge;
use nsh_core::element::desktop::quit;
use nsh_core::geometry::{px, relative};
use nsh_core::prelude::*;
use nsh_core::time::unix_ms;

use crate::autostart::set_autostart;
use crate::i18n::tr;
use crate::panel::{toggle_pin, track_panel_size};
use crate::quota::Source;
use crate::refresh::{refresh, retry_source};
use crate::settings::{set_language, set_menu_bar_provider, set_notify, set_provider};
use crate::tray::enabled_shorts;
use crate::update::{RELEASES_URL, app_version, open_url};
use crate::{Store, config, i18n, quota};

const BLUE: u32 = 0x0a84ff;

const AMBER: u32 = 0xff9f0a;

const RED: u32 = 0xff3b30;

// ---------------------------------------------------------------------- UI
/// Nicer than a traffic light: healthy quota keeps the text color, low ones
/// turn amber, empty ones red.
fn tone(remaining: Option<f64>) -> AdaptiveColor {
    match remaining {
        Some(value) if value < 15.0 => rgb(RED).into(),
        Some(value) if value < 40.0 => rgb(AMBER).into(),
        Some(_) => rgb(BLUE).into(),
        None => theme().muted_foreground,
    }
}

/// A translucent white sheet over the window's material.
/// The translucent sheet the whole panel sits on.
fn sheet_fill() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffffe6), rgba(0x1c1c1ee0))
}

fn card_fill() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffff70), rgba(0xffffff0f))
}

fn glass_border() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0x00000012), rgba(0xffffff1c))
}

/// The hairline that reads as a lit edge along the top of the glass.
fn glass_highlight() -> AdaptiveColor {
    AdaptiveColor::new(rgba(0xffffffcc), rgba(0xffffff2e))
}

fn value_color(remaining: Option<f64>) -> AdaptiveColor {
    match remaining {
        Some(value) if value >= 15.0 => theme().foreground,
        Some(_) => rgb(RED).into(),
        None => theme().muted_foreground,
    }
}

pub(crate) fn panel_view(store: Store) -> impl IntoElement {
    track_panel_size(store);
    // A window's content is made once: the cards and the empty states live
    // in `when` / `each` regions so a fetch that lands swaps them, and the
    // cards follow the list's revision.
    view()
        .flex_1()
        .flex_col()
        .w_full()
        .rounded(px(14.0))
        .overflow_hidden()
        .bg(sheet_fill())
        .border(px(1.0))
        .border_color(glass_border())
        .text_color(move || theme().popover_foreground)
        .child(view().w_full().h(px(1.0)).bg(glass_highlight()))
        .child(header(store))
        .child(
            scroll().flex_1().w_full().child(
                view()
                    .flex_col()
                    .w_full()
                    .gap(px(8.0))
                    .px(px(12.0))
                    .pb(px(12.0))
                    .child(when(
                        move || store.settings.get(),
                        move || settings_body(store),
                    ))
                    .child(when(
                        move || !store.settings.get() && loading(store),
                        move || skeleton(store),
                    ))
                    .child(when(
                        move || !store.settings.get() && empty(store),
                        move || empty_state(store),
                    ))
                    .child(when(
                        move || !store.settings.get() && !loading(store) && !empty(store),
                        move || cards(store),
                    )),
            ),
        )
        .child(footer(store))
        // A frameless window resizes by these invisible grips; corners go
        // last so they win over the edges they overlap.
        .child(resize_grip(ResizeEdge::Top))
        .child(resize_grip(ResizeEdge::Bottom))
        .child(resize_grip(ResizeEdge::Left))
        .child(resize_grip(ResizeEdge::Right))
        .child(resize_grip(ResizeEdge::TopLeft))
        .child(resize_grip(ResizeEdge::TopRight))
        .child(resize_grip(ResizeEdge::BottomLeft))
        .child(resize_grip(ResizeEdge::BottomRight))
}

/// An invisible grip along one edge or corner of the frameless sheet: a
/// press on it resizes the window instead of reaching the content.
fn resize_grip(edge: ResizeEdge) -> impl IntoElement {
    let grip = view().absolute().window_resize(edge);
    match edge {
        ResizeEdge::Top => grip.top(px(0.0)).left(px(12.0)).right(px(12.0)).h(px(5.0)),
        ResizeEdge::Bottom => grip
            .bottom(px(0.0))
            .left(px(12.0))
            .right(px(12.0))
            .h(px(5.0)),
        ResizeEdge::Left => grip.left(px(0.0)).top(px(12.0)).bottom(px(12.0)).w(px(5.0)),
        ResizeEdge::Right => grip
            .right(px(0.0))
            .top(px(12.0))
            .bottom(px(12.0))
            .w(px(5.0)),
        ResizeEdge::TopLeft => grip.top(px(0.0)).left(px(0.0)).size(px(12.0)),
        ResizeEdge::TopRight => grip.top(px(0.0)).right(px(0.0)).size(px(12.0)),
        ResizeEdge::BottomLeft => grip.bottom(px(0.0)).left(px(0.0)).size(px(12.0)),
        ResizeEdge::BottomRight => grip.bottom(px(0.0)).right(px(0.0)).size(px(12.0)),
    }
}

fn loading(store: Store) -> bool {
    store.sources.get().is_empty() && (store.busy.get() || store.updated.get() <= 0.0)
}

fn empty(store: Store) -> bool {
    let sources = store.sources.get();
    sources.is_empty() && !store.busy.get() && store.updated.get() > 0.0
}

/// The cards, in the order the providers have, wrapping into columns.
fn cards(store: Store) -> impl IntoElement {
    view()
        .flex_row()
        .flex_wrap()
        .w_full()
        .gap(px(8.0))
        .child(each(
            move || {
                let _ = store.revision.get();
                store.sources.get()
            },
            move |source| (store.revision.get(), source.short),
            move |source, _| card(store, source.get()),
        ))
}

/// The first fetch has not answered yet.
fn skeleton(_store: Store) -> impl IntoElement {
    view()
        .flex_col()
        .w_full()
        .gap(px(8.0))
        .child(
            text(tr("正在读取额度…", "Reading quotas…"))
                .text_size(px(11.0))
                .text_color(move || theme().muted_foreground),
        )
        .children((0..3).map(|_| {
            view()
                .w_full()
                .h(px(96.0))
                .rounded(px(10.0))
                .bg(card_fill())
                .border(px(1.0))
                .border_color(glass_border())
                .child(
                    view().w_full().h(px(10.0)).p(px(11.0)).child(
                        view()
                            .w(px(88.0))
                            .h(px(8.0))
                            .rounded(px(4.0))
                            .bg(move || theme().muted),
                    ),
                )
        }))
}

/// No provider answered (or every one is off): a way back in.
fn empty_state(store: Store) -> impl IntoElement {
    view()
        .flex_col()
        .w_full()
        .gap(px(10.0))
        .p(px(12.0))
        .rounded(px(10.0))
        .bg(card_fill())
        .border(px(1.0))
        .border_color(glass_border())
        .child(
            text(tr("还没有可用的来源", "No providers yet"))
                .text_size(px(12.0))
                .font_weight(FontWeight::MEDIUM),
        )
        .child(
            text(tr(
                "先在本机登录 Claude Code、Codex 等工具；也可以直接打开一个来源：",
                "Sign in to Claude Code, Codex and the like here, or turn one on:",
            ))
            .text_size(px(10.0))
            .text_color(move || theme().muted_foreground),
        )
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .children(quota::PROVIDERS.iter().map(|provider| {
                    choice(
                        provider.title,
                        move || store.config.get().enabled(provider.id),
                        move || {
                            set_provider(
                                store,
                                provider.id,
                                !store.config.get().enabled(provider.id),
                            )
                        },
                    )
                })),
        )
        .child(
            view()
                .px(px(9.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(move || theme().secondary)
                .on_press(move || refresh(store))
                .child(
                    text(tr("刷新", "Refresh"))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(move || theme().secondary_foreground),
                ),
        )
}

fn header(store: Store) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .w_full()
        .px(px(14.0))
        .pt(px(12.0))
        .pb(px(10.0))
        .gap(px(8.0))
        .window_drag(true)
        .child(
            text(move || {
                if store.settings.get() {
                    tr("设置", "Settings")
                } else {
                    tr("AI 额度", "AI Quota")
                }
            })
            .text_size(px(13.0))
            .font_weight(FontWeight::SEMIBOLD),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(when(
                    move || !store.settings.get() && store.updated.get() > 0.0,
                    move || {
                        text(move || i18n::ago(store.updated.get()))
                            .text_size(px(11.0))
                            .text_color(move || theme().muted_foreground)
                    },
                ))
                .child(when(
                    move || !store.settings.get(),
                    move || {
                        view()
                            .px(px(9.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(move || {
                                if store.busy.get() {
                                    theme().muted
                                } else {
                                    theme().secondary
                                }
                            })
                            .on_press(move || refresh(store))
                            .child(
                                text(move || {
                                    if store.busy.get() {
                                        tr("刷新中", "Refreshing")
                                    } else {
                                        tr("刷新", "Refresh")
                                    }
                                })
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().secondary_foreground),
                            )
                    },
                ))
                .child(when(
                    move || !store.settings.get(),
                    move || {
                        view()
                            .px(px(9.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(move || {
                                if store.pinned.get() {
                                    theme().secondary
                                } else {
                                    theme().muted
                                }
                            })
                            .on_press(move || toggle_pin(store))
                            .child(
                                text(move || {
                                    if store.pinned.get() {
                                        tr("已置顶", "Pinned")
                                    } else {
                                        tr("置顶", "Pin")
                                    }
                                })
                                .text_size(px(11.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(move || theme().secondary_foreground),
                            )
                    },
                ))
                .child(when(
                    move || store.settings.get(),
                    move || {
                        view()
                            .px(px(9.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(move || theme().secondary)
                            .on_press(move || store.settings.set(false))
                            .child(
                                text(tr("完成", "Done"))
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(move || theme().secondary_foreground),
                            )
                    },
                )),
        )
}

/// The size of a card, and where its text goes.
fn card(store: Store, source: Source) -> impl IntoElement {
    let error = source.error.is_some();
    let short = source.short;
    let now = (unix_ms() / 1000.0) as i64;
    view()
        .flex_col()
        .flex_1()
        .basis(px(240.0))
        .min_w(px(220.0))
        .gap(px(6.0))
        .p(px(11.0))
        .rounded(px(10.0))
        .bg(card_fill())
        .border(px(1.0))
        .border_color(glass_border())
        .child(
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .child(
                    text(source.title.clone())
                        .text_size(px(12.0))
                        .font_weight(FontWeight::MEDIUM),
                )
                .child(
                    text(match source.headline() {
                        Some(value) => format!("{value:.0}%"),
                        None => "—".to_owned(),
                    })
                    .text_size(px(12.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(value_color(source.headline())),
                ),
        )
        .child(
            view()
                .flex_col()
                .gap(px(6.0))
                .children(source.metrics.iter().map(|metric| metric_row(metric, now))),
        )
        .child(
            view()
                .flex_row()
                .items_start()
                .justify_between()
                .gap(px(6.0))
                .child(
                    text(match &source.error {
                        Some(error) => error.get().to_owned(),
                        None => i18n::notes_text(&source.notes),
                    })
                    .flex_1()
                    .text_size(px(10.0))
                    .text_color(if error {
                        rgb(RED).into()
                    } else {
                        theme().muted_foreground
                    }),
                )
                .child(when(
                    move || error,
                    move || {
                        view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(move || theme().muted)
                            .on_press(move || retry_source(store, short))
                            .child(
                                text(tr("重试", "Retry"))
                                    .text_size(px(10.0))
                                    .text_color(move || theme().secondary_foreground),
                            )
                    },
                )),
        )
}

fn footer(store: Store) -> impl IntoElement {
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .w_full()
        .px(px(14.0))
        .py(px(9.0))
        .border_t(px(1.0))
        .border_color(move || theme().border)
        .child(
            view()
                .px(px(7.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .on_press(move || store.settings.set(!store.settings.get()))
                .child(
                    text(move || {
                        if store.settings.get() {
                            tr("返回", "Back").to_owned()
                        } else {
                            let shorts = enabled_shorts(&store.config.get());
                            if shorts.is_empty() {
                                tr("来源", "Sources").to_owned()
                            } else {
                                shorts
                            }
                        }
                    })
                    .text_size(px(10.0))
                    .text_color(move || theme().muted_foreground),
                ),
        )
        .child(
            view()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(when(
                    move || store.update.get().is_some(),
                    move || {
                        view()
                            .px(px(6.0))
                            .py(px(2.0))
                            .rounded(px(5.0))
                            .bg(move || theme().secondary)
                            .on_press(|| open_url(RELEASES_URL))
                            .child(
                                text(move || {
                                    store
                                        .update
                                        .get()
                                        .map(|tag| format!("v{tag}"))
                                        .unwrap_or_default()
                                })
                                .text_size(px(10.0))
                                .text_color(move || theme().secondary_foreground),
                            )
                    },
                ))
                .child(
                    view()
                        .px(px(9.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .on_press(quit)
                        .child(
                            text(tr("退出", "Quit"))
                                .text_size(px(11.0))
                                .text_color(move || theme().muted_foreground),
                        ),
                ),
        )
}

/// The settings page inside the panel: sources, menu bar, language, login
/// item and notifications.
fn settings_body(store: Store) -> impl IntoElement {
    view()
        .flex_col()
        .w_full()
        .gap(px(10.0))
        .child(section_title(tr("来源", "Providers")))
        .children(quota::PROVIDERS.iter().map(|provider| {
            view()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    text(provider.title)
                        .text_size(px(11.0))
                        .text_color(move || theme().foreground),
                )
                .child(
                    view()
                        .flex_row()
                        .items_center()
                        .gap(px(6.0))
                        .child(choice(
                            tr("面板", "Panel"),
                            move || store.config.get().enabled(provider.id),
                            move || {
                                set_provider(
                                    store,
                                    provider.id,
                                    !store.config.get().enabled(provider.id),
                                )
                            },
                        ))
                        .child(when(
                            move || store.config.get().enabled(provider.id),
                            move || {
                                choice(
                                    tr("菜单栏", "Menu bar"),
                                    move || store.config.get().menu_bar_shows(provider.short),
                                    move || {
                                        let on = store.config.get().menu_bar_shows(provider.short);
                                        set_menu_bar_provider(store, provider.short, !on)
                                    },
                                )
                            },
                        ))
                        .child(when(
                            move || !store.config.get().enabled(provider.id),
                            move || choice_muted(tr("菜单栏", "Menu bar")),
                        )),
                )
        }))
        .child(divider())
        .child(section_title(tr("语言", "Language")))
        .child(
            view()
                .flex_row()
                .flex_wrap()
                .gap(px(6.0))
                .child(choice(
                    tr("跟随系统", "System"),
                    move || store.config.get().language() == config::Language::Auto,
                    move || set_language(store, config::Language::Auto),
                ))
                .child(choice(
                    "中文",
                    move || store.config.get().language() == config::Language::Zh,
                    move || set_language(store, config::Language::Zh),
                ))
                .child(choice(
                    "English",
                    move || store.config.get().language() == config::Language::En,
                    move || set_language(store, config::Language::En),
                )),
        )
        .child(divider())
        .child(section_title(tr("其他", "More")))
        .child(toggle_row(
            tr("开机自启", "Launch at Login"),
            move || store.autostart.get(),
            move || {
                let on = !store.autostart.get();
                match set_autostart(on) {
                    Ok(()) => store.autostart.set(on),
                    Err(error) => eprintln!("[quota-bar] autostart: {error}"),
                }
            },
        ))
        .child(toggle_row(
            tr("低额度提醒", "Low quota alerts"),
            move || store.config.get().notify().low,
            move || {
                let mut notify = store.config.get().notify();
                notify.low = !notify.low;
                set_notify(store, notify);
            },
        ))
        .child(toggle_row(
            tr("恢复提醒", "Recovery alerts"),
            move || store.config.get().notify().reset,
            move || {
                let mut notify = store.config.get().notify();
                notify.reset = !notify.reset;
                set_notify(store, notify);
            },
        ))
        .child(
            text(move || {
                let version = app_version();
                match store.update.get() {
                    Some(tag) => format!("Quota Bar {version} · {} v{tag}", tr("新版", "update")),
                    None => format!("Quota Bar {version}"),
                }
            })
            .text_size(px(10.0))
            .text_color(move || theme().muted_foreground),
        )
}

fn section_title(label: &'static str) -> impl IntoElement {
    text(label)
        .text_size(px(10.0))
        .font_weight(FontWeight::MEDIUM)
        .text_color(move || theme().muted_foreground)
}

fn divider() -> impl IntoElement {
    view().w_full().h(px(1.0)).bg(move || theme().border)
}

fn toggle_row(
    label: &'static str,
    on: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    let on: Rc<dyn Fn() -> bool> = Rc::new(on);
    let (bg_on, text_on) = (Rc::clone(&on), Rc::clone(&on));
    view()
        .flex_row()
        .items_center()
        .justify_between()
        .child(
            text(label)
                .text_size(px(11.0))
                .text_color(move || theme().foreground),
        )
        .child(
            view()
                .px(px(9.0))
                .py(px(3.0))
                .rounded(px(6.0))
                .bg(move || {
                    if bg_on() {
                        theme().secondary
                    } else {
                        theme().muted
                    }
                })
                .on_press(press)
                .child(
                    text(move || {
                        if text_on() {
                            tr("开", "On")
                        } else {
                            tr("关", "Off")
                        }
                    })
                    .text_size(px(10.0))
                    .text_color(move || theme().secondary_foreground),
                ),
        )
}

/// A pill that reads as unavailable (the provider is off).
fn choice_muted(label: &'static str) -> impl IntoElement {
    view()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(move || theme().muted)
        .child(
            text(label)
                .text_size(px(10.0))
                .text_color(move || theme().muted_foreground),
        )
}

/// A labelled pill: highlighted when `selected` is true.
fn choice(
    label: &'static str,
    selected: impl Fn() -> bool + 'static,
    press: impl Fn() + 'static,
) -> impl IntoElement {
    let selected: Rc<dyn Fn() -> bool> = Rc::new(selected);
    let (bg_selected, text_selected) = (Rc::clone(&selected), selected);
    view()
        .px(px(9.0))
        .py(px(4.0))
        .rounded(px(6.0))
        .bg(move || {
            if bg_selected() {
                theme().secondary
            } else {
                theme().muted
            }
        })
        .on_press(press)
        .child(text(label).text_size(px(10.0)).text_color(move || {
            if text_selected() {
                theme().secondary_foreground
            } else {
                theme().muted_foreground
            }
        }))
}

/// One window: label and percentage, a bar, and when it resets as of `now`
/// (Unix seconds).
fn metric_row(metric: &quota::Metric, now: i64) -> impl IntoElement {
    // Leave room for CJK fallback glyphs and device-pixel rounding. Natural
    // 11 px text can paint beyond its 15 px box at fractional display scales.
    let remaining = metric.remaining;
    // A fraction of the track, so a wider card gets a longer bar.
    let filled = (remaining.unwrap_or(0.0).clamp(0.0, 100.0) / 100.0) as f32;
    view()
        .flex_col()
        .gap(px(3.0))
        .child(
            view()
                .flex_row()
                .justify_between()
                .items_center()
                .child(
                    text(i18n::window_label(metric))
                        .text_size(px(11.0))
                        .line_height(px(18.0))
                        .text_color(move || theme().foreground),
                )
                .child(
                    text(match remaining {
                        Some(value) => format!("{value:.0}%"),
                        None => tr("不适用", "N/A").to_owned(),
                    })
                    .text_size(px(11.0))
                    .line_height(px(18.0))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(value_color(remaining)),
                ),
        )
        .child(
            view()
                .w_full()
                .h(px(4.0))
                .rounded(px(2.0))
                .bg(move || theme().muted)
                .overflow_hidden()
                .child(
                    view()
                        .w(relative(filled))
                        .h(px(4.0))
                        .rounded(px(2.0))
                        .bg(tone(remaining)),
                ),
        )
        .child(
            text(i18n::reset_text(&metric.reset, now))
                .text_size(px(10.0))
                .line_height(px(16.0))
                .text_color(move || theme().muted_foreground),
        )
}
