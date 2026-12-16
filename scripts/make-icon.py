#!/usr/bin/env python3
"""Writes a square PNG of the Headspace head from skin/head.bmp: red becomes
transparent and the magenta screen hole black. Usage: make-icon.py head.bmp out.png"""
import struct, sys, zlib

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
open(out, "wb").write(png)
