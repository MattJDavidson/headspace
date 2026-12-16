#!/bin/sh
# Logical sizes count file contents. du includes filesystem block rounding.
set -eu
cd "$(dirname "$0")/.."
app=dist/Headspace.app
codesign --verify --strict --deep "$app"
find "$app" -type f -exec stat -f '%z %N' {} + | sort -k2 |
  awk '{print; bytes += $1} END {print bytes, "bytes total"}'
du -ak "$app"
du -sk "$app"
size -m "$app/Contents/MacOS/Headspace"
