#!/usr/bin/env python3
"""Draws the NDM logo (an "N" whose last stroke is a download arrow) and writes every icon the apps use.
Run: python3 tools/make_logo.py   (needs Pillow). The shapes are the same as in tools/logo.svg."""
import os
from PIL import Image, ImageDraw, ImageFilter

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
# Glyph in a 108x108 box (the Android adaptive-icon grid); strokes are 8 wide with round ends.
N_PATH = [(31, 77), (31, 31), (67, 66)]      # left stroke, then the diagonal that runs into the arrow
SHAFT = [(67, 31), (67, 68)]                 # the arrow's shaft (the "N"'s last stroke)
HEAD = [(54.5, 63), (79.5, 63), (67, 78)]    # solid arrow head
STROKE = 8
A, B = (28, 154, 67), (96, 214, 118)   # gradient: deep green -> mint


def glyph(size, color=(255, 255, 255, 255), scale=1.0, dx=0.0, dy=0.0):
    """The white glyph on a transparent square of `size` px (drawn 4x larger, then reduced for smooth edges)."""
    k = 4
    s = size * k
    im = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    d = ImageDraw.Draw(im)
    u = s / 108 * scale
    off = (s - 108 * u) / 2

    def pt(p):
        return (off + p[0] * u + dx * s, off + p[1] * u + dy * s)

    w = STROKE * u
    for poly in (N_PATH, SHAFT):
        pts = [pt(p) for p in poly]
        d.line(pts, fill=color, width=round(w), joint="curve")
        for x, y in pts:
            d.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=color)
    # the head is a rounded triangle: fill it and soften its corners with a round-ended outline
    tri = [pt(p) for p in HEAD]
    d.polygon(tri, fill=color)
    r = 1.6 * u
    d.line(tri + [tri[0]], fill=color, width=round(2 * r), joint="curve")
    for x, y in tri:
        d.ellipse((x - r, y - r, x + r, y + r), fill=color)
    return im.resize((size, size), Image.LANCZOS)


def gradient(size):
    """Deep green at the top-left to mint at the bottom-right."""
    import numpy as np
    ys, xs = np.mgrid[0:size, 0:size]
    t = (xs + ys) / (2.0 * (size - 1))
    out = np.zeros((size, size, 4), dtype=np.uint8)
    for i in range(3):
        out[..., i] = (A[i] + (B[i] - A[i]) * t).astype(np.uint8)
    out[..., 3] = 255
    return Image.fromarray(out, "RGBA")


def rounded(size, radius=0.22):
    m = Image.new("L", (size * 4, size * 4), 0)
    ImageDraw.Draw(m).rounded_rectangle((0, 0, size * 4 - 1, size * 4 - 1), radius=int(size * 4 * radius), fill=255)
    return m.resize((size, size), Image.LANCZOS)


def icon(size, radius=0.22, glyph_scale=1.0):
    bg = gradient(size)
    bg.putalpha(rounded(size, radius))
    g = glyph(size, scale=glyph_scale)
    bg.alpha_composite(g)
    return bg


def save(img, *parts):
    path = os.path.join(ROOT, *parts)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    img.save(path)


if __name__ == "__main__":
    # Windows installer, window and tray
    big = icon(512, glyph_scale=1.45)
    save(big, "apps/desktop/src-tauri/icons/icon.png")
    save(icon(256, glyph_scale=1.45), "apps/desktop/src-tauri/icons/128x128@2x.png")
    save(icon(128, glyph_scale=1.45), "apps/desktop/src-tauri/icons/128x128.png")
    save(icon(32, glyph_scale=1.5), "apps/desktop/src-tauri/icons/32x32.png")
    ico = [icon(s, glyph_scale=1.5) for s in (256, 128, 64, 48, 32, 24, 16)]
    ico[0].save(os.path.join(ROOT, "apps/desktop/src-tauri/icons/icon.ico"), format="ICO", sizes=[(s, s) for s in (256, 128, 64, 48, 32, 24, 16)])
    # browser extension
    for s in (16, 32, 48, 128):
        save(icon(s, glyph_scale=1.5), f"extensions/browser/src/icons/{s}.png")
    # Android launcher (legacy bitmaps; the adaptive icon is the vector XML next to them)
    for name, s in (("mdpi", 48), ("hdpi", 72), ("xhdpi", 96), ("xxhdpi", 144), ("xxxhdpi", 192)):
        save(icon(s, glyph_scale=1.45), f"apps/android/app/src/main/res/mipmap-{name}/ic_launcher.png")
    # Preview sheet
    sheet = Image.new("RGBA", (1100, 300), (244, 245, 250, 255))
    for i, s in enumerate((256, 128, 64, 32)):
        sheet.alpha_composite(icon(s, glyph_scale=1.45), (20 + sum((256, 128, 64, 32)[:i]) + i * 30, 20))
    save(sheet, "tools/logo-preview.png")
    print("icons written")
