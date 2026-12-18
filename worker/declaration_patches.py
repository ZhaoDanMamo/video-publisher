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

import re
import sys

# 延迟导入由 worker 在 ensure_upstream_on_path() 之后导入本模块完成。
from uploader.ks_uploader.main import KSVideo
from uploader.tencent_uploader.main import TencentVideo
from uploader.weibo_uploader.main import WeiBoVideo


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


async def _apply_tencent_original(page, original_category: str | None) -> None:
    """勾选视频号「原创声明」。

    兼容旧版（「视频为原创」label + 条款弹窗）与新版（declare-original-checkbox + 弹窗选择原创类型）。
    新版强制要求提供 original_category（与发布页「原创类型」选项文本一致）。
    """
    legacy = page.get_by_label("视频为原创")
    if await legacy.count():
        try:
            await legacy.check(timeout=5000)
        except Exception:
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
            except Exception:
                try:
                    await terms.click(force=True)
                except Exception:
                    pass
            btn = page.get_by_role("button", name="声明原创").first
            if await btn.count():
                await btn.click(timeout=5000)
        await page.wait_for_timeout(600)
        _log("tencent", "原创声明（旧版界面）已勾选")
        return

    entry = page.locator('div.label span:has-text("声明原创")').first
    checkbox = page.locator("div.declare-original-checkbox input.ant-checkbox-input").first
    if await entry.count() == 0 and await checkbox.count() == 0:
        raise RuntimeError("视频号发布页未找到「声明原创」入口（账号可能未获得原创声明资格）")
    if await checkbox.count():
        if await checkbox.is_disabled():
            raise RuntimeError("视频号「声明原创」开关不可用（账号可能不满足原创声明条件）")
        try:
            checked = await checkbox.is_checked()
        except Exception:
            checked = False
        if not checked:
            await checkbox.click(force=True)
            await page.wait_for_timeout(800)
    else:
        await entry.click(timeout=5000)
        await page.wait_for_timeout(800)

    dialog = page.locator("div.declare-original-dialog").first
    try:
        await dialog.wait_for(state="visible", timeout=5000)
    except Exception as exc:
        raise RuntimeError("视频号原创声明弹窗未出现，无法完成原创声明") from exc

    # 协议勾选
    agreement = dialog.locator('label:has-text("我已阅读并同意")').first
    if await agreement.count():
        inp = agreement.locator("input[type='checkbox']").first
        if await inp.count():
            try:
                if not await inp.is_checked():
                    await inp.click(force=True)
            except Exception:
                try:
                    await agreement.click(force=True)
                except Exception:
                    pass
        await page.wait_for_timeout(300)

    if not original_category:
        raise RuntimeError("视频号开启原创声明时必须指定原创类型（以发布页「原创类型」选项为准）")
    form_label = dialog.locator('div.original-type-form div.form-label:has-text("原创类型")').first
    if await form_label.count() == 0:
        form_label = dialog.locator('div.form-label:has-text("原创类型")').first
    if await form_label.count():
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
            except Exception:
                pass
            raise RuntimeError(f"视频号「原创类型」下拉中未找到「{original_category}」，请按发布页实际选项修改")
        await option.click(timeout=5000)
        await page.wait_for_timeout(800)
    else:
        _log("tencent", "发布页未出现「原创类型」选择项（忽略 originalCategory）")

    btn = dialog.locator('button:has-text("声明原创"):visible').first
    if await btn.count() == 0:
        btn = dialog.locator('button:has-text("声明原创")').first
    if await btn.count() == 0:
        btn = page.locator('button:has-text("声明原创"):visible').first
    if await btn.count() == 0:
        raise RuntimeError("视频号原创声明弹窗中未找到「声明原创」按钮")
    for _ in range(20):
        try:
            if not await btn.is_disabled():
                break
        except Exception:
            break
        await page.wait_for_timeout(200)
    try:
        if await btn.is_disabled():
            raise RuntimeError("视频号「声明原创」按钮不可用（请检查原创类型与协议勾选）")
    except RuntimeError:
        raise
    except Exception:
        pass
    await btn.click(timeout=5000)
    await page.wait_for_timeout(1000)
    try:
        if await checkbox.count() and not await checkbox.is_checked():
            raise RuntimeError("视频号原创声明未生效（勾选框仍未选中）")
    except RuntimeError:
        raise
    except Exception:
        pass
    _log("tencent", f"原创声明已开启（类型：{original_category}）")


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

    async def apply_original_statement(self, page) -> None:  # type: ignore[override]
        if self.is_original:
            await _apply_tencent_original(page, self.original_category)
        await _apply_tencent_mark_tag(
            page,
            self.mark_tag,
            self.repost_source,
            self.shoot_date,
            self.shoot_region,
        )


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
