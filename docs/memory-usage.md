# Headspace physical memory on macOS

> Historical measurements for `1fa8f9d`. The [combined build](performance.md) has different dependencies, compiler settings and results. To reproduce the numbers below, use the revision named here.

**The packaged app used 8.83 MB idle and 9.91–10.24 MB six seconds after Play.** Across five formats the reduction at that point was 42.7–44.2%. The highest playback peak fell from 18,187,248 to 10,912,704 bytes. All MB here use 1,000,000 bytes.

The proposed tenfold reduction to 2 MB did not hold up on this machine. A C program linked only to Core Audio and libSystem used **2,982,536 bytes** just running a silent device callback. A transparent AppKit window with the normal event loop used **7,046,032 bytes**. With media commands, Now Playing, a real output AudioUnit and no player, skin or decoder, the reference window used **8,586,152 bytes**. Headspace playing MP3 used 1,441,792 bytes more. These are measured reference points for the tested APIs. They cannot establish a universal lower bound across operating systems, hardware, or every possible architecture.

## Release results

The baseline is commit `2c883a9`. Both endpoints ran as ad hoc signed `dist/Headspace.app` bundles launched by Launch Services. The earlier [tech stack measurements](tech-stack.md) used different files and reported 18.7–19.9 MB playing. All reductions below use this experiment's fresh baseline.

Each column is a separate run. Values are auxiliary `phys_footprint` in bytes at four seconds idle or eight seconds after launching with one track. The driver sends Space at two seconds. The track notice normally clears around six seconds. The middle playback sample was selected consistently across formats.

| Input | Baseline | Allocator only | Audio trial¹ | Final | Saved | Reduction |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle | 13,878,160 | 9,012,136 | 9,175,976 | 8,831,888 | 5,046,272 | 36.4% |
| MP3 | 17,728,496 | 10,961,880 | 9,896,896 | 10,027,944 | 7,700,552 | 43.4% |
| FLAC | 17,777,648 | 10,847,168 | 10,109,864 | 9,913,256 | 7,864,392 | 44.2% |
| M4A | 17,892,312 | 10,748,864 | 10,388,392 | 10,060,712 | 7,831,600 | 43.8% |
| WAV | 17,564,608 | 10,568,640 | 10,224,552 | 10,060,712 | 7,503,896 | 42.7% |
| M4B | 17,925,104 | 11,207,640 | 10,290,088 | 10,240,960 | 7,684,144 | 42.9% |

The allocator-only trial used the original executable with the two new Info.plist settings and a fresh signature. It accounts for 6,766,616 bytes of the MP3 saving. The final build saves another 933,936 bytes. ¹ The intermediate audio trial used the AudioUnit ring, the 14.0 deployment target and abort-on-panic, with the original renderer and cache. It launched the packaged executable directly with the same two allocator variables. The final build retains normal Rust panic behavior. Treat the intermediate numbers as directional. Differences of a few hundred KB also occur across fresh launches.

### Baseline samples in bytes

| Input | 4 s idle or 6 s | 8 s | 10 s | Peak |
| --- | ---: | ---: | ---: | ---: |
| Idle | 13,878,160 | — | — | 13,927,312 |
| MP3 | 17,646,576 | 17,728,496 | 17,728,496 | 18,056,176 |
| FLAC | 17,679,344 | 17,777,648 | 17,777,648 | 18,072,560 |
| M4A | 18,154,456 | 17,892,312 | 17,892,312 | 18,154,456 |
| WAV | 17,449,920 | 17,564,608 | 17,564,608 | 17,843,136 |
| M4B | 17,794,032 | 17,925,104 | 17,941,488 | 18,187,248 |

### Final samples in bytes

| Input | 4 s idle or 6 s | 8 s | 10 s | Peak |
| --- | ---: | ---: | ---: | ---: |
| Idle | 8,831,888 | — | — | 8,930,192 |
| MP3 | 10,290,088 | 10,027,944 | 10,011,560 | 10,699,688 |
| FLAC | 10,306,472 | 9,913,256 | 9,913,256 | 10,535,848 |
| M4A | 10,503,080 | 10,060,712 | 10,060,712 | 10,814,376 |
| WAV | 10,503,080 | 10,060,712 | 9,798,568 | 10,781,608 |
| M4B | 10,634,176 | 10,240,960 | 10,027,968 | 10,912,704 |

The largest observed allocator-only and audio-trial peaks were 12,059,608 and 11,584,424 bytes. A separate longer MP3 run measured 10,159,040 at 10 seconds, 10,060,736 at 30 seconds, 9,995,200 at 60 seconds and 10,142,656 at 66 seconds. Its peak stayed at 10,912,704 from the eight-second sample onward.

The peak is the kernel's `phys_footprint_peak` through the last sample before quit. It includes transient launch, scanning and playback work. macOS supplies a scalar high-water mark. It does not retain the category breakdown at the instant of that peak. The tables below attribute live samples only. The cache stress test and interactive smoke test are separate workloads.

## What changed

- **Heap policy.** The bundle requests `MallocSpaceEfficient=1` and `MallocMaxMagazines=1` using [LSEnvironment](https://developer.apple.com/library/archive/documentation/General/Reference/InfoPlistKeyReference/Articles/LaunchServicesKeys.html). This limits allocator caches and trades some allocation throughput for space. It affects this app at launch. Direct execution bypasses Launch Services. These are [libmalloc tuning switches](https://github.com/apple-oss-distributions/libmalloc/blob/main/src/malloc.c) and behavior may change with macOS. The app works with the default allocator. A separate direct MP3 trial with only the space-efficient setting reached 12,567,512 bytes. Reducing magazines alone with both magazine limits set to one reached 15,991,768. A pressure-relief call gave inconsistent results, so there is no periodic purge.
- **Output and visualization history.** Symphonia still streams one packet at a time. A default output AudioUnit replaces Rune Media's AudioQueue path. The render callback scales interleaved floats, inserts silence on underrun and advances the clock only for consumed frames. The producer reserves 1,024 frames behind the read cursor for visualization history. At 44.1 kHz stereo the 120 ms queue plus history occupies 50,536 bytes of PCM. This removes a separate 65,536-byte mono tap and avoids a second output worker. Matching formats reuse the unit. The player closes it on Stop. Device selection and rate conversion stay with the default output unit.
- **Screen and skin.** Core Graphics takes ownership of finished dynamic bitmaps through a data provider. The release callback returns each allocation to Rust. The idle screen borrows the original black bitmap. There is no persistent writable 137,376-byte screen plus a second CFData copy. The head remains in read-only executable pages. Core Animation may still make its own copies. Idle CoreAnimation increased by 147,456 bytes in this run while the default heap's live allocation fell by 386 KiB. The head contains 4,901 distinct RGBA values. A two-colour indexed probe reduced source bytes fourfold yet still incurred the same 393,216-byte CoreAnimation charge as RGBA. Expanding packed skin data on the heap would also lose file-backed sharing.
- **Library.** The JSON format stays compatible. The deserializer coalesces adjacent identical artist and album strings as it streams the sorted cache. A rescan shares them again after sorting. With 10,000 warm entries, footprint and peak were 18,465,680 and 20,513,680 bytes before, 11,994,024 and 12,403,624 with allocator settings alone, and 10,961,832 and 11,305,896 in the final app. Default-zone live allocations went from 62,286 to 42,795. A trial that waited until the full array was decoded used 11,633,576 bytes and peaked at 11,912,104. The test uses timestamp-matched placeholders with 100 artists and 1,000 albums. It checks that the scanner leaves the cache untouched. This isolates index costs from codec work.

## Physical footprint by category

These are the full dirty columns from `footprint -f bytes -p PID` at four seconds idle and eight seconds in the playback runs. Absent and zero categories both appear as zero. Each column sums to the auxiliary footprint at that sample. Clean and reclaimable pages are excluded. For example, the final MP3 sample also reported 10,584,064 clean and 3,506,176 reclaimable bytes. The tool reads a moving process. At six seconds only, the auxiliary count minus the category total was −180,224 for baseline MP3, +229,376 for baseline M4A and +147,456 for final WAV. The samples above always use the auxiliary fields.

### Baseline

| Dirty bytes | Idle | MP3 | FLAC | M4A | WAV | M4B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `Malloc Small` | 7,421,952 | 10,092,544 | 10,010,624 | 10,158,080 | 9,977,856 | 9,945,088 |
| `__DATA_DIRTY` | 1,341,034 | 1,528,675 | 1,528,675 | 1,528,675 | 1,528,675 | 1,512,291 |
| `__DATA` | 766,126 | 1,028,211 | 995,443 | 1,044,595 | 995,443 | 1,044,595 |
| `Malloc Metadata` | 851,968 | 950,272 | 966,656 | 950,272 | 950,272 | 950,272 |
| `page table` | 639,888 | 705,520 | 705,520 | 689,112 | 672,704 | 705,520 |
| `Untagged` | 311,296 | 638,976 | 638,976 | 638,976 | 638,976 | 638,976 |
| `CoreAnimation` | 622,592 | 622,592 | 622,592 | 622,592 | 622,592 | 622,592 |
| `Stack` | 425,984 | 393,216 | 360,448 | 491,520 | 409,600 | 540,672 |
| `__DATA_CONST` | 81,920 | 540,672 | 540,672 | 540,672 | 540,672 | 540,672 |
| `Malloc Tiny` | 327,680 | 327,680 | 311,296 | 327,680 | 327,680 | 327,680 |
| `__AUTH` | 259,800 | 259,800 | 259,800 | 259,800 | 259,800 | 259,800 |
| `mapped file` | 196,608 | 0 | 180,224 | 0 | 0 | 180,224 |
| `unused dyld shared cache area` | 168,976 | 178,002 | 178,002 | 178,002 | 178,002 | 178,002 |
| `__TPRO_CONST` | 114,616 | 114,616 | 114,616 | 114,616 | 114,616 | 114,616 |
| `IOAccelerator` | 65,536 | 65,536 | 65,536 | 65,536 | 65,536 | 65,536 |
| `IOKit` | 49,152 | 49,152 | 49,152 | 49,152 | 49,152 | 49,152 |
| `__OBJC_RW` | 36,424 | 36,424 | 36,424 | 36,424 | 36,424 | 36,424 |
| `Activity Tracing` | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 |
| `CoreGraphics` | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 |
| `Malloc Nano` | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 |
| `ColorSync` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `CoreServices` | 16,384 | 0 | 16,384 | 0 | 0 | 16,384 |
| `Deferred Reclaim` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `Foundation` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `IOAccelerator (graphics)` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `OS Alloc Once` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `Untagged (media)` | 0 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `__AUTH_CONST` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__CTF` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__FONT_DATA` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__LINKEDIT` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__OBJC_RO` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__TEXT` | 0 | 0 | 0 | 0 | 0 | 0 |
| **Total** | 13,878,160 | 17,728,496 | 17,777,648 | 17,892,312 | 17,564,608 | 17,925,104 |
| Peak through last sample | 13,927,312 | 18,056,176 | 18,072,560 | 18,154,456 | 17,843,136 | 18,187,248 |

### Final

| Dirty bytes | Idle | MP3 | FLAC | M4A | WAV | M4B |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| `Malloc Small` | 2,867,200 | 3,604,480 | 3,457,024 | 3,588,096 | 3,457,024 | 3,555,328 |
| `__DATA_DIRTY` | 1,341,034 | 1,512,291 | 1,512,291 | 1,512,291 | 1,512,291 | 1,512,291 |
| `__DATA` | 766,126 | 962,683 | 929,915 | 979,067 | 929,915 | 979,067 |
| `CoreAnimation` | 770,048 | 622,592 | 622,592 | 622,592 | 622,592 | 622,592 |
| `page table` | 639,888 | 656,296 | 656,296 | 656,296 | 656,296 | 672,704 |
| `Untagged` | 311,296 | 589,824 | 589,824 | 589,824 | 589,824 | 589,824 |
| `Stack` | 409,600 | 327,680 | 393,216 | 360,448 | 344,064 | 360,448 |
| `Dispatch Continuations` | 262,144 | 327,680 | 327,680 | 327,680 | 327,680 | 327,680 |
| `Malloc Metadata` | 262,144 | 327,680 | 327,680 | 327,680 | 327,680 | 311,296 |
| `__AUTH` | 259,800 | 259,800 | 259,800 | 259,800 | 259,800 | 259,800 |
| `mapped file` | 196,608 | 0 | 0 | 0 | 196,608 | 196,608 |
| `unused dyld shared cache area` | 168,976 | 177,994 | 177,994 | 177,994 | 177,994 | 177,994 |
| `Malloc Tiny` | 163,840 | 163,840 | 163,840 | 163,840 | 163,840 | 163,840 |
| `__TPRO_CONST` | 114,616 | 114,616 | 114,616 | 114,616 | 114,616 | 114,616 |
| `__DATA_CONST` | 0 | 98,304 | 98,304 | 98,304 | 98,304 | 98,304 |
| `IOAccelerator` | 65,536 | 65,536 | 65,536 | 65,536 | 65,536 | 65,536 |
| `IOKit` | 49,152 | 49,152 | 49,152 | 49,152 | 49,152 | 49,152 |
| `__OBJC_RW` | 36,424 | 36,424 | 36,424 | 36,424 | 36,424 | 36,424 |
| `Activity Tracing` | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 |
| `CoreGraphics` | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 | 32,768 |
| `ColorSync` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `CoreServices` | 16,384 | 0 | 0 | 0 | 0 | 16,384 |
| `Foundation` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `IOAccelerator (graphics)` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `OS Alloc Once` | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 | 16,384 |
| `__AUTH_CONST` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__CTF` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__FONT_DATA` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__LINKEDIT` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__OBJC_RO` | 0 | 0 | 0 | 0 | 0 | 0 |
| `__TEXT` | 0 | 0 | 0 | 0 | 0 | 0 |
| **Total** | 8,831,888 | 10,027,944 | 9,913,256 | 10,060,712 | 10,060,712 | 10,240,960 |
| Peak through last sample | 8,930,192 | 10,699,688 | 10,535,848 | 10,814,376 | 10,781,608 | 10,912,704 |

### Reading the MP3 result

- Malloc Small fell by 6,488,064 bytes and Malloc Metadata by 622,592. The default zone in `vmmap` shows 940 KiB fewer live allocation bytes and 3,316 KiB less fragmentation. Reclaimable pages and zone accounting mean these two tools' heap totals cannot be added. Dispatch Continuations appeared as a separate 327,680-byte category.
- The loaded-image categories include the shared cache, system libraries and the app. In a separate verbose MP3 comparison, the executable's dirty `__DATA` was 81,920 bytes in both builds despite its 622,592-byte segment. Matching the bundle's macOS 14 minimum enabled chained fixups. The executable's dirty `__DATA_CONST` fell from 81,920 to zero. AudioDSP accounted for 360,448 bytes of dirty `__DATA_CONST` and 32,768 of `__DATA` on AudioQueue. It was absent from the AudioUnit run. This explains the 442,368-byte drop in total dirty `__DATA_CONST`. The driver library had one dirty 16,384-byte page, included in both playback totals.
- A verbose sum of dirty `__DATA`, `__DATA_DIRTY`, `__DATA_CONST`, `__AUTH` and `__TPRO_CONST` by image gave AppKit 397,667 bytes, CoreAudio 144,072, dyld 133,120, QuartzCore 46,676, CoreGraphics 40,186, MediaPlayer 32,896, AGXMetal 32,232, MediaRemote 29,328, AudioToolboxCore 28,020, Metal 18,880, CoreText 18,468, ImageIO 9,488 and IOSurface 856 on the new path. These are selected image pages within the totals. Framework heap objects, caches, XPC and thread activity also affect the process. The standalone probes below capture those combined effects.
- The six CoreAnimation regions measured 384, 64, 64, 48, 32 and 16 KiB. The head-sized probe reproduced the 384 KiB region. IOAccelerator and its graphics category together charged 81,920 bytes. No separate IOSurface, Metal heap or CG raster-data category appeared. The screen's 30 Hz updates do not require a window-sized Rust framebuffer. Other processes such as WindowServer are outside this per-PID metric.
- The final audio-specific `caulk` zones in `vmmap` used 64 KiB for audio buffers, 160 KiB for the global page cache and 16 KiB for the real-time resource. The baseline showed 128, 144 and 48 KiB respectively. The 10 MiB audio buffer zone size is virtual. Untagged includes shared mappings. Neither tool identifies an owning framework for every allocation.

### VM map cross-check

`vmmap -summary` ran immediately after the category samples. Stacks is the reported stack region count. Virtual stacks excludes guards. The remaining heap columns refer to DefaultMallocZone. K and M retain the tool's binary units and rounding. The decoder's 2,080 KiB stack mapping had 48 KiB dirty in a separate wide map. Reducing a virtual stack limit would hardly change physical memory.

#### Baseline

| Input | Stacks | Virtual stacks | Dirty stacks | Dirty heap | Allocations | Live | Fragmented |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle | 11 | 13.3M | 496K | 7248K | 22,049 | 3570K | 3678K |
| MP3 | 10 | 15.8M | 400K | 9856K | 30,445 | 5352K | 4504K |
| FLAC | 10 | 15.8M | 352K | 9776K | 30,256 | 5253K | 4523K |
| M4A | 11 | 16.3M | 480K | 9920K | 30,416 | 5420K | 4500K |
| WAV | 11 | 16.3M | 416K | 9744K | 30,215 | 5261K | 4483K |
| M4B | 12 | 16.8M | 544K | 9728K | 30,650 | 5338K | 4390K |

#### Final

| Input | Stacks | Virtual stacks | Dirty stacks | Dirty heap | Allocations | Live | Fragmented |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| Idle | 12 | 13.8M | 480K | 4448K | 21,711 | 3184K | 1264K |
| MP3 | 8 | 13.2M | 336K | 5600K | 28,686 | 4412K | 1188K |
| FLAC | 9 | 13.7M | 384K | 5536K | 28,753 | 4354K | 1182K |
| M4A | 8 | 13.2M | 384K | 5664K | 28,751 | 4489K | 1175K |
| WAV | 8 | 13.2M | 336K | 5568K | 28,732 | 4333K | 1235K |
| M4B | 8 | 13.2M | 384K | 5632K | 28,788 | 4428K | 1204K |

## Framework experiments

Each mode starts a fresh compiled probe and is sampled after two seconds. Tuned means the same two libmalloc variables as the app. The probe numbers are complete processes in bytes. Compare pairs within a family. Shared initialization, allocator reuse, background activity and page boundaries make the differences non-additive.

| Probe | Default | Tuned |
| --- | ---: | ---: |
| `AUDIO-decode-queue` | 6,636,240 | 4,965,096 |
| `AUDIO-decode-unit` | 5,292,656 | 3,981,984 |
| `AUDIO-decode` | 3,768,824 | 2,834,960 |
| `AUDIO-link` | 1,704,344 | 1,442,176 |
| `AUDIO-queue` | 6,243,024 | 4,866,792 |
| `AUDIO-unit` | 4,768,344 | 3,555,952 |
| `AUDIO-win-decode-unit` | 11,862,952 | 8,504,232 |
| `AUDIO-win-queue` | 12,501,928 | 9,028,544 |
| `AUDIO-win-unit` | 11,469,712 | 8,078,224 |
| `AV-link` | 1,753,496 | 1,474,944 |
| `AV-win-av` | 13,419,432 | 9,749,392 |
| `AV-win` | 10,208,144 | 6,800,248 |
| `BARE-bare` | 1,130,880 | 852,328 |
| `FOUNDATION-link` | 1,573,272 | 1,327,488 |
| `HAL-output` | 3,703,408 | 2,982,536 |
| `MEDIA-AUDIO-win-keys-now-decode-unit` | 13,009,832 | 8,684,456 |
| `MEDIA-AUDIO-win-keys-now-queue` | 13,468,584 | 9,503,656 |
| `MEDIA-AUDIO-win-keys-now-unit-trim` | 12,501,904 | 8,405,928 |
| `MEDIA-AUDIO-win-keys-now-unit` | 12,469,136 | 8,586,152 |
| `MEDIA-keys-now` | 4,489,720 | 2,982,416 |
| `MEDIA-link` | 1,769,880 | 1,474,944 |
| `MEDIA-win-keys-now` | 10,961,808 | 7,308,176 |
| `MEDIA-win-keys` | 10,371,984 | 6,931,320 |
| `MEDIA-win` | 10,109,840 | 6,783,864 |
| `UI-app-init` | 5,898,912 | 4,031,160 |
| `UI-app` | 8,651,616 | 5,489,480 |
| `UI-link` | 1,704,344 | 1,442,176 |
| `UI-win-draw` | 10,404,752 | 7,013,240 |
| `UI-win-image` | 10,421,136 | 7,275,408 |
| `UI-win-layer-nine` | 10,240,912 | 6,783,864 |
| `UI-win-layer` | 10,224,504 | 6,947,704 |
| `UI-win-manual` | 9,143,040 | 6,079,256 |
| `UI-win-trim` | 10,224,504 | 6,947,704 |
| `UI-win` | 10,142,608 | 7,046,032 |
| `UI-win-layer-indexed` | 10,584,976 | 7,259,024 |
| `UI-win-layer-nine-bitmap` | 10,142,608 | 6,767,480 |
| `UI-win-layer-nine-text` | 10,617,744 | 7,127,928 |
| `UI-win-layer-rgba` | 10,601,360 | 7,521,168 |

- `BARE` links libSystem only. `FOUNDATION` adds Objective-C ARC and Foundation. `HAL` is a C AudioDevice IOProc writing silence to the current default output. It omits AppKit, decoding, sample-rate conversion, media controls and a UI. Even this lower-level route exceeded the target by 982,536 bytes. It would also need device-change handling in a player.
- `link` stops before initializing application objects. `app-init` creates NSApplication and runs a CF run loop. `app` uses the normal AppKit event loop. `win` adds a transparent, borderless 760 × 394 buffered window. `manual` pumps events without completing normal AppKit launch. It reached 6,079,256 bytes, still above target, and omits normal lifecycle setup. `draw` uses drawRect without opting into layers. `layer` sets wantsLayer with one or nine solid sublayers. `trim` calls malloc_zone_pressure_relief once. Colour-only layers are cheaper than populated bitmap layers.
- The bitmap label probe draws ten copies of a fixed glyph. The text probe shapes and draws Verdana with CoreText. The latter cost 360,448 bytes more in the tuned pair. In a full-player trial suppressing all labels, MP3 was 9,962,408 bytes compared with 9,896,896 in the audio trial. Keeping Unicode titles, fallback and truncation is worthwhile. The ImageIO probe decodes a thumbnail. The player uses it only on demand.
- `keys` registers a remote play handler. `now` publishes a playing track. Delaying key registration would save about 147 KB in the tuned idle window and break Play before first playback. The app registers commands at launch and waits for a track to publish metadata. A diagnostic build with all media integration removed used 9,405,352 bytes playing MP3. It does not meet the feature requirements.
- `unit` and `queue` feed silence into real output. `decode` also opens an ExtAudioFile, decodes 40 blocks of 1,024 frames and keeps the decoder open. `av` plays the MP3 with a muted AVAudioPlayer. The no-window AUDIO and MEDIA variants still link the UI probe frameworks. With a window and Now Playing, the queue cost 917,504 bytes more than the unit. The separate compact-bundle revision `46b60a7` with native decoding, AV metadata and unpacked skin buffers measured 10,044,328 idle, 11,174,848 on MP3 and 11,633,576 on M4B with the tuned allocator in direct launches. Its disk savings do not translate to this memory target.
- Other instrumented builds tried drawing the head into a layer context (10,273,704 MP3), drawing every part that way (10,961,856), skipping all bitmap presentation (9,405,376) and forcing heap relief after launch and playback (10,290,088). These exploratory direct-launch values used the audio trial and the eight-second sample. They guided the choices above. No feature suppression or custom event loop ships.

## Reproduce

The runs used an Apple silicon Mac on macOS 27.2.1 (26B131), SDK 27.2, 16,384-byte pages, Rust 1.100.1 and FFmpeg 9.1. The active Cargo shim supplied that Rust version despite the older repository pin. Run in a logged-in graphical session with a default audio device. The harness opens new background instances. It does not change the device volume. Playback and the media probes can temporarily take over Now Playing.

From this branch's root, build the original in a disposable source directory and use this branch's test helpers on both bundles. Each output directory must be new. Keep the temporary directories until the tests have finished.

```sh
set -eu
test -d skin || ./scripts/fetch-skin.sh
work=$(mktemp -d)
mkdir "$work/original"
git archive 2c883a9 | tar -x -C "$work/original"
cp -R skin "$work/original/"
cp -R scripts/memory "$work/original/scripts/"
(
  cd "$work/original"
  ./scripts/bundle.sh
  python3 scripts/memory/measure.py "$work/before" idle mp3 flac m4a wav m4b cache
  app=dist/Headspace.app
  plutil -insert LSEnvironment -json '{"MallocSpaceEfficient":"1","MallocMaxMagazines":"1"}' "$app/Contents/Info.plist"
  codesign --force --sign - "$app"
  python3 scripts/memory/measure.py "$work/policy" idle mp3 flac m4a wav m4b cache
)
./scripts/bundle.sh
codesign --verify --strict dist/Headspace.app
python3 scripts/memory/measure.py "$work/after" idle mp3 flac m4a wav m4b cache smoke
tone="$work/after/mp3/Music/Tone.mp3"
python3 scripts/memory/probes.py "$work/default" "$tone"
MallocSpaceEfficient=1 MallocMaxMagazines=1 python3 scripts/memory/probes.py "$work/tuned" "$tone"
```

The [measurement script](../scripts/memory/measure.py) generates 75 seconds of 660 Hz sine at 44.1 kHz per format. The stereo formats use FFmpeg's default encoders. M4B is mono AAC in MP4 with chapters at 0, 25 and 50 seconds and ten saved paths. The idle music folder is empty. Every case uses a fresh HOME, default 1× scale, closed drawers, Bars, Now Playing enabled and zero player volume.

The [launcher](../scripts/memory/launch.m) sets `activates = NO`, requests a new instance and reports its PID. The [playback driver](../scripts/memory/drive.m) is a test-only dylib loaded into the ad hoc signed process. It sends Space to the player view and requests normal termination at 11 seconds. The script verifies that the expected path and an advancing playback position were saved. The idle run loads no driver. The smoke driver is used only for functional checks. None of these helpers are packaged in the app.

Each run writes full category output to `FORMAT-SECONDS.txt` and a VM summary to `FORMAT-SECONDS.vmmap`. For a live PID the equivalent commands and extra per-image checks are

```sh
footprint -f bytes -p "$pid"
vmmap -summary "$pid"
footprint -v -f bytes -p "$pid"
vmmap -w "$pid"
```

The [probe runner](../scripts/memory/probes.py) compiles [probe.m](../scripts/memory/probe.m) with different framework sets. Append individual mode names such as `win-layer-rgba win-layer-indexed` to restrict a run. The extra bitmap and indexed modes were measured in a separate pass. To repeat the long MP3 check in a disposable copy of the helpers, change the driver quit delay from 11 to 68 seconds, the launch timeout from 15 to 72 and the sample list to `[6, 8, 10, 20, 30, 40, 50, 60, 66]`.

## Verification

```sh
mkdir "$work/music"
for ext in mp3 flac m4a wav m4b; do
  cp "$work/after/$ext/Music/Tone.$ext" "$work/music/"
done
cargo test --release --locked
HEADSPACE_TEST_MUSIC="$work/music" HEADSPACE_TEST_BOOK="$work/music/Tone.m4b" \
  cargo test --release --locked -- --include-ignored --test-threads=1 --nocapture
cargo clippy --release --locked --all-targets -- -D warnings
```

The ordinary run passed 19 tests with two fixture tests ignored. All 21 passed with fixtures. Coverage includes balance, EQ, visualization masks, click targets, pause, seek, EOF, chapter selection, saved positions and cache compatibility. The five-track run measured pre-volume RMS of 0.06–0.09. A separate 14-file run also played ADTS AAC, AIF, AIFF, CAF, AAC in MP4, ALAC in M4A, OGA, OGG and 24-bit 96 kHz WAV. Clippy and strict signature verification passed. Cargo still reports a future compatibility warning for the transitive dependency `block 0.1.6`.

The [packaged smoke test](../scripts/memory/smoke.m) invoked the file-opening handler, checked transparent and opaque mouse handling, opened both drawers, selected every visualization and scale, verified the screen dimensions and Now Playing state, counted three chapter items and selected chapter two. Normal quit saved the position at 26.99 seconds. The test exercises handlers in process. Physical media keys, Finder drag delivery, visual appearance, changing the live output device and other macOS versions were not independently tested.
