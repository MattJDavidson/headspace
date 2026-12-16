#!/usr/bin/env python3
"""Build an instrumented release bundle in target, leaving the working tree alone."""
import argparse
import json
import os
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
    # Compile the same probes inside private modules in both trees.
    for name in ("audio.rs", "main.rs", "window.m"):
        path = SRC / "src" / name
        code = path.read_text()
        if name == "window.m":
            assert "[window makeKeyAndOrderFront:nil];" in code
            code = code.replace("NSApplicationActivationPolicyRegular", "NSApplicationActivationPolicyAccessory")
            code = code.replace("[window makeKeyAndOrderFront:nil];",
                                "[window orderBack:nil]; [window displayIfNeeded]; [CATransaction flush]; bench_start();")
            code = code.replace("void hs_run(", "static void bench_start(void);\nvoid hs_run(")
            code = code.replace("static PlayerView *player;", "static int frames; static PlayerView *player;")
            code = code.replace("CALayer *layer = player.parts[index];",
                                "frames += index == ScreenLayer; CALayer *layer = player.parts[index];")
        if name == "audio.rs":
            wait = "std::thread::sleep(Duration::from_millis(if idle" if "if idle { 60 }" in code else "self.worker.wait("
            assert code.count(wait) == 1
            code = code.replace(wait, "crate::WAITS.fetch_add(1, Relaxed); " + wait)
        probe = (HERE / name).read_text()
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
    entry.write_text(code)
    mac = SRC / "src/macos.rs"
    mac.write_text(mac.read_text().replace("static PLAYER:", "pub static PLAYER:"))
    for module, item in (("chapters", "read"), ("library", "save_cache")):
        path = SRC / f"src/{module}.rs"
        path.write_text(path.read_text().replace(f"\nfn {item}(", f"\npub fn {item}("))
    # git archive can restore an older mtime than the cached build script.
    (SRC / "build.rs").touch()
    subprocess.run(["./scripts/bundle.sh"], cwd=SRC, check=True)


def launch(mode, preset=0):
    (DATA / "config.json").write_text(json.dumps(dict(volume=0, viz=preset, music_dir=str(LIB))))
    env = dict(os.environ, HOME=str(HOME), BENCH=mode)
    start = time.perf_counter()
    with subprocess.Popen([SRC / "dist/Headspace.app/Contents/MacOS/Headspace"],
                          env=env, stdout=subprocess.PIPE, text=True) as app:
        assert app.stdout.readline().strip() == "paint"
        ms = (time.perf_counter() - start) * 1000
        print(app.communicate(timeout=120)[0], end="", flush=True)
        assert app.returncode == 0
        return ms


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--rev", help="git revision, defaults to the working tree")
    cli.add_argument("--only", choices=["micro", "live", "fixtures", "startup"])
    cli.add_argument("--micro-runs", type=int, default=1, help="independent microbenchmark launches")
    cli.add_argument("--runs", type=int, default=1, help="live playback rounds")
    args = cli.parse_args()
    fixtures()
    if args.only == "fixtures":
        raise SystemExit
    build(args.rev)
    if args.only in (None, "micro"):
        for _ in range(args.micro_runs):
            launch("micro")
    if args.only in (None, "startup"):
        times = [launch("startup") for _ in range(7)]
        print("startup ms", statistics.median(times), times, flush=True)
    if args.only in (None, "live"):
        for _ in range(args.runs):
            for preset in (0, 1, 2, 3, 5):
                launch("live", preset)
