#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 4 ]; then
  echo "Usage: $0 <version> <arm64-binary> <x86_64-binary> <output-dir>" >&2
  exit 1
fi

VERSION="$1"
ARM64_BIN="$2"
X64_BIN="$3"
OUTPUT_DIR="$4"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
ICON_SRC="$REPO_ROOT/assets/limi-brand.png"
PLIST_TEMPLATE="$SCRIPT_DIR/Info.plist.template"

for required in "$ARM64_BIN" "$X64_BIN" "$ICON_SRC" "$PLIST_TEMPLATE"; do
  if [ ! -f "$required" ]; then
    echo "Missing required file: $required" >&2
    exit 1
  fi
done

mkdir -p "$OUTPUT_DIR"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

STAGE="$WORK_DIR/stage"
APP_BUNDLE="$STAGE/Limi.app"
mkdir -p "$APP_BUNDLE/Contents/MacOS" "$APP_BUNDLE/Contents/Resources"

# Universal binary (Apple Silicon + Intel)
lipo -create "$ARM64_BIN" "$X64_BIN" -output "$APP_BUNDLE/Contents/MacOS/limi"
chmod 0755 "$APP_BUNDLE/Contents/MacOS/limi"

# Render Info.plist with release version
sed "s/__VERSION__/${VERSION}/g" "$PLIST_TEMPLATE" > "$APP_BUNDLE/Contents/Info.plist"

# Build Limi.icns from the PNG artwork
ICONSET="$WORK_DIR/Limi.iconset"
mkdir -p "$ICONSET"
for size in 16 32 128 256 512; do
  sips -z "$size" "$size" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z "$double" "$double" "$ICON_SRC" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$ICONSET" -o "$APP_BUNDLE/Contents/Resources/Limi.icns"

# Sign with Developer ID when configured, or ad-hoc sign for local execution
if [ -n "${APPLE_SIGNING_IDENTITY:-}" ]; then
  codesign --force --deep --options runtime --timestamp --sign "$APPLE_SIGNING_IDENTITY" "$APP_BUNDLE"
else
  codesign --force --deep --sign - "$APP_BUNDLE"
fi

TAR_PATH="$OUTPUT_DIR/Limi-${VERSION}-macos-universal.app.tar.gz"
DMG_PATH="$OUTPUT_DIR/Limi-${VERSION}-macos-universal.dmg"

COPYFILE_DISABLE=1 tar -czf "$TAR_PATH" -C "$STAGE" Limi.app

DMG_STAGE="$WORK_DIR/dmg"
mkdir -p "$DMG_STAGE"
cp -R "$APP_BUNDLE" "$DMG_STAGE/Limi.app"
ln -s /Applications "$DMG_STAGE/Applications"

hdiutil create \
  -volname "Limi ${VERSION}" \
  -srcfolder "$DMG_STAGE" \
  -ov \
  -format UDZO \
  "$DMG_PATH"

echo "Built macOS artifacts:"
echo "  $DMG_PATH"
echo "  $TAR_PATH"
