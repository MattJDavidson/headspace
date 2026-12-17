# Combined performance measurements

The ad hoc signed arm64 app measured **445,810 bytes**. Playback with Bars used **11.52–12.03 MB** at the eight-second sample. The release tests exercised 13 files on the real output at zero player volume. All 720 captured frames and the retained UI layers matched the runtime branch exactly.

These measurements cover the integration of [runtime speed](runtime-speed.md) (`9bd13bf`), [memory usage](memory-usage.md) (`1fa8f9d`) and [bundle size](bundle-size.md) (`46b60a7`). Those reports describe the three separate builds. The combined build was tested on an Apple M4 with macOS 27.2.1, SDK 27.2, Rust 1.100.1, nightly 2026-11-17 for packaging and FFmpeg 9.1.

## Package and memory

The executable used 412,496 bytes, the icon 29,814, Info.plist 1,050 and the signature resources 2,450. Together they used 444 KiB in filesystem blocks. The file lengths came in 24,190 bytes below the 470,000-byte budget and 51,613 bytes above the smallest standalone build. The original signed app at `2c883a9` measured 4,895,582 bytes.

The player crate uses optimization level 2. The package script limits LLVM inlining on that crate, and dependencies and the rebuilt standard library favor size. The window, audio and DSP kernels use Clang level 3. Applying size optimization everywhere cost roughly half the ten-band EQ throughput in an exploratory build. The packaged app retains immediate abort on panic and the smaller icon set up to 256 pixels.

Each row is one fresh Launch Services instance with an isolated home, the bundle’s allocator settings, closed drawers and default scale. Values are process physical footprint in bytes, sampled four seconds after launch for idle and cache, or eight seconds after launch for audio. The test sends Play at two seconds. Peak is the kernel high-water mark through the last sample. Other tests ran on the same machine.

| Case | Sample | Peak |
| --- | ---: | ---: |
| Idle | 9,765,776 | 9,814,928 |
| MP3 | 11,764,672 | 12,518,336 |
| FLAC | 12,026,816 | 12,403,648 |
| M4A | 11,928,512 | 12,305,344 |
| WAV | 11,518,888 | 12,207,016 |
| Mono M4B with chapters | 11,797,464 | 12,436,440 |
| 10,000 cached entries | 12,141,480 | 14,795,616 |

The standalone memory build measured 9.91–10.24 MB playing. The combined build keeps 901,604 bytes of decompressed skin pixels in memory, uses native metadata frameworks and retains screen surfaces for incremental animation. The UI transfers finished control canvases to Core Graphics and borrows the idle screen. The decoder and visualizer share a 120 ms stereo ring with an extra 1,024 frames of history, or 50,536 bytes of samples at 44.1 kHz.

## Runtime

The following paired microbenchmarks used one instrumented release launch per build and the median of seven timed batches after warmup. The first flush took a median 59.09 ms in seven additional launches of the combined build with a populated cache. Timing on a shared machine varies.

| Workload | Runtime branch | Combined |
| --- | ---: | ---: |
| Analyzer | 0.75 µs | 0.73 µs |
| Bars | 1.22 µs | 1.41 µs |
| Scope with moving waveform | 8.60 µs | 8.74 µs |
| Tunnel with moving waveform | 17.58 µs | 17.69 µs |
| Screen submission | 3.02 µs | 2.85 µs |
| Transport hover | 8.37 µs | 9.38 µs |
| Full redraw | 95.43 µs | 105.02 µs |
| Ten-band stereo EQ | 550.85 Msamples/s | 544.35 Msamples/s |
| Scan 1,200 files without cache | 16.68 ms | 175.37 ms |
| Scan 1,200 unchanged files | 2.30 ms | 1.06 ms |
| Load / save JSON cache | 0.28 / 0.38 ms | 2.20 / 2.52 ms |
| Decode 12 seconds of MP3 | 3.97 ms | 8.28 ms |
| Decode 12 seconds of FLAC | 4.92 ms | 12.69 ms |
| Decode 12 seconds of M4A | 3.67 ms | 2.97 ms |

**The main speed tradeoff is reading tags for new files.** AudioFile and AVFoundation replace Lofty. Scans use up to eight concurrent readers for misses and reuse the file walk’s timestamps. Foundation writes the existing JSON schema a row at a time and materializes the full JSON object on load. The resulting Rust index shares adjacent artist and album values. The warm 10,000-entry scan left its cache untouched.

ExtAudioFile replaces Symphonia, with a Vorbis fallback. The decoder requests stereo at the source rate, so the OS handles channel conversion. Codec support, duration estimates and seek behavior can vary by OS. The callback counts rendered frames, excludes silence inserted during underruns and reads the same pre-volume samples used for visualization. A condition variable wakes a parked decoder on seek, resume or stop.

### Live playback

One instrumented process per preset played a muted MP3 for five seconds of warmup and ten seconds of measurement. CPU is a percentage of one core. FPS counts screen submissions. The four animated presets averaged **2.07% CPU at 29.77 fps**. These are single runs. The earlier runtime report used three-run medians.

| Preset | CPU | FPS | Interrupt wakeups/s | Decoder waits/s |
| --- | ---: | ---: | ---: | ---: |
| Bars | 1.934% | 29.76 | 45.94 | 16.18 |
| Scope | 2.051% | 29.76 | 46.04 | 16.18 |
| Spectrogram | 1.749% | 29.79 | 45.79 | 16.00 |
| Tunnel | 2.559% | 29.75 | 45.72 | 15.97 |
| Off | 1.079% | 0.00 | 20.29 | 16.09 |

Across these intervals the reported audio clock advanced within 3 ms of elapsed time using the rounded output. With Off paused for four seconds, the decoder recorded zero additional waits and the process recorded 0.71 interrupt wakeups/s.

## Verification

- Debug and release passed 29 regular tests each. The full release suite passed all 34 tests, including muted playback, seeking through EOF, replacing a pending end event with a paused seek, QuickTime and Nero chapters, resume, tags and artwork. The standalone callback test also passed under AddressSanitizer and UndefinedBehaviorSanitizer.
- Both Clippy profiles passed with warnings denied. The signed app passed deep strict verification and plist validation. The executable declares macOS 14.0 as its minimum.
- The runtime comparison matched all 18 retained-layer states and 720 RGBA frames with zero pixel difference. All 1,200 library rows matched in order and metadata apart from durations. Changed estimates were within 100 ms of the known 12-second source. The largest difference between readers was ADTS AAC at 12.467 s versus 12.028 s.
- The background smoke test opened both drawers, checked click-through and Now Playing state, selected all six presets and three scales, then jumped to chapter two. It saved 26.984 seconds on normal quit. This exercises handlers in process. Physical media keys, Finder drag delivery, live output-device changes, external visual inspection and older OS releases remain unverified.

## Reproduce

Use a logged-in graphical session with a default audio output. The test helpers use temporary libraries, keep player volume at zero and may temporarily register Now Playing. The runtime harness builds disposable instrumented apps under `target/runtime`. Its direct launches apply each bundle’s allocator settings explicitly. Measure disk size on the uninstrumented app.

```sh
[ -d skin ] || ./scripts/fetch-skin.sh
cargo build --release --locked
cargo test --locked
cargo test --release --locked
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --release --locked --all-targets -- -D warnings
./scripts/test-playback.sh
./scripts/bundle.sh
./scripts/measure-bundle.sh
plutil -lint dist/Headspace.app/Contents/Info.plist
python3 scripts/memory/measure.py "$(mktemp -d)/samples" idle mp3 flac m4a wav m4b cache smoke
python3 scripts/runtime/bench.py --compare 9bd13bf --only micro
python3 scripts/runtime/bench.py --only startup
python3 scripts/runtime/bench.py --only live
```
