#!/usr/bin/env python3
"""生成 1024×1024 透明底应用图标 app-icon.png（信号播放：橙色圆角底座 + 播放三角 + 广播弧线）。

用法：.venv/bin/python scripts/make-app-icon.py [out_path]
生成后运行 `tauri icon app-icon.png` 可重建 src-tauri/icons 下的 icns / ico / png。
"""
from __future__ import annotations

import math
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent


def rounded_polygon(points: list[tuple[float, float]], radius: float) -> str:
    """带圆角的闭合多边形 SVG path。"""
    n = len(points)
    corners = []
    for i in range(n):
        p0, p1, p2 = points[(i - 1) % n], points[i], points[(i + 1) % n]
        v1 = (p0[0] - p1[0], p0[1] - p1[1])
        v2 = (p2[0] - p1[0], p2[1] - p1[1])
        l1, l2 = math.hypot(*v1), math.hypot(*v2)
        u1 = (v1[0] / l1, v1[1] / l1)
        u2 = (v2[0] / l2, v2[1] / l2)
        ang = math.acos(max(-1.0, min(1.0, u1[0] * u2[0] + u1[1] * u2[1])))
        d = radius / math.tan(ang / 2)
        corners.append(
            (
                (p1[0] + u1[0] * d, p1[1] + u1[1] * d),
                p1,
                (p1[0] + u2[0] * d, p1[1] + u2[1] * d),
            )
        )
    parts = [f"M {corners[0][2][0]:.2f} {corners[0][2][1]:.2f}"]
    for i in range(n):
        a, p, b = corners[(i + 1) % n]
        parts.append(f"L {a[0]:.2f} {a[1]:.2f} Q {p[0]:.2f} {p[1]:.2f} {b[0]:.2f} {b[1]:.2f}")
    return " ".join(parts) + " Z"


def broadcast_arc(cx: float, cy: float, r: float, half_deg: float, stroke: float, opacity: float) -> str:
    a0, a1 = math.radians(-half_deg), math.radians(half_deg)
    x0, y0 = cx + r * math.cos(a0), cy + r * math.sin(a0)
    x1, y1 = cx + r * math.cos(a1), cy + r * math.sin(a1)
    return (
        f'<path d="M {x0:.1f} {y0:.1f} A {r} {r} 0 0 1 {x1:.1f} {y1:.1f}" fill="none" '
        f'stroke="url(#ivory)" stroke-width="{stroke}" stroke-linecap="round" opacity="{opacity}"/>'
    )


def build_svg() -> str:
    cy = 512.0
    tri = rounded_polygon([(172, cy - 186), (172, cy + 186), (516, cy)], 56)
    arcs = "".join(
        broadcast_arc(336, cy, r, 43, 52, op) for r, op in ((292, 0.94), (392, 0.64), (492, 0.34))
    )
    return f'''<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1024 1024" width="1024" height="1024">
  <defs>
    <linearGradient id="tileHot" x1="0.08" y1="0" x2="0.92" y2="1">
      <stop offset="0" stop-color="#FF9E58"/>
      <stop offset="0.46" stop-color="#FF6233"/>
      <stop offset="1" stop-color="#E5351C"/>
    </linearGradient>
    <linearGradient id="ivory" x1="0.1" y1="0" x2="0.85" y2="1">
      <stop offset="0" stop-color="#FFFFFF"/>
      <stop offset="0.55" stop-color="#FFF4E9"/>
      <stop offset="1" stop-color="#FFDFC8"/>
    </linearGradient>
    <radialGradient id="gloss" cx="0.24" cy="0.1" r="0.72">
      <stop offset="0" stop-color="#FFFFFF" stop-opacity="0.30"/>
      <stop offset="0.4" stop-color="#FFFFFF" stop-opacity="0.05"/>
      <stop offset="1" stop-color="#FFFFFF" stop-opacity="0"/>
    </radialGradient>
    <radialGradient id="vign" cx="0.5" cy="0.45" r="0.75">
      <stop offset="0" stop-color="#000000" stop-opacity="0"/>
      <stop offset="0.75" stop-color="#000000" stop-opacity="0"/>
      <stop offset="1" stop-color="#7A1404" stop-opacity="0.28"/>
    </radialGradient>
    <linearGradient id="rim" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#FFFFFF" stop-opacity="0.42"/>
      <stop offset="0.3" stop-color="#FFFFFF" stop-opacity="0.06"/>
      <stop offset="1" stop-color="#FFFFFF" stop-opacity="0"/>
    </linearGradient>
    <filter id="glyphShadow" x="-40%" y="-40%" width="180%" height="180%">
      <feDropShadow dx="0" dy="16" stdDeviation="16" flood-color="#7A1B05" flood-opacity="0.4"/>
    </filter>
    <filter id="soft" x="-40%" y="-40%" width="180%" height="180%">
      <feGaussianBlur stdDeviation="22"/>
    </filter>
  </defs>
  <rect x="56" y="56" width="912" height="912" rx="214" fill="url(#tileHot)"/>
  <rect x="56" y="56" width="912" height="912" rx="214" fill="url(#vign)"/>
  <rect x="56" y="56" width="912" height="912" rx="214" fill="url(#gloss)"/>
  <rect x="60" y="60" width="904" height="904" rx="210" fill="none" stroke="url(#rim)" stroke-width="4"/>
  <g filter="url(#soft)" opacity="0.32"><path d="{tri}" fill="#FFF2E4"/></g>
  <path d="{tri}" fill="url(#ivory)" filter="url(#glyphShadow)"/>
  {arcs}
</svg>'''


def main() -> int:
    out = Path(sys.argv[1]) if len(sys.argv) > 1 else ROOT / "app-icon.png"
    from patchright.sync_api import sync_playwright

    svg = build_svg()
    html = (
        "<!doctype html><html><head><style>"
        "html,body{margin:0;padding:0;background:transparent;width:1024px;height:1024px;overflow:hidden}"
        "svg{display:block;width:1024px;height:1024px}"
        "</style></head><body>" + svg + "</body></html>"
    )
    with sync_playwright() as pw:
        browser = pw.chromium.launch(headless=True, channel="chromium", args=["--no-sandbox"])
        ctx = browser.new_context(viewport={"width": 1024, "height": 1024}, device_scale_factor=1)
        page = ctx.new_page()
        page.set_content(html)
        page.wait_for_timeout(200)
        page.screenshot(path=str(out), omit_background=True)
        browser.close()
    print("app icon ->", out)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
