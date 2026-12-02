# Development

## Build and test

```sh
cargo run                          # development build, logs in the terminal
cargo fmt --check                  # formatting
cargo clippy --all-targets -- -D warnings
cargo test                         # parsing, rendering, alerts, config
cargo build --release
nsh package --target macos --run   # a signed .app bundle in .nsh/out
```

CI (`.github/workflows/ci.yml`) runs fmt, clippy and the tests on macOS and
Ubuntu 24.04 (GTK 4.14 or newer is needed). Code under
`#[cfg(target_os = "linux")]` is not compiled on a Mac; to check it before
pushing, run the same steps in a container with GTK 4.14+, for example
`rust:trixie` with the packages listed under [Linux](#linux).

The app is a Rust application on NSH. `src/main.rs` starts the native backend
directly (AppKit on macOS, GTK 4 on Linux); `nsh.json` supplies the app id,
accessory activation policy and the hidden main window.

## Layout

```
src/main.rs          cargo run entry (AppKit / GTK 4 backend)
src/lib.rs           the app: shared state, startup, single-instance lock
src/quota.rs         the providers: one collector each, returning plain data
src/i18n.rs          Chinese and English: every label, reset time and note
src/dates.rs         RFC 3339 parsing and local reset stamps
src/refresh.rs       fetching: batches, one fetch per provider at a time
src/tray.rs          the tray item's title and menu
src/panel.rs         the popup window: open, close, pin, remember its size
src/ui.rs            the panel's content: cards, settings page, footer
src/alerts.rs        low-quota and back-to-full notifications
src/settings.rs      changes made in the panel or menu, saved to config.json
src/config.rs        config.json: load, save, notice outside edits
src/autostart.rs     the login item
src/update.rs        the newer-release hint
src/macos_tray.rs    the two-line macOS menu bar title
src/linux_display.rs Linux pixel alignment across display scales
nsh.json             app metadata, accessory policy, hidden main window
docs/                screenshots and guides
```

### How a number reaches the screen

1. `refresh.rs` starts every enabled provider's collector (`quota::PROVIDERS`),
   at most one fetch per provider at a time. CLI collectors run on blocking
   threads; network ones run on NSH's engine thread and must not block it.
2. A collector returns a `Source`: `Metric`s (a `Window`, the remaining
   percent and a `Reset`), `Note`s, or an error as `Text` in both languages.
   It never returns display text.
3. `tray.rs` picks the five-hour and weekly windows by `Window`, `ui.rs` draws
   the cards, and `i18n.rs` turns windows, resets and notes into words in the
   panel's language when they are shown. A countdown is worked out then, so
   numbers kept after a failed fetch never show a stale one.


## Releasing

A tag on master releases that version; the version comes from the tag, so
`nsh.json` does not need changing first. A tag with a suffix (`v1.2.0-rc.1`)
makes a prerelease, which the in-app update hint does not see.

```sh
git tag v1.2.0 && git push origin master v1.2.0
```

`.github/workflows/release.yml` then:

- **macOS (arm64):** runs fmt, clippy and the tests, packages the app with
  `nsh package` (`scripts/package-macos.sh`), signs the app and the disk
  image with the Developer ID and submits both to Apple's notary service
  without waiting (`NOTARY_WAIT=0`; a first submission can take over an
  hour). Once Apple accepts, Gatekeeper finds the ticket online; nothing is
  stapled.
- **Linux (x86_64, Ubuntu 24.04):** runs the same checks and packages the
  `cargo build --release` binary (`scripts/package-linux.sh`). Not `nsh
  package`: its generated runner neither starts from `src/main.rs` (the
  display-scale fix, the single-instance lock) nor links the patched
  `vendor/nsh-platform-linux`.
- publishes both, with SHA-256 checksums, as a GitHub release.

The signing secrets live in the repository's `release` environment, which
only `v*` tags can use. Set them up once, or again when the certificate or
the app-specific password changes:

```sh
scripts/setup-release-secrets.sh --p12 developer-id.p12 \
    --apple-id <apple id> --team-id <team id>
```

It checks the certificate and the Apple ID with Apple before sending GitHub
anything, and asks for the passwords instead of taking them as arguments.
Keep `NSH_VERSION` in the workflow at the nsh crates' version in
`Cargo.toml`.

## Debug switches

| Variable | Effect |
| --- | --- |
| `QUOTA_BAR_OPEN_PANEL=1` | Open the panel at launch |
| `QUOTA_BAR_PIN_PANEL=1` | Keep the panel open when it loses focus |
| `QUOTA_BAR_OPEN_DELAY_MS=30000` | Wait before opening the panel, so the first fetch can land |
| `QUOTA_BAR_PANEL_AT=x,y` | Place the panel at a point (macOS) |
| `QUOTA_BAR_REFRESH_SECS=15` | Faster background refresh (minimum 5) |
| `QUOTA_BAR_CONFIG=path` | Use another config file |
| `QUOTA_BAR_LANG=en` | Force English (`zh` for Chinese) |
| `QUOTA_BAR_NO_UPDATE=1` | Skip the GitHub release check |
| `QUOTA_BAR_DEBUG=1` | Print the providers detection left enabled and the tray title |
| `QUOTA_BAR_FORCE_CRITICAL=1` | Draw every provider's red dot (macOS menu bar layout) |

Provider overrides are listed in [providers.md](providers.md):
`OPENCODE_GO_KEY`, `CODEX_HOME`, `CODEX_BIN`, `GROK_HOME` and
`CURSOR_STATE_VSCDB`.

## Screenshots

The screenshots in this repository were taken from the running app with real
data. To reproduce a clean panel shot:

```sh
QUOTA_BAR_CONFIG=/tmp/quota.json \
QUOTA_BAR_OPEN_PANEL=1 \
QUOTA_BAR_PIN_PANEL=1 \
QUOTA_BAR_OPEN_DELAY_MS=30000 \
QUOTA_BAR_PANEL_AT=120,120 \
cargo run
```

Everything is fetched at launch; opening late means the cards are already
filled when the panel appears. With the panel pinned, capture the window rather
than the whole screen so the transparent rounded sheet is preserved:

```sh
screencapture -x -o -l <window-id> panel.png
```

The window's title is `Quota Bar`; on a 2× display the capture is already
Retina-resolution. A screenshot cropped from the screen instead shows the
desktop through the translucent sheet.

## Linux

The Linux backend uses GTK 4, GStreamer and Pango. On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  libpango1.0-dev libcairo2-dev libgdk-pixbuf-2.0-dev libglib2.0-dev \
  libxkbcommon-dev libwayland-dev libx11-dev libxi-dev libxcursor-dev sqlite3
cargo run
```

A StatusNotifierItem host is required. KDE, Xfce and most desktops have one;
GNOME needs the AppIndicator extension. GTK 4 cannot place a window next to the
tray icon, so the window manager chooses where the panel opens. Install
`fonts-noto-cjk` if the Chinese labels show as boxes.

## Resource budget

The point of writing this in Rust is that an idle app should be close to free.

- One timer, no busy loop. Data is fetched at launch, every five minutes, and
  on demand. An idle app sleeps at 0% CPU.
- Batches run concurrently, each CLI one process at a time, with no shell.
- One window, created only while the panel is open. The main window stays
  hidden (`nsh.json` `window.defaultVisible: false`) and only gives the tray an
  owner.
- The popup closes on blur, so its memory is released after use.

### Linux text rendering patch

`vendor/nsh-platform-linux` pins the 0.5.0 backend with a small font-context
fix. Text measurement and drawing both use unhinted outlines; otherwise
hinted CJK strokes can fall outside GSK's ink bounds and disappear under
Vulkan glyph rendering or Cairo's rounded-clip traversal. Increasing the
label's line height or forcing full redraws does not resolve this mismatch.
See the vendored `QUOTA-BAR-PATCH.md` for provenance and the pixel regression
test command. Keep the default renderer and panel corners enabled.
