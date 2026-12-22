"""Draws res/steep.ico: a steeping cup. Run `python res/make-icon.py` after a change."""
import math
import struct
import zlib
from pathlib import Path

DARK, SAGE, CREAM = (18, 19, 22), (149, 184, 156), (230, 228, 222)
SIZES = (16, 20, 24, 32, 40, 48, 64, 256)


def box(x, y, cx, cy, hw, hh, r):
    qx, qy = abs(x - cx) - hw + r, abs(y - cy) - hh + r
    return math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r


def colour(x, y, small):
    """The colour at a point of the 64x64 design, or None outside the tile."""
    if box(x, y, 32, 32, 31, 31, 14) > 0:
        return None
    # Cup: straight top, round bottom.
    if 29 <= y <= 36 and 14 <= x <= 42:
        return SAGE
    if y > 36 and ((x - 28) / 14) ** 2 + ((y - 36) / 14) ** 2 <= 1:
        return SAGE
    # Handle and saucer.
    if x > 38 and 4.0 <= math.hypot(x - 42, y - 37) <= (9.0 if small else 8.0):
        return SAGE
    if box(x, y, 29, 54.5, 19, 2.5, 2.5) <= 0:
        return SAGE
    # Steam: two waves, one thick stroke at small sizes.
    for centre in ((28,) if small else (22, 33)):
        if 9 <= y <= 24 and abs(x - centre - 2.6 * math.sin((y - 9) / 15 * 2 * math.pi)) <= (3.6 if small else 2.0):
            return CREAM
    return DARK


def png(size):
    n, rows = 4, []
    for py in range(size):
        row = bytearray(b'\0')
        for px in range(size):
            hits = [colour((px + (i + .5) / n) * 64 / size, (py + (j + .5) / n) * 64 / size, size < 32)
                    for i in range(n) for j in range(n)]
            solid = [h for h in hits if h]
            rgb = [round(sum(c[k] for c in solid) / len(solid)) for k in range(3)] if solid else [0, 0, 0]
            row += bytes(rgb + [round(255 * len(solid) / len(hits))])
        rows.append(bytes(row))

    def chunk(code, data):
        return struct.pack('>I', len(data)) + code + data + struct.pack('>I', zlib.crc32(code + data))

    return (b'\x89PNG\r\n\x1a\n' + chunk(b'IHDR', struct.pack('>IIBBBBB', size, size, 8, 6, 0, 0, 0))
            + chunk(b'IDAT', zlib.compress(b''.join(rows), 9)) + chunk(b'IEND', b''))


images = [png(s) for s in SIZES]
offset = 6 + 16 * len(SIZES)
directory = struct.pack('<HHH', 0, 1, len(SIZES))
for size, data in zip(SIZES, images):
    directory += struct.pack('<BBBBHHII', size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
here = Path(__file__).resolve().parent
(here / 'steep.ico').write_bytes(directory + b''.join(images))
