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

        await browser.close()
    print("publish status scan + progress tracker smoke -> OK")


async def main() -> None:
    tmp = Path(tempfile.mkdtemp(prefix="vp-worker-smoke-"))
    try:
        await test_persistent_profile(tmp)
        await test_sms_hook(tmp)
        await test_publish_status_scan(tmp)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    print("WORKER_SMOKE_OK")


if __name__ == "__main__":
    asyncio.run(main())
