"""Profile a packaged Headspace with disposable, single-track libraries."""
import json
from pathlib import Path
import subprocess as sp
import sys
import time

out = Path(sys.argv[1]).resolve()
out.mkdir(parents=True)
app = Path("dist/Headspace.app").resolve()
launch = out / "launch"
sp.run(["clang", "-Os", "-fobjc-arc", "-framework", "AppKit",
        "scripts/memory/launch.m", "-o", launch], check=True)
driver = out / "drive.dylib"
sp.run(["clang", "-Os", "-fobjc-arc", "-dynamiclib", "-framework", "AppKit",
        "scripts/memory/drive.m", "-o", driver], check=True)
tags = out / "chapters"
tags.write_text(";FFMETADATA1\n" + "".join(
    f"[CHAPTER]\nTIMEBASE=1/1000\nSTART={i*25000}\nEND={(i+1)*25000}\ntitle=Part {i+1}\n"
    for i in range(3)))


def sample(pid, name, summary):
    data = sp.check_output(["footprint", "-f", "bytes", "-p", str(pid)], text=True)
    (out / (name + ".txt")).write_text(data)
    print(name, *(line.strip() for line in data.splitlines() if "phys_footprint" in line), flush=True)
    if summary:
        with (out / (name + ".vmmap")).open("w") as log:
            sp.run(["vmmap", "-summary", str(pid)], stdout=log, check=True)


for ext in sys.argv[2:] or ["idle", "mp3", "flac", "m4a", "wav", "m4b"]:
    home = out / ext
    music = home / "Music"
    music.mkdir(parents=True)
    config = home / "Library/Application Support/Headspace/config.json"
    config.parent.mkdir(parents=True)
    cfg = {"volume": 0, "window_pos": [10, 50]}
    command = [launch, app, home]
    if ext == "cache":
        # Only the file names, timestamps and cache are read on a warm scan.
        tracks = []
        for i in range(10000):
            path = music / f"Track-{i:05d}.mp3"
            path.touch()
            tracks.append(dict(path=str(path), title=f"Track number {i:05d}", artist=f"Artist name {i//100:03d}",
                               album=f"Studio album number {i//10:04d}", disc=1, number=i%10+1,
                               secs=75.0, mtime=int(path.stat().st_mtime)))
        cache = config.with_name("library.json")
        cache.write_text(json.dumps(dict(root=str(music), tracks=tracks)))
        mtime = cache.stat().st_mtime_ns
    elif ext != "idle":
        if ext == "smoke":
            sp.run(["clang", "-Os", "-fobjc-arc", "-dynamiclib", "-framework", "AppKit",
                    "-framework", "QuartzCore", "-framework", "MediaPlayer", "-framework", "CoreGraphics",
                    "-framework", "IOSurface", "scripts/memory/smoke.m", "-o", out / "smoke.dylib"], check=True)
            sp.run(["sips", "-s", "format", "png", "skin/head.bmp", "--out", music / "cover.png"], check=True)
        track = music / ("Tone." + ("m4b" if ext == "smoke" else ext))
        opts = ["-ac", "2"]
        if ext in ("m4b", "smoke"):
            opts = ["-i", tags, "-map_chapters", "1", "-ac", "1", "-f", "mp4"]
            cfg["recent"] = [{"path": str(home / f"{n}.m4b"), "seconds": 15} for n in range(10)]
        sp.run(["ffmpeg", "-loglevel", "error", "-f", "lavfi", "-i",
                "sine=frequency=660:sample_rate=44100:duration=75", *opts, track], check=True)
        command.append(out / "smoke.dylib" if ext == "smoke" else driver)
    config.write_text(json.dumps(cfg))
    with sp.Popen(command, stdout=sp.PIPE, text=True) as proc:
        pid = int(proc.stdout.readline())
        start = time.monotonic()
        seconds = [4] if ext in ("idle", "cache") else [6, 8, 10]
        for second in ([] if ext == "smoke" else seconds):
            time.sleep(max(0, start + second - time.monotonic()))
            sample(pid, f"{ext}-{second}", second in (4, 8))
        if proc.wait(timeout=18):
            raise RuntimeError("Launch or termination failed")
        if ext == "cache":
            assert cache.stat().st_mtime_ns == mtime, "warm scan rewrote the cache"
        elif ext != "idle":
            entry = json.loads(config.read_text())["recent"][0]
            assert entry["path"] == str(track) and entry["seconds"] > 5, entry
            if ext == "smoke":
                state = json.loads(config.read_text())
                assert state["eq_open"] and state["pl_open"] and state["viz"] == 5 and state["scale"] == 2
                assert 25 <= entry["seconds"] < 30, entry
            print("saved", entry["seconds"], flush=True)
