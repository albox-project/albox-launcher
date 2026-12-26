#!/usr/bin/env python3
"""Flatten the Penpot media exports into the two artwork images.

Standard library only; run with `python3 -I`. `--check` compares a fresh
composite with the committed files. No layer is ever scaled.
"""

import hashlib
import os
import struct
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
EXPORT = os.path.join(HERE, "export")

# (file, sha256, width, height, x, y), bottom layer first.
SETS = {
    "art-rest.png": [
        ("artwork.png", "854bbf70b45325cc6fed8aae1ba02877b1371ef99a06bf08327114f2fc4f063d", 992, 580, 0, 0),
        ("disc-ring.png", "56622dcaee436cbb5518373c746abe1f1098406b771146f93e8dc107fe17ed7a", 320, 320, 336, 130),
        ("disc-groove.png", "47f9e626955712e7cfabf2944c0c1e163d072b1a6159aa8359be8ab48412c22a", 200, 200, 396, 190),
        ("disc-center.png", "291a926749803be9aa725fe062e6048cafe69589bfa391aebbb2eb7ef6c3cd1e", 84, 84, 454, 248),
        ("disc-spindle.png", "5e66261bf2209be773da04fa9db69311d08581470faed906a257ff60fcfa4c50", 20, 20, 486, 280),
    ],
    "art-focus.png": [
        ("focus-artwork.png", "328c425b159a098ee1c275e79338086a8cbfe12824ef46cd7b662a00e0b2fad0", 1008, 600, 0, 0),
        ("focus-disc-ring.png", "677ebdaf3f1efaa2ef340e2841355857b31a3ed37d863567e69266d63af840ca", 280, 280, 364, 160),
        ("focus-disc-groove.png", "a70a52a4654de0e515f88ad3b704906319a232cc0787b71f79edfc6a7c6ff933", 176, 176, 416, 212),
        ("focus-disc-center.png", "77a851bcfef81328d2c804f8758c6bca3a4cb624f4bc190183510f0b68c78d33", 76, 76, 466, 262),
        ("focus-disc-spindle.png", "b1c6802f0dbce792f4a3eed311a9238bf90b6af496bcd91d68cb1df297645940", 20, 20, 494, 290),
    ],
}


class Bad(Exception):
    pass


def chunks(data):
    at = 8
    while at < len(data):
        length = struct.unpack(">I", data[at : at + 4])[0]
        yield data[at + 4 : at + 8], data[at + 8 : at + 8 + length]
        at += 12 + length


def paeth(a, b, c):
    p = a + b - c
    pa, pb, pc = abs(p - a), abs(p - b), abs(p - c)
    if pa <= pb and pa <= pc:
        return a
    return b if pb <= pc else c


def decode(data, name):
    """(width, height, rows) of an RGBA 8-bit non-interlaced PNG."""
    header, idat = None, b""
    if data[:8] != b"\x89PNG\r\n\x1a\n":
        raise Bad(f"{name}: not a PNG")
    for tag, body in chunks(data):
        if tag == b"IHDR":
            header = struct.unpack(">IIBBBBB", body)
        elif tag == b"IDAT":
            idat += body
    if header is None or header[2:] != (8, 6, 0, 0, 0):
        raise Bad(f"{name}: not an 8-bit RGBA non-interlaced PNG")
    width, height = header[:2]
    raw = zlib.decompress(idat)
    stride = width * 4
    rows, prev = [], bytes(stride)
    for y in range(height):
        start = y * (stride + 1)
        kind = raw[start]
        line = bytearray(raw[start + 1 : start + 1 + stride])
        if kind > 4:
            raise Bad(f"{name}: unknown filter {kind}")
        if kind:
            for i in range(stride):
                a = line[i - 4] if i >= 4 else 0
                b = prev[i]
                c = prev[i - 4] if i >= 4 else 0
                add = (a, b, (a + b) // 2, paeth(a, b, c))[kind - 1]
                line[i] = (line[i] + add) & 255
        prev = bytes(line)
        rows.append(prev)
    return width, height, rows


def flatten(layers):
    canvas, cw, ch = None, 0, 0
    for name, digest, width, height, x0, y0 in layers:
        with open(os.path.join(EXPORT, name), "rb") as f:
            data = f.read()
        if hashlib.sha256(data).hexdigest() != digest:
            raise Bad(f"{name}: sha256 mismatch")
        w, h, rows = decode(data, name)
        if (w, h) != (width, height):
            raise Bad(f"{name}: size {w}x{h}, expected {width}x{height}")
        if canvas is None:
            cw, ch = w, h
            canvas = [[(0.0, 0.0, 0.0, 0.0)] * cw for _ in range(ch)]
        if x0 < 0 or y0 < 0 or x0 + w > cw or y0 + h > ch:
            raise Bad(f"{name}: outside the artwork")
        for y, line in enumerate(rows):
            target = canvas[y0 + y]
            for x in range(w):
                r, g, b, a = line[4 * x : 4 * x + 4]
                if a == 0:
                    continue
                a /= 255
                ur, ug, ub, ua = target[x0 + x]
                keep = 1 - a
                target[x0 + x] = (r * a + ur * keep, g * a + ug * keep, b * a + ub * keep, a + ua * keep)
    out = []
    for line in canvas:
        row = bytearray()
        for r, g, b, a in line:
            if a == 0:
                row += b"\0\0\0\0"
            else:
                row += bytes(
                    [int(r / a + 0.5), int(g / a + 0.5), int(b / a + 0.5), int(a * 255 + 0.5)]
                )
        out.append(bytes(row))
    return cw, ch, out


def chunk(tag, data):
    crc = zlib.crc32(tag + data) & 0xFFFFFFFF
    return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)


def write_png(path, width, height, rows):
    header = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    raw = b"".join(b"\0" + row for row in rows)
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n")
        f.write(chunk(b"IHDR", header))
        f.write(chunk(b"IDAT", zlib.compress(raw, 9)))
        f.write(chunk(b"IEND", b""))


def load(path):
    with open(path, "rb") as f:
        return decode(f.read(), path)


def main():
    results = {name: flatten(layers) for name, layers in SETS.items()}
    if "--check" not in sys.argv[1:]:
        for name, (w, h, rows) in results.items():
            write_png(os.path.join(HERE, name), w, h, rows)
            print(f"{name} {w}x{h}")
        return
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for name, (w, h, rows) in results.items():
            fresh = os.path.join(tmp, name)
            write_png(fresh, w, h, rows)
            got, want = load(os.path.join(HERE, name)), load(fresh)
            if got[:2] != want[:2] or any(
                abs(a - b) > 1 for x, y in zip(got[2], want[2]) for a, b in zip(x, y)
            ):
                print(f"mismatch: {name}")
                ok = False
    if not ok:
        sys.exit(1)
    print(f"media: {len(results)} files match")


if __name__ == "__main__":
    try:
        main()
    except (Bad, OSError, zlib.error) as error:
        print(error)
        sys.exit(1)
