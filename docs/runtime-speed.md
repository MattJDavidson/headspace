# Headspace runtime measurements

> Historical measurements for `9bd13bf`. The [combined build](performance.md) has different dependencies, compiler settings and results. To reproduce the numbers below, use the revision named here.

On an Apple M4 the four animated presets averaged **3.49% → 2.78% of one core** while submitting **25.07 → 29.79 fps**. This is a 20% CPU reduction. Six individual workloads exceeded 10×. The thread profiles below show how much time still goes to audio output and the main thread.

Compared with the first pass, ten-band EQ throughput rose from 167 to 539 Msamples/s. Scope went from 19.93 to 6.21 µs and Tunnel from 46.68 to 17.02 µs. The tables use the original player as the baseline throughout.

## Reproduce

Run from the repository root on Apple silicon with a connected default output device, a logged-in macOS session, Rust, Xcode Command Line Tools, Python 3 and FFmpeg. The harness uses an isolated HOME, configures player volume zero, orders its window behind other apps and never installs anything or changes system volume. Keep other CPU-intensive work out of the live measurements.

```sh
[ -d skin ] || ./scripts/fetch-skin.sh
mkdir -p target
export RUSTUP_TOOLCHAIN=stable
python3 scripts/runtime/bench.py --compare 2c883a9 --micro-runs 3 --runs 3 | tee target/runtime.log
python3 scripts/runtime/bench.py --rev 88392ab --only live | tee target/first-pass.log
```

The comparison builds ad hoc signed release bundles in `target/runtime`, runs both micro suites and seven startup probes each, compares their captures and alternates the bundles for each live preset. Add `--only micro`, `--only startup` or `--only live` to repeat a section. Run micro first to populate the startup cache. Omit `--compare` for the working tree alone. The instrumentation is inserted into disposable copies. The shipping app contains no autoplay or benchmark entry points.

```sh
python3 scripts/runtime/bench.py --only fixtures
cargo test --locked
cargo test --release --locked
cargo clippy --locked --all-targets -- -D warnings
cargo clippy --release --locked --all-targets -- -D warnings
HEADSPACE_TEST_MUSIC="$PWD/target/runtime/home/audio" \
HEADSPACE_TEST_BOOK="$PWD/target/runtime/home/book.m4b" \
cargo test --release --locked -- --ignored --test-threads=1 --nocapture
./scripts/bundle.sh
codesign --verify --deep --strict dist/Headspace.app
```

## Measurement boundaries

- Host was a 10-core Apple M4, macOS 27.2.1, Rust 1.100.1 via the local stable override, FFmpeg 9.1, release with thin LTO. Original revision was `2c883a90e8f65f7f1a82ed30329dd0923157d881`. First pass was `88392ab`.
- Micro measurements use one warm-up, seven timed batches, then the median of the batch medians from three fresh processes. The tap uses 15 live probes per revision. Ratios use unrounded measurements.
- Each live result is the median of three independent processes per preset and revision. The recorded rounds ran original twice, current, original, then current twice. After fixing the overlapping sparks we repeated all three current Tunnel intervals and the full micro suite. The paired command above automates switching between builds more frequently. The first-pass thread profile is a single extra run. Means across presets give each animated preset equal weight. CPU clocks and scheduling on a shared machine vary between intervals.
- Startup measures parent launch through first window display and Core Animation flush with a populated cache, including AppKit initialization. It stops before physical scanout. The probes use accessory activation policy to preserve focus.

## Frames and input

| Workload | Before (µs) | After (µs) | Speedup |
|---|---:|---:|---:|
| Window, FFT and analyzer | 9.220 | 0.777 | 11.86× |
| Heard samples, 1,024 frames | 1.335 | 0.395 | 3.38× |
| Bars | 17.25 | 1.25 | 13.84× |
| Scope | 36.76 | 6.21 | 5.92× |
| Scope moving | 37.11 | 8.58 | 4.32× |
| Spectrogram | 31.90 | 2.46 | 12.96× |
| Tunnel | 63.75 | 17.02 | 3.75× |
| Tunnel moving | 63.52 | 17.85 | 3.56× |
| Album Art | 13.77 | 1.26 | 10.88× |
| Off | 3.273 | 1.431 | 2.29× |
| Screen layer submission | 2.551 | 3.011 | 0.85× |
| Single hit test | 0.0033 | 0.0033 | 1.00× |
| Transport hover | 192.43 | 8.09 | 23.79× |
| Playlist scroll | 193.73 | 52.92 | 3.66× |
| Full redraw | 192.28 | 95.23 | 2.02× |

Rendering uses the full 216 × 159 mask and a 1/30 s step. The standard workload changes spectrum levels, bass and treble while holding the waveform fixed. The moving rows also rotate the 1,024-sample two-tone wave by 17 samples each frame. More Scope pixels stay active with movement. The analyzer uses 44.1 kHz input, cached band limits, Accelerate’s packed real FFT, squared magnitudes, one square root per band and vector logarithms. The heard-sample tap reads at most two ring slices.

Bars updates changed spans and peaks. Spectrogram scrolls packed pixels and maintains a history ring for corners and transitions. Album Art masks the cover when loaded and here measures re-presenting it. Album Art and Off redraw on demand.

Scope and Tunnel retain RGB feedback in half precision with extra range for additive highlights. NEON fades and packs the output in one pass. Scope retires eight-pixel groups after 44 unlit frames. Tunnel precomputes the circle and the horizontal rotation terms, preserves the scalar f32 coordinate order, then gathers four source pixels per iteration. The 34,344 source lookups still cost time, especially as ARM NEON has no arbitrary indexed vector load. The scalar fallback handles Intel Macs. Overlapping sparks add together in single precision before the result is stored in a half-precision trail.

UI timings include layer submission. Hover alternates Play and Next with both drawers open. Scroll changes the first visible track. Full redraw invalidates every dynamic layer. Per-layer input comparisons, a shared text context and a 128-line cache eliminate redundant rendering.

Screen submission alone increased about 0.46 µs. That probe times assignment inside a transaction. The live path also pays for committing and presenting it. The new screen rotates three sRGB BGRA IOSurfaces, checking the layer and compositor before reusing storage. This still copies and swizzles each CPU frame. It falls back to an immutable CGImage when no surface is available. Other layers keep their CGImages.

## Library and startup

| Workload | Before (ms) | After (ms) | Speedup |
|---|---:|---:|---:|
| 1,200 uncached files | 260.91 | 16.00 | 16.31× |
| 1,200 unchanged files | 2.239 | 2.201 | 1.02× |
| Load JSON | 0.738 | 0.286 | 2.58× |
| Atomic JSON save | 0.442 | 0.318 | 1.39× |
| Sort | 0.153 | 0.061 | 2.49× |
| Process to first flush | 55.20 | 51.51 | 1.07× |

The synthetic library has 20 directories and 1,200 APFS file clones, 200 per decode format below. Cold starts with no in-memory entries, reads tags, sorts and atomically replaces the cache. Warm must return Unchanged. Both can benefit from the OS file cache. Sort includes a deterministic permutation of short ASCII titles. The scanner uses at most eight concurrent readers, avoids redundant modification-time queries and buffers short seeks. The ASCII key path requires all fields to fit 16 bytes without a NUL. Other libraries retain Unicode sorting.

The cache loads from a byte slice. Small saves use a pre-sized vector and one file write, then the same atomic rename. Above an estimated 1 MiB the writer streams in 256 KiB chunks. Reading an M4B without chapter tables cost 31.19 → 19.41 µs. QuickTime still takes priority and parse errors retry the representations independently.

The first frame now flushes before menu construction and Now Playing registration. Both still complete before the AppKit event loop runs. This shifts work past first paint. The probe does not measure time to the first media-key event.

## Playback

| Workload | Before (Msamples/s) | After (Msamples/s) | Speedup |
|---|---:|---:|---:|
| Flat EQ, centered balance | 7083.44 | 9913.69 | 1.40× |
| Ten active bands | 85.38 | 538.77 | 6.31× |

The EQ probe counts individual float samples in 1,024-frame stereo blocks including restoring the input and clipping. The four NEON lanes process two successive stereo sections. A one-frame stagger lets the sections advance independently. Each packet primes and drains the pipeline, preserving scalar state on gain changes, seeks and short packets. Mono, multichannel and unpaired sections use scalar filters. Flat EQ still clips out-of-range input.

A separate Apple `vDSP_biquadm` probe took 9.98 µs per block with setup excluded, versus 3.80 µs for the selected cascade. With the same coefficients and input, the largest measured difference against the scalar reference over 32 blocks was 0.00026422, above the requested 0.0001. The NEON implementation passed exact equality checks.

Decoding opens and reads a 12-second 44.1 kHz stereo stream into floats. Seek uses an open file and includes decoding at the target. Symphonia reads through the target packet. ExtAudioFile requests 1,024 frames after the seek. Apple results come from the optimized run.

| Format | Decode ms before → after | Seek µs before → after | Apple decode ms | Apple seek µs |
|---|---:|---:|---:|---:|
| MP3 | 4.330 → 4.176 | 30.33 → 29.23 | 8.103 | 102.73 |
| FLAC | 5.278 → 5.145 | 25.00 → 24.78 | 12.254 | 36.72 |
| M4A | 3.949 → 3.789 | 8.23 → 7.85 | 3.887 | 29.18 |
| M4B | 3.936 → 3.755 | 8.28 → 7.86 | 3.911 | 29.46 |
| WAV | 1.179 → 0.193 | 3.89 → 1.75 | 0.237 | 1.26 |
| AAC | 3.954 → 3.754 | 14.13 → 14.01 | 4.030 | 22.91 |

Symphonia decoded all six test files faster in this run. ExtAudioFile sought faster on WAV. AAC decode timings varied enough across runs for the ordering to change. Symphonia retains coverage across formats and accurate seeks. The player interleaves stereo in one pass and directly converts complete untrimmed 16-bit little-endian PCM packets.

## Packaged playback

The same MP3 plays on the default output at player volume zero. Each process warms up five seconds, then measures a nominal ten seconds using actual elapsed time. The scan and track notice have finished. CPU is process CPU time divided by elapsed time as a percentage of one core. FPS counts screen submissions. Interrupt wakeups use Mach TASK_POWER_INFO. Decoder waits count sleeps and condition waits. Each run checks the heard clock against elapsed time within 200 ms. The largest observed difference was 23 ms.

| Preset | FPS before → after | CPU % | Interrupt wakeups/s | Decoder waits/s | Million instructions/s |
|---|---:|---:|---:|---:|---:|
| Bars | 25.04 → 29.78 | 3.095 → 2.645 | 251.69 → 234.53 | 49.51 → 16.09 | 48.16 → 30.21 |
| Scope | 24.96 → 29.80 | 3.351 → 2.543 | 250.98 → 233.07 | 49.67 → 16.09 | 72.85 → 35.49 |
| Spectrogram | 25.14 → 29.78 | 3.396 → 2.747 | 248.64 → 234.89 | 49.05 → 16.09 | 69.47 → 31.32 |
| Tunnel | 25.14 → 29.78 | 4.100 → 3.188 | 252.59 → 232.13 | 49.34 → 16.09 | 97.32 → 40.63 |
| Off | 0.00 → 0.00 | 1.835 → 1.414 | 229.83 → 208.26 | 49.61 → 16.19 | 29.08 → 22.53 |

The earlier single Off measurement was 0.99% → 1.63%. Fresh original runs ranged from 1.718% to 1.974%, and current runs from 1.345% to 1.427%. The earlier 0.99% was not reproduced. The 23% reduction is relative to the new original-build median.

### Where CPU goes

Mach thread snapshots use stable thread IDs before and after the interval. The table shows CPU milliseconds per wall second. Main includes AppKit and layer commits. Rune is the audio-output worker, I/O is Core Audio’s client thread and AQ is its converter. Other is process CPU minus the named threads, including short-lived workers. The last column measures wall time inside `hs_tick` on the main thread, so it overlaps Main and must not be added. Medians are independent. Process instructions and cycles come from `proc_pid_rusage`.

| Preset | Build | Main | Decode | Rune | I/O | AQ | Other | Tick wall |
|---|---|---:|---:|---:|---:|---:|---:|---:|
| Off | Original | 0.91 | 3.92 | 4.13 | 3.28 | 2.50 | 3.66 | 0.09 |
| Off | First pass | 0.70 | 2.44 | 4.01 | 3.14 | 2.36 | 3.69 | 0.10 |
| Off | Current | 0.65 | 2.29 | 3.47 | 3.49 | 1.73 | 2.52 | 0.09 |
| Bars | Original | 10.84 | 4.09 | 4.53 | 3.74 | 3.03 | 4.72 | 4.58 |
| Bars | First pass | 8.83 | 2.72 | 4.74 | 3.55 | 3.06 | 6.35 | 2.03 |
| Bars | Current | 9.07 | 2.75 | 4.28 | 3.99 | 2.17 | 5.15 | 2.39 |
| Tunnel | Original | 21.54 | 3.88 | 4.19 | 4.06 | 2.87 | 4.46 | 15.28 |
| Tunnel | First pass | 23.28 | 2.75 | 4.94 | 3.80 | 3.30 | 6.83 | 15.87 |
| Tunnel | Current | 14.05 | 2.56 | 4.20 | 3.64 | 2.16 | 4.89 | 7.42 |

Off spends little time in the player tick. Most time goes to audio delivery and decoding. Bars spends more main-thread time outside the measured tick than inside it. Tunnel had the largest tick cost. These are thread totals and elapsed tick measurements, so the remainder cannot all be attributed to a specific Core Animation function.

Rune’s push queue now holds 100 ms with an explicit 60 ms device target, versus 120 ms and a nominal 36 ms. This lets Rune batch larger writes while keeping the combined nominal budget within 4 ms. An 84 ms device trial saved little extra CPU and increased buffering. Actual queue size depends on the device. Rune handles device changes and the heard clock. Its push interface has no capacity callback, so a full queue uses a 55 ms interruptible delay, retaining 45 ms of refill margin. This increases decoder waits compared with the first pass’s 12/s. Seek, resume and stop interrupt the wait.

While paused with Off selected, decoder waits fell from 14.77 to 0.00/s and interrupt wakeups from 15.47 to 0.72/s. A reusable dispatch timer sustains animation. Click-through polling with a stationary pointer fell from 60 Hz to 4 Hz, and pointer motion triggers hit testing directly.

## Verification

- All 24 regular tests passed in debug and release. Both Clippy profiles passed with warnings denied. The signed release bundle passed deep, strict verification. Cargo separately reports future incompatibility in the existing transitive dependency `block 0.1.6`.
- The two builds matched all 720 alpha masks, every retained layer and its geometry across 18 UI states, and the library JSON. The frame comparison includes 540 preset and transition frames and a 180-frame concentrated spark test. The largest RGB difference was 2/255. Bars, Album Art and Off were exact. A separate FFT test compares 64 smoothed bins at five rates within 0.0001. Live FFT rounding can move a pixel at a threshold.
- All three opt-in tests passed. Interleaved PCM matched Symphonia exactly for 12 files, including MP3, FLAC, raw AAC, AAC in M4A and M4B, ALAC, Ogg Vorbis, CAF, AIFF, and 16-bit, 24-bit and float WAV. Muted real output covered all 12, seeking, end-of-track, pause and resume. A three-chapter M4B exercised rapid skips while paused, saved resume and Start Over.
- Automated input covered scaled hit testing, drawer lifetimes and click-through transitions. Physical media keys, Finder drag gestures and the visible Now Playing panel were not manually tested. The Intel C fallback was syntax-checked only.
