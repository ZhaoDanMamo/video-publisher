#!/usr/bin/env python3
"""从本地视频抓取候选封面帧（供桌面端视频预览与封面选择使用）。

由 Rust `Core::analyze_video` / `Core::extract_auto_cover` 以
`python worker/video_frames.py` 方式调用，stdin 传入 JSON 参数，stdout 输出 JSON 结果；
不访问网络、不依赖 ffmpeg（使用项目 .venv 内已有的 OpenCV）。

输入：
{
  "video": "/abs/path/video.mp4",
  "outDir": "/abs/path/derived_covers/v_xxx",
  "prefix": "frame",
  "count": 6,
  "thumbnails": true
}

输出：
{
  "ok": true,
  "duration": 12.3, "fps": 29.97, "width": 720, "height": 1280,
  "frames": [
    {"index": 0, "time": 0.0,
     "portraitPath": ".../frame_0_portrait.jpg",   # 3:4 居中裁剪
     "landscapePath": ".../frame_0_landscape.jpg", # 4:3 居中裁剪
     "thumbnail": "data:image/jpeg;base64,..."}    # thumbnails=false 时省略
  ]
}
"""
from __future__ import annotations

import base64
import json
import os
import sys
from pathlib import Path

os.environ.setdefault("OPENCV_LOG_LEVEL", "ERROR")
os.environ.setdefault("OPENCV_FFMPEG_LOGLEVEL", "-8")

import cv2  # type: ignore  # noqa: E402


def _center_crop(frame, aspect_w: int, aspect_h: int):
    h, w = frame.shape[:2]
    if w <= 0 or h <= 0:
        return frame
    target_ratio = aspect_w / aspect_h
    cur_ratio = w / h
    if cur_ratio > target_ratio:
        new_w = int(round(h * target_ratio))
        x0 = max(0, (w - new_w) // 2)
        return frame[:, x0 : x0 + new_w]
    if cur_ratio < target_ratio:
        new_h = int(round(w / target_ratio))
        y0 = max(0, (h - new_h) // 2)
        return frame[y0 : y0 + new_h, :]
    return frame


def _resize_max_width(frame, max_width: int):
    h, w = frame.shape[:2]
    if w <= max_width:
        return frame
    scale = max_width / float(w)
    return cv2.resize(frame, (max_width, max(1, int(round(h * scale)))), interpolation=cv2.INTER_AREA)


def _encode(frame, quality: int) -> bytes:
    ok, buf = cv2.imencode(".jpg", frame, [int(cv2.IMWRITE_JPEG_QUALITY), int(quality)])
    if not ok:
        raise RuntimeError("JPEG 编码失败")
    return buf.tobytes()


def _thumbnail_data_url(frame, max_side: int = 240) -> str:
    h, w = frame.shape[:2]
    if max(h, w) > max_side:
        scale = max_side / float(max(h, w))
        frame = cv2.resize(frame, (max(1, int(round(w * scale))), max(1, int(round(h * scale)))), interpolation=cv2.INTER_AREA)
    data = _encode(frame, 78)
    return "data:image/jpeg;base64," + base64.b64encode(data).decode("ascii")


def _read_at(cap, time_sec: float, frame_index: int | None, fallback_frame=None):
    if frame_index is not None:
        try:
            cap.set(cv2.CAP_PROP_POS_FRAMES, float(frame_index))
            ok, frame = cap.read()
            if ok and frame is not None:
                return frame
        except Exception:
            pass
    try:
        cap.set(cv2.CAP_PROP_POS_MSEC, float(time_sec) * 1000.0)
        ok, frame = cap.read()
        if ok and frame is not None:
            return frame
    except Exception:
        pass
    if fallback_frame is not None:
        return fallback_frame
    cap.set(cv2.CAP_PROP_POS_FRAMES, 0.0)
    ok, frame = cap.read()
    if not ok or frame is None:
        raise RuntimeError("无法从视频解码画面")
    return frame


def analyze(video: str, out_dir: str, prefix: str = "frame", count: int = 6, thumbnails: bool = True) -> dict:
    video_path = Path(video)
    if not video_path.is_file():
        raise FileNotFoundError(f"视频文件不存在：{video}")
    out_path = Path(out_dir)
    out_path.mkdir(parents=True, exist_ok=True)

    cap = cv2.VideoCapture(str(video_path))
    if not cap.isOpened():
        raise RuntimeError("无法打开视频文件（格式不受支持或文件已损坏）")
    try:
        fps = float(cap.get(cv2.CAP_PROP_FPS) or 0.0)
        frame_count = float(cap.get(cv2.CAP_PROP_FRAME_COUNT) or 0.0)
        if fps <= 0 or fps > 240:
            fps = 0.0
        duration = (frame_count / fps) if (fps > 0 and frame_count > 0) else 0.0

        # 先拿首帧（同时用于校验视频是否可解码、并确定旋转后的实际宽高）
        cap.set(cv2.CAP_PROP_POS_FRAMES, 0.0)
        ok, first = cap.read()
        if not ok or first is None:
            raise RuntimeError("无法从视频读取第一帧（可能不是有效的视频文件）")
        height, width = first.shape[:2]

        count = max(1, min(int(count or 1), 12))
        if count == 1:
            fractions = [0.0]
        else:
            # 第一个点固定为首帧（时间 0），其余均匀分布到 85% 时长附近，避开片尾黑屏
            fractions = [(i * 0.85) / (count - 1) for i in range(count)]

        frames = []
        for idx, frac in enumerate(fractions):
            t = max(0.0, duration * frac) if duration > 0 else 0.0
            if idx == 0:
                frame = first
            else:
                f_index = int(round(frame_count * frac)) if frame_count > 0 else None
                frame = _read_at(cap, t, f_index, fallback_frame=first)

            portrait = _resize_max_width(_center_crop(frame, 3, 4), 1080)
            landscape = _resize_max_width(_center_crop(frame, 4, 3), 1280)
            portrait_file = out_path / f"{prefix}_{idx}_portrait.jpg"
            landscape_file = out_path / f"{prefix}_{idx}_landscape.jpg"
            portrait_file.write_bytes(_encode(portrait, 88))
            landscape_file.write_bytes(_encode(landscape, 88))

            item: dict = {
                "index": idx,
                "time": round(t, 3),
                "portraitPath": str(portrait_file),
                "landscapePath": str(landscape_file),
            }
            if thumbnails:
                item["thumbnail"] = _thumbnail_data_url(frame)
            frames.append(item)

        # 有些容器 duration 为 0，回退用实际帧数/时长最小可见信息
        if duration <= 0 and fps > 0 and frame_count > 0:
            duration = frame_count / fps

        return {
            "duration": round(duration, 3),
            "fps": round(fps, 3),
            "width": int(width),
            "height": int(height),
            "frames": frames,
        }
    finally:
        cap.release()


def main() -> int:
    raw = sys.stdin.read()
    try:
        req = json.loads(raw) if raw.strip() else {}
        if not isinstance(req, dict):
            raise ValueError("请求必须是 JSON 对象")
        result = analyze(
            video=str(req.get("video") or ""),
            out_dir=str(req.get("outDir") or ""),
            prefix=str(req.get("prefix") or "frame"),
            count=int(req.get("count") or 6),
            thumbnails=bool(req.get("thumbnails", True)),
        )
        print(json.dumps({"ok": True, **result}, ensure_ascii=False))
        return 0
    except Exception as exc:  # noqa: BLE001
        print(json.dumps({"ok": False, "error": f"{type(exc).__name__}: {exc}"}, ensure_ascii=False))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
