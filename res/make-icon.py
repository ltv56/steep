"""Draws res/steep.ico: a drop and its ripples. Run `python res/make-icon.py` after a change."""
import math
import struct
import zlib
from pathlib import Path

GREEN, CREAM = (43, 84, 50), (248, 245, 236)
SIZES = (16, 20, 24, 32, 40, 48, 64, 256)


def box(x, y, cx, cy, hw, hh, r):
    qx, qy = abs(x - cx) - hw + r, abs(y - cy) - hh + r
    return math.hypot(max(qx, 0), max(qy, 0)) + min(max(qx, qy), 0) - r


def drop(x, y, cy, r, tip):
    """A circle and the two straight sides that run from it up to the tip."""
    if math.hypot(x - 32, y - cy) <= r:
        return True
    height = cy - tip
    touch = cy - r * r / height
    half = r * math.sqrt(height * height - r * r) / height
    return tip <= y <= touch and abs(x - 32) <= half * (y - tip) / (touch - tip)


def ripple(x, y, cy, rx, ry, width, rise):
    """The lower half of an ellipse, its ends `rise` degrees up the sides."""
    points = [(32 + rx * math.cos(a), cy + ry * math.sin(a))
              for a in (math.radians(-rise + i * (180 + 2 * rise) / 40) for i in range(41))]
    for (ax, ay), (bx, by) in zip(points, points[1:]):
        dx, dy = bx - ax, by - ay
        t = max(0, min(1, ((x - ax) * dx + (y - ay) * dy) / (dx * dx + dy * dy)))
        if math.hypot(x - ax - t * dx, y - ay - t * dy) <= width:
            return True
    return False


def colour(x, y, small):
    """The colour at a point of the 64x64 design, or None outside the tile."""
    if box(x, y, 32, 32, 31, 31, 15) > 0:
        return None
    # At tray sizes two thin ripples blur together: a bigger drop and one heavy ripple.
    if small:
        mark = drop(x, y, 29, 12.5, 4) or ripple(x, y, 43, 22, 10, 3.4, 10)
    else:
        mark = drop(x, y, 29, 9, 9) or ripple(x, y, 41, 12, 5.5, 1.7, 40) or ripple(x, y, 42, 22, 11, 1.8, 22)
    return CREAM if mark else GREEN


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
