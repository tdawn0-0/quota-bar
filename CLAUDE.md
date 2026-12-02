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

- `src/quota.rs`: one collector per provider, the `PROVIDERS` table, parsing.
  Keep parsing in pure functions (`*_from_*(&Value, now_ms)`) with tests.
- `src/lib.rs`: tray, panel UI, refresh orchestration, alerts, login item.
- `src/config.rs`: `config.json` load / save / reload.
- `src/i18n.rs`: `tr(zh, en)` and the label / detail translation tables.
- `src/macos_tray.rs`, `src/linux_display.rs`: platform-specific fixes.
- `vendor/nsh-platform-linux`: patched backend; see its `QUOTA-BAR-PATCH.md`.

## Rules that are easy to break

- `spawn` futures run on NSH's engine thread. Never call `run()` (a
  subprocess) or other blocking work from an `async` collector directly:
  wrap it in `blocking(...)`.
- Metric labels are Chinese strings that `window_remaining` (tray) and
  `i18n::metric_label` match on. Changing a label means updating both.
- Never log or display credential values.
