"""Usage: python3 scripts/memory/probes.py OUT MP3"""
from pathlib import Path
import subprocess as sp
import sys
import time

out = Path(sys.argv[1]).resolve()
out.mkdir(parents=True)
for modules, modes in [
    ("BARE", "bare"),
    ("HAL", "output"),
    ("FOUNDATION", "link"),
    ("", "link app-init app win win-manual win-draw win-layer win-layer-nine win-layer-nine-text win-layer-nine-bitmap win-layer-rgba win-layer-indexed win-image win-trim"),
    ("MEDIA", "link win win-keys win-keys-now keys-now"),
    ("AUDIO", "link unit queue decode decode-unit decode-queue win-unit win-queue win-decode-unit"),
    ("MEDIA AUDIO", "win-keys-now-unit win-keys-now-queue win-keys-now-unit-trim win-keys-now-decode-unit"),
    ("AV", "link win win-av"),
]:
    if len(sys.argv) > 3 and not set(modes.split()).intersection(sys.argv[3:]):
        continue
    exe = out / (modules.replace(' ', '-') or "UI")
    libs = [] if modules in ("BARE", "FOUNDATION", "HAL") else ["AppKit", "QuartzCore", "CoreText", "ImageIO", "CoreGraphics", "CoreFoundation"]
    for key, name in [("HAL", "CoreAudio"), ("MEDIA", "MediaPlayer"), ("AUDIO", "AudioToolbox"), ("AV", "AVFoundation")]:
        if key in modules:
            libs.append(name)
    flags = ["-x", "c"] if modules in ("BARE", "HAL") else ["-fobjc-arc"]
    if modules == "FOUNDATION":
        flags.append("-DBARE")
    sp.run(["clang", "-Os", *flags, "scripts/memory/probe.m", "-o", exe,
            *["-D"+key for key in modules.split()], *["-Wl,-framework,"+name for name in libs]], check=True)
    for mode in modes.split():
        if len(sys.argv) > 3 and mode not in sys.argv[3:]:
            continue
        name = exe.name + "-" + mode
        with sp.Popen([exe, mode, sys.argv[2]]) as p:
            try:
                time.sleep(2)
                data = sp.check_output(["footprint", "-f", "bytes", "-p", str(p.pid)], text=True)
                (out / (name + ".txt")).write_text(data)
                print(name, data.splitlines()[1], flush=True)
                with (out / (name + ".vmmap")).open("w") as log:
                    sp.run(["vmmap", "-summary", str(p.pid)], stdout=log, check=True)
            finally:
                p.terminate()
