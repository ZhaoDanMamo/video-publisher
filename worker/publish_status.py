"""发布后平台状态回显：审核中 / 已发布 / 未通过 / 已提交等。

平台提交成功不等于作品已经公开：抖音、快手、视频号、微博等通常会进入审核或转码流程。
本模块做两件事：
1. 发布流程关闭浏览器前（通过 browser_profiles 的 pre-close 钩子）扫描发布页/管理页
   的可见状态文本，拿到平台当下状态；
2. 为已完成任务提供 `status` 回查：重新打开平台作品管理页，定位目标作品并读取
   其当前状态（抖音 / 快手 / 视频号；微博暂不支持自动回查）。

定位策略：
- 有标题时按标题定位作品卡片（与旧版一致，避免误读其他作品状态）；
- 无标题时（产品侧标题选填）：快手用 `.video-item` 卡片 + 发布时间匹配目标作品，
  其它平台用 Playwright 定位器（可穿透视频号 WUJIE 的 open shadow DOM）优先按描述
  定位，其次取列表最上方（最新）作品的状态。
"""
from __future__ import annotations

import asyncio
import re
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

_STATUS_KEYWORDS: list[tuple[str, list[str]]] = [
    (
        "failed",
        [
            "审核未通过",
            "审核不通过",
            "审核失败",
            "未通过审核",
            "未通过",
            "审核驳回",
            "发布失败",
            "违规下架",
            "已下架",
        ],
    ),
    (
        "reviewing",
        [
            "审核中",
            "待审核",
            "审核队列",
            "转码中",
            "处理中",
            "待发布",
            "将在转码后发布",
            "发布中",
            "等待审核",
        ],
    ),
    ("published", ["已发布", "已发表", "审核通过", "已推荐", "发布通过", "已公开"]),
]
_STATUS_TEXT_RE = re.compile(
    "|".join(re.escape(word) for _, words in _STATUS_KEYWORDS for word in words)
)

_TENCENT_LOGIN_TEXT_RE = re.compile(
    "|".join(
        re.escape(h)
        for h in ("登录视频号助手", "微信快捷登录", "使用其他头像、昵称或账号", "请使用微信扫码登录")
    )
)

_CAPTURE = {"armed": False, "platform": "", "title": "", "caption": "", "result": None}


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
    # 视频号已登录页面可能残留离屏二维码节点，不使用通用 .qrcode 选择器，改以登录容器 + 文案判定。
    "tencent": [
        ".login-view",
        ".login-qrcode-wrap",
        "iframe[src*='open.weixin.qq.com/connect/qrconnect']",
        "iframe[src*='qrconnect']",
    ],
}

_LOGIN_TEXT_HINTS = {
    "tencent": ("登录视频号助手", "微信快捷登录", "使用其他头像、昵称或账号", "请使用微信扫码登录"),
}


async def _page_requires_login(page: Any, platform: str, url: str | None = None) -> bool:
    current = str(url if url is not None else (getattr(page, "url", "") or "")).lower()
    if any(token in current for token in ("/login", "login.html", "passport", "/newlogin", "/signin")):
        return True
    hints = _LOGIN_TEXT_HINTS.get(platform) or ()
    if hints:
        if platform == "tencent":
            # 视频号页面使用定位器（可穿透 open shadow DOM + 判断可见性）
            try:
                loc = page.get_by_text(_TENCENT_LOGIN_TEXT_RE)
                total = await loc.count()
                for i in range(min(total, 6)):
                    if await loc.nth(i).is_visible():
                        return True
            except Exception:  # noqa: BLE001
                pass
        else:
            try:
                text = await page.inner_text("body")
                if any(hint in text for hint in hints):
                    return True
            except Exception:  # noqa: BLE001
                pass
    selectors = _LOGIN_SELECTORS.get(platform) or []
    if not selectors:
        return False
    if platform == "tencent":
        for sel in selectors:
            try:
                if await page.locator(sel).first.is_visible():
                    return True
            except Exception:  # noqa: BLE001
                continue
        return False
    try:
        return bool(await page.evaluate(_LOGIN_PROMPT_JS, {"selectors": selectors}))
    except Exception:  # noqa: BLE001
        return False


_INSPECT_JS = r"""
(el) => {
  function visible(e) {
    try {
      if (e.checkVisibility && !e.checkVisibility({checkOpacity: true, checkVisibilityCSS: true})) return false;
    } catch (err) {}
    try {
      const st = getComputedStyle(e);
      if (!st || st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false;
    } catch (err) {}
    const r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  if (!visible(el)) return null;
  const rect = el.getBoundingClientRect();
  const text = (el.innerText || '').replace(/\s+/g, ' ').trim();
  let inChrome = false, inTab = false, depth = 0;
  let cur = el;
  while (cur && depth < 30) {
    const tag = String(cur.tagName || '').toLowerCase();
    let role = '';
    try { role = String((cur.getAttribute && cur.getAttribute('role')) || '').toLowerCase(); } catch (err) {}
    let cls = '';
    try { cls = typeof cur.className === 'string' ? cur.className : String((cur.getAttribute && cur.getAttribute('class')) || ''); } catch (err) {}
    const id = String(cur.id || '');
    if (['nav','aside','header','footer'].includes(tag) || ['navigation','complementary','banner','contentinfo'].includes(role)) {
      inChrome = true;
    }
    if (['tab','menuitem','option','tablist'].includes(role) ||
        /(^|[\s_-])(tab|tabs|tablist|filter|filters|dropdown|select|menu|menuitem|pagination|sidebar|sider|breadcrumb|nav|navbar|header|footer)/i.test(cls + ' ' + id)) {
      inTab = true;
    }
    depth++;
    if (cur.parentElement) { cur = cur.parentElement; continue; }
    let root = null;
    try { root = cur.getRootNode && cur.getRootNode(); } catch (err) {}
    cur = (root && root.host) ? root.host : null;
  }
  return { text, top: rect.top, left: rect.left, width: rect.width, height: rect.height, inChrome, inTab };
}
"""

_FIND_NEAR_JS = r"""
(el, args) => {
  const keywords = (args && args.keywords) || [];
  const norm = s => (s || '').replace(/\s+/g, ' ').trim();
  function visible(e) {
    try {
      if (e.checkVisibility && !e.checkVisibility({checkOpacity: true, checkVisibilityCSS: true})) return false;
    } catch (err) {}
    try {
      const st = getComputedStyle(e);
      if (!st || st.display === 'none' || st.visibility === 'hidden' || Number(st.opacity) === 0) return false;
    } catch (err) {}
    const r = e.getBoundingClientRect();
    return r.width > 0 && r.height > 0;
  }
  function classify(text) {
    const t = norm(text);
    if (!t || t.length > 24) return null;
    for (const pair of keywords) {
      for (const word of pair[1]) {
        if (t.includes(word)) return { state: pair[0], word };
      }
    }
    return null;
  }
  let cur = el;
  for (let depth = 0; cur && depth < 10; depth++) {
    let nodes = [];
    try { nodes = cur.querySelectorAll ? cur.querySelectorAll('span,div,p,em,strong,i,b,button,label') : []; } catch (err) {}
    for (const n of nodes) {
      if (n === el) continue;
      if (!visible(n)) continue;
      const txt = norm(n.innerText);
      if (!txt || txt.length > 18) continue;
      const c = classify(txt);
      if (c) return { state: c.state, word: c.word, snippet: txt };
    }
    if (cur.parentElement) {
      cur = cur.parentElement;
    } else {
      let root = null;
      try { root = cur.getRootNode && cur.getRootNode(); } catch (err) {}
      cur = (root && root.host) ? root.host : null;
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
    if snippet and str(snippet) not in raw_words and len(raw_words) < 5:
        raw_words.append(str(snippet)[:80])
    return {
        "state": state,
        "label": _label_for(state, platform),
        "source": raw.get("source") or "unknown",
        "raw": raw_words[:5],
    }


def _classify_status(text: str, max_len: int = 24) -> tuple[str, str] | None:
    t = re.sub(r"\s+", " ", text or "").strip()
    if not t or len(t) > max_len:
        return None
    for state, words in _STATUS_KEYWORDS:
        for word in words:
            if word in t:
                return state, word
    return None


def _classify_long_text(text: str) -> tuple[str, str] | None:
    norm = re.sub(r"\s+", " ", text or "").strip()
    for state, words in _STATUS_KEYWORDS:
        for word in words:
            if word in norm:
                return state, word
    return None


def _norm_text(text: str) -> str:
    return re.sub(r"\s+", " ", text or "").strip()


def _title_matches_text(text: str, title: str) -> bool:
    t = _norm_text(text)
    full = _norm_text(title)
    if not t or not full:
        return False
    if t == full or full in t:
        return True
    short = full[:10]
    return len(short) >= 4 and short in t


def _parse_card_datetime(text: str) -> datetime | None:
    m = re.search(r"(\d{4})-(\d{1,2})-(\d{1,2})(?:[ T](\d{1,2}):(\d{2}))?", text or "")
    if not m:
        return None
    try:
        return datetime(
            int(m.group(1)),
            int(m.group(2)),
            int(m.group(3)),
            int(m.group(4) or 0),
            int(m.group(5) or 0),
        )
    except ValueError:
        return None


def _parse_published_at(published_at: str) -> datetime | None:
    raw = (published_at or "").strip()
    if not raw:
        return None
    try:
        dt = datetime.fromisoformat(raw.replace("Z", "+00:00"))
    except ValueError:
        return _parse_card_datetime(raw)
    if dt.tzinfo is not None:
        dt = dt.astimezone().replace(tzinfo=None)
    return dt


async def _first_text(locator: Any) -> str:
    try:
        if await locator.count() == 0:
            return ""
        return _norm_text(await locator.first.inner_text(timeout=800))
    except Exception:  # noqa: BLE001
        return ""


async def _collect_status_hits(page: Any) -> list[dict[str, Any]]:
    """用 Playwright 定位器收集页面上所有可见的短状态文本（可穿透 open shadow DOM）。"""
    try:
        loc = page.get_by_text(_STATUS_TEXT_RE)
        total = await loc.count()
    except Exception:  # noqa: BLE001
        return []
    hits: list[dict[str, Any]] = []
    seen: set[tuple[int, int, str]] = set()
    for i in range(min(total, 80)):
        el = loc.nth(i)
        try:
            if not await el.is_visible():
                continue
            info = await el.evaluate(_INSPECT_JS)
        except Exception:  # noqa: BLE001
            continue
        if not isinstance(info, dict):
            continue
        text = str(info.get("text") or "")
        classified = _classify_status(text)
        if classified is None:
            continue
        top = float(info.get("top") or 0)
        left = float(info.get("left") or 0)
        key = (round(top), round(left), text)
        if key in seen:
            continue
        seen.add(key)
        hits.append(
            {
                "state": classified[0],
                "word": classified[1],
                "text": text,
                "top": top,
                "left": left,
                "inChrome": bool(info.get("inChrome")),
                "inTab": bool(info.get("inTab")),
            }
        )
    return hits


async def _find_near_status(
    page: Any, target_text: str, hits: list[dict[str, Any]]
) -> dict[str, Any] | None:
    """在标题/描述文本所在的同一作品卡片内查找状态文本。"""
    target_norm = _norm_text(target_text)
    if not target_norm:
        return None
    snippet = target_norm[:12]
    try:
        loc = page.get_by_text(snippet, exact=False)
        total = await loc.count()
    except Exception:  # noqa: BLE001
        total = 0
    # 优先最短（最贴近标题本身）的可见匹配元素
    candidates: list[tuple[int, Any, dict[str, Any]]] = []
    for i in range(min(total, 10)):
        el = loc.nth(i)
        try:
            if not await el.is_visible():
                continue
            info = await el.evaluate(_INSPECT_JS)
        except Exception:  # noqa: BLE001
            continue
        if not isinstance(info, dict) or info.get("inChrome"):
            continue
        text = str(info.get("text") or "")
        if snippet not in text:
            continue
        candidates.append((len(text), el, info))
    candidates.sort(key=lambda item: item[0])
    for _, el, _ in candidates[:4]:
        handle = None
        try:
            handle = await el.element_handle()
            if handle is None:
                continue
            near = await handle.evaluate(_FIND_NEAR_JS, {"keywords": _STATUS_KEYWORDS})
        except Exception:  # noqa: BLE001
            near = None
        finally:
            if handle is not None:
                try:
                    await handle.dispose()
                except Exception:  # noqa: BLE001
                    pass
        if isinstance(near, dict) and near.get("state"):
            return {
                "state": str(near.get("state")),
                "word": str(near.get("word") or ""),
                "snippet": str(near.get("snippet") or "")[:80],
            }
    # 兜底：按坐标找离目标文本最近的状态文本
    near_hits = [h for h in hits if not h["inChrome"] and not h["inTab"]]
    if not near_hits:
        near_hits = [h for h in hits if not h["inChrome"]]
    if not near_hits or not candidates:
        return None
    best_hit = None
    best_score: float | None = None
    for _, _, box in candidates[:3]:
        for h in near_hits:
            dy = h["top"] - box["top"]
            dx = h["left"] - box["left"]
            if dy < -120 or dy > 280 or abs(dx) > 700:
                continue
            score = abs(dy) + abs(dx) * 0.25
            if best_score is None or score < best_score:
                best_score = score
                best_hit = h
    if best_hit is None:
        return None
    return {
        "state": best_hit["state"],
        "word": best_hit["word"],
        "snippet": str(best_hit["text"])[:80],
    }


def _pick_generic_newest(hits: list[dict[str, Any]]) -> dict[str, Any] | None:
    """无标题且无描述可匹配时：列表按发布时间倒序，取内容区最上方（最新）作品的状态。"""
    picks = [h for h in hits if not h["inChrome"] and not h["inTab"]]
    if not picks:
        picks = [h for h in hits if not h["inChrome"]]
    if not picks:
        return None
    picks.sort(key=lambda h: (round(h["top"]), round(h["left"])))
    hit = picks[0]
    return {"state": hit["state"], "word": hit["word"], "snippet": str(hit["text"])[:80]}


async def _scan_kuaishou_cards(
    page: Any, title: str, caption: str, published_at: str
) -> dict[str, Any] | None:
    """快手作品管理页：按 `.video-item` 卡片读取状态；无标题时按发布时间/最新作品定位。"""
    cards = page.locator(".video-item")
    try:
        total = await cards.count()
    except Exception:  # noqa: BLE001
        return None
    if total == 0:
        return None
    entries: list[dict[str, Any]] = []
    for i in range(min(total, 30)):
        card = cards.nth(i)
        try:
            if not await card.is_visible():
                continue
            status_text = await _first_text(card.locator(".video-item__detail__row__status"))
            date_text = await _first_text(card.locator(".video-item__detail__row__date"))
            title_text = await _first_text(card.locator(".video-item__detail__row__title"))
            classified = _classify_status(status_text)
            if classified is None:
                card_text = _norm_text(await card.inner_text(timeout=1000))
                classified = _classify_long_text(card_text)
            else:
                card_text = ""
            if classified is None:
                continue
            entries.append(
                {
                    "state": classified[0],
                    "word": classified[1],
                    "text": status_text or classified[1],
                    "date": date_text,
                    "title": title_text,
                    "cardText": card_text,
                }
            )
        except Exception:  # noqa: BLE001
            continue
    if not entries:
        return None
    dated = [(e, _parse_card_datetime(e.get("date") or "")) for e in entries]
    dated = [(e, dt) for e, dt in dated if dt is not None]
    target = None
    source = ""
    if title.strip():
        target = next(
            (e for e in entries if _title_matches_text(e["title"] + " " + e["cardText"], title)),
            None,
        )
        if target is None:
            return None
        source = "title"
    else:
        target_dt = _parse_published_at(published_at)
        if dated:
            if target_dt is not None:
                best_e, best_dt = min(
                    dated, key=lambda pair: abs((pair[1] - target_dt).total_seconds())
                )
                if abs((best_dt - target_dt).total_seconds()) <= 24 * 3600:
                    target = best_e
                    source = "published_at"
            else:
                target = dated[0][0]
                source = "latest"
        if target is None and caption.strip():
            target = next(
                (
                    e
                    for e in entries
                    if _title_matches_text(e["title"] + " " + e["cardText"], caption)
                ),
                None,
            )
            if target is not None:
                source = "caption"
        if target is None and not dated:
            target = entries[0]
            source = "latest"
    if target is None:
        return None
    return {
        "source": source or "card",
        "state": target["state"],
        "word": target["word"],
        "snippet": str(target["text"])[:80],
    }


async def _scan_weibo_success(page: Any) -> dict[str, Any] | None:
    try:
        loc = page.get_by_text("再发一条视频", exact=True)
        total = await loc.count()
    except Exception:  # noqa: BLE001
        return None
    for i in range(min(total, 5)):
        try:
            if await loc.nth(i).is_visible():
                return _build_info(
                    {
                        "source": "weibo_success",
                        "state": "reviewing",
                        "word": "再发一条视频",
                        "snippet": "已提交，平台转码/审核中",
                    },
                    "weibo",
                )
        except Exception:  # noqa: BLE001
            continue
    return None


async def _scan_page(
    page: Any,
    title: str,
    platform: str,
    caption: str = "",
    published_at: str = "",
) -> dict[str, Any] | None:
    title = (title or "").strip()
    caption = (caption or "").strip()
    if platform == "weibo":
        info = await _scan_weibo_success(page)
        if info is not None:
            return info
        if title:
            hits = await _collect_status_hits(page)
            hit = await _find_near_status(page, title, hits)
            if hit is not None:
                return _build_info({"source": "title", **hit}, platform)
        return None

    if platform == "kuaishou":
        try:
            has_cards = await page.locator(".video-item").count() > 0
        except Exception:  # noqa: BLE001
            has_cards = False
        if has_cards:
            info = await _scan_kuaishou_cards(page, title, caption, published_at)
            return _build_info(info, platform) if info is not None else None

    hits = await _collect_status_hits(page)
    if title:
        hit = await _find_near_status(page, title, hits)
        if hit is None:
            # 有标题但没定位到目标作品卡片：不得误读其他作品的状态
            return None
        return _build_info({"source": "title", **hit}, platform)
    if caption:
        hit = await _find_near_status(page, caption, hits)
        if hit is not None:
            return _build_info({"source": "caption", **hit}, platform)
        # 描述未展示在列表里时退回最新作品
    hit = _pick_generic_newest(hits)
    if hit is None:
        return None
    return _build_info({"source": "latest", **hit}, platform)


async def _scan_pages(
    pages: list[Any],
    title: str,
    platform: str,
    caption: str = "",
    published_at: str = "",
) -> dict[str, Any] | None:
    for page in pages:
        try:
            if page.is_closed():
                continue
        except Exception:  # noqa: BLE001
            continue
        info = await _scan_page(page, title, platform, caption=caption, published_at=published_at)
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
    caption = str(_CAPTURE.get("caption") or "")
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
        info = await _scan_pages(candidate_pages, title, platform, caption=caption)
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


def begin_capture(platform: str, title: str, caption: str = "") -> None:
    _CAPTURE.update(
        armed=False, platform=platform, title=title or "", caption=caption or "", result=None
    )
    _ensure_hook()


def arm(platform: str, title: str, caption: str = "") -> None:
    _CAPTURE.update(
        armed=True, platform=platform, title=title or "", caption=caption or "", result=None
    )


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
    caption: str = "",
    published_at: str = "",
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
            await page.wait_for_timeout(4000)
            if await _page_requires_login(page, platform, page.url or ""):
                raise LoginRequiredError("登录态已失效，请重新扫码登录该账号")
            info = await _scan_page(
                page, title, platform, caption=caption, published_at=published_at
            )
            if info is None:
                await page.wait_for_timeout(3000)
                if await _page_requires_login(page, platform, page.url or ""):
                    raise LoginRequiredError("登录态已失效，请重新扫码登录该账号")
                info = await _scan_page(
                    page, title, platform, caption=caption, published_at=published_at
                )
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
    "_scan_page",
]
