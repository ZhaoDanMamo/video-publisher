"""发布进度平滑上报与上游日志阶段映射。

上游 social-auto-upload 的一次发布包含浏览器启动、打开页面、上传视频、填写信息、
设置声明/封面、提交、等待平台接收等多个阶段；若只在开头和结尾上报，界面进度条会
长时间停住然后大段跳动。本模块提供：
- ProgressTracker：后台每 0.25 秒小步推进（受当前阶段上限约束），阶段事件到来时单调抬升；
- install_log_progress：挂到 loguru sink，把上游日志里的关键节点映射为阶段进度。
"""
from __future__ import annotations

import asyncio
import time
from typing import Any, Callable

# (关键字, 阶段起始百分比, 界面提示, 阶段上限百分比)；按顺序匹配第一条
_RULES: list[tuple[tuple[str, ...], float, str, float]] = [
    (("启动浏览器", "准备启动浏览器"), 8.0, "正在启动浏览器…", 14.0),
    (("检查 cookie", "检查cookie", "上传前检查", "cookie"), 14.0, "正在检查登录态与发布参数…", 22.0),
    (("打开", "进入", "登录页", "发布页", "上传主页", "进入 version"), 22.0, "正在打开平台发布页…", 30.0),
    (("验证码", "二次验证"), 30.0, "正在处理平台验证…", 36.0),
    (("开始搬运视频", "开始上传视频", "搬运视频", "开始上传"), 34.0, "开始上传视频…", 46.0),
    (("正在努力上传视频", "视频上传中", "正在上传视频", "正在上传", "上传视频"), 40.0, "视频上传中…", 54.0),
    (("视频已经传完", "上传完成", "上传完毕", "视频上传完毕"), 56.0, "视频上传完成", 60.0),
    (("填写标题", "填标题", "标题、描述", "填写描述", "话题"), 60.0, "正在填写标题与简介…", 65.0),
    (("声明", "标注", "原创"), 66.0, "正在设置作品类型与声明…", 69.0),
    (("合集", "归集"), 70.0, "正在设置合集…", 73.0),
    (("封面", "thumbnail"), 74.0, "正在设置封面…", 77.0),
    (("定时", "发布时间"), 78.0, "正在设置定时发布时间…", 82.0),
    (("冲刺发布", "正在发布", "视频正在发布", "已点击发布", "点击发布"), 84.0, "正在提交发布…", 91.0),
    (("发布成功", "发表成功", "发布完成", "草稿保存成功", "成功层", "再发一条视频"), 92.0, "平台已接收，正在确认发布状态…", 96.0),
]


class ProgressTracker:
    def __init__(
        self,
        emit_progress: Callable[[int, str | None], None],
        start_value: float = 6.0,
        initial_message: str = "准备发布…",
    ):
        self._emit = emit_progress
        self._value = float(start_value)
        self._ceiling = max(self._value + 2.0, 10.0)
        self._message = initial_message
        self._last_emitted = -1
        self._task: asyncio.Task | None = None
        self._stopped = False

    def start(self) -> None:
        self._emit_value(force=True)
        self._task = asyncio.create_task(self._tick())

    def stop(self) -> None:
        self._stopped = True
        if self._task is not None and not self._task.done():
            self._task.cancel()

    async def _tick(self) -> None:
        try:
            while not self._stopped:
                await asyncio.sleep(0.25)
                if self._value < self._ceiling:
                    remaining = self._ceiling - self._value
                    step = max(0.5, remaining * 0.07)
                    self._value = min(self._ceiling, self._value + step)
                    self._emit_value()
        except asyncio.CancelledError:
            return

    def _emit_value(self, force: bool = False) -> None:
        value = max(0, min(99, int(round(self._value))))
        if not force and value == self._last_emitted:
            return
        self._last_emitted = value
        self._emit(value, self._message)

    def stage(self, percent: float, message: str | None = None, ceiling: float | None = None) -> None:
        value = max(self._value, min(99.0, float(percent)))
        self._value = value
        if ceiling is not None:
            self._ceiling = max(value, min(99.0, float(ceiling)))
        if message:
            self._message = message
        self._emit_value(force=True)

    def on_log_message(self, text: str) -> None:
        msg = (text or "").strip()
        if not msg:
            return
        # 某些日志消息很长（带参数/异常），直接按关键字匹配即可
        for keywords, percent, message, ceiling in _RULES:
            if any(word in msg for word in keywords):
                if percent > self._value or message != self._message:
                    self.stage(percent, message, ceiling)
                break

    def finish(self, success: bool = True, message: str | None = None) -> None:
        self.stop()
        if success:
            self._value = 100.0
            self._ceiling = 100.0
            self._message = message or "发布流程完成"
            self._emit(100, self._message)
        else:
            self._emit_value(force=True)


def install_log_progress(platform: str, tracker: ProgressTracker) -> Any:
    """把上游 loguru 日志映射为进度阶段（需在 utils.log 导入之后调用）。"""
    from loguru import logger

    def _sink(message: Any) -> None:
        try:
            record = getattr(message, "record", None)
            text = record["message"] if record is not None else str(message)
            tracker.on_log_message(text)
        except Exception:  # noqa: BLE001
            pass

    try:
        return logger.add(
            _sink,
            level="INFO",
            filter=lambda record: record.get("extra", {}).get("business_name") == platform,
        )
    except Exception:  # noqa: BLE001
        return None


__all__ = ["ProgressTracker", "install_log_progress"]
