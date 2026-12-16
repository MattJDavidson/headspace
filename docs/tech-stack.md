# Tech stack

- Rust 2024; dependency versions are in `Cargo.toml` and `Cargo.lock`.
- UI and windowing: Rune (pinned git rev), a transparent borderless window drawing the skin bitmaps.
- Decoding: symphonia, streamed per track on a worker thread.
- Output: Rune's `AudioOutput` (Core Audio); EQ, balance and FFT visualizations are in-crate (`dsp.rs`, `viz.rs`).
- Tags: lofty. Library walk: walkdir. Cover art: image. Settings: serde_json.
- Now Playing and background media keys: souvlaki. Click-through: Objective-C runtime calls in `macos.rs`.
