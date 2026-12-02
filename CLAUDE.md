# Quota Bar — notes for agents

A menu bar (macOS, AppKit) / tray (Linux, GTK 4) app in Rust on NSH 0.5.
User-facing docs: `README.md`, `docs/`.

## Verify every change

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI (`.github/workflows/ci.yml`) runs the same three on macOS and Ubuntu
24.04. Code under `#[cfg(target_os = "linux")]` does not compile on a Mac:
let CI check it, or build on Linux.

## Layout

- `src/quota.rs`: one collector per provider, the `PROVIDERS` table, and the
  data model (`Source`, `Metric`, `Window`, `Reset`, `Note`). Keep parsing in
  pure functions (`*_from_*(&Value) -> Collected`) with tests.
- `src/i18n.rs`: `tr(zh, en)`, the bilingual `Text`, and the rendering of
  windows, resets and notes into words.
- `src/lib.rs`: `Store` (the shared signals), `App` startup, single instance.
- `src/refresh.rs`: batches and per-provider single-flight fetches.
- `src/tray.rs`, `src/panel.rs`, `src/ui.rs`: tray item, popup window, panel
  content. `src/alerts.rs`, `src/settings.rs`, `src/autostart.rs`,
  `src/update.rs`: notifications, config changes, login item, release hint.
- `src/config.rs`: `config.json` load / save / reload. `src/dates.rs`: dates.
- `src/macos_tray.rs`, `src/linux_display.rs`: platform-specific fixes.
- `vendor/nsh-platform-linux`: patched backend; see its `QUOTA-BAR-PATCH.md`.
- `docs/development.md` explains how a number reaches the screen.

## Rules that are easy to break

- `spawn` futures run on NSH's engine thread. Never call `run()` (a
  subprocess) or other blocking work from an `async` collector directly:
  wrap it in `blocking(...)`.
- Collectors return data, not words: no Chinese or English display strings
  in `Metric`/`Note`. Errors are `Text::new(zh, en)` (or `Text::plain`).
  Words live in `src/i18n.rs`.
- Code under `#[cfg(target_os = ...)]` must also build on the other OS: an
  import used only by macOS code needs the same `#[cfg]`.
- Never log or display credential values.
