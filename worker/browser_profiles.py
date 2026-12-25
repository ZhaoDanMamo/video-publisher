"""为四平台提供按账号隔离的持久化浏览器环境。

背景：上游 social-auto-upload 每次 `chromium.launch()` + `browser.new_context(storage_state=...)`
都会创建全新的临时浏览器上下文；对平台风控而言，即使 Cookie 相同，设备指纹、localStorage、
IndexedDB 等每次也都是“新设备”，发布视频时更容易触发短信二次验证。

本模块通过包装 `patchright.async_api.async_playwright`，在不修改上游源码的前提下把
`browser = await playwright.chromium.launch(...)` + `context = await browser.new_context(...)`
透明替换为 `launch_persistent_context(user_data_dir=<账号档案目录>)`：
- 每个账号固定使用 `<DATA_DIR>/browser_profiles/<platform>_<accountId>`；
- 上游传入的 `storage_state` 仍作为种子导入，但只补档案里缺失的 Cookie / localStorage，
  不覆盖持久化档案中更新的登录态（兼容会话级 Cookie 关闭浏览器后丢失的情况）；
- 上游原有 `browser.new_context(**kwargs)` 继续可用，返回持久化的 BrowserContext；
- 上游 `context.storage_state(path=...)` 继续把刷新后的 Cookie 写回文件供 Rust 重新加密。

如果平台后续页面结构仍要求全新的浏览器环境，可删除对应账号档案目录（或删除账号）回到初始状态。
"""
from __future__ import annotations

import inspect
import json
import os
import sys
from datetime import datetime
from pathlib import Path
from typing import Any

_ORIGINAL_ASYNC_PLAYWRIGHT: Any = None
_PROFILE_DIR: Path | None = None
_SEED_FILE: Path | None = None
_WRAPPED = False
_PRE_CLOSE_HOOKS: list[Any] = []
_ACTIVE_CONTEXT: Any = None

# 无头 Chromium 默认 UA 带 "HeadlessChrome/..."；视频号等平台页面会检测 HeadlessChrome
# （页面内置反无头检测脚本），可能触发风控导致上传后的处理/封面步骤卡住。
# 这里在保持无头运行的同时把 UA 伪装成普通 Chrome（JS 与网络请求头一致）。
_UA_OVERRIDE_SCRIPT = r"""
(() => {
  try {
    const clean = (u) => String(u || '').replace(/HeadlessChrome\//g, 'Chrome/');
    for (const ctor of [self.Navigator, self.WorkerNavigator]) {
      if (!ctor || !ctor.prototype) continue;
      const orig = Object.getOwnPropertyDescriptor(ctor.prototype, 'userAgent');
      if (orig && orig.get) {
        Object.defineProperty(ctor.prototype, 'userAgent', {
          configurable: true,
          get() { return clean(orig.get.call(this)); },
        });
      }
    }
  } catch (e) {}
})();
"""


async def _apply_clean_user_agent(context: Any, page: Any) -> None:
    """给页面应用去除 HeadlessChrome 标记的 UA（CDP 同时改请求头与 navigator.userAgent）。"""
    try:
        ua = await page.evaluate("navigator.userAgent")
    except Exception:  # noqa: BLE001
        return
    if not isinstance(ua, str) or "HeadlessChrome" not in ua:
        return
    try:
        cdp = await context.new_cdp_session(page)
        await cdp.send("Network.setUserAgentOverride", {"userAgent": ua.replace("HeadlessChrome/", "Chrome/")})
    except Exception:  # noqa: BLE001
        pass


async def _install_ua_cleanup(context: Any) -> None:
    try:
        await context.add_init_script(script=_UA_OVERRIDE_SCRIPT)
    except Exception:  # noqa: BLE001
        pass


def _log(message: str) -> None:
    print(f"[browser-profile] {message}", file=sys.stderr)


def register_pre_close_hook(hook: Any) -> None:
    """注册上下文关闭前的异步钩子（入参为真实 BrowserContext），用于发布后读取页面状态。"""
    if hook not in _PRE_CLOSE_HOOKS:
        _PRE_CLOSE_HOOKS.append(hook)


def clear_pre_close_hooks() -> None:
    _PRE_CLOSE_HOOKS.clear()


def apply_persistent_profile(profile_dir: Path | str, seed_state: Path | str | None = None) -> None:
    """启用持久化浏览器档案（每个 worker 进程只配置一次）。

    profile_dir: 该账号专属的 Chromium user-data-dir。
    seed_state:  可选的 storage_state JSON（应用数据目录中解密出来的 Cookie 文件），
                 在档案里缺失对应 Cookie / localStorage 时用于补齐登录态。
    """
    global _PROFILE_DIR, _SEED_FILE, _ORIGINAL_ASYNC_PLAYWRIGHT, _WRAPPED
    _PROFILE_DIR = Path(profile_dir).resolve()
    _PROFILE_DIR.mkdir(parents=True, exist_ok=True)
    _SEED_FILE = Path(seed_state) if seed_state else None

    import patchright.async_api as api  # type: ignore

    if not _WRAPPED:
        _ORIGINAL_ASYNC_PLAYWRIGHT = api.async_playwright
        api.async_playwright = _patched_async_playwright
        _WRAPPED = True


def _patched_async_playwright(*args: Any, **kwargs: Any):
    if _ORIGINAL_ASYNC_PLAYWRIGHT is None:
        raise RuntimeError("browser_profiles: persistent profile patch not initialized")
    return _AsyncPlaywrightCM(_ORIGINAL_ASYNC_PLAYWRIGHT(*args, **kwargs), _PROFILE_DIR, _SEED_FILE)


def _prefer_bundled_chromium(kwargs: dict[str, Any]) -> dict[str, Any]:
    """优先使用随应用打包的 Chromium，避免 channel 解析或依赖系统 Chrome。"""
    if kwargs.get("executable_path"):
        return kwargs
    bundled = os.environ.get("VIDEO_PUBLISHER_BUNDLED_CHROMIUM", "").strip()
    channel = kwargs.get("channel")
    if bundled and channel in ("chromium", "chrome"):
        opts = dict(kwargs)
        opts.pop("channel", None)
        opts["executable_path"] = bundled
        return opts
    return kwargs


class _AsyncPlaywrightCM:
    def __init__(self, inner: Any, profile_dir: Any = None, seed_file: Any = None):
        self._inner = inner
        self._profile_dir = profile_dir
        self._seed_file = seed_file

    async def __aenter__(self) -> "_PlaywrightProxy":
        playwright = await self._inner.__aenter__()
        return _PlaywrightProxy(playwright, self._profile_dir, self._seed_file)

    async def __aexit__(self, exc_type, exc, tb):
        return await self._inner.__aexit__(exc_type, exc, tb)

    async def start(self) -> "_PlaywrightProxy":
        """兼容 `await async_playwright().start()` 的调用方式。"""
        playwright = await self._inner.start()
        return _PlaywrightProxy(playwright, self._profile_dir, self._seed_file)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._inner, name)


class _PlaywrightProxy:
    def __init__(self, inner: Any, profile_dir: Path | None, seed_file: Path | None):
        self._inner = inner
        self._profile_dir = profile_dir
        self._seed_file = seed_file

    @property
    def chromium(self) -> "_BrowserTypeProxy":
        return _BrowserTypeProxy(self._inner.chromium, self._profile_dir, self._seed_file)

    def __getattr__(self, name: str) -> Any:
        return getattr(self._inner, name)


class _BrowserTypeProxy:
    def __init__(self, inner: Any, profile_dir: Path | None, seed_file: Path | None):
        self._inner = inner
        self._profile_dir = profile_dir
        self._seed_file = seed_file

    async def launch(self, **kwargs: Any) -> "_PersistentBrowserProxy":
        opts = _prefer_bundled_chromium(dict(kwargs))
        return _PersistentBrowserProxy(self._inner, self._profile_dir, self._seed_file, opts)

    async def launch_persistent_context(self, user_data_dir: Any, **kwargs: Any) -> Any:
        opts = _prefer_bundled_chromium(dict(kwargs))
        context = await self._inner.launch_persistent_context(user_data_dir, **opts)
        await _install_ua_cleanup(context)
        return context

    def __getattr__(self, name: str) -> Any:
        # connect_over_cdp 等保持原样透传
        return getattr(self._inner, name)


class _PersistentContextProxy:
    """代理真实 BrowserContext，在 close 前执行发布状态采集等钩子。"""

    def __init__(self, inner: Any):
        self._inner = inner
        self._closed = False

    def __getattr__(self, name: str) -> Any:
        return getattr(self._inner, name)

    async def new_page(self, **kwargs: Any) -> Any:
        page = await self._inner.new_page(**kwargs)
        await _apply_clean_user_agent(self._inner, page)
        return page

    async def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        for hook in list(_PRE_CLOSE_HOOKS):
            try:
                result = hook(self._inner)
                if inspect.isawaitable(result):
                    await result
            except Exception as exc:  # noqa: BLE001
                _log(f"pre-close hook failed: {exc}")
        try:
            await self._inner.close()
        except Exception:  # noqa: BLE001
            pass


class _PersistentBrowserProxy:
    """模拟 Playwright `Browser`，实际由 `launch_persistent_context` 提供持久化上下文。"""

    def __init__(
        self,
        browser_type: Any,
        profile_dir: Path | None,
        seed_file: Path | None,
        launch_kwargs: dict[str, Any],
    ):
        self._browser_type = browser_type
        self._profile_dir = profile_dir
        self._seed_file = seed_file
        self._launch_kwargs = dict(launch_kwargs or {})
        self._context: Any | None = None
        self._closed = False
        self.contexts: list[Any] = []

    async def new_context(self, **kwargs: Any) -> Any:
        if self._context is not None:
            return self._context
        if self._profile_dir is None:
            raise RuntimeError("browser_profiles: profile_dir 未配置")
        self._profile_dir.mkdir(parents=True, exist_ok=True)

        # 上游传入的 storage_state 用作“种子”；持久化档案已有的同名 Cookie 优先。
        seed_kwarg = kwargs.pop("storage_state", None)
        seed_path: Path | None = None
        if isinstance(seed_kwarg, (str, Path)) and str(seed_kwarg):
            seed_path = Path(seed_kwarg)
        elif self._seed_file is not None:
            seed_path = self._seed_file

        opts = dict(self._launch_kwargs)
        opts.update(kwargs)
        # launch_persistent_context 不接受 storage_state（当前 patchright 版本），改为启动后补齐。
        opts.pop("storage_state", None)

        context = await self._browser_type.launch_persistent_context(str(self._profile_dir), **opts)
        await _install_ua_cleanup(context)

        try:
            await _seed_context(context, seed_path)
        except Exception as exc:  # noqa: BLE001
            _log(f"导入初始登录态失败（继续使用持久化档案）：{exc}")

        # 持久化上下文启动时会自带一个空白页；关闭它以对齐 upstream 对 browser.new_context() 的预期。
        for page in list(getattr(context, "pages", []) or []):
            try:
                await page.close()
            except Exception:  # noqa: BLE001
                pass

        global _ACTIVE_CONTEXT
        _ACTIVE_CONTEXT = context
        self._context = _PersistentContextProxy(context)
        self.contexts = [self._context]
        return self._context

    async def close(self) -> None:
        if self._closed:
            return
        self._closed = True
        global _ACTIVE_CONTEXT
        raw_ctx = getattr(self._context, "_inner", None)
        if _ACTIVE_CONTEXT is raw_ctx:
            _ACTIVE_CONTEXT = None
        ctx = self._context
        self._context = None
        self.contexts = []
        if ctx is not None:
            try:
                await ctx.close()
            except Exception:  # noqa: BLE001
                pass

    async def is_connected(self) -> bool:
        return (not self._closed) and self._context is not None

    def __getattr__(self, name: str) -> Any:
        ctx = self._context
        if ctx is not None:
            return getattr(ctx, name)
        raise AttributeError(name)


async def _seed_context(context: Any, seed_path: Path | None) -> None:
    if seed_path is None or not seed_path.is_file():
        return
    try:
        data = json.loads(seed_path.read_text(encoding="utf-8"))
    except Exception as exc:  # noqa: BLE001
        _log(f"读取登录态种子失败（{seed_path}）：{exc}")
        return
    if not isinstance(data, dict):
        return

    cookies = [c for c in (data.get("cookies") or []) if isinstance(c, dict) and c.get("name")]
    if cookies and os.name == "nt":
        # 兼容修复前 Windows 内嵌浏览器保存的旧登录态：cookie::Cookie::domain() 丢掉了
        # 前导点，Playwright 会把 douyin.com/sessionid 当 host-only，不随
        # creator.douyin.com 子域发送。这里在种子导入时补回前导点（不影响新数据）。
        normalized: list[dict[str, Any]] = []
        for c in cookies:
            domain = str(c.get("domain") or "").strip()
            if (
                domain
                and not domain.startswith(".")
                and "." in domain
                and ":" not in domain
                and not all(part.isdigit() for part in domain.split(".") if part)
            ):
                c = dict(c)
                c["domain"] = "." + domain
            normalized.append(c)
        cookies = normalized
    if cookies:
        existing_keys: set[tuple[Any, Any, Any]] = set()
        try:
            for c in await context.cookies():
                existing_keys.add((c.get("name"), c.get("domain"), c.get("path", "/")))
        except Exception:  # noqa: BLE001
            existing_keys = set()
        missing = [
            c
            for c in cookies
            if (c.get("name"), c.get("domain"), c.get("path", "/")) not in existing_keys
        ]
        if missing:
            try:
                await context.add_cookies(missing)
            except Exception:  # noqa: BLE001
                for c in missing:
                    try:
                        await context.add_cookies([c])
                    except Exception as exc:  # noqa: BLE001
                        _log(f"导入 Cookie 失败「{c.get('name')}」(domain={c.get('domain')})：{exc}")

    for origin in data.get("origins") or []:
        if not isinstance(origin, dict):
            continue
        origin_url = origin.get("origin")
        raw_items = origin.get("localStorage") or origin.get("local_storage") or []
        kv: dict[str, str] = {}
        for item in raw_items:
            if isinstance(item, dict) and item.get("name"):
                kv[str(item["name"])] = str(item.get("value", ""))
        if not origin_url or not kv:
            continue
        script = (
            "(() => { try { if (location.origin === %s) { const d = %s;"
            " for (const k in d) { if (localStorage.getItem(k) === null) localStorage.setItem(k, d[k]); } }"
            " } catch (e) {} })();"
        ) % (json.dumps(origin_url), json.dumps(kv))
        try:
            await context.add_init_script(script=script)
        except Exception as exc:  # noqa: BLE001
            _log(f"导入 localStorage 种子失败：{exc}")


def profile_dir_for(data_dir: Path | str, platform: str, account_name: str, account_id: str | None = None) -> Path:
    """计算账号专属档案目录；优先用 accountId（与 Rust 删除账号时的清理规则一致）。"""
    if account_id:
        key = "".join(
            ch if (ch.isascii() and ch.isalnum()) or ch in ("-", "_", ".") else "_"
            for ch in str(account_id)
        )
    else:
        safe_name = "".join(
            ch if (ch.isascii() and ch.isalnum()) or ch in ("-", "_", ".") else "_"
            for ch in str(account_name)
        )
        key = f"name_{safe_name}"
    return Path(data_dir).resolve() / "browser_profiles" / f"{platform}_{key}"




def set_active_context(context: Any) -> None:
    """测试/诊断：登记当前活跃浏览器上下文，供失败现场采集使用。"""
    global _ACTIVE_CONTEXT
    _ACTIVE_CONTEXT = context


def clear_active_context() -> None:
    global _ACTIVE_CONTEXT
    _ACTIVE_CONTEXT = None


async def capture_failure_artifacts(out_dir: Path | str, platform: str, method: str = "publish") -> list[str]:
    """发布/回查异常时保存页面截图与可见文本摘要（最多 2 个页面），失败时静默返回已保存文件。"""
    out = Path(out_dir)
    artifacts: list[str] = []
    context = _ACTIVE_CONTEXT
    if context is None:
        return artifacts
    try:
        pages = [p for p in (getattr(context, "pages", []) or []) if not p.is_closed()]
    except Exception:  # noqa: BLE001
        return artifacts
    if not pages:
        return artifacts
    try:
        out.mkdir(parents=True, exist_ok=True)
    except OSError:
        return artifacts
    stamp = datetime.now().strftime("%Y%m%d_%H%M%S")
    for idx, page in enumerate(pages[:2]):
        try:
            png_path = out / f"fail_{platform or 'unknown'}_{method}_{stamp}_{idx}.png"
            await page.screenshot(path=str(png_path), full_page=False, timeout=5000)
            artifacts.append(str(png_path))
        except Exception:  # noqa: BLE001
            pass
        try:
            url = getattr(page, "url", "") or ""
            text = ""
            try:
                text = await page.inner_text("body", timeout=3000)
            except Exception:  # noqa: BLE001
                text = ""
            txt_path = out / f"fail_{platform or 'unknown'}_{method}_{stamp}_{idx}.txt"
            txt_path.write_text(
                f"url: {url}\n---\n{(text or '')[:8000]}",
                encoding="utf-8",
            )
            try:
                txt_path.chmod(0o600)
            except OSError:
                pass
            artifacts.append(str(txt_path))
        except Exception:  # noqa: BLE001
            pass
    for path in artifacts:
        try:
            Path(path).chmod(0o600)
        except OSError:
            pass
    return artifacts

__all__ = [
    "apply_persistent_profile",
    "profile_dir_for",
    "register_pre_close_hook",
    "clear_pre_close_hooks",
    "set_active_context",
    "clear_active_context",
    "capture_failure_artifacts",
]
