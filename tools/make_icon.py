"""Draw the Emberstamp app icon (1024x1024 PNG) with the Python standard library only.

Used by the build (`npm run icons`), which then lets `tauri icon` make every size from it.
A glowing seven-segment "8" - the kind of digit a camera date back burns into film - on a
dark rounded square.

    python tools/make_icon.py out.png
"""
import math
import struct
import sys
import zlib

S = 1024


def rounded_rect_alpha(x, y, x0, y0, x1, y1, r):
    """Anti-aliased coverage (0-1) of pixel (x, y) by a rounded rectangle."""
    cx = min(max(x, x0 + r), x1 - r)
    cy = min(max(y, y0 + r), y1 - r)
    d = math.hypot(x - cx, y - cy) - r
    return max(0.0, min(1.0, 0.5 - d))


def main(path):
    # Segments of an "8" in a 48-unit grid (same as the in-app logo), scaled to 1024.
    k = S / 48.0
    segs = [
        (17, 9, 31, 12.4), (17, 22.3, 31, 25.7), (17, 35.6, 31, 39),
        (13, 12.6, 16.4, 21.6), (31.6, 12.6, 35, 21.6), (13, 26, 16.4, 35), (31.6, 26, 35, 35),
    ]
    segs = [(a * k, b * k, c * k, d * k) for a, b, c, d in segs]
    seg_r = 1.7 * k
    bg0, bg1 = (0x2A, 0x20, 0x1C), (0x14, 0x10, 0x0E)
    rows = []
    for y in range(S):
        row = bytearray([0])
        for x in range(S):
            a_bg = rounded_rect_alpha(x + 0.5, y + 0.5, 2 * k, 2 * k, 46 * k, 46 * k, 14 * k)
            t = y / S
            r = bg0[0] * (1 - t) + bg1[0] * t
            g = bg0[1] * (1 - t) + bg1[1] * t
            b = bg0[2] * (1 - t) + bg1[2] * t
            # glow: distance to nearest segment
            dmin = 1e9
            cover = 0.0
            for (x0, y0, x1, y1) in segs:
                cx = min(max(x + 0.5, x0 + seg_r), x1 - seg_r)
                cy = min(max(y + 0.5, y0 + seg_r), y1 - seg_r)
                d = math.hypot(x + 0.5 - cx, y + 0.5 - cy) - seg_r
                dmin = min(dmin, d)
                cover = max(cover, max(0.0, min(1.0, 0.5 - d)))
            glow = math.exp(-max(dmin, 0) / (1.6 * k)) * 0.55 if dmin > 0 else 0.0
            # ink: hot centre, ember edge
            ink = (255, 178, 107) if dmin < -seg_r * 0.4 else (245, 120, 40)
            ember = (232, 89, 12)
            r = r * (1 - glow) + ember[0] * glow
            g = g * (1 - glow) + ember[1] * glow
            b = b * (1 - glow) + ember[2] * glow
            r = r * (1 - cover) + ink[0] * cover
            g = g * (1 - cover) + ink[1] * cover
            b = b * (1 - cover) + ink[2] * cover
            row += bytes((int(r), int(g), int(b), int(a_bg * 255)))
        rows.append(bytes(row))
    raw = b"".join(rows)

    def chunk(kind, data):
        c = struct.pack(">I", len(data)) + kind + data
        return c + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    png = b"\x89PNG\r\n\x1a\n"
    png += chunk(b"IHDR", struct.pack(">IIBBBBB", S, S, 8, 6, 0, 0, 0))
    png += chunk(b"IDAT", zlib.compress(raw, 9))
    png += chunk(b"IEND", b"")
    with open(path, "wb") as f:
        f.write(png)
    print(f"wrote {path}")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) > 1 else "app-icon.png")
