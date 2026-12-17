#!/bin/zsh
# Pakker skrivebordsappen som «Rust Chat.app» med ikon.
#   scripts/macos-app.sh            → target/Rust Chat.app
#   scripts/macos-app.sh --installer → kopierer også appen til ~/Applications
set -euo pipefail
cd "${0:A:h}/.."

cargo build --release -q -p rust-chat-app
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' app/Cargo.toml | head -1)
APP="target/Rust Chat.app"
rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/rust-chat-app "$APP/Contents/MacOS/rust-chat-app"

# Ikonet tegnes av appen selv, og iconutil lager .icns av det.
TMP=$(mktemp -d)
./target/release/rust-chat-app --ikon "$TMP/ikon.png" 1024
mkdir "$TMP/AppIcon.iconset"
for s in 16 32 128 256 512; do
  sips -z $s $s "$TMP/ikon.png" --out "$TMP/AppIcon.iconset/icon_${s}x${s}.png" >/dev/null
  sips -z $((s * 2)) $((s * 2)) "$TMP/ikon.png" --out "$TMP/AppIcon.iconset/icon_${s}x${s}@2x.png" >/dev/null
done
iconutil -c icns "$TMP/AppIcon.iconset" -o "$APP/Contents/Resources/AppIcon.icns"
rm -rf "$TMP"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Rust Chat</string>
  <key>CFBundleDisplayName</key><string>Rust Chat</string>
  <key>CFBundleIdentifier</key><string>io.github.evkir79.rust-chat</string>
  <key>CFBundleExecutable</key><string>rust-chat-app</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>LSMinimumSystemVersion</key><string>11.0</string>
  <key>LSApplicationCategoryType</key><string>public.app-category.social-networking</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSMicrophoneUsageDescription</key><string>Rust Chat bruker mikrofonen til talechatten.</string>
</dict>
</plist>
PLIST

# Ad hoc-signatur, så macOS godtar appen på denne maskinen.
codesign --force --deep --sign - "$APP" >/dev/null 2>&1 || true
echo "Laget $APP (v$VERSION)"

if [[ "${1:-}" == "--installer" ]]; then
  mkdir -p ~/Applications
  rm -rf ~/Applications/"Rust Chat.app"
  cp -R "$APP" ~/Applications/
  echo "Installert i ~/Applications/Rust Chat.app"
fi
