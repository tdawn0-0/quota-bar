//! Fetching: one batch at a time, each source landing as soon as it answers,
//! and one fetch per provider at a time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use nsh_core::prelude::*;
use nsh_core::time::unix_ms;

use crate::alerts::notify_crossings;
use crate::quota::Source;
use crate::{Store, config, detect_providers, quota};

/// Collects every enabled source and updates the signals. Runs at most once
/// at a time; a request that arrives meanwhile runs once this one is done.
pub(crate) fn refresh(store: Store) {
    if store.busy.get() {
        store.pending.set(true);
        return;
    }
    store.pending.set(false);

    // Pick up a config file edited outside the app.
    let mut config = config::Config::reload(&store.config.get());
    if config != store.config.get() {
        detect_providers(&mut config);
        store.config.set(config);
        prune(store);
    }
    let config = store.config.get();

    let enabled: Vec<&'static quota::Provider> = quota::PROVIDERS
        .iter()
        .filter(|provider| config.enabled(provider.id))
        .collect();

    // Nothing enabled: drop what was shown and stay idle.
    if enabled.is_empty() {
        set_sources(store, Vec::new());
        store.updated.set(unix_ms());
        store.pending.set(false);
        return;
    }

    // Start every enabled source at once; each lands in the panel as soon as
    // it is ready, so a slow CLI never holds a quick one back. A source whose
    // retry is still running is left to that retry.
    let jobs: Vec<_> = enabled.into_iter().filter_map(start_fetch).collect();
    if jobs.is_empty() {
        return;
    }

    store.busy.set(true);
    // Each source lands as soon as it answers; the last one closes the batch.
    let left = Rc::new(Cell::new(jobs.len()));
    for job in jobs {
        let left = Rc::clone(&left);
        spawn(async move {
            if let Some(source) = job.await {
                upsert(store, source);
            }
            finish(store, &left);
        });
    }
}

thread_local! {
    /// Providers with a fetch running. A second fetch of the same one would
    /// run its CLI twice, or spend Grok's refresh token twice at once.
    static IN_FLIGHT: RefCell<std::collections::BTreeSet<&'static str>> =
        const { RefCell::new(std::collections::BTreeSet::new()) };
}

/// Starts one provider's fetch, or `None` when one is already running. The
/// provider counts as running until the returned future finishes (or is
/// dropped).
fn start_fetch(
    provider: &'static quota::Provider,
) -> Option<std::pin::Pin<Box<dyn std::future::Future<Output = Option<Source>>>>> {
    if !IN_FLIGHT.with(|running| running.borrow_mut().insert(provider.short)) {
        return None;
    }
    struct Landed(&'static str);
    impl Drop for Landed {
        fn drop(&mut self) {
            IN_FLIGHT.with(|running| running.borrow_mut().remove(self.0));
        }
    }
    let landed = Landed(provider.short);
    Some(match &provider.kind {
        quota::Kind::Blocking(collect) => {
            let collect = *collect;
            // Started now, not when the task is first polled.
            let job = blocking(collect);
            Box::pin(async move {
                let _landed = landed;
                job.await.ok()
            })
        }
        quota::Kind::Async(collect) => {
            let job = collect();
            Box::pin(async move {
                let _landed = landed;
                Some(job.await)
            })
        }
    })
}

/// Marks one source of the current batch done; the last one ends the refresh.
fn finish(store: Store, left: &Cell<usize>) {
    left.set(left.get().saturating_sub(1));
    if left.get() > 0 {
        return;
    }
    prune(store);
    store.updated.set(unix_ms());
    store.busy.set(false);
    notify_crossings(store);
    if store.pending.get() {
        refresh(store);
    }
}

/// Replaces one source in the list, keeping the menu bar order stable, and
/// keeps the last numbers of a source that failed.
fn upsert(store: Store, source: Source) {
    // A provider turned off while its fetch was in flight stays off.
    let Some(provider) = quota::Provider::by_short(source.short) else {
        return;
    };
    if !store.config.get().enabled(provider.id) {
        return;
    }
    let mut sources = store.sources.get();
    let source = keep_last(sources.clone(), source);
    match sources.iter_mut().find(|s| s.short == source.short) {
        Some(slot) => *slot = source,
        None => sources.push(source),
    }
    sources.sort_by_key(|s| quota::Provider::position(s.short));
    set_sources(store, sources);
}

/// Drops the sources that are no longer enabled.
pub(crate) fn prune(store: Store) {
    let config = store.config.get();
    let mut sources = store.sources.get();
    let count = sources.len();
    sources.retain(|source| {
        quota::Provider::by_short(source.short).is_some_and(|provider| config.enabled(provider.id))
    });
    if sources.len() != count {
        set_sources(store, sources);
    }
}

/// Replaces the list, and tells an open panel to rebuild its cards.
fn set_sources(store: Store, sources: Vec<Source>) {
    store.sources.set(sources);
    store
        .revision
        .update(|revision| *revision = revision.wrapping_add(1));
}

fn keep_last(previous: Vec<Source>, mut source: Source) -> Source {
    if source.error.is_some()
        && let Some(old) = previous.iter().find(|s| s.short == source.short)
        && !old.metrics.is_empty()
    {
        source.metrics = old.metrics.clone();
        source.notes = old.notes.clone();
    }
    source
}

/// Runs one provider again, leaving the others alone.
pub(crate) fn retry_source(store: Store, short: &'static str) {
    let Some(provider) = quota::Provider::by_short(short) else {
        return;
    };
    // Already running (a refresh, or a retry pressed twice): it will land.
    let Some(job) = start_fetch(provider) else {
        return;
    };
    spawn(async move {
        if let Some(source) = job.await {
            upsert(store, source);
            store.updated.set(unix_ms());
            notify_crossings(store);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::metric;

    #[test]
    fn merge_keeps_last_numbers_when_a_source_fails() {
        let mut old = quota::Source::empty("cc", "Claude Code");
        old.metrics = vec![metric(Some(40.0))];
        old.notes = vec![quota::Note::Credits("0".to_owned())];

        let mut failed = quota::Source::empty("cc", "Claude Code");
        failed.error = Some(crate::i18n::Text::plain("claude: not logged in"));

        let merged = keep_last(vec![old.clone()], failed.clone());
        assert_eq!(merged.metrics, old.metrics);
        assert_eq!(merged.notes, old.notes);
        assert_eq!(merged.error, failed.error);
    }
}
