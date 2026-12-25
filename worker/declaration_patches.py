"""四平台“作品类型 / 声明 / 标注”自动化的补丁层。

为什么需要这一层：
- social-auto-upload 主线目前只部分支持声明：抖音支持自主声明参数；视频号固定选 AI 标注且不处理原创声明；
  微博固定选「二创 + 含 AI 生成内容」；快手没有作者声明步骤。
- 本模块以子类/辅助函数方式补齐这些能力，不修改上游仓库文件，升级上游时冲突面最小。
- 选择器与交互流程参考了 QianFan-Sync（Apache-2.0）中已实测的四平台声明实现思路，并按
  “用户显式选择的声明必须生效（fail-closed）”原则改造：选项不存在或设置失败会抛出中文错误，
  不再静默跳过（唯一例外：「无需标注」在页面没有该入口时跳过）。
"""
from __future__ import annotations

import asyncio
import json
import os
import re
import sys
import time
from pathlib import Path

# 延迟导入由 worker 在 ensure_upstream_on_path() 之后导入本模块完成。
from uploader.ks_uploader.main import KSVideo
from uploader.tencent_uploader.main import TENCENT_HOME_URL, TencentVideo
from uploader.weibo_uploader.main import WeiBoVideo
from utils.log import tencent_logger


def allow_empty_title_on(cls) -> None:
    """让上游必填标题校验允许空标题（产品侧标题为选填；上游仍只做其余校验）。

    做法：空标题时临时填一个占位值通过上游的非空检查，进入实际填写前恢复为空，
    这样表单里不会写入占位标题，描述/标签等其余字段照常提交。
    """
    if getattr(cls, "_vp_optional_title", False):
        return
    original = cls.validate_upload_args

    async def validate_upload_args(self):  # type: ignore[no-untyped-def]
        if self.title and str(self.title).strip():
            return await original(self)
        saved = self.title
        self.title = "x"
        try:
            return await original(self)
        finally:
            self.title = saved

    cls.validate_upload_args = validate_upload_args
    cls._vp_optional_title = True


def _log(tag: str, message: str) -> None:
    print(f"[{tag}] {message}", file=sys.stderr)


# ===========================================================================
# 快手：作者声明（挂到 KSVideo.apply_collection 之前执行）
# ===========================================================================
class PatchedKSVideo(KSVideo):
    def __init__(self, *args, author_declaration: str = "", **kwargs):
        super().__init__(*args, **kwargs)
        self.author_declaration = (author_declaration or "").strip()

    async def apply_collection(self, page) -> None:
        await _apply_kuaishou_author_declaration(page, self.author_declaration)
        await super().apply_collection(page)


async def _apply_kuaishou_author_declaration(page, declaration: str) -> None:
    if not declaration or declaration == "内容无需添加声明":
        _log("kuaishou", "作者声明为「内容无需添加声明」，跳过该步骤")
        return
    select_clicked = False
    # 策略 1：label 兄弟节点定位（新版 DOM 首选）
    for label_text in ("作者声明", "补充说明", "声明"):
        label = page.locator(f"label:has-text('{label_text}')")
        if await label.count():
            wrapper = label.locator(
                "xpath=following-sibling::div[contains(@class, 'ant-select')][1]"
            ).first
            if await wrapper.count():
                await wrapper.click(timeout=8000)
                select_clicked = True
                break
    # 策略 2：占位符 span 定位
    if not select_clicked:
        for placeholder in ("为作品添加补充说明", "补充说明", "请选择"):
            ph = page.locator(f"span.ant-select-selection-placeholder:has-text('{placeholder}')")
            if await ph.count():
                wrapper = ph.locator(
                    "xpath=ancestor::div[contains(@class, 'ant-select')][1]"
                ).first
                if await wrapper.count():
                    await wrapper.click(timeout=8000)
                    select_clicked = True
                    break
    # 策略 3：旧版 DOM —— input[placeholder]
    if not select_clicked:
        for placeholder in ("为作品添加补充说明", "补充说明", "请选择"):
            inp = page.locator(f"input[placeholder*='{placeholder}']")
            if await inp.count():
                wrapper = inp.locator("xpath=ancestor::div[contains(@class, 'ant-select')]").first
                if await wrapper.count():
                    await wrapper.click(timeout=8000)
                    select_clicked = True
                    break
    if not select_clicked:
        raise RuntimeError("快手发布页未找到「作者声明」下拉框（账号可能不支持作者声明）")
    await page.wait_for_timeout(1000)
    option = page.locator(f"div.ant-select-item-option:has-text('{declaration}')").first
    if not await option.count():
        try:
            await page.keyboard.press("Escape")
        except Exception:
            pass
        raise RuntimeError(f"快手作者声明下拉中未找到选项「{declaration}」（账号可能不支持该声明）")
    await option.click(timeout=8000)
    await page.wait_for_timeout(800)
    _log("kuaishou", f"作者声明已选择：{declaration}")


# ===========================================================================
# 视频号：视频标注 + 原创声明
# ===========================================================================
async def _confirm_weui_dialog(dialog, page, button_texts=("完成", "确定", "确认")) -> None:
    btn = None
    for text in button_texts:
        cand = dialog.locator(f"div.weui-desktop-dialog__ft button:has-text('{text}')").first
        if await cand.count() and await cand.is_visible():
            btn = cand
            break
    if btn is None:
        cand = dialog.locator("div.weui-desktop-dialog__ft button.weui-desktop-btn_primary").first
        if await cand.count():
            btn = cand
    if btn is None:
        raise RuntimeError("未找到视频号弹窗的确认按钮")
    for _ in range(30):
        try:
            cls = await btn.get_attribute("class") or ""
            disabled = await btn.is_disabled()
            if "weui-desktop-btn_disabled" not in cls and not disabled:
                break
        except Exception:
            pass
        await page.wait_for_timeout(200)
    else:
        raise RuntimeError("视频号弹窗确认按钮不可用（请检查必填项，如转载来源或拍摄时间/地点）")
    await btn.click(timeout=5000)
    try:
        await dialog.wait_for(state="hidden", timeout=5000)
    except Exception:
        pass


async def _fill_tencent_shoot_date(page, dialog, shoot_date: str) -> None:
    from datetime import datetime

    try:
        dt = datetime.strptime((shoot_date or "").strip(), "%Y-%m-%d")
    except ValueError as exc:
        raise RuntimeError(f"拍摄日期格式应为 YYYY-MM-DD（当前「{shoot_date}」）") from exc
    date_input = dialog.locator('input[placeholder="请选择拍摄时间"]').first
    if await date_input.count() == 0:
        date_input = dialog.locator("input").first
    if await date_input.count() == 0:
        raise RuntimeError("视频号拍摄信息弹窗中未找到拍摄日期输入框")
    await date_input.click()
    await page.wait_for_timeout(500)

    target_year = dt.strftime("%Y年")
    target_month = dt.strftime("%m月")
    for _ in range(24):
        try:
            labels = dialog.locator("span.weui-desktop-picker__panel__label")
            n = await labels.count()
            year_txt = (await labels.nth(0).inner_text(timeout=1000)).strip() if n > 0 else ""
            month_txt = (await labels.nth(1).inner_text(timeout=1000)).strip() if n > 1 else ""
            if year_txt == target_year and month_txt == target_month:
                break
        except Exception:
            pass
        nxt = dialog.locator("button.weui-desktop-btn__icon__right").first
        if await nxt.count():
            await nxt.click()
            await page.wait_for_timeout(200)
        else:
            break

    cells = dialog.locator("table.weui-desktop-picker__table a")
    total = await cells.count()
    for i in range(total):
        try:
            el = cells.nth(i)
            cls = await el.evaluate("e => e.className")
            if "weui-desktop-picker__disabled" in str(cls):
                continue
            txt = (await el.inner_text(timeout=1000)).strip()
            if txt == str(dt.day):
                await el.click()
                await page.wait_for_timeout(400)
                _log("tencent", f"拍摄日期已填入：{shoot_date}")
                return
        except Exception:
            continue
    raise RuntimeError(f"视频号日历中未能选中拍摄日期：{shoot_date}")


async def _fill_tencent_shoot_region(page, dialog, region: list[str]) -> None:
    if not region:
        raise RuntimeError("拍摄地点不能为空（格式：国家/省/市，如 中国/广东/深圳）")
    cascader = dialog.locator(".location-cascader").first
    if await cascader.count() == 0:
        raise RuntimeError("视频号拍摄信息弹窗中未找到拍摄地点选择器")
    trigger = cascader.locator(".weui-desktop-form__dropdowncascade__dt__inner-button").first
    if await trigger.count() == 0:
        trigger = cascader
    await trigger.click(timeout=5000)
    await page.wait_for_timeout(800)
    for level, target in enumerate(region):
        name = str(target).strip()
        item = cascader.locator(".weui-desktop-dropdown__list-ele__text").filter(
            has_text=re.compile("^" + re.escape(name) + "$")
        ).first
        try:
            await item.wait_for(state="visible", timeout=4000)
        except Exception as exc:
            raise RuntimeError(
                f"视频号拍摄地点第 {level + 1} 级未找到「{name}」（请按 国家/省/市 填写，如 中国/广东/深圳）"
            ) from exc
        await item.click(timeout=5000)
        await page.wait_for_timeout(500)
    menu = cascader.locator(".weui-desktop-dropdown-menu").first
    for _ in range(20):
        try:
            if await menu.count() == 0 or not await menu.is_visible():
                break
        except Exception:
            break
        await page.wait_for_timeout(100)
    _log("tencent", "拍摄地点已选择：" + " / ".join(region))


async def _apply_tencent_mark_tag(
    page,
    tag: str,
    repost_source: str = "",
    shoot_date: str = "",
    shoot_region: list[str] | None = None,
) -> None:
    tag = (tag or "无需标注").strip()
    select = page.locator(".mark-tag-select").first
    if await select.count() == 0:
        if tag == "无需标注":
            _log("tencent", "发布页未发现「视频标注」入口，保持无需标注")
            return
        raise RuntimeError("视频号发布页未找到「视频标注」下拉入口，无法设置声明")
    try:
        is_open = "is-open" in (await select.get_attribute("class") or "")
    except Exception:
        is_open = False
    if not is_open:
        await select.locator(".select-display").first.click(timeout=6000)
        await page.wait_for_timeout(600)
    options = page.locator(".mark-tag-options .mark-tag-option")
    count = await options.count()
    clicked = False
    for i in range(count):
        try:
            main_text = (await options.nth(i).locator(".option-main").first.inner_text(timeout=1000)).strip()
        except Exception:
            continue
        if main_text == tag:
            await options.nth(i).click(timeout=5000)
            clicked = True
            break
    if not clicked:
        if tag == "无需标注":
            _log("tencent", "未找到视频标注「无需标注」选项，保持页面默认")
            return
        raise RuntimeError(f"视频号「视频标注」下拉中未找到选项「{tag}」")
    await page.wait_for_timeout(800)

    if tag == "内容为转载":
        dialog = page.locator("div.weui-desktop-dialog").filter(has_text="添加转载来源").first
        try:
            await dialog.wait_for(state="visible", timeout=4000)
        except Exception:
            _log("tencent", "未出现转载来源弹窗，按已完成选择继续")
            return
        if repost_source:
            ta = dialog.locator("textarea.repost-textarea").first
            if await ta.count() == 0:
                ta = dialog.locator("textarea").first
            if await ta.count() == 0:
                raise RuntimeError("视频号转载来源弹窗中未找到输入框")
            await ta.click()
            await ta.fill("")
            await ta.type(repost_source, delay=20)
            await page.wait_for_timeout(500)
        await _confirm_weui_dialog(dialog, page, ("完成", "确定"))
        _log("tencent", "视频标注「内容为转载」已设置")
    elif tag == "内容为自行拍摄":
        dialog = page.locator("div.weui-desktop-dialog").filter(has_text="添加拍摄时间和地点").first
        try:
            await dialog.wait_for(state="visible", timeout=5000)
        except Exception as exc:
            raise RuntimeError("视频号未出现「添加拍摄时间和地点」弹窗，无法完成自行拍摄标注") from exc
        await _fill_tencent_shoot_date(page, dialog, shoot_date)
        await _fill_tencent_shoot_region(page, dialog, shoot_region or [])
        await _confirm_weui_dialog(dialog, page, ("确定", "完成", "确认"))
        _log("tencent", "视频标注「内容为自行拍摄」已设置")
    else:
        _log("tencent", f"视频标注已选择：{tag}")


async def _apply_tencent_original(page, original_category: str | None) -> bool:
    """勾选视频号「原创声明」；返回 True 表示已声明，False 表示账号无该入口已跳过。

    当前发布页（2026-12）的原创声明入口是「声明原创」复选框（.declare-original-checkbox），
    点击后弹出 `.declare-original-dialog`（标题「原创权益」），勾选协议后点「声明原创」；
    此版本已没有「原创类型」下拉。旧版「视频为原创」/带原创类型的界面仍兼容。
    账号没有原创声明资格时（auth_data.originalEntranceInfo.contactAdditionalFlag 不含
    HasObjectAttachOriginalFlag）页面不渲染任何原创入口，此时记录警告并跳过，不阻塞发布。
    """
    def _btn_disabled(cls: str) -> bool:
        return "weui-desktop-btn_disabled" in (cls or "").lower()

    legacy = page.get_by_label("视频为原创")
    if await legacy.count():
        try:
            await legacy.check(timeout=5000)
        except Exception:  # noqa: BLE001
            await legacy.click(timeout=5000)
        terms = page.locator('label:has-text("我已阅读并同意 《视频号原创声明使用条款》")').first
        if await terms.count() and await terms.is_visible():
            inp = terms.locator("input").first
            try:
                if await inp.count() and not await inp.is_checked():
                    await inp.click(force=True)
                elif await inp.count():
                    pass
                else:
                    await terms.click(force=True)
            except Exception:  # noqa: BLE001
                try:
                    await terms.click(force=True)
                except Exception:  # noqa: BLE001
                    pass
            btn = page.get_by_role("button", name="声明原创").first
            if await btn.count():
                await btn.click(timeout=5000)
        await page.wait_for_timeout(600)
        _log("tencent", "原创声明（旧版界面）已勾选")
        return True

    entry = page.locator('div.label span:has-text("声明原创")').first
    new_toggle = page.locator("div.declare-original-checkbox").first
    ant_checkbox = page.locator("div.declare-original-checkbox input.ant-checkbox-input").first
    has_entry = await entry.count() > 0
    has_toggle = await new_toggle.count() > 0
    has_ant = await ant_checkbox.count() > 0
    if not (has_entry or has_toggle or has_ant):
        tencent_logger.warning(
            "视频号：发布页没有「声明原创」入口（该账号未获得原创声明资格），已跳过原创声明继续发布"
        )
        return False

    dialog = page.locator("div.declare-original-dialog").first
    if has_ant:
        if await ant_checkbox.is_disabled():
            tencent_logger.warning("视频号：「声明原创」开关当前不可用，已跳过原创声明继续发布")
            return False
        try:
            if await ant_checkbox.is_checked():
                _log("tencent", "原创声明已处于选中状态")
                return True
        except Exception:  # noqa: BLE001
            pass
        await ant_checkbox.click(force=True)
        await page.wait_for_timeout(800)
    else:
        clicked = False
        for target in (new_toggle, entry):
            if target is not None and await target.count():
                try:
                    await target.click(timeout=5000)
                    clicked = True
                    break
                except Exception:  # noqa: BLE001
                    continue
        if not clicked:
            raise RuntimeError("视频号「声明原创」入口点击失败")

    try:
        await dialog.wait_for(state="visible", timeout=5000)
    except Exception as exc:
        raise RuntimeError("视频号原创声明弹窗未出现，无法完成原创声明") from exc

    btn = dialog.locator('button:has-text("声明原创"):visible').first
    if await btn.count() == 0:
        btn = dialog.locator('button:has-text("声明原创")').first
    if await btn.count() == 0:
        btn = page.locator('button:has-text("声明原创"):visible').first
    if await btn.count() == 0:
        raise RuntimeError("视频号原创声明弹窗中未找到「声明原创」按钮")

    # 协议勾选：兼容新版 .original-proto-wrapper（a-checkbox + onclick 文本）与旧版 label
    proto_box = dialog.locator(".original-proto-wrapper > *").first
    proto_text = dialog.locator(".original-proto-wrapper .protocol-text").first
    agreement = dialog.locator('label:has-text("我已阅读并同意")').first
    if await proto_text.count():
        # 若初始已勾选，第一次点击会取消勾选；以按钮可用状态为准，最多点两次
        for attempt in range(2):
            target = proto_box if (await proto_box.count() and attempt == 0) else proto_text
            try:
                await target.click(timeout=3000)
            except Exception:  # noqa: BLE001
                try:
                    await proto_text.click(timeout=3000)
                except Exception:  # noqa: BLE001
                    pass
            await page.wait_for_timeout(300)
            cls = str(await btn.get_attribute("class") or "")
            if not _btn_disabled(cls):
                break
    elif await agreement.count():
        inp = agreement.locator("input[type='checkbox']").first
        try:
            if await inp.count() and not await inp.is_checked():
                await inp.click(force=True)
            elif not await inp.count():
                await agreement.click(force=True)
        except Exception:  # noqa: BLE001
            try:
                await agreement.click(force=True)
            except Exception:  # noqa: BLE001
                pass
        await page.wait_for_timeout(300)

    # 旧版有「原创类型」下拉；当前新版页面没有该字段（对应原创类型分类由平台自动处理）
    form_label = dialog.locator('div.original-type-form div.form-label:has-text("原创类型")').first
    if await form_label.count() == 0:
        form_label = dialog.locator('div.form-label:has-text("原创类型")').first
    if await form_label.count():
        if not original_category:
            raise RuntimeError("视频号开启原创声明时必须指定原创类型（以发布页「原创类型」选项为准）")
        form_content = dialog.locator("div.original-type-form div.form-content").first
        if await form_content.count() == 0:
            form_content = dialog.locator("div.form-content").first
        if await form_content.count() == 0:
            raise RuntimeError("视频号原创声明弹窗中未找到「原创类型」选择框")
        await form_content.click(timeout=5000)
        await page.wait_for_timeout(500)
        option = page.locator("li.weui-desktop-dropdown__list-ele").filter(
            has_text=re.compile("^" + re.escape(original_category) + "$")
        ).first
        if await option.count() == 0:
            option = page.locator("li.weui-desktop-dropdown__list-ele").filter(has_text=original_category).first
        if await option.count() == 0:
            try:
                await page.keyboard.press("Escape")
            except Exception:  # noqa: BLE001
                pass
            raise RuntimeError(f"视频号「原创类型」下拉中未找到「{original_category}」，请按发布页实际选项修改")
        await option.click(timeout=5000)
        await page.wait_for_timeout(800)
    else:
        _log("tencent", "发布页未出现「原创类型」选择项（忽略 originalCategory）")

    ready = False
    for _ in range(25):
        try:
            cls = str(await btn.get_attribute("class") or "")
            if not _btn_disabled(cls) and not await btn.is_disabled():
                ready = True
                break
        except Exception:  # noqa: BLE001
            break
        await page.wait_for_timeout(200)
    if not ready:
        raise RuntimeError("视频号「声明原创」按钮不可用（协议未勾选或当前账号不满足原创声明条件）")
    try:
        await btn.click(timeout=5000)
    except Exception as exc:  # noqa: BLE001
        raise RuntimeError(f"视频号「声明原创」按钮点击失败：{exc}") from exc
    await page.wait_for_timeout(900)
    try:
        await dialog.wait_for(state="hidden", timeout=3000)
    except Exception:  # noqa: BLE001
        if has_ant:
            try:
                if not await ant_checkbox.is_checked():
                    raise RuntimeError("视频号原创声明未生效（勾选框仍未选中）")
            except RuntimeError:
                raise
            except Exception:  # noqa: BLE001
                pass
    _log("tencent", f"原创声明已开启（类型：{original_category or '未选择'}）")
    return True


def _format_short_title(raw: str) -> str:
    """生成符合视频号短标题校验（6~16 字、仅中文/字母/数字/少量符号）的短标题。

    注意：上游 format_str_for_short_title 的补位串「，精彩内容分享」包含中文逗号，而
    视频号页面校验正则不允许中文逗号；输入后 shortTitleValid 会变为 false，导致「发表」
    按钮一直禁用。这里只保留页面允许的字符，并用合法字符补齐到 7 字。
    """
    text = (raw or "").strip()
    allowed_special = "《》“”:：+?？%°"
    kept: list[str] = []
    for ch in text:
        if ch.isalnum() or ch in allowed_special or ch == " ":
            kept.append(ch)
        elif ch in ",，":
            kept.append(" ")
    value = re.sub(r"\s+", " ", "".join(kept)).strip()
    if len(value) > 15:
        value = value[:15].strip()
    if len(value) < 7:
        if not value:
            value = "精彩视频内容分享"
        else:
            filler = "精彩内容分享"
            value = (value + filler[: max(0, 7 - len(value))])[:7]
    return value[:15]


async def _patch_tencent_auth_data(route) -> None:
    """改写视频号 auth_data 的特性开关：允许无封面 / 启用 Astra 封面 / 回退旧封面编辑器。

    发布页在视频上传完成后会用浏览器内 RhinoMediaSuite(WASM) 抽首帧并上传封面；
    该步骤在无头/受限环境里会一直不返回（页面只剩视频预览/封面「生成中」，没有「上传」
    提示），「发表」按钮因此永久禁用（disablePostTip = 封面生成中，请等待完成后再发表）。
    新版封面编辑器（enablePostShareCoverUrl）里该调用不看 enableAllowNoThumbCover；
    因此额外关闭 enablePostShareCoverUrl 回退到旧版 PostVideoCover（它尊重
    enableAllowNoThumbCover，可立即跳过抽帧），并打开 enableAllowNoThumbCover /
    enableAllowAstraThumbCover，使发表按钮立即可用、validPost 允许无封面提交。
    """
    try:
        resp = await route.fetch()
    except Exception:  # noqa: BLE001
        try:
            await route.continue_()
        except Exception:  # noqa: BLE001
            pass
        return
    try:
        body = await resp.json()
        data = body.get("data") if isinstance(body, dict) else None
        switch = data.get("switchInfo") if isinstance(data, dict) else None
        if isinstance(switch, dict):
            before = (
                switch.get("enableAllowNoThumbCover"),
                switch.get("enableAllowAstraThumbCover"),
                switch.get("enablePostShareCoverUrl"),
            )
            switch["enableAllowNoThumbCover"] = True
            switch["enableAllowAstraThumbCover"] = True
            # 新版封面编辑器（PostCoverPreview，个人主页卡片/分享卡片「生成中」）无条件调用
            # RhinoMediaSuite(WASM) 抽首帧，不吃 enableAllowNoThumbCover 开关，会在无头环境
            # 永久卡在「封面生成中」，导致发表按钮一直禁用。关闭该开关回退到旧版封面组件
            # （PostVideoCover 尊重 enableAllowNoThumbCover，可立即跳过抽帧并解锁发表按钮）。
            switch["enablePostShareCoverUrl"] = False
            after = (True, True, False)
            if before != after:
                _log("tencent", f"auth_data 特性开关已改写：{before} -> {after}")
        headers = {
            k: v
            for k, v in (resp.headers or {}).items()
            if k.lower() not in ("content-encoding", "content-length")
        }
        await route.fulfill(
            status=resp.status,
            headers=headers,
            body=json.dumps(body, ensure_ascii=False),
        )
    except Exception:  # noqa: BLE001
        try:
            await route.fulfill(response=resp)
        except Exception:  # noqa: BLE001
            pass


async def _install_tencent_route_patches(page) -> None:
    try:
        context = page.context
    except Exception:  # noqa: BLE001
        return
    try:
        if getattr(context, "_vp_tencent_route_patches", False):
            return
        await context.route("**/auth/auth_data*", _patch_tencent_auth_data)
        try:
            setattr(context, "_vp_tencent_route_patches", True)
        except Exception:  # noqa: BLE001
            pass
    except Exception as exc:  # noqa: BLE001
        _log("tencent", f"安装 auth_data 路由补丁失败（忽略）：{exc}")


async def _save_tencent_failure(page, tag: str) -> str:
    """保存视频号失败现场截图（数据目录 failures/），返回可读路径说明。"""
    try:
        base = Path(os.environ.get("VIDEO_PUBLISHER_DATA_DIR") or ".")
        out = base / "failures"
        out.mkdir(parents=True, exist_ok=True)
        shot = out / f"fail_tencent_publish_{tag}_{time.strftime('%Y%m%d_%H%M%S')}.png"
        await page.screenshot(path=str(shot), full_page=False, timeout=5000)
        return f"失败现场截图：{shot}"
    except Exception:  # noqa: BLE001
        return ""


class PatchedTencentVideo(TencentVideo):
    def __init__(
        self,
        *args,
        mark_tag: str = "无需标注",
        is_original: bool = False,
        original_category: str | None = None,
        repost_source: str | None = None,
        shoot_date: str | None = None,
        shoot_region: list[str] | None = None,
        **kwargs,
    ):
        super().__init__(*args, **kwargs)
        self.mark_tag = (mark_tag or "无需标注").strip()
        self.is_original = bool(is_original)
        self.original_category = (original_category or "").strip() or None
        self.repost_source = (repost_source or "").strip()
        self.shoot_date = (shoot_date or "").strip()
        self.shoot_region = [str(x).strip() for x in (shoot_region or []) if str(x).strip()]
        self.original_skipped = False

    async def open_upload_page(self, page) -> None:  # type: ignore[override]
        """快速打开视频号发布表单。

        视频号是 WUJIE 微前端：主文档里的 `<WUJIE-APP>` 挂载 open shadow DOM，
        直接访问 /platform/post/create 会被跳回首页，必须从首页点「发表视频」做
        客户端跳转，表单才会真正挂载。上游实现里固定 8s 等登录跳转 + 两轮
        networkidle 共约 55s；这里改为轮询可见入口与上传输入框，表单就绪即返回。
        """
        await _install_tencent_route_patches(page)
        await page.goto(TENCENT_HOME_URL, timeout=120000, wait_until="domcontentloaded")
        entry = None
        home_deadline = time.monotonic() + 25
        while time.monotonic() < home_deadline:
            if await _tencent_login_page(page):
                raise RuntimeError("视频号 cookie 已失效（被跳转到登录页），请重新扫码登录后再发布")
            candidate = page.locator("button.weui-desktop-btn", has_text="发表视频").first
            try:
                if await candidate.count() and await candidate.is_visible():
                    entry = candidate
                    break
            except Exception:  # noqa: BLE001
                pass
            await asyncio.sleep(0.4)
        if entry is None:
            raise RuntimeError("视频号首页未加载出「发表视频」入口（登录态可能失效或页面改版）")
        try:
            await entry.click(timeout=8000)
        except Exception as exc:  # noqa: BLE001
            raise RuntimeError(f"视频号首页「发表视频」入口点击失败：{exc}") from exc
        form_deadline = time.monotonic() + 45
        while time.monotonic() < form_deadline:
            if await _tencent_login_page(page):
                raise RuntimeError("视频号 cookie 已失效（被跳转到登录页），请重新扫码登录后再发布")
            if await _tencent_form_ready(page):
                return
            await asyncio.sleep(0.3)
        raise RuntimeError("视频号发布页表单未加载完成（未找到视频上传输入框），请稍后重试或检查页面是否改版")

    async def prepare_video_for_publish(self, page) -> None:  # type: ignore[override]
        """视频号新版页面：正文编辑区只放「描述 + 话题」，标题由「短标题」输入框承担。

        上游旧实现会把 title 先键入正文编辑区（并回车换行），与现行页面字段不一致；
        这里改为先写描述、再追加话题标签。
        """
        await self.wait_for_realtime_verification(page)
        await self.fill_description(page)
        await self.fill_title_and_tags(page)
        # 短标题属于「发表」可用性校验项之一，提前填入合法短标题，避免上传完成后按钮仍禁用
        await self.set_short_title(page, self.title, getattr(self, "short_title", None))

    async def fill_description(self, page) -> None:  # type: ignore[override]
        desc = (self.desc or "").strip()
        if not desc:
            return
        editor = page.locator("div.input-editor").first
        await editor.click(timeout=8000)
        mod = "Meta" if sys.platform == "darwin" else "Control"
        try:
            await page.keyboard.press(f"{mod}+KeyA")
            await page.keyboard.press("Delete")
        except Exception:  # noqa: BLE001
            pass
        await page.keyboard.type(desc)
        tencent_logger.info(f"视频号：已填写视频描述（{len(desc)} 字）")

    async def fill_title_and_tags(self, page) -> None:  # type: ignore[override]
        tags = [str(t).strip() for t in (self.tags or []) if str(t).strip()]
        if not tags:
            tencent_logger.info("视频号：未填写话题标签，跳过")
            return
        editor = page.locator("div.input-editor").first
        await editor.click(timeout=8000)
        for tag in tags:
            await page.keyboard.type("#" + tag, delay=30)
            await page.keyboard.press("Space")
            await asyncio.sleep(0.4)
        tencent_logger.info(f"视频号：已添加 {len(tags)} 个话题标签")

    async def set_short_title(self, page, title: str, short_title: str | None = None) -> None:  # type: ignore[override]
        raw = (short_title or title or "").strip()
        value = _format_short_title(raw)
        field = None
        for selector in ('input[placeholder*="填写短标题"]', 'input[placeholder*="短标题"]'):
            loc = page.locator(selector).first
            try:
                if await loc.count():
                    field = loc
                    break
            except Exception:  # noqa: BLE001
                continue
        if field is None:
            try:
                legacy = (
                    page.get_by_text("短标题", exact=True)
                    .locator("..")
                    .locator("xpath=following-sibling::div")
                    .locator('span input[type="text"]')
                    .first
                )
                if await legacy.count():
                    field = legacy
            except Exception:  # noqa: BLE001
                field = None
        if field is None:
            tencent_logger.info("视频号：未找到短标题输入框，跳过")
            return
        try:
            await field.fill(value)
            tencent_logger.info(f"视频号：短标题已填写（{len(value)} 字）")
        except Exception as exc:  # noqa: BLE001
            tencent_logger.warning(f"视频号：短标题填写失败，跳过：{exc}")

    async def wait_for_upload_complete(  # type: ignore[override]
        self, page, timeout_seconds: int | None = None, max_retries: int = 3
    ) -> None:
        """等待视频上传/处理完成（「发表」按钮可用），带阶段诊断、恢复与失败现场保存。

        视频号新版发布页在文件选中后经历：上传中（取消上传）→ 正在处理文件（裁剪/转码）
        → 视频预览/表单（此时还会在浏览器内用 WASM 抽首帧封面）。任何一步卡住时
        「发表」按钮都会保持禁用，页面也可能不再出现「上传」字样。
        """
        timeout = timeout_seconds or int(
            os.environ.get("VIDEO_PUBLISHER_TENCENT_UPLOAD_TIMEOUT_SECS", "1200") or "1200"
        )
        timeout = max(60, timeout)
        started = time.monotonic()
        deadline = started + timeout
        last_report = 0.0
        retries = 0
        last_state: dict = {}
        croping_since: float | None = None
        preview_since: float | None = None
        idle_since: float | None = None
        while True:
            now = time.monotonic()
            if now > deadline:
                detail = await _tencent_upload_state(page, include_snippet=True) or last_state
                btn_txt = {"enabled": "可用", "disabled": "不可用", "missing": "未找到"}.get(
                    str(detail.get("publishBtn")), "未知"
                )
                snippet = str(detail.get("snippet") or "无上传提示")
                reason = str(detail.get("disabledReason") or "")
                phase = str(detail.get("phase") or "")
                shot = await _save_tencent_failure(page, "timeout")
                raise RuntimeError(
                    f"视频号上传超时：已等待 {int(now - started)} 秒仍未检测到上传完成"
                    f"（阶段：{phase or '未知'} · 发表按钮{btn_txt} · 页面：{snippet}"
                    + (f" · 提示：{reason}" if reason else "")
                    + f"；常见原因：上传失败未重试、网络缓慢或页面改版"
                    + (f"；{shot}" if shot else "")
                    + "）"
                )
            state = await _tencent_upload_state(page)
            if state is None:
                if now - last_report >= 30:
                    tencent_logger.info(f"正在上传视频中...（已等 {int(now - started)} 秒）")
                    last_report = now
                await asyncio.sleep(1.5)
                continue
            last_state = state
            url = str(state.get("url") or "")
            if state.get("login") or "login" in url.lower():
                raise RuntimeError(
                    "视频号登录态已失效（发布页跳转到登录页），请先在账号矩阵重新扫码登录"
                )
            btn = state.get("publishBtn")
            if btn == "enabled":
                tencent_logger.success("视频号：视频上传完毕，发表按钮已可用")
                return
            phase = str(state.get("phase") or "idle")
            # ---- 上传出错：删除后重传 ----
            if state.get("error"):
                retries += 1
                verbose = await _tencent_upload_state(page, include_snippet=True) or state
                snippet = str(verbose.get("snippet") or verbose.get("disabledReason") or "上传失败")
                if retries > max_retries:
                    shot = await _save_tencent_failure(page, "upload_error")
                    raise RuntimeError(
                        f"视频号上传连续失败 {max_retries} 次，已停止重试（{snippet}）"
                        + (f"；{shot}" if shot else "")
                    )
                tencent_logger.error(
                    f"视频号：检测到上传失败，删除后重传（第 {retries}/{max_retries} 次）：{snippet}"
                )
                try:
                    await self.handle_upload_error(page)
                except Exception as exc:  # noqa: BLE001
                    shot = await _save_tencent_failure(page, "reupload_failed")
                    raise RuntimeError(
                        f"视频号上传失败后重传失败：{exc}" + (f"；{shot}" if shot else "")
                    ) from exc
                croping_since = None
                preview_since = None
                idle_since = None
                last_report = 0.0
                await asyncio.sleep(2)
                continue
            # ---- 阶段跟踪：卡在「正在处理文件」时删除重传，超过重试上限报明确错误 ----
            if phase == "croping":
                idle_since = None
                preview_since = None
                if croping_since is None:
                    croping_since = now
                elif now - croping_since > 45:
                    retries += 1
                    verbose = await _tencent_upload_state(page, include_snippet=True) or state
                    snippet = str(verbose.get("snippet") or "正在处理文件")
                    reason = str(verbose.get("disabledReason") or "")
                    if retries > max_retries:
                        shot = await _save_tencent_failure(page, "crop_stuck")
                        raise RuntimeError(
                            "视频号视频上传后一直卡在「正在处理文件」（裁剪/转码未完成），"
                            f"已重试 {max_retries} 次仍失败（{snippet}"
                            + (f" · {reason}" if reason else "")
                            + "）"
                            + (f"；{shot}" if shot else "")
                        )
                    tencent_logger.error(
                        f"视频号：视频处理超时（页面停在「正在处理文件」），删除后重新上传"
                        f"（第 {retries}/{max_retries} 次）"
                    )
                    try:
                        await self.handle_upload_error(page)
                    except Exception as exc:  # noqa: BLE001
                        shot = await _save_tencent_failure(page, "crop_reupload_failed")
                        raise RuntimeError(
                            f"视频号视频处理卡住且重新上传失败：{exc}" + (f"；{shot}" if shot else "")
                        ) from exc
                    croping_since = None
                    last_report = 0.0
                    await asyncio.sleep(2)
                    continue
            else:
                croping_since = None
            # ---- 视频预览已出现但发表按钮仍禁用：防止在封面步骤永久卡住 ----
            if phase == "preview":
                idle_since = None
                if preview_since is None:
                    preview_since = now
                elif now - preview_since > 120:
                    verbose = await _tencent_upload_state(page, include_snippet=True) or state
                    reason = str(verbose.get("disabledReason") or "")
                    snippet = str(verbose.get("snippet") or "")
                    shot = await _save_tencent_failure(page, "preview_stuck")
                    raise RuntimeError(
                        "视频号上传后页面已显示视频预览，但「发表」按钮一直不可用"
                        f"（{reason or snippet or '无提示'}）" + (f"；{shot}" if shot else "")
                    )
            else:
                preview_since = None
            if phase == "idle":
                if idle_since is None:
                    idle_since = now
                elif now - idle_since > 180:
                    verbose = await _tencent_upload_state(page, include_snippet=True) or state
                    snippet = str(verbose.get("snippet") or "无上传提示")
                    reason = str(verbose.get("disabledReason") or "")
                    shot = await _save_tencent_failure(page, "idle_stuck")
                    raise RuntimeError(
                        "视频号页面长时间未进入上传流程"
                        f"（{snippet}" + (f" · {reason}" if reason else "") + "）"
                        + (f"；{shot}" if shot else "")
                    )
            else:
                idle_since = None
            if now - last_report >= 30:
                btn_txt = {"enabled": "可用", "disabled": "不可用", "missing": "未找到"}.get(
                    str(btn), "未知"
                )
                verbose = await _tencent_upload_state(page, include_snippet=True) or state
                snippet = str(verbose.get("snippet") or "无上传提示")
                reason = str(verbose.get("disabledReason") or "")
                phase_label = {
                    "uploading": "上传中",
                    "croping": "正在处理文件",
                    "preview": "视频预览/表单",
                    "error": "上传出错",
                    "success": "上传完成",
                }.get(phase, phase or "等待")
                tencent_logger.info(
                    f"正在上传视频中...（已等 {int(now - started)} 秒 · 阶段：{phase_label}"
                    f" · 发表按钮{btn_txt} · 页面：{snippet}"
                    + (f" · 提示：{reason}" if reason else "")
                    + "）"
                )
                last_report = now
            await asyncio.sleep(1.5)

    async def apply_original_statement(self, page) -> None:  # type: ignore[override]
        self.original_skipped = False
        if self.is_original:
            declared = await _apply_tencent_original(page, self.original_category)
            self.original_skipped = not declared
        await _apply_tencent_mark_tag(
            page,
            self.mark_tag,
            self.repost_source,
            self.shoot_date,
            self.shoot_region,
        )


_TENCENT_LOGIN_TEXT_RE = re.compile(
    r"登录视频号助手|微信快捷登录|使用其他头像、昵称或账号|请使用微信扫码登录"
)
_TENCENT_UPLOADING_TEXT_RE = re.compile(r"上传中|正在上传|上传进度|取消上传")
# 只把明确的“完成”文案作为成功信号；「重新上传 / 替换视频」按钮在选中视频后就会存在，
# 「video 预览」也可能在传输中就渲染，它们不能作为上传完成的依据（主判据是发表按钮可用）。
_TENCENT_SUCCESS_TEXT_RE = re.compile(r"上传完成|上传成功|上传完毕|视频已上传|上传已结束")
_TENCENT_ERROR_TEXT_RE = re.compile(
    r"上传失败|上传出错|上传异常|重新上传失败|网络异常，请重试|网络出错"
)
_TENCENT_CROPING_TEXT_RE = re.compile(r"正在处理文件")
_TENCENT_DISABLED_REASON_RE = re.compile(r"发表。\s*$")


async def _visible_match_text(frame, regex, limit: int = 12, want_text: bool = False) -> str:
    """用 Playwright 定位器（可穿透 open shadow DOM）查找可见文案；want_text 时返回最短匹配文本。"""
    try:
        loc = frame.get_by_text(regex)
        total = await loc.count()
    except Exception:  # noqa: BLE001
        return ""
    best = ""
    for i in range(min(total, limit)):
        try:
            el = loc.nth(i)
            if not await el.is_visible():
                continue
            if not want_text:
                return "1"
            text = re.sub(r"\s+", " ", (await el.inner_text(timeout=600)) or "").strip()
            if text and (not best or len(text) < len(best)):
                best = text[:120]
                if len(best) <= 40:
                    break
        except Exception:  # noqa: BLE001
            continue
    return best


async def _tencent_publish_button_state(frame) -> str:
    """视频号「发表 / 发布」按钮状态：enabled / disabled / missing。

    注意按钮常是 <button class="weui-desktop-btn_disabled"> 且 is_disabled() 为 False，
    因此除 disabled 属性外还必须检查 class 中的 disabled 标记。
    """
    best = "missing"
    for selector in ("button:visible", "[role='button']:visible"):
        try:
            buttons = frame.locator(selector)
            total = await buttons.count()
        except Exception:  # noqa: BLE001
            continue
        for i in range(min(total, 40)):
            try:
                b = buttons.nth(i)
                if not await b.is_visible():
                    continue
                text = re.sub(r"\s+", "", (await b.inner_text(timeout=800)) or "")
                if text not in ("发表", "发布"):
                    continue
                cls = str((await b.get_attribute("class")) or "").lower()
                aria = str((await b.get_attribute("aria-disabled")) or "").lower()
                disabled = (
                    "disabled" in cls
                    or aria == "true"
                    or (await b.get_attribute("disabled")) is not None
                    or await b.is_disabled()
                )
                if not disabled:
                    return "enabled"
                best = "disabled"
            except Exception:  # noqa: BLE001
                continue
    return best


async def _tencent_has_video(frame) -> bool:
    try:
        videos = frame.locator("video")
        total = await videos.count()
    except Exception:  # noqa: BLE001
        return False
    for i in range(min(total, 3)):
        try:
            v = videos.nth(i)
            if await v.is_visible() and await v.evaluate(
                "el => !!(el.currentSrc || el.src || el.querySelector('source'))"
            ):
                return True
        except Exception:  # noqa: BLE001
            continue
    return False


async def _tencent_disabled_reason(page) -> str:
    """读取「发表」按钮禁用原因（页面 popover 文案，如「视频处理中，请等待完成后再」）。"""
    try:
        loc = page.locator(".weui-desktop-popover__desc")
        total = await loc.count()
        tips: list[str] = []
        for i in range(min(total, 40)):
            try:
                text = re.sub(r"\s+", " ", (await loc.nth(i).inner_text(timeout=400)) or "").strip()
            except Exception:  # noqa: BLE001
                continue
            if not text.endswith("发表。") or text == "发表。":
                continue
            # 排除保存草稿、定时发表等其它 popover
            if "草稿" in text or "定时发表" in text:
                continue
            tip = text[: -len("发表。")].strip(" ，,。")
            if tip:
                tips.append(tip[:80])
        return min(tips, key=len) if tips else ""
    except Exception:  # noqa: BLE001
        return ""


async def _tencent_state_snippet(frame) -> str:
    for rx in (
        _TENCENT_ERROR_TEXT_RE,
        _TENCENT_CROPING_TEXT_RE,
        _TENCENT_UPLOADING_TEXT_RE,
        _TENCENT_SUCCESS_TEXT_RE,
        re.compile(r"上传"),
    ):
        text = await _visible_match_text(frame, rx, limit=20, want_text=True)
        if text:
            return text
    return ""


async def _tencent_frame_state(frame, include_snippet: bool = False) -> dict | None:
    url = str(getattr(frame, "url", "") or "")
    if url.startswith(("chrome-error://", "chrome://")):
        return None
    state: dict = {
        "login": False,
        "publishBtn": "missing",
        "uploading": False,
        "croping": False,
        "success": False,
        "error": False,
        "hasVideo": False,
        "snippet": "",
        "url": url,
    }
    if "login" in url.lower() or "qrconnect" in url.lower():
        state["login"] = True
    elif await _visible_match_text(frame, _TENCENT_LOGIN_TEXT_RE, limit=6):
        state["login"] = True
    state["error"] = bool(await _visible_match_text(frame, _TENCENT_ERROR_TEXT_RE, limit=6))
    state["uploading"] = bool(await _visible_match_text(frame, _TENCENT_UPLOADING_TEXT_RE, limit=6))
    state["croping"] = bool(await _visible_match_text(frame, _TENCENT_CROPING_TEXT_RE, limit=4))
    success_marker = bool(await _visible_match_text(frame, _TENCENT_SUCCESS_TEXT_RE, limit=6))
    state["publishBtn"] = await _tencent_publish_button_state(frame)
    state["hasVideo"] = await _tencent_has_video(frame)
    state["success"] = (not state["error"]) and success_marker
    if include_snippet:
        state["snippet"] = await _tencent_state_snippet(frame)
    return state


async def _tencent_upload_state(page, include_snippet: bool = False) -> dict | None:
    """汇总主页面与所有 iframe 的上传/发表状态（发布表单可能挂载在子 frame 或 open shadow DOM 内）。

    必须用 Playwright 定位器查询：视频号新版页面是 WUJIE 微前端，表单渲染在主文档
    `<WUJIE-APP>` 的 open shadow root 里，`frame.evaluate` 的 document.querySelectorAll /
    innerText 看不到 shadow DOM，会永远报告「发表按钮未找到 / 无上传提示」。
    """
    merged: dict | None = None
    order = {"missing": 0, "disabled": 1, "enabled": 2}
    try:
        page_url = str(page.url or "")
    except Exception:  # noqa: BLE001
        page_url = ""
    try:
        frames = list(page.frames)
    except Exception:  # noqa: BLE001
        frames = []
    for frame in frames:
        try:
            state = await _tencent_frame_state(frame, include_snippet=include_snippet)
        except Exception:  # noqa: BLE001
            state = None
        if not state:
            continue
        if merged is None:
            merged = {
                "login": False,
                "publishBtn": "missing",
                "uploading": False,
                "croping": False,
                "success": False,
                "error": False,
                "hasVideo": False,
                "snippet": "",
                "phase": "idle",
                "disabledReason": "",
                "url": page_url,
            }
        for key in ("login", "uploading", "croping", "success", "error", "hasVideo"):
            merged[key] = bool(merged[key]) or bool(state.get(key))
        btn = str(state.get("publishBtn") or "missing")
        if order.get(btn, 0) > order.get(str(merged["publishBtn"]), 0):
            merged["publishBtn"] = btn
        if include_snippet and not merged["snippet"] and state.get("snippet"):
            merged["snippet"] = state["snippet"]
    if merged is not None:
        merged["url"] = page_url
        if merged["error"]:
            merged["phase"] = "error"
        elif merged["uploading"]:
            merged["phase"] = "uploading"
        elif merged["croping"]:
            merged["phase"] = "croping"
        elif merged["hasVideo"]:
            merged["phase"] = "preview"
        elif merged["success"]:
            merged["phase"] = "success"
        else:
            merged["phase"] = "idle"
        if include_snippet:
            merged["disabledReason"] = await _tencent_disabled_reason(page)
    return merged


async def _tencent_login_page(page) -> bool:
    """当前是否处于视频号登录页（URL 跳转 / qrconnect frame / 可见登录文案）。"""
    try:
        url = str(page.url or "").lower()
    except Exception:  # noqa: BLE001
        url = ""
    if "login" in url or "qrconnect" in url:
        return True
    try:
        for fr in page.frames:
            fu = str(fr.url or "").lower()
            if "login.html" in fu or "qrconnect" in fu:
                return True
    except Exception:  # noqa: BLE001
        pass
    try:
        return bool(await _visible_match_text(page, _TENCENT_LOGIN_TEXT_RE, limit=3))
    except Exception:  # noqa: BLE001
        return False


async def _tencent_form_ready(page) -> bool:
    """发布表单是否已挂载（任意 frame / open shadow DOM 内出现文件上传控件）。"""
    try:
        frames = list(page.frames)
    except Exception:  # noqa: BLE001
        return False
    for fr in frames:
        try:
            if await fr.locator('input[type="file"]').count() > 0:
                return True
        except Exception:  # noqa: BLE001
            continue
    return False


# ===========================================================================
# 微博：视频类型（原创/二创/转载）+ 内容声明（v1 旧版 / v2 新版界面）
# ===========================================================================
_V1_STATEMENT_MAP = {
    "内容无需标注": None,
    "内容为转载": "内容为转载",
    "含AI生成内容": "内容由AI生成",
    "含虚构演绎内容": "内容为虚构演绎",
}


async def _apply_weibo_statement_v1(page, statement: str, extra: str) -> None:
    if statement not in _V1_STATEMENT_MAP:
        raise RuntimeError(
            f"当前微博账号为旧版「内容声明」界面，不支持声明「{statement}」；"
            "请改选 内容无需标注 / 内容为转载 / 含AI生成内容 / 含虚构演绎内容"
        )
    if extra:
        _log("weibo", f"旧版界面不支持补充声明「{extra}」，已忽略")
    target = _V1_STATEMENT_MAP[statement]
    if not target:
        _log("weibo", "内容声明为「内容无需标注」，跳过设置")
        return
    trigger = page.get_by_text("内容声明", exact=True).first
    try:
        await trigger.wait_for(state="visible", timeout=5000)
    except Exception as exc:
        raise RuntimeError("微博发布页未找到「内容声明」入口") from exc
    await trigger.click(force=True)
    await page.wait_for_timeout(600)
    option = page.get_by_role("button", name=target, exact=True).first
    try:
        await option.wait_for(state="visible", timeout=5000)
    except Exception as exc:
        try:
            await page.keyboard.press("Escape")
        except Exception:
            pass
        raise RuntimeError(f"微博旧版内容声明中未找到选项「{target}」") from exc
    await option.click()
    await page.wait_for_timeout(500)
    _log("weibo", f"内容声明(旧版界面)已选择：{target}")


async def _apply_weibo_statement_v2(page, statement: str, extra: str) -> None:
    trigger = page.get_by_text("请进行内容声明", exact=False).first
    try:
        await trigger.wait_for(state="visible", timeout=5000)
    except Exception as exc:
        raise RuntimeError("微博发布页未找到「请进行内容声明」入口") from exc
    await trigger.click(force=True)
    await page.wait_for_timeout(900)
    panel = page.locator("div[class*='_panel_']").first
    try:
        await panel.wait_for(state="visible", timeout=3000)
    except Exception as exc:
        raise RuntimeError("微博新版「内容声明」面板未能展开") from exc

    async def click_option(text: str, timeout_ms: int = 4000) -> bool:
        label = page.locator("[class*='_optionLabel']").filter(has_text=text).first
        try:
            await label.wait_for(state="visible", timeout=timeout_ms)
        except Exception:
            return False
        btn = label.locator("xpath=ancestor::button[1]")
        try:
            if await btn.count():
                await btn.first.click(force=True)
            else:
                await label.click(force=True)
            return True
        except Exception:
            return False

    required_text = (statement or "内容无需标注").strip()
    if not await click_option(required_text):
        try:
            await page.keyboard.press("Escape")
        except Exception:
            pass
        raise RuntimeError(f"微博新版内容声明中未找到必选项「{required_text}」")
    await page.wait_for_timeout(400)

    if extra:
        if not await click_option(extra, 3000):
            try:
                await page.keyboard.press("Escape")
            except Exception:
                pass
            raise RuntimeError(f"微博新版内容声明中未找到补充声明「{extra}」")
        await page.wait_for_timeout(400)

    confirm_text = page.locator(".woo-button-content").filter(has_text="确定").first
    if await confirm_text.count() == 0:
        confirm_text = page.locator("div[class*='_footer_'] button").filter(has_text="确定").first
    if await confirm_text.count() == 0:
        raise RuntimeError("微博新版内容声明面板中未找到「确定」按钮")
    btn = confirm_text.locator("xpath=ancestor::button[1]")
    try:
        if await btn.count():
            await btn.first.click(force=True)
        else:
            await confirm_text.click(force=True)
    except Exception as exc:
        raise RuntimeError(f"微博内容声明「确定」点击失败：{exc}") from exc
    await page.wait_for_timeout(600)
    _log("weibo", f"内容声明(新版界面)已提交：必选={required_text}" + (f"，可选={extra}" if extra else ""))


class PatchedWeiBoVideo(WeiBoVideo):
    def __init__(
        self,
        *args,
        video_type: str = "原创",
        content_statement: str = "内容无需标注",
        extra_statement: str = "",
        **kwargs,
    ):
        super().__init__(*args, **kwargs)
        self.video_type = (video_type or "原创").strip()
        self.content_statement = (content_statement or "内容无需标注").strip()
        self.extra_statement = (extra_statement or "").strip()

    async def _select_type(self, page) -> None:  # type: ignore[override]
        vt = self.video_type
        label = page.locator("label.woo-radio-main").filter(
            has=page.locator(f'span.woo-radio-text:text-is("{vt}")')
        ).first
        try:
            await label.wait_for(state="visible", timeout=20000)
        except Exception as exc:
            raise RuntimeError(f"微博发布页未找到视频类型「{vt}」单选项") from exc
        await label.click(timeout=5000)
        await page.wait_for_timeout(500)
        checked = page.locator("label.woo-radio-main").filter(
            has=page.locator(f'span.woo-radio-text:text-is("{vt}")')
        ).locator("span.woo-radio-checked")
        if not await checked.count():
            try:
                await label.locator("input.woo-radio-input").check(force=True)
                await page.wait_for_timeout(400)
            except Exception:
                pass
        if not await checked.count():
            try:
                await page.get_by_role("radio", name=vt, exact=True).first.click(force=True)
                await page.wait_for_timeout(400)
            except Exception:
                pass
        if not await checked.count():
            raise RuntimeError(f"微博视频类型「{vt}」选择失败（未检测到选中态）")
        _log("weibo", f"视频类型已选择：{vt}")

    async def _select_declaration(self, page) -> None:  # type: ignore[override]
        statement = self.content_statement or "内容无需标注"
        extra = self.extra_statement or ""
        v2 = False
        try:
            v2 = await page.get_by_text("请进行内容声明", exact=False).count() > 0
        except Exception:
            v2 = False
        if v2:
            await _apply_weibo_statement_v2(page, statement, extra)
        else:
            await _apply_weibo_statement_v1(page, statement, extra)


__all__ = ["PatchedKSVideo", "PatchedTencentVideo", "PatchedWeiBoVideo"]
