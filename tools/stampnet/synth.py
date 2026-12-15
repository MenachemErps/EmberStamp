"""Synthetic camera date stamps for training the stamp reader.

Every sample is a crop around one stamp row, the way the engine cuts it out of a scan:
LED dashes, dot matrix or solid seven-segment digits, orange / red / yellow / yellow-green glow,
slant, faint or burnt-out ink, on busy backgrounds (stripes, leaves, red stitching, white
walls), then blur, grain, JPEG and resizing. Some samples hold no stamp at all (label "") so the
reader learns to say nothing rather than invent a date.

Only numpy and Pillow are needed. `prepare` must stay identical to `stampnet::prepare` in Rust.
"""
import io
import math
import random

import numpy as np
from PIL import Image, ImageDraw, ImageFilter

H_IN = 32          # network input height
W_IN = 256         # network input width (padded)
ALPHABET = "0123456789' "   # class i+1 is ALPHABET[i]; class 0 is the CTC blank
SEGMENTS = {
    "0": "abcdef", "1": "bc", "2": "abdeg", "3": "abcdg", "4": "bcfg",
    "5": "acdfg", "6": "acdefg", "7": "abc", "8": "abcdefg", "9": "abcdfg",
}


def encode(text):
    return [ALPHABET.index(c) + 1 for c in text]


# ----------------------------------------------------------------------------- dates
def random_date_text(rng):
    y = rng.randint(1970, 2029)
    m = rng.randint(1, 12)
    d = rng.randint(1, 28 if m == 2 else (30 if m in (4, 6, 9, 11) else 31))
    pad = rng.random() < 0.12
    fm = f"{m:02d}" if pad else str(m)
    fd = f"{d:02d}" if pad else str(d)
    yy = f"{y % 100:02d}"
    r = rng.random()
    if r < 0.55:
        t = f"{fm} {fd} '{yy}"
    elif r < 0.72:
        t = f"{fd} {fm} '{yy}"
    else:
        t = f"'{yy} {fm} {fd}"
    return t


def random_text(rng):
    r = rng.random()
    if r < 0.08:
        return ""  # no stamp
    if r < 0.12:
        return "^"  # a real stamp upside down: not readable this way up
    t = random_date_text(rng)
    if r < 0.15:
        # Part of a stamp (the crop cut it): keep a run of whole groups.
        groups = t.split(" ")
        a = rng.randint(0, len(groups) - 1)
        b = rng.randint(a + 1, len(groups))
        t = " ".join(groups[a:b])
    return t


# ----------------------------------------------------------------------------- glyphs
def stamp_mask(text, h, rng):
    """Draw `text` as a float mask with digit height `h` px. Returns (mask, x0, x1)."""
    S = 4  # supersampling
    style = rng.choices(["dash", "dot", "solid"], [0.55, 0.3, 0.15])[0]
    w = h * rng.uniform(0.48, 0.64)
    t = h * rng.uniform(0.09, 0.17)
    gap = h * rng.uniform(0.03, 0.2) if style != "solid" else h * 0.01
    slant = rng.uniform(0.0, 0.24) if rng.random() < 0.75 else 0.0
    pitch = w + h * rng.uniform(0.14, 0.32)
    space = h * rng.uniform(0.3, 1.0)
    ndots = rng.choice([3, 4, 5])
    # layout
    xs = []
    x = 0.0
    for ch in text:
        if ch == " ":
            x += space
        elif ch == "'":
            xs.append((ch, x))
            x += t + h * rng.uniform(0.12, 0.3)
        else:
            xs.append((ch, x))
            x += pitch
    total_w = x + h * slant + 2 * h
    pad = h
    W = int((total_w + 2 * pad) * S) + 4
    Hh = int((h + 2 * pad) * S) + 4
    img = Image.new("L", (W, Hh), 0)
    dr = ImageDraw.Draw(img)
    y0 = pad
    bright = lambda: int(255 * rng.uniform(0.75, 1.0))  # segments differ a little

    def P(px, py):
        # slant: lean right, measured from the bottom of the digit
        return ((px + pad + slant * (y0 + h - py)) * S, py * S)

    def bar(xa, ya, xb, yb, horiz):
        v = bright()
        if style == "dot":
            r = t * 0.55
            for k in range(ndots):
                f = k / (ndots - 1)
                cx = xa + r + f * (xb - xa - 2 * r) if horiz else (xa + xb) / 2
                cy = (ya + yb) / 2 if horiz else ya + r + f * (yb - ya - 2 * r)
                (px, py) = P(cx, cy)
                dr.ellipse([px - r * S, py - r * S, px + r * S, py + r * S], fill=v)
        else:
            pts = [P(xa, ya), P(xb, ya), P(xb, yb), P(xa, yb)]
            dr.polygon(pts, fill=v)

    for ch, x in xs:
        if ch == "'":
            th = h * rng.uniform(0.2, 0.32)
            lean = rng.uniform(0.0, 0.15) * h
            pts = [P(x + lean, y0), P(x + lean + t, y0), P(x + t, y0 + th), P(x, y0 + th)]
            dr.polygon(pts, fill=bright())
            continue
        mid = y0 + h / 2
        y1 = y0 + h
        g = gap
        for s in SEGMENTS[ch]:
            if s == "a":
                bar(x + g, y0, x + w - g, y0 + t, True)
            elif s == "d":
                bar(x + g, y1 - t, x + w - g, y1, True)
            elif s == "g":
                bar(x + g, mid - t / 2, x + w - g, mid + t / 2, True)
            elif s == "f":
                bar(x, y0 + g, x + t, mid - g / 2, False)
            elif s == "e":
                bar(x, mid + g / 2, x + t, y1 - g, False)
            elif s == "b":
                bar(x + w - t, y0 + g, x + w, mid - g / 2, False)
            elif s == "c":
                bar(x + w - t, mid + g / 2, x + w, y1 - g, False)
    img = img.resize((W // S, Hh // S), Image.BILINEAR)
    m = np.asarray(img, dtype=np.float32) / 255.0
    return m, pad, pad + x


# ----------------------------------------------------------------------------- backgrounds
def rand_color(rng, kind=None):
    kind = kind or rng.choice(["dark", "mid", "light", "any", "red", "green", "white"])
    if kind == "dark":
        return np.array([rng.uniform(0, 0.3) for _ in range(3)])
    if kind == "light":
        return np.array([rng.uniform(0.6, 1.0) for _ in range(3)])
    if kind == "white":
        v = rng.uniform(0.8, 0.98)
        return np.array([v + rng.uniform(-0.04, 0.02), v, v + rng.uniform(-0.04, 0.04)]).clip(0, 1)
    if kind == "red":
        return np.array([rng.uniform(0.5, 0.95), rng.uniform(0.05, 0.35), rng.uniform(0.05, 0.3)])
    if kind == "green":
        return np.array([rng.uniform(0.0, 0.25), rng.uniform(0.15, 0.45), rng.uniform(0.0, 0.25)])
    if kind == "mid":
        return np.array([rng.uniform(0.25, 0.65) for _ in range(3)])
    return np.array([rng.random() for _ in range(3)])


def background(Hh, W, rng):
    base = rand_color(rng)
    img = Image.new("RGB", (W, Hh), tuple(int(255 * c) for c in base))
    dr = ImageDraw.Draw(img)
    layers = rng.randint(0, 3)
    for _ in range(layers):
        kind = rng.choice(["stripes", "blobs", "rects", "gradient", "lines"])
        c = tuple(int(255 * v) for v in rand_color(rng))
        if kind == "stripes":
            period = rng.uniform(4, 30)
            ang = rng.uniform(0, math.pi)
            dx, dy = math.cos(ang), math.sin(ang)
            n = int((W + Hh) / period) + 4
            wid = period * rng.uniform(0.3, 0.6)
            L = W + Hh
            for k in range(-n, n):
                cx, cy = W / 2 + dy * k * period, Hh / 2 - dx * k * period
                pts = [(cx - dx * L - dy * wid / 2, cy - dy * L + dx * wid / 2),
                       (cx + dx * L - dy * wid / 2, cy + dy * L + dx * wid / 2),
                       (cx + dx * L + dy * wid / 2, cy + dy * L - dx * wid / 2),
                       (cx - dx * L + dy * wid / 2, cy - dy * L - dx * wid / 2)]
                dr.polygon(pts, fill=c)
        elif kind == "blobs":
            for _ in range(rng.randint(3, 25)):
                r = rng.uniform(3, Hh * 0.6)
                x, y = rng.uniform(0, W), rng.uniform(0, Hh)
                cc = c if rng.random() < 0.6 else tuple(int(255 * v) for v in rand_color(rng))
                dr.ellipse([x - r, y - r * rng.uniform(0.4, 1), x + r, y + r * rng.uniform(0.4, 1)], fill=cc)
        elif kind == "rects":
            for _ in range(rng.randint(1, 5)):
                x, y = rng.uniform(-W * 0.2, W), rng.uniform(-Hh * 0.2, Hh)
                dr.rectangle([x, y, x + rng.uniform(5, W), y + rng.uniform(5, Hh)], fill=c)
        elif kind == "gradient":
            a = np.asarray(img, dtype=np.float32) / 255
            g = np.linspace(rng.uniform(-0.3, 0.3), rng.uniform(-0.3, 0.3), W)[None, :, None]
            img = Image.fromarray((np.clip(a + g, 0, 1) * 255).astype(np.uint8))
            dr = ImageDraw.Draw(img)
        elif kind == "lines":
            # red stitching / thin bright marks: a classic false stamp
            col = tuple(int(255 * v) for v in rand_color(rng, rng.choice(["red", "light"])))
            y = rng.uniform(0, Hh)
            step = rng.uniform(3, 12)
            x = rng.uniform(0, step)
            th = rng.uniform(1, 3)
            while x < W:
                dr.line([x, y, x + step * 0.6, y + rng.uniform(-1, 1)], fill=col, width=int(th))
                x += step
    a = np.asarray(img, dtype=np.float32) / 255
    if rng.random() < 0.5:
        a = np.asarray(Image.fromarray((a * 255).astype(np.uint8)).filter(
            ImageFilter.GaussianBlur(rng.uniform(0.5, 3))), dtype=np.float32) / 255
    return a


INKS = [
    ((1.0, 0.45, 0.12), 0.45),  # orange
    ((1.0, 0.25, 0.10), 0.2),   # red-orange
    ((1.0, 0.85, 0.25), 0.18),  # yellow
    ((0.85, 1.0, 0.3), 0.1),    # yellow-green
    ((1.0, 0.65, 0.2), 0.07),   # amber
]


def ink_color(rng):
    c = rng.choices([i[0] for i in INKS], [i[1] for i in INKS])[0]
    return np.clip(np.array(c) + np.array([rng.uniform(-0.08, 0.08) for _ in range(3)]), 0, 1)


# ----------------------------------------------------------------------------- one sample
def sample(rng):
    """Returns (uint8 HxWx3 crop, label text)."""
    text = random_text(rng)
    h = rng.uniform(14, 70)  # digit height in the scan, px
    flip = text == "^"
    draw_text = random_date_text(rng) if (not text or flip) else text
    m, sx0, sx1 = stamp_mask(draw_text, h, rng)
    if flip:
        m = m[::-1, ::-1].copy()
        sx0, sx1 = m.shape[1] - sx1 - h * 0.25, m.shape[1] - sx0
        text = ""
    elif not text:
        m = m * 0.0
    Hm, Wm = m.shape
    bg = background(Hm, Wm, rng)
    # glow and core
    mi = Image.fromarray((m * 255).astype(np.uint8))
    glow = np.asarray(mi.filter(ImageFilter.GaussianBlur(rng.uniform(0.6, 2.5) * h / 25)), dtype=np.float32) / 255
    sharp = np.asarray(mi.filter(ImageFilter.GaussianBlur(rng.uniform(0.0, 0.8) * h / 25)), dtype=np.float32) / 255
    strength = rng.uniform(0.3, 1.0) if rng.random() < 0.8 else rng.uniform(0.15, 0.35)
    glow_k = rng.uniform(0.2, 0.9)
    c = ink_color(rng)[None, None, :]
    tint_k = rng.uniform(0.4, 0.9)
    lum = bg.mean(axis=2, keepdims=True)
    on = m > 0.5
    for _ in range(4):
        inten = np.clip(sharp * strength + glow * glow_k * strength, 0, 1)[..., None]
        screen = 1 - (1 - bg) * (1 - inten * c)
        tint = bg * (1 - inten * (1 - c) * tint_k)
        out = screen * (1 - lum ** 2) + tint * lum ** 2
        # A person must be able to see it: no labels on invisible ink.
        if not on.any() or np.abs(out - bg)[on].max(axis=-1).mean() >= 0.07:
            break
        strength = min(1.0, strength * 1.6)
        tint_k = min(1.0, tint_k * 1.3)
    if rng.random() < 0.4:  # burnt-out core
        core = np.clip(sharp * strength - 0.6, 0, 1)[..., None] * rng.uniform(0.5, 2)
        out = out + (1 - out) * np.clip(core, 0, 1)
    out = np.clip(out, 0, 1)
    # crop around the stamp like the engine does
    ml, mr = rng.uniform(0.1, 2.5) * h, rng.uniform(0.1, 2.5) * h
    mt, mb = rng.uniform(0.05, 0.5) * h, rng.uniform(0.05, 0.5) * h
    top = int(max(0, (Hm - h) / 2 - mt))
    bot = int(min(Hm, (Hm + h) / 2 + mb))
    left = int(max(0, sx0 - ml))
    right = int(min(Wm, sx1 + h * 0.25 + mr))
    out = out[top:bot, left:right]
    if out.shape[0] < 4 or out.shape[1] < 4:
        out = np.clip(bg, 0, 1)
    im = Image.fromarray((out * 255).astype(np.uint8))
    if rng.random() < 0.3:
        im = im.rotate(rng.uniform(-2.5, 2.5), resample=Image.BILINEAR, expand=False, fillcolor=tuple(int(255 * v) for v in bg[0, 0]))
    if rng.random() < 0.6:
        im = im.filter(ImageFilter.GaussianBlur(rng.uniform(0.2, 1.3) * h / 25))
    a = np.asarray(im, dtype=np.float32) / 255
    # film grain / scanner noise (some of it per channel)
    sd = rng.uniform(0.005, 0.07)
    a = a + np.random.default_rng(rng.randint(0, 2**31)).normal(0, sd, a.shape).astype(np.float32)
    im = Image.fromarray((np.clip(a, 0, 1) * 255).astype(np.uint8))
    if rng.random() < 0.35:
        f = rng.uniform(0.35, 0.8)
        w0, h0 = im.size
        im = im.resize((max(4, int(w0 * f)), max(4, int(h0 * f))), Image.BILINEAR).resize((w0, h0), Image.BILINEAR)
    if rng.random() < 0.4:
        buf = io.BytesIO()
        im.save(buf, "JPEG", quality=rng.randint(35, 92))
        im = Image.open(io.BytesIO(buf.getvalue())).convert("RGB")
    return np.asarray(im, dtype=np.uint8), text


# ----------------------------------------------------------------------------- network input
def prepare(rgb):
    """uint8 HxWx3 -> float32 3 x H_IN x W_IN. Mirrors `stampnet::prepare` in Rust."""
    h, w = rgb.shape[:2]
    nw = int(round(w * H_IN / max(h, 1)))
    nw = max(8, min(W_IN, nw))
    im = Image.fromarray(rgb).resize((nw, H_IN), Image.BILINEAR)
    x = np.asarray(im, dtype=np.float32) / 255.0
    m = float(x.mean())
    s = float(x.std())
    x = (x - m) / (s + 0.05)
    out = np.zeros((3, H_IN, W_IN), dtype=np.float32)
    out[:, :, :nw] = x.transpose(2, 0, 1)
    return out


if __name__ == "__main__":
    # Contact sheet for eyeballing the data.
    import sys
    rng = random.Random(int(sys.argv[1]) if len(sys.argv) > 1 else 0)
    rows = []
    for i in range(24):
        img, t = sample(rng)
        im = Image.fromarray(img)
        im = im.resize((max(1, int(im.width * 48 / im.height)), 48))
        canvas = Image.new("RGB", (520, 64), (40, 40, 40))
        canvas.paste(im.crop((0, 0, min(im.width, 400), 48)), (0, 8))
        ImageDraw.Draw(canvas).text((405, 25), repr(t), fill=(255, 255, 255))
        rows.append(canvas)
    sheet = Image.new("RGB", (520, 64 * len(rows)))
    for i, r in enumerate(rows):
        sheet.paste(r, (0, 64 * i))
    sheet.save(sys.argv[2] if len(sys.argv) > 2 else "sheet.png")
