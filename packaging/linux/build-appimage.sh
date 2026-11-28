#!/usr/bin/env bash
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "Usage: $0 <version> <binary-path> <output-dir>" >&2
  exit 1
fi

VERSION="$1"
BIN_PATH="$2"
OUTPUT_DIR="$3"

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"
DESKTOP_SRC="$REPO_ROOT/packaging/linux/share/applications/limi.desktop"
ICON_SRC="$REPO_ROOT/packaging/linux/share/icons/hicolor/512x512/apps/limi.png"

for required in "$BIN_PATH" "$DESKTOP_SRC" "$ICON_SRC"; do
  if [ ! -f "$required" ]; then
    echo "Missing required file: $required" >&2
    exit 1
  fi
done

mkdir -p "$OUTPUT_DIR"
WORK_DIR="$(mktemp -d)"
trap 'rm -rf "$WORK_DIR"' EXIT

APPDIR="$WORK_DIR/Limi.AppDir"
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/512x512/apps"

cp "$BIN_PATH" "$APPDIR/usr/bin/limi"
chmod 0755 "$APPDIR/usr/bin/limi"
if command -v strip >/dev/null 2>&1; then
  strip "$APPDIR/usr/bin/limi" || true
fi

cp "$DESKTOP_SRC" "$APPDIR/usr/share/applications/limi.desktop"
cp "$DESKTOP_SRC" "$APPDIR/limi.desktop"
cp "$ICON_SRC" "$APPDIR/usr/share/icons/hicolor/512x512/apps/limi.png"
cp "$ICON_SRC" "$APPDIR/limi.png"
cp "$ICON_SRC" "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" << 'EOF'
#!/bin/sh
set -eu
HERE="$(dirname "$(readlink -f "$0")")"
exec "$HERE/usr/bin/limi" "$@"
EOF
chmod 0755 "$APPDIR/AppRun"

TOOL_BIN="${APPIMAGETOOL:-}"
if [ -z "$TOOL_BIN" ]; then
  TOOL_BIN="$WORK_DIR/appimagetool-x86_64.AppImage"
  curl -fsSL -o "$TOOL_BIN" \
    "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage"
  chmod 0755 "$TOOL_BIN"
fi

EXTRACT_DIR="$WORK_DIR/tool"
mkdir -p "$EXTRACT_DIR"
if (cd "$EXTRACT_DIR" && "$TOOL_BIN" --appimage-extract >/dev/null 2>&1); then
  TOOL_RUN="$EXTRACT_DIR/squashfs-root/AppRun"
else
  TOOL_RUN="$TOOL_BIN"
fi

OUT_FILE="$OUTPUT_DIR/Limi-${VERSION}-linux-x86_64.AppImage"
ARCH=x86_64 "$TOOL_RUN" --no-appstream "$APPDIR" "$OUT_FILE"
chmod 0755 "$OUT_FILE"

echo "Built Linux AppImage: $OUT_FILE"
