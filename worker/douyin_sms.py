"""抖音短信二次验证钩子：把上游“读取验证码文件”替换为可实时上报/消费的实现。

上游 DouYinVideo.upload 的发布循环在检测到短信验证码弹窗时，会反复调用
`_read_verify_code(BASE_DIR/verify_code.txt)`：
- 有验证码 → 填入并点击验证；
- 没有 → 继续循环等待。

这里把 `_read_verify_code` 包装为：
1. 优先读取应用数据目录下的 `verify_code.txt`（由桌面端弹窗通过 Rust 命令写入），
   读取后立即删除，避免重复使用；
2. 其次兼容用户手动写入上游目录 `verify_code.txt` 的方式（回退到原实现）；
3. 若暂时没有验证码，则向 worker 协议输出一次 `sms_required` 事件，桌面端据此弹窗；
4. 拿到验证码后输出 `sms_submitted` 事件，并重置上报状态（验证码错误时会再次要求输入）。
"""
from __future__ import annotations

from pathlib import Path
from typing import Any, Callable


def install_douyin_sms_hook(data_dir: Path, emit: Callable[[dict[str, Any]], None]) -> None:
    import uploader.douyin_uploader.main as dy_main  # type: ignore

    original_read = dy_main._read_verify_code
    source_file = Path(data_dir) / "verify_code.txt"
    state = {"announced": False}

    async def patched_read(code_file: str) -> str:
        code = ""
        if source_file.is_file():
            try:
                code = source_file.read_text(encoding="utf-8").strip()
            except OSError:
                code = ""
            try:
                source_file.unlink()
            except OSError:
                pass
        if not code:
            code = (await original_read(code_file) or "").strip()
        if code:
            state["announced"] = False
            emit({
                "event": "sms_submitted",
                "message": "已收到短信验证码，正在提交给平台验证…",
            })
            return code
        if not state["announced"]:
            state["announced"] = True
            emit({
                "event": "sms_required",
                "input": "sms_code",
                "message": "抖音要求短信验证：请输入手机收到的验证码",
            })
        return ""

    dy_main._read_verify_code = patched_read


__all__ = ["install_douyin_sms_hook"]
