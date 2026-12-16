#!/bin/sh
# Downloads the original Headspace WMP skin (© 2000 Microsoft) and unpacks its
# bitmaps into skin/, which the build embeds. The artwork is not committed.
set -eu
cd "$(dirname "$0")/.."
url='https://w2krepo.somnolescent.net/Windows%20Media%20Player/Skins/Headspace.wmz'
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
curl -fsSL -o "$tmp/Headspace.wmz" "$url"
rm -rf skin && mkdir skin
unzip -q "$tmp/Headspace.wmz" '*.bmp' -d skin
chmod u+w skin/*
echo "skin/: $(ls skin | wc -l | tr -d ' ') bitmaps"
