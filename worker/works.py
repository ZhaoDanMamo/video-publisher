"""账号作品资产读取与撤销/删除（复用账号持久化浏览器档案）。

支持平台（第一阶段）：
- 抖音：内容管理页 `/creator-micro/content/manage`，通过页面同源 fetch 调用
  `/janus/douyin/creator/pc/work_list` 获取作品；删除使用管理页卡片的「… / 更多」→ 删除 → 确认。
- 快手：作品管理页 `cp.kuaishou.com/article/manage/video?status=0`，拦截页面请求
  `/rest/cp/works/v2/video/pc/photo/list` 获取作品；删除优先勾选作品卡片复选框 → 批量删除 → 确认，
  否则走卡片「…」菜单 → 删除 → 确认。
- 视频号：内容管理页 `/platform/post/list`，拦截
  `/cgi-bin/mmfinderassistant-bin/post/post_list` 获取作品；删除走卡片菜单 → 删除 → 确认。

说明：各平台管理页 DOM 与文案可能改版，删除流程采用“按标题定位卡片 + 多重候选按钮 +
确认弹窗 + 删除后重新拉取列表核对”的保守策略；任一步无法确认都会抛错，不盲目重复删除。
微博资产管理与撤销暂未适配。
"""
from __future__ import annotations

import asyncio
import re
from datetime import datetime
from pathlib import Path
from typing import Any

MANAGE_URLS = {
    "douyin": "https://creator.douyin.com/creator-micro/content/manage",
    "kuaishou": "https://cp.kuaishou.com/article/manage/video?status=0",
    "tencent": "https://channels.weixin.qq.com/platform/post/list",
}

_DOUYIN_FETCH_JS = r"""
async (args) => {
  const [path, count] = args;
  const items = [];
  let maxCursor = 0;
  for (let round = 0; round < 3; round++) {
    const qs = new URLSearchParams({
      status: '0', count: String(count),
      max_cursor: String(maxCursor),
      scene: 'star_atlas',
      device_platform: 'android',
      cookie_enabled: 'true',
      aid: '1128', support_h265: '0',
    });
    const resp = await fetch(`${path}?${qs}`, { credentials: 'include' });
    if (!resp.ok) return { error: `http ${resp.status}` };
    const data = await resp.json();
    if (data.status_code !== 0) return { error: `status_code ${data.status_code}` };
    items.push(...(data.aweme_list || []));
    if (!data.has_more || items.length >= count) return { items };
    maxCursor = data.max_cursor || 0;
    if (!maxCursor) return { items };
  }
  return { items };
}
"""

_KS_DOM_ROWS_JS = r"""
() => {
  const rows = [];
  document.querySelectorAll('.video-item').forEach(item => {
    const titleEl = item.querySelector('.video-item__detail__row__title');
    const dateEl = item.querySelector('.video-item__detail__row__date');
    const coverImg = item.querySelector('.video-item__cover img, img');
    let cover = coverImg ? (coverImg.currentSrc || coverImg.src || coverImg.getAttribute('src') || '') : '';
    if (!cover) {
      const bgEl = item.querySelector('[style*="background-image"]');
      const bg = bgEl ? (bgEl.getAttribute('style') || '') : '';
      const match = /url\(["']?([^"')]+)["']?\)/.exec(bg);
      if (match) cover = match[1];
    }
    rows.push({
      title: titleEl ? (titleEl.textContent || '').trim() : '',
      time: dateEl ? (dateEl.textContent || '').trim() : '',
      isVideo: !!item.querySelector('.video-item__cover__duration'),
      cover: cover || '',
    });
  });
  return rows;
}
"""

_MARK_CARD_JS = r"""
(args) => {
  const rawTitle = (args && args.title) || "";
  const title = rawTitle.trim().replace(/\s+/g, " ");
  document.querySelectorAll('[data-vp-target]').forEach(el => el.removeAttribute('data-vp-target'));
  if (!title) return { error: "empty_title" };
  function visible(el) {
    if (!el) return false;
    try {
      if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
    } catch (e) {}
    const st = window.getComputedStyle(el);
    if (!st || st.display === "none" || st.visibility === "hidden" || Number(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  const shortTitle = title.slice(0, Math.min(14, title.length));
  const candidates = [];
  const nodes = document.querySelectorAll("a,div,span,p,h1,h2,h3,h4,li");
  for (const el of nodes) {
    if (!visible(el)) continue;
    const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
    if (!txt || txt.length > Math.max(140, title.length + 50)) continue;
    if (txt === title || txt.includes(title) || (shortTitle.length >= 5 && txt.includes(shortTitle))) {
      candidates.push({ el, len: txt.length });
    }
  }
  if (!candidates.length) return { error: "title_not_found" };
  candidates.sort((a, b) => a.len - b.len);
  const leaf = candidates[0].el;
  const cardHints = /(card|item|video-item|post|feed|list-item|row)/i;
  function findCard(el) {
    let cur = el.parentElement || el;
    let fallback = null;
    for (let depth = 0; cur && depth < 10; depth++, cur = cur.parentElement) {
      if (!cur || cur === document.body || cur === document.documentElement) break;
      const cls = String(cur.className || "");
      const tag = (cur.tagName || "").toLowerCase();
      const rect = cur.getBoundingClientRect();
      const interactive = cur.querySelectorAll ? cur.querySelectorAll("button,[role='button'],input[type='checkbox'],svg").length : 0;
      const textLen = ((cur.innerText || "") || "").length;
      if (tag !== "body" && rect.height > 0 && rect.height < window.innerHeight * 0.92 && interactive > 0) {
        if (cardHints.test(cls) && textLen < title.length * 5 + 520) return cur;
        if (!fallback && textLen < title.length * 4 + 420) fallback = cur;
      }
    }
    return fallback;
  }
  const card = findCard(leaf);
  if (!card) return { error: "card_not_found" };
  // 如果页面中另有一个不同卡片也完整包含同一标题，保守起见判为不唯一
  const sameTitleCards = new Set();
  const all = document.querySelectorAll("a,div,span,p,li");
  for (const el of all) {
    if (!visible(el)) continue;
    const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
    if (txt !== title) continue;
    const c = findCard(el);
    if (c) sameTitleCards.add(c);
  }
  if (sameTitleCards.size > 1) return { error: "title_ambiguous", count: sameTitleCards.size };
  card.setAttribute("data-vp-target", "1");
  return { ok: true, tag: card.tagName, cls: String(card.className || "").slice(0, 140) };
}
"""

_MARK_TRIGGERS_JS = r"""
() => {
  document.querySelectorAll('[data-vp-trigger]').forEach(e => e.removeAttribute('data-vp-trigger'));
  const card = document.querySelector('[data-vp-target="1"]');
  if (!card) return 0;
  function visible(el) {
    if (!el) return false;
    try {
      if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
    } catch (e) {}
    const st = window.getComputedStyle(el);
    if (!st || st.display === "none" || st.visibility === "hidden" || Number(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  const all = card.querySelectorAll(
    'button, [role="button"], [class*="more"], [class*="More"], [class*="operate"], [class*="Operate"], ' +
    '[class*="ellipsis"], [class*="dropdown"], [class*="Dropdown"], [class*="action"], svg'
  );
  const seen = new Set();
  const scored = [];
  for (const el of all) {
    if (seen.has(el)) continue;
    seen.add(el);
    if (!visible(el)) continue;
    const tag = (el.tagName || "").toLowerCase();
    const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
    const cls = typeof el.className === "string" ? el.className : (el.className && el.className.baseVal) || "";
    const aria = ((el.getAttribute("aria-label") || "") + " " + (el.getAttribute("title") || "")).trim();
    if (txt && ["删除","编辑","下载","分享","取消","确定","保存","预览"].some(x => txt === x)) continue;
    if (txt.length > 14) continue;
    let score = 99;
    if (/(more|More|operate|Operate|action|Action|ellipsis|dropdown|Dropdown)/.test(cls)) score = 1;
    else if (/更多|操作/.test(aria)) score = 1;
    else if (tag === "button" && (!txt || txt === "..." || txt === "…")) score = 2;
    else if (tag === "svg") score = 3;
    else if (tag === "button") score = 6;
    if (score === 99) continue;
    const r = el.getBoundingClientRect();
    scored.push({ el, score, top: r.top, left: r.left });
  }
  scored.sort((a, b) => a.score - b.score || b.top - a.top || b.left - a.left);
  const picked = [];
  for (const item of scored) {
    if (picked.some(p => p.contains(item.el) || item.el.contains(p))) continue;
    picked.push(item.el);
    if (picked.length >= 6) break;
  }
  picked.forEach((el, idx) => el.setAttribute("data-vp-trigger", String(idx)));
  return picked.length;
}
"""

_FIND_TEXT_JS = r"""
(args) => {
  const texts = args.texts || [];
  const rootSel = args.rootSel || "body";
  const excludeSel = args.excludeSel || "";
  const prefer = args.prefer || "";
  document.querySelectorAll('[data-vp-click]').forEach(e => e.removeAttribute('data-vp-click'));
  function visible(el) {
    if (!el) return false;
    try {
      if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
    } catch (e) {}
    const st = window.getComputedStyle(el);
    if (!st || st.display === "none" || st.visibility === "hidden" || Number(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  const roots = Array.from(document.querySelectorAll(rootSel)).filter(visible);
  if (!roots.length) return false;
  const excludes = excludeSel ? Array.from(document.querySelectorAll(excludeSel)) : [];
  let best = null;
  for (const root of roots) {
    const nodes = root.querySelectorAll("button, a, li, [role='menuitem'], [role='button'], span, div");
    for (const el of nodes) {
      if (!visible(el)) continue;
      if (excludes.some(ex => ex === el || ex.contains(el))) continue;
      const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
      if (!texts.includes(txt)) continue;
      const tag = (el.tagName || "").toLowerCase();
      let score = el.children.length === 0 ? 0 : 8;
      if (tag === "button") score -= 2;
      if (prefer && (el.getAttribute("class") || "").includes(prefer)) score -= 2;
      if (el.getAttribute("aria-disabled") === "true" || el.disabled) score += 5;
      score += txt.length * 0.01;
      if (!best || score < best.score) best = { el, score };
    }
  }
  if (!best) return false;
  best.el.setAttribute("data-vp-click", "1");
  return true;
}
"""

_FIND_CONFIRM_JS = r"""
(args) => {
  const texts = args.texts || ["确认删除", "删除", "确定", "确认"];
  const prefer = args.prefer || "";
  document.querySelectorAll('[data-vp-confirm]').forEach(e => e.removeAttribute('data-vp-confirm'));
  function visible(el) {
    if (!el) return false;
    try {
      if (el.checkVisibility && !el.checkVisibility({ checkOpacity: true, checkVisibilityCSS: true })) return false;
    } catch (e) {}
    const st = window.getComputedStyle(el);
    if (!st || st.display === "none" || st.visibility === "hidden" || Number(st.opacity) === 0) return false;
    const r = el.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  const dialogs = Array.from(document.querySelectorAll(
    '[role="dialog"], .semi-modal, .ant-modal, [class*="modal"], [class*="Modal"], [class*="dialog"], [class*="Dialog"], [class*="confirm"], [class*="Confirm"]'
  )).filter(visible);
  let best = null;
  for (const dialog of dialogs) {
    const nodes = dialog.querySelectorAll("button, [role='button'], span, div");
    for (const el of nodes) {
      if (!visible(el)) continue;
      const txt = (el.innerText || "").replace(/\s+/g, " ").trim();
      if (!texts.includes(txt)) continue;
      const tag = (el.tagName || "").toLowerCase();
      let score = el.children.length === 0 ? 0 : 6;
      if (tag === "button") score -= 2;
      if (prefer && (el.getAttribute("class") || "").includes(prefer)) score -= 2;
      if (el.disabled || el.getAttribute("aria-disabled") === "true") score += 8;
      if (!best || score < best.score) best = { el, score };
    }
  }
  if (!best) return false;
  best.el.setAttribute("data-vp-confirm", "1");
  return true;
}
"""


def _now_iso() -> str:
    return datetime.now().astimezone().isoformat(timespec="seconds")


def _fmt_epoch(ts: Any) -> str:
    if not isinstance(ts, (int, float)) or ts <= 0:
        return ""
    try:
        return datetime.fromtimestamp(int(ts)).strftime("%Y-%m-%d %H:%M")
    except (ValueError, OSError, OverflowError):
        return ""


def _normalize_cover_url(value: Any) -> str:
    if not isinstance(value, str):
        return ""
    url = value.strip()
    if url.startswith("//"):
        url = "https:" + url
    if url.startswith("http://") or url.startswith("https://"):
        return url
    return ""


def _first_url_in(value: Any, depth: int = 0) -> str:
    if depth > 4:
        return ""
    if isinstance(value, str):
        return _normalize_cover_url(value)
    if isinstance(value, list):
        for item in value[:8]:
            url = _first_url_in(item, depth + 1)
            if url:
                return url
        return ""
    if isinstance(value, dict):
        for key in (
            "url_list",
            "urlList",
            "url",
            "Url",
            "URL",
            "src",
            "srcUrl",
            "uri",
            "download_url",
            "downloadUrl",
        ):
            if key in value:
                url = _first_url_in(value.get(key), depth + 1)
                if url:
                    return url
        for nested in value.values():
            url = _first_url_in(nested, depth + 1)
            if url:
                return url
    return ""


def _extract_cover_url(item: Any) -> str:
    """从各平台作品 JSON 中尽量提取封面 URL（不假设单一字段名，兼容平台改版）。

    抖音: video.cover.url_list[0]；快手: coverUrls[0].url / coverUrl；
    视频号: objectDesc.media[0].coverUrl / thumbUrl。
    """
    if not isinstance(item, (dict, list)):
        return ""

    def walk(node: Any, depth: int) -> str:
        if depth > 7:
            return ""
        if isinstance(node, dict):
            for key, val in node.items():
                lk = str(key).lower().replace("-", "_")
                if "cover" in lk or "thumb" in lk or "poster" in lk:
                    url = _first_url_in(val)
                    if url:
                        return url
            for val in node.values():
                if isinstance(val, (dict, list)):
                    url = walk(val, depth + 1)
                    if url:
                        return url
        elif isinstance(node, list):
            for val in node[:10]:
                url = walk(val, depth + 1)
                if url:
                    return url
        return ""

    return walk(item, 0)


def _parse_douyin_items(items: Any, limit: int = 30) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for item in items or []:
        if not isinstance(item, dict):
            continue
        aweme_id = str(item.get("aweme_id") or "").strip()
        if not aweme_id:
            continue
        is_image = bool(item.get("images")) or item.get("aweme_type") in (2, 68)
        if is_image:
            continue
        title = str(item.get("item_title") or item.get("desc") or "").strip()
        rows.append(
            {
                "workId": aweme_id,
                "title": title,
                "publishTime": _fmt_epoch(item.get("create_time")),
                "url": f"https://www.douyin.com/video/{aweme_id}",
                "coverUrl": _extract_cover_url(item),
                "workType": "video",
                "status": "",
                "statusState": "",
            }
        )
        if len(rows) >= limit:
            break
    return rows


def _parse_kuaishou_items(items: Any, limit: int = 30) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for item in items or []:
        if not isinstance(item, dict):
            continue
        is_video = bool(item.get("showDuration")) or bool(item.get("durationSecond"))
        if not is_video:
            continue
        work_id = str(item.get("workId") or item.get("photoId") or "").strip()
        upload_ms = item.get("uploadTime")
        publish_time = ""
        if isinstance(upload_ms, (int, float)) and upload_ms > 0:
            try:
                publish_time = datetime.fromtimestamp(int(upload_ms) / 1000).strftime("%Y-%m-%d %H:%M")
            except (ValueError, OSError, OverflowError):
                publish_time = ""
        title = str(item.get("title") or item.get("caption") or "").strip()
        rows.append(
            {
                "workId": work_id,
                "title": title,
                "publishTime": publish_time,
                "url": f"https://www.kuaishou.com/short-video/{work_id}" if work_id else "",
                "coverUrl": _extract_cover_url(item),
                "workType": "video",
                "status": "",
                "statusState": "",
            }
        )
        if len(rows) >= limit:
            break
    return rows


def _parse_tencent_items(items: Any, limit: int = 30) -> list[dict[str, Any]]:
    rows: list[dict[str, Any]] = []
    for item in items or []:
        if not isinstance(item, dict):
            continue
        work_id = str(item.get("objectId") or "").strip()
        if not work_id:
            continue
        desc = item.get("desc")
        title = ""
        if isinstance(desc, dict):
            title = re.sub(r"\s+", " ", str(desc.get("description") or "")).strip()[:120]
        rows.append(
            {
                "workId": work_id,
                "title": title,
                "publishTime": _fmt_epoch(item.get("createTime")),
                "url": "",
                "coverUrl": _extract_cover_url(item),
                "workType": "video",
                "status": "",
                "statusState": "",
            }
        )
        if len(rows) >= limit:
            break
    return rows


async def _open_session(headless: bool, cookie_file: Path | str | None):
    import patchright.async_api as pw_api  # type: ignore

    pw = await pw_api.async_playwright().start()
    browser = await pw.chromium.launch(
        headless=headless,
        channel="chromium",
        args=["--no-sandbox", "--disable-blink-features=AutomationControlled"],
    )
    kwargs: dict[str, Any] = {"viewport": {"width": 1280, "height": 1100}}
    if cookie_file and Path(cookie_file).is_file():
        kwargs["storage_state"] = str(cookie_file)
    context = await browser.new_context(**kwargs)
    page = await context.new_page()
    return pw, browser, context, page


async def _close_session(pw: Any, browser: Any, context: Any) -> None:
    if context is not None:
        try:
            await context.close()
        except Exception:  # noqa: BLE001
            pass
    if browser is not None:
        try:
            await browser.close()
        except Exception:  # noqa: BLE001
            pass
    if pw is not None:
        try:
            await pw.stop()
        except Exception:  # noqa: BLE001
            pass


async def _attach_statuses(page: Any, platform: str, works: list[dict[str, Any]]) -> None:
    try:
        from publish_status import _scan_page
    except Exception:  # noqa: BLE001
        return
    for item in works[:12]:
        title = item.get("title") or ""
        if not title:
            continue
        try:
            info = await _scan_page(page, title, platform)
        except Exception:  # noqa: BLE001
            info = None
        if info:
            item["statusState"] = info.get("state") or ""
            item["status"] = info.get("label") or ""


async def _list_douyin(page: Any, limit: int) -> list[dict[str, Any]]:
    await page.goto(MANAGE_URLS["douyin"], wait_until="domcontentloaded", timeout=60000)
    await page.wait_for_timeout(2400)
    if "content/manage" not in (page.url or ""):
        raise RuntimeError("登录态已失效或页面跳转异常，请重新扫码登录该账号")
    raw = await page.evaluate(_DOUYIN_FETCH_JS, ["/janus/douyin/creator/pc/work_list", max(20, limit)])
    if not isinstance(raw, dict) or raw.get("error"):
        raise RuntimeError(f"读取抖音作品列表失败：{raw}")
    works = _parse_douyin_items(raw.get("items") or [], limit)
    await _attach_statuses(page, "douyin", works)
    return works


async def _list_kuaishou(page: Any, limit: int) -> list[dict[str, Any]]:
    captured: list[Any] = []
    got = asyncio.Event()

    async def _on_response(resp: Any) -> None:
        try:
            if "/rest/cp/works/v2/video/pc/photo/list" not in (resp.url or ""):
                return
            payload = await resp.json()
            items = ((payload or {}).get("data") or {}).get("list") or []
            if isinstance(items, list):
                captured.extend(items)
                got.set()
        except Exception:  # noqa: BLE001
            pass

    page.on("response", _on_response)
    await page.goto(MANAGE_URLS["kuaishou"], wait_until="domcontentloaded", timeout=60000)
    await page.wait_for_timeout(800)
    if "cp.kuaishou.com" not in (page.url or ""):
        raise RuntimeError("登录态已失效或页面跳转异常，请重新扫码登录该账号")
    try:
        await asyncio.wait_for(got.wait(), timeout=10)
    except asyncio.TimeoutError:
        await page.wait_for_timeout(2500)
    if captured:
        works = _parse_kuaishou_items(captured, limit)
    else:
        raw_rows = await page.evaluate(_KS_DOM_ROWS_JS)
        works = []
        for row in raw_rows or []:
            if not isinstance(row, dict) or not row.get("isVideo"):
                continue
            title = str(row.get("title") or "").strip()
            if not title:
                continue
            works.append(
                {
                    "workId": "",
                    "title": title,
                    "publishTime": str(row.get("time") or ""),
                    "url": "",
                    "coverUrl": _normalize_cover_url(row.get("cover") or ""),
                    "workType": "video",
                    "status": "",
                    "statusState": "",
                }
            )
            if len(works) >= limit:
                break
    await _attach_statuses(page, "kuaishou", works)
    return works


async def _list_tencent(page: Any, limit: int) -> list[dict[str, Any]]:
    captured: list[Any] = []
    got = asyncio.Event()

    async def _on_response(resp: Any) -> None:
        try:
            if "mmfinderassistant-bin/post/post_list" not in (resp.url or ""):
                return
            body = await resp.json()
            if isinstance(body, dict) and body.get("errCode") == 0:
                items = ((body.get("data") or {}).get("list")) or []
                if isinstance(items, list):
                    captured.extend(items)
                got.set()
        except Exception:  # noqa: BLE001
            pass

    page.on("response", _on_response)
    for _attempt in range(2):
        captured.clear()
        got.clear()
        await page.goto(MANAGE_URLS["tencent"], wait_until="domcontentloaded", timeout=60000)
        url = (page.url or "").lower()
        if "login.html" in url or "login" in url and "channels.weixin.qq.com" in url and "post/list" not in url:
            raise RuntimeError("登录态已失效或页面跳转登录页，请重新扫码登录该账号")
        try:
            await asyncio.wait_for(got.wait(), timeout=12)
            break
        except asyncio.TimeoutError:
            await page.wait_for_timeout(1500)
            if captured:
                break
    works = _parse_tencent_items(captured, limit)
    await _attach_statuses(page, "tencent", works)
    return works


async def _list_platform(page: Any, platform: str, limit: int = 30) -> list[dict[str, Any]]:
    if platform == "douyin":
        return await _list_douyin(page, limit)
    if platform == "kuaishou":
        return await _list_kuaishou(page, limit)
    if platform == "tencent":
        return await _list_tencent(page, limit)
    raise RuntimeError(f"不支持的平台：{platform}")


async def list_works(
    platform: str,
    headless: bool = True,
    cookie_file: Path | str | None = None,
    limit: int = 30,
) -> list[dict[str, Any]]:
    if platform not in MANAGE_URLS:
        raise RuntimeError("当前平台作品管理暂未适配")
    pw = browser = context = page = None
    try:
        pw, browser, context, page = await _open_session(headless, cookie_file)
        return await _list_platform(page, platform, limit)
    finally:
        await _close_session(pw, browser, context)


# ---------------------------------------------------------------------------
# 删除 / 撤销发布
# ---------------------------------------------------------------------------
async def _mark_card(page: Any, title: str) -> None:
    res = await page.evaluate(_MARK_CARD_JS, {"title": title})
    if not isinstance(res, dict):
        raise RuntimeError("页面结构异常，无法定位目标作品")
    if res.get("error") == "title_not_found":
        raise RuntimeError("未在作品列表中找到该标题的作品（可能标题被截断或列表尚未加载）")
    if res.get("error") == "title_ambiguous":
        raise RuntimeError("存在多个同名作品，无法安全自动删除；请到平台后台手动确认删除")
    if res.get("error") or not res.get("ok"):
        raise RuntimeError(f"未找到目标作品卡片：{res.get('error') or 'unknown'}")


async def _find_visible_text(
    page: Any,
    texts: list[str],
    root_sel: str = "body",
    exclude_sel: str = "",
    prefer: str = "",
) -> bool:
    found = await page.evaluate(
        _FIND_TEXT_JS,
        {"texts": texts, "rootSel": root_sel, "excludeSel": exclude_sel, "prefer": prefer},
    )
    return bool(found)


async def _click_marked(page: Any, attr: str = "data-vp-click") -> None:
    loc = page.locator(f"[{attr}]").first
    try:
        await loc.scroll_into_view_if_needed(timeout=3000)
    except Exception:  # noqa: BLE001
        pass
    try:
        await loc.click(timeout=5000)
    except Exception:  # noqa: BLE001
        await loc.click(timeout=5000, force=True)


async def _click_confirm_if_present(page: Any) -> bool:
    await page.wait_for_timeout(650)
    for attempt in range(3):
        found = await page.evaluate(
            _FIND_CONFIRM_JS,
            {"texts": ["确认删除", "删除", "确定", "确认", "仍要删除"], "prefer": "danger"},
        )
        if found:
            try:
                await _click_marked(page, "data-vp-confirm")
                return True
            except Exception:  # noqa: BLE001
                pass
        await page.wait_for_timeout(500)
    return False


async def _click_menu_delete(page: Any) -> bool:
    # 在全局可见元素中查找「删除」（点击触发器后新出现的菜单项/按钮）
    for texts in (["删除"], ["删除作品"]):
        if await _find_visible_text(page, texts, "body", prefer="danger"):
            await _click_marked(page)
            return True
    return False


async def _try_generic_delete(page: Any) -> bool:
    # 1) 卡片内直接有「删除」按钮/链接
    if await _find_visible_text(page, ["删除", "删除作品"], "[data-vp-target='1']", prefer="danger"):
        await _click_marked(page)
        return True
    # 2) 卡片内「… / 更多 / 操作」等触发器 → 菜单「删除」
    trigger_count = await page.evaluate(_MARK_TRIGGERS_JS)
    if not trigger_count:
        return False
    for idx in range(int(trigger_count)):
        await page.evaluate(_MARK_TRIGGERS_JS)
        loc = page.locator(f"[data-vp-trigger='{idx}']").first
        try:
            if not await loc.count():
                continue
            try:
                await loc.scroll_into_view_if_needed(timeout=2000)
            except Exception:  # noqa: BLE001
                pass
            try:
                await loc.hover(timeout=2000)
            except Exception:  # noqa: BLE001
                pass
            await loc.click(timeout=4000)
            await page.wait_for_timeout(500)
            if await _click_menu_delete(page):
                return True
        except Exception:  # noqa: BLE001
            pass
        try:
            await page.keyboard.press("Escape")
        except Exception:  # noqa: BLE001
            pass
        await page.wait_for_timeout(250)
    return False


async def _try_kuaishou_checkbox_delete(page: Any) -> bool:
    card = page.locator("[data-vp-target='1']").first
    checkbox = card.locator("input[type='checkbox']").first
    try:
        if not await checkbox.count():
            return False
        try:
            await checkbox.check(force=True, timeout=3000)
        except Exception:  # noqa: BLE001
            await checkbox.click(force=True, timeout=3000)
        await page.wait_for_timeout(500)
        ok = await _find_visible_text(page, ["删除", "删除作品"], "body", exclude_sel="[data-vp-target='1']", prefer="danger")
        if not ok:
            try:
                await checkbox.uncheck(force=True, timeout=2000)
            except Exception:  # noqa: BLE001
                pass
            return False
        await _click_marked(page)
        return True
    except Exception:  # noqa: BLE001
        return False


async def _verify_absent(page: Any, platform: str, title: str, work_id: str) -> None:
    await page.wait_for_timeout(2200)
    try:
        works = await _list_platform(page, platform, 30)
    except Exception as exc:  # noqa: BLE001
        raise RuntimeError(f"已执行删除操作，但无法刷新列表确认结果：{exc}") from exc
    norm_title = title.strip()
    remaining = [
        w
        for w in works
        if (work_id and w.get("workId") == work_id) or (norm_title and (w.get("title") or "").strip() == norm_title)
    ]
    if remaining:
        raise RuntimeError(
            "删除操作已尝试执行，但刷新作品列表后目标作品仍存在；请到平台后台确认（未重复删除）"
        )


async def delete_work(
    platform: str,
    title: str,
    work_id: str = "",
    headless: bool = True,
    cookie_file: Path | str | None = None,
) -> dict[str, Any]:
    if platform not in MANAGE_URLS:
        raise RuntimeError("当前平台作品管理暂未适配")
    title = (title or "").strip()
    if not title:
        raise RuntimeError("缺少作品标题，无法安全定位要删除的作品")
    pw = browser = context = page = None
    try:
        pw, browser, context, page = await _open_session(headless, cookie_file)
        await page.goto(MANAGE_URLS[platform], wait_until="domcontentloaded", timeout=60000)
        await page.wait_for_timeout(2600)
        url = (page.url or "").lower()
        if platform == "douyin" and "content/manage" not in url:
            raise RuntimeError("登录态已失效或页面跳转异常，请重新扫码登录该账号")
        if platform == "kuaishou" and "cp.kuaishou.com" not in url:
            raise RuntimeError("登录态已失效或页面跳转异常，请重新扫码登录该账号")
        if platform == "tencent" and ("login" in url or "post/list" not in url):
            raise RuntimeError("登录态已失效或页面跳转异常，请重新扫码登录该账号")

        # 部分列表加载较慢，定位失败时重试一次
        last_error: Exception | None = None
        for _attempt in range(2):
            try:
                await _mark_card(page, title)
                last_error = None
                break
            except Exception as exc:  # noqa: BLE001
                last_error = exc
                await page.wait_for_timeout(1800)
        if last_error is not None:
            raise last_error

        opened_confirm = False
        if platform == "kuaishou":
            opened_confirm = await _try_kuaishou_checkbox_delete(page)
        if not opened_confirm:
            opened_confirm = await _try_generic_delete(page)
        if not opened_confirm:
            raise RuntimeError(
                "未能定位到该作品的删除操作入口（平台管理页可能已改版，请在平台后台手动删除）"
            )
        if not await _click_confirm_if_present(page):
            raise RuntimeError("已触发删除但未找到确认弹窗（请到平台后台确认是否已删除）")
        await _verify_absent(page, platform, title, work_id)
        return {"deleted": True, "workId": work_id, "title": title, "checkedAt": _now_iso()}
    finally:
        await _close_session(pw, browser, context)


__all__ = ["list_works", "delete_work"]
