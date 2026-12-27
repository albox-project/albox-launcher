#!/usr/bin/env python3
"""Generate the launcher's shadow masks (standard library only).

Masks are drawn at 0.5 px per u. Run with `python3 -I`; `--check` compares a
fresh render with the committed files.
"""

import math
import os
import struct
import sys
import tempfile
import zlib

HERE = os.path.dirname(os.path.abspath(__file__))
PXU = 0.5  # source pixels per u
SS = 4  # supersampling for the body coverage
AMBER = (245, 165, 36)
BLACK = (0, 0, 0)

# A shadow is (offset-y, blur, colour, alpha) in design (4K) px.
# Design px -> u is /2; sigma = blur / 4 u; offsets / 2 u.


def sigma_px(blur):
    return blur / 4 * PXU


def pad_px(blur):
    return int(math.ceil(3 * sigma_px(blur)))


def offset_px(dy):
    return dy / 2 * PXU


def coverage(width, height, bx, by, bw, bh, radius):
    """Exact rounded rectangle, 4x4 supersampled, in source pixels."""
    rows = []
    for y in range(height):
        row = [0.0] * width
        for x in range(width):
            hit = 0
            for sy in range(SS):
                py = y + (sy + 0.5) / SS
                if py < by or py > by + bh:
                    continue
                for sx in range(SS):
                    px = x + (sx + 0.5) / SS
                    if px < bx or px > bx + bw:
                        continue
                    dx = max(bx + radius - px, px - (bx + bw - radius), 0)
                    dy = max(by + radius - py, py - (by + bh - radius), 0)
                    if dx * dx + dy * dy <= radius * radius:
                        hit += 1
            row[x] = hit / (SS * SS)
        rows.append(row)
    return rows


def kernel(sigma):
    half = int(math.ceil(4 * sigma))
    k = [math.exp(-(i * i) / (2 * sigma * sigma)) for i in range(-half, half + 1)]
    total = sum(k)
    return [v / total for v in k]


def convolve(line, k):
    half = len(k) // 2
    n = len(line)
    out = [0.0] * n
    for i, value in enumerate(line):
        if value == 0.0:
            continue
        lo = max(i - half, 0)
        hi = min(i + half + 1, n)
        for j in range(lo, hi):
            out[j] += value * k[j - i + half]
    return out


def blur(grid, sigma):
    k = kernel(sigma)
    rows = [convolve(r, k) for r in grid]
    cols = [convolve(list(c), k) for c in zip(*rows)]
    return [list(r) for r in zip(*cols)]


def composite(width, height, body, radius, shadows, shape=coverage):
    """Premultiplied (r, g, b, a) planes; `shadows` listed bottom first."""
    out = [[(0.0, 0.0, 0.0, 0.0)] * width for _ in range(height)]
    bx, by, bw, bh = body
    for dy, blur_px, colour, alpha in shadows:
        cover = shape(width, height, bx, by + offset_px(dy), bw, bh, radius)
        soft = blur(cover, sigma_px(blur_px))
        for y in range(height):
            for x in range(width):
                a = min(soft[y][x], 1.0) * alpha
                r, g, b, under = out[y][x]
                keep = 1 - a
                out[y][x] = (
                    colour[0] * a + r * keep,
                    colour[1] * a + g * keep,
                    colour[2] * a + b * keep,
                    a + under * keep,
                )
    return out


def straight(planes):
    rows = []
    for line in planes:
        row = bytearray()
        for r, g, b, a in line:
            alpha = min(255, int(a * 255 + 0.5))
            if alpha == 0:
                row += b"\0\0\0\0"
            else:
                row += bytes(
                    [
                        min(255, int(r / a + 0.5)),
                        min(255, int(g / a + 0.5)),
                        min(255, int(b / a + 0.5)),
                        alpha,
                    ]
                )
        rows.append(bytes(row))
    return rows


def frame(body_w, body_h, shadows):
    """Source-pixel frame holding every shadow: size and body rectangle."""
    left = right = top = bottom = 0
    for dy, blur_px, _, _ in shadows:
        pad = pad_px(blur_px)
        off = offset_px(dy)
        left = max(left, pad)
        right = max(right, pad)
        top = max(top, int(math.ceil(pad - off)))
        bottom = max(bottom, int(math.ceil(pad + off)))
    bw = body_w * PXU
    bh = body_h * PXU
    size = (int(math.ceil(left + bw + right)), int(math.ceil(top + bh + bottom)))
    return size, (left, top, bw, bh)


def plain(body_w, body_h, radius, shadows, shape=coverage):
    (w, h), body = frame(body_w, body_h, shadows)
    return w, h, straight(composite(w, h, body, radius * PXU, shadows, shape))


def bubble_coverage(tip_up):
    """`coverage` of a popup bubble: a body and a 20x10u arrow on one edge.

    The path's corners are cubics; under the blur the circular rounded
    rectangle looks the same.
    """

    def shape(width, height, bx, by, bw, bh, radius):
        arrow = 10 * PXU
        half = 10 * PXU
        mid = bx + bw / 2
        top = by + arrow if tip_up else by
        bottom = top + bh - arrow
        apex = by if tip_up else by + bh
        base = top if tip_up else bottom
        rows = []
        for y in range(height):
            row = [0.0] * width
            for x in range(width):
                hit = 0
                for sy in range(SS):
                    py = y + (sy + 0.5) / SS
                    # 0 at the apex, 1 at the arrow's base.
                    t = (py - apex) / (base - apex)
                    for sx in range(SS):
                        px = x + (sx + 0.5) / SS
                        if 0 <= t <= 1 and abs(px - mid) <= half * t:
                            hit += 1
                        elif bx <= px <= bx + bw and top <= py <= bottom:
                            dx = max(bx + radius - px, px - (bx + bw - radius), 0)
                            dy = max(top + radius - py, py - (bottom - radius), 0)
                            if dx * dx + dy * dy <= radius * radius:
                                hit += 1
                row[x] = hit / (SS * SS)
            rows.append(row)
        return rows

    return shape


def knockout(mask, body, radius):
    """Clear the mask inside `body`, the element's own rectangle, by coverage.

    A ring leaves the interior unpainted, so shadow left there would show as a
    frame inside a translucent card.
    """
    width, height, rows = mask
    out = []
    for row, cover in zip(rows, coverage(width, height, *body, radius * PXU)):
        row = bytearray(row)
        for x, hit in enumerate(cover):
            if hit:
                alpha = int(row[4 * x + 3] * (1 - hit) + 0.5)
                row[4 * x + 3] = alpha
                if alpha == 0:
                    row[4 * x : 4 * x + 3] = b"\0\0\0"
        out.append(bytes(row))
    return width, height, out


def extra(rest, focus):
    """Mask that, drawn over the rest shadow, composites to the focused one.

    `rest` and `focus` are (body_w, body_h, radius, shadows), centred on the
    same point. The frame covers both; returns the composite error too.
    """
    (fw, fh), fbody = frame(focus[0], focus[1], focus[3])
    grow_x = (focus[0] - rest[0]) * PXU / 2
    grow_y = (focus[1] - rest[1]) * PXU / 2
    rbody = (fbody[0] + grow_x, fbody[1] + grow_y, rest[0] * PXU, rest[1] * PXU)
    under = composite(fw, fh, rbody, rest[2] * PXU, rest[3])
    over = composite(fw, fh, fbody, focus[2] * PXU, focus[3])
    out = []
    for y in range(fh):
        line = []
        for x in range(fw):
            ra = under[y][x][3]
            fr, fg, fb, fa = over[y][x]
            ea = min(1.0, max(0.0, (fa - ra) / (1 - ra)))
            line.append((min(fr, ea * 255), min(fg, ea * 255), min(fb, ea * 255), ea))
        out.append(line)
    rows = straight(out)
    # Error of rest-then-extra against the direct focused shadow, on 8-bit data.
    worst, where = 0.0, (0, 0)
    for y in range(fh):
        for x in range(fw):
            er, eg, eb, ea = rows[y][4 * x : 4 * x + 4]
            ea /= 255
            ur, ug, ub, ua = under[y][x]
            got = [
                er * ea + ur * (1 - ea),
                eg * ea + ug * (1 - ea),
                eb * ea + ub * (1 - ea),
                (ea + ua * (1 - ea)) * 255,
            ]
            want = [over[y][x][0], over[y][x][1], over[y][x][2], over[y][x][3] * 255]
            diff = max(abs(g - t) for g, t in zip(got, want))
            if diff > worst:
                worst, where = diff, (x, y)
    return (fw, fh, rows), worst, where


def drawer_edge():
    """1 px strip right of the drawer: 24/0/72 black 55%, outside the edge only."""
    width = int((24 / 2 + 3 * 72 / 4) * PXU)
    sigma = sigma_px(72)
    edge = offset_px(24)
    row = bytearray()
    for x in range(width):
        a = 0.55 * 0.5 * math.erfc((x + 0.5 - edge) / (sigma * math.sqrt(2)))
        alpha = int(a * 255 + 0.5)
        row += bytes([0, 0, 0, alpha])
    return width, 1, [bytes(row)]


WIDGET_REST = [(16, 40, BLACK, 0.28)]
WIDGET_FOCUS = [(20, 48, BLACK, 0.50)]
MENU_REST = [(10, 28, BLACK, 0.36)]
ICON_FOCUS = [(10, 24, BLACK, 0.40), (0, 20, AMBER, 0.36)]


def build():
    """All masks as {name: (w, h, rows)} plus the worst extra-composite error."""
    out = {
        "tile-home-focus.png": plain(
            320, 182, 14, [(28, 64, BLACK, 0.56), (8, 20, BLACK, 0.36)]
        ),
        "tile-rest.png": plain(272, 154, 12, [(8, 20, BLACK, 0.24)]),
        "tile-grid-focus.png": plain(320, 182, 14, [(20, 44, BLACK, 0.48)]),
        "widget-rest.png": plain(576, 576, 18, WIDGET_REST),
        "menu-rest.png": plain(56, 56, 28, MENU_REST),
        "status-rest.png": plain(214, 56, 28, [(10, 28, BLACK, 0.34)]),
        "scroll-pill.png": plain(48, 24, 12, [(10, 28, BLACK, 0.36)]),
        "drawer-row-focus.png": plain(384, 52, 8, [(8, 24, BLACK, 0.36)]),
        "drawer-edge.png": drawer_edge(),
        "control-sm-focus.png": plain(44, 44, 22, ICON_FOCUS),
        "control-md-focus.png": plain(52, 52, 26, ICON_FOCUS),
    }
    for tip, up in [("up", True), ("down", False)]:
        out[f"action-menu-{tip}.png"] = plain(
            240, 160, 10, [(20, 40, BLACK, 0.52)], bubble_coverage(up)
        )
    worst = (0.0, "", (0, 0))
    for name, rest, focus in [
        ("widget-focus-extra.png", (576, 576, 18, WIDGET_REST), (576, 576, 18, WIDGET_FOCUS)),
        ("menu-focus-extra.png", (56, 56, 28, MENU_REST), (56, 56, 28, ICON_FOCUS)),
    ]:
        out[name], error, where = extra(rest, focus)
        if error > worst[0]:
            worst = (error, name, where)
    # The masks are kept empty under the opaque media card, after the composite check.
    for name, side, shadows in [
        ("widget-rest.png", 576, WIDGET_REST),
        ("widget-focus-extra.png", 576, WIDGET_FOCUS),
    ]:
        out[name] = knockout(out[name], frame(side, side, shadows)[1], 18)
    return out, worst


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


def read_png(path):
    """IHDR and scanlines of a PNG written by `write_png`."""
    with open(path, "rb") as f:
        data = f.read()
    at, header, idat = 8, b"", b""
    while at < len(data):
        length = struct.unpack(">I", data[at : at + 4])[0]
        tag = data[at + 4 : at + 8]
        body = data[at + 8 : at + 8 + length]
        if tag == b"IHDR":
            header = body
        elif tag == b"IDAT":
            idat += body
        at += 12 + length
    width, height = struct.unpack(">II", header[:8])
    raw = zlib.decompress(idat)
    stride = width * 4 + 1
    rows = []
    for y in range(height):
        if raw[y * stride] != 0:
            raise ValueError(f"{path}: filter byte is not 0")
        rows.append(raw[y * stride + 1 : (y + 1) * stride])
    return header, rows


def check(masks, worst):
    ok = True
    with tempfile.TemporaryDirectory() as tmp:
        for name, (w, h, rows) in masks.items():
            fresh = os.path.join(tmp, name)
            write_png(fresh, w, h, rows)
            try:
                got = read_png(os.path.join(HERE, name))
                want = read_png(fresh)
                same = got[0] == want[0] and all(
                    abs(a - b) <= 1
                    for x, y in zip(got[1], want[1])
                    for a, b in zip(x, y)
                )
            except (OSError, ValueError, zlib.error) as error:
                print(error)
                same = False
            if not same:
                print(f"mismatch: {name}")
                ok = False
    if ok:
        print(f"shadows: {len(masks)} files match")
    print(f"composite error: {worst[0]:.2f}/255 ({worst[1]} at {worst[2]})")
    return ok and worst[0] <= 3


def main():
    masks, worst = build()
    if "--check" in sys.argv[1:]:
        sys.exit(0 if check(masks, worst) else 1)
    for name, (w, h, rows) in masks.items():
        write_png(os.path.join(HERE, name), w, h, rows)
        print(f"{name} {w}x{h}")
    print(f"composite error: {worst[0]:.2f}/255 ({worst[1]} at {worst[2]})")


if __name__ == "__main__":
    main()
