# Tech stack

- Rust 2024 owns the library, playback, input handling and bitmap composition. The pinned dependencies are in `Cargo.lock`.
- AppKit owns the transparent window, menus, file picker and drag and drop. The Objective-C bridge in `src/window.m` calls Rust on the main thread. Background workers wake that thread through the main dispatch queue.
- The build script applies the original colour keys and packs the RGBA bitmaps into a single lossless LZMA stream. The player decompresses them once with libcompression. The renderer and hit tests share the same pixels. Core Animation scales and slides the individual parts. The 216 × 159 screen updates independently at up to 30 fps. The seek bar has its own layer and closed drawers retain only their visible ears.
- The renderer compares each layer’s inputs and reuses Core Text lines. Finished UI canvases transfer to Core Graphics after their bitmap context closes. The screen uses a separate pool of up to three sRGB IOSurfaces with a copied CGImage fallback. Bars and Spectrogram update the previous CPU frame in place. When idle, the CPU renderer borrows the black screen bitmap.
- A dispatch worker decodes local files with AudioToolbox (ExtAudioFile) and falls back to rustb-vorbis when the system cannot open Ogg Vorbis. It processes interleaved stereo floats at the source sample rate. A default output Audio Unit reads a 120 ms ring without locking or allocating. Only rendered frames advance the clock. A further 1,024 frames in the same allocation retain pre-volume history for the visualizer. Changing tracks can reuse the unit at the same sample rate. Seek, resume and stop interrupt the worker’s condition wait.
- The stereo equalizer processes pairs of biquads using NEON and preserves each active band’s delay state across gain changes. Accelerate computes the real FFT. Scope and Tunnel use half-precision feedback with native kernels in `src/trails.c`.
- Darwin's fts walks the library and follows links with cycle detection. The scanner uses modification times from that walk and reads only changed tags with AudioFile and AVFoundation. Up to eight dispatch jobs share each batch. The index shares adjacent artist and album strings and skips unchanged cache writes. Foundation reads the existing JSON format and writes each cache row separately to a temporary file before renaming it.
- A background task reads the active M4B's QuickTime chapter track with AVFoundation. If no track is available it checks for a Nero chapter list. Switching files drops the previous task's result slot. Chapter changes use the existing audio seek and leave the queue intact.
- The settings file stores up to ten paths with positions in seconds. The player captures the latest requested seek while the decoder catches up. It saves on playback changes and normal quit without a periodic write timer.
- ImageIO decodes a thumbnail on demand for the Album Art preset. The other visualizations run in `src/viz.rs`.
- MediaPlayer publishes Now Playing metadata and sends remote commands to the main dispatch queue.

## Measuring memory

The [combined build measurements](performance.md) include the signed bundle, memory, runtime and verification commands. Launch Services reads the bundle’s `MallocSpaceEfficient=1` and `MallocMaxMagazines=1` settings. Running the executable directly bypasses those settings unless the caller passes them.

The 20 MB target is for steady playback in a release build with the default Bars preset and the drawers closed. Use a local track long enough for the scan and initial audio setup to finish. Sample macOS physical footprint in bytes, dividing by 1,000,000 for MB.

```sh
footprint --noCategories -f bytes -p "$(pgrep -ix Headspace)"
```

Compare `phys_footprint` during playback with `phys_footprint_peak` over the life of the process. Launch, scanning, album artwork and open panels can raise the peak. Library size, audio device and macOS version also affect the result.

### Historical results before the bundle changes

These numbers apply to the Symphonia and Rune build at `2c883a9`. The new build keeps the decompressed skin on the heap and uses system codecs. Measure it separately.

On an Apple silicon Mac running macOS 27.2.1, the packaged release used 13.8 MB idle. After the first few seconds of playback, two-second samples ranged from 18.7 to 19.9 MB across four local 44.1 kHz stereo files (MP3, FLAC, AAC in M4A and WAV). The process peaked at 20.3 MB. The test used the default size, Bars, both drawers closed, Now Playing enabled and volume zero on the real audio output. The original build used about 96 MB while playing the same MP3.

With all ten resume positions populated, the packaged release used 19.4–19.8 MB during a 75-second mono AAC M4B with three chapters. The peak after opening menus and switching to an MP3 was 20.4 MB. The ten serialized entries occupied 1,024 bytes with the test paths. Longer books can require larger decoder seek tables.
