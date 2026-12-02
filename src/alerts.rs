//! System notifications when a quota runs low or a five-hour window comes back.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use nsh_core::notifications::Notification;
use nsh_core::prelude::*;

use crate::i18n::tr;
use crate::quota::Source;
use crate::tray::window_remaining;
use crate::{Store, config, i18n};

/// Warns when a provider falls under 15% and when a 5-hour window is back to
/// full, once per crossing.
pub(crate) fn notify_crossings(store: Store) {
    thread_local! {
        static SEEN: RefCell<BTreeMap<&'static str, Seen>> = const { RefCell::new(BTreeMap::new()) };
    }
    let notify = store.config.get().notify();
    let sources = store.sources.get();
    let found = SEEN.with(|seen| crossings(&mut seen.borrow_mut(), &sources, notify));
    for crossing in found {
        match crossing {
            Crossing::Low { short, title, left } => send_notification(
                format!("quota-low-{short}"),
                format!("{title} {}", tr("额度不足", "is running low")),
                if i18n::is_english() {
                    format!("{left:.0}% left")
                } else {
                    format!("仅剩 {left:.0}%，注意安排")
                },
            ),
            Crossing::Reset { short, title } => send_notification(
                format!("quota-reset-{short}"),
                format!("{title} {}", tr("额度已恢复", "is back")),
                tr(
                    "会话额度已回满，可以继续干活了。",
                    "Session quota is back to full. Back to work.",
                )
                .to_owned(),
            ),
        }
    }
}

/// What the last batch showed of one provider.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Seen {
    /// The tightest window, which the low alert and the red dot follow.
    headline: Option<f64>,
    /// The 5-hour (or session, or rolling) window, which the reset alert follows.
    five: Option<f64>,
}

#[derive(Clone, Debug, PartialEq)]
enum Crossing {
    Low {
        short: &'static str,
        title: String,
        left: f64,
    },
    Reset {
        short: &'static str,
        title: String,
    },
}

/// The alerts `sources` call for, given what was `seen` before; `seen` is
/// updated either way, so turning an alert on later does not fire on stale
/// numbers. A provider's first numbers never alert: only a crossing does.
fn crossings(
    seen: &mut BTreeMap<&'static str, Seen>,
    sources: &[Source],
    notify: config::Notify,
) -> Vec<Crossing> {
    let mut found = Vec::new();
    for source in sources {
        let now = Seen {
            headline: source.headline(),
            five: window_remaining(source, true),
        };
        let Some(before) = seen.insert(source.short, now) else {
            continue;
        };
        if let (true, Some(was), Some(left)) = (notify.low, before.headline, now.headline)
            && was >= 15.0
            && left < 15.0
        {
            found.push(Crossing::Low {
                short: source.short,
                title: source.title.clone(),
                left,
            });
        }
        if let (true, Some(was), Some(five)) = (notify.reset, before.five, now.five)
            && was < 99.5
            && five >= 99.5
        {
            found.push(Crossing::Reset {
                short: source.short,
                title: source.title.clone(),
            });
        }
    }
    found
}

fn send_notification(id: String, title: String, body: String) {
    thread_local! {
        static ASKED: Cell<bool> = const { Cell::new(false) };
    }
    let ask = !ASKED.with(|asked| asked.replace(true));
    spawn(async move {
        if ask {
            let _ = request_notification_permission().await;
        }
        let _ = show_notification(Notification::new(id, title, body)).await;
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::quota::Window::{FiveHour, Rolling, Session, Weekly};
    use crate::test_support::source;

    const ALL: crate::config::Notify = crate::config::Notify {
        low: true,
        reset: true,
    };

    #[test]
    fn low_alert_follows_the_tightest_window_once() {
        let mut seen = BTreeMap::new();
        // Grok Build has no 5-hour window: its weekly one must still alert.
        let at = |left| [source("gk", &[(Weekly, left)])];
        assert!(crossings(&mut seen, &at(40.0), ALL).is_empty());
        assert_eq!(
            crossings(&mut seen, &at(12.0), ALL),
            vec![Crossing::Low {
                short: "gk",
                title: "gk".to_owned(),
                left: 12.0
            }]
        );
        // Still low: no second alert until it recovers and falls again.
        assert!(crossings(&mut seen, &at(8.0), ALL).is_empty());
        assert!(crossings(&mut seen, &at(30.0), ALL).is_empty());
        assert_eq!(crossings(&mut seen, &at(10.0), ALL).len(), 1);
    }

    #[test]
    fn a_weekly_window_running_out_alerts_even_with_a_healthy_session() {
        let mut seen = BTreeMap::new();
        let at = |week| [source("cc", &[(Session, 90.0), (Weekly, week)])];
        crossings(&mut seen, &at(20.0), ALL);
        assert!(matches!(
            crossings(&mut seen, &at(3.0), ALL).as_slice(),
            [Crossing::Low { left, .. }] if *left == 3.0
        ));
    }

    #[test]
    fn reset_alert_follows_the_five_hour_window() {
        let mut seen = BTreeMap::new();
        let at = |five| [source("cx", &[(FiveHour, five), (Weekly, 50.0)])];
        crossings(&mut seen, &at(30.0), ALL);
        assert_eq!(
            crossings(&mut seen, &at(100.0), ALL),
            vec![Crossing::Reset {
                short: "cx",
                title: "cx".to_owned()
            }]
        );
        assert!(crossings(&mut seen, &at(100.0), ALL).is_empty());
    }

    #[test]
    fn first_numbers_and_switched_off_alerts_stay_quiet() {
        let mut seen = BTreeMap::new();
        // Already low at launch: not a crossing.
        assert!(crossings(&mut seen, &[source("oc", &[(Rolling, 5.0)])], ALL).is_empty());

        let off = config::Notify {
            low: false,
            reset: false,
        };
        let mut seen = BTreeMap::new();
        crossings(&mut seen, &[source("oc", &[(Rolling, 50.0)])], off);
        assert!(crossings(&mut seen, &[source("oc", &[(Rolling, 5.0)])], off).is_empty());
        // Turned on later: the numbers seen while off are current, so no
        // alert fires for the crossing that already happened.
        assert!(crossings(&mut seen, &[source("oc", &[(Rolling, 4.0)])], ALL).is_empty());
    }
}
