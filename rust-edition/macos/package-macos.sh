#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
VERSION="$(sed -nE 's/^version = "([^"]+)"/\1/p' "$ROOT/Cargo.toml" | head -n 1)"
if [[ -z "$VERSION" ]]; then
  echo "Could not determine crate version from Cargo.toml" >&2
  exit 1
fi
BUILD="${ULTRATONE_BUILD:-1}"
if ! [[ "$BUILD" =~ ^[0-9]+$ ]]; then
  BUILD="1"
fi

BIN="$ROOT/target/aarch64-apple-darwin/release/ultratone"
if [[ ! -f "$BIN" ]]; then
  BIN="$ROOT/target/release/ultratone"
fi
if [[ ! -f "$BIN" ]]; then
  echo "Missing compiled macOS release binary. Run cargo build --release --target aarch64-apple-darwin first." >&2
  exit 1
fi

OUT="$ROOT/release"
STAGE="$OUT/macos-stage-$VERSION"
APP="$OUT/Ultratone.app"
rm -rf "$STAGE" "$APP"
mkdir -p "$STAGE" "$APP/Contents/MacOS" "$APP/Contents/Resources"

cp -f "$BIN" "$APP/Contents/MacOS/ultratone"
chmod 755 "$APP/Contents/MacOS/ultratone"
cp -f "$ROOT/macos/Info.plist" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleShortVersionString $VERSION" "$APP/Contents/Info.plist"
/usr/libexec/PlistBuddy -c "Set :CFBundleVersion $BUILD" "$APP/Contents/Info.plist"

if [[ -f "$ROOT/ultratone-spicetify.js" ]]; then
  cp -f "$ROOT/ultratone-spicetify.js" "$APP/Contents/Resources/ultratone-spicetify.js"
fi
if [[ -f "$ROOT/README.md" ]]; then
  cp -f "$ROOT/README.md" "$APP/Contents/Resources/README.md"
fi

PNG="$ROOT/assets/ultratone.png"
if [[ -f "$PNG" ]]; then
  ICONSET="$STAGE/AppIcon.iconset"
  mkdir -p "$ICONSET"
  for size in 16 32 128 256 512; do
    sips -z "$size" "$size" "$PNG" --out "$ICONSET/icon_${size}x${size}.png" >/dev/null
    double=$((size * 2))
    sips -z "$double" "$double" "$PNG" --out "$ICONSET/icon_${size}x${size}@2x.png" >/dev/null
  done
  iconutil -c icns "$ICONSET" -o "$APP/Contents/Resources/AppIcon.icns"
fi

codesign --force --deep --sign - "$APP"

ZIP_PATH="$OUT/Ultratone-macOS-arm64.zip"
rm -f "$ZIP_PATH"
ditto -c -k --sequesterRsrc --keepParent "$APP" "$ZIP_PATH"

DMG_STAGE="$STAGE/dmg"
mkdir -p "$DMG_STAGE"
cp -R "$APP" "$DMG_STAGE/Ultratone.app"
ln -s /Applications "$DMG_STAGE/Applications"

DMG_PATH="$OUT/Ultratone-macOS-arm64.dmg"
rm -f "$DMG_PATH"
hdiutil create -volname "Ultratone $VERSION" -srcfolder "$DMG_STAGE" -ov -format UDZO "$DMG_PATH" >/dev/null

echo "$ZIP_PATH"
echo "$DMG_PATH"
