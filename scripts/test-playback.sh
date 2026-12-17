#!/bin/bash
# Make non-silent test tracks. Output through the default device is muted
# inside the player. This never changes the Mac's output volume.
set -eu
cd "$(dirname "$0")/.."
[ -d skin ] || ./scripts/fetch-skin.sh
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
clang -O3 -Wall -Wextra -Werror -framework AudioToolbox -framework CoreFoundation \
  scripts/test-ring.c -o "$work/test-ring"
"$work/test-ring"
export HEADSPACE_FIXTURES="$work"
export HEADSPACE_TEST_MUSIC="$work/music"
export HEADSPACE_TEST_BOOK="$work/music/m4b.m4b"
mkdir "$work/music" "$work/art"
sips -s format png skin/head.bmp --out "$work/cover.png" >/dev/null
cat > "$work/tags" <<'TAGS'
;FFMETADATA1
title=Chapter test
artist=Headspace
album=Test Album
track=4/10
disc=2/2
[CHAPTER]
TIMEBASE=1/1000
START=0
END=4000
title=Begin
[CHAPTER]
TIMEBASE=1/1000
START=4000
END=8000
title=Chapter 2
[CHAPTER]
TIMEBASE=1/1000
START=8000
END=12000
title=Part 三
TAGS

for codec in mp3 flac m4a m4b mp4 aac wav aif aiff caf ogg oga alac; do
  ext=$codec
  set --
  case $codec in
    m4b) set -- -ac 1 -f mp4 ;;
    ogg|oga) set -- -f ogg -c:a vorbis -strict experimental ;;
    aif) set -- -f aiff -ar 48000 ;;
    wav) set -- -ar 96000 -c:a pcm_s24le ;;
    alac) set -- -c:a alac; ext=m4a ;;
  esac
  ffmpeg -loglevel error -f lavfi -i sine=frequency=660:duration=12 -i "$work/tags" \
    -map 0:a -ac 2 -filter:a volume=2 -map_metadata 1 -map_chapters 1 "$@" "$work/music/$codec.$ext"
done
for type in mp3 flac m4a; do
  ffmpeg -loglevel error -i "$work/music/$type.$type" -i "$work/cover.png" -map 0:a -map 1 \
    -map_metadata 0 -map_chapters -1 -c copy -disposition:v attached_pic "$work/art/cover.$type"
done
# FFmpeg writes both kinds of chapter table. Hide one atom in each
# copy without moving any sample offsets.
python3 - "$work" <<'PYTHON'
import sys
from pathlib import Path
root = Path(sys.argv[1])
book = (root / "music/m4b.m4b").read_bytes()
for name, atom in [("nero", b"tref"), ("qt", b"chpl")]:
    assert book.count(atom) == 1
    (root / (name + ".m4b")).write_bytes(book.replace(atom, b"free"))
PYTHON
cargo test --release --locked -- --include-ignored --nocapture --test-threads=1
