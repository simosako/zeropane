#!/usr/bin/env python3
"""Generate reproducible macOS application icon assets for zeropane.

Uses only Python 3's standard library plus macOS built-in `sips` and `iconutil`
to produce:
  - assets/AppIcon.png     (1024x1024 master PNG)
  - assets/AppIcon-256.png (256x256 compact PNG embedded at runtime)
  - assets/AppIcon.icns    (multi-resolution macOS .app icon bundle)
"""

from __future__ import annotations

import math
import struct
import subprocess
import tempfile
import zlib
from pathlib import Path

SIZE = 1024
HALF = SIZE / 2.0


def clamp(v: float, lo: float, hi: float) -> float:
    return lo if v < lo else hi if v > hi else v


def smoothstep(edge0: float, edge1: float, x: float) -> float:
    t = clamp((x - edge0) / (edge1 - edge0), 0.0, 1.0)
    return t * t * (3.0 - 2.0 * t)


def sdf_round_rect(
    x: float, y: float, x0: float, y0: float, x1: float, y1: float, r: float
) -> float:
    cx = (x0 + x1) * 0.5
    cy = (y0 + y1) * 0.5
    hx = (x1 - x0) * 0.5 - r
    hy = (y1 - y0) * 0.5 - r
    dx = abs(x - cx) - hx
    dy = abs(y - cy) - hy
    ox = dx if dx > 0.0 else 0.0
    oy = dy if dy > 0.0 else 0.0
    inside = dx if dx > dy else dy
    if inside > 0.0:
        inside = 0.0
    return math.hypot(ox, oy) + inside - r


def sdf_squircle(x: float, y: float, cx: float, cy: float, half: float) -> float:
    """Signed distance to Apple's macOS HIG icon shape (824x824 rounded square, r ≈ 185.4)."""
    r = half * 0.45
    return sdf_round_rect(x, y, cx - half, cy - half, cx + half, cy + half, r)


def blend_over(
    dst_r: float,
    dst_g: float,
    dst_b: float,
    dst_a: float,
    src_r: float,
    src_g: float,
    src_b: float,
    src_a: float,
) -> tuple[float, float, float, float]:
    if src_a <= 0.0:
        return dst_r, dst_g, dst_b, dst_a
    out_a = src_a + dst_a * (1.0 - src_a)
    if out_a <= 0.0:
        return 0.0, 0.0, 0.0, 0.0
    inv = 1.0 / out_a
    out_r = (src_r * src_a + dst_r * dst_a * (1.0 - src_a)) * inv
    out_g = (src_g * src_a + dst_g * dst_a * (1.0 - src_a)) * inv
    out_b = (src_b * src_a + dst_b * dst_a * (1.0 - src_a)) * inv
    return out_r, out_g, out_b, out_a


def write_png(path: Path, width: int, height: int, rgba: bytes) -> None:
    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    stride = width * 4
    raw = bytearray((stride + 1) * height)
    for y in range(height):
        row_out = y * (stride + 1)
        row_in = y * stride
        raw[row_out] = 0  # Filter type 0 (None)
        raw[row_out + 1 : row_out + 1 + stride] = rgba[row_in : row_in + stride]

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    compressed = zlib.compress(bytes(raw), level=9)
    png_data = (
        b"\x89PNG\r\n\x1a\n"
        + chunk(b"IHDR", ihdr)
        + chunk(b"IDAT", compressed)
        + chunk(b"IEND", b"")
    )
    path.write_bytes(png_data)


def render_master_rgba() -> bytes:
    """Render a crisp 1024x1024 macOS squircle dual-pane icon."""
    buf = bytearray(SIZE * SIZE * 4)

    # macOS HIG icon body bounds (~824x824 centered squircle).
    sq_half = 412.0
    sq_cx = HALF
    sq_cy = HALF

    # Dual-pane interior cards aligned concentrically with the macOS icon silhouette.
    left_pane = (176.0, 188.0, 494.0, 836.0, 68.0)
    right_pane = (530.0, 188.0, 848.0, 836.0, 68.0)

    # Left pane rows: header accent + 4 clean file bars (row 2 highlighted in zeropane blue).
    left_header_dot = (224.0, 250.0, 16.0)
    left_header_bar = (256.0, 236.0, 412.0, 264.0, 14.0)
    left_row1 = (206.0, 326.0, 422.0, 366.0, 18.0)
    left_sel_pill = (192.0, 408.0, 470.0, 496.0, 28.0)
    left_sel_dot = (232.0, 452.0, 15.0)
    left_sel_bar = (264.0, 434.0, 434.0, 470.0, 16.0)
    left_row3 = (206.0, 538.0, 442.0, 578.0, 18.0)
    left_row4 = (206.0, 622.0, 392.0, 662.0, 18.0)
    left_row5 = (206.0, 706.0, 428.0, 746.0, 18.0)

    # Right pane rows: muted header + 5 balanced file bars with subtle inactive selection pill.
    right_header_dot = (586.0, 250.0, 16.0)
    right_header_bar = (618.0, 236.0, 782.0, 264.0, 14.0)
    right_row1 = (568.0, 326.0, 774.0, 366.0, 18.0)
    right_row2 = (568.0, 410.0, 804.0, 450.0, 18.0)
    right_sel_pill = (554.0, 492.0, 832.0, 580.0, 28.0)
    right_sel_bar = (586.0, 518.0, 780.0, 554.0, 16.0)
    right_row4 = (568.0, 622.0, 792.0, 662.0, 18.0)
    right_row5 = (568.0, 706.0, 748.0, 746.0, 18.0)

    for y in range(SIZE):
        fy = y + 0.5
        t_y = clamp((fy - (sq_cy - sq_half)) / (2.0 * sq_half), 0.0, 1.0)
        row_offset = y * SIZE * 4

        # Precompute base vertical gradient for the icon surface.
        base_r = 39.0 + (20.0 - 39.0) * t_y
        base_g = 45.0 + (24.0 - 45.0) * t_y
        base_b = 58.0 + (32.0 - 58.0) * t_y

        in_pane_y = 180.0 <= fy <= 844.0

        for x in range(SIZE):
            fx = x + 0.5

            # Outer quick skip outside shadow bounding box.
            if fx < 52.0 or fx > 972.0 or fy < 52.0 or fy > 988.0:
                continue

            d_sq = sdf_squircle(fx, fy, sq_cx, sq_cy, sq_half)
            body_cov = clamp(0.5 - d_sq, 0.0, 1.0)

            r = g = b = a = 0.0

            # Soft drop shadow outside/behind the squircle.
            if body_cov < 1.0:
                d_sh = sdf_squircle(fx, fy - 18.0, sq_cx, sq_cy, sq_half)
                if d_sh < 44.0:
                    sh_a = 0.34 * (1.0 - smoothstep(-6.0, 44.0, d_sh))
                    r, g, b, a = 0.0, 0.0, 0.0, sh_a

            if body_cov > 0.0:
                # Subtle top radial glow + bottom depth inside squircle.
                dx_norm = (fx - sq_cx) / sq_half
                dy_norm = (fy - (sq_cy - sq_half * 0.7)) / sq_half
                glow = max(0.0, 1.0 - (dx_norm * dx_norm * 0.55 + dy_norm * dy_norm * 0.65))
                cr = base_r + glow * 14.0
                cg = base_g + glow * 19.0
                cb = base_b + glow * 32.0

                # Crisp subtle inner bevel highlight along squircle rim.
                if -4.5 < d_sq <= 0.5:
                    rim = clamp(1.0 - abs(d_sq + 1.8) / 2.2, 0.0, 1.0)
                    rim_a = 0.22 * (1.0 - 0.55 * t_y) * rim
                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 160.0, 185.0, 230.0, rim_a)

                # Dual-pane interior composition.
                if in_pane_y:
                    # Subtle center divider hairline between panes.
                    if 509.0 <= fx <= 515.0 and 206.0 <= fy <= 818.0:
                        div_cov = clamp(1.5 - abs(fx - HALF), 0.0, 1.0) * 0.45
                        cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 74.0, 86.0, 110.0, div_cov)

                    # Left (active) pane card.
                    if 164.0 <= fx <= 498.0:
                        dl = sdf_round_rect(fx, fy, *left_pane)
                        l_cov = clamp(0.5 - dl, 0.0, 1.0)
                        if l_cov > 0.0:
                            lt = clamp((fy - 184.0) / 656.0, 0.0, 1.0)
                            lr = 34.0 + (26.0 - 34.0) * lt
                            lg = 41.0 + (32.0 - 41.0) * lt
                            lb = 56.0 + (45.0 - 56.0) * lt
                            cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, lr, lg, lb, l_cov)

                            # Active pane crisp blue-tinted rim.
                            if -4.0 < dl <= 0.5:
                                b_a = clamp(1.0 - abs(dl + 1.6) / 1.9, 0.0, 1.0) * 0.65
                                cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 68.0, 132.0, 240.0, b_a)

                            # Header indicator dot (active blue) & path bar.
                            if fy < 292.0:
                                d_dot = math.hypot(fx - left_header_dot[0], fy - left_header_dot[1]) - left_header_dot[2]
                                dot_cov = clamp(0.5 - d_dot, 0.0, 1.0)
                                if dot_cov > 0.0:
                                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 56.0, 146.0, 255.0, dot_cov)
                                bar_cov = clamp(0.5 - sdf_round_rect(fx, fy, *left_header_bar), 0.0, 1.0)
                                if bar_cov > 0.0:
                                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 128.0, 144.0, 174.0, bar_cov * 0.85)
                                # Subtle header divider line.
                                if 286.0 <= fy <= 291.0 and 196.0 <= fx <= 466.0:
                                    hd_cov = clamp(1.2 - abs(fy - 288.5), 0.0, 1.0) * 0.4
                                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 74.0, 92.0, 122.0, hd_cov)
                            else:
                                # Selected active row pill (vibrant zeropane blue gradient).
                                if 404.0 <= fy <= 500.0:
                                    dp = sdf_round_rect(fx, fy, *left_sel_pill)
                                    p_cov = clamp(0.5 - dp, 0.0, 1.0)
                                    if p_cov > 0.0:
                                        pt = clamp((fy - 408.0) / 88.0, 0.0, 1.0)
                                        pr = 48.0 + (26.0 - 48.0) * pt
                                        pg = 136.0 + (104.0 - 136.0) * pt
                                        pb = 255.0 + (238.0 - 255.0) * pt
                                        cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, pr, pg, pb, p_cov)

                                        # White indicator dot & crisp white row label bar inside active selection.
                                        sd_cov = clamp(
                                            0.5 - (math.hypot(fx - left_sel_dot[0], fy - left_sel_dot[1]) - left_sel_dot[2]),
                                            0.0,
                                            1.0,
                                        )
                                        if sd_cov > 0.0:
                                            cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 245.0, 250.0, 255.0, sd_cov * 0.96)
                                        sb_cov = clamp(0.5 - sdf_round_rect(fx, fy, *left_sel_bar), 0.0, 1.0)
                                        if sb_cov > 0.0:
                                            cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 242.0, 248.0, 255.0, sb_cov * 0.95)
                                else:
                                    for rect in (left_row1, left_row3, left_row4, left_row5):
                                        if rect[1] - 2.0 <= fy <= rect[3] + 2.0:
                                            rcov = clamp(0.5 - sdf_round_rect(fx, fy, *rect), 0.0, 1.0)
                                            if rcov > 0.0:
                                                cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 106.0, 120.0, 148.0, rcov * 0.72)

                    # Right (secondary) pane card.
                    elif 526.0 <= fx <= 860.0:
                        dr = sdf_round_rect(fx, fy, *right_pane)
                        r_cov = clamp(0.5 - dr, 0.0, 1.0)
                        if r_cov > 0.0:
                            rt = clamp((fy - 184.0) / 656.0, 0.0, 1.0)
                            rr = 26.0 + (21.0 - 26.0) * rt
                            rg = 31.0 + (25.0 - 31.0) * rt
                            rb = 42.0 + (34.0 - 42.0) * rt
                            cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, rr, rg, rb, r_cov)

                            # Subtle neutral pane rim.
                            if -4.0 < dr <= 0.5:
                                b_a = clamp(1.0 - abs(dr + 1.6) / 1.9, 0.0, 1.0) * 0.5
                                cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 62.0, 72.0, 92.0, b_a)

                            if fy < 292.0:
                                d_dot = math.hypot(fx - right_header_dot[0], fy - right_header_dot[1]) - right_header_dot[2]
                                dot_cov = clamp(0.5 - d_dot, 0.0, 1.0)
                                if dot_cov > 0.0:
                                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 86.0, 98.0, 122.0, dot_cov)
                                bar_cov = clamp(0.5 - sdf_round_rect(fx, fy, *right_header_bar), 0.0, 1.0)
                                if bar_cov > 0.0:
                                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 94.0, 106.0, 130.0, bar_cov * 0.75)
                                if 286.0 <= fy <= 291.0 and 558.0 <= fx <= 828.0:
                                    hd_cov = clamp(1.2 - abs(fy - 288.5), 0.0, 1.0) * 0.35
                                    cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 62.0, 72.0, 92.0, hd_cov)
                            else:
                                if 488.0 <= fy <= 584.0:
                                    dp = sdf_round_rect(fx, fy, *right_sel_pill)
                                    p_cov = clamp(0.5 - dp, 0.0, 1.0)
                                    if p_cov > 0.0:
                                        cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 48.0, 57.0, 76.0, p_cov * 0.92)
                                        sb_cov = clamp(0.5 - sdf_round_rect(fx, fy, *right_sel_bar), 0.0, 1.0)
                                        if sb_cov > 0.0:
                                            cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 174.0, 188.0, 214.0, sb_cov * 0.85)
                                else:
                                    for rect in (right_row1, right_row2, right_row4, right_row5):
                                        if rect[1] - 2.0 <= fy <= rect[3] + 2.0:
                                            rcov = clamp(0.5 - sdf_round_rect(fx, fy, *rect), 0.0, 1.0)
                                            if rcov > 0.0:
                                                cr, cg, cb, _ = blend_over(cr, cg, cb, 1.0, 84.0, 96.0, 118.0, rcov * 0.65)

                r, g, b, a = blend_over(r, g, b, a, cr, cg, cb, body_cov)

            if a > 0.0:
                idx = row_offset + x * 4
                buf[idx] = int(clamp(r + 0.5, 0.0, 255.0))
                buf[idx + 1] = int(clamp(g + 0.5, 0.0, 255.0))
                buf[idx + 2] = int(clamp(b + 0.5, 0.0, 255.0))
                buf[idx + 3] = int(clamp(a * 255.0 + 0.5, 0.0, 255.0))

    return bytes(buf)


def build_icns_and_runtime_png(master_png: Path, runtime_png: Path, icns_path: Path) -> None:
    subprocess.run(
        ["sips", "-z", "256", "256", str(master_png), "--out", str(runtime_png)],
        check=True,
        stdout=subprocess.DEVNULL,
    )

    with tempfile.TemporaryDirectory(prefix="zeropane-iconset-") as tmp_dir:
        iconset_dir = Path(tmp_dir) / "AppIcon.iconset"
        iconset_dir.mkdir(parents=True, exist_ok=True)
        icon_specs = [
            ("icon_16x16.png", 16),
            ("icon_16x16@2x.png", 32),
            ("icon_32x32.png", 32),
            ("icon_32x32@2x.png", 64),
            ("icon_128x128.png", 128),
            ("icon_128x128@2x.png", 256),
            ("icon_256x256.png", 256),
            ("icon_256x256@2x.png", 512),
            ("icon_512x512.png", 512),
            ("icon_512x512@2x.png", 1024),
        ]
        for filename, px in icon_specs:
            out_file = iconset_dir / filename
            if px == SIZE:
                out_file.write_bytes(master_png.read_bytes())
            else:
                subprocess.run(
                    ["sips", "-z", str(px), str(px), str(master_png), "--out", str(out_file)],
                    check=True,
                    stdout=subprocess.DEVNULL,
                )

        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset_dir), "-o", str(icns_path)],
            check=True,
        )


def main() -> None:
    repo_root = Path(__file__).resolve().parent.parent
    assets_dir = repo_root / "assets"
    assets_dir.mkdir(parents=True, exist_ok=True)

    master_png = assets_dir / "AppIcon.png"
    runtime_png = assets_dir / "AppIcon-256.png"
    icns_path = assets_dir / "AppIcon.icns"

    rgba = render_master_rgba()
    write_png(master_png, SIZE, SIZE, rgba)
    build_icns_and_runtime_png(master_png, runtime_png, icns_path)

    for p in (master_png, runtime_png, icns_path):
        print(f"Generated {p.relative_to(repo_root)} ({p.stat().st_size:,} bytes)")


if __name__ == "__main__":
    main()
