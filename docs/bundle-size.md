# Signed bundle measurements

> Historical measurements for `46b60a7`. The [combined build](performance.md) has different dependencies, compiler settings and results. To reproduce the numbers below, use the revision named here.

The signed Apple silicon app shrank from 4,895,582 to **394,197 bytes**. That saves 4,501,385 bytes (91.95%) and beats the 470,000-byte budget by 75,803 bytes. The original occupied 12.42 times as many file bytes and 12.09 times as many filesystem blocks.

## Files

Both builds used `./scripts/bundle.sh` on the same arm64 Mac running macOS 27.2.1 with SDK 27.2. The baseline was `2c883a9`. Paths below are relative to `dist/Headspace.app/Contents/`. Bytes are the sum of regular file lengths from `stat -f %z`. Allocated KiB come from `du -ak` for the files and `du -sk dist/Headspace.app` for the total.

| File | Before bytes | After bytes | Before KiB allocated | After KiB allocated |
| --- | ---: | ---: | ---: | ---: |
| `MacOS/Headspace` | 4,414,416 | 361,104 | 4,312 | 356 |
| `Resources/Headspace.icns` | 477,887 | 29,814 | 468 | 32 |
| `Info.plist` | 829 | 829 | 4 | 4 |
| `_CodeSignature/CodeResources` | 2,450 | 2,450 | 4 | 4 |
| **Entire app** | **4,895,582** | **394,197** | **4,788** | **396** |

## Where the savings came from

- The executable accounts for 4,053,312 bytes of savings. AudioToolbox, AVFoundation, MediaPlayer and Foundation replace bundled codecs, tag readers, media controls and JSON libraries. A Vorbis fallback remains for systems without an Ogg decoder. The package build uses a pinned nightly to rebuild Rust's standard library with size optimization and immediate abort on panic.
- The 71 skin images and hit maps used by the renderer occupy 126,348 bytes in the executable. All 901,604 decoded RGBA bytes matched the original build after colour keying. The test suite also checks lossless reconstruction against the uncompressed build output.
- The icon accounts for 448,073 bytes of savings. Extracting both icons with `iconutil` gave byte-identical PNGs for 16, 32, 64 and 256 pixels. macOS scales the nearest available size for other views, including sizes above 256 pixels.

## Mach-O layout

These are the segment and section sizes in bytes from `size -m dist/Headspace.app/Contents/MacOS/Headspace`. Segment sizes include alignment and virtual memory reservations. In particular, `__PAGEZERO` and zero-fill sections occupy no file bytes. A dash means the section was absent. Use the file table above for the size on disk.

| Segment or section | Before bytes | After bytes |
| --- | ---: | ---: |
| **`__PAGEZERO`** | 4,294,967,296 | 4,294,967,296 |
| **`__TEXT`** | 3,620,864 | 311,296 |
| `__TEXT.__text` | 2,058,856 | 146,036 |
| `__TEXT.__stubs` | 2,172 | 1,860 |
| `__TEXT.__stub_helper` | 2,196 | — |
| `__TEXT.__objc_stubs` | 4,288 | 2,316 |
| `__TEXT.__objc_methlist` | 2,108 | 2,108 |
| `__TEXT.__cstring` | 35,854 | 887 |
| `__TEXT.__gcc_except_tab` | 62,324 | 120 |
| `__TEXT.__const` | 1,199,752 | 134,004 |
| `__TEXT.__objc_classname` | 90 | 90 |
| `__TEXT.__objc_methname` | 6,573 | 7,673 |
| `__TEXT.__objc_methtype` | 2,718 | 2,718 |
| `__TEXT.__ustring` | 54 | 54 |
| `__TEXT.__unwind_info` | 30,672 | 4,032 |
| `__TEXT.__eh_frame` | 193,420 | — |
| **`__DATA_CONST`** | 81,920 | 16,384 |
| `__DATA_CONST.__const` | 76,736 | 1,488 |
| `__DATA_CONST.__cfstring` | 1,152 | 2,176 |
| `__DATA_CONST.__objc_classlist` | 16 | 16 |
| `__DATA_CONST.__objc_protolist` | 32 | 32 |
| `__DATA_CONST.__objc_imageinfo` | 8 | 8 |
| `__DATA_CONST.__objc_intobj` | 48 | 72 |
| `__DATA_CONST.__objc_doubleobj` | 16 | 16 |
| `__DATA_CONST.__objc_arraydata` | 24 | 40 |
| `__DATA_CONST.__objc_arrayobj` | 24 | 72 |
| `__DATA_CONST.__got` | 224 | 1,520 |
| **`__DATA`** | 622,592 | 16,384 |
| `__DATA.__la_symbol_ptr` | 1,448 | — |
| `__DATA.__objc_const` | 1,896 | 1,896 |
| `__DATA.__objc_selrefs` | 2,208 | 2,672 |
| `__DATA.__objc_classrefs` | 192 | 240 |
| `__DATA.__objc_superrefs` | 8 | 8 |
| `__DATA.__objc_ivar` | 28 | 28 |
| `__DATA.__objc_data` | 160 | 160 |
| `__DATA.__data` | 598,656 | 528 |
| `__DATA.__thread_vars` | 288 | 144 |
| `__DATA.__thread_data` | 72 | 32 |
| `__DATA.__thread_bss` | 3,888 | 3,840 |
| `__DATA.__common` | 104 | — |
| `__DATA.__bss` | 896 | 40 |
| **`__LINKEDIT`** | 114,688 | 32,768 |

## Reproduce

```sh
./scripts/bundle.sh
./scripts/measure-bundle.sh
cargo test --locked
cargo clippy --release --locked --all-targets -- -D warnings
./scripts/test-playback.sh
```

The measurement script verifies the ad hoc signature first. The package build uses Rust nightly 2026-11-17 with `rust-src`. The test build uses Rust 1.100.1. FFmpeg generates temporary test inputs. It is unnecessary for playback.

The full release suite passed all 27 tests, including the five fixture tests skipped in a normal run. It played 13 non-silent files through the real default Core Audio output at zero player volume. The pre-volume visualization samples measured 0.12–0.18 RMS. The inputs covered MP3, FLAC, AAC, M4A (AAC and ALAC), mono M4B, MP4, 24-bit 96 kHz WAV, AIF, AIFF, CAF, OGG and OGA. Tests also exercised seeking through EOF, the Vorbis fallback, QuickTime-only and Nero-only chapters, resume, artwork, caching, EQ, balance, all six visualization masks, drawer controls and scaled hit testing.

A test copy opened a 760 × 394 window. Live menu interaction, drag and drop, system media keys and visual inspection of the running window remain unverified because the automation host lacked Accessibility and Screen Recording permissions. The minimum deployment target remains macOS 14. Only macOS 27.2.1 was tested.
