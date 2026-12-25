#!/usr/bin/env python3
"""Worker 侧关键机制冒烟测试（不需要真实平台账号，也不访问外网）。

覆盖：
1. 账号持久化浏览器档案（browser_profiles）：首次用 Cookie 种子补齐登录态；
   再次启动复用同一 profile，localStorage 更新保留且不被旧种子覆盖。
2. 抖音短信验证码钩子（douyin_sms）：等待时上报 sms_required、提交后消费文件并上报
   sms_submitted、验证码错误/过期时能再次要求输入、兼容上游目录 verify_code.txt。
"""
from __future__ import annotations

import asyncio
import json
import shutil
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "worker" / "upstream" / "social-auto-upload"))
sys.path.insert(0, str(ROOT / "worker"))


async def test_persistent_profile(tmp: Path) -> None:
    import browser_profiles

    profile = browser_profiles.profile_dir_for(tmp, "douyin", "demo", "acc_test")
    seed = tmp / "seed.json"
    future = time.time() + 3600
    cookie = {
        "name": "sid",
        "value": "seed123",
        "domain": "example.test",
        "path": "/",
        "expires": future,
        "httpOnly": False,
        "secure": True,
        "sameSite": "Lax",
    }
    seed.write_text(
        json.dumps(
            {
                "cookies": [cookie],
                "origins": [
                    {
                        "origin": "https://example.test",
                        "localStorage": [{"name": "seedkey", "value": "seedval"}],
                    }
                ],
            }
        ),
        encoding="utf-8",
    )
    browser_profiles.apply_persistent_profile(profile, seed_state=seed)
    # 在 apply 之后再导入，确保拿到被包装的 async_playwright（与 worker 真实导入顺序一致）
    from patchright.async_api import async_playwright

    async def open_page(context):
        await context.route(
            "https://example.test/",
            lambda route: route.fulfill(status=200, content_type="text/html", body="<html><body>ok</body></html>"),
        )
        page = await context.new_page()
        await page.goto("https://example.test/", wait_until="domcontentloaded")
        ua = await page.evaluate("() => navigator.userAgent")
        assert "HeadlessChrome" not in ua and "Chrome/" in ua, f"headless UA not cleaned: {ua}"
        return page

    async with async_playwright() as pw:
        browser = await pw.chromium.launch(headless=True, channel="chromium", args=["--no-sandbox"])
        context = await browser.new_context(storage_state=str(seed), permissions=["geolocation"])
        assert len(context.pages) == 0, f"blank page should be closed, got {len(context.pages)}"
        page = await open_page(context)
        ls = await page.evaluate("() => localStorage.getItem('seedkey')")
        cookies = {c["name"]: c["value"] for c in await context.cookies("https://example.test/")}
        assert ls == "seedval", f"localStorage seed not applied: {ls}"
        assert cookies.get("sid") == "seed123", f"cookie seed not applied: {cookies}"
        await page.evaluate(
            "() => { localStorage.setItem('seedkey', 'updated'); localStorage.setItem('persist', 'yes'); }"
        )
        await context.storage_state(path=str(tmp / "out.json"))
        await browser.close()
    assert (tmp / "out.json").is_file(), "storage_state output missing"

    # 第二次启动：档案里已更新的 localStorage 不应被 Cookie 种子文件中的旧值覆盖
    stale = dict(cookie)
    stale["value"] = "stale"
    seed.write_text(
        json.dumps(
            {
                "cookies": [stale],
                "origins": [
                    {
                        "origin": "https://example.test",
                        "localStorage": [{"name": "seedkey", "value": "stale"}],
                    }
                ],
            }
        ),
        encoding="utf-8",
    )
    async with async_playwright() as pw:
        browser = await pw.chromium.launch(headless=True, channel="chromium", args=["--no-sandbox"])
        context = await browser.new_context(storage_state=str(seed))
        page = await open_page(context)
        ls = await page.evaluate("() => localStorage.getItem('seedkey')")
        persist = await page.evaluate("() => localStorage.getItem('persist')")
        cookies = {c["name"]: c["value"] for c in await context.cookies("https://example.test/")}
        assert ls == "updated", f"profile localStorage overwritten by stale seed: {ls}"
        assert persist == "yes", f"profile localStorage lost: {persist}"
        assert cookies.get("sid") == "seed123", f"profile cookie overwritten by stale seed: {cookies}"
        await browser.close()
    print("persistent profile smoke -> OK")


async def test_sms_hook(tmp: Path) -> None:
    import uploader.douyin_uploader.main as dy
    from douyin_sms import install_douyin_sms_hook

    data_dir = tmp / "data"
    data_dir.mkdir(parents=True, exist_ok=True)
    events: list[dict] = []
    install_douyin_sms_hook(data_dir, events.append)
    upstream_file = tmp / "upstream_verify_code.txt"

    # 首次无验证码：上报一次 sms_required，重复轮询不刷屏
    assert await dy._read_verify_code(str(upstream_file)) == ""
    assert events[-1]["event"] == "sms_required", events
    assert await dy._read_verify_code(str(upstream_file)) == ""
    assert len(events) == 1, events

    # 桌面端弹窗提交：写 DATA_DIR/verify_code.txt → 读取后消费并上报 sms_submitted
    (data_dir / "verify_code.txt").write_text("123456", encoding="utf-8")
    assert await dy._read_verify_code(str(upstream_file)) == "123456"
    assert not (data_dir / "verify_code.txt").exists(), "verify_code.txt should be consumed"
    assert events[-1]["event"] == "sms_submitted", events

    # 验证码错误/过期后弹窗仍在：能够再次要求输入
    assert await dy._read_verify_code(str(upstream_file)) == ""
    assert events[-1]["event"] == "sms_required", events
    assert len(events) == 3, events

    # 兼容手动写入上游目录
    upstream_file.write_text("654321", encoding="utf-8")
    assert await dy._read_verify_code(str(upstream_file)) == "654321"
    assert events[-1]["event"] == "sms_submitted", events
    print("douyin sms hook smoke -> OK", [e["event"] for e in events])


async def test_publish_status_scan(tmp: Path) -> None:
    import browser_profiles
    import publish_status
    from progress import ProgressTracker

    # 进度追踪：阶段推进单调递增、日志关键字映射、结束置 100
    events: list[tuple[int, str | None]] = []
    tracker = ProgressTracker(lambda p, m: events.append((p, m)))
    tracker.stage(10, "正在启动浏览器…", ceiling=16)
    tracker.on_log_message("🏃 小人开始搬运视频: demo.mp4")
    tracker.on_log_message("🥳 视频已经传完啦")
    assert events[-1][0] >= 56 and "上传" in (events[-1][1] or ""), events
    tracker.finish(True, "完成")
    assert events[-1] == (100, "完成"), events

    profile = browser_profiles.profile_dir_for(tmp, "douyin", "demo", "acc_status")
    browser_profiles.apply_persistent_profile(profile)
    from patchright.async_api import async_playwright

    async with async_playwright() as pw:
        browser = await pw.chromium.launch(headless=True, channel="chromium", args=["--no-sandbox"])
        context = await browser.new_context()
        page = await context.new_page()
        html_review = """
        <html><body>
          <div class="work-list">
            <div class="work-card">
              <div class="work-title">生日原创</div>
              <div class="work-status">审核中</div>
            </div>
            <div class="work-card">
              <div class="work-title">旧作品</div>
              <div class="work-status">已发布</div>
            </div>
          </div>
        </body></html>
        """
        await page.route(
            "https://example.test/works",
            lambda route: route.fulfill(
                status=200,
                content_type="text/html; charset=utf-8",
                body=html_review.encode("utf-8"),
            ),
        )
        await page.goto("https://example.test/works", wait_until="domcontentloaded")
        info = await publish_status._scan_page(page, "生日原创", "douyin")
        assert info and info["state"] == "reviewing" and info["source"] == "title", info
        assert "审核中" in info["raw"], info
        # 标题匹配不到时不得把其他作品的“已发布”状态误当成当前作品
        assert await publish_status._scan_page(page, "不存在的标题", "douyin") is None
        # 无标题作品：取列表最上方（最新）作品的状态；带描述时优先按描述定位
        untitled = await publish_status._scan_page(page, "", "douyin")
        assert untitled and untitled["state"] == "reviewing" and untitled["source"] == "latest", untitled
        by_caption = await publish_status._scan_page(page, "", "douyin", caption="生日原创")
        assert by_caption and by_caption["state"] == "reviewing" and by_caption["source"] == "caption", by_caption

        # 快手作品卡片：无标题按发布时间匹配目标作品，标签页文字不参与定位
        html_kuaishou = """
        <html><body>
          <div class="tabs"><span class="tab-item">未通过</span><span class="tab-item">已发布</span></div>
          <div class="video-item">
            <div class="video-item__detail__row__status">已发布</div>
            <div class="video-item__detail__row__date">2026-12-25 13:50</div>
          </div>
          <div class="video-item">
            <div class="video-item__detail__row__title">旧作品</div>
            <div class="video-item__detail__row__status">未通过</div>
            <div class="video-item__detail__row__date">2026-12-20 10:00</div>
          </div>
        </body></html>
        """
        await page.route(
            "https://example.test/ks-works",
            lambda route: route.fulfill(
                status=200,
                content_type="text/html; charset=utf-8",
                body=html_kuaishou.encode("utf-8"),
            ),
        )
        await page.goto("https://example.test/ks-works", wait_until="domcontentloaded")
        ks_newest = await publish_status._scan_page(
            page, "", "kuaishou", published_at="2026-12-25T13:50:08+08:00"
        )
        assert ks_newest and ks_newest["state"] == "published", ks_newest
        ks_old = await publish_status._scan_page(
            page, "", "kuaishou", published_at="2026-12-20T10:02:00+08:00"
        )
        assert ks_old and ks_old["state"] == "failed", ks_old
        ks_title = await publish_status._scan_page(page, "旧作品", "kuaishou")
        assert ks_title and ks_title["state"] == "failed" and ks_title["source"] == "title", ks_title

        # 视频号 WUJIE 风格 open shadow DOM：定位器必须穿透 shadow root，标签文字不误判
        shadow_html = """
        <html><body>
          <div class="weui-desktop-tab__item">审核中</div>
          <div id="wu-host"></div>
          <script>
            (() => {
              const root = document.getElementById('wu-host').attachShadow({mode: 'open'});
              root.innerHTML = '<div class="post-card"><div class="post-title">影子标题</div><div class="post-status">已发布</div></div>'
                + '<div class="post-card"><div class="post-status">审核中</div></div>';
            })();
          </script>
        </body></html>
        """
        await page.route(
            "https://example.test/shadow-works",
            lambda route: route.fulfill(
                status=200,
                content_type="text/html; charset=utf-8",
                body=shadow_html.encode("utf-8"),
            ),
        )
        await page.goto("https://example.test/shadow-works", wait_until="domcontentloaded")
        shadow_untitled = await publish_status._scan_page(page, "", "tencent")
        assert shadow_untitled and shadow_untitled["state"] == "published", shadow_untitled
        shadow_title = await publish_status._scan_page(page, "影子标题", "tencent")
        assert shadow_title and shadow_title["state"] == "published" and shadow_title["source"] == "title", shadow_title

        html_published = html_review.replace("审核中", "已发布")
        await page.unroute("https://example.test/works")
        await page.route(
            "https://example.test/works",
            lambda route: route.fulfill(
                status=200,
                content_type="text/html; charset=utf-8",
                body=html_published.encode("utf-8"),
            ),
        )
        await page.goto("https://example.test/works", wait_until="domcontentloaded")
        info2 = await publish_status._scan_page(page, "生日原创", "douyin")
        assert info2 and info2["state"] == "published", info2

        # 登录态失效检测（URL 跳转 / 页面可见登录提示）
        assert await publish_status._page_requires_login(
            page, "douyin", "https://creator.douyin.com/creator-micro/content/manage"
        ) is False
        assert await publish_status._page_requires_login(
            page, "douyin", "https://www.douyin.com/passport/login"
        ) is True
        login_page = await context.new_page()
        await login_page.set_content(
            "<div id='douyin_login_comp_scan_title' style='display:block;width:120px;height:40px'>扫码</div>"
        )
        assert await publish_status._page_requires_login(
            login_page, "douyin", "https://creator.douyin.com/creator-micro/content/manage"
        ) is True
        await login_page.close()
        login_shadow = await context.new_page()
        await login_shadow.set_content(
            '<div id="h"></div><script>(() => { const r = document.getElementById("h").attachShadow({mode: "open"});'
            'r.innerHTML = "<div>登录视频号助手</div>"; })();</script>'
        )
        assert await publish_status._page_requires_login(
            login_shadow, "tencent", "https://channels.weixin.qq.com/platform/post/list"
        ) is True
        await login_shadow.close()

        # 失败现场采集：截图 + 页面可见文本摘要
        browser_profiles.set_active_context(context)
        artifacts = await browser_profiles.capture_failure_artifacts(tmp / "failures", "douyin", "publish")
        browser_profiles.clear_active_context()
        assert any(a.endswith(".png") for a in artifacts), artifacts
        assert any(a.endswith(".txt") for a in artifacts), artifacts
        assert all(Path(a).is_file() for a in artifacts), artifacts

        await browser.close()
    print("publish status scan + progress tracker smoke -> OK")


async def test_optional_title_validator() -> None:
    from declaration_patches import allow_empty_title_on

    class Dummy:
        def __init__(self) -> None:
            self.title = ""
            self.seen = ""

        async def validate_upload_args(self) -> str:
            self.seen = self.title
            if not self.title or not str(self.title).strip():
                raise ValueError("empty title")
            return "ok"

    allow_empty_title_on(Dummy)
    allow_empty_title_on(Dummy)  # 幂等
    empty = Dummy()
    assert await empty.validate_upload_args() == "ok"
    assert empty.seen == "x" and empty.title == "", (empty.seen, empty.title)
    titled = Dummy()
    titled.title = "正常标题"
    assert await titled.validate_upload_args() == "ok"
    assert titled.seen == "正常标题" and titled.title == "正常标题"
    print("optional title validator smoke -> OK")


async def test_tencent_upload_state(tmp: Path) -> None:
    """视频号上传状态探测：穿透 open shadow DOM / 跨 iframe 合并 发表按钮/上传中/登录页 判定。"""
    import browser_profiles
    from declaration_patches import _tencent_upload_state
    from patchright.async_api import async_playwright

    profile = browser_profiles.profile_dir_for(tmp, "tencent", "demo", "acc_tencent_state")
    browser_profiles.apply_persistent_profile(profile)
    import json

    async def shadow_page(page, inner_html: str) -> None:
        # 模拟视频号 WUJIE 微前端：表单挂在 open shadow root 内，document.querySelectorAll 不可见
        inner_js = json.dumps(inner_html)
        await page.set_content(
            f'<body><div id="wu"></div><script>(() => {{ const host=document.getElementById("wu");'
            f"const root=host.attachShadow({{mode:'open'}});root.innerHTML={inner_js}; }})();</script></body>"
        )
        await page.wait_for_timeout(100)

    async with async_playwright() as pw:
        browser = await pw.chromium.launch(headless=True, channel="chromium", args=["--no-sandbox"])
        try:
            context = await browser.new_context()
            page = await context.new_page()
            await shadow_page(
                page,
                '<div>视频上传中...</div><button class="weui-desktop-btn weui-desktop-btn_disabled">发表</button>',
            )
            st = await _tencent_upload_state(page, include_snippet=True)
            assert st and st["publishBtn"] == "disabled" and st["uploading"] and not st["success"], st
            assert not st["login"] and not st["error"], st
            assert "上传中" in st["snippet"], st

            await shadow_page(
                page,
                '<div>上传失败，请重试</div><button class="weui-desktop-btn weui-desktop-btn_disabled">发表</button>',
            )
            st = await _tencent_upload_state(page, include_snippet=True)
            assert st and st["error"] and not st["success"] and st["publishBtn"] == "disabled", st
            assert "上传失败" in st["snippet"], st

            # 上传完成后卡在「正在处理文件」（裁剪/转码）：阶段应识别为 croping
            await shadow_page(
                page,
                '<div>正在处理文件</div><button class="weui-desktop-btn weui-desktop-btn_disabled">发表</button>',
            )
            st = await _tencent_upload_state(page, include_snippet=True)
            assert st and st["phase"] == "croping" and st["croping"] and st["publishBtn"] == "disabled", st
            assert "正在处理文件" in st["snippet"], st

            # 页面错误提示「网络出错，请重新上传。」也要识别为上传失败
            await shadow_page(
                page,
                '<div>网络出错，请重新上传。</div><button class="weui-desktop-btn weui-desktop-btn_disabled">发表</button>',
            )
            st = await _tencent_upload_state(page, include_snippet=True)
            assert st and st["error"] and st["phase"] == "error", st
            assert "网络出错" in st["snippet"], st

            await shadow_page(
                page,
                '<div>上传完成</div><button class="weui-desktop-btn">发表</button><video src="blob:x"></video>',
            )
            st = await _tencent_upload_state(page, include_snippet=True)
            assert st and st["publishBtn"] == "enabled" and st["success"] and st["hasVideo"], st
            assert "上传完成" in st["snippet"], st

            # 表单/发表按钮在 iframe 内也能被合并识别
            await page.set_content(
                '<body><iframe srcdoc="<body>上传成功 <button id=b>发表</button></body>"></iframe></body>'
            )
            await page.wait_for_timeout(400)
            st = await _tencent_upload_state(page)
            assert st and st["publishBtn"] == "enabled" and st["success"], st

            await page.set_content('<body><div>登录视频号助手</div><button>微信快捷登录</button></body>')
            st = await _tencent_upload_state(page)
            assert st and st["login"], st
        finally:
            await browser.close()
    print("tencent upload state smoke -> OK")


def test_cookie_precheck(tmp: Path) -> None:
    """发布前本地 Cookie 快速预检（替代重复启动浏览器做 cookie_auth）。"""
    import os
    import subprocess

    script = r"""
import json, sys, time
from pathlib import Path
sys.path.insert(0, sys.argv[1] + "/worker")
import worker
base = Path(sys.argv[2])
now = time.time()
good = base / "good.json"
good.write_text(json.dumps({"cookies": [{"name": "sessionid", "value": "v", "domain": ".douyin.com", "expires": now + 3600}]}), encoding="utf-8")
expired = base / "expired.json"
expired.write_text(json.dumps({"cookies": [{"name": "sessionid", "value": "v", "domain": ".douyin.com", "expires": now - 10}]}), encoding="utf-8")
wrong_domain = base / "wrong.json"
wrong_domain.write_text(json.dumps({"cookies": [{"name": "x", "value": "v", "domain": ".example.com", "expires": -1}]}), encoding="utf-8")
empty = base / "empty.json"
empty.write_text("{}", encoding="utf-8")
assert worker._cookie_file_has_live_session("douyin", good) is True
assert worker._cookie_file_has_live_session("douyin", expired) is False
assert worker._cookie_file_has_live_session("douyin", wrong_domain) is False
assert worker._cookie_file_has_live_session("douyin", empty) is False
assert worker._cookie_file_has_live_session("douyin", base / "missing.json") is False
print("cookie-precheck-ok", file=sys.stderr)
"""
    env = os.environ.copy()
    env["VIDEO_PUBLISHER_DATA_DIR"] = str(tmp / "cookie-precheck-data")
    env["VIDEO_PUBLISHER_KEY_FILE"] = "1"
    res = subprocess.run(
        [sys.executable, "-c", script, str(ROOT), str(tmp)],
        capture_output=True,
        text=True,
        env=env,
    )
    assert res.returncode == 0 and "cookie-precheck-ok" in res.stderr, res.stderr
    print("cookie precheck smoke -> OK")


async def main() -> None:
    tmp = Path(tempfile.mkdtemp(prefix="vp-worker-smoke-"))
    try:
        await test_persistent_profile(tmp)
        await test_sms_hook(tmp)
        await test_publish_status_scan(tmp)
        await test_optional_title_validator()
        test_cookie_precheck(tmp)
        await test_tencent_upload_state(tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print("WORKER_SMOKE_OK")


if __name__ == "__main__":
    asyncio.run(main())
