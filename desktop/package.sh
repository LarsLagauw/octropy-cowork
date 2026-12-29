#!/bin/bash
# Builds "Octropy Cowork.app" and its DMG for Apple silicon.
#
# The app is this repository. The two programs that carry it to other people are separate and not
# part of it; give them as inputs:
#   COWORK_BRIDGE_BIN   the octropy-bridge program
#   COWORK_NODE_APP     Octropy.app
# Without them the app still builds and works on one computer.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' "$ROOT/desktop/Cargo.toml" | head -1)
OUT="$ROOT/dist"
APP="$OUT/Octropy Cowork.app"
DMG="$OUT/Octropy-Cowork.dmg"

[[ "$(uname -m)" == arm64 ]] || { echo "Apple silicon only" >&2; exit 1; }

if [[ "${SKIP_WEB:-}" != 1 ]]; then "$ROOT/desktop/build-web.sh"; fi
# Panic messages carry source paths: keep the builder's home folder out of the program.
(cd "$ROOT/desktop" && RUSTFLAGS="--remap-path-prefix=$HOME=/home --remap-path-prefix=$ROOT=/cowork" \
    cargo build --release -p cowork)

rm -rf "$APP" "$DMG"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Helpers"
cp "$ROOT/desktop/target/release/cowork" "$APP/Contents/MacOS/cowork"
sed "s/@VERSION@/$VERSION/g" "$ROOT/desktop/app/Info.plist" > "$APP/Contents/Info.plist"
cp "$ROOT/desktop/app/icon/AppIcon.icns" "$APP/Contents/Resources/AppIcon.icns"
ditto "$ROOT/apps/web/dist" "$APP/Contents/Resources/web"
cp "$ROOT/LICENSE.txt" "$ROOT/NOTICE.md" "$APP/Contents/Resources/"

if [[ -n "${COWORK_BRIDGE_BIN:-}" ]]; then
    cp "$COWORK_BRIDGE_BIN" "$APP/Contents/MacOS/octropy-bridge"
    codesign --force --sign - "$APP/Contents/MacOS/octropy-bridge"
fi
if [[ -n "${COWORK_NODE_APP:-}" ]]; then
    # Kept exactly as released, its own signature included.
    ditto "$COWORK_NODE_APP" "$APP/Contents/Helpers/Octropy.app"
fi

# Ad hoc: there is no Apple developer certificate, so the first open asks for "Open Anyway".
codesign --force --sign - "$APP/Contents/MacOS/cowork"
codesign --force --sign - "$APP"
codesign --verify --deep --strict "$APP"

STAGE=$(mktemp -d)
ditto "$APP" "$STAGE/Octropy Cowork.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -quiet -volname "Octropy Cowork" -srcfolder "$STAGE" -ov -format UDZO "$DMG"
rm -rf "$STAGE"
shasum -a 256 "$DMG"
ls -lh "$DMG"
