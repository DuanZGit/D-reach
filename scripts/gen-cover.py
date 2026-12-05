#!/usr/bin/env python3
"""生成 d-reach 的 README 封面图（docs/covers/d-reach.png，1200x630）。

纯 PIL + Noto Sans CJK，无外部依赖。改这里再跑 `python3 scripts/gen-cover.py`。
"""
from __future__ import annotations

import os
import subprocess

from PIL import Image, ImageDraw, ImageFont

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "docs", "covers")
CJK_BOLD = "/home/duanz/.local/share/fonts/noto-cjk/NotoSansCJK-Bold.ttc"
CJK_REG = "/home/duanz/.local/share/fonts/noto-cjk/NotoSansCJK-Regular.ttc"
MONO = "/usr/share/fonts/truetype/noto/NotoSansMono-Regular.ttf"
# 大字形用 DejaVu：Noto Mono 缺 ⌕ 这类符号，会渲染成方框
MONO_SYM = "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf"

W, H = 1200, 630
BG_TOP = (15, 21, 38)
BG_BOT = (26, 32, 56)

TITLE = "统一检索路由"
ACCENT = "#38bdf8"
GLYPH = "⌕"


def channel_count() -> int:
    """通道数从 fanout.sh 现算，避免封面上的数字跟路由表脱节。"""
    try:
        out = subprocess.run(
            ["bash", os.path.join(ROOT, "scripts", "fanout.sh"), "--list"],
            capture_output=True, text=True, timeout=60, cwd=ROOT,
        ).stdout
        return sum(1 for ln in out.splitlines() if len(ln.split()) >= 2 and ln.split()[1] in ("base", "deep"))
    except Exception:
        return 0


SUB = f"{channel_count()} 通道并发 · 额度记账 · SSRF 防护"


def hexrgb(s: str) -> tuple[int, int, int]:
    s = s.lstrip("#")
    return tuple(int(s[i : i + 2], 16) for i in (0, 2, 4))  # type: ignore


def font(path: str, size: int, index: int = 2) -> ImageFont.FreeTypeFont:
    try:
        return ImageFont.truetype(path, size, index=index)
    except Exception:
        return ImageFont.truetype(path, size)


def gradient(w: int, h: int) -> Image.Image:
    img = Image.new("RGB", (w, h))
    d = ImageDraw.Draw(img)
    for y in range(h):
        t = y / (h - 1)
        c = tuple(int(BG_TOP[i] + (BG_BOT[i] - BG_TOP[i]) * t) for i in range(3))
        d.line([(0, y), (w, y)], fill=c)
    return img


def decorate(img: Image.Image, accent: tuple[int, int, int]) -> None:
    """低透明度网格 + 右上角光斑，避免纯色单调。"""
    layer = Image.new("RGBA", img.size, 0)
    d = ImageDraw.Draw(layer)
    for x in range(0, W, 48):
        d.line([(x, 0), (x, H)], fill=(255, 255, 255, 8), width=1)
    for y in range(0, H, 48):
        d.line([(0, y), (W, y)], fill=(255, 255, 255, 8), width=1)
    for r, a in ((360, 26), (280, 34), (200, 44)):
        d.ellipse([W - 300 - r, -r + 190, W - 300 + r, r + 190], fill=accent + (a,))
    if img.mode == "RGBA":
        img.alpha_composite(layer)
    else:
        img.paste(Image.alpha_composite(img.convert("RGBA"), layer).convert("RGB"), (0, 0))


def badge(d: ImageDraw.ImageDraw, x: int, y: int, text: str, accent) -> None:
    f = font(MONO, 22)
    tw = d.textlength(text, font=f)
    d.rounded_rectangle([x, y, x + tw + 32, y + 42], radius=21, outline=accent + (150,), width=2)
    d.text((x + 16, y + 8), text, font=f, fill=accent)


def cover() -> str:
    accent = hexrgb(ACCENT)
    base = gradient(W, H).convert("RGBA")
    decorate(base, accent)
    d = ImageDraw.Draw(base)

    d.rounded_rectangle([64, 96, 72, 534], radius=4, fill=accent)
    badge(d, 96, 96, "PI EXTENSION  ·  SKILL", accent)

    d.text((96, 196), TITLE, font=font(CJK_BOLD, 84), fill=(240, 244, 255))
    d.text((100, 320), SUB, font=font(CJK_REG, 32), fill=(150, 162, 190))

    d.text((100, 452), "npm  @duanz/pi-d-reach", font=font(MONO, 26), fill=(120, 132, 160))
    d.text((100, 492), "pi install npm:@duanz/pi-d-reach", font=font(MONO, 24), fill=accent)

    f_glyph = font(MONO_SYM, 300)
    tw = d.textlength(GLYPH, font=f_glyph)
    d.text((W - 150 - tw, 180), GLYPH, font=f_glyph, fill=accent + (46,))

    d.text((100, 560), "github.com/DuanZGit/D-reach", font=font(MONO, 20), fill=(96, 106, 130))

    try:
        os.makedirs(OUT, exist_ok=True)
    except OSError as e:
        raise SystemExit(f"建目录失败 {OUT}: {e}")
    path = os.path.join(OUT, "d-reach.png")
    base.convert("RGB").save(path, "PNG", optimize=True)
    return path


if __name__ == "__main__":
    print(cover())
