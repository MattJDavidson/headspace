#!/bin/sh
# Builds dist/Headspace.app. With --install, copies it to ~/Applications.
set -eu
cd "$(dirname "$0")/.."
[ -d skin ] || ./scripts/fetch-skin.sh
# Rebuild std with the same panic strategy as the app. This removes the
# backtrace printer and unwinder, keeping bounds checks in place.
toolchain=nightly-2026-11-17
if ! rustup run "$toolchain" rustc -V >/dev/null 2>&1; then
  rustup toolchain install "$toolchain" --profile minimal --component rust-src
elif ! test -d "$(rustup run "$toolchain" rustc --print sysroot)/lib/rustlib/src/rust/library"; then
  rustup component add --toolchain "$toolchain" rust-src
fi
export MACOSX_DEPLOYMENT_TARGET=14.0
export RUSTFLAGS="-Zunstable-options -Cpanic=immediate-abort -Cforce-unwind-tables=no -Clink-arg=-Wl,-dead_strip,-objc_stubs_small"
# Keep loop vectorization in the player while limiting code duplication.
# Pass this LLVM option only to the final crate on the pinned toolchain.
rustup run "$toolchain" cargo rustc --release --locked --target aarch64-apple-darwin \
  -Zbuild-std=std,panic_abort -Zbuild-std-features=optimize_for_size -- -Cllvm-args=-inline-threshold=30
app=dist/Headspace.app
rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp target/aarch64-apple-darwin/release/headspace "$app/Contents/MacOS/Headspace"

python3 scripts/make-icon.py skin/head.bmp "$app/Contents/Resources/Headspace.icns"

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
