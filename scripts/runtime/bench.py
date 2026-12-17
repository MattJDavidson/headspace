#!/usr/bin/env python3
"""Build an instrumented release bundle in target, leaving the working tree alone."""
import argparse
import json
import os
import plistlib
from pathlib import Path
import shutil
import statistics
import subprocess
import time

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
WORK = ROOT / "target/runtime"
HOME = WORK / "home"
DATA = HOME / "Library/Application Support/Headspace"
AUDIO = HOME / "audio"
LIB = HOME / "Music"
SRC = WORK / "player"


def fixtures():
    DATA.mkdir(parents=True, exist_ok=True)
    AUDIO.mkdir(exist_ok=True)
    LIB.mkdir(exist_ok=True)
    for ext in ("mp3", "flac", "m4a", "m4b", "wav", "aac"):
        path = AUDIO / f"track.{ext}"
        if not path.exists():
            subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                            "aevalsrc=0.3*sin(2*PI*220*t)+0.2*sin(2*PI*937*t)|0.3*sin(2*PI*440*t):s=44100:d=12",
                            str(path)], check=True)
        for i in range(200):
            dest = LIB / f"Album {i // 10:02}" / f"Song {i:03}.{ext}"
            if not dest.exists():
                dest.parent.mkdir(exist_ok=True)
                subprocess.run(["cp", "-c", path, dest], check=True)
    for name, codec in (("alac.m4a", "alac"), ("track.aiff", "pcm_s16be"), ("track.caf", "pcm_s16le"),
                        ("track.ogg", "vorbis"), ("pcm24.wav", "pcm_s24le"), ("float.wav", "pcm_f32le")):
        if not (AUDIO / name).exists():
            subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", AUDIO / "track.wav",
                            "-strict", "experimental", "-c:a", codec, AUDIO / name], check=True)
    book = HOME / "book.m4b"
    if not book.exists():
        metadata = HOME / "chapters.txt"
        metadata.write_text(";FFMETADATA1\n" + "".join(
            f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i*4000}\nEND={(i+1)*4000}\ntitle=Part {i+1}\n"
            for i in range(3)))
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-i", AUDIO / "track.m4b",
                        "-i", metadata, "-map_chapters", "1", "-c", "copy", book], check=True)
    live = HOME / "live.mp3"
    if not live.exists():
        subprocess.run(["ffmpeg", "-loglevel", "error", "-y", "-stream_loop", "7", "-i",
                        AUDIO / "track.mp3", "-c", "copy", live], check=True)


def build(revision):
    if not (ROOT / "skin").exists():
        subprocess.run([ROOT / "scripts/fetch-skin.sh"], cwd=ROOT, check=True)
    SRC.mkdir(exist_ok=True)
    for folder in ("src", "scripts"):
        shutil.rmtree(SRC / folder, ignore_errors=True)
    files = ["src", "scripts", "build.rs", "Cargo.lock", "Cargo.toml", "rust-toolchain.toml"]
    if revision:
        archive = subprocess.check_output(["git", "archive", revision, *files], cwd=ROOT)
        subprocess.run(["tar", "-xf", "-"], cwd=SRC, input=archive, check=True)
    else:
        for name in files:
            (shutil.copytree if (ROOT / name).is_dir() else shutil.copy2)(ROOT / name, SRC / name)
    if not (SRC / "skin").exists():
        (SRC / "skin").symlink_to(ROOT / "skin")
    native = (SRC / "src/audio.c").exists()
    # Compile the same probes inside private modules in both trees.
    for name in ("audio.rs", "dsp.rs", "main.rs", "window.m"):
        path = SRC / "src" / name
        code = path.read_text()
        if name == "window.m":
            assert "[window makeKeyAndOrderFront:nil];" in code
            code = code.replace("NSApplicationActivationPolicyRegular", "NSApplicationActivationPolicyAccessory")
            if "[CATransaction flush];" in code:
                connect = "setupRemoteCommands();" if native else "hs_connect_media();"
                assert connect in code
                code = code.replace("[window makeKeyAndOrderFront:nil];", "[window orderBack:nil];")
                code = code.replace("[CATransaction flush];",
                                    '[CATransaction flush]; if (!strcmp(getenv("BENCH"), "startup")) bench_start();')
                code = code.replace(connect, connect + " bench_start();")
            else:
                code = code.replace("[window makeKeyAndOrderFront:nil];",
                                    "[window orderBack:nil]; [window displayIfNeeded]; [CATransaction flush]; bench_start();")
            code = code.replace("void hs_run(", "static void bench_start(void);\nvoid hs_run(")
            code = code.replace("static PlayerView *player;", "static double tickTime; static int frames; static PlayerView *player;")
            code = code.replace("double delay = hs_tick(repaint);",
                                "double t0 = CACurrentMediaTime(); double delay = hs_tick(repaint); "
                                "tickTime += CACurrentMediaTime() - t0;")
            code = code.replace("CALayer *layer = player.parts[index];",
                                "frames += index == ScreenLayer; CALayer *layer = player.parts[index];")
        if name == "audio.rs" and native:
            for wait in ("drop(self.ready.wait(", "drop(self.ready.wait_timeout("):
                assert code.count(wait) == 1
                code = code.replace(wait, "crate::WAITS.fetch_add(1, std::sync::atomic::Ordering::Relaxed); " + wait)
        elif name == "audio.rs":
            wait = "std::thread::sleep(Duration::from_millis(if idle" if "if idle { 60 }" in code else "self.worker.wait("
            assert code.count(wait) == 1
            code = code.replace(wait, "crate::WAITS.fetch_add(1, Relaxed); " + wait)
        probe = (HERE / ("native.rs" if native and name == "audio.rs" else name)).read_text()
        if name == "window.m" and "hs_free_pixels" in code:
            probe = probe.replace("270, 59);", "270, 59, false);")
        if "IOSurfaceCreate(" in code:
            probe = "#define HS_SURFACES\n" + probe
        if name == "audio.rs" and "struct Stream" in code and "impl Stream" not in code:
            probe = probe.replace("let mut samples = Default::default();",
                                  "let mut storage: Option<SampleBuffer<f32>> = None;")
            probe = probe.replace("let Ok(_) = s.decode(&p, &mut samples) else { continue };",
                                  """let Ok(d) = s.decoder.decode(&p) else { continue };
                let buf = storage.get_or_insert_with(|| SampleBuffer::new(65536, *d.spec()));
                buf.copy_interleaved_ref(d);
                let samples = buf.samples();""")
        path.write_text(code + "\n" + probe)
    entry = SRC / "src/main.rs"
    code = entry.read_text().replace("fn main() {", 'fn main() { assert!(std::env::var_os("BENCH").is_some());')
    if "pub painted:" in (SRC / "src/player.rs").read_text():
        code = code.replace("// FORCE_FULL", "s.painted = None;")
    if native:
        code = code.replace("let rx = library::spawn_scan", """
        static MAIN: std::sync::OnceLock<std::thread::Thread> = std::sync::OnceLock::new();
        MAIN.get_or_init(std::thread::current);
        let rx = library::spawn_scan""").replace("Arc::new(|| {})", "|| MAIN.get().unwrap().unpark()")
        code = code.replace("rx.into_iter().find(|msg| !matches!(msg, ScanMsg::Progress(_))).unwrap()",
                            """let start = Instant::now();
        loop {
            if let Some(msg) = rx.take() {
                if !matches!(msg, ScanMsg::Progress(_)) { break msg }
            }
            assert!(start.elapsed().as_secs() < 30);
            std::thread::park_timeout(std::time::Duration::from_secs(30));
        }""")
        code = code.replace("library::save_cache(&root, &s.library)",
                            'library::write_cache(&config::data_dir().join("library.json"), &root, &s.library)')
    entry.write_text(code)
    mac = SRC / "src/macos.rs"
    mac.write_text(mac.read_text().replace("static PLAYER:", "pub static PLAYER:"))
    for module, item in (("chapters", "read"), ("library", "write_cache" if native else "save_cache")):
        path = SRC / f"src/{module}.rs"
        path.write_text(path.read_text().replace(f"\nfn {item}(", f"\npub fn {item}("))
    # git archive can restore an older mtime than the cached build script.
    (SRC / "build.rs").touch()
    subprocess.run(["./scripts/bundle.sh"], cwd=SRC, check=True)


def launch(mode, preset=0, bundle=SRC / "dist/Headspace.app"):
    (DATA / "config.json").write_text(json.dumps(dict(volume=0, viz=preset, music_dir=str(LIB))))
    env = dict(os.environ, HOME=str(HOME), BENCH=mode)
    # Direct launches bypass Launch Services. Honor the bundle's own heap policy.
    with (bundle / "Contents/Info.plist").open("rb") as plist:
        env.update(plistlib.load(plist).get("LSEnvironment", {}))
    start = time.perf_counter()
    with subprocess.Popen([bundle / "Contents/MacOS/Headspace"],
                          env=env, stdout=subprocess.PIPE, text=True) as app:
        assert app.stdout.readline().strip() == "paint"
        ms = (time.perf_counter() - start) * 1000
        print(app.communicate(timeout=120)[0], end="", flush=True)
        assert app.returncode == 0
        return ms


def verify():
    """Compare retained layers, library data and all six presets including transitions."""
    if (WORK / "before/layers").read_bytes() != (WORK / "after/layers").read_bytes():
        raise ValueError("layers differ")
    # Foundation escapes slashes and writes object keys in a different order.
    # Preserve exact order and fields. For changed durations, compare the
    # new reader to the 12 s source, since Lofty overestimates ADTS here.
    before, after = [json.loads((WORK / side / "library.json").read_text()) for side in ("before", "after")]
    max_seconds = 0.0
    if len(before["tracks"]) != len(after["tracks"]):
        raise ValueError("track count differs")
    for a, b in zip(before["tracks"], after["tracks"]):
        old, new = a.pop("secs"), b.pop("secs")
        max_seconds = max(max_seconds, abs(old - new))
        if old != new and not abs(new - 12) < 0.1:
            raise ValueError(f"unexpected duration for {b['path']}: {new}")
    if before != after:
        raise ValueError("library metadata or order differs")
    print(f"Max library duration delta {max_seconds:.5f}s", flush=True)
    size = 216 * 159 * 4
    peak = 0
    with (WORK / "before/pixels").open("rb") as ref, (WORK / "after/pixels").open("rb") as new:
        for i in range(720):
            a, b = ref.read(size), new.read(size)
            if len(a) != size or len(b) != size or a[3::4] != b[3::4]:
                raise ValueError(f"frame {i} missing or alpha mask changed")
            if a == b:
                continue
            # Scope and Tunnel leave fading trails, including while the
            # spectrogram scrolls out the previous frame.
            delta = max(abs(x - y) for x, y in zip(a, b))
            if i < 60 or 420 <= i < 540 or delta > 2:
                raise ValueError(f"frame {i} exceeds RGB tolerance (delta {delta})")
            peak = max(peak, delta)
        if ref.read(1) or new.read(1):
            raise ValueError("unexpected extra frames")
    print(f"Matched layers, library and 720 frame masks. Maximum RGB delta {peak}/255.", flush=True)


def benchmark(args):
    fixtures()
    if args.only == "fixtures":
        return
    builds = [("before", args.compare), ("after", None)] if args.compare else [("player", args.rev)]
    bundles = []
    for label, revision in builds:
        print(f"Building {label} ({revision or 'working tree'})", flush=True)
        build(revision)
        bundle = SRC / "dist/Headspace.app"
        if args.compare:
            dest = WORK / label
            dest.mkdir(exist_ok=True)
            shutil.rmtree(dest / "Headspace.app", ignore_errors=True)
            bundle = Path(shutil.copytree(bundle, dest / "Headspace.app"))
        bundles.append((label, bundle))
        if args.only in (None, "micro"):
            for _ in range(args.micro_runs):
                launch("micro", bundle=bundle)
            if args.compare:
                for path in (HOME / "pixels", HOME / "layers", DATA / "library.json"):
                    shutil.copy2(path, dest)
        if args.only in (None, "startup"):
            times = [launch("startup", bundle=bundle) for _ in range(7)]
            print("startup ms", statistics.median(times), times, flush=True)
    if args.compare and args.only in (None, "micro"):
        verify()
    if args.only in (None, "live"):
        for run in range(args.runs):
            for preset in (5, 0, 3, 1, 2):
                for label, bundle in (reversed(bundles) if run % 2 else bundles):
                    print(f"Live {label} round {run + 1}", flush=True)
                    launch("live", preset, bundle)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    versions = cli.add_mutually_exclusive_group()
    versions.add_argument("--rev", help="git revision, defaults to the working tree")
    versions.add_argument("--compare", help="also build this revision, compare captures and alternate live runs")
    cli.add_argument("--only", choices=["micro", "live", "fixtures", "startup"])
    cli.add_argument("--micro-runs", type=int, default=1, help="independent microbenchmark launches")
    cli.add_argument("--runs", type=int, default=1, help="live playback rounds")
    benchmark(cli.parse_args())
