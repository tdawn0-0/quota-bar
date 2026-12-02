#!/bin/sh
# Builds the Linux release archive: the binary `cargo build` makes, not
# `nsh package`'s runner. Only this binary starts from src/main.rs (the
# display-scale fix, the single-instance lock) and links the patched
# vendor/nsh-platform-linux; nsh's generated runner uses neither.
#
#   scripts/package-linux.sh            # version from nsh.json
#   VERSION=1.2.0 scripts/package-linux.sh
#
# Writes .nsh/out/quota-bar-<version>-linux-<arch>.tar.gz and its .sha256.
set -eu

cd "$(dirname "$0")/.."

VERSION="${VERSION:-$(sed -n 's/^ *"version": *"\([^"]*\)".*/\1/p' nsh.json | head -n 1)}"
ARCH="$(uname -m)"
NAME="quota-bar-$VERSION-linux-$ARCH"
OUT=.nsh/out
STAGE="$OUT/$NAME"

cargo build --release --locked
target="${CARGO_TARGET_DIR:-target}"

rm -rf "$STAGE"
mkdir -p "$STAGE"
cp "$target/release/quota-bar" "$STAGE/quota-bar"
strip "$STAGE/quota-bar" 2>/dev/null || true
cp LICENSE "$STAGE/LICENSE"
cp assets/icon-1024.png "$STAGE/bar.jyeu.quota.png"
cat > "$STAGE/README.txt" <<TEXT
Quota Bar $VERSION - Linux $ARCH

Requirements
------------
- glibc 2.39 or newer: Ubuntu 24.04+, Debian 13+, Fedora 41+.
- GTK 4.14 or newer, GStreamer 1.24 or newer, Pango, Cairo.
- sqlite3 (only for the Grok Bot provider, which reads Cursor's login).
- A StatusNotifierItem tray host. GNOME needs the AppIndicator extension
  (gnome-shell-extension-appindicator).
- A CJK font (fonts-noto-cjk) for the Chinese labels.

On Debian/Ubuntu the runtime packages are:
  libgtk-4-1 libgstreamer1.0-0 libgstreamer-plugins-base1.0-0
  libpango-1.0-0 libcairo2 libgdk-pixbuf-2.0-0 libglib2.0-0
  libxkbcommon0 libwayland-client0 libx11-6 libxi6 libxcursor1 sqlite3

Run
---
  ./quota-bar

The main window stays hidden; use the tray. "Launch at Login" in the
panel's settings writes ~/.config/autostart/quota-bar.desktop pointing at
this binary where it is now. The config lives in
~/.local/share/bar.jyeu.quota/config.json (or \$XDG_DATA_HOME).
TEXT

tar -C "$OUT" -czf "$OUT/$NAME.tar.gz" "$NAME"
(cd "$OUT" && sha256sum "$NAME.tar.gz" > "$NAME.tar.gz.sha256")
echo "$OUT/$NAME.tar.gz"
