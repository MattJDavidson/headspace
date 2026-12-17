# Headspace

Local macOS music player in the 2000 WMP Headspace skin. Apple silicon, macOS 14+, rustup and Xcode Command Line Tools.

1. Run `./scripts/bundle.sh` to fetch the artwork, compile the release build and create `dist/Headspace.app`. Add `--install` to copy it to `~/Applications`.
2. Open Headspace and press ⌘O to choose a folder, or drag music files onto the player. Space toggles playback. Left and right seek, and ⌘← and ⌘→ change tracks.
3. Right-click the skin to rescan, change visualization or select a window size. Settings and the tag cache live in `~/Library/Application Support/Headspace/`.

## Audiobooks and saved positions

Drag a DRM-free `.m4b` audiobook onto the player or include it in your music folder. Each book occupies one playlist row. The seek bar covers the entire book.

- When a book has chapters, Previous and Next, ⌘← and ⌘→, and the media keys move between chapters. Next on the last chapter advances to the next file.
- Open **Playback → Chapters** or right-click the skin and choose **Chapters** to jump by title and start time. A checkmark identifies the current chapter. Jumping while paused keeps playback paused.
- **Playback → Resume** lists up to ten unfinished local files, including music. Reopening a file also resumes it automatically. **Start Over** jumps to the beginning. Both commands are also available by right-clicking the skin.

Headspace remembers the position when you pause, stop, change files or quit normally. Finishing a file clears its position. Positions are stored locally by file path, so moving or renaming a file breaks the link.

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
