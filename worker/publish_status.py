"""发布后平台状态回显：审核中 / 已发布 / 未通过 / 已提交等。

平台提交成功不等于作品已经公开：抖音、快手、视频号、微博等通常会进入审核或转码流程。
本模块做两件事：
1. 发布流程关闭浏览器前（通过 browser_profiles 的 pre-close 钩子）扫描发布页/管理页
   的可见状态文本，拿到平台当下状态；
2. 为已完成任务提供 `status` 回查：重新打开平台作品管理页，按标题定位最新作品并读取
   其当前状态（抖音 / 快手 / 视频号；微博暂不支持自动回查）。
"""
from __future__ import annotations

import asyncio
import sys
from datetime import datetime
from pathlib import Path
from typing import Any

_STATE_LABELS = {
    "published": "已发布",
    "reviewing": "审核中",
    "failed": "未通过",
    "submitted": "已提交，待平台审核/发布",
    "draft": "草稿已保存",
    "unknown": "未识别到状态",
}

_MANAGE_URLS = {
    "douyin": "https://creator.douyin.com/creator-micro/content/manage",
    "kuaishou": "https://cp.kuaishou.com/article/manage/video?status=0",
    "tencent": "https://channels.weixin.qq.com/platform/post/list",
}

_CAPTURE = {"armed": False, "platform": "", "title": "", "result": None}


class LoginRequiredError(RuntimeError):
    """平台页面跳转到登录/扫码页，说明账号登录态已失效。"""


_LOGIN_PROMPT_JS = r"""
(args) => {
  const selectors = (args && args.selectors) || [];
  function visible(el) {
    if (!el) return false;
    try {
      if (el.checkVisibility && !el.checkVisibility({checkOpacity: true, checkVisibilityCSS: true})) return false;
    } catch (e) {}
    const st = window.getComputedStyle(el);
    if (!st || st.display === "none" || st.visibility === "hidden" || Number(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  for (const sel of selectors) {
    try {
      for (const el of document.querySelectorAll(sel)) {
        if (visible(el)) return true;
      }
    } catch (e) {}
  }
  return false;
}
"""

_LOGIN_SELECTORS = {
    "douyin": ["#douyin_login_comp_scan_title", "#douyin_login_comp_mobile_title"],
    "kuaishou": ["main#login-form", "a.login", ".platform-switch-tips"],
    "tencent": [
        ".login-qrcode-wrap",
        ".qrcode-wrap",
        "img.qrcode",
        ".login-view",
        "iframe[src*='open.weixin.qq.com/connect/qrconnect']",
        "iframe[src*='qrconnect']",
    ],
}


async def _page_requires_login(page: Any, platform: str, url: str | None = None) -> bool:
    current = str(url if url is not None else (getattr(page, "url", "") or "")).lower()
    if any(token in current for token in ("/login", "login.html", "passport", "/newlogin", "/signin")):
        return True
    selectors = _LOGIN_SELECTORS.get(platform) or []
    if not selectors:
        return False
    try:
        return bool(await page.evaluate(_LOGIN_PROMPT_JS, {"selectors": selectors}))
    except Exception:  # noqa: BLE001
        return False

_STATUS_JS = r"""
(args) => {
  const title = (args && args.title) || "";
  const keywords = [
    ["failed", ["审核未通过","审核不通过","审核失败","未通过审核","发布失败","审核驳回","违规下架","已下架"]],
    ["reviewing", ["审核中","待审核","审核队列","转码中","处理中","待发布","将在转码后发布","发布中","等待审核","审核中..."]],
    ["published", ["已发布","已发表","审核通过","已推荐","发布通过"]]
  ];
  function isVisible(el) {
    if (!el) return false;
    try {
      if (el.checkVisibility && !el.checkVisibility({checkOpacity: true, checkVisibilityCSS: true})) return false;
    } catch (e) {}
    const st = window.getComputedStyle(el);
    if (!st || st.display === "none" || st.visibility === "hidden" || Number(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  function classify(text) {
    const t = (text || "").replace(/\s+/g, " ").trim();
    if (!t || t.length > 24) return null;
    for (const pair of keywords) {
      for (const w of pair[1]) {
        if (t.includes(w)) return {state: pair[0], word: w};
      }
    }
    return null;
  }
  function findNear(el) {
    let cur = el;
    for (let depth = 0; cur && depth < 8; depth++, cur = cur.parentElement) {
      if (cur === document.body || cur === document.documentElement) break;
      const nodes = cur.querySelectorAll ? cur.querySelectorAll("span,div,p,em,strong,i,b,button,label") : [];
      for (const n of nodes) {
        if (n === el) continue;
        if (!isVisible(n)) continue;
        const txt = (n.innerText || "").replace(/\s+/g, " ").trim();
        if (!txt || txt.length > 18) continue;
        const c = classify(txt);
        if (c) return {state: c.state, word: c.word, snippet: txt};
      }
    }
    return null;
  }
  // 1) 优先按标题定位到对应作品行/卡片，再在该卡片内找状态文本
  if (title) {
    const fullTitle = title.trim().replace(/\s+/g, " ");
    const shortTitle = fullTitle.slice(0, Math.min(10, fullTitle.length));
    const candidates = [];
    const nodes = document.querySelectorAll("a,div,span,p,h1,h2,h3,h4,li");
    for (const el of nodes) {
      if (!isVisible(el)) continue;
      const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
      if (!txt || txt.length > Math.max(90, fullTitle.length + 30)) continue;
      if (txt === fullTitle || (shortTitle.length >= 4 && txt.includes(shortTitle))) {
        candidates.push(el);
      }
    }
    candidates.sort((a, b) => ((a.innerText || "").length - (b.innerText || "").length));
    for (const el of candidates.slice(0, 5)) {
      const hit = findNear(el);
      if (hit) return {source: "title", ...hit};
    }
  }
  // 2) 页面可见的短状态文本（排除导航/页脚）
  const hits = [];
  const all = document.querySelectorAll("span,div,p,em,strong,label,button");
  for (const el of all) {
    if (!isVisible(el)) continue;
    let inChrome = false;
    for (let p = el; p; p = p.parentElement) {
      const tag = (p.tagName || "").toLowerCase();
      if (tag === "nav" || tag === "aside" || tag === "header" || tag === "footer") { inChrome = true; break; }
    }
    if (inChrome) continue;
    const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
    if (!txt || txt.length > 18) continue;
    const c = classify(txt);
    if (c) {
      const r = el.getBoundingClientRect();
      hits.push({state: c.state, word: c.word, text: txt, top: r.top, left: r.left});
    }
  }
  if (hits.length) {
    const seen = new Set(); const uniq = [];
    for (const h of hits) {
      const k = h.state + "|" + h.text;
      if (seen.has(k)) continue;
      seen.add(k); uniq.push(h);
      if (uniq.length >= 8) break;
    }
    return {
      source: "visible",
      state: uniq[0].state,
      word: uniq[0].word,
      hits: uniq
    };
  }
  // 3) 微博发布成功弹层（出现「再发一条视频」按钮）→ 已提交、转码/审核中
  const clickable = document.querySelectorAll("button, div, span");
  for (const el of clickable) {
    if (!isVisible(el)) continue;
    const txt = (el.innerText || "").trim();
    if (txt === "再发一条视频") {
      return {source: "weibo_success", state: "reviewing", word: "再发一条视频", snippet: "已提交，平台转码/审核中"};
    }
  }
  return null;
}
"""


def _now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _label_for(state: str, platform: str | None = None) -> str:
    if state == "reviewing" and platform == "weibo":
        return "处理中（转码/审核）"
    return _STATE_LABELS.get(state, state)


def _url_matches(platform: str, url: str) -> bool:
    url = (url or "").lower()
    if platform == "douyin":
        return "creator.douyin.com/creator-micro/content/manage" in url
    if platform == "kuaishou":
        return "cp.kuaishou.com/article/manage" in url
    if platform == "tencent":
        return "channels.weixin.qq.com/platform/post/" in url
    if platform == "weibo":
        return "weibo.com" in url
    return False


def _build_info(raw: dict[str, Any], platform: str | None = None) -> dict[str, Any]:
    state = str(raw.get("state") or "unknown")
    raw_words: list[str] = []
    word = raw.get("word")
    if word:
        raw_words.append(str(word))
    for hit in raw.get("hits") or []:
        txt = hit.get("text") if isinstance(hit, dict) else None
        if txt and str(txt) not in raw_words:
            raw_words.append(str(txt))
        if len(raw_words) >= 5:
            break
    snippet = raw.get("snippet")
    if snippet and len(raw_words) < 5:
        raw_words.append(str(snippet)[:80])
    return {
        "state": state,
        "label": _label_for(state, platform),
        "source": raw.get("source") or "unknown",
        "raw": raw_words[:5],
    }


async def _scan_page(page: Any, title: str, platform: str) -> dict[str, Any] | None:
    try:
        res = await page.evaluate(_STATUS_JS, {"title": title})
    except Exception:  # noqa: BLE001
        return None
    if not isinstance(res, dict) or not res.get("state"):
        return None
    # 只采信按标题定位到目标作品卡片的状态（或微博发布成功弹层），不做整页可见状态兜底，
    # 避免把列表中其他作品的“已发布/未通过”错误回显到当前任务。
    if res.get("source") not in ("title", "weibo_success"):
        return None
    return _build_info(res, platform)


async def _scan_pages(pages: list[Any], title: str, platform: str) -> dict[str, Any] | None:
    for page in pages:
        try:
            if page.is_closed():
                continue
        except Exception:  # noqa: BLE001
            continue
        info = await _scan_page(page, title, platform)
        if info is not None:
            return info
    return None


# ---------------------------------------------------------------------------
# 发布流程关闭浏览器前的即时状态采集
# ---------------------------------------------------------------------------
_HOOK_REGISTERED = False


async def _on_context_close(context: Any) -> None:
    if not _CAPTURE.get("armed") or _CAPTURE.get("result") is not None:
        return
    platform = str(_CAPTURE.get("platform") or "")
    title = str(_CAPTURE.get("title") or "")
    try:
        pages = [p for p in (getattr(context, "pages", []) or []) if not p.is_closed()]
    except Exception:  # noqa: BLE001
        return
    candidate_pages = []
    for page in pages:
        try:
            url = page.url or ""
        except Exception:  # noqa: BLE001
            url = ""
        if _url_matches(platform, url):
            candidate_pages.append(page)
    if not candidate_pages:
        return
    # 管理页/列表页可能需要一点时间把最新作品与状态渲染出来
    info = None
    for delay in (0.8, 1.2):
        await asyncio.sleep(delay)
        info = await _scan_pages(candidate_pages, title, platform)
        if info is not None:
            break
    if info is not None:
        _CAPTURE["result"] = info
        _CAPTURE["armed"] = False


def _ensure_hook() -> None:
    global _HOOK_REGISTERED
    if _HOOK_REGISTERED:
        return
    try:
        from browser_profiles import register_pre_close_hook

        register_pre_close_hook(_on_context_close)
        _HOOK_REGISTERED = True
    except Exception as exc:  # noqa: BLE001
        print(f"[publish-status] register pre-close hook failed: {exc}", file=sys.stderr)


def begin_capture(platform: str, title: str) -> None:
    _CAPTURE.update(armed=False, platform=platform, title=title or "", result=None)
    _ensure_hook()


def arm(platform: str, title: str) -> None:
    _CAPTURE.update(armed=True, platform=platform, title=title or "", result=None)


def finish_capture(platform: str) -> dict[str, Any]:
    _CAPTURE["armed"] = False
    info = _CAPTURE.get("result")
    if not info:
        info = {
            "state": "submitted",
            "label": _label_for("submitted", platform),
            "source": "default",
            "raw": [],
        }
    return {**info, "checkedAt": _now_iso()}


def draft_info() -> dict[str, Any]:
    return {
        "state": "draft",
        "label": _label_for("draft"),
        "source": "draft",
        "raw": [],
        "checkedAt": _now_iso(),
    }


# ---------------------------------------------------------------------------
# 已完成任务的状态回查
# ---------------------------------------------------------------------------
async def check_publish_status(
    platform: str,
    title: str,
    cookie_file: Path | str | None = None,
    headless: bool = True,
) -> dict[str, Any] | None:
    url = _MANAGE_URLS.get(platform)
    if not url:
        return None
    import patchright.async_api as pw_api  # type: ignore

    async with pw_api.async_playwright() as pw:
        browser = await pw.chromium.launch(
            headless=headless,
            channel="chromium",
            args=["--no-sandbox", "--disable-blink-features=AutomationControlled"],
        )
        context = None
        try:
            kwargs: dict[str, Any] = {"viewport": {"width": 1280, "height": 1400}}
            if cookie_file and Path(cookie_file).is_file():
                kwargs["storage_state"] = str(cookie_file)
            context = await browser.new_context(**kwargs)
            page = await context.new_page()
            await page.goto(url, wait_until="domcontentloaded", timeout=60000)
            await page.wait_for_timeout(3500)
            if await _page_requires_login(page, platform, page.url or ""):
                raise LoginRequiredError("登录态已失效，请重新扫码登录该账号")
            info = await _scan_page(page, title, platform)
            if info is None:
                await page.wait_for_timeout(2500)
                if await _page_requires_login(page, platform, page.url or ""):
                    raise LoginRequiredError("登录态已失效，请重新扫码登录该账号")
                info = await _scan_page(page, title, platform)
            if info is None:
                return None
            return {**info, "checkedAt": _now_iso()}
        finally:
            try:
                if context is not None:
                    await context.close()
            except Exception:  # noqa: BLE001
                pass
            try:
                await browser.close()
            except Exception:  # noqa: BLE001
                pass


__all__ = [
    "LoginRequiredError",
    "begin_capture",
    "arm",
    "finish_capture",
    "draft_info",
    "check_publish_status",
    "_page_requires_login",
]
