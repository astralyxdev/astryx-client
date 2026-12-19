#!/bin/sh
# Builds Astryx for Apple silicon and packages it: dist/Astryx.app and
# dist/Astryx-<version>-arm64.dmg (drag to Applications).
#
# The app is signed ad hoc (no Apple Developer ID), so the first launch
# needs right-click → Open, or System Settings → Privacy & Security →
# Open Anyway.
set -eu

cd "$(dirname "$0")/.."
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
DIST=dist
APP="$DIST/Astryx.app"
DMG="$DIST/Astryx-$VERSION-arm64.dmg"

cargo build --release --target aarch64-apple-darwin 2>/dev/null || cargo build --release
BIN=target/aarch64-apple-darwin/release/astryx
[ -f "$BIN" ] || BIN=target/release/astryx

rm -rf "$APP" "$DMG"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$BIN" "$APP/Contents/MacOS/astryx"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Astryx</string>
    <key>CFBundleDisplayName</key><string>Astryx</string>
    <key>CFBundleIdentifier</key><string>dev.astralyx.astryx</string>
    <key>CFBundleExecutable</key><string>astryx</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>$VERSION</string>
    <key>CFBundleVersion</key><string>$VERSION</string>
    <key>LSMinimumSystemVersion</key><string>13.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.utilities</string>
    <key>NSHighResolutionCapable</key><true/>
    <key>NSSupportsAutomaticGraphicsSwitching</key><true/>
</dict>
</plist>
PLIST

if [ -f assets/AppIcon.icns ]; then
    cp assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"
    /usr/libexec/PlistBuddy -c "Add :CFBundleIconFile string AppIcon" "$APP/Contents/Info.plist"
fi

# Ad-hoc signature: required for arm64 binaries, no Developer ID needed.
codesign --force --deep --sign - "$APP"

STAGE=$(mktemp -d)
cp -R "$APP" "$STAGE/"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "Astryx $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
rm -rf "$STAGE"

echo "$APP"
echo "$DMG ($(du -h "$DMG" | cut -f1))"
