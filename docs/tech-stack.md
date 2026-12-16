# Tech stack

- Rust 2024 owns the library, playback, input handling and bitmap composition. The pinned dependencies are in `Cargo.lock`.
- AppKit owns the transparent window, menus, file picker and drag and drop. The Objective-C bridge in `src/window.m` calls Rust on the main thread. Background workers wake that thread through the main dispatch queue.
- The build script converts the original skin bitmaps into read-only RGBA data. Core Animation scales and slides the individual parts. The 216 × 159 screen updates independently at up to 30 fps. The seek bar has its own layer and closed drawers retain only their visible ears.
- Symphonia streams one packet at a time on a decoder thread. The default Core Audio output unit consumes a 120 ms ring in `src/output.c`. An extra 1,024 frames in that same ring supply the visualization history. The equalizer, balance and spectrum analysis live in `src/audio.rs` and `src/dsp.rs`.
- Walkdir and Lofty index local files. The scanner shares the current index and skips the cache rewrite when the library is unchanged. Serde JSON streams the cache and shares repeated artist and album strings as it loads. The playlist formats titles and durations for visible rows only.
- A background reader uses mp4ameta for the active M4B only. It tries the QuickTime chapter track, then the Nero chapter list. Switching files drops the previous reader's channel. Chapter changes use the existing audio seek and leave the queue intact.
- The settings file stores up to ten paths with positions in seconds. The player captures the latest requested seek while the decoder catches up. It saves on playback changes and normal quit without a periodic write timer.
- ImageIO decodes a thumbnail on demand for the Album Art preset. The other visualizations run in `src/viz.rs`.
- Souvlaki provides Now Playing and background media commands.

## Measuring memory

The [memory investigation](memory-usage.md) measured 8.83 MB idle, 9.91–10.24 MB six seconds into playback and a 10.91 MB playback peak across five formats. Launch the packaged app through Finder or Launch Services so the allocator settings in Info.plist take effect. For a direct executable launch, prefix the command with `MallocSpaceEfficient=1 MallocMaxMagazines=1`.

The original 20 MB target is for steady playback in a release build with the default Bars preset and the drawers closed. Use a local track long enough for the scan and initial audio setup to finish. Sample macOS physical footprint in bytes, dividing by 1,000,000 for MB.

```sh
footprint --noCategories -f bytes -p "$(pgrep -ix Headspace)"
```

Compare `phys_footprint` during playback with `phys_footprint_peak` over the life of the process. Launch, scanning, album artwork and open panels can raise the peak. Library size, audio device and macOS version also affect the result.

Before the AudioUnit and allocator changes, the packaged release on Apple silicon macOS 27.2.1 used 13.8 MB idle. After the first few seconds of playback, two-second samples ranged from 18.7 to 19.9 MB across four local 44.1 kHz stereo files (MP3, FLAC, AAC in M4A and WAV). The process peaked at 20.3 MB. The test used the default size, Bars, both drawers closed, Now Playing enabled and volume zero on the real audio output. The original build used about 96 MB while playing the same MP3.

With all ten resume positions populated, the packaged release used 19.4–19.8 MB during a 75-second mono AAC M4B with three chapters. The peak after opening menus and switching to an MP3 was 20.4 MB. The ten serialized entries occupied 1,024 bytes with the test paths. Longer books can require larger decoder seek tables.
