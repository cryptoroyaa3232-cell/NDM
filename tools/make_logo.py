#!/usr/bin/env python3
"""Regenerate all NDM raster assets from the canonical light/dark brand SVGs.

Requirements: python -m pip install Pillow CairoSVG
Run from the repository root: python3 tools/make_logo.py
"""
from __future__ import annotations

import io
from pathlib import Path

import cairosvg
from PIL import Image

ROOT = Path(__file__).resolve().parents[1]
BRAND = ROOT / "tools" / "brand"
NIGHT = BRAND / "ndm-night.svg"
DAY = BRAND / "ndm-day.svg"


def render(source: Path, size: int) -> Image.Image:
    png = cairosvg.svg2png(
        bytestring=source.read_bytes(),
        output_width=size * 4,
        output_height=size * 4,
    )
    with Image.open(io.BytesIO(png)) as image:
        return image.convert("RGBA").resize((size, size), Image.Resampling.LANCZOS)


def write_png(source: Path, relative_path: str, size: int) -> None:
    target = ROOT / relative_path
    target.parent.mkdir(parents=True, exist_ok=True)
    render(source, size).save(target, format="PNG", optimize=True)


def main() -> None:
    for size, name in ((512, "icon.png"), (256, "128x128@2x.png"),
                       (128, "128x128.png"), (32, "32x32.png")):
        write_png(NIGHT, f"apps/desktop/src-tauri/icons/{name}", size)
    render(NIGHT, 256).save(
        ROOT / "apps/desktop/src-tauri/icons/icon.ico",
        format="ICO",
        sizes=[(s, s) for s in (256, 128, 64, 48, 32, 24, 16)],
    )
    for size in (16, 32, 48, 128):
        write_png(NIGHT, f"extensions/browser/src/icons/{size}.png", size)
    for density, size in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96),
                          ("xxhdpi", 144), ("xxxhdpi", 192)):
        write_png(NIGHT, f"apps/android/app/src/main/res/mipmap-{density}/ic_launcher.png", size)

    preview = Image.new("RGB", (640, 360), "#f2f5f4")
    for x, background, source in ((40, "#050706", NIGHT), (360, "#ffffff", DAY)):
        tile = Image.new("RGBA", (256, 256), background)
        tile.alpha_composite(render(source, 256))
        preview.paste(tile.convert("RGB"), (x, 52))
    target = ROOT / "tools" / "logo-preview.png"
    target.parent.mkdir(parents=True, exist_ok=True)
    preview.save(target, format="PNG", optimize=True)
    print("NDM day/night brand assets and raster icons regenerated.")


if __name__ == "__main__":
    main()
