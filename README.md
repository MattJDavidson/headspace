# Headspace

Local macOS music player in the 2000 WMP Headspace skin. Apple silicon, macOS 14+, Rust 1.99.1.

1. `./scripts/fetch-skin.sh` downloads the skin bitmaps into `skin/` (gitignored, © Microsoft; needed to compile).
2. `cargo build --release`, or `./scripts/bundle.sh --install` for `~/Applications/Headspace.app`.
3. `cargo test`; playback test at volume 0: `HEADSPACE_TEST_MUSIC=<dir> cargo test -- --ignored`.
4. Settings and the tag cache live in `~/Library/Application Support/Headspace/`.
