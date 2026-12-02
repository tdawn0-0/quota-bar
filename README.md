# Quota Bar

**Your AI quotas, at a glance.**

[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platforms: macOS and Linux](https://img.shields.io/badge/platforms-macOS%20%7C%20Linux-lightgrey)

Quota Bar is a menu bar app for macOS and a tray app for Linux that shows how
much quota your local AI CLIs have left — Antigravity, Claude Code, Codex, Grok
Build, Grok Bot and OpenCode Go. One tray item, one popup panel, no web view
and no JavaScript runtime. Written in Rust with [NSH](https://nsh.dev).

<img src="docs/images/panel-three.png" width="416" alt="The Quota Bar panel showing Codex, Grok Build and OpenCode Go">

The macOS menu bar item is text only, two compact lines: the 5-hour (or
rolling) window of every enabled provider above its weekly window. Providers
without a 5-hour window show `-` on the top line:

<img src="docs/images/menu-bar.png" width="340" alt="Menu bar title with 5-hour quotas above weekly quotas">

Six dashboards is five too many. Quota Bar reads the CLIs you already have
signed in, keeps the numbers in memory, and stays out of the way.

## Why it feels good

- **One glance, no navigation.** The tray title shows the 5-hour and weekly
  windows side by side in two lines. Click it for every window and reset time.
- **Native, not a dashboard.** Rust, AppKit on macOS, GTK 4 on Linux. No web
  view, no Electron, no JavaScript runtime.
- **Close to free when idle.** One timer, no polling loop, no window while the
  panel is closed. An idle app sleeps at 0% CPU.
- **Honest colors.** Blue is healthy, bars turn amber below 40%, and anything
  below 15% turns red — including the number itself.
- **Yours to trim.** Show only the providers you use; the choice is saved and
  hidden providers are never fetched. Everything is also switchable from the
  panel's own settings, no right-click hunting.
- **Fits a notch.** Pick which providers the menu bar carries (every enabled
  one by default), independently of the panel; a red dot sits under anything
  under 15%.
- **Speaks two languages.** English when the system asks for it, Chinese
  otherwise (and a switch in the panel).
- **Quiet but useful.** Optional alerts when a limit falls under 15% or a
  5-hour window comes back, a login-item switch, and an update hint when a
  release fixes a changed endpoint.

## Providers

| Tool | Menu bar | How Quota Bar reads it |
| --- | --- | --- |
| Antigravity | `ag` | `agy -p "/quota" --output-format json`, plus `/credits` for the balance |
| Claude Code | `cc` | `claude -p "/usage" --output-format json`; remaining = 100 − used |
| Codex | `cx` | ChatGPT's usage endpoint with the login in `~/.codex/auth.json`; a stale login is refreshed by `codex app-server`, without a model turn |
| Grok Build | `gk` | Grok's billing endpoint with the OIDC login in `~/.grok/auth.json`; an expired token is refreshed and written back |
| Grok Bot | `gb` | Cursor's dashboard with the login in Cursor's `state.vscdb`; read-only |
| OpenCode Go | `oc` | `GET /v1/usage` with the stored `oc_sk_…` key |

Each provider is optional. If its CLI is missing or signed out, its card says
so, and the other providers keep working. See
[docs/providers.md](docs/providers.md) for setup details and overrides.

## Install

Download the latest release from
[Releases](https://github.com/tdawn0-0/quota-bar/releases/latest): a signed
and notarized disk image for Apple silicon Macs, and a tarball for Linux
x86_64 (see its `README.txt` for the packages it needs).

From source — one command to try it:

```sh
git clone https://github.com/tdawn0-0/quota-bar.git
cd quota-bar
cargo run
```

Build the macOS app bundle. The script also drops NSH's unused microphone
and speech-recognition descriptions, adds the app icon, and signs or notarizes
when you give it an identity and a notarytool profile:

```sh
scripts/package-macos.sh
CODESIGN_IDENTITY="Developer ID Application: … (TEAMID)" \
NOTARY_PROFILE=quota-bar scripts/package-macos.sh
```

The packaged app is a menu bar app (`macos.activationPolicy: accessory`), so it
has no Dock icon. To start it at login, turn on **开机自启** (Launch at Login)
in the panel's settings; it writes a LaunchAgent for the app where it is now,
so turn it off and on again after moving the app.

### Linux

The Linux backend uses GTK 4, GStreamer and Pango. On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libgtk-4-dev \
  libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
  libpango1.0-dev libcairo2-dev libgdk-pixbuf-2.0-dev libglib2.0-dev \
  libxkbcommon-dev libwayland-dev libx11-dev libxi-dev libxcursor-dev sqlite3
cargo run
```

You also need a StatusNotifierItem host. KDE, Xfce and most desktops have one;
GNOME needs the AppIndicator extension
(`gnome-shell-extension-appindicator`). Install `fonts-noto-cjk` if the
panel's Chinese labels show as boxes.

Windows is not supported.

## Configuration

Each provider can be shown or hidden from the panel's settings or the tray's
**显示** (Show) submenu. The choice is saved to `config.json` in the app's data directory:

```
~/Library/Application Support/bar.jyeu.quota/config.json   # macOS
$XDG_DATA_HOME/bar.jyeu.quota/config.json                  # Linux
```

`QUOTA_BAR_CONFIG` overrides the path. A provider the file does not mention is
shown only when it is detected on this machine: its CLI is on the usual paths
(`~/.local/bin`, `~/.opencode/bin`, Homebrew, nvm, bun, volta, pnpm, mise,
`/usr/local/bin`, `PATH`), or its login file exists
(`~/.codex/auth.json`, `~/.grok/auth.json`, Cursor's `state.vscdb`). A missing
tool therefore starts hidden instead of showing an error, while an entry in
the file always wins:

```json
{
  "providers": {
    "antigravity": true,
    "claude": true,
    "codex": true,
    "grok": true,
    "grokbot": true,
    "opencode": false
  }
}
```

An entry can also be an object, leaving room for provider settings later:

```json
"claude": { "enabled": false }
```

Resizing the panel writes the size it was left at back to the same file, so it
opens that way next time. The panel's settings write the rest:

```json
"panel": { "width": 686, "height": 371 },
"menuBar": ["cc", "cx"],       // defaults to every enabled provider
"language": "en",              // auto (default), zh, en
"notify": { "low": true, "reset": true }  // under 15%, back to full
```

Only providers you chose are written. A tool startup detection leaves off is
not saved as `false`, so installing it later finds it on again. Edits take
effect on the next refresh; hidden providers are neither fetched nor shown.

## How it refreshes

Data is fetched at launch, every five minutes, with the **刷新** button, or
from the tray's **刷新** item. Opening the panel never fetches: it shows the
numbers already in memory, so it opens instantly.

Batches run concurrently and each source lands as soon as it answers, so one
slow CLI never holds up the rest. If a source fails, its card shows the error
and keeps the last numbers it had.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release
```

CI runs the first three on macOS and Ubuntu 24.04.

Debug switches for development and screenshots:

| Variable | Effect |
| --- | --- |
| `QUOTA_BAR_OPEN_PANEL=1` | Open the panel at launch |
| `QUOTA_BAR_PIN_PANEL=1` | Keep the panel open while you take screenshots |
| `QUOTA_BAR_OPEN_DELAY_MS=30000` | Wait before opening the panel (let the first fetch land) |
| `QUOTA_BAR_PANEL_AT=x,y` | Place the panel (macOS) |
| `QUOTA_BAR_REFRESH_SECS=15` | Faster refresh while testing (minimum 5) |
| `QUOTA_BAR_CONFIG=path` | Use another config file |
| `QUOTA_BAR_LANG=en` | Force English (`zh` for Chinese) |
| `QUOTA_BAR_NO_UPDATE=1` | Skip the GitHub release check |
| `QUOTA_BAR_DEBUG=1` | Print the providers detection left enabled and the tray title |
| `QUOTA_BAR_FORCE_CRITICAL=1` | Draw every provider's red dot (macOS menu bar layout) |

Releases are built by CI: push a tag on master and
`.github/workflows/release.yml` tests, packages, signs, notarizes and
publishes it.

```sh
git tag v1.2.0 && git push origin master v1.2.0
```

More in [docs/development.md](docs/development.md).

## Documentation

- [The panel](docs/panel.md) — what every part of the popup does
- [Providers](docs/providers.md) — accounts, endpoints and overrides
- [Development](docs/development.md) — build, debug and screenshot

## A note on the endpoints

Codex, Grok Build, Grok Bot and OpenCode Go are read through the same internal
endpoints their own clients use, not public APIs, so they may change. Quota Bar
never starts a model turn, never uploads your data, and only refreshes a login
when the stored one has expired. Cursor's database is opened read-only.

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

## License

MIT. See [LICENSE](LICENSE).
