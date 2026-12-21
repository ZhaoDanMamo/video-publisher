#!/usr/bin/env python3
"""生成 Windows NSIS 安装向导的现代风格头图/欢迎图（纯离线，使用项目 OpenCV）。

用法：.venv/bin/python scripts/make-installer-assets.py <out_dir> <app-icon.png>
输出：installer-header.bmp (150x57) / installer-welcome.bmp (164x314)
"""
from __future__ import annotations

import sys
from pathlib import Path

import cv2
import numpy as np


def gradient(w: int, h: int, c1: tuple[int, int, int], c2: tuple[int, int, int]) -> np.ndarray:
    """OpenCV BGR 线性渐变。"""
    t = np.linspace(0.0, 1.0, h, dtype=np.float32)[:, None, None]
    c1v = np.array(c1, dtype=np.float32)[None, None, :]
    c2v = np.array(c2, dtype=np.float32)[None, None, :]
    img = c1v * (1.0 - t) + c2v * t
    img = np.repeat(img, w, axis=1)
    # 柔和径向高光（左上）
    yy, xx = np.mgrid[0:h, 0:w].astype(np.float32)
    d = np.sqrt((xx - w * 0.18) ** 2 + (yy - h * 0.1) ** 2) / max(w, h)
    glow = np.clip(1.0 - d * 1.5, 0.0, 1.0)[..., None] * 38.0
    img = np.clip(img + glow, 0, 255).astype(np.uint8)
    return img


def paste_icon(canvas: np.ndarray, icon_path: Path, x: int, y: int, size: int) -> None:
    icon = cv2.imread(str(icon_path), cv2.IMREAD_UNCHANGED)
    if icon is None:
        return
    icon = cv2.resize(icon, (size, size), interpolation=cv2.INTER_AREA)
    if icon.ndim == 2:
        icon = cv2.cvtColor(icon, cv2.COLOR_GRAY2BGR)
    h, w = icon.shape[:2]
    x0, y0 = max(0, x), max(0, y)
    x1, y1 = min(canvas.shape[1], x + w), min(canvas.shape[0], y + h)
    if x1 <= x0 or y1 <= y0:
        return
    icon_crop = icon[: y1 - y0, : x1 - x0]
    roi = canvas[y0:y1, x0:x1]
    if icon_crop.shape[2] == 4:
        alpha = icon_crop[:, :, 3:4].astype(np.float32) / 255.0
        roi[:] = (icon_crop[:, :, :3].astype(np.float32) * alpha + roi.astype(np.float32) * (1 - alpha)).astype(np.uint8)
    else:
        roi[:] = icon_crop[:, :, :3]


def main() -> int:
    if len(sys.argv) < 3:
        print("usage: make-installer-assets.py <out_dir> <icon.png>", file=sys.stderr)
        return 2
    out_dir = Path(sys.argv[1])
    icon_path = Path(sys.argv[2])
    out_dir.mkdir(parents=True, exist_ok=True)

    # 顶部横幅 150x57：左侧图标 + MediaFlow 品牌
    header = gradient(150, 57, (245, 240, 255), (236, 244, 255))
    # 背景右上柔光
    cv2.circle(header, (132, 6), 42, (250, 244, 255), -1, cv2.LINE_AA)
    # 底部细分隔线
    cv2.line(header, (0, 56), (150, 56), (214, 220, 235), 1, cv2.LINE_AA)
    paste_icon(header, icon_path, 10, 10, 36)
    cv2.putText(header, "MediaFlow", (55, 29), cv2.FONT_HERSHEY_SIMPLEX, 0.44, (24, 32, 52), 1, cv2.LINE_AA)
    cv2.putText(header, "Publisher", (55, 44), cv2.FONT_HERSHEY_SIMPLEX, 0.33, (108, 118, 140), 1, cv2.LINE_AA)
    cv2.imwrite(str(out_dir / "installer-header.bmp"), header)

    # 左侧欢迎图 164x314：深蓝液态渐变 + 品牌
    welcome = gradient(164, 314, (36, 26, 54), (14, 12, 28))
    # 液态光斑
    overlay = welcome.copy()
    cv2.circle(overlay, (36, 54), 92, (120, 85, 190), -1, cv2.LINE_AA)
    cv2.circle(overlay, (146, 214), 86, (170, 140, 60), -1, cv2.LINE_AA)
    cv2.circle(overlay, (118, 298), 72, (110, 150, 60), -1, cv2.LINE_AA)
    welcome = cv2.addWeighted(overlay, 0.42, welcome, 0.58, 0)
    paste_icon(welcome, icon_path, 50, 96, 64)
    title = "MediaFlow"
    (tw, _), _ = cv2.getTextSize(title, cv2.FONT_HERSHEY_SIMPLEX, 0.62, 2)
    cv2.putText(welcome, title, ((164 - tw) // 2, 196), cv2.FONT_HERSHEY_SIMPLEX, 0.62, (245, 246, 255), 2, cv2.LINE_AA)
    sub = "Studio"
    (sw, _), _ = cv2.getTextSize(sub, cv2.FONT_HERSHEY_SIMPLEX, 0.36, 1)
    cv2.putText(welcome, sub, ((164 - sw) // 2, 218), cv2.FONT_HERSHEY_SIMPLEX, 0.36, (186, 196, 220), 1, cv2.LINE_AA)
    foot = "multichannel publishing"
    (fw, _), _ = cv2.getTextSize(foot, cv2.FONT_HERSHEY_SIMPLEX, 0.28, 1)
    cv2.putText(welcome, foot, ((164 - fw) // 2, 288), cv2.FONT_HERSHEY_SIMPLEX, 0.28, (150, 160, 190), 1, cv2.LINE_AA)
    cv2.imwrite(str(out_dir / "installer-welcome.bmp"), welcome)
    print("installer assets ->", out_dir)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
