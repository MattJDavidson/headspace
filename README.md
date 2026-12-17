# Headspace

Local macOS music player in the 2000 WMP Headspace skin. Apple silicon, macOS 14+, rustup and Xcode Command Line Tools.

<p align="center"><img src="docs/headspace.png" width="760" alt="Headspace playing a track with the Bars visualization, with the equalizer drawer open on the left and the playlist drawer open on the right"></p>

> **The skin artwork is not covered by the MIT licence.** It is © 2000 Microsoft, including its appearance in the screenshot above, and the skin files are not in this repository. `./scripts/bundle.sh` runs `./scripts/fetch-skin.sh` when `skin/` is missing. For direct Cargo builds, run the fetch script first. It downloads `Headspace.wmz` from an archive mirror and unpacks its bitmaps into the ignored `skin/` directory, and the build embeds them in the app. Build the app for your own use and do not redistribute it.

1. Run `./scripts/bundle.sh` to fetch the artwork, compile the release build and create `dist/Headspace.app`. Add `--install` to copy it to `~/Applications`.
2. Open Headspace and press ⌘O to choose a folder, or drag music files onto the player. Space toggles playback. Left and right seek, and ⌘← and ⌘→ change tracks.
3. Right-click the skin to rescan, change visualization or select a window size. Settings and the tag cache live in `~/Library/Application Support/Headspace/`.

## Audiobooks and saved positions

Drag a DRM-free `.m4b` audiobook onto the player or include it in your music folder. Each book occupies one playlist row. The seek bar covers the entire book.

- When a book has chapters, Previous and Next, ⌘← and ⌘→, and the media keys move between chapters. Next on the last chapter advances to the next file.
- Open **Playback → Chapters** or right-click the skin and choose **Chapters** to jump by title and start time. A checkmark identifies the current chapter. Jumping while paused keeps playback paused.
- **Playback → Resume** lists up to ten unfinished local files, including music. Reopening a file also resumes it automatically. **Start Over** jumps to the beginning. Both commands are also available by right-clicking the skin.

Headspace remembers the position when you pause, stop, change files or quit normally. Finishing a file clears its position. Positions are stored locally by file path, so moving or renaming a file breaks the link.

## Performance

Measured on an Apple M4 running macOS 27.2.1. Playback figures use a muted MP3 with the drawers closed.

| | Headspace now | Earlier build |
| --- | ---: | ---: |
| Signed app size | 446 KB | 4.9 MB at `2c883a9` |
| Memory while playing (Bars) | 11.8 MB, 12.5 MB peak | 17.7 MB at `2c883a9` |
| Memory when idle | 9.8 MB | 13.9 MB at `2c883a9` |
| CPU, animated visualizations | 2.1% of one core at 30 fps | 3.5% at 25 fps at `2c883a9` |
| CPU, visualization off | 1.1% of one core | 1.8% at `2c883a9` |
| Rescan 1,200 unchanged files | 1.1 ms | 2.2 ms at `2c883a9` |
| Scan 1,200 uncached files | 175 ms | 261 ms at `2c883a9` |
| Launch to first window flush (populated cache) | 59 ms | 55 ms at `2c883a9` |

Memory is the macOS physical footprint and CPU is a percentage of one core. The current live CPU figures are single runs per preset. The first build used about 96 MB while playing, as recorded in [the tech stack](docs/tech-stack.md). See [combined performance measurements](docs/performance.md) for method, tradeoffs and reproduction commands, and the [runtime](docs/runtime-speed.md), [memory](docs/memory-usage.md) and [bundle size](docs/bundle-size.md) reports for each optimization pass.

## Development

The bundle script installs a pinned nightly and its Rust sources with rustup on first use. It rebuilds the standard library for size. Direct Cargo builds and tests use Rust 1.100.1 and the prebuilt standard library. Use `./scripts/measure-bundle.sh` after packaging to verify the signature and inspect the size of the signed app. See [combined performance measurements](docs/performance.md) for the current build, tradeoffs and reproduction commands.

Run `./scripts/fetch-skin.sh` before the first direct Cargo build. The original Microsoft bitmaps download into the ignored `skin/` directory and are embedded at build time.

```sh
cargo build --release --locked
cargo test --release --locked
HEADSPACE_TEST_MUSIC=/path/to/test/tracks cargo test --release --locked plays_seeks_and_ends -- --ignored
HEADSPACE_TEST_BOOK=/path/to/book.m4b cargo test --release --locked chapter_seek_and_resume -- --ignored
```

Run `./scripts/test-playback.sh` with FFmpeg installed to generate temporary fixtures and run the full suite. FFmpeg is only needed to generate test files. The two commands above that use your own files play through the default output at zero volume. Use non-silent files several seconds long and an M4B with at least three chapters. See [the tech stack](docs/tech-stack.md) for the rendering design and memory measurement.

## License

The code is MIT licensed. See [LICENSE](LICENSE). The licence does not cover the Microsoft skin artwork, whether downloaded at build time or shown in the screenshot.
