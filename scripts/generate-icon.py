#!/usr/bin/env python3
"""Generate reproducible macOS application icon assets for zeropane.

Uses only Python 3's standard library plus macOS built-in `sips` and `iconutil`
to produce from a square high-resolution source PNG (default:
`assets/zeropane-icon.png`, falling back to `assets/AppIcon.png`):
  - assets/AppIcon.png     (1024x1024 master PNG)
  - assets/AppIcon-256.png (256x256 compact PNG embedded at runtime)
  - assets/AppIcon.icns    (multi-resolution macOS .app icon bundle)
"""

from __future__ import annotations

import argparse
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

MASTER_SIZE = 1024
RUNTIME_SIZE = 256
PNG_SIGNATURE = b"\x89PNG\r\n\x1a\n"
# Preserve color-management chunks alongside essential image chunks while
# stripping non-essential metadata (e.g., C2PA/text chunks) for compact size.
KEEP_ANCILLARY_CHUNKS = {b"iCCP", b"sRGB", b"gAMA", b"cHRM"}


def read_png_dimensions(path: Path) -> tuple[int, int]:
    data = path.read_bytes()
    if len(data) < 24 or data[:8] != PNG_SIGNATURE or data[12:16] != b"IHDR":
        raise ValueError(f"{path} is not a valid PNG file")
    width, height = struct.unpack(">II", data[16:24])
    return width, height


def optimize_png_lossless(path: Path) -> None:
    """Losslessly strip non-essential metadata chunks and recompress IDAT at level 9."""
    data = path.read_bytes()
    if len(data) < 24 or data[:8] != PNG_SIGNATURE:
        raise ValueError(f"{path} is not a valid PNG file")

    pos = 8
    ihdr: bytes | None = None
    ancillary: list[tuple[bytes, bytes]] = []
    idat = bytearray()

    while pos + 12 <= len(data):
        length = struct.unpack(">I", data[pos : pos + 4])[0]
        ctype = data[pos + 4 : pos + 8]
        payload = data[pos + 8 : pos + 8 + length]
        pos += 12 + length
        if ctype == b"IHDR":
            ihdr = payload
        elif ctype == b"IDAT":
            idat.extend(payload)
        elif ctype in KEEP_ANCILLARY_CHUNKS:
            ancillary.append((ctype, payload))
        elif ctype == b"IEND":
            break

    if ihdr is None or not idat:
        raise ValueError(f"{path} is missing IHDR or IDAT chunks")

    raw_scanlines = zlib.decompress(bytes(idat))
    recompressed = zlib.compress(raw_scanlines, level=9)

    def make_chunk(tag: bytes, payload: bytes) -> bytes:
        crc = zlib.crc32(tag + payload) & 0xFFFFFFFF
        return struct.pack(">I", len(payload)) + tag + payload + struct.pack(">I", crc)

    out = bytearray(PNG_SIGNATURE)
    out.extend(make_chunk(b"IHDR", ihdr))
    for tag, payload in ancillary:
        out.extend(make_chunk(tag, payload))
    out.extend(make_chunk(b"IDAT", recompressed))
    out.extend(make_chunk(b"IEND", b""))
    path.write_bytes(bytes(out))


def resize_png(src: Path, dst: Path, size: int) -> None:
    subprocess.run(
        ["sips", "-s", "format", "png", "-z", str(size), str(size), str(src), "--out", str(dst)],
        check=True,
        stdout=subprocess.DEVNULL,
    )


def build_icon_assets(
    source_png: Path, master_png: Path, runtime_png: Path, icns_path: Path
) -> None:
    width, height = read_png_dimensions(source_png)
    if width != height:
        raise ValueError(f"Source icon must be square, got {width}x{height}: {source_png}")
    if width < MASTER_SIZE:
        raise ValueError(
            f"Source icon must be at least {MASTER_SIZE}x{MASTER_SIZE}, got {width}x{height}: {source_png}"
        )

    with tempfile.TemporaryDirectory(prefix="zeropane-iconset-") as tmp_dir:
        tmp = Path(tmp_dir)
        staged_source = tmp / "source.png"
        shutil.copy2(source_png, staged_source)

        # 1. Master 1024x1024 PNG.
        staged_master = tmp / "AppIcon.png"
        if width == MASTER_SIZE:
            shutil.copy2(staged_source, staged_master)
        else:
            resize_png(staged_source, staged_master, MASTER_SIZE)
        optimize_png_lossless(staged_master)
        shutil.copy2(staged_master, master_png)

        # 2. Compact 256x256 runtime PNG embedded into the binary.
        staged_runtime = tmp / "AppIcon-256.png"
        resize_png(staged_source, staged_runtime, RUNTIME_SIZE)
        optimize_png_lossless(staged_runtime)
        shutil.copy2(staged_runtime, runtime_png)

        # 3. Multi-resolution macOS .icns bundle.
        iconset_dir = tmp / "AppIcon.iconset"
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
            if px == MASTER_SIZE:
                shutil.copy2(staged_master, out_file)
            elif px == RUNTIME_SIZE:
                shutil.copy2(staged_runtime, out_file)
            else:
                resize_png(staged_source, out_file, px)
                optimize_png_lossless(out_file)

        subprocess.run(
            ["iconutil", "-c", "icns", str(iconset_dir), "-o", str(icns_path)],
            check=True,
        )


def parse_args(argv: list[str] | None = None) -> argparse.Namespace:
    parser = argparse.ArgumentParser(
        description="Generate macOS application icon assets (AppIcon.png, AppIcon-256.png, AppIcon.icns)."
    )
    parser.add_argument(
        "--source",
        type=Path,
        default=None,
        help="Path to a square >=1024px source PNG (defaults to assets/zeropane-icon.png, then assets/AppIcon.png).",
    )
    return parser.parse_args(argv)


def main() -> int:
    args = parse_args()
    repo_root = Path(__file__).resolve().parent.parent
    assets_dir = repo_root / "assets"
    assets_dir.mkdir(parents=True, exist_ok=True)

    master_png = assets_dir / "AppIcon.png"
    runtime_png = assets_dir / "AppIcon-256.png"
    icns_path = assets_dir / "AppIcon.icns"

    if args.source is not None:
        source_png = args.source.resolve()
    elif (assets_dir / "zeropane-icon.png").is_file():
        source_png = assets_dir / "zeropane-icon.png"
    elif master_png.is_file():
        source_png = master_png
    else:
        print(
            "Error: No source icon found. Provide --source <path> or place assets/zeropane-icon.png.",
            file=sys.stderr,
        )
        return 1

    if not source_png.is_file():
        print(f"Error: Source icon does not exist: {source_png}", file=sys.stderr)
        return 1

    build_icon_assets(source_png, master_png, runtime_png, icns_path)

    print(f"Source:    {source_png}")
    for p in (master_png, runtime_png, icns_path):
        print(f"Generated: {p.relative_to(repo_root)} ({p.stat().st_size:,} bytes)")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
