# Headspace runtime measurements

Transport hover fell from 193 µs to 7.74 µs (24.9×), and the mixed library scan fell from 258 ms to 16.3 ms (15.8×). Bars, Spectrogram, prepared Album Art and the FFT analyzer also exceeded 10× in isolation.

Whole-player CPU did not improve by 10×. The four animated presets averaged 25.05 → 29.79 submitted frames per second, with mean process CPU of 3.16% → 3.23% of one core. Scope, Tunnel and Off used more CPU in the recorded intervals. Startup and JSON writes were slightly slower. Results below include these costs.

## Reproduce

Run from the repository root on Apple silicon in a logged-in macOS session with Rust, Xcode Command Line Tools, Python 3 and FFmpeg on PATH. Leave the output device connected. The harness builds its own ad hoc signed bundles under `target/runtime/player`, uses an isolated HOME, orders the window behind other apps and sets player volume to zero. It never installs the app or changes system volume. Each run reuses the same fixtures, so run the two commands sequentially.

```sh
[ -d skin ] || ./scripts/fetch-skin.sh
mkdir -p target
export RUSTUP_TOOLCHAIN=stable  # 1.100.1 during these runs
python3 scripts/runtime/bench.py --rev 2c883a9 --micro-runs 3 | tee target/before.log
cp target/runtime/home/pixels target/before.pixels
cp target/runtime/home/layers target/before.layers
cp "target/runtime/home/Library/Application Support/Headspace/library.json" target/before.json
python3 scripts/runtime/bench.py --micro-runs 3 | tee target/after.log
cmp target/before.pixels target/runtime/home/pixels
cmp target/before.layers target/runtime/home/layers
cmp target/before.json "target/runtime/home/Library/Application Support/Headspace/library.json"
```

Use `--only micro`, `--only startup` or `--only live` to repeat one section. Run the micro suite first to populate the startup cache. Use `--runs 3` for three rounds of live playback. The harness copies either the requested Git tree or the working sources, adds the same probes inside private modules, and invokes the normal release bundler. The copy is disposable. No benchmark switches, test listeners or autoplay code ship in Headspace.

```sh
python3 scripts/runtime/bench.py --only fixtures
cargo test --locked
cargo test --release --locked
cargo clippy --release --locked --all-targets -- -D warnings
HEADSPACE_TEST_MUSIC="$PWD/target/runtime/home/audio" \
HEADSPACE_TEST_BOOK="$PWD/target/runtime/home/book.m4b" \
cargo test --release --locked -- --ignored --test-threads=1 --nocapture
./scripts/bundle.sh
codesign --verify --deep --strict dist/Headspace.app
```

## Measurement boundaries

- Tested on a 10-core Apple M4, macOS 27.2.1, Rust 1.100.1 (the local stable override), FFmpeg 9.1, release profile with thin LTO. Baseline commit `2c883a90e8f65f7f1a82ed30329dd0923157d881`. Each microbenchmark uses a warm-up and seven timed batches. The tables report the median of the batch medians from three independent launches. Speedup divides baseline time by new time, or new throughput by baseline throughput.
- Rendering uses the original 216 × 159 mask, changing levels, full-resolution feedback and a 1/30 s step. The analyzer uses a 1,024-sample two-tone window at 44.1 kHz. UI timings include layer submission on the main thread. Hover switches Play and Next with both drawers open, scrolling changes the first visible track, and the full path invalidates every dynamic layer. The presentation timing measures image creation and assignment inside a transaction. Compositing, scheduling and sound output are included in the live run.
- The library has 20 directories and 1,200 separate APFS file clones, 200 per format in the decode table. A cold scan starts with no in-memory entries and includes sorting and atomic cache replacement. A warm scan must return Unchanged. The OS file cache stays warm. Sort includes a deterministic permutation of the short ASCII titles. The chapter probe uses an M4B with neither representation. A separate real-output test uses a three-chapter M4B.
- Startup measures seven fresh processes from parent launch to window display and first Core Animation flush with a populated cache. This includes process and AppKit initialization. It stops before physical display scanout. The benchmark uses accessory activation policy to avoid taking focus.

## Frames and input

| Workload | Before (µs) | After (µs) | Speedup |
|---|---:|---:|---:|
| Window, FFT and analyzer | 8.987 | 0.788 | 11.41× |
| Heard samples, 1,024 frames | 1.261 | 0.442 | 2.85× |
| Bars | 17.01 | 1.20 | 14.24× |
| Scope | 36.57 | 19.93 | 1.83× |
| Spectrogram | 31.60 | 2.40 | 13.18× |
| Tunnel | 63.70 | 46.68 | 1.36× |
| Album Art | 13.71 | 1.25 | 10.93× |
| Off | 3.217 | 1.392 | 2.31× |
| Screen layer submission | 2.529 | 2.321 | 1.09× |
| Single hit test | 0.0032 | 0.0032 | 1.00× |
| Transport hover | 192.91 | 7.74 | 24.94× |
| Playlist scroll | 189.93 | 50.70 | 3.75× |
| Full redraw | 193.47 | 92.80 | 2.08× |

The Bars renderer updates just the changed spans and peak marks. Spectrogram scrolls packed pixels and keeps the unrounded color history in a ring for transitions. Scope and Tunnel still process full-precision trails. Album Art applies the mask once when the cover arrives. The table measures re-presenting prepared art and excludes artwork loading and masking. Album Art and Off run on demand.

The analyzer caches band boundaries by sample rate and uses Accelerate’s real FFT and squared magnitudes. It takes one square root per band and applies a vector logarithm. The sample tap reads the ring in at most two contiguous slices. Its timing is the median of the five live probes, each timed after warm-up.

The UI compares each layer’s inputs, retains unchanged Core Animation contents, shares a bitmap context across labels and caches up to 128 shaped lines. A direct malloc-backed image provider took 2.81 µs in a trial. The final renderer keeps an immutable Core Foundation copy so the compositor can safely hold an old frame. The screen’s fixed geometry is set once. There is no Metal or IOSurface implementation in this build.

## Library and startup

| Workload | Before (ms) | After (ms) | Speedup |
|---|---:|---:|---:|
| 1,200 uncached files | 257.75 | 16.29 | 15.82× |
| 1,200 unchanged files | 2.172 | 2.013 | 1.08× |
| Load JSON | 0.734 | 0.283 | 2.59× |
| Atomic JSON save | 0.434 | 0.470 | 0.92× |
| Sort | 0.149 | 0.060 | 2.50× |
| Process to first flush | 55.53 | 56.94 | 0.98× |

Reading chapters from the M4B without a chapter table took 30.72 → 19.02 µs. QuickTime still wins when both representations are present. A parse error retries the representations independently.

The scanner uses at most eight tag readers at once. Short seeks stay inside the read buffer, which especially helps the ADTS parser. New and changed files need only one modification-time lookup. The ASCII key path requires every compared field to fit 16 bytes without a NUL. All other libraries keep the Unicode sort. Loading JSON from a byte slice temporarily holds the file in memory. Cache writes still stream. File contents and directory metadata may be hot in the OS cache, so disk speed, tags and format mix affect the scan ratio.

## Playback

| Workload | Before (Msamples/s) | After (Msamples/s) | Speedup |
|---|---:|---:|---:|
| Flat EQ, centered balance | 7040.83 | 10061.81 | 1.43× |
| Ten active bands | 86.03 | 167.05 | 1.94× |

Throughput counts individual 32-bit samples in 1,024-frame stereo blocks, including restoration of the test input. The stereo cascade overlaps independent filter sections while preserving the arithmetic order within each one. Flat EQ still clips out-of-range floating-point input.

Each decoder reads the same 12-second 44.1 kHz stereo file into interleaved floats. Decode includes opening the stream. Seek uses an already open file and includes reaching the target with decoded audio. Symphonia reads through the target packet. ExtAudioFile requests 1,024 frames after the seek. Apple timings are a separate comparison on the optimized run and can vary with system load.

| Format | Decode ms before → after | Seek µs before → after | Apple decode ms | Apple seek µs |
|---|---:|---:|---:|---:|
| MP3 | 4.325 → 4.036 | 30.16 → 28.23 | 7.889 | 99.34 |
| FLAC | 5.272 → 4.967 | 24.78 → 24.28 | 11.877 | 35.63 |
| M4A | 3.988 → 3.712 | 8.33 → 7.69 | 3.868 | 29.07 |
| M4B | 3.953 → 3.711 | 8.34 → 7.70 | 3.866 | 29.08 |
| WAV | 1.183 → 0.173 | 3.89 → 1.70 | 0.224 | 1.17 |
| AAC | 3.963 → 3.711 | 14.19 → 13.56 | 4.016 | 22.81 |

Symphonia retains container handling, accurate seeks and codec support. The player now interleaves stereo in one pass and directly converts complete, untrimmed 16-bit little-endian PCM packets. Apple’s decoder was slower for MP3 and FLAC, and the AAC results varied across runs.

## Packaged playback

The same MP3 plays through the default device at zero volume. Each process warms up for five seconds, then measures a nominal ten seconds using actual elapsed time. The scan has finished and the track notice has expired by then. CPU is process CPU time as a percentage of one core. Wakeups come from Mach TASK_POWER_INFO interrupt wakeups, including audio and AppKit. Decoder waits count entries into a sleep or condition wait. FPS counts screen submissions, excluding physical display refresh. Every run checks the heard clock against elapsed time within 200 ms.

| Preset | FPS before → after | CPU % before → after | Interrupt wakeups/s | Decoder waits/s |
|---|---:|---:|---:|---:|
| Bars | 25.05 → 29.78 | 2.85 → 2.83 | 252.30 → 229.08 | 49.45 → 12.19 |
| Scope | 25.23 → 29.78 | 2.89 → 3.24 | 249.44 → 227.52 | 49.34 → 12.19 |
| Spectrogram | 24.85 → 29.81 | 3.24 → 2.69 | 254.80 → 228.88 | 50.36 → 12.16 |
| Tunnel | 25.08 → 29.78 | 3.63 → 4.17 | 248.90 → 229.74 | 49.03 → 12.19 |
| Off | 0.00 → 0.00 | 0.99 → 1.63 | 223.17 → 201.56 | 47.47 → 12.19 |

While paused with Off selected, decoder waits fell from 14.53 to 0.00/s. Process interrupt wakeups fell from 15.23 to 0.95/s. With the pointer stationary in a transparent area, the configured fallback changed from 60 to 4 Hz. The probe exercises entry and exit through AppKit without moving the real pointer. Mouse movement now triggers hit testing directly.

A reusable dispatch timer keeps background playback close to 30 fps. The decoder parks on pause and EOF. Rune exposes discrete playback events but no capacity callback in push mode, so a full 120 ms queue uses an interruptible 75 ms refill delay. This leaves 45 ms of scheduling margin. CPU values are single intervals on a shared machine and vary with scheduling and window visibility. The extra frames and background audio work limit the whole-process change.


## Fidelity checks

All 21 regular tests passed in both debug and release. All three opt-in release tests passed, as did strict release Clippy, bundling and signature verification. Cargo separately reports a future incompatibility in the existing transitive dependency `block 0.1.6`.

- The two builds produced identical RGBA bytes for 540 controlled frames across six presets and transitions, identical layer geometry and image data for 18 UI states, and identical library JSON. The UI captures include hover, press, drawer changes, seek preview, selection, EQ, the visualization chooser and notice text.
- Those pixel comparisons use matched visualization inputs. Accelerate’s real FFT has different rounding from the scalar FFT. A separate test compares all 64 smoothed bins within 0.0001 at five sample rates, including a DC offset and Nyquist component. A value very near a pixel threshold can round differently during live playback.
- Interleaved PCM matched Symphonia bit for bit for 12 files. These covered MP3, FLAC, raw AAC, AAC in M4A and M4B, ALAC, Ogg Vorbis, CAF, AIFF, and 16-bit, 24-bit and float WAV. The EQ test compares output directly to the original scalar recurrence across mono, stereo and six channels, short packets and live gain changes.
- Muted playback exercised all 12 files, seeks, end of track, pause and resume. The separate chapter test covered rapid skips while paused, saved position restoration and Start Over. Synthetic input covered scaled skin hits, drawer lifetimes and click-through transitions. Physical media keys, Finder drag gestures and the visible Now Playing panel were not manually tested.
