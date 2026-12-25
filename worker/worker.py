#!/usr/bin/env python3
"""Video Publisher 自动化 worker。

无界面、无网络监听。一次调用处理一个操作，通过 stdout 输出 JSON Lines 事件。
真实模式复用 social-auto-upload 主线的四平台上传实现（patchright）。
演练模式（--fake / VIDEO_PUBLISHER_FAKE=1）不访问任何平台，用于验证链路。
"""
from __future__ import annotations

import argparse
import asyncio
import base64
import json
import os
import sys
import time
import traceback
from datetime import datetime
from pathlib import Path
from typing import Any, Callable

# ---------------------------------------------------------------------------
# 协议输出：拿到真实 stdout 的副本，然后把 fd 1 重定向到 stderr，
# 这样上游库里的 print / 日志不会污染 JSON Lines 协议。
# ---------------------------------------------------------------------------
_PROTO_FD = os.dup(1)
_PROTO_OUT = os.fdopen(_PROTO_FD, "w", encoding="utf-8", buffering=1, newline="\n")
# Windows GUI 进程无控制台时，子进程的 stderr 可能是 None/无效句柄；先兜底到 devnull，
# 避免 os.dup2(2, 1) 抛 OSError 或上游日志打印失败。
if sys.stderr is None:
    try:
        sys.stderr = open(os.devnull, "w", encoding="utf-8", buffering=1)
    except OSError:
        sys.stderr = None
if sys.stderr is not None:
    try:
        os.dup2(sys.stderr.fileno(), 2)
    except OSError:
        pass
try:
    os.dup2(2, 1)
except OSError:
    devnull_fd = os.open(os.devnull, os.O_WRONLY)
    try:
        os.dup2(devnull_fd, 1)
    finally:
        os.close(devnull_fd)
if sys.stderr is None:
    sys.stderr = open(os.devnull, "w", encoding="utf-8", buffering=1)
# 同步替换 Python 层的 sys.stdout，确保 print() 走 stderr。
sys.stdout = sys.stderr

WORKER_DIR = Path(__file__).resolve().parent
DEFAULT_UPSTREAM_DIR = WORKER_DIR / "upstream" / "social-auto-upload"
UPSTREAM_DIR = Path(os.environ.get("VIDEO_PUBLISHER_UPSTREAM_DIR", str(DEFAULT_UPSTREAM_DIR))).resolve()
DATA_DIR = Path(os.environ.get("VIDEO_PUBLISHER_DATA_DIR", str(UPSTREAM_DIR / ".data"))).resolve()
DATA_DIR.mkdir(parents=True, exist_ok=True)
(DATA_DIR / "cookies").mkdir(parents=True, exist_ok=True)

PLATFORM_LABELS = {
    "douyin": "抖音",
    "kuaishou": "快手",
    "tencent": "视频号",
    "weibo": "微博",
}


def emit(event: dict[str, Any]) -> None:
    _PROTO_OUT.write(json.dumps(event, ensure_ascii=False) + "\n")
    _PROTO_OUT.flush()


def emit_status(message: str) -> None:
    emit({"event": "status", "message": message})


def emit_progress(progress: int, message: str | None = None) -> None:
    payload: dict[str, Any] = {"event": "progress", "progress": max(0, min(100, int(progress)))}
    if message:
        payload["message"] = message
    emit(payload)


def emit_result(
    ok: bool,
    message: str,
    data: dict[str, Any] | None = None,
    code: str | None = None,
) -> None:
    payload: dict[str, Any] = {"event": "result", "ok": bool(ok), "message": message}
    if data is not None:
        payload["data"] = data
    if code:
        payload["code"] = code
    emit(payload)


async def _heartbeat_loop() -> None:
    """独立于浏览器操作的轻量心跳，Rust 侧据此发现页面/浏览器卡死。"""
    try:
        while True:
            await asyncio.sleep(5)
            emit({"event": "heartbeat", "ts": time.time()})
    except asyncio.CancelledError:
        return


def classify_error(exc: BaseException) -> str:
    name = type(exc).__name__
    text = str(exc).lower()
    if name == "LoginRequiredError" or "登录态已失效" in text or "重新扫码" in text or "login" in text and "cookie" in text:
        return "LOGIN_REQUIRED"
    if "timeout" in name.lower() or "超时" in text:
        return "TIMEOUT"
    if "验证码" in text or "短信" in text:
        return "SMS_REQUIRED"
    if "风控" in text or "captcha" in text or "risk" in text:
        return "RISK_CONTROL"
    if isinstance(exc, (FileNotFoundError, PermissionError, IsADirectoryError)) or "文件不存在" in text:
        return "FILE_ERROR"
    if "net::err" in text or "econn" in text or "network" in text or "网络" in text:
        return "NETWORK"
    if "未找到" in text or "找不到" in text or "选择器" in text or "页面结构" in text or "页面改版" in text:
        return "PLATFORM_UI"
    return "WORKER_ERROR"


def now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def account_cookie_file(platform: str, account_name: str) -> Path:
    # 与 Rust 侧 sanitize_account_name（仅 ASCII 字母数字/-/_/.）保持完全一致，
    # 避免非 ASCII 账号名在两端得到不同文件名。
    safe_name = "".join(
        ch if (ch.isascii() and ch.isalnum()) or ch in ("-", "_", ".") else "_"
        for ch in account_name
    )
    return DATA_DIR / "cookies" / f"{platform}_{safe_name}.json"


_COOKIE_DOMAINS = {
    "douyin": ("douyin.com",),
    "kuaishou": ("kuaishou.com",),
    "tencent": ("weixin.qq.com", "qq.com"),
    "weibo": ("weibo.com", "weibo.cn"),
}

_LOGIN_PROBE_URLS = {
    "douyin": "https://creator.douyin.com/creator-micro/content/upload",
    "kuaishou": "https://cp.kuaishou.com/article/publish/video",
    "tencent": "https://channels.weixin.qq.com/platform/post/create",
    "weibo": "https://weibo.com/",
}


def _cookie_file_has_live_session(platform: str, cookie_file: Path) -> bool:
    """本地快速判断 Cookie 文件是否仍含未过期的平台域登录 Cookie。

    用于替代发布前再启动一次浏览器做 cookie_auth 预检（抖音/快手/视频号各可省去一次
    Chromium 启动与 2.5–8 秒页面等待）。若服务端已失效，上传失败路径会再调用
    _confirm_login_invalid 做一次轻量页面判定并把错误归类为 LOGIN_REQUIRED。
    """
    try:
        if not cookie_file.is_file():
            return False
        data = json.loads(cookie_file.read_text(encoding="utf-8"))
    except (OSError, ValueError):
        return False
    cookies = data.get("cookies") if isinstance(data, dict) else data
    if not isinstance(cookies, list):
        return False
    domains = _COOKIE_DOMAINS.get(platform, ())
    now = time.time()
    for cookie in cookies:
        if not isinstance(cookie, dict):
            continue
        name = str(cookie.get("name") or "").strip()
        value = str(cookie.get("value") or "").strip()
        if not name or not value:
            continue
        domain = str(cookie.get("domain") or "").lower()
        if domains and not any(part in domain for part in domains):
            continue
        expires = cookie.get("expires")
        if isinstance(expires, (int, float)) and expires > 0 and expires < now:
            continue
        return True
    return False


def _login_required_message(platform: str) -> str:
    label = PLATFORM_LABELS.get(platform, platform)
    return f"{label}登录态已失效，请先在账号矩阵重新扫码登录"


def _make_local_cookie_auth(platform: str) -> Callable[[Any], Any]:
    """返回异步本地 cookie_auth：替换上游 validate_base_args 内的浏览器预检（仅发布进程内使用）。"""

    async def _auth(account_file: Any) -> bool:
        return _cookie_file_has_live_session(platform, Path(str(account_file)))

    return _auth


async def _confirm_login_invalid(platform: str, cookie_file: Path, headless: bool) -> bool:
    """上传失败后确认是否登录态失效：只启动一次轻量页面并复用 publish_status 的登录页判定。"""
    url = _LOGIN_PROBE_URLS.get(platform)
    if not url or not cookie_file.is_file():
        return False
    try:
        from publish_status import _page_requires_login
    except Exception:  # noqa: BLE001
        return False
    try:
        import patchright.async_api as pw_api  # type: ignore

        async with pw_api.async_playwright() as pw:
            browser = await pw.chromium.launch(
                headless=headless, channel="chromium", args=["--no-sandbox"]
            )
            try:
                context = await browser.new_context(storage_state=str(cookie_file))
                page = await context.new_page()
                await page.goto(url, wait_until="domcontentloaded", timeout=30000)
                await page.wait_for_timeout(1200)
                return await _page_requires_login(page, platform, page.url or "")
            finally:
                try:
                    await browser.close()
                except Exception:  # noqa: BLE001
                    pass
    except Exception:  # noqa: BLE001
        return False


def upstream_commit() -> str:
    for candidate in (WORKER_DIR / "upstream" / "UPSTREAM_COMMIT", UPSTREAM_DIR / ".upstream_commit"):
        try:
            value = candidate.read_text(encoding="utf-8").strip()
            if value:
                return value
        except OSError:
            pass
    try:
        import subprocess

        return subprocess.check_output(
            ["git", "-C", str(UPSTREAM_DIR), "rev-parse", "HEAD"], text=True, stderr=subprocess.DEVNULL
        ).strip()
    except Exception:
        return "unknown"


def _bundled_chromium_executable() -> str | None:
    """定位随应用打包的 Chromium，避免上游在 Windows 上回退到系统 Chrome。"""
    base = os.environ.get("PLAYWRIGHT_BROWSERS_PATH")
    if not base:
        return None
    root = Path(base)
    if not root.is_dir():
        return None
    patterns = (
        "chromium-*/chrome-win64/chrome.exe",
        "chromium-*/chrome-win/chrome.exe",
        "chromium-*/chrome-linux*/chrome",
        "chromium-*/chrome-mac*/Google Chrome for Testing.app/Contents/MacOS/Google Chrome for Testing",
        "chromium-*/chrome-mac*/Chromium.app/Contents/MacOS/Chromium",
    )
    for pattern in patterns:
        for candidate in sorted(root.glob(pattern)):
            if candidate.is_file():
                return str(candidate)
    return None


def ensure_upstream_on_path() -> None:
    if str(UPSTREAM_DIR) not in sys.path:
        sys.path.insert(0, str(UPSTREAM_DIR))
    os.environ.setdefault("VIDEO_PUBLISHER_DATA_DIR", str(DATA_DIR))
    # 上游 conf.py 从环境变量读取 BASE_DIR；在 import 之前设置。
    os.environ["VIDEO_PUBLISHER_DATA_DIR"] = str(DATA_DIR)
    # 上游多个 __init__.py / utils/log.py 在 import 时会直接向 BASE_DIR 下创建
    # logs、cookies 子目录（父目录不存在会抛 FileNotFoundError）。干净克隆/首次运行时
    # 这些被 .gitignore 忽略的目录并不存在，必须在导入上游模块前先建好。
    for rel in (
        "logs",
        "cookies",
        "cookies/douyin_uploader",
        "cookies/ks_uploader",
        "cookies/tencent_uploader",
        "cookies/weibo_uploader",
    ):
        try:
            (UPSTREAM_DIR / rel).mkdir(parents=True, exist_ok=True)
        except OSError:
            pass
    # 视频号/抖音等上游默认使用 channel="chrome"/"chromium"；统一指向随应用
    # 打包的 Chromium，保持“只使用内置浏览器”，同时供 browser_profiles 覆盖 launch 参数。
    bundled = _bundled_chromium_executable()
    if bundled:
        os.environ["VIDEO_PUBLISHER_BUNDLED_CHROMIUM"] = bundled
    try:
        import conf  # type: ignore

        if bundled and not getattr(conf, "LOCAL_CHROME_PATH", ""):
            conf.LOCAL_CHROME_PATH = bundled
    except Exception:  # noqa: BLE001
        pass


def _patch_douyin_cookie_auth() -> None:
    """替换抖音上游 cookie_auth：
    - 上游用 get_by_text(...).count() 判登录，已登录页残留隐藏登录弹层时会误判失效；
    - 统一使用内置 Chromium，并输出失败时的 URL/原因到任务日志，便于排查。
    """
    import uploader.douyin_uploader.main as dy_main  # type: ignore

    if getattr(dy_main, "_vp_cookie_auth_patched", False):
        return

    async def _has_visible_login_prompt(page: Any) -> bool:
        try:
            hit = await page.evaluate(
                """(sels) => {
                    for (const s of sels) {
                        for (const el of document.querySelectorAll(s)) {
                            const r = el.getBoundingClientRect();
                            if (r.width > 0 && r.height > 0) {
                                const cs = getComputedStyle(el);
                                if (cs.display !== 'none' && cs.visibility !== 'hidden' && parseFloat(cs.opacity || '1') > 0.05) return true;
                            }
                        }
                    }
                    return false;
                }""",
                ["#douyin_login_comp_scan_title", "#douyin_login_comp_mobile_title"],
            )
            if hit:
                return True
        except Exception:  # noqa: BLE001
            pass
        for text in ("扫码登录", "手机号登录", "二维码失效"):
            loc = page.get_by_text(text, exact=True)
            try:
                n = await loc.count()
            except Exception:  # noqa: BLE001
                n = 0
            for i in range(min(n, 8)):
                try:
                    if await loc.nth(i).is_visible():
                        return True
                except Exception:  # noqa: BLE001
                    continue
        return False

    async def robust_cookie_auth(account_file: str) -> bool:
        if not os.path.exists(account_file):
            return False
        use_headless = os.environ.get("DOUYIN_COOKIE_AUTH_HEADLESS", "true").lower() in (
            "1",
            "true",
            "yes",
        )
        launch_kwargs: dict[str, Any] = {
            "headless": use_headless,
            "args": ["--no-sandbox", "--disable-blink-features=AutomationControlled"],
        }
        local_chrome = getattr(dy_main, "LOCAL_CHROME_PATH", "") or os.environ.get(
            "VIDEO_PUBLISHER_BUNDLED_CHROMIUM", ""
        )
        if local_chrome:
            launch_kwargs["executable_path"] = local_chrome
        else:
            launch_kwargs["channel"] = "chromium"

        last_url = ""
        last_error = ""
        for _attempt in range(3):
            async with dy_main.async_playwright() as playwright:
                browser = await playwright.chromium.launch(**launch_kwargs)
                try:
                    context = await browser.new_context(storage_state=account_file)
                    context = await dy_main.set_init_script(context)
                    page = await context.new_page()
                    await page.goto(
                        "https://creator.douyin.com/creator-micro/content/upload",
                        wait_until="domcontentloaded",
                        timeout=90000,
                    )
                    await page.wait_for_timeout(2500)
                    last_url = page.url or ""
                    if "creator.douyin.com/creator-micro" in last_url and not await _has_visible_login_prompt(page):
                        return True
                except Exception as exc:  # noqa: BLE001
                    last_error = f"{type(exc).__name__}: {exc}"
                finally:
                    try:
                        await browser.close()
                    except Exception:  # noqa: BLE001
                        pass
            await asyncio.sleep(0.8)
        print(f"[douyin-auth] cookie check failed url={last_url!r} error={last_error!r}", file=sys.stderr)
        return False

    dy_main.cookie_auth = robust_cookie_auth
    dy_main._vp_cookie_auth_patched = True  # type: ignore[attr-defined]


# ---------------------------------------------------------------------------
# 演练模式（fake）
# ---------------------------------------------------------------------------
def _fake_qr_png(platform: str, account_name: str) -> bytes:
    """生成一张可展示的占位二维码 PNG（仅用于演练模式）。"""
    try:
        import segno  # type: ignore

        qr = segno.make(f"videopublisher://fake-login/{platform}/{account_name}", error="m")
        out = DATA_DIR / "qrcodes"
        out.mkdir(parents=True, exist_ok=True)
        path = out / f"fake_{platform}_{int(time.time())}.png"
        qr.save(str(path), scale=6, border=2)
        return path.read_bytes()
    except Exception:
        # 极端兜底：生成 1x1 像素 PNG。
        return base64.b64decode(
            "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO5lH1sAAAAASUVORK5CYII="
        )


async def _fake_login(req: dict[str, Any]) -> None:
    platform = req["platform"]
    account_name = req["accountName"]
    label = PLATFORM_LABELS.get(platform, platform)
    emit_status(f"[演练模式] 正在打开{label}登录页…")
    await asyncio.sleep(0.35)
    png = _fake_qr_png(platform, account_name)
    emit({
        "event": "qr",
        "pngBase64": base64.b64encode(png).decode("ascii"),
        "message": f"[演练模式] 请使用{label}扫描二维码（不会真正登录）",
    })
    for i, msg in enumerate(("等待扫码…", "已扫码，等待确认…", "登录成功（演练）")):
        await asyncio.sleep(0.7)
        emit_status(msg)
        emit_progress(30 + i * 30, msg)
    cookie_file = account_cookie_file(platform, account_name)
    cookie_file.write_text(
        json.dumps(
            {
                "fake": True,
                "platform": platform,
                "account": account_name,
                "createdAt": now_iso(),
            },
            ensure_ascii=False,
            indent=2,
        ),
        encoding="utf-8",
    )
    os.chmod(cookie_file, 0o600)
    emit_result(True, f"{label} 登录成功（演练模式）", {"accountFile": str(cookie_file), "fake": True, "platform": platform})


async def _fake_check(req: dict[str, Any]) -> None:
    platform = req["platform"]
    account_name = req["accountName"]
    cookie_file = account_cookie_file(platform, account_name)
    if cookie_file.is_file():
        emit_result(True, "登录态有效（演练模式）", {"valid": True, "fake": True})
    else:
        emit_result(False, "Cookie 不存在或已失效，请重新扫码登录", {"valid": False, "fake": True})


async def _fake_publish(req: dict[str, Any]) -> None:
    platform = req["platform"]
    account_name = req["accountName"]
    title = req.get("title") or ""
    cookie_file = account_cookie_file(platform, account_name)
    if not cookie_file.is_file():
        emit_result(False, "账号未登录：请先在账号管理完成扫码登录")
        return
    steps = [
        (12, "应用作品类型与声明（演练）"),
        (30, "启动浏览器（演练）"),
        (55, "上传视频文件（演练）"),
        (78, "填写标题、简介与话题（演练）"),
        (92, "校验发布参数（演练）"),
    ]
    for progress, message in steps:
        await asyncio.sleep(0.35)
        emit_progress(progress, message)
    await asyncio.sleep(0.35)
    declaration = {
        key: req.get(key)
        for key in (
            "contentDeclaration",
            "videoType",
            "isOriginal",
            "originalCategory",
            "repostSource",
            "shootDate",
            "shootRegion",
            "extraStatement",
        )
        if req.get(key) not in (None, "")
    }
    emit_result(
        True,
        "发布成功（演练模式，未提交到真实平台）",
        {
            "fake": True,
            "platform": platform,
            "account": account_name,
            "title": title,
            "declaration": declaration,
            "submittedAt": now_iso(),
        },
    )


# ---------------------------------------------------------------------------
# 真实模式：social-auto-upload 主线
# ---------------------------------------------------------------------------
def _upstream_setup(platform: str):
    ensure_upstream_on_path()
    if platform == "douyin":
        from uploader.douyin_uploader.main import douyin_setup as setup

        _patch_douyin_cookie_auth()
        return setup
    if platform == "kuaishou":
        from uploader.ks_uploader.main import ks_setup as setup

        return setup
    if platform == "tencent":
        from uploader.tencent_uploader.main import tencent_setup as setup

        return setup
    if platform == "weibo":
        from uploader.weibo_uploader.main import weibo_setup as setup

        return setup
    raise ValueError(f"Unsupported platform: {platform}")


def _apply_browser_profile(
    platform: str,
    account_name: str,
    account_id: str | None,
    seed_state: Path | None = None,
) -> None:
    """给当前账号启用持久化 Chromium 档案（必须在导入任何上游 uploader 之前调用）。"""
    from browser_profiles import apply_persistent_profile, profile_dir_for

    profile_dir = profile_dir_for(DATA_DIR, platform, account_name, account_id)
    apply_persistent_profile(profile_dir, seed_state=seed_state)
    print(f"[browser-profile] {platform} -> {profile_dir}", file=sys.stderr)


async def _real_login(req: dict[str, Any]) -> None:
    platform = req["platform"]
    account_name = req["accountName"]
    headless = bool(req.get("headless", True))
    label = PLATFORM_LABELS.get(platform, platform)
    cookie_file = account_cookie_file(platform, account_name)
    ensure_upstream_on_path()
    # 扫码登录也使用该账号的持久化档案：登录完成后浏览器指纹与 Cookie 一并沉淀到档案里
    _apply_browser_profile(platform, account_name, req.get("accountId"), seed_state=None)
    setup = _upstream_setup(platform)

    def on_qr(payload: Any) -> None:
        if not isinstance(payload, dict):
            return
        b64: str | None = None
        data_url = payload.get("image_data_url") or payload.get("imageDataUrl") or ""
        if isinstance(data_url, str) and data_url.startswith("data:image") and "," in data_url:
            b64 = data_url.split(",", 1)[1]
        if not b64:
            image_path = payload.get("image_path") or payload.get("imagePath") or payload.get("path")
            if image_path and Path(str(image_path)).is_file():
                try:
                    b64 = base64.b64encode(Path(str(image_path)).read_bytes()).decode("ascii")
                except OSError:
                    b64 = None
        if b64:
            emit({
                "event": "qr",
                "pngBase64": b64,
                "message": f"请使用{label} App 扫描二维码登录",
            })

    emit_status(f"正在打开{label}登录页，请稍候…")
    result = await setup(
        str(cookie_file),
        handle=True,
        return_detail=True,
        qrcode_callback=on_qr,
        headless=headless,
    )
    if isinstance(result, dict):
        ok = bool(result.get("success"))
        message = str(result.get("message") or result.get("status") or ("登录成功" if ok else "登录失败"))
        data = {
            "accountFile": str(result.get("account_file") or cookie_file),
            "status": result.get("status"),
            "fake": False,
            "platform": platform,
        }
    else:
        ok = bool(result)
        message = "登录成功" if ok else "登录未完成或已超时"
        data = {"accountFile": str(cookie_file), "fake": False, "platform": platform}
    emit_result(ok, message, data)


async def _real_check(req: dict[str, Any]) -> None:
    platform = req["platform"]
    account_name = req["accountName"]
    cookie_file = account_cookie_file(platform, account_name)
    if not cookie_file.is_file():
        emit_result(False, "Cookie 不存在，请先扫码登录", {"valid": False})
        return
    ensure_upstream_on_path()
    _apply_browser_profile(platform, account_name, req.get("accountId"), seed_state=cookie_file)
    setup = _upstream_setup(platform)
    emit_status("正在校验登录态…")
    valid = await setup(str(cookie_file), handle=False)
    emit_result(bool(valid), "登录态有效" if valid else "登录态已失效，请重新登录", {"valid": bool(valid)})


def _parse_schedule(value: Any) -> datetime | int:
    if not value:
        return 0
    if isinstance(value, datetime):
        return value
    text = str(value).strip()
    if not text:
        return 0
    for fmt in ("%Y-%m-%d %H:%M", "%Y-%m-%d %H:%M:%S"):
        try:
            return datetime.strptime(text, fmt)
        except ValueError:
            continue
    raise ValueError(f"定时时间格式无效：{value}（应为 YYYY-MM-DD HH:MM）")


def _patch_account_resolver(platform: str) -> None:
    """让上游 `sau_commands.<platform>` 从应用数据目录读取 Cookie 文件，
    而不是默认的 `upstream/cookies/`（BASE_DIR 需要保留为上游根目录以加载 stealth.min.js 等静态资源）。
    """
    import sau_commands.arguments as args_mod

    def resolver(p: str, account_name: str) -> Path:
        path = account_cookie_file(p, account_name)
        path.parent.mkdir(parents=True, exist_ok=True)
        return path

    args_mod.resolve_account_file = resolver  # type: ignore[assignment]
    module = sys.modules.get(f"sau_commands.{platform}")
    if module is not None:
        module.resolve_account_file = resolver  # type: ignore[attr-defined]
    else:
        raise RuntimeError(f"sau_commands.{platform} not imported")


async def _real_publish(req: dict[str, Any]) -> None:
    platform = req["platform"]
    account_name = req["accountName"]
    headless = bool(req.get("headless", True))
    label = PLATFORM_LABELS.get(platform, platform)
    cookie_file = account_cookie_file(platform, account_name)
    video_path = Path(str(req.get("videoPath") or ""))
    if not video_path.is_file():
        emit_result(False, f"视频文件不存在：{video_path}")
        return
    if not cookie_file.is_file():
        emit_result(False, "账号未登录：请先在账号管理完成扫码登录")
        return
    from publish_status import LoginRequiredError

    if not _cookie_file_has_live_session(platform, cookie_file):
        raise LoginRequiredError(_login_required_message(platform))

    ensure_upstream_on_path()
    # 发布使用账号持久化浏览器档案（Cookie 文件作为缺失登录态的种子）。
    _apply_browser_profile(platform, account_name, req.get("accountId"), seed_state=cookie_file)
    title = str(req.get("title") or "")
    description = str(req.get("desc") or "")
    tags = [str(t) for t in (req.get("tags") or []) if str(t).strip()]
    schedule = _parse_schedule(req.get("schedule"))
    caption = description.strip()
    if tags:
        tag_text = " ".join("#" + t.strip().lstrip("#") for t in tags if t.strip())
        caption = f"{caption} {tag_text}".strip()

    def _opt_path(key: str) -> Path | None:
        value = req.get(key)
        return Path(str(value)) if value else None

    # 作品类型 / 声明字段（Rust 端 normalize_declaration 已校验并填充默认值）
    content_decl = str(req.get("contentDeclaration") or "").strip()
    video_type = str(req.get("videoType") or "原创").strip()
    is_original = bool(req.get("isOriginal", False))
    original_category = str(req.get("originalCategory") or "").strip() or None
    repost_source = str(req.get("repostSource") or "").strip()
    shoot_date = str(req.get("shootDate") or "").strip()
    shoot_region = [str(x).strip() for x in (req.get("shootRegion") or []) if str(x).strip()]
    extra_statement = str(req.get("extraStatement") or "").strip()
    decl_summary = content_decl or "(默认)"
    if platform == "weibo":
        decl_summary = f"{video_type} / {decl_summary}" + (f" / {extra_statement}" if extra_statement else "")
    elif platform == "tencent" and is_original:
        decl_summary += f" / 原创声明({original_category or '未指定类型'})"
    emit_status(f"作品类型与声明：{decl_summary}")

    from progress import ProgressTracker, install_log_progress
    from publish_status import arm as arm_status_capture
    from publish_status import begin_capture, draft_info, finish_capture

    is_draft = platform == "tencent" and bool(req.get("draft", False))
    original_skipped = False
    tracker = ProgressTracker(emit_progress, start_value=6.0, initial_message="准备发布…")
    tracker.start()
    begin_capture(platform, title, caption)
    tracker.stage(10, "正在启动浏览器…", ceiling=16)

    if platform == "douyin":
        from declaration_patches import allow_empty_title_on
        from douyin_sms import install_douyin_sms_hook
        from sau_commands.douyin import DouyinVideoUploadRequest, upload_video
        from uploader.douyin_uploader.main import (
            DOUYIN_PUBLISH_STRATEGY_IMMEDIATE,
            DOUYIN_PUBLISH_STRATEGY_SCHEDULED,
            DouYinVideo,
        )

        _patch_douyin_cookie_auth()
        # 发布流程内把上游 cookie_auth 换成本地快速校验：validate_base_args 不再二次启动浏览器。
        import uploader.douyin_uploader.main as douyin_main

        douyin_main.cookie_auth = _make_local_cookie_auth("douyin")  # type: ignore[assignment]
        allow_empty_title_on(DouYinVideo)
        install_log_progress("douyin", tracker)
        # 跳过上游 upload_video 内部的 douyin_setup 浏览器预检：发布前已用本地 Cookie 快速校验，
        # 真正上传流程自身会打开上传页；若失败再由下方 except 做一次轻量登录态判定。
        import sau_commands.douyin as douyin_cmd

        async def _fast_douyin_setup(
            account_file: Any,
            handle: bool = False,
            return_detail: bool = False,
            **_kwargs: Any,
        ) -> Any:
            ok = _cookie_file_has_live_session("douyin", Path(str(account_file)))
            if return_detail:
                return {
                    "success": ok,
                    "status": "cookie_valid" if ok else "cookie_invalid",
                    "message": "cookie有效" if ok else "cookie文件不存在或已失效",
                    "account_file": str(account_file),
                }
            return ok

        douyin_cmd.douyin_setup = _fast_douyin_setup  # type: ignore[assignment]
        # 清理上次残留的验证码，避免误用；运行期间由桌面端弹窗写入 DATA_DIR/verify_code.txt。
        for stale in (DATA_DIR / "verify_code.txt", UPSTREAM_DIR / "verify_code.txt"):
            try:
                stale.unlink()
            except OSError:
                pass
        install_douyin_sms_hook(DATA_DIR, emit)
        _patch_account_resolver("douyin")
        strategy = DOUYIN_PUBLISH_STRATEGY_SCHEDULED if schedule else DOUYIN_PUBLISH_STRATEGY_IMMEDIATE
        request = DouyinVideoUploadRequest(
            account_name=account_name,
            video_file=video_path,
            title=title,
            description=description,
            tags=tags,
            publish_date=schedule,
            thumbnail_file=_opt_path("cover"),
            thumbnail_landscape_file=_opt_path("coverLandscape"),
            thumbnail_portrait_file=_opt_path("coverPortrait"),
            publish_strategy=strategy,
            debug=False,
            headless=headless,
            # 上游在上传流程中若 declaration 为空会强制选「内容由AI生成」，因此必须显式传入用户选择
            declaration=content_decl or "无需添加自主声明",
            collection_name=req.get("collection") or None,
        )
        tracker.stage(26, f"正在打开{label}发布页并准备上传…", ceiling=34)
        arm_status_capture("douyin", title, caption)
        try:
            await upload_video(request)
        except Exception as exc:
            if isinstance(exc, LoginRequiredError):
                raise
            if await _confirm_login_invalid("douyin", cookie_file, headless):
                raise LoginRequiredError(_login_required_message("douyin")) from exc
            raise
        finally:
            for stale in (DATA_DIR / "verify_code.txt", UPSTREAM_DIR / "verify_code.txt"):
                try:
                    stale.unlink()
                except OSError:
                    pass
    elif platform == "kuaishou":
        from declaration_patches import PatchedKSVideo, allow_empty_title_on
        from uploader.ks_uploader.main import (
            KUAISHOU_PUBLISH_STRATEGY_IMMEDIATE,
            KUAISHOU_PUBLISH_STRATEGY_SCHEDULED,
        )

        allow_empty_title_on(PatchedKSVideo)
        import uploader.ks_uploader.main as kuaishou_main

        kuaishou_main.cookie_auth = _make_local_cookie_auth("kuaishou")  # type: ignore[assignment]
        install_log_progress("kuaishou", tracker)
        strategy = KUAISHOU_PUBLISH_STRATEGY_SCHEDULED if schedule else KUAISHOU_PUBLISH_STRATEGY_IMMEDIATE
        app = PatchedKSVideo(
            title=title,
            file_path=str(video_path),
            desc=description,
            tags=tags,
            publish_date=schedule,
            account_file=str(cookie_file),
            thumbnail_path=str(_opt_path("cover") or _opt_path("coverPortrait")) if (_opt_path("cover") or _opt_path("coverPortrait")) else None,
            publish_strategy=strategy,
            debug=False,
            headless=headless,
            collection_name=req.get("collection") or None,
            author_declaration=content_decl or "内容无需添加声明",
        )
        tracker.stage(26, f"正在打开{label}发布页并准备上传…", ceiling=34)
        arm_status_capture("kuaishou", title, caption)
        try:
            await app.main()
        except Exception as exc:
            if isinstance(exc, LoginRequiredError):
                raise
            if await _confirm_login_invalid("kuaishou", cookie_file, headless):
                raise LoginRequiredError(_login_required_message("kuaishou")) from exc
            raise
    elif platform == "tencent":
        from declaration_patches import PatchedTencentVideo, allow_empty_title_on
        from uploader.tencent_uploader.main import (
            TENCENT_PUBLISH_STRATEGY_IMMEDIATE,
            TENCENT_PUBLISH_STRATEGY_SCHEDULED,
        )

        allow_empty_title_on(PatchedTencentVideo)
        import uploader.tencent_uploader.main as tencent_main

        tencent_main.cookie_auth = _make_local_cookie_auth("tencent")  # type: ignore[assignment]
        install_log_progress("tencent", tracker)
        strategy = TENCENT_PUBLISH_STRATEGY_SCHEDULED if schedule else TENCENT_PUBLISH_STRATEGY_IMMEDIATE
        app = PatchedTencentVideo(
            title=title,
            file_path=str(video_path),
            tags=tags,
            publish_date=schedule,
            account_file=str(cookie_file),
            category=None,
            is_draft=is_draft,
            desc=description,
            thumbnail_path=str(_opt_path("cover")) if _opt_path("cover") else None,
            thumbnail_landscape_path=str(_opt_path("coverLandscape")) if _opt_path("coverLandscape") else None,
            thumbnail_portrait_path=str(_opt_path("coverPortrait") or _opt_path("cover"))
            if (_opt_path("coverPortrait") or _opt_path("cover"))
            else None,
            short_title=req.get("shortTitle") or None,
            publish_strategy=strategy,
            debug=False,
            headless=headless,
            collection_name=req.get("collection") or None,
            mark_tag=content_decl or "无需标注",
            is_original=is_original,
            original_category=original_category,
            repost_source=repost_source or None,
            shoot_date=shoot_date or None,
            shoot_region=shoot_region or None,
        )
        tracker.stage(26, f"正在打开{label}发布页并准备上传…", ceiling=34)
        arm_status_capture("tencent", title, caption)
        try:
            await app.main()
        except Exception as exc:
            if isinstance(exc, LoginRequiredError):
                raise
            if await _confirm_login_invalid("tencent", cookie_file, headless):
                raise LoginRequiredError(_login_required_message("tencent")) from exc
            raise
        original_skipped = bool(getattr(app, "original_skipped", False))
        if original_skipped:
            emit_status("视频号账号无原创声明资格，已跳过原创声明继续发布")
    elif platform == "weibo":
        from declaration_patches import PatchedWeiBoVideo, allow_empty_title_on

        allow_empty_title_on(PatchedWeiBoVideo)
        import uploader.weibo_uploader.main as weibo_main

        weibo_main.cookie_auth = _make_local_cookie_auth("weibo")  # type: ignore[assignment]
        install_log_progress("weibo", tracker)
        cover = _opt_path("cover") or _opt_path("coverPortrait")
        if cover is None:
            raise RuntimeError("微博发布视频必须提供封面图（cover 或 coverPortrait）")
        app = PatchedWeiBoVideo(
            title=title,
            file_path=str(video_path),
            tags=tags,
            account_file=str(cookie_file),
            desc=description,
            thumbnail_path=str(cover),
            collection_name=req.get("collection") or None,
            debug=False,
            headless=headless,
            video_type=video_type or "原创",
            content_statement=content_decl or "内容无需标注",
            extra_statement=extra_statement,
        )
        tracker.stage(26, f"正在打开{label}发布页并准备上传…", ceiling=34)
        arm_status_capture("weibo", title, caption)
        try:
            await app.main()
        except Exception as exc:
            if isinstance(exc, LoginRequiredError):
                raise
            if await _confirm_login_invalid("weibo", cookie_file, headless):
                raise LoginRequiredError(_login_required_message("weibo")) from exc
            raise
    else:
        raise ValueError(f"Unsupported platform: {platform}")

    status_info = draft_info() if is_draft else finish_capture(platform)
    state = status_info.get("state")
    status_label = status_info.get("label") or ""
    if state == "published":
        result_msg = f"{label} 发布成功（平台状态：{status_label or '已发布'}）"
    elif state == "reviewing":
        result_msg = f"{label} 已提交（平台状态：{status_label or '审核中'}）"
    elif state == "failed":
        result_msg = f"{label} 已提交（平台状态：{status_label or '未通过'}，请到平台后台查看）"
    elif state == "draft":
        result_msg = f"{label} 草稿保存成功"
    else:
        result_msg = f"{label} 已提交（等待平台审核/发布）"

    if original_skipped:
        result_msg = f"{result_msg}（该视频号账号无原创声明资格，已跳过原创声明）"
    tracker.finish(True, result_msg)
    emit_result(
        True,
        result_msg,
        {
            "fake": False,
            "platform": platform,
            "account": account_name,
            "title": title,
            "publishStatus": status_info,
            "declaration": {
                "contentDeclaration": content_decl,
                "videoType": video_type if platform == "weibo" else None,
                "isOriginal": (is_original and not original_skipped) if platform == "tencent" else None,
                "originalSkipped": True if original_skipped else None,
                "originalCategory": original_category,
                "repostSource": repost_source or None,
                "shootDate": shoot_date or None,
                "shootRegion": shoot_region or None,
                "extraStatement": extra_statement or None,
            },
            "submittedAt": now_iso(),
        },
    )


async def _real_status(req: dict[str, Any]) -> None:
    """回查已完成任务在平台作品管理页的当前状态（审核中/已发布/未通过）。"""
    platform = str(req.get("platform") or "")
    account_name = str(req.get("accountName") or "")
    title = str(req.get("title") or "")
    caption = str(req.get("caption") or "")
    published_at = str(req.get("publishedAt") or "")
    headless = bool(req.get("headless", True))
    if platform == "weibo":
        emit_result(False, "微博暂不支持自动回查审核状态，请到微博后台查看")
        return
    if platform not in ("douyin", "kuaishou", "tencent"):
        emit_result(False, f"不支持的平台：{platform}")
        return
    cookie_file = account_cookie_file(platform, account_name)
    if not cookie_file.is_file():
        emit_result(False, "账号未登录：请先在账号管理完成扫码登录")
        return
    ensure_upstream_on_path()
    _apply_browser_profile(platform, account_name, req.get("accountId"), seed_state=cookie_file)
    emit_status("正在回查平台发布状态…")
    from publish_status import LoginRequiredError, check_publish_status

    try:
        info = await check_publish_status(
            platform,
            title,
            cookie_file=cookie_file,
            headless=headless,
            caption=caption,
            published_at=published_at,
        )
    except LoginRequiredError as exc:
        emit_result(
            False,
            str(exc),
            {"loginRequired": True, "platform": platform},
            code="LOGIN_REQUIRED",
        )
        return
    except Exception as exc:  # noqa: BLE001
        emit_result(False, f"回查平台状态失败：{exc}")
        return
    if not info or info.get("state") in (None, "", "unknown"):
        emit_result(False, "未识别到该作品的平台状态，请稍后重试或到平台后台查看")
        return
    label = info.get("label") or "未知"
    emit_result(
        True,
        f"平台状态：{label}",
        {"publishStatus": info, "platform": platform, "checkedAt": now_iso()},
    )


# ---------------------------------------------------------------------------
# 入口
# ---------------------------------------------------------------------------
async def run_ping(req: dict[str, Any], fake: bool) -> None:
    info: dict[str, Any] = {
        "worker": "python",
        "python": sys.version.split()[0],
        "fake": fake,
        "dataDir": str(DATA_DIR),
        "upstreamDir": str(UPSTREAM_DIR),
        "upstreamCommit": upstream_commit(),
    }
    if not fake:
        try:
            import patchright  # noqa: F401

            info["patchright"] = "ok"
        except Exception as exc:  # pragma: no cover - 环境诊断
            info["patchright"] = f"error: {exc}"
        info["browsersPath"] = os.environ.get("PLAYWRIGHT_BROWSERS_PATH", "")
        info["upstreamReady"] = (UPSTREAM_DIR / "sau_cli.py").is_file() and (UPSTREAM_DIR / "conf.py").is_file()
    emit_result(True, "worker ok", info)


async def dispatch(method: str, req: dict[str, Any], fake: bool) -> None:
    if method == "ping":
        await run_ping(req, fake)
        return
    if fake:
        if method == "login":
            await _fake_login(req)
        elif method == "check":
            await _fake_check(req)
        elif method == "publish":
            await _fake_publish(req)
        elif method == "status":
            emit_result(False, "演练模式不支持刷新平台状态")
        else:
            emit_result(False, f"未知操作：{method}")
        return
    if method == "login":
        await _real_login(req)
    elif method == "check":
        await _real_check(req)
    elif method == "publish":
        await _real_publish(req)
    elif method == "status":
        await _real_status(req)
    else:
        emit_result(False, f"未知操作：{method}")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Video Publisher automation worker")
    parser.add_argument("method", choices=["ping", "login", "check", "publish", "status"])
    parser.add_argument("--fake", action="store_true", help="演练模式：不访问真实平台")
    args = parser.parse_args(argv)
    fake = args.fake or os.environ.get("VIDEO_PUBLISHER_FAKE") == "1"

    raw = sys.stdin.readline()
    try:
        req = json.loads(raw) if raw.strip() else {}
    except json.JSONDecodeError as exc:
        emit_result(False, f"请求 JSON 解析失败：{exc}", code="BAD_REQUEST")
        return 0
    if not isinstance(req, dict):
        emit_result(False, "请求必须是 JSON 对象", code="BAD_REQUEST")
        return 0

    async def runner() -> None:
        hb = asyncio.create_task(_heartbeat_loop())
        try:
            await dispatch(args.method, req, fake)
        except Exception as exc:  # noqa: BLE001
            tb = traceback.format_exc(limit=4)
            sys.stderr.write(tb + "\n")
            code = classify_error(exc)
            artifacts: list[str] = []
            try:
                from browser_profiles import capture_failure_artifacts

                artifacts = await capture_failure_artifacts(
                    DATA_DIR / "failures", str(req.get("platform") or ""), args.method
                )
            except Exception:  # noqa: BLE001
                artifacts = []
            data: dict[str, Any] = {"errorCode": code}
            if artifacts:
                data["failureArtifacts"] = artifacts
            emit_result(False, f"{type(exc).__name__}: {exc}", data, code=code)
        finally:
            hb.cancel()
            try:
                await hb
            except BaseException:  # noqa: BLE001
                pass

    try:
        asyncio.run(runner())
    except Exception as exc:  # noqa: BLE001
        emit_result(False, f"{type(exc).__name__}: {exc}", {"errorCode": "WORKER_ERROR"}, code="WORKER_ERROR")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
