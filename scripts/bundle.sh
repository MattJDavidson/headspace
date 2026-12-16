#!/bin/sh
# Builds dist/Headspace.app. With --install, copies it to ~/Applications.
set -eu
cd "$(dirname "$0")/.."
[ -d skin ] || ./scripts/fetch-skin.sh
MACOSX_DEPLOYMENT_TARGET=14.0 cargo build --release
app=dist/Headspace.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/release/headspace "$app/Contents/MacOS/Headspace"

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
python3 scripts/make-icon.py skin/head.bmp "$work/head.png"
mkdir "$work/Headspace.iconset"
for size in 16 32 128 256 512; do
  sips -z $size $size "$work/head.png" --out "$work/Headspace.iconset/icon_${size}x${size}.png" >/dev/null
  double=$((size * 2))
  sips -z $double $double "$work/head.png" --out "$work/Headspace.iconset/icon_${size}x${size}@2x.png" >/dev/null
done
iconutil -c icns "$work/Headspace.iconset" -o "$app/Contents/Resources/Headspace.icns"

cat > "$app/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Headspace</string>
  <key>CFBundleDisplayName</key><string>Headspace</string>
  <key>CFBundleIdentifier</key><string>local.headspace.player</string>
  <key>CFBundleExecutable</key><string>Headspace</string>
  <key>CFBundleIconFile</key><string>Headspace</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>0.1.0</string>
  <key>CFBundleVersion</key><string>1</string>
  <!-- libmalloc reads these process-local settings before main. -->
  <key>LSEnvironment</key>
  <dict>
    <key>MallocSpaceEfficient</key><string>1</string>
    <key>MallocMaxMagazines</key><string>1</string>
  </dict>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>LSApplicationCategoryType</key><string>public.app-category.music</string>
</dict>
</plist>
PLIST
codesign --force --sign - "$app" >/dev/null
echo "built $app ($(du -sh "$app" | cut -f1))"

if [ "${1:-}" = "--install" ]; then
  rm -rf "$HOME/Applications/Headspace.app"
  mkdir -p "$HOME/Applications"
  cp -R "$app" "$HOME/Applications/"
  echo "installed ~/Applications/Headspace.app"
fi
