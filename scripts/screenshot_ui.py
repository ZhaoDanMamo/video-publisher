#!/usr/bin/env python3
"""无头渲染发布中心 UI 并截图（mock Tauri IPC，不访问平台 / 不写应用数据）。

用法：
    source scripts/env.sh
    python scripts/screenshot_ui.py --out docs/screenshots --scale 1

前置：已执行 scripts/build.sh（存在 dist/index.html 与 host 可执行文件用于读取 platform_list 元数据）。
输出：publish-blockers.png / publish-account-entry.png / publish-ready.png / preset-editor.png / publish-submitted.png / tasks-status.png / task-detail-drawer.png / settings-maintenance.png / publish-dark.png / publish-light.png
"""
from __future__ import annotations

import argparse
import base64
import json
import os
import secrets
import shutil
import subprocess
import sys
import tempfile
import threading
import time
import urllib.parse
from http.server import SimpleHTTPRequestHandler, ThreadingHTTPServer
from pathlib import Path

import cv2
import numpy as np
from patchright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parent.parent
DIST = ROOT / "dist"
HOST_BIN = ROOT / ".cache/cargo-target/debug/video-publisher"


# ---------------------------------------------------------------------------
# 从 MCP 读取真实 platform_list 元数据（四平台颜色、声明选项、默认预设）
# ---------------------------------------------------------------------------
def load_platforms() -> list[dict]:
    cache = ROOT / ".cache/ui-shot-platforms.json"
    if cache.is_file():
        try:
            data = json.loads(cache.read_text(encoding="utf-8"))
            if isinstance(data, list) and len(data) == 4:
                return data
        except Exception:
            pass
    if not HOST_BIN.is_file():
        raise SystemExit(f"未找到 host 二进制 {HOST_BIN}，请先运行 scripts/build.sh")
    env = os.environ.copy()
    env.update(
        {
            "VIDEO_PUBLISHER_DATA_DIR": str(ROOT / ".cache/mcp-smoke-data"),
            "VIDEO_PUBLISHER_FAKE": "1",
            "VIDEO_PUBLISHER_KEY_FILE": "1",
            "VIDEO_PUBLISHER_PROJECT_ROOT": str(ROOT),
            "RUST_LOG": "warn",
        }
    )
    proc = subprocess.Popen(
        [str(HOST_BIN), "--mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        text=True,
        env=env,
    )

    def send(payload: dict) -> None:
        assert proc.stdin is not None
        proc.stdin.write(json.dumps(payload, ensure_ascii=False) + "\n")
        proc.stdin.flush()

    def read(wanted: int) -> dict:
        assert proc.stdout is not None
        deadline = time.time() + 15
        while time.time() < deadline:
            line = proc.stdout.readline()
            if not line:
                break
            try:
                msg = json.loads(line)
            except json.JSONDecodeError:
                continue
            if msg.get("id") == wanted:
                return msg
        raise RuntimeError(f"no MCP response for id={wanted}")

    try:
        send(
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "ui-screenshot", "version": "1.0"},
                },
            }
        )
        read(1)
        send({"jsonrpc": "2.0", "method": "notifications/initialized"})
        send(
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": "platform_list", "arguments": {}},
            }
        )
        resp = read(2)
        text = "\n".join(c.get("text", "") for c in resp["result"]["content"] if isinstance(c, dict))
        data = json.loads(text)
        cache.write_text(text, encoding="utf-8")
        return data
    finally:
        try:
            if proc.stdin:
                proc.stdin.close()
        except Exception:
            pass
        proc.terminate()


# ---------------------------------------------------------------------------
# 生成示例封面 / 视频（仅用于截图）
# ---------------------------------------------------------------------------
def svg_data_url(svg: str) -> str:
    return "data:image/svg+xml;base64," + base64.b64encode(svg.encode("utf-8")).decode("ascii")


def make_cover_svg(width: int, height: int, label: str, palette: tuple[str, str, str], variant: int = 0) -> str:
    c1, c2, c3 = palette
    sun_x = width * (0.68 if variant % 2 == 0 else 0.34)
    sun_y = height * 0.3
    return f"""<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" viewBox="0 0 {width} {height}">
  <defs>
    <linearGradient id="sky" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="{c1}"/>
      <stop offset="0.58" stop-color="{c2}"/>
      <stop offset="1" stop-color="{c3}"/>
    </linearGradient>
    <linearGradient id="sea" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#0ea5e9" stop-opacity="0.82"/>
      <stop offset="1" stop-color="#0f172a" stop-opacity="0.95"/>
    </linearGradient>
  </defs>
  <rect width="{width}" height="{height}" fill="url(#sky)"/>
  <circle cx="{sun_x:.0f}" cy="{sun_y:.0f}" r="{width * 0.11:.0f}" fill="#fff7ed" opacity="0.92"/>
  <circle cx="{sun_x:.0f}" cy="{sun_y:.0f}" r="{width * 0.16:.0f}" fill="#fde68a" opacity="0.28"/>
  <path d="M0 {height*0.58:.0f} Q {width*0.25:.0f} {height*0.48:.0f} {width*0.52:.0f} {height*0.58:.0f} T {width} {height*0.56:.0f} V {height} H 0 Z" fill="url(#sea)"/>
  <path d="M0 {height*0.68:.0f} Q {width*0.28:.0f} {height*0.62:.0f} {width*0.56:.0f} {height*0.69:.0f} T {width} {height*0.66:.0f}" fill="none" stroke="#e0f2fe" stroke-width="{max(3, width//160)}" opacity="0.55"/>
  <path d="M0 {height*0.78:.0f} Q {width*0.3:.0f} {height*0.73:.0f} {width*0.62:.0f} {height*0.79:.0f} T {width} {height*0.77:.0f}" fill="none" stroke="#bae6fd" stroke-width="{max(2, width//220)}" opacity="0.42"/>
  <rect x="{width*0.07:.0f}" y="{height*0.76:.0f}" width="{width*0.86:.0f}" height="{height*0.17:.0f}" rx="{width*0.045:.0f}" fill="#0b1220" opacity="0.38"/>
  <text x="{width*0.5:.0f}" y="{height*0.838:.0f}" text-anchor="middle" font-family="-apple-system, BlinkMacSystemFont, 'PingFang SC', sans-serif" font-size="{width*0.074:.0f}" font-weight="700" fill="#ffffff">{label}</text>
  <text x="{width*0.5:.0f}" y="{height*0.892:.0f}" text-anchor="middle" font-family="-apple-system, BlinkMacSystemFont, 'PingFang SC', sans-serif" font-size="{width*0.032:.0f}" font-weight="500" fill="#e2e8f0" opacity="0.9">WEEKEND COAST · VLOG</text>
</svg>"""


def make_cover_png(svg: str) -> bytes:
    """把 SVG 封面渲染成 PNG（借助 Chromium 之前先用 OpenCV 不够渲染 SVG；此处改用彩色渐变近似）。"""
    # 截图里的封面路径会映射成 SVG data URL，不需要真实文件；此函数保留备选。
    return svg.encode("utf-8")


def make_sample_video(path: Path) -> None:
    fourcc = cv2.VideoWriter_fourcc(*"mp4v")
    writer = cv2.VideoWriter(str(path), fourcc, 24.0, (540, 960))
    for i in range(36):
        t = i / 35.0
        frame = np.zeros((960, 540, 3), dtype=np.uint8)
        # 日落海面渐变
        top = np.array([70 + 60 * t, 130 + 50 * t, 235], dtype=np.float32)
        bottom = np.array([245, 165 + 40 * t, 110], dtype=np.float32)
        for y in range(960):
            k = y / 959.0
            frame[y, :, :] = (top * (1 - k) + bottom * k).astype(np.uint8)
        cx = int(180 + 180 * t)
        cv2.circle(frame, (cx, 320), 95, (235, 245, 255), -1)
        cv2.circle(frame, (cx, 320), 150, (200, 225, 255), 2)
        for j in range(7):
            x0 = (j * 110 + i * 5) % 620 - 60
            cv2.ellipse(frame, (x0, 640 + j * 34), (150, 22), 0, 0, 180, (255, 240, 225), 3)
        writer.write(frame)
    writer.release()


PALETTES = [
    ("#fb7185", "#f59e0b", "#fef3c7"),
    ("#60a5fa", "#a78bfa", "#fce7f3"),
    ("#34d399", "#0ea5e9", "#fef9c3"),
    ("#f472b6", "#fb923c", "#fde68a"),
    ("#818cf8", "#38bdf8", "#fbcfe8"),
    ("#f97316", "#ef4444", "#fde68a"),
]


def build_mock_assets(mock_dir: Path) -> tuple[dict[str, str], dict]:
    mock_dir.mkdir(parents=True, exist_ok=True)
    video_path = mock_dir / "travel.mp4"
    make_sample_video(video_path)
    files: dict[str, str] = {"/mock/travel.mp4": "VIDEO_URL"}
    frames = []
    for i in range(6):
        palette = PALETTES[i % len(PALETTES)]
        portrait = make_cover_svg(900, 1200, f"周末去看海 · 0{i+1}", palette, variant=i)
        landscape = make_cover_svg(1200, 900, f"周末去看海 · 0{i+1}", palette, variant=i + 1)
        thumb = make_cover_svg(240, 320, f"0{i+1}", palette, variant=i)
        p_path = f"/mock/cover-{i}-portrait.jpg"
        l_path = f"/mock/cover-{i}-landscape.jpg"
        files[p_path] = svg_data_url(portrait)
        files[l_path] = svg_data_url(landscape)
        frames.append(
            {
                "index": i,
                "time": round(i * 2.4, 1),
                "portraitPath": p_path,
                "landscapePath": l_path,
                "thumbnail": svg_data_url(thumb),
            }
        )
    analysis = {
        "path": "/mock/travel.mp4",
        "duration": 15.0,
        "fps": 30.0,
        "width": 1080,
        "height": 1920,
        "frames": frames,
        "poster": files["/mock/cover-0-portrait.jpg"],
    }
    return files, analysis


# ---------------------------------------------------------------------------
# 本地静态服务器（dist + mock 视频）
# ---------------------------------------------------------------------------
class PreviewHandler(SimpleHTTPRequestHandler):
    video_path: Path | None = None

    def __init__(self, *args, **kwargs):
        super().__init__(*args, directory=str(DIST), **kwargs)

    def log_message(self, fmt, *args):  # noqa: A003
        pass

    def do_GET(self):  # noqa: N802
        parsed = urllib.parse.urlparse(self.path)
        if parsed.path == "/mock/travel.mp4" and self.video_path and self.video_path.is_file():
            data = self.video_path.read_bytes()
            self.send_response(200)
            self.send_header("Content-Type", "video/mp4")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        if parsed.path.startswith("/mock/"):
            self.send_error(404)
            return
        super().do_GET()


def build_mock_init_script(platforms: list[dict], files: dict[str, str], analysis: dict, video_url: str) -> tuple[str, list[dict]]:
    all_accounts = [
        {
            "id": "acc_douyin_demo",
            "platform": "douyin",
            "accountName": "douyin_19a5fd",
            "nickname": "douyin_19a5fd",
            "status": "valid",
            "cookieFile": "douyin_douyin_19a5fd.json",
            "hasCookie": True,
            "lastCheckedAt": None,
            "createdAt": "",
            "updatedAt": "",
        },
        {
            "id": "acc_kuaishou_demo",
            "platform": "kuaishou",
            "accountName": "kuaishou_66a8c2",
            "nickname": "kuaishou_66a8c2",
            "status": "valid",
            "cookieFile": "kuaishou_kuaishou_66a8c2.json",
            "hasCookie": True,
            "lastCheckedAt": None,
            "createdAt": "",
            "updatedAt": "",
        },
        {
            "id": "acc_tencent_demo",
            "platform": "tencent",
            "accountName": "tencent_fb2a22",
            "nickname": "tencent_fb2a22",
            "status": "valid",
            "cookieFile": "tencent_tencent_fb2a22.json",
            "hasCookie": True,
            "lastCheckedAt": None,
            "createdAt": "",
            "updatedAt": "",
        },
        {
            "id": "acc_weibo_demo",
            "platform": "weibo",
            "accountName": "weibo_c8e9d1",
            "nickname": "weibo_c8e9d1",
            "status": "valid",
            "cookieFile": "weibo_weibo_c8e9d1.json",
            "hasCookie": True,
            "lastCheckedAt": None,
            "createdAt": "",
            "updatedAt": "",
        },
    ]
    # 初始账号只保留抖音 + 视频号，便于截取“待处理项”交互状态
    initial_accounts = [a for a in all_accounts if a["platform"] in ("douyin", "tencent")]
    files = dict(files)
    files["/mock/travel.mp4"] = video_url
    def _ps(state, label, checked_at, checks, history, source="title", raw=None):
        return {
            "state": state,
            "label": label,
            "source": source,
            "raw": raw if raw is not None else [label],
            "checkedAt": checked_at,
            "checks": checks,
            "history": [
                {"state": st, "label": lb, "source": source, "checkedAt": tm}
                for (st, lb, tm) in history
            ],
        }

    sample_tasks = [
        # 发布任务 1：一次发布覆盖四平台（同 batchId），混合 已发布 / 审核中 / 处理中
        {
            "id": "task_dy_review",
            "batchId": "ui_20261219_1002_vlog01",
            "platform": "douyin",
            "accountId": "acc_douyin_demo",
            "accountName": "douyin_19a5fd",
            "title": "周末去看海｜治愈系海边 Vlog",
            "status": "success",
            "progress": 100,
            "message": "抖音 已提交（平台状态：审核中）",
            "payload": {"platform": "douyin", "title": "周末去看海｜治愈系海边 Vlog", "tags": ["旅行", "周末去哪儿"]},
            "result": {
                "fake": False,
                "platform": "douyin",
                "publishStatus": _ps(
                    "reviewing", "审核中", "2026-12-19T10:02:00+08:00", 3,
                    [("submitted", "已提交，待平台审核/发布", "2026-12-19T10:00:00+08:00"), ("reviewing", "审核中", "2026-12-19T10:02:00+08:00")],
                ),
                "logFile": "/mock/data/logs/task_task_dy_review.log",
            },
            "awaitingInput": None,
            "publishState": "reviewing",
            "statusCheckedAt": "2026-12-19T10:02:00+08:00",
            "statusChecks": 3,
            "statusNextCheckAt": "2026-12-19T10:07:00+08:00",
            "statusFailCount": 0,
            "createdAt": "2026-12-19T10:00:00+08:00",
            "updatedAt": "2026-12-19T10:02:00+08:00",
        },
        {
            "id": "task_ks_pub",
            "batchId": "ui_20261219_1002_vlog01",
            "platform": "kuaishou",
            "accountId": "acc_kuaishou_demo",
            "accountName": "kuaishou_66a8c2",
            "title": "周末去看海｜治愈系海边 Vlog",
            "status": "success",
            "progress": 100,
            "message": "快手：平台状态「已发布」",
            "payload": {"platform": "kuaishou", "title": "周末去看海｜治愈系海边 Vlog"},
            "result": {
                "fake": False,
                "platform": "kuaishou",
                "publishStatus": _ps(
                    "published", "已发布", "2026-12-19T10:05:00+08:00", 2,
                    [("submitted", "已提交，待平台审核/发布", "2026-12-19T10:00:00+08:00"), ("reviewing", "审核中", "2026-12-19T10:01:00+08:00"), ("published", "已发布", "2026-12-19T10:05:00+08:00")],
                ),
                "logFile": "/mock/data/logs/task_task_ks_pub.log",
            },
            "awaitingInput": None,
            "publishState": "published",
            "statusCheckedAt": "2026-12-19T10:05:00+08:00",
            "statusChecks": 2,
            "statusNextCheckAt": None,
            "statusFailCount": 0,
            "createdAt": "2026-12-19T10:00:00+08:00",
            "updatedAt": "2026-12-19T10:05:00+08:00",
        },
        {
            "id": "task_tc_review",
            "batchId": "ui_20261219_1002_vlog01",
            "platform": "tencent",
            "accountId": "acc_tencent_demo",
            "accountName": "tencent_fb2a22",
            "title": "周末去看海｜治愈系海边 Vlog",
            "status": "success",
            "progress": 100,
            "message": "视频号 已提交（平台状态：审核中）",
            "payload": {"platform": "tencent", "title": "周末去看海｜治愈系海边 Vlog", "isOriginal": True},
            "result": {
                "fake": False,
                "platform": "tencent",
                "publishStatus": _ps(
                    "reviewing", "审核中", "2026-12-19T10:04:00+08:00", 2,
                    [("submitted", "已提交，待平台审核/发布", "2026-12-19T10:00:00+08:00"), ("reviewing", "审核中", "2026-12-19T10:04:00+08:00")],
                ),
                "logFile": "/mock/data/logs/task_task_tc_review.log",
            },
            "awaitingInput": None,
            "publishState": "reviewing",
            "statusCheckedAt": "2026-12-19T10:04:00+08:00",
            "statusChecks": 2,
            "statusNextCheckAt": "2026-12-19T10:09:00+08:00",
            "statusFailCount": 0,
            "createdAt": "2026-12-19T10:00:00+08:00",
            "updatedAt": "2026-12-19T10:04:00+08:00",
        },
        {
            "id": "task_wb_review",
            "batchId": "ui_20261219_1002_vlog01",
            "platform": "weibo",
            "accountId": "acc_weibo_demo",
            "accountName": "weibo_c8e9d1",
            "title": "周末去看海｜治愈系海边 Vlog",
            "status": "success",
            "progress": 100,
            "message": "微博 已提交（平台状态：处理中（转码/审核））",
            "payload": {"platform": "weibo", "title": "周末去看海｜治愈系海边 Vlog", "videoType": "原创"},
            "result": {
                "fake": False,
                "platform": "weibo",
                "publishStatus": _ps(
                    "reviewing", "处理中（转码/审核）", "2026-12-19T10:03:00+08:00", 1,
                    [("reviewing", "处理中（转码/审核）", "2026-12-19T10:03:00+08:00")],
                    source="weibo_success", raw=["再发一条视频"],
                ),
                "logFile": "/mock/data/logs/task_task_wb_review.log",
            },
            "awaitingInput": None,
            "publishState": "reviewing",
            "statusCheckedAt": "2026-12-19T10:03:00+08:00",
            "statusChecks": 1,
            "statusNextCheckAt": None,
            "statusFailCount": 0,
            "createdAt": "2026-12-19T10:00:00+08:00",
            "updatedAt": "2026-12-19T10:03:00+08:00",
        },
        # 发布任务 2：一平台已发布 + 一平台未通过（部分失败）
        {
            "id": "task_dy_sunset",
            "batchId": "ui_20261218_1800_sunset02",
            "platform": "douyin",
            "accountId": "acc_douyin_demo",
            "accountName": "douyin_19a5fd",
            "title": "海边日落延时摄影",
            "status": "success",
            "progress": 100,
            "message": "抖音：平台状态「已发布」",
            "payload": {"platform": "douyin", "title": "海边日落延时摄影"},
            "result": {
                "fake": False,
                "platform": "douyin",
                "publishStatus": _ps(
                    "published", "已发布", "2026-12-18T18:35:00+08:00", 4,
                    [("submitted", "已提交，待平台审核/发布", "2026-12-18T18:00:00+08:00"), ("reviewing", "审核中", "2026-12-18T18:02:00+08:00"), ("published", "已发布", "2026-12-18T18:35:00+08:00")],
                ),
                "logFile": "/mock/data/logs/task_task_dy_sunset.log",
            },
            "awaitingInput": None,
            "publishState": "published",
            "statusCheckedAt": "2026-12-18T18:35:00+08:00",
            "statusChecks": 4,
            "statusNextCheckAt": None,
            "statusFailCount": 0,
            "createdAt": "2026-12-18T18:00:00+08:00",
            "updatedAt": "2026-12-18T18:35:00+08:00",
        },
        {
            "id": "task_tc_fail",
            "batchId": "ui_20261218_1800_sunset02",
            "platform": "tencent",
            "accountId": "acc_tencent_demo",
            "accountName": "tencent_fb2a22",
            "title": "海边日落延时摄影",
            "status": "success",
            "progress": 100,
            "message": "视频号：平台状态「未通过」",
            "payload": {"platform": "tencent", "title": "海边日落延时摄影"},
            "result": {
                "fake": False,
                "platform": "tencent",
                "publishStatus": _ps(
                    "failed", "未通过", "2026-12-18T18:15:00+08:00", 2,
                    [("reviewing", "审核中", "2026-12-18T18:02:00+08:00"), ("failed", "未通过", "2026-12-18T18:15:00+08:00")],
                    raw=["审核未通过"],
                ),
                "errorCode": "PLATFORM_REJECTED",
                "logFile": "/mock/data/logs/task_task_tc_fail.log",
            },
            "awaitingInput": None,
            "publishState": "failed",
            "statusCheckedAt": "2026-12-18T18:15:00+08:00",
            "statusChecks": 2,
            "statusNextCheckAt": None,
            "statusFailCount": 0,
            "createdAt": "2026-12-18T18:00:00+08:00",
            "updatedAt": "2026-12-18T18:15:00+08:00",
        },
        # 发布任务 3：两平台全部已发布
        {
            "id": "task_dy_night",
            "batchId": "ui_20261217_2100_night03",
            "platform": "douyin",
            "accountId": "acc_douyin_demo",
            "accountName": "douyin_19a5fd",
            "title": "城市夜景延时摄影合集",
            "status": "success",
            "progress": 100,
            "message": "抖音：平台状态「已发布」",
            "payload": {"platform": "douyin", "title": "城市夜景延时摄影合集"},
            "result": {
                "fake": False,
                "platform": "douyin",
                "publishStatus": _ps(
                    "published", "已发布", "2026-12-17T21:30:00+08:00", 4,
                    [("submitted", "已提交，待平台审核/发布", "2026-12-17T21:00:00+08:00"), ("reviewing", "审核中", "2026-12-17T21:03:00+08:00"), ("published", "已发布", "2026-12-17T21:30:00+08:00")],
                ),
                "logFile": "/mock/data/logs/task_task_dy_night.log",
            },
            "awaitingInput": None,
            "publishState": "published",
            "statusCheckedAt": "2026-12-17T21:30:00+08:00",
            "statusChecks": 4,
            "statusNextCheckAt": None,
            "statusFailCount": 0,
            "createdAt": "2026-12-17T21:00:00+08:00",
            "updatedAt": "2026-12-17T21:30:00+08:00",
        },
        {
            "id": "task_ks_night",
            "batchId": "ui_20261217_2100_night03",
            "platform": "kuaishou",
            "accountId": "acc_kuaishou_demo",
            "accountName": "kuaishou_66a8c2",
            "title": "城市夜景延时摄影合集",
            "status": "success",
            "progress": 100,
            "message": "快手：平台状态「已发布」",
            "payload": {"platform": "kuaishou", "title": "城市夜景延时摄影合集"},
            "result": {
                "fake": False,
                "platform": "kuaishou",
                "publishStatus": _ps(
                    "published", "已发布", "2026-12-17T21:25:00+08:00", 3,
                    [("submitted", "已提交，待平台审核/发布", "2026-12-17T21:00:00+08:00"), ("reviewing", "审核中", "2026-12-17T21:02:00+08:00"), ("published", "已发布", "2026-12-17T21:25:00+08:00")],
                ),
                "logFile": "/mock/data/logs/task_task_ks_night.log",
            },
            "awaitingInput": None,
            "publishState": "published",
            "statusCheckedAt": "2026-12-17T21:25:00+08:00",
            "statusChecks": 3,
            "statusNextCheckAt": None,
            "statusFailCount": 0,
            "createdAt": "2026-12-17T21:00:00+08:00",
            "updatedAt": "2026-12-17T21:25:00+08:00",
        },
        # 发布任务 4：进行中（抖音发布中 60% / 视频号排队中）
        {
            "id": "task_dy_teaser",
            "batchId": "ui_20261219_1030_teaser04",
            "platform": "douyin",
            "accountId": "acc_douyin_demo",
            "accountName": "douyin_19a5fd",
            "title": "新视频预告 · 剪辑花絮",
            "status": "running",
            "progress": 60,
            "message": "正在填写标题与简介",
            "payload": {"platform": "douyin", "title": "新视频预告 · 剪辑花絮"},
            "result": None,
            "awaitingInput": None,
            "heartbeatAt": "2026-12-19T10:31:00+08:00",
            "publishState": None,
            "statusChecks": 0,
            "statusFailCount": 0,
            "createdAt": "2026-12-19T10:30:00+08:00",
            "updatedAt": "2026-12-19T10:31:00+08:00",
        },
        {
            "id": "task_tc_teaser",
            "batchId": "ui_20261219_1030_teaser04",
            "platform": "tencent",
            "accountId": "acc_tencent_demo",
            "accountName": "tencent_fb2a22",
            "title": "新视频预告 · 剪辑花絮",
            "status": "queued",
            "progress": 0,
            "message": "排队中",
            "payload": {"platform": "tencent", "title": "新视频预告 · 剪辑花絮"},
            "result": None,
            "awaitingInput": None,
            "publishState": None,
            "statusChecks": 0,
            "statusFailCount": 0,
            "createdAt": "2026-12-19T10:30:00+08:00",
            "updatedAt": "2026-12-19T10:30:00+08:00",
        },
    ]
    payload = {
        "platforms": platforms,
        "allAccounts": all_accounts,
        "initialAccounts": initial_accounts,
        "settings": {"fakeMode": False, "headless": True, "maxHistory": 100},
        "files": files,
        "analysis": analysis,
        "overrides": {"original": {}, "repost": {}, "ai": {}},
        "tasks": sample_tasks,
        "backups": [
            {
                "name": "app_backup_20261220_103000_demo.db",
                "path": "/mock/data/backups/app_backup_20261220_103000_demo.db",
                "sizeBytes": 524288,
                "modifiedAt": "2026-12-20T10:30:00+08:00",
            },
            {
                "name": "pre_restore_20261220_091500_demo.db",
                "path": "/mock/data/backups/pre_restore_20261220_091500_demo.db",
                "sizeBytes": 491520,
                "modifiedAt": "2026-12-20T09:15:00+08:00",
            },
        ],
    }
    payload_json = json.dumps(payload, ensure_ascii=False)
    script = f"""
(() => {{
  const MOCK = {payload_json};
  const state = {{
    accounts: MOCK.initialAccounts.slice(),
    overrides: JSON.parse(JSON.stringify(MOCK.overrides)),
    submitted: 0,
    drafts: [],
    backups: MOCK.backups.slice(),
  }};
  window.__MOCK_STATE__ = state;
  window.__MOCK_ALL_ACCOUNTS__ = MOCK.allAccounts;
  // patchright 的 page.evaluate 在隔离世界执行，不能直接改这个闭包里的 state。
  // DOM 是两个世界共享的：测试脚本设置 body.dataset.mockFillAccounts=1，
  // 下一次 account_list 调用就在这里读取开关并返回四平台完整账号。
  const ok = (v) => Promise.resolve(JSON.parse(JSON.stringify(v)));
  // serde-wasm-bindgen 可能把参数对象序列化为 JS Map，这里统一转成普通对象
  const plain = (v) => {{
    if (v instanceof Map) {{
      const o = {{}};
      for (const [k, val] of v.entries()) o[String(k)] = plain(val);
      return o;
    }}
    if (Array.isArray(v)) return v.map(plain);
    if (v && typeof v === 'object') {{
      const o = {{}};
      for (const k of Object.keys(v)) o[k] = plain(v[k]);
      return o;
    }}
    return v;
  }};
  window.__TAURI__ = {{
    core: {{
      convertFileSrc: (path) => (MOCK.files && MOCK.files[path]) || path,
      invoke: async (cmd, args) => {{
        args = plain(args || {{}});
        switch (cmd) {{
          case 'platform_list': return ok(MOCK.platforms);
          case 'settings_get': return ok(MOCK.settings);
          case 'account_list':
            if (document.body && document.body.dataset.mockFillAccounts === '1') {{
              state.accounts = MOCK.allAccounts.slice();
            }}
            return ok(state.accounts);
          case 'app_info': return ok({{ worker: {{ python: '3.12.16', fake: false }}, dataDir: '/mock/data', upstreamCommit: 'ea11309' }});
          case 'preset_overrides_get': return ok(state.overrides);
          case 'preset_override_save': {{
            state.overrides = Object.assign({{}}, state.overrides, {{ [args.kind]: args.actions }});
            return ok(state.overrides);
          }}
          case 'preset_override_reset': {{
            state.overrides = Object.assign({{}}, state.overrides, {{ [args.kind]: {{}} }});
            return ok(state.overrides);
          }}
          case 'task_list':
          case 'history_list': return ok(MOCK.tasks);
          case 'task_auto_refresh_once': return ok(null);
          case 'task_log_tail': return ok('[mock] 发布任务日志尾部示例\\n[2026-12-19T10:00:00+08:00] task=douyin publish start\\n[progress] 26 正在打开抖音发布页并准备上传\\n[progress] 60 正在填写标题与简介\\n[progress] 84 正在提交发布\\n[result] ok=true message=抖音已提交（平台状态：审核中）');
          case 'open_data_subdir': return ok('/mock/data/' + args.kind);
          case 'cleanup_rebuildable_cache': return ok(3);
          case 'draft_list': return ok(state.drafts);
          case 'draft_save': {{
            const input = args.input || {{}};
            const draft = {{
              id: input.id || 'draft_mock',
              name: input.name || 'publish-autosave',
              payload: input.payload || {{}},
              createdAt: '2026-12-19T00:00:00+08:00',
              updatedAt: '2026-12-19T00:00:00+08:00',
            }};
            state.drafts = [draft];
            return ok(draft);
          }}
          case 'draft_delete': state.drafts = []; return ok(null);
          case 'list_backups': return ok(state.backups);
          case 'backup_database': {{
            const backup = {{
              name: 'app_backup_20261220_133000_demo.db',
              path: '/mock/data/backups/app_backup_20261220_133000_demo.db',
              sizeBytes: 532480,
              modifiedAt: '2026-12-20T13:30:00+08:00',
            }};
            state.backups = [backup].concat(state.backups);
            return ok(backup.path);
          }}
          case 'restore_database': return ok(args.path);
          case 'pick_file':
            return ok(args.kind === 'video' ? '/mock/travel.mp4' : null);
          case 'allow_asset_file': return ok(null);
          case 'video_analyze': return ok(MOCK.analysis);
          case 'publish_submit':
            state.submitted = (args.request && args.request.items ? args.request.items.length : 0) || 4;
            return ok({{ batchId: (args.request && args.request.requestId) || 'pub_mock_submit_001', taskIds: Array.from({{ length: state.submitted }}, (_, i) => 'task_mock_' + (i + 1)) }});
          case 'login_cancel': return ok(null);
          default:
            console.warn('[mock] unhandled invoke', cmd, args);
            return ok(null);
        }}
      }},
    }},
  }};
}})();
"""
    return script, all_accounts


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--out", default=str(ROOT / "docs/screenshots"))
    parser.add_argument("--scale", type=int, default=2, help="设备像素比（文档截图可用 1 控制体积）")
    parser.add_argument("--width", type=int, default=1400, help="窗口逻辑宽度（最小支持 1120）")
    parser.add_argument("--height", type=int, default=880, help="窗口逻辑高度（最小支持 720）")
    args = parser.parse_args()
    out_dir = Path(args.out)
    out_dir.mkdir(parents=True, exist_ok=True)
    if not (DIST / "index.html").is_file():
        raise SystemExit("dist/index.html 不存在，请先构建前端（scripts/build.sh）")

    platforms = load_platforms()
    tmp_dir = Path(tempfile.mkdtemp(prefix="vp-ui-shot-"))
    server = None
    try:
        files, analysis = build_mock_assets(tmp_dir)
        PreviewHandler.video_path = tmp_dir / "travel.mp4"
        server = ThreadingHTTPServer(("127.0.0.1", 0), PreviewHandler)
        port = server.server_address[1]
        threading.Thread(target=server.serve_forever, daemon=True).start()
        video_url = f"http://127.0.0.1:{port}/mock/travel.mp4"
        init_script, all_accounts = build_mock_init_script(platforms, files, analysis, video_url)

        with sync_playwright() as pw:
            browser = pw.chromium.launch(headless=True, channel="chromium", args=["--no-sandbox"])
            context = browser.new_context(
                viewport={"width": args.width, "height": args.height},
                device_scale_factor=args.scale,
                locale="zh-CN",
                color_scheme="light",
            )
            context.add_init_script(script=init_script)
            page = context.new_page()
            page.goto(f"http://127.0.0.1:{port}/index.html", wait_until="load")
            page.wait_for_selector(".preset-card", timeout=15000)
            page.wait_for_timeout(900)

            # 1) 待处理项：初始无视频 + 快手/微博未登录
            page.screenshot(path=str(out_dir / "publish-blockers.png"))
            print("saved", out_dir / "publish-blockers.png")

            # 1.5) 点击待处理平台：右侧平台设置显示「去登录」入口
            page.locator(".rail-item", has_text="快手").click()
            page.wait_for_timeout(350)
            page.screenshot(path=str(out_dir / "publish-account-entry.png"))
            print("saved", out_dir / "publish-account-entry.png")
            page.locator(".rail-item", has_text="抖音").click()
            page.wait_for_timeout(200)

            # 2) 补齐账号（模拟从账号矩阵返回）→ 选择视频 → 填标题/简介/话题/定时
            # patchright 的 evaluate 在隔离世界执行；用共享 DOM 上的 dataset
            # 作为开关，下一次 account_list 轮询会读取并返回完整账号。
            page.evaluate("document.body.dataset.mockFillAccounts = '1'")
            for _ in range(20):
                if page.locator(".rail-count.ready").count() == 4:
                    break
                page.wait_for_timeout(500)
            else:
                raise RuntimeError("mock 账号填充后，四路通道未在 10 秒内全部就绪")
            page.locator(".video-pick .btn").click()
            page.wait_for_selector(".rmb-cover-img", timeout=10000)
            page.wait_for_timeout(500)
            page.locator('input[placeholder*="视频默认标题"]').fill("周末去看海｜治愈系海边 Vlog")
            page.locator('textarea[placeholder*="补充视频默认简介"]').fill("把日落、海浪和风声装进这条视频里。")
            tag_input = page.locator('input[placeholder*="输入话题后按 Enter"]')
            for tag in ("旅行", "周末去哪儿", "治愈系"):
                tag_input.fill(tag)
                tag_input.press("Enter")
                page.wait_for_timeout(120)
            page.locator(".schedule-presets .chip-btn", has_text="明天 10:00").click()
            page.wait_for_selector(".status-dot.ready", timeout=10000)
            page.locator(".content").evaluate("el => { el.scrollTop = 0; }")
            page.wait_for_timeout(500)
            page.screenshot(path=str(out_dir / "publish-ready.png"))
            print("saved", out_dir / "publish-ready.png")

            # 3) 预设编辑器
            page.locator(".preset-edit-btn").first.click()
            page.wait_for_selector(".preset-editor-modal", timeout=5000)
            page.wait_for_timeout(300)
            page.screenshot(path=str(out_dir / "preset-editor.png"))
            print("saved", out_dir / "preset-editor.png")
            page.locator(".preset-editor-actions-right .btn-ghost").click()
            page.wait_for_timeout(250)

            # 4) 提交成功态（Dock 显示“查看进度”入口）
            page.locator(".publish-btn").click()
            page.wait_for_selector(".dock-success-link", timeout=5000)
            page.wait_for_timeout(300)
            page.screenshot(path=str(out_dir / "publish-submitted.png"))
            print("saved", out_dir / "publish-submitted.png")

            # 5) 任务中心：平台审核状态回显、时间线、筛选与错误码/日志路径
            page.wait_for_timeout(3400)
            page.locator(".nav-item", has_text="任务与审核").click()
            page.wait_for_selector(".task-status-box", timeout=5000)
            page.wait_for_timeout(500)
            page.screenshot(path=str(out_dir / "tasks-status.png"))
            print("saved", out_dir / "tasks-status.png")

            # 5.2) 任务详情/日志抽屉
            page.locator(".task-card").first.locator(".task-actions button", has_text="详情").click()
            page.wait_for_selector(".task-drawer .log-viewer", timeout=5000)
            page.wait_for_timeout(400)
            page.screenshot(path=str(out_dir / "task-detail-drawer.png"))
            print("saved", out_dir / "task-detail-drawer.png")
            page.locator(".drawer-head .btn", has_text="关闭").click()
            page.wait_for_timeout(200)

            # 5.5) 设置页：数据与维护 / 备份列表 / 恢复确认
            page.locator(".nav-item", has_text="系统设置").click()
            page.wait_for_selector(".backup-row", timeout=5000)
            page.wait_for_timeout(400)
            page.locator(".backup-row .btn").click()
            page.wait_for_selector(".restore-confirm", timeout=5000)
            page.locator(".content").evaluate("el => { el.scrollTop = el.scrollHeight; }")
            page.wait_for_timeout(300)
            page.screenshot(path=str(out_dir / "settings-maintenance.png"))
            print("saved", out_dir / "settings-maintenance.png")
            page.locator(".restore-confirm .btn-ghost").click()
            page.wait_for_timeout(150)

            # 6) 深色模式（跟随系统 prefers-color-scheme: dark）
            dark_ctx = browser.new_context(
                viewport={"width": args.width, "height": args.height},
                device_scale_factor=args.scale,
                locale="zh-CN",
                color_scheme="dark",
            )
            dark_ctx.add_init_script(script=init_script)
            dark_page = dark_ctx.new_page()
            dark_page.goto(f"http://127.0.0.1:{port}/index.html", wait_until="load")
            dark_page.wait_for_selector(".preset-card", timeout=15000)
            dark_page.wait_for_timeout(700)
            dark_page.screenshot(path=str(out_dir / "publish-dark.png"))
            print("saved", out_dir / "publish-dark.png")
            dark_ctx.close()

            # 7) 浅色主题（localStorage vp_theme=light，设置页「界面主题」）
            light_ctx = browser.new_context(
                viewport={"width": args.width, "height": args.height},
                device_scale_factor=args.scale,
                locale="zh-CN",
                color_scheme="light",
            )
            light_ctx.add_init_script(script=init_script)
            light_ctx.add_init_script(script="try{localStorage.setItem('vp_theme','light')}catch(e){}")
            light_page = light_ctx.new_page()
            light_page.goto(f"http://127.0.0.1:{port}/index.html", wait_until="load")
            light_page.wait_for_selector(".preset-card", timeout=15000)
            light_page.wait_for_timeout(700)
            light_page.screenshot(path=str(out_dir / "publish-light.png"))
            print("saved", out_dir / "publish-light.png")
            light_ctx.close()
            browser.close()
        return 0
    finally:
        if server:
            server.shutdown()
        shutil.rmtree(tmp_dir, ignore_errors=True)


if __name__ == "__main__":
    raise SystemExit(main())
