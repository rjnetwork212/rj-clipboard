#!/bin/bash
# Build "dist/RJ Clipboard.app" for this Mac. Needs Rust and the Command Line Tools.
set -euo pipefail
cd "$(dirname "$0")/.."
command -v cargo >/dev/null || PATH="$HOME/.cargo/bin:$PATH"

cargo build --release --locked -p rj-core
# SwiftPM does not notice a changed static library, so force the link
bin="$(swift build -c release --package-path macos/app --show-bin-path)"
rm -f "$bin/RJClipboard"
swift build -c release --package-path macos/app

app="dist/RJ Clipboard.app"
rm -rf "$app" dist/AppIcon.iconset
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin/RJClipboard" "$app/Contents/MacOS/"
cp macos/Info.plist "$app/Contents/"
swift macos/icon.swift dist/AppIcon.iconset
iconutil -c icns dist/AppIcon.iconset -o "$app/Contents/Resources/AppIcon.icns"
rm -rf dist/AppIcon.iconset
codesign --force --sign - "$app"
echo "Jadi: $app"
