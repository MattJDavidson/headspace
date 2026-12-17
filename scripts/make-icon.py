#!/usr/bin/env python3
"""Writes an ICNS of the Headspace head from skin/head.bmp: red becomes
transparent and the magenta screen hole black. Usage: make-icon.py head.bmp out.icns"""
import struct, subprocess, sys, tempfile, zlib
from pathlib import Path

src, out = sys.argv[1], sys.argv[2]
d = open(src, "rb").read()
off = struct.unpack("<I", d[10:14])[0]
w, h = struct.unpack("<ii", d[18:26])
row = (w * 3 + 3) // 4 * 4
side = max(w, h) + 16
pad_x, pad_y = (side - w) // 2, (side - h) // 2
px = bytearray(side * side * 4)
for y in range(h):
    for x in range(w):
        i = off + (h - 1 - y) * row + x * 3
        b, g, r = d[i], d[i + 1], d[i + 2]
        if (r, g, b) == (255, 0, 0):
            continue
        rgba = (0, 0, 0, 255) if (r, g, b) == (255, 0, 255) else (r, g, b, 255)
        o = ((y + pad_y) * side + x + pad_x) * 4
        px[o:o + 4] = bytes(rgba)
raw = b"".join(b"\0" + bytes(px[y * side * 4:(y + 1) * side * 4]) for y in range(side))
chunk = lambda t, b: struct.pack(">I", len(b)) + t + b + struct.pack(">I", zlib.crc32(t + b) & 0xFFFFFFFF)
png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 6, 0, 0, 0))
png += chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
# Keep a single lossless PNG per size. Duplicate Retina entries and
# interpolating the 234 x 394 original up to 1024 dominate a full iconset.
with tempfile.TemporaryDirectory() as tmp:
    src = Path(tmp) / "head.png"
    iconset = Path(tmp) / "Headspace.iconset"
    iconset.mkdir()
    src.write_bytes(png)
    for size in [16, 32, 64, 256]:
        name = "icon_32x32@2x.png" if size == 64 else f"icon_{size}x{size}.png"
        scaled = iconset / name
        subprocess.run(["sips", "-z", str(size), str(size), src, "--out", scaled],
                       check=True, stdout=subprocess.DEVNULL)
    # Let macOS encode the two small ARGB slots.
    subprocess.run(["iconutil", "-c", "icns", iconset, "-o", out], check=True)

# iconutil recompresses the PNGs. Keep its ARGB entries and replace only
# the PNG deflate streams. This preserves the original filtered scanlines.
icon = Path(out).read_bytes()
entries = bytearray()
offset = 8
while offset < len(icon):
    kind, size = struct.unpack_from(">4sI", icon, offset)
    data = icon[offset + 8:offset + size]
    offset += size
    if data.startswith(b"\x89PNG"):
        source = data
        data, compressed = source[:8], bytearray()
        pos = 8
        while pos < len(source):
            length, tag = struct.unpack_from(">I4s", source, pos)
            if tag == b"IDAT":
                compressed.extend(source[pos + 8:pos + 8 + length])
            elif tag not in (b"eXIf", b"IEND"):
                data += source[pos:pos + 12 + length]
            pos += 12 + length
        data += chunk(b"IDAT", zlib.compress(zlib.decompress(compressed), 9)) + chunk(b"IEND", b"")
    entries.extend(struct.pack(">4sI", kind, len(data) + 8) + data)
Path(out).write_bytes(struct.pack(">4sI", b"icns", len(entries) + 8) + entries)
