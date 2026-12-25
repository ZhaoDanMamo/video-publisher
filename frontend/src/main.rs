mod ipc;

use ipc::*;
use leptos::prelude::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use wasm_bindgen::JsCast;
use wasm_bindgen_futures::spawn_local;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Publish,
    Accounts,
    Tasks,
    Settings,
}

impl View {
    fn index(self) -> usize {
        match self {
            View::Publish => 1,
            View::Accounts => 2,
            View::Tasks => 3,
            View::Settings => 4,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Toast {
    id: u64,
    kind: String,
    message: String,
}

/// 发布前检查项：显示在底部悬浮 Dock，可点击直接定位/解决。
#[derive(Clone, Debug, PartialEq)]
struct PublishBlocker {
    text: String,
    /// "video" | "accounts:<pid>" | "platform:<pid>" | "schedule" | ""
    action: String,
}

fn scroll_to_id(id: &str) {
    if let Some(el) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.get_element_by_id(id))
    {
        el.scroll_into_view();
    }
}

const THEME_KEY: &str = "vp_theme";

fn prefers_light_scheme() -> bool {
    web_sys::window()
        .and_then(|w| w.match_media("(prefers-color-scheme: light)").ok().flatten())
        .map(|m| m.matches())
        .unwrap_or(false)
}

fn load_theme_pref() -> String {
    web_sys::window()
        .and_then(|w| w.local_storage().ok().flatten())
        .and_then(|s| s.get_item(THEME_KEY).ok().flatten())
        .filter(|t| matches!(t.as_str(), "dark" | "light" | "auto"))
        .unwrap_or_else(|| "dark".to_string())
}

/// 把主题偏好（dark / light / auto）解析为实际外观写入 <html data-theme>，并持久化到本机。
fn apply_theme_pref(pref: &str) {
    let light = match pref {
        "light" => true,
        "dark" => false,
        _ => prefers_light_scheme(),
    };
    if let Some(root) = web_sys::window()
        .and_then(|w| w.document())
        .and_then(|d| d.document_element())
    {
        let _ = root.set_attribute("data-theme", if light { "light" } else { "dark" });
    }
    if let Some(storage) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = storage.set_item(THEME_KEY, pref);
    }
}

fn format_datetime_local(d: &js_sys::Date) -> String {
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}",
        d.get_full_year(),
        d.get_month() + 1,
        d.get_date(),
        d.get_hours(),
        d.get_minutes()
    )
}

fn schedule_one_hour_later() -> String {
    let d = js_sys::Date::new_0();
    d.set_time(d.get_time() + 60.0 * 60.0 * 1000.0);
    d.set_seconds(0);
    d.set_milliseconds(0);
    format_datetime_local(&d)
}

fn schedule_at_next(day_offset: u32, hour: u32) -> String {
    let d = js_sys::Date::new_0();
    if day_offset > 0 {
        d.set_date(d.get_date() + day_offset);
    }
    d.set_hours(hour);
    d.set_minutes(0);
    d.set_seconds(0);
    d.set_milliseconds(0);
    format_datetime_local(&d)
}

/// 下一个 hour:00（今天已过则顺延到明天）。
fn schedule_next_hour(hour: u32) -> String {
    let d = js_sys::Date::new_0();
    if d.get_hours() >= hour {
        d.set_date(d.get_date() + 1);
    }
    d.set_hours(hour);
    d.set_minutes(0);
    d.set_seconds(0);
    d.set_milliseconds(0);
    format_datetime_local(&d)
}

fn next_evening_label() -> &'static str {
    if js_sys::Date::new_0().get_hours() < 20 {
        "今晚 20:00"
    } else {
        "明晚 20:00"
    }
}

#[derive(Clone, Copy)]
struct AppCtx {
    /// 当前页面（发布页常驻保活，其它页面按需挂载；子组件可用它跳转）。
    view: RwSignal<View>,
    /// 从发布页「去账号矩阵登录」跳转时指定要打开的平台。
    pending_accounts_platform: RwSignal<Option<String>>,
    platforms: RwSignal<Vec<PlatformInfo>>,
    accounts: RwSignal<Vec<Account>>,
    /// 「原创 / 转载 / AI 生成」一键套用的自定义四平台映射（持久化在 SQLite）。
    preset_overrides: RwSignal<PresetOverrides>,
    tasks: RwSignal<Vec<Task>>,
    history: RwSignal<Vec<Task>>,
    settings: RwSignal<Settings>,
    info: RwSignal<Option<Value>>,
    toast: RwSignal<Option<Toast>>,
    /// 界面主题偏好：dark / light / auto（前端偏好，持久化在 localStorage）。
    theme: RwSignal<String>,
}

fn platform_label(id: &str) -> &'static str {
    match id {
        "douyin" => "抖音",
        "kuaishou" => "快手",
        "tencent" => "视频号",
        "weibo" => "微博",
        _ => "未知平台",
    }
}

fn platform_color(id: &str) -> &'static str {
    match id {
        "douyin" => "#161823",
        "kuaishou" => "#FF5000",
        "tencent" => "#07C160",
        "weibo" => "#E6162D",
        _ => "#64748b",
    }
}

fn platform_manage_url(id: &str) -> &'static str {
    match id {
        "douyin" => "https://creator.douyin.com/creator-micro/content/manage",
        "kuaishou" => "https://cp.kuaishou.com/article/manage/video?status=0",
        "tencent" => "https://channels.weixin.qq.com/platform/post/list",
        "weibo" => "https://weibo.com/",
        _ => "https://creator.douyin.com/",
    }
}

fn account_status_label(status: &str) -> &'static str {
    match status {
        "valid" => "登录有效",
        "invalid" => "已失效",
        "checking" => "检测中",
        _ => "待检测",
    }
}

fn account_status_class(status: &str) -> &'static str {
    match status {
        "valid" => "badge badge-valid",
        "invalid" => "badge badge-invalid",
        "checking" => "badge badge-checking",
        _ => "badge badge-unknown",
    }
}

fn task_status_label(status: &str) -> &'static str {
    match status {
        "queued" => "排队中",
        "running" => "发布中",
        "success" => "发布成功",
        "failed" => "发布失败",
        "cancelled" => "已取消",
        _ => "未知",
    }
}

fn task_status_class(status: &str) -> &'static str {
    match status {
        "queued" => "badge badge-queued",
        "running" => "badge badge-running",
        "success" => "badge badge-valid",
        "failed" => "badge badge-invalid",
        "cancelled" => "badge badge-unknown",
        _ => "badge badge-unknown",
    }
}

/// 真实模式任务（演练任务 result.fake == true）。
fn task_is_real(task: &Task) -> bool {
    task.result
        .as_ref()
        .and_then(|r| r.get("fake"))
        .and_then(|v| v.as_bool())
        == Some(false)
}

fn task_publish_status(task: &Task) -> Option<&Value> {
    task.result.as_ref()?.get("publishStatus")
}

fn task_effective_state(task: &Task) -> String {
    if let Some(state) = task.publish_state.as_deref().filter(|s| !s.is_empty()) {
        return state.to_string();
    }
    task_publish_status(task)
        .and_then(|s| s.get("state"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn error_code_hint(code: &str) -> &'static str {
    match code {
        "LOGIN_REQUIRED" => "账号登录态已失效，请到账号矩阵重新扫码登录后再发布或回查",
        "SMS_REQUIRED" => "需要短信验证码，请在弹窗中输入后继续",
        "RISK_CONTROL" => "可能触发平台风控/验证码，建议关闭无头模式后再试或稍后重试",
        "TIMEOUT" | "HEARTBEAT_TIMEOUT" => "执行超时或页面无响应，已终止进程组；可查看日志后重试",
        "FILE_ERROR" => "视频或封面文件不可读取，请重新选择文件",
        "NETWORK" => "网络异常或平台无法访问，请检查网络后重试",
        "PLATFORM_UI" => "未找到平台页面元素，平台可能改版，请查看失败现场与日志",
        "PLATFORM_REJECTED" => "平台审核未通过，请到平台后台查看具体原因",
        _ => "",
    }
}

fn short_minute(iso: &str) -> String {
    let s = iso.replace('T', " ");
    let trimmed = s.split('+').next().unwrap_or(&s);
    trimmed.chars().take(16).collect()
}

/// 任务中心显示用状态：成功任务进一步回显平台审核/发布状态。
fn task_publish_badge(task: &Task) -> (&'static str, &'static str) {
    if task.status == "success" {
        let state = task_effective_state(task);
        match state.as_str() {
            "published" => return ("已发布", "badge badge-valid"),
            "reviewing" => return ("审核中", "badge badge-warn"),
            "submitted" => return ("已提交", "badge badge-running"),
            "failed" => return ("平台未通过", "badge badge-invalid"),
            "draft" => return ("草稿已保存", "badge badge-unknown"),
            _ => {}
        }
    }
    (task_status_label(&task.status), task_status_class(&task.status))
}

/// 一次「视频发布」= 一个发布任务：同一 batch_id 下的各平台子任务归为一组展示。
#[derive(Clone, Debug, PartialEq)]
struct TaskGroup {
    key: String,
    tasks: Vec<Task>,
}

fn task_group_key(task: &Task) -> String {
    task.batch_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| task.id.clone())
}

fn platform_sort_key(pid: &str) -> usize {
    match pid {
        "douyin" => 1,
        "kuaishou" => 2,
        "tencent" => 3,
        "weibo" => 4,
        _ => 9,
    }
}

/// 按发布任务（batch_id）聚合平台子任务，保持各组首次出现顺序；组内按平台固定顺序排列。
fn group_tasks(tasks: Vec<Task>) -> Vec<TaskGroup> {
    let mut order: Vec<String> = Vec::new();
    let mut map: HashMap<String, Vec<Task>> = HashMap::new();
    for t in tasks {
        let key = task_group_key(&t);
        if !map.contains_key(&key) {
            order.push(key.clone());
        }
        map.entry(key).or_default().push(t);
    }
    order
        .into_iter()
        .map(|key| {
            let mut items = map.remove(&key).unwrap_or_default();
            items.sort_by_key(|t| platform_sort_key(&t.platform));
            TaskGroup { key, tasks: items }
        })
        .collect()
}

fn task_is_active(task: &Task) -> bool {
    matches!(task.status.as_str(), "queued" | "running") || task.awaiting_input.is_some()
}

fn task_is_failed(task: &Task) -> bool {
    matches!(task.status.as_str(), "failed" | "cancelled")
        || (task.status == "success" && task_effective_state(task) == "failed")
}

fn task_is_published(task: &Task) -> bool {
    task.status == "success" && task_effective_state(task) == "published"
}

/// 发布任务聚合状态（四类互斥，用于统计与筛选）：active / failed / published / reviewing。
fn group_bucket(group: &TaskGroup) -> &'static str {
    if group.tasks.iter().any(task_is_active) {
        return "active";
    }
    if group.tasks.iter().any(task_is_failed) {
        return "failed";
    }
    if !group.tasks.is_empty() && group.tasks.iter().all(task_is_published) {
        return "published";
    }
    "reviewing"
}

fn group_title(group: &TaskGroup) -> String {
    group
        .tasks
        .iter()
        .map(|t| t.title.trim())
        .find(|s| !s.is_empty())
        .unwrap_or("（无标题作品）")
        .to_string()
}

fn group_updated_at(group: &TaskGroup) -> String {
    group
        .tasks
        .iter()
        .map(|t| t.updated_at.as_str())
        .max()
        .unwrap_or("")
        .to_string()
}

fn group_progress(group: &TaskGroup) -> i64 {
    if group.tasks.is_empty() {
        return 0;
    }
    let sum: i64 = group.tasks.iter().map(|t| t.progress.clamp(0, 100)).sum();
    (sum / group.tasks.len() as i64).clamp(0, 100)
}

fn group_badge(group: &TaskGroup) -> (String, &'static str) {
    let total = group.tasks.len();
    let published = group.tasks.iter().filter(|t| task_is_published(t)).count();
    let failed = group.tasks.iter().filter(|t| task_is_failed(t)).count();
    match group_bucket(group) {
        "active" => {
            let done = group
                .tasks
                .iter()
                .filter(|t| matches!(t.status.as_str(), "success" | "failed" | "cancelled"))
                .count();
            (format!("进行中 {done}/{total}"), "badge badge-running")
        }
        "failed" => {
            if failed >= total {
                ("发布失败".to_string(), "badge badge-invalid")
            } else {
                (format!("部分失败 {failed}/{total}"), "badge badge-invalid")
            }
        }
        "published" => (format!("已发布 {published}/{total}"), "badge badge-valid"),
        _ => {
            let waiting = total.saturating_sub(published + failed);
            (format!("待审核 {waiting}/{total}"), "badge badge-warn")
        }
    }
}

fn task_can_refresh(task: &Task, accounts: &[Account]) -> bool {
    if task.status != "success"
        || !task_is_real(task)
        || !matches!(task.platform.as_str(), "douyin" | "kuaishou" | "tencent")
    {
        return false;
    }
    let account_invalid = accounts
        .iter()
        .any(|a| a.id == task.account_id && a.status == "invalid");
    !account_invalid
}

/// 视频选择仅允许 mp4 / mov 格式（扩展名忽略大小写）。
fn video_file_supported(path: &str) -> bool {
    let p = path.trim().to_ascii_lowercase();
    p.ends_with(".mp4") || p.ends_with(".mov")
}

fn file_name(path: &str) -> String {
    path.rsplit(|c| c == '/' || c == '\\')
        .next()
        .unwrap_or(path)
        .to_string()
}

fn short_time(iso: &str) -> String {
    let s = iso.replace('T', " ");
    let trimmed = s.split('+').next().unwrap_or(&s);
    trimmed.chars().take(19).collect()
}

fn info_field(ctx: AppCtx, path: &'static [&'static str]) -> String {
    let info = ctx.info.get();
    let mut cur = info.as_ref();
    for key in path {
        cur = cur.and_then(|v| v.get(*key));
    }
    cur.and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .unwrap_or_else(|| "—".to_string())
}

fn show_toast(ctx: &AppCtx, kind: &str, message: &str) {
    let id = js_sys::Date::now() as u64;
    ctx.toast.set(Some(Toast {
        id,
        kind: kind.to_string(),
        message: message.to_string(),
    }));
    let toast = ctx.toast;
    spawn_local(async move {
        gloo_timers::future::TimeoutFuture::new(3200).await;
        if toast.get_untracked().map(|t| t.id == id).unwrap_or(false) {
            toast.set(None);
        }
    });
}

fn refresh_accounts(ctx: AppCtx) {
    spawn_local(async move {
        if let Ok(list) = fetch_accounts().await {
            ctx.accounts.set(list);
        }
    });
}

fn refresh_tasks(ctx: AppCtx) {
    spawn_local(async move {
        if let Ok(list) = fetch_tasks(100).await {
            ctx.tasks.set(list);
        }
        if let Ok(list) = fetch_history(100).await {
            ctx.history.set(list);
        }
    });
}

#[derive(Clone, Copy)]
struct DeclSignals {
    content: RwSignal<String>,
    video_type: RwSignal<String>,
    is_original: RwSignal<bool>,
    original_category: RwSignal<String>,
    repost_source: RwSignal<String>,
    shoot_date: RwSignal<String>,
    shoot_region: RwSignal<String>,
    extra_statement: RwSignal<String>,
}

impl DeclSignals {
    fn new(content: &str, video_type: &str) -> Self {
        Self {
            content: RwSignal::new(content.to_string()),
            video_type: RwSignal::new(video_type.to_string()),
            is_original: RwSignal::new(false),
            original_category: RwSignal::new(String::new()),
            repost_source: RwSignal::new(String::new()),
            shoot_date: RwSignal::new(String::new()),
            shoot_region: RwSignal::new(String::new()),
            extra_statement: RwSignal::new(String::new()),
        }
    }

    fn apply(&self, action: &PresetAction) {
        self.content.set(action.content_declaration.clone());
        if let Some(vt) = &action.video_type {
            self.video_type.set(vt.clone());
        }
        if let Some(orig) = action.is_original {
            self.is_original.set(orig);
            if !orig {
                self.original_category.set(String::new());
            }
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "content": self.content.get(),
            "videoType": self.video_type.get(),
            "isOriginal": self.is_original.get(),
            "originalCategory": self.original_category.get(),
            "repostSource": self.repost_source.get(),
            "shootDate": self.shoot_date.get(),
            "shootRegion": self.shoot_region.get(),
            "extraStatement": self.extra_statement.get(),
        })
    }

    fn load_json(&self, value: Option<&Value>) {
        let Some(v) = value else { return };
        if let Some(s) = v.get("content").and_then(Value::as_str) {
            self.content.set(s.to_string());
        }
        if let Some(s) = v.get("videoType").and_then(Value::as_str) {
            self.video_type.set(s.to_string());
        }
        if let Some(b) = v.get("isOriginal").and_then(Value::as_bool) {
            self.is_original.set(b);
        }
        if let Some(s) = v.get("originalCategory").and_then(Value::as_str) {
            self.original_category.set(s.to_string());
        }
        if let Some(s) = v.get("repostSource").and_then(Value::as_str) {
            self.repost_source.set(s.to_string());
        }
        if let Some(s) = v.get("shootDate").and_then(Value::as_str) {
            self.shoot_date.set(s.to_string());
        }
        if let Some(s) = v.get("shootRegion").and_then(Value::as_str) {
            self.shoot_region.set(s.to_string());
        }
        if let Some(s) = v.get("extraStatement").and_then(Value::as_str) {
            self.extra_statement.set(s.to_string());
        }
    }
}

#[derive(Clone, Copy)]
struct AllDecls {
    douyin: DeclSignals,
    kuaishou: DeclSignals,
    tencent: DeclSignals,
    weibo: DeclSignals,
}

impl AllDecls {
    fn new() -> Self {
        Self {
            douyin: DeclSignals::new("无需添加自主声明", ""),
            kuaishou: DeclSignals::new("内容无需添加声明", ""),
            tencent: DeclSignals::new("无需标注", ""),
            weibo: DeclSignals::new("内容无需标注", "原创"),
        }
    }

    fn for_platform(&self, id: &str) -> Option<DeclSignals> {
        match id {
            "douyin" => Some(self.douyin),
            "kuaishou" => Some(self.kuaishou),
            "tencent" => Some(self.tencent),
            "weibo" => Some(self.weibo),
            _ => None,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "douyin": self.douyin.to_json(),
            "kuaishou": self.kuaishou.to_json(),
            "tencent": self.tencent.to_json(),
            "weibo": self.weibo.to_json(),
        })
    }

    fn load_json(&self, value: Option<&Value>) {
        let Some(v) = value else { return };
        self.douyin.load_json(v.get("douyin"));
        self.kuaishou.load_json(v.get("kuaishou"));
        self.tencent.load_json(v.get("tencent"));
        self.weibo.load_json(v.get("weibo"));
    }

    fn is_pristine(&self) -> bool {
        self.douyin.content.get() == "无需添加自主声明"
            && self.kuaishou.content.get() == "内容无需添加声明"
            && self.tencent.content.get() == "无需标注"
            && !self.tencent.is_original.get()
            && self.tencent.original_category.get().trim().is_empty()
            && self.tencent.repost_source.get().trim().is_empty()
            && self.tencent.shoot_date.get().trim().is_empty()
            && self.tencent.shoot_region.get().trim().is_empty()
            && self.weibo.content.get() == "内容无需标注"
            && self.weibo.video_type.get() == "原创"
            && self.weibo.extra_statement.get().trim().is_empty()
    }

    fn apply_preset(
        &self,
        kind: PresetKind,
        platforms: &[PlatformInfo],
        overrides: &PresetOverrides,
    ) -> usize {
        let mut applied = 0;
        for p in platforms {
            let Some(decl) = self.for_platform(&p.id) else { continue };
            let action = effective_preset_action(p, kind, overrides);
            decl.apply(&action);
            applied += 1;
        }
        applied
    }
}

/// 某平台在某套一键套用下的系统默认映射。
fn default_preset_action(meta: &PlatformInfo, kind: PresetKind) -> PresetAction {
    match kind {
        PresetKind::Original => meta.declaration.presets.original.clone(),
        PresetKind::Repost => meta.declaration.presets.repost.clone(),
        PresetKind::Ai => meta.declaration.presets.ai.clone(),
    }
}

/// 用户已自定义则该平台沿用保存值，否则使用系统默认映射。
fn effective_preset_action(
    meta: &PlatformInfo,
    kind: PresetKind,
    overrides: &PresetOverrides,
) -> PresetAction {
    overrides
        .map(kind)
        .get(&meta.id)
        .cloned()
        .unwrap_or_else(|| default_preset_action(meta, kind))
}

fn platform_short_note(id: &str) -> &'static str {
    match id {
        "douyin" => "支持定时 / 双封面 / 合集 / 自主声明",
        "kuaishou" => "支持定时 / 封面 / 合集 / 作者声明",
        "tencent" => "支持定时 / 双封面 / 合集 / 短标题 / 视频标注 + 原创声明",
        "weibo" => "标题 ≤ 30 字 / 封面必填且 < 5MB / 暂不支持定时 / 类型必选",
        _ => "",
    }
}

/// 平台独立标题输入上限（与融媒宝发布设置一致；视频号独立标题为 0-16 字）。
fn override_title_limit(id: &str) -> usize {
    match id {
        "tencent" => 16,
        _ => 30,
    }
}

/// 平台独立简介输入上限（融媒宝：快手 0/500，其余 0/1000）。
fn override_desc_limit(id: &str) -> usize {
    match id {
        "kuaishou" => 500,
        _ => 1000,
    }
}

/// 与后端 `title_limit` 保持一致：抖音/微博标题最多 30 字；其他平台不限制。
fn platform_title_limit(id: &str) -> Option<usize> {
    match id {
        "douyin" | "weibo" => Some(30),
        _ => None,
    }
}

#[derive(Clone, Copy)]
struct PlatformExtra {
    title: RwSignal<String>,
    desc: RwSignal<String>,
}

impl PlatformExtra {
    fn new() -> Self {
        Self {
            title: RwSignal::new(String::new()),
            desc: RwSignal::new(String::new()),
        }
    }

    fn to_json(&self) -> Value {
        json!({ "title": self.title.get(), "desc": self.desc.get() })
    }

    fn load_json(&self, value: Option<&Value>) {
        let Some(v) = value else { return };
        if let Some(s) = v.get("title").and_then(Value::as_str) {
            self.title.set(s.to_string());
        }
        if let Some(s) = v.get("desc").and_then(Value::as_str) {
            self.desc.set(s.to_string());
        }
    }
}

#[derive(Clone, Copy)]
struct AllExtras {
    douyin: PlatformExtra,
    kuaishou: PlatformExtra,
    tencent: PlatformExtra,
    weibo: PlatformExtra,
}

impl AllExtras {
    fn new() -> Self {
        Self {
            douyin: PlatformExtra::new(),
            kuaishou: PlatformExtra::new(),
            tencent: PlatformExtra::new(),
            weibo: PlatformExtra::new(),
        }
    }

    fn for_platform(&self, id: &str) -> Option<PlatformExtra> {
        match id {
            "douyin" => Some(self.douyin),
            "kuaishou" => Some(self.kuaishou),
            "tencent" => Some(self.tencent),
            "weibo" => Some(self.weibo),
            _ => None,
        }
    }

    fn to_json(&self) -> Value {
        json!({
            "douyin": self.douyin.to_json(),
            "kuaishou": self.kuaishou.to_json(),
            "tencent": self.tencent.to_json(),
            "weibo": self.weibo.to_json(),
        })
    }

    fn load_json(&self, value: Option<&Value>) {
        let Some(v) = value else { return };
        self.douyin.load_json(v.get("douyin"));
        self.kuaishou.load_json(v.get("kuaishou"));
        self.tencent.load_json(v.get("tencent"));
        self.weibo.load_json(v.get("weibo"));
    }

    fn is_pristine(&self) -> bool {
        [self.douyin, self.kuaishou, self.tencent, self.weibo]
            .iter()
            .all(|e| e.title.get().trim().is_empty() && e.desc.get().trim().is_empty())
    }
}

fn split_region(raw: &str) -> Vec<String> {
    raw.split(|c: char| c == '/' || c == '／' || c == ',' || c == '，' || c == '>' || c == '→')
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
}

/// 品牌标记：与桌面应用图标同源（信号橙底 + 播放三角 + 两道广播弧线）。
#[component]
fn BrandMark() -> impl IntoView {
    view! {
        <svg class="brand-mark" viewBox="0 0 64 64" aria-hidden="true">
            <path d="M8.5 26.7L8.5 37.3Q8.5 45.0 15.3 41.3L25.0 36.0Q32.5 32.0 25.0 28.0L15.3 22.7Q8.5 19.0 8.5 26.7Z" fill="#FFF6EE"/>
            <path d="M36.5 17.6A21.5 21.5 0 0 1 36.5 46.4" fill="none" stroke="#FFF6EE" stroke-width="4.6" stroke-linecap="round"/>
            <path d="M43.9 10.9A31.5 31.5 0 0 1 43.9 53.1" fill="none" stroke="#FFF6EE" stroke-width="4.6" stroke-linecap="round" opacity="0.62"/>
        </svg>
    }
}

/// 统一的线性图标组件（内联 SVG，不依赖图标库）。
#[component]
fn Icon(#[prop(into)] name: String) -> impl IntoView {
    match name.as_str() {
        "rocket" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M4.5 16.5c-1.5 1.26-2 5-2 5s3.74-.5 5-2c.71-.84.7-2.13-.09-2.91a2.18 2.18 0 0 0-2.91-.09Z"/>
                <path d="m12 15-3-3a22 22 0 0 1 2-3.95A12.88 12.88 0 0 1 22 2c0 2.72-.78 7.5-6 11a22.35 22.35 0 0 1-4 2Z"/>
                <path d="M9 12H4s.55-3.03 2-4c1.62-1.08 5 0 5 0"/>
                <path d="M12 15v5s3.03-.55 4-2c1.08-1.62 0-5 0-5"/>
            </svg>
        }.into_any(),
        "users" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M16 21v-2a4 4 0 0 0-4-4H6a4 4 0 0 0-4 4v2"/>
                <circle cx="9" cy="7" r="4"/>
                <path d="M22 21v-2a4 4 0 0 0-3-3.87"/>
                <path d="M16 3.13a4 4 0 0 1 0 7.75"/>
            </svg>
        }.into_any(),
        "tasks" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M9 6h11"/><path d="M9 12h11"/><path d="M9 18h11"/>
                <circle cx="4" cy="6" r="1"/><circle cx="4" cy="12" r="1"/><circle cx="4" cy="18" r="1"/>
            </svg>
        }.into_any(),
        "assets" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M3 7a2 2 0 0 1 2-2h4l2 2h8a2 2 0 0 1 2 2v7a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/>
            </svg>
        }.into_any(),
        "settings" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M4 21v-7"/><path d="M4 10V3"/><path d="M12 21v-9"/><path d="M12 8V3"/>
                <path d="M20 21v-5"/><path d="M20 12V3"/><path d="M1 14h6"/><path d="M9 8h6"/><path d="M17 16h6"/>
            </svg>
        }.into_any(),
        "video" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="2" y="4" width="20" height="16" rx="3"/><path d="m10 9 5 3-5 3Z"/>
            </svg>
        }.into_any(),
        "shield" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M12 22s8-4 8-10V5l-8-3-8 3v7c0 6 8 10 8 10Z"/><path d="m9 12 2 2 4-4"/>
            </svg>
        }.into_any(),
        "refresh" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M21 12a9 9 0 1 1-2.64-6.36"/><path d="M21 3v6h-6"/>
            </svg>
        }.into_any(),
        "send" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m22 2-7 20-4-9-9-4Z"/><path d="M22 2 11 13"/>
            </svg>
        }.into_any(),
        "spark" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m12 3-1.9 5.8a2 2 0 0 1-1.3 1.3L3 12l5.8 1.9a2 2 0 0 1 1.3 1.3L12 21l1.9-5.8a2 2 0 0 1 1.3-1.3L21 12l-5.8-1.9a2 2 0 0 1-1.3-1.3Z"/>
            </svg>
        }.into_any(),
        "close" => view! {
            <svg class="svg-icon" viewBox="0 0 26 26" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" aria-hidden="true">
                <path d="M18 6 6 18"/><path d="m6 6 12 12"/>
            </svg>
        }.into_any(),
        "upload" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M21 15v4a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2v-4"/>
                <path d="m17 8-5-5-5 5"/><path d="M12 3v12"/>
            </svg>
        }.into_any(),
        "phone" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="7" y="2" width="10" height="20" rx="2"/><path d="M11 18h2"/>
            </svg>
        }.into_any(),
        "back" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m15 18-6-6 6-6"/>
            </svg>
        }.into_any(),
        "forward" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m9 18 6-6-6-6"/>
            </svg>
        }.into_any(),
        "home" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="m3 10 9-7 9 7v10a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2Z"/><path d="M9 22V12h6v10"/>
            </svg>
        }.into_any(),
        "trash" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M3 6h18"/><path d="M8 6V4h8v2"/><path d="m19 6-1 14H6L5 6"/><path d="M10 11v6"/><path d="M14 11v6"/>
            </svg>
        }.into_any(),
        "sun" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <circle cx="12" cy="12" r="4"/>
                <path d="M12 2v2"/><path d="M12 20v2"/><path d="m4.93 4.93 1.41 1.41"/><path d="m17.66 17.66 1.41 1.41"/>
                <path d="M2 12h2"/><path d="M20 12h2"/><path d="m6.34 17.66-1.41 1.41"/><path d="m19.07 4.93-1.41 1.41"/>
            </svg>
        }.into_any(),
        "moon" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <path d="M21 12.79A9 9 0 1 1 11.21 3 7 7 0 0 0 21 12.79Z"/>
            </svg>
        }.into_any(),
        "auto" => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
                <rect x="2" y="3" width="20" height="14" rx="2"/><path d="M8 21h8"/><path d="M12 17v4"/>
            </svg>
        }.into_any(),
        _ => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
                <circle cx="12" cy="12" r="8"/>
            </svg>
        }.into_any(),
    }
}

const LOGO_DOUYIN: &str = "M16 8.24537V15.5C16 19.0899 13.0899 22 9.5 22C5.91015 22 3 19.0899 3 15.5C3 11.9101 5.91015 9 9.5 9C10.0163 9 10.5185 9.06019 11 9.17393V12.3368C10.5454 12.1208 10.0368 12 9.5 12C7.567 12 6 13.567 6 15.5C6 17.433 7.567 19 9.5 19C11.433 19 13 17.433 13 15.5V2H16C16 4.76142 18.2386 7 21 7V10C19.1081 10 17.3696 9.34328 16 8.24537Z";
const LOGO_KUAISHOU: &str = "M18.315 12.264c2.33 0 4.218 1.88 4.218 4.2V19.8c0 2.32-1.888 4.2-4.218 4.2h-6.202a4.218 4.218 0 0 1-4.023-2.938l-3.676 1.833a2.04 2.04 0 0 1-2.731-.903 2.015 2.015 0 0 1-.216-.907v-5.94a2.03 2.03 0 0 1 2.035-2.024 2.044 2.044 0 0 1 .919.218l3.673 1.85a4.218 4.218 0 0 1 4.02-2.925zm-.062 2.162h-6.078c-1.153 0-2.09.921-2.108 2.065v3.247c0 1.148.925 2.081 2.073 2.1h6.113c1.153 0 2.09-.922 2.109-2.065v-3.247a2.104 2.104 0 0 0-2.074-2.1zM4.18 15.72a.554.554 0 0 0-.555.542v3.734a.556.556 0 0 0 .798.496l.01-.004 3.463-1.756V17.51l-3.467-1.73a.557.557 0 0 0-.249-.06zM9.28 0a5.667 5.667 0 0 1 4.98 2.965 4.921 4.921 0 0 1 3.36-1.317c2.714 0 4.913 2.177 4.913 4.863 0 2.686-2.2 4.863-4.912 4.863a4.921 4.921 0 0 1-3.996-2.034 5.651 5.651 0 0 1-4.345 2.034c-3.131 0-5.67-2.546-5.67-5.687C3.61 2.546 6.149 0 9.28 0Zm8.34 3.926c-1.441 0-2.61 1.157-2.61 2.585s1.169 2.585 2.61 2.585c1.443 0 2.612-1.157 2.612-2.585s-1.169-2.585-2.611-2.585zM9.28 2.287a3.395 3.395 0 0 0-3.39 3.4c0 1.877 1.518 3.4 3.39 3.4a3.395 3.395 0 0 0 3.39-3.4c0-1.878-1.518-3.4-3.39-3.4z";
const LOGO_TENCENT: &str = "M19.1937 3.18117C20.3555 2.71123 21.3487 3.16205 21.8663 4.45774C23.2592 7.94366 19.9988 21.1333 17.4407 21.1333C16.6131 21.1333 15.7836 20.4447 14.8173 19.2068C14.3818 18.6489 13.9272 17.9838 13.4597 17.2333C13.0858 16.6328 12.7182 16.0015 12.3651 15.3626L12.0001 14.6901L11.9825 14.722C11.5257 15.5772 11.0385 16.4327 10.5399 17.2333C10.0725 17.9838 9.61783 18.6489 9.18231 19.2068C8.21598 20.4447 7.38653 21.1333 6.55888 21.1333C4.00086 21.1333 0.740407 7.94366 2.13327 4.45778C2.6509 3.16204 3.64414 2.71123 4.80589 3.18117C5.6482 3.5219 6.57782 4.3366 7.61665 5.55703C8.23486 6.28331 8.88155 7.14336 9.54718 8.11022C10.2842 9.18072 11.0062 10.3255 11.6841 11.4699L12.0002 12.0085L12.3156 11.4699C12.8578 10.5544 13.4284 9.63861 14.0123 8.76083L14.4524 8.11022C15.1181 7.14336 15.7648 6.28331 16.383 5.55703C17.4218 4.3366 18.3514 3.5219 19.1937 3.18117ZM4.32415 4.35258C3.83357 4.15413 3.58079 4.26886 3.31915 4.92382C2.86195 6.06804 3.05394 8.9514 3.73172 12.1871L3.89027 12.9114L4.06441 13.6438C4.91993 17.1047 6.15077 19.8682 6.55888 19.8682C6.83822 19.8682 7.44795 19.362 8.17369 18.4323C8.57863 17.9136 9.00904 17.284 9.45462 16.5685C9.8163 15.9877 10.1733 15.3745 10.5167 14.7531L10.9319 13.9859L11.2802 13.315L10.916 12.6774L10.5842 12.1107C9.91996 10.9892 9.21275 9.86797 8.49374 8.82358C7.85084 7.88975 7.22921 7.06302 6.64196 6.37311C5.72617 5.29724 4.92611 4.59608 4.32415 4.35258ZM20.6804 4.92377C20.4188 4.26886 20.1661 4.15413 19.6755 4.35258C19.0735 4.59608 18.2735 5.29724 17.3577 6.37311C16.7704 7.06302 16.1488 7.88975 15.5059 8.82358C14.9307 9.6591 14.363 10.5438 13.8189 11.4384L13.2452 12.3998L12.7184 13.315L12.8991 13.6647L13.1443 14.1298C13.5889 14.9621 14.0628 15.7941 14.545 16.5685C14.9906 17.284 15.421 17.9136 15.8259 18.4323C16.5517 19.362 17.1614 19.8682 17.4407 19.8682C17.8488 19.8682 19.0797 17.1047 19.9352 13.6438L20.1094 12.9114C20.9137 9.3881 21.1715 6.1528 20.6804 4.92377Z";
const LOGO_WEIBO: &str = "M4.27799 8.59201C7.05085 5.8217 10.282 4.55876 11.4966 5.77587C12.0338 6.31312 12.0848 7.23996 11.741 8.34757C11.5628 8.9052 12.2655 8.5971 12.2655 8.5971C14.5062 7.66008 16.4618 7.60407 17.1747 8.62511C17.5541 9.16746 17.5184 9.93133 17.1671 10.8149C17.0041 11.2223 17.2154 11.2859 17.5261 11.3776C18.789 11.7697 20.1945 12.7144 20.1945 14.3822C20.1945 17.1448 16.2148 20.6205 10.2311 20.6205C5.66569 20.6205 1.00098 18.4078 1.00098 14.7692C1.00098 12.8671 2.20535 10.6672 4.27799 8.59201ZM16.4108 14.3338C16.174 11.9429 13.0294 10.2954 9.38829 10.657C5.74717 11.016 2.9845 13.2465 3.2213 15.6375C3.4581 18.0309 6.60271 19.6758 10.2438 19.3168C13.885 18.9552 16.6451 16.7247 16.4108 14.3338ZM6.16221 14.4382C6.91589 12.9104 8.87395 12.0473 10.6079 12.4979C12.4005 12.9614 13.3146 14.6521 12.5838 16.2969C11.8403 17.98 9.70148 18.8763 7.88856 18.2906C6.13674 17.7254 5.39579 15.9965 6.16221 14.4382ZM8.8765 15.0162C8.31378 14.7794 7.58556 15.0238 7.23672 15.5687C6.88279 16.1162 7.0483 16.7705 7.60847 17.0252C8.17628 17.2823 8.93252 17.0379 9.2839 16.4752C9.63019 15.9074 9.44686 15.2581 8.8765 15.0162ZM10.2642 14.4382C10.0478 14.3542 9.77787 14.456 9.65056 14.6699C9.52834 14.8838 9.59709 15.1282 9.81352 15.2173C10.0325 15.309 10.3151 15.2046 10.4424 14.9856C10.5647 14.7666 10.4857 14.5197 10.2642 14.4382ZM15.9576 2.92408C17.9258 2.50649 20.0545 3.12017 21.5008 4.71918C22.947 6.31822 23.3341 8.50034 22.7204 10.4228C22.5796 10.8639 22.1036 11.1075 21.6612 10.9626C21.2181 10.8174 20.9762 10.3438 21.1188 9.90078C21.5568 8.54108 21.2806 6.98652 20.2531 5.84971C19.2244 4.71154 17.712 4.27613 16.3115 4.57404C15.8558 4.67099 15.41 4.37994 15.3109 3.92475C15.2115 3.46897 15.5018 3.02078 15.9576 2.92408ZM16.584 5.84971C17.5414 5.64601 18.5802 5.94392 19.283 6.72307C19.9858 7.50222 20.1742 8.56655 19.8737 9.49847C19.7511 9.87865 19.3409 10.089 18.9596 9.96443C18.5777 9.83967 18.3714 9.43227 18.4962 9.04779C18.6464 8.59201 18.5522 8.07258 18.2085 7.69064C17.8622 7.31125 17.3555 7.16611 16.887 7.26542C16.4949 7.35199 16.1104 7.09991 16.0263 6.71034C15.9423 6.31822 16.1917 5.93316 16.584 5.84971Z";

/// 真实平台图标（内联品牌 SVG，来源：Simple Icons / Remix Icon，保留原品牌造型）。
#[component]
fn PlatformLogo(#[prop(into)] platform: String) -> impl IntoView {
    match platform.as_str() {
        "douyin" => view! {
            <svg class="platform-logo" viewBox="0 0 24 24" role="img" aria-label="抖音">
                <path fill="#25F4EE" transform="translate(-0.9 -0.6)" d=LOGO_DOUYIN/>
                <path fill="#FE2C55" transform="translate(0.9 0.6)" d=LOGO_DOUYIN/>
                <path fill="#FFFFFF" d=LOGO_DOUYIN/>
            </svg>
        }.into_any(),
        "kuaishou" => view! {
            <svg class="platform-logo" viewBox="0 0 24 24" role="img" aria-label="快手">
                <path fill="#FFFFFF" d=LOGO_KUAISHOU/>
            </svg>
        }.into_any(),
        "tencent" => view! {
            <svg class="platform-logo" viewBox="0 0 24 24" role="img" aria-label="视频号">
                <path fill="#FFFFFF" d=LOGO_TENCENT/>
            </svg>
        }.into_any(),
        "weibo" => view! {
            <svg class="platform-logo" viewBox="0 0 24 24" role="img" aria-label="微博">
                <path fill="#FFFFFF" d=LOGO_WEIBO/>
            </svg>
        }.into_any(),
        _ => view! {
            <svg class="platform-logo" viewBox="0 0 24 24" role="img" aria-label="平台">
                <circle cx="12" cy="12" r="5" fill="#FFFFFF"/>
            </svg>
        }.into_any(),
    }
}

#[component]
fn App() -> impl IntoView {
    let view = RwSignal::new(View::Publish);
    let ctx = AppCtx {
        view,
        pending_accounts_platform: RwSignal::new(None),
        platforms: RwSignal::new(Vec::new()),
        accounts: RwSignal::new(Vec::new()),
        preset_overrides: RwSignal::new(PresetOverrides::default()),
        tasks: RwSignal::new(Vec::new()),
        history: RwSignal::new(Vec::new()),
        settings: RwSignal::new(Settings::default()),
        info: RwSignal::new(None),
        toast: RwSignal::new(None),
        theme: RwSignal::new(load_theme_pref()),
    };
    provide_context(ctx);

    // 界面主题：写入 <html data-theme> 并保存偏好；「跟随系统」时监听系统外观切换
    Effect::new(move |_| {
        apply_theme_pref(&ctx.theme.get());
    });
    spawn_local(async move {
        if let Some(mql) = web_sys::window()
            .and_then(|w| w.match_media("(prefers-color-scheme: light)").ok().flatten())
        {
            let cb = wasm_bindgen::closure::Closure::<dyn FnMut()>::new(move || {
                if ctx.theme.get_untracked() == "auto" {
                    apply_theme_pref("auto");
                }
            });
            let target: &web_sys::EventTarget = mql.as_ref();
            let _ = target.add_event_listener_with_callback("change", cb.as_ref().unchecked_ref());
            cb.forget();
        }
    });

    // 首次加载
    spawn_local(async move {
        if let Ok(list) = fetch_platforms().await {
            ctx.platforms.set(list);
        }
        if let Ok(s) = fetch_settings().await {
            ctx.settings.set(s);
        }
        if let Ok(ov) = fetch_preset_overrides().await {
            ctx.preset_overrides.set(ov);
        }
        if let Ok(list) = fetch_accounts().await {
            ctx.accounts.set(list);
        }
        if let Ok(info) = fetch_app_info().await {
            ctx.info.set(Some(info));
        }
        if let Ok(list) = fetch_tasks(100).await {
            ctx.tasks.set(list);
        }
        if let Ok(list) = fetch_history(100).await {
            ctx.history.set(list);
        }
    });

    // 任务轮询：有进行中/等待验证码任务时 250ms（进度条频繁刷新），空闲时 1.5s；
    // 账号与发布历史每 1.5s 同步一次；同时监听平台状态变化发出通知。
    spawn_local(async move {
        let mut interval_ms: u32 = 250;
        let mut prev_states: HashMap<String, String> = HashMap::new();
        let mut first = true;
        let mut last_slow = js_sys::Date::now();
        loop {
            gloo_timers::future::TimeoutFuture::new(interval_ms).await;
            let mut active = false;
            if let Ok(list) = fetch_tasks(100).await {
                if !first {
                    for t in &list {
                        let state = task_effective_state(t);
                        if state.is_empty() {
                            continue;
                        }
                        if let Some(prev) = prev_states.get(&t.id) {
                            if prev != &state {
                                let label = platform_label(&t.platform);
                                match state.as_str() {
                                    "published" => show_toast(
                                        &ctx,
                                        "success",
                                        &format!("{label}：平台审核通过，已发布"),
                                    ),
                                    "failed" => show_toast(
                                        &ctx,
                                        "error",
                                        &format!("{label}：平台未通过审核，请到任务详情查看"),
                                    ),
                                    _ => {}
                                }
                            }
                        }
                    }
                }
                prev_states = list
                    .iter()
                    .map(|t| (t.id.clone(), task_effective_state(t)))
                    .collect();
                first = false;
                active = list.iter().any(|t| {
                    matches!(t.status.as_str(), "queued" | "running")
                        || t.awaiting_input.is_some()
                });
                if ctx.tasks.get_untracked() != list {
                    ctx.tasks.set(list);
                }
            }
            let now = js_sys::Date::now();
            if first || now - last_slow >= 1500.0 {
                last_slow = now;
                if let Ok(list) = fetch_history(100).await {
                    if ctx.history.get_untracked() != list {
                        ctx.history.set(list);
                    }
                }
                if let Ok(list) = fetch_accounts().await {
                    if ctx.accounts.get_untracked() != list {
                        ctx.accounts.set(list);
                    }
                }
            }
            interval_ms = if active { 250 } else { 1500 };
        }
    });

    // 后台自动回查由 Rust 侧持久化调度（next_check_at / checks / 失败退避 / 跨重启延续）
    spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(15_000).await;
            if let Ok(Some(_)) = auto_refresh_status_once().await {
                if let Ok(list) = fetch_tasks(100).await {
                    ctx.tasks.set(list);
                }
                if let Ok(list) = fetch_history(100).await {
                    ctx.history.set(list);
                }
            }
        }
    });

    let page_title = move || match view.get() {
        View::Publish => "发布中心",
        View::Accounts => "账号矩阵",
        View::Tasks => "任务与审核",
        View::Settings => "系统设置",
    };
    let page_sub = move || match view.get() {
        View::Publish => "上传视频、自动抓取封面并一键分发到四个平台",
        View::Accounts => "内嵌浏览器直连平台：扫码登录、查看账号并管理作品资产",
        View::Tasks => "实时查看发布进度与平台审核状态",
        View::Settings => "运行模式、Worker 自检与 MCP 接入",
    };

    view! {
        <div class="app-shell" class:view-accounts=move || view.get() == View::Accounts>
            <aside class="sidebar" aria-label="主导航">
                <div class="brand">
                    <div class="brand-logo"><BrandMark /></div>
                    <div class="brand-text">
                        <div class="brand-name">"融媒发布台"</div>
                        <div class="brand-sub">"四平台视频发布工作台"</div>
                    </div>
                </div>
                <nav class="nav" aria-label="主要功能">
                    <button class="nav-item" class:active=move || view.get() == View::Publish on:click=move |_| view.set(View::Publish)>
                        <span class="nav-step">"01"</span>
                        <span class="nav-ico"><Icon name="rocket"/></span>
                        <span class="nav-text">"发布中心"</span>
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Accounts on:click=move |_| view.set(View::Accounts)>
                        <span class="nav-step">"02"</span>
                        <span class="nav-ico"><Icon name="users"/></span>
                        <span class="nav-text">"账号矩阵"</span>
                        {move || {
                            let n = ctx.accounts.get().len();
                            (n > 0).then(|| view! { <span class="nav-num">{n}</span> })
                        }}
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Tasks on:click=move |_| view.set(View::Tasks)>
                        <span class="nav-step">"03"</span>
                        <span class="nav-ico"><Icon name="tasks"/></span>
                        <span class="nav-text">"任务与审核"</span>
                        {move || {
                            let n = ctx.tasks.get().iter().filter(|t| matches!(t.status.as_str(), "queued" | "running")).count();
                            (n > 0).then(|| view! { <span class="nav-num accent">{n}</span> })
                        }}
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Settings on:click=move |_| view.set(View::Settings)>
                        <span class="nav-step">"04"</span>
                        <span class="nav-ico"><Icon name="settings"/></span>
                        <span class="nav-text">"系统设置"</span>
                    </button>
                </nav>
                <div class="sidebar-channels" aria-label="通道状态">
                    <div class="sidebar-channels-head">"通道状态"</div>
                    <For
                        each={move || ctx.platforms.get()}
                        key=|p| p.id.clone()
                        children={move |p| {
                            let pid_logo = p.id.clone();
                            let pid_cls = p.id.clone();
                            let pid_txt = p.id.clone();
                            let pid_click = p.id.clone();
                            let pname = p.name.clone();
                            view! {
                                <button
                                    type="button"
                                    class="side-channel"
                                    title=format!("在账号矩阵查看{}账号", p.name)
                                    on:click=move |_| {
                                        ctx.pending_accounts_platform.set(Some(pid_click.clone()));
                                        ctx.view.set(View::Accounts);
                                    }
                                >
                                    <span class="side-channel-ico" style=format!("background:{}", p.color)>
                                        <PlatformLogo platform=pid_logo/>
                                    </span>
                                    <span class="side-channel-name">{pname}</span>
                                    <span class=move || {
                                        let accs = ctx.accounts.get();
                                        let ok = accs.iter().any(|a| a.platform == pid_cls && a.has_cookie && a.status == "valid");
                                        let any = accs.iter().any(|a| a.platform == pid_cls);
                                        if ok { "side-channel-state ready" } else if any { "side-channel-state warn" } else { "side-channel-state" }
                                    }>
                                        {move || {
                                            let accs = ctx.accounts.get();
                                            let ok = accs.iter().any(|a| a.platform == pid_txt && a.has_cookie && a.status == "valid");
                                            let any = accs.iter().any(|a| a.platform == pid_txt);
                                            if ok { "已就绪" } else if any { "需重新登录" } else { "未登录" }
                                        }}
                                    </span>
                                </button>
                            }
                        }}
                    />
                </div>
                <div class="sidebar-foot">
                    <div class="mode-chip" class:fake=move || ctx.settings.get().fake_mode>
                        <span class="status-dot" class:fake=move || ctx.settings.get().fake_mode></span>
                        <span class="mode-chip-text">
                            <b>{move || if ctx.settings.get().fake_mode { "演练模式" } else { "真实模式" }}</b>
                            <small>{move || if ctx.settings.get().fake_mode { "不触达真实平台" } else { "自动回查平台状态" }}</small>
                        </span>
                    </div>
                    <div class="foot-note">
                        <Icon name="shield"/>
                        <span>"本机运行 · Cookie 加密"</span>
                    </div>
                </div>
            </aside>
            <main class="main">
                <header class="topbar">
                    <div class="topbar-left">
                        <div class="topbar-title">{page_title}</div>
                        <div class="topbar-sub">{page_sub}</div>
                    </div>
                    <div class="topbar-right">
                        <span class="station-meter" aria-hidden="true">
                            {(1..=4).map(|i| view! { <i class:on=move || view.get().index() == i></i> }).collect_view()}
                        </span>
                        <span class="station-label">{move || format!("0{} / 04", view.get().index())}</span>
                    </div>
                </header>
                <section class="content">
                    // 发布页保活：切到其它页面再回来时保留视频/标题/平台设置等未提交内容
                    <div class="view-keepalive" class:view-hidden=move || view.get() != View::Publish>
                        <PublishView />
                    </div>
                    {move || match view.get() {
                        View::Publish => None,
                        View::Accounts => Some(view! { <AccountsView /> }.into_any()),
                        View::Tasks => Some(view! { <TasksView /> }.into_any()),
                        View::Settings => Some(view! { <SettingsView /> }.into_any()),
                    }}
                </section>
            </main>
            <SmsVerifyOverlay />
            <ToastHost />
        </div>
    }
}

/// 当发布任务需要短信验证码（task.awaiting_input == "sms_code"）时，全局弹出输入框。
#[component]
fn SmsVerifyOverlay() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let code = RwSignal::new(String::new());
    let err = RwSignal::new(String::new());
    let submitting = RwSignal::new(false);
    let was_pending = RwSignal::new(false);

    let pending = Memo::new(move |_| {
        ctx.tasks
            .get()
            .into_iter()
            .find(|t| t.status == "running" && t.awaiting_input.as_deref() == Some("sms_code"))
    });


    // 弹窗每次从无到有出现时重置输入与按钮状态；验证码错误后平台再次要求输入可重新填写
    Effect::new(move |_| {
        let now = pending.get().is_some();
        if now && !was_pending.get_untracked() {
            code.set(String::new());
            err.set(String::new());
            submitting.set(false);
        }
        was_pending.set(now);
    });

    let submit_sms: std::sync::Arc<dyn Fn(String, String) + Send + Sync> =
        std::sync::Arc::new(move |task_id: String, raw: String| {
        if submitting.get_untracked() {
            return;
        }
        let value = raw.trim().to_string();
        if value.is_empty() {
            err.set("请输入短信验证码".into());
            return;
        }
        submitting.set(true);
        err.set(String::new());
        spawn_local(async move {
            match submit_sms_code(&task_id, &value).await {
                Ok(_) => {
                    // 保持提交中状态直到任务等待状态被刷新清除，避免重复提交
                    code.set(String::new());
                    show_toast(&ctx, "success", "验证码已提交，等待平台验证");
                    refresh_tasks(ctx);
                }
                Err(e) => {
                    submitting.set(false);
                    err.set(e);
                }
            }
        });
    });

    view! {
        {move || {
            pending.get().map(|task| {
                let id_submit = task.id.clone();
                let submit_click = submit_sms.clone();
                let on_submit = move |_| submit_click(id_submit.clone(), code.get_untracked());
                let id_key = task.id.clone();
                let submit_key = submit_sms.clone();
                let id_cancel = task.id.clone();
                let on_cancel = move |_| {
                    let task_id = id_cancel.clone();
                    spawn_local(async move {
                        match cancel_task(&task_id).await {
                            Ok(_) => {
                                show_toast(&ctx, "info", "已取消任务");
                                refresh_tasks(ctx);
                            }
                            Err(e) => err.set(e),
                        }
                    });
                };
                view! {
                    <div class="modal-mask sms-mask">
                        <div class="modal sms-modal">
                            <div class="sms-head">
                                <div class="sms-icon"><Icon name="phone"/></div>
                                <div>
                                    <div class="modal-title">"需要短信验证"</div>
                                    <div class="modal-sub">
                                        {format!("{} · {} · {}", platform_label(&task.platform), task.account_name, task.title)}
                                    </div>
                                </div>
                            </div>
                            <p class="sms-desc">
                                "平台检测到本次发布需要二次验证，验证码已发送到该账号绑定的手机。输入验证码后任务会自动继续发布，无需重新创建任务。"
                            </p>
                            <input
                                class="input sms-input"
                                type="text"
                                inputmode="numeric"
                                autocomplete="one-time-code"
                                maxlength="8"
                                autofocus=true
                                placeholder="请输入短信验证码"
                                disabled=move || submitting.get()
                                prop:value=move || code.get()
                                on:input=move |ev| {
                                    let v: String = event_target_value(&ev)
                                        .chars()
                                        .filter(|c| c.is_ascii_digit())
                                        .take(8)
                                        .collect();
                                    code.set(v);
                                }
                                on:keydown=move |ev| {
                                    if ev.key() == "Enter" {
                                        ev.prevent_default();
                                        submit_key(id_key.clone(), code.get_untracked());
                                    }
                                }
                            />
                            {move || {
                                let msg = err.get();
                                (!msg.is_empty()).then(|| view! { <div class="sms-error">{msg}</div> })
                            }}
                            <div class="sms-actions">
                                <button class="btn btn-ghost" on:click=on_cancel>"取消任务"</button>
                                <button class="btn btn-primary" disabled=move || submitting.get() on:click=on_submit>
                                    {move || if submitting.get() { "验证中…" } else { "提交验证" }}
                                </button>
                            </div>
                            <div class="sms-hint">
                                "验证码通常几分钟内有效；若验证码错误或过期，弹窗会再次出现，可重新输入。"
                            </div>
                        </div>
                    </div>
                }
            })
        }}
    }
}

#[component]
fn ToastHost() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        {move || {
            ctx.toast.get().map(|t| {
                let class = format!("toast toast-{}", t.kind);
                let icon = match t.kind.as_str() {
                    "success" => "✓",
                    "error" => "!",
                    _ => "i",
                };
                view! {
                    <div class=class>
                        <span class="toast-ico">{icon}</span>
                        <span>{t.message}</span>
                    </div>
                }
            })
        }}
    }
}

// ---------------------------------------------------------------------------
// 发布中心
// ---------------------------------------------------------------------------
#[component]
fn PlatformSettings(
    meta: PlatformInfo,
    decl: DeclSignals,
    extra: PlatformExtra,
    cover_portrait: RwSignal<String>,
    cover_landscape: RwSignal<String>,
    video_analysis: RwSignal<Option<VideoAnalysis>>,
    video_analyzing: RwSignal<bool>,
) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let pid: &'static str = match meta.id.as_str() {
        "douyin" => "douyin",
        "kuaishou" => "kuaishou",
        "tencent" => "tencent",
        "weibo" => "weibo",
        _ => "unknown",
    };
    let name = meta.name.clone();
    let color = meta.color.clone();
    let dmeta = meta.declaration.clone();
    let note = platform_short_note(pid).to_string();
    let decl_label = dmeta.label.clone();
    let main_options = dmeta.options.clone();
    let video_type_options = dmeta.video_type_options.clone();
    let extra_options = dmeta.extra_statement_options.clone();
    let original_cats = dmeta.original_categories.clone();
    let decl_note = dmeta.note.clone();
    let supports_video_type = dmeta.supports_video_type;
    let supports_original = dmeta.supports_original;
    let supports_extra = dmeta.supports_extra_statement;
    let supports_repost = dmeta.supports_repost_source;
    let supports_shoot = dmeta.supports_shoot_info;
    let t_limit = override_title_limit(pid);
    let d_limit = override_desc_limit(pid);
    // 候选封面帧默认展开，选视频后可直接点选首图，无需额外一次点击
    let show_frames = RwSignal::new(true);

    let pick_portrait = move |_| {
        spawn_local(async move {
            match pick_file("image").await {
                Ok(Some(path)) => {
                    let _ = allow_asset_file(&path).await;
                    cover_portrait.set(path);
                }
                Ok(None) => {}
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let pick_landscape = move |_| {
        spawn_local(async move {
            match pick_file("image").await {
                Ok(Some(path)) => {
                    let _ = allow_asset_file(&path).await;
                    cover_landscape.set(path);
                }
                Ok(None) => {}
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };

    let has_usable_account = move || {
        ctx.accounts
            .get()
            .iter()
            .any(|a| a.platform == pid && a.has_cookie && a.status != "invalid")
    };
    let go_accounts = move |_| {
        ctx.pending_accounts_platform.set(Some(pid.to_string()));
        ctx.view.set(View::Accounts);
    };

    view! {
        <div class="settings-panel">
            <div class="settings-head">
                <div class="settings-platform">
                    <span class="rail-ico" style=format!("background:{}", color)><PlatformLogo platform=pid/></span>
                    <div>
                        <div class="settings-platform-name">{name.clone()}</div>
                        <div class="settings-platform-note">{note.clone()}</div>
                    </div>
                </div>
                <span class="account-count">
                    {move || {
                        let n = ctx.accounts.get().iter().filter(|a| a.platform == pid).count();
                        if n == 0 { "未添加账号".to_string() } else { format!("{n} 个账号") }
                    }}
                </span>
            </div>

            <div class="settings-section">
                <div class="settings-label"><span>"发布账号"</span><span class="optional">"（每平台 1 个默认账号）"</span></div>
                <div class="account-display-row">
                    <div class="account-display">
                        {move || {
                            let list = ctx.accounts.get();
                            match list
                                .iter()
                                .find(|a| a.platform == pid && a.has_cookie && a.status != "invalid")
                                .or_else(|| list.iter().find(|a| a.platform == pid))
                            {
                                Some(a) => {
                                    let initial = a
                                        .account_name
                                        .chars()
                                        .next()
                                        .map(|c| c.to_string())
                                        .unwrap_or_else(|| "?".into())
                                        .to_uppercase();
                                    let cls = if a.has_cookie && a.status != "invalid" {
                                        "badge badge-valid"
                                    } else {
                                        account_status_class(&a.status)
                                    };
                                    let status_text = if a.has_cookie {
                                        account_status_label(&a.status)
                                    } else {
                                        "未登录"
                                    };
                                    view! {
                                        <span class="account-avatar small">{initial}</span>
                                        <span class="account-display-main">
                                            <b>{a.account_name.clone()}</b>
                                            <span class=cls>{status_text}</span>
                                        </span>
                                    }.into_any()
                                }
                                None => view! {
                                    <span class="account-display-empty">"未登录账号，发布前需扫码登录"</span>
                                }.into_any(),
                            }
                        }}
                    </div>
                    {move || {
                        (!has_usable_account()).then(|| view! {
                            <button
                                type="button"
                                class="btn btn-ghost btn-sm account-login-btn"
                                title="前往账号矩阵扫码登录（返回后发布页内容会保留）"
                                on:click=go_accounts
                            >
                                <Icon name="users"/>
                                "去登录"
                            </button>
                        })
                    }}
                </div>
            </div>

            <div class="settings-section" id="platform-cover-section">
                <div class="settings-label"><span>"封面"</span><span class="optional">"（四平台共用当前首图）"</span></div>
                <div class="rmb-cover-row">
                    <div class="rmb-cover-box">
                        {move || {
                            let p = cover_portrait.get();
                            if p.is_empty() {
                                view! { <div class="cover-preview-empty">"选择视频后自动抓取首图"</div> }.into_any()
                            } else {
                                let src = convert_file_src(&p);
                                view! { <img class="rmb-cover-img" src=src alt="当前首图" /> }.into_any()
                            }
                        }}
                        <span class="rmb-cover-tag">"3:4 竖版"</span>
                    </div>
                    <div class="rmb-cover-actions">
                        <button
                            type="button"
                            class="link-btn"
                            on:click=move |_| {
                                if video_analysis.get_untracked().is_none() {
                                    show_toast(&ctx, "info", "请先在左侧选择视频，选定后会自动显示候选封面帧");
                                    return;
                                }
                                show_frames.update(|v| *v = !*v);
                            }
                        >
                            {move || if show_frames.get() && video_analysis.get().is_some() { "收起截取" } else { "视频中截取" }}
                        </button>
                        <button type="button" class="link-btn" on:click=pick_portrait>"上传封面"</button>
                        <div class="rmb-cover-filename">
                            {move || {
                                let p = cover_portrait.get();
                                if p.is_empty() { "未选择".to_string() } else { file_name(&p) }
                            }}
                        </div>
                    </div>
                </div>
                <div class="rmb-landscape-row">
                    <div class="rmb-landscape-thumb">
                        {move || {
                            let p = cover_landscape.get();
                            if p.is_empty() {
                                view! { <span>"横版"</span> }.into_any()
                            } else {
                                let src = convert_file_src(&p);
                                view! { <img src=src alt="横版封面" /> }.into_any()
                            }
                        }}
                    </div>
                    <div class="rmb-landscape-info">
                        <div>"4:3 横版封面（抖音 / 视频号）"</div>
                        <span>
                            {move || {
                                let p = cover_landscape.get();
                                if p.is_empty() { "未选择".to_string() } else { file_name(&p) }
                            }}
                        </span>
                    </div>
                    <button type="button" class="btn btn-ghost btn-sm" on:click=pick_landscape>"更换"</button>
                </div>
                {move || {
                    if video_analyzing.get() {
                        return Some(view! {
                            <div class="rmb-hint analyzing">
                                <span class="mini-spinner"></span>
                                <span>"正在从视频抓取候选封面帧…"</span>
                            </div>
                        }.into_any());
                    }
                    if !show_frames.get() {
                        return None;
                    }
                    let Some(info) = video_analysis.get() else {
                        return None;
                    };
                    if info.frames.is_empty() {
                        return None;
                    }
                    Some(view! {
                        <div class="rmb-frame-picker">
                            <div class="frame-picker-head">
                                <span>"从视频中截取首图"</span>
                                <span class="frame-picker-hint">"点击任意帧切换，默认第 1 帧"</span>
                            </div>
                            <div class="frame-strip">
                                <For
                                    each=move || video_analysis.get().map(|a| a.frames).unwrap_or_default()
                                    key=|f| f.index
                                    children={move |f| {
                                        let f_click = f.clone();
                                        let active_path = f.portrait_path.clone();
                                        let thumb = f.thumbnail.clone().unwrap_or_default();
                                        let time_text = if f.index == 0 { "首帧".to_string() } else { format!("{:.1}s", f.time) };
                                        let title_text = format!("第 {} 帧 · {:.1}s", f.index + 1, f.time);
                                        view! {
                                            <button
                                                type="button"
                                                class="frame-btn"
                                                class:active=move || cover_portrait.get() == active_path
                                                title=title_text
                                                on:click=move |_| {
                                                    cover_portrait.set(f_click.portrait_path.clone());
                                                    cover_landscape.set(f_click.landscape_path.clone());
                                                }
                                            >
                                                <img class="frame-thumb" src=thumb alt="候选封面帧" />
                                                <span class="frame-time">{time_text}</span>
                                            </button>
                                        }
                                    }}
                                />
                            </div>
                        </div>
                    }.into_any())
                }}
            </div>

            <div class="settings-section" id="platform-title-section">
                <div class="settings-label"><span>"平台独立标题"</span><span class="optional">"（选填）"</span></div>
                <div class="input-counter-row">
                    <input
                        class="input"
                        type="text"
                        placeholder=format!("平台独立标题（0-{}字）", t_limit)
                        prop:value=move || extra.title.get()
                        on:input=move |ev| {
                            let v: String = event_target_value(&ev).chars().take(t_limit).collect();
                            extra.title.set(v);
                        }
                    />
                    <span class="char-count">{move || format!("{}/{}", extra.title.get().chars().count(), t_limit)}</span>
                </div>
                <div class="rmb-hint orange">"若平台独立标题为空，将使用视频默认标题"</div>
            </div>

            <div class="settings-section">
                <div class="settings-label"><span>"独立视频简介"</span><span class="optional">"（选填）"</span></div>
                <div class="textarea-counter-row">
                    <textarea
                        class="textarea"
                        placeholder="简介内可填写该平台专属描述（留空则使用默认视频简介）"
                        prop:value=move || extra.desc.get()
                        on:input=move |ev| {
                            let v: String = event_target_value(&ev).chars().take(d_limit).collect();
                            extra.desc.set(v);
                        }
                    ></textarea>
                    <span class="char-count">{move || format!("{}/{}", extra.desc.get().chars().count(), d_limit)}</span>
                </div>
                <div class="rmb-hint orange">"若平台独立视频简介为空，将使用默认视频简介"</div>
            </div>

            <div class="settings-section" id="platform-decl-section">
                <div class="settings-label"><span>"作品类型与声明"</span><span class="optional">"（按平台真实字段）"</span></div>
                {if supports_video_type {
                    Some(view! {
                        <div class="decl-field">
                            <div class="decl-label"><span>"类型"</span><span class="req">"*"</span></div>
                            <div class="rmb-radio-group">
                                <For
                                    each={move || video_type_options.clone()}
                                    key=|o| o.value.clone()
                                    children={move |o| {
                                        let v_check = o.value.clone();
                                        let v_set = o.value.clone();
                                        view! {
                                            <label class="rmb-radio">
                                                <input
                                                    type="radio"
                                                    name="weibo-video-type"
                                                    prop:checked=move || decl.video_type.get() == v_check
                                                    on:change=move |_| decl.video_type.set(v_set.clone())
                                                />
                                                <span>{o.label.clone()}</span>
                                            </label>
                                        }
                                    }}
                                />
                            </div>
                        </div>
                    })
                } else {
                    None
                }}

                <div class="decl-field">
                    <div class="decl-label">
                        <span>{decl_label.clone()}</span>
                        <span class="req">"*"</span>
                    </div>
                    <select
                        class="select decl-select decl-main"
                        prop:value=move || decl.content.get()
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            if supports_repost && v == "内容为转载" {
                                decl.is_original.set(false);
                            }
                            decl.content.set(v);
                        }
                    >
                        <For
                            each={move || main_options.clone()}
                            key=|o| o.value.clone()
                            children={|o| view! { <option value=o.value.clone()>{o.label.clone()}</option> }}
                        />
                    </select>
                </div>

                {if supports_original {
                    Some(view! {
                        <div class="decl-field">
                            <label class="rmb-check">
                                <input
                                    type="checkbox"
                                    prop:checked=move || decl.is_original.get()
                                    on:change=move |ev| {
                                        let checked = event_target_checked(&ev);
                                        if checked && decl.content.get_untracked() == "内容为转载" {
                                            decl.content.set("无需标注".to_string());
                                        }
                                        decl.is_original.set(checked);
                                    }
                                />
                                <span>"声明原创"</span>
                                <span class="rmb-warn-inline">"（若账号无原创权限，发布时会自动跳过原创声明）"</span>
                            </label>
                            {move || {
                                if decl.is_original.get() {
                                    let cats = original_cats.clone();
                                    Some(view! {
                                        <div class="decl-conditional">
                                            <input
                                                class="input decl-input"
                                                type="text"
                                                list="channels-original-categories"
                                                placeholder="原创类型（必填，以发布页为准，如 生活 / 知识 / 影视）"
                                                prop:value=move || decl.original_category.get()
                                                on:input=move |ev| decl.original_category.set(event_target_value(&ev))
                                            />
                                            <datalist id="channels-original-categories">
                                                <For
                                                    each={move || cats.clone()}
                                                    key=|c| c.clone()
                                                    children={|c| view! { <option value=c.clone()></option> }}
                                                />
                                            </datalist>
                                            <div class="decl-hint">"需勾选发布页《视频号原创声明使用条款》，且不能与「内容为转载」同时选择。"</div>
                                        </div>
                                    })
                                } else {
                                    None
                                }
                            }}
                        </div>
                    })
                } else {
                    None
                }}

                {move || {
                    if supports_repost && decl.content.get() == "内容为转载" {
                        Some(view! {
                            <div class="decl-field decl-conditional">
                                <div class="decl-label"><span>"转载来源"</span><span class="req">"*"</span></div>
                                <input
                                    class="input decl-input"
                                    type="text"
                                    placeholder="必填，如：某某媒体 / 原文链接 / 作者名"
                                    prop:value=move || decl.repost_source.get()
                                    on:input=move |ev| decl.repost_source.set(event_target_value(&ev))
                                />
                            </div>
                        })
                    } else {
                        None
                    }
                }}

                {move || {
                    if supports_shoot && decl.content.get() == "内容为自行拍摄" {
                        Some(view! {
                            <div class="decl-conditional">
                                <div class="decl-subgrid">
                                    <div class="decl-field">
                                        <div class="decl-label"><span>"拍摄日期"</span><span class="req">"*"</span></div>
                                        <input
                                            class="input decl-input"
                                            type="date"
                                            prop:value=move || decl.shoot_date.get()
                                            on:input=move |ev| decl.shoot_date.set(event_target_value(&ev))
                                        />
                                    </div>
                                    <div class="decl-field">
                                        <div class="decl-label"><span>"拍摄地点"</span><span class="req">"*"</span></div>
                                        <input
                                            class="input decl-input"
                                            type="text"
                                            placeholder="国家/省/市，如 中国/广东/深圳"
                                            prop:value=move || decl.shoot_region.get()
                                            on:input=move |ev| decl.shoot_region.set(event_target_value(&ev))
                                        />
                                    </div>
                                </div>
                                <div class="decl-hint">"选「内容为自行拍摄」需填写拍摄时间与地点，发布页才允许确认。"</div>
                            </div>
                        })
                    } else {
                        None
                    }
                }}

                {if supports_extra {
                    Some(view! {
                        <div class="decl-field">
                            <div class="decl-label"><span>"补充声明（可选）"</span></div>
                            <select
                                class="select decl-select decl-extra"
                                prop:value=move || decl.extra_statement.get()
                                on:change=move |ev| decl.extra_statement.set(event_target_value(&ev))
                            >
                                <option value="">"不添加补充声明"</option>
                                <For
                                    each={move || extra_options.clone()}
                                    key=|o| o.value.clone()
                                    children={|o| view! { <option value=o.value.clone()>{o.label.clone()}</option> }}
                                />
                            </select>
                        </div>
                    })
                } else {
                    None
                }}

                <div class="decl-note">{decl_note.clone()}</div>
            </div>
        </div>
    }
}

#[component]
fn PublishView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();

    let video_path = RwSignal::new(String::new());
    let video_analysis = RwSignal::new(Option::<VideoAnalysis>::None);
    let video_analyzing = RwSignal::new(false);
    let video_error = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let desc = RwSignal::new(String::new());
    let tags = RwSignal::new(Vec::<String>::new());
    let tag_input = RwSignal::new(String::new());
    let schedule_enabled = RwSignal::new(false);
    let schedule = RwSignal::new(String::new());
    let cover_portrait = RwSignal::new(String::new());
    let cover_landscape = RwSignal::new(String::new());

    let sel_douyin = RwSignal::new(true);
    let sel_kuaishou = RwSignal::new(true);
    let sel_tencent = RwSignal::new(true);
    let sel_weibo = RwSignal::new(true);
    let acc_douyin = RwSignal::new(String::new());
    let acc_kuaishou = RwSignal::new(String::new());
    let acc_tencent = RwSignal::new(String::new());
    let acc_weibo = RwSignal::new(String::new());
    let submitting = RwSignal::new(false);
    let submitted_count = RwSignal::new(Option::<usize>::None);
    let decls = AllDecls::new();
    let extras = AllExtras::new();
    let active_platform = RwSignal::new("douyin".to_string());
    // 「作品类型一键套用」自定义映射编辑器状态
    let editor_kind = RwSignal::new(Option::<PresetKind>::None);
    let editor_actions = RwSignal::new(HashMap::<String, PresetAction>::new());
    let editor_saving = RwSignal::new(false);
    let editor_error = RwSignal::new(Option::<String>::None);
    let editor_esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape"
            && editor_kind.get_untracked().is_some()
            && !editor_saving.get_untracked()
        {
            ev.prevent_default();
            editor_kind.set(None);
            editor_error.set(None);
        }
    });
    on_cleanup(move || editor_esc.remove());

    // 默认发布账号：四平台统一在发布页初始化/纠正，不依赖当前打开的是哪个平台面板
    // （每平台固定 1 个账号；账号列表刷新后自动选择可用账号，失效账号仍展示但会被拦截）
    Effect::new(move |_| {
        let list = ctx.accounts.get();
        for (pid, sig) in [
            ("douyin", acc_douyin),
            ("kuaishou", acc_kuaishou),
            ("tencent", acc_tencent),
            ("weibo", acc_weibo),
        ] {
            let current = sig.get_untracked();
            let valid_current = !current.is_empty()
                && list
                    .iter()
                    .any(|a| a.id == current && a.platform == pid && a.has_cookie && a.status != "invalid");
            if valid_current {
                continue;
            }
            let next = list
                .iter()
                .find(|a| a.platform == pid && a.has_cookie && a.status != "invalid")
                .or_else(|| list.iter().find(|a| a.platform == pid))
                .map(|a| a.id.clone())
                .unwrap_or_default();
            if next != current {
                sig.set(next);
            }
        }
    });

    let pick_video_action = move || {
        spawn_local(async move {
            match pick_file("video").await {
                Ok(Some(path)) => {
                    if !video_file_supported(&path) {
                        show_toast(&ctx, "error", "仅支持 mp4 / mov 格式的视频文件，请重新选择");
                        return;
                    }
                    // 先授权 asset 协议，确保 <video> 立即加载成功
                    let _ = allow_asset_file(&path).await;
                    submitted_count.set(None);
                    video_path.set(path.clone());
                    video_analysis.set(None);
                    video_error.set(String::new());
                    cover_portrait.set(String::new());
                    cover_landscape.set(String::new());
                    video_analyzing.set(true);
                    match analyze_video(&path).await {
                        Ok(info) => {
                            if let Some(first) = info.frames.first() {
                                cover_portrait.set(first.portrait_path.clone());
                                cover_landscape.set(first.landscape_path.clone());
                            }
                            video_analysis.set(Some(info));
                            video_analyzing.set(false);
                        }
                        Err(e) => {
                            video_analyzing.set(false);
                            video_error.set(e);
                        }
                    }
                }
                Ok(None) => {}
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let pick_video = move |_| pick_video_action();
    let add_tags_action = move || {
        let raw = tag_input.get_untracked();
        if raw.trim().is_empty() {
            return;
        }
        let mut overflow = false;
        tags.update(|list| {
            for part in raw.split(|c: char| {
                c == ',' || c == '，' || c == ' ' || c == '#' || c == ';' || c == '；' || c == '\n'
            }) {
                let t = part.trim().to_string();
                if t.is_empty() || list.contains(&t) {
                    continue;
                }
                if list.len() >= 9 {
                    overflow = true;
                    break;
                }
                list.push(t);
            }
        });
        tag_input.set(String::new());
        if overflow {
            show_toast(&ctx, "error", "最多添加 9 个话题标签");
        }
    };
    let add_tags = move |_| add_tags_action();

    // ---------------- 发布草稿：自动保存（900ms 防抖）与启动恢复 ----------------
    let draft_id = RwSignal::new(Option::<String>::None);
    let draft_ready = RwSignal::new(false);
    let draft_version = RwSignal::new(0u64);
    spawn_local(async move {
        if let Ok(list) = fetch_drafts().await {
            if let Some(draft) = list.into_iter().find(|d| d.name == "publish-autosave") {
                draft_id.set(Some(draft.id.clone()));
                let p = &draft.payload;
                if let Some(v) = p.get("title").and_then(Value::as_str) {
                    title.set(v.to_string());
                }
                if let Some(v) = p.get("desc").and_then(Value::as_str) {
                    desc.set(v.to_string());
                }
                if let Some(arr) = p.get("tags").and_then(Value::as_array) {
                    tags.set(
                        arr.iter()
                            .filter_map(|v| v.as_str().map(|s| s.to_string()))
                            .collect(),
                    );
                }
                if let Some(v) = p.get("schedule").and_then(Value::as_str) {
                    schedule.set(v.to_string());
                }
                if let Some(v) = p.get("scheduleEnabled").and_then(Value::as_bool) {
                    schedule_enabled.set(v);
                }
                extras.load_json(p.get("extras"));
                decls.load_json(p.get("declarations"));
                if let Some(sel) = p.get("selection") {
                    if let Some(v) = sel.get("douyin").and_then(Value::as_bool) {
                        sel_douyin.set(v);
                    }
                    if let Some(v) = sel.get("kuaishou").and_then(Value::as_bool) {
                        sel_kuaishou.set(v);
                    }
                    if let Some(v) = sel.get("tencent").and_then(Value::as_bool) {
                        sel_tencent.set(v);
                    }
                    if let Some(v) = sel.get("weibo").and_then(Value::as_bool) {
                        sel_weibo.set(v);
                    }
                }
                if let Some(v) = p.get("activePlatform").and_then(Value::as_str) {
                    if matches!(v, "douyin" | "kuaishou" | "tencent" | "weibo") {
                        active_platform.set(v.to_string());
                    }
                }
                show_toast(&ctx, "info", "已恢复上次未提交的发布草稿（文案与平台设置）");
            }
        }
        draft_ready.set(true);
    });
    Effect::new(move |_| {
        if !draft_ready.get() {
            return;
        }
        let payload = json!({
            "title": title.get(),
            "desc": desc.get(),
            "tags": tags.get(),
            "schedule": schedule.get(),
            "scheduleEnabled": schedule_enabled.get(),
            "activePlatform": active_platform.get(),
            "selection": {
                "douyin": sel_douyin.get(),
                "kuaishou": sel_kuaishou.get(),
                "tencent": sel_tencent.get(),
                "weibo": sel_weibo.get(),
            },
            "extras": extras.to_json(),
            "declarations": decls.to_json(),
        });
        let meaningful = !title.get().trim().is_empty()
            || !desc.get().trim().is_empty()
            || !tags.get().is_empty()
            || !schedule.get().trim().is_empty()
            || !extras.is_pristine()
            || !decls.is_pristine();
        let version = draft_version.get_untracked().wrapping_add(1);
        draft_version.set(version);
        spawn_local(async move {
            gloo_timers::future::TimeoutFuture::new(900).await;
            if draft_version.get_untracked() != version || submitting.get_untracked() {
                return;
            }
            if !meaningful {
                if let Some(id) = draft_id.get_untracked() {
                    let _ = delete_draft(&id).await;
                    draft_id.set(None);
                }
                return;
            }
            let id = draft_id.get_untracked();
            if let Ok(saved) = save_draft(id.as_deref(), "publish-autosave", payload).await {
                draft_id.set(Some(saved.id));
            }
        });
    });

    // 打开自定义编辑器：预填「已保存自定义 → 否则系统默认」的四平台映射
    let open_preset_editor = move |kind: PresetKind| {
        let platforms = ctx.platforms.get_untracked();
        if platforms.is_empty() {
            show_toast(&ctx, "error", "平台信息尚未加载完成，请稍后再试");
            return;
        }
        let overrides = ctx.preset_overrides.get_untracked();
        let mut map = HashMap::new();
        for p in &platforms {
            map.insert(p.id.clone(), effective_preset_action(p, kind, &overrides));
        }
        editor_actions.set(map);
        editor_error.set(None);
        editor_saving.set(false);
        editor_kind.set(Some(kind));
    };
    let close_preset_editor = move |_| {
        if editor_saving.get_untracked() {
            return;
        }
        editor_kind.set(None);
        editor_error.set(None);
    };
    let save_preset_editor = move |_| {
        if editor_saving.get_untracked() {
            return;
        }
        let Some(kind) = editor_kind.get_untracked() else { return };
        let actions = editor_actions.get_untracked();
        editor_saving.set(true);
        editor_error.set(None);
        spawn_local(async move {
            match save_preset_override(kind.key(), &actions).await {
                Ok(ov) => {
                    ctx.preset_overrides.set(ov);
                    editor_saving.set(false);
                    editor_kind.set(None);
                    show_toast(
                        &ctx,
                        "success",
                        &format!("已保存「{}」自定义映射，下次一键套用将直接沿用", kind.label()),
                    );
                }
                Err(e) => {
                    editor_saving.set(false);
                    editor_error.set(Some(e));
                }
            }
        });
    };
    let reset_preset_editor = move |_| {
        if editor_saving.get_untracked() {
            return;
        }
        let Some(kind) = editor_kind.get_untracked() else { return };
        editor_saving.set(true);
        editor_error.set(None);
        spawn_local(async move {
            match reset_preset_override(kind.key()).await {
                Ok(ov) => {
                    ctx.preset_overrides.set(ov);
                    editor_saving.set(false);
                    editor_kind.set(None);
                    show_toast(
                        &ctx,
                        "info",
                        &format!("已恢复「{}」系统默认映射", kind.label()),
                    );
                }
                Err(e) => {
                    editor_saving.set(false);
                    editor_error.set(Some(e));
                }
            }
        });
    };

    let apply_preset_ui = move |kind: PresetKind| {
        let list = ctx.platforms.get_untracked();
        let overrides = ctx.preset_overrides.get_untracked();
        let custom = !overrides.map(kind).is_empty();
        let n = decls.apply_preset(kind, &list, &overrides);
        if n == 0 {
            show_toast(&ctx, "error", "平台信息尚未加载完成，请稍后再试");
            return;
        }
        let source = if custom {
            "已沿用上次自定义映射"
        } else {
            "当前为默认映射，可点击「自定义」按平台调整"
        };
        show_toast(
            &ctx,
            "success",
            &format!("已套用「{}」到四平台作品类型/声明（{}）", kind.label(), source),
        );
    };

    let selected_count = move || {
        [sel_douyin.get(), sel_kuaishou.get(), sel_tencent.get(), sel_weibo.get()]
            .iter()
            .filter(|b| **b)
            .count()
    };

    // 实时发布前检查：Dock 中展示可点击的处理项，避免点提交后才发现缺失
    let compute_blockers = move || -> Vec<PublishBlocker> {
        let mut issues: Vec<PublishBlocker> = Vec::new();
        let video = video_path.get();
        if video.trim().is_empty() {
            issues.push(PublishBlocker {
                text: "选择视频素材".into(),
                action: "video".into(),
            });
        } else if video_analyzing.get() {
            issues.push(PublishBlocker {
                text: "正在分析视频并生成封面…".into(),
                action: String::new(),
            });
        }
        let selected: [(&'static str, bool, String); 4] = [
            ("douyin", sel_douyin.get(), acc_douyin.get()),
            ("kuaishou", sel_kuaishou.get(), acc_kuaishou.get()),
            ("tencent", sel_tencent.get(), acc_tencent.get()),
            ("weibo", sel_weibo.get(), acc_weibo.get()),
        ];
        if !selected.iter().any(|(_, on, _)| *on) {
            issues.push(PublishBlocker {
                text: "至少选择一个发布平台".into(),
                action: String::new(),
            });
        }
        let accounts = ctx.accounts.get();
        for (pid, on, acc_id) in &selected {
            if !*on {
                continue;
            }
            let label = platform_label(pid);
            let usable = accounts.iter().any(|a| {
                a.id == *acc_id && a.platform == *pid && a.has_cookie && a.status != "invalid"
            });
            if !usable {
                let has_any = accounts.iter().any(|a| a.platform == *pid);
                issues.push(PublishBlocker {
                    text: if has_any {
                        format!("{label}登录已失效 · 去重新登录")
                    } else {
                        format!("{label}未登录 · 去扫码登录")
                    },
                    action: format!("accounts:{pid}"),
                });
            }
        }
        if sel_weibo.get() && cover_portrait.get().trim().is_empty() {
            issues.push(PublishBlocker {
                text: "微博需要封面图 · 选择视频自动抓取或上传".into(),
                action: "platform:weibo:cover".into(),
            });
        }
        if schedule_enabled.get() && schedule.get().trim().is_empty() {
            issues.push(PublishBlocker {
                text: "定时发布未选择时间".into(),
                action: "schedule".into(),
            });
        }
        let default_title = title.get().trim().to_string();
        for (pid, on, _) in &selected {
            if !*on {
                continue;
            }
            let label = platform_label(pid);
            let override_title = extras
                .for_platform(pid)
                .map(|e| e.title.get().trim().to_string())
                .unwrap_or_default();
            let effective_title = if override_title.is_empty() {
                default_title.clone()
            } else {
                override_title
            };
            if let Some(limit) = platform_title_limit(pid) {
                if effective_title.chars().count() > limit {
                    issues.push(PublishBlocker {
                        text: format!("{label}标题超过 {limit} 字 · 去调整"),
                        action: format!("platform:{pid}:title"),
                    });
                }
            }
            if let Some(decl) = decls.for_platform(pid) {
                if decl.content.get().trim().is_empty() {
                    issues.push(PublishBlocker {
                        text: format!("{label}未选择作品类型/声明"),
                        action: format!("platform:{pid}:decl"),
                    });
                }
            }
        }
        if sel_weibo.get() && decls.weibo.video_type.get().trim().is_empty() {
            issues.push(PublishBlocker {
                text: "微博未选择视频类型".into(),
                action: "platform:weibo:decl".into(),
            });
        }
        if sel_tencent.get() {
            let td = decls.tencent;
            let content = td.content.get();
            if content == "内容为转载" && td.is_original.get() {
                issues.push(PublishBlocker {
                    text: "视频号：转载标注与原创声明冲突".into(),
                    action: "platform:tencent:decl".into(),
                });
            }
            if content == "内容为转载" && td.repost_source.get().trim().is_empty() {
                issues.push(PublishBlocker {
                    text: "视频号：转载需填写转载来源".into(),
                    action: "platform:tencent:decl".into(),
                });
            }
            if td.is_original.get() && td.original_category.get().trim().is_empty() {
                issues.push(PublishBlocker {
                    text: "视频号：开启原创需选择原创类型".into(),
                    action: "platform:tencent:decl".into(),
                });
            }
            if content == "内容为自行拍摄" {
                let missing_date = td.shoot_date.get().trim().is_empty();
                let missing_region = split_region(&td.shoot_region.get()).is_empty();
                if missing_date || missing_region {
                    issues.push(PublishBlocker {
                        text: "视频号：自行拍摄需填写日期与地点".into(),
                        action: "platform:tencent:decl".into(),
                    });
                }
            }
        }
        issues
    };

    let handle_issue = move |action: String| {
        if action.is_empty() {
            return;
        }
        if action == "video" {
            pick_video_action();
            return;
        }
        if let Some(pid) = action.strip_prefix("accounts:") {
            let pid = pid.to_string();
            active_platform.set(pid.clone());
            ctx.pending_accounts_platform.set(Some(pid));
            ctx.view.set(View::Accounts);
            return;
        }
        if let Some(rest) = action.strip_prefix("platform:") {
            let mut parts = rest.splitn(2, ':');
            let pid = parts.next().unwrap_or("").to_string();
            let section = parts.next().unwrap_or("");
            active_platform.set(pid);
            scroll_to_id("platform-studio");
            if !section.is_empty() {
                let target = match section {
                    "cover" => "platform-cover-section",
                    "title" => "platform-title-section",
                    _ => "platform-decl-section",
                };
                spawn_local(async move {
                    // 等平台面板切换渲染后再滚动到具体字段
                    gloo_timers::future::TimeoutFuture::new(70).await;
                    scroll_to_id(target);
                });
            }
            return;
        }
        if action == "schedule" {
            scroll_to_id("schedule-field");
        }
    };

    let submit = move |_| {
        if submitting.get_untracked() {
            return;
        }
        submitted_count.set(None);
        let video = video_path.get_untracked();
        if video.trim().is_empty() {
            show_toast(&ctx, "error", "请先选择要发布的视频文件");
            return;
        }
        if !video_file_supported(&video) {
            show_toast(&ctx, "error", "仅支持 mp4 / mov 格式的视频文件，请重新选择");
            return;
        }
        if video_analyzing.get_untracked() {
            show_toast(&ctx, "error", "正在分析视频并自动抓取封面，请稍候…");
            return;
        }
        let title_val = title.get_untracked().trim().to_string();
        let accs = ctx.accounts.get_untracked();
        let selections = [
            ("douyin", sel_douyin.get_untracked(), acc_douyin.get_untracked()),
            ("kuaishou", sel_kuaishou.get_untracked(), acc_kuaishou.get_untracked()),
            ("tencent", sel_tencent.get_untracked(), acc_tencent.get_untracked()),
            ("weibo", sel_weibo.get_untracked(), acc_weibo.get_untracked()),
        ];
        let mut missing: Vec<&'static str> = Vec::new();
        let mut chosen: Vec<(&'static str, String)> = Vec::new();
        for (pid, on, acc_id) in selections {
            if !on {
                continue;
            }
            let valid = !acc_id.is_empty()
                && accs
                    .iter()
                    .any(|a| a.id == acc_id && a.platform == pid && a.has_cookie && a.status != "invalid");
            if valid {
                chosen.push((pid, acc_id));
            } else {
                missing.push(platform_label(pid));
            }
        }
        if chosen.is_empty() {
            show_toast(&ctx, "error", "请至少选择一个平台，并先添加可用账号");
            return;
        }
        if !missing.is_empty() {
            show_toast(
                &ctx,
                "error",
                &format!("{} 还没有可用账号，请先到账号管理扫码添加后再发布", missing.join("、")),
            );
            return;
        }
        let schedule_on = schedule_enabled.get_untracked();
        let schedule_val = schedule.get_untracked().replace('T', " ");
        if schedule_on && schedule_val.trim().is_empty() {
            show_toast(&ctx, "error", "已勾选定时发布，请填写发布时间");
            return;
        }
        let tag_vec: Vec<String> = tags
            .get_untracked()
            .into_iter()
            .map(|t| t.trim().trim_start_matches('#').to_string())
            .filter(|t| !t.is_empty())
            .collect();
        let desc_val = desc.get_untracked();
        let portrait = cover_portrait.get_untracked();
        let landscape = cover_landscape.get_untracked();

        if sel_weibo.get_untracked() && portrait.trim().is_empty() {
            show_toast(&ctx, "error", "微博：发布视频需要封面图，请等待自动抓取或上传自定义封面");
            return;
        }
        if sel_tencent.get_untracked() {
            let td = decls.tencent;
            let c = td.content.get_untracked();
            if c == "内容为转载" && td.is_original.get_untracked() {
                show_toast(&ctx, "error", "视频号：视频标注为「内容为转载」时不能同时声明原创");
                return;
            }
            if c == "内容为转载" && td.repost_source.get_untracked().trim().is_empty() {
                show_toast(&ctx, "error", "视频号：视频标注为「内容为转载」时请填写转载来源");
                return;
            }
            if c == "内容为自行拍摄" {
                if td.shoot_date.get_untracked().trim().is_empty() {
                    show_toast(&ctx, "error", "视频号：选择「内容为自行拍摄」时请填写拍摄日期");
                    return;
                }
                let parts = split_region(&td.shoot_region.get_untracked());
                if parts.is_empty() {
                    show_toast(&ctx, "error", "视频号：选择「内容为自行拍摄」时请填写拍摄地点（如 中国/广东/深圳）");
                    return;
                }
            }
            if td.is_original.get_untracked() && td.original_category.get_untracked().trim().is_empty() {
                show_toast(
                    &ctx,
                    "error",
                    "视频号：开启原创声明时必须填写原创类型（以发布页选项为准，如 生活 / 知识 / 影视）",
                );
                return;
            }
        }

        let mut items: Vec<Value> = Vec::new();
        for (pid, acc_id) in chosen {
            let schedule_for_platform = if schedule_on && pid != "weibo" {
                Some(schedule_val.trim().to_string())
            } else {
                None
            };
            let Some(decl) = decls.for_platform(pid) else { continue };
            let Some(extra) = extras.for_platform(pid) else { continue };
            let content_decl = decl.content.get_untracked().trim().to_string();
            if content_decl.is_empty() {
                show_toast(&ctx, "error", &format!("{}：请选择作品类型/声明", platform_label(pid)));
                return;
            }
            let override_title = extra.title.get_untracked().trim().to_string();
            let effective_title = if override_title.is_empty() {
                title_val.clone()
            } else {
                override_title
            };
            if let Some(limit) = platform_title_limit(pid) {
                let count = effective_title.chars().count();
                if count > limit {
                    show_toast(
                        &ctx,
                        "error",
                        &format!(
                            "{}：标题最多 {} 个字（当前 {} 字），可在右侧填写平台独立标题或缩短默认标题",
                            platform_label(pid),
                            limit,
                            count
                        ),
                    );
                    return;
                }
            }
            let override_desc = extra.desc.get_untracked().trim().to_string();
            let effective_desc = if override_desc.is_empty() {
                desc_val.clone()
            } else {
                override_desc
            };
            let mut item = json!({
                "platform": pid,
                "accountId": acc_id,
                "title": effective_title,
                "desc": effective_desc,
                "tags": tag_vec,
                "schedule": schedule_for_platform,
                "contentDeclaration": content_decl,
            });
            if pid == "weibo" {
                let vt = decl.video_type.get_untracked().trim().to_string();
                if vt.is_empty() {
                    show_toast(&ctx, "error", "微博：请选择视频类型（原创 / 二创 / 转载）");
                    return;
                }
                item["videoType"] = json!(vt);
                let extra = decl.extra_statement.get_untracked().trim().to_string();
                if !extra.is_empty() {
                    item["extraStatement"] = json!(extra);
                }
            }
            if pid == "tencent" {
                let is_orig = decl.is_original.get_untracked();
                item["isOriginal"] = json!(is_orig);
                if is_orig {
                    let cat = decl.original_category.get_untracked().trim().to_string();
                    if !cat.is_empty() {
                        item["originalCategory"] = json!(cat);
                    }
                }
                if content_decl == "内容为转载" {
                    let src = decl.repost_source.get_untracked().trim().to_string();
                    if !src.is_empty() {
                        item["repostSource"] = json!(src);
                    }
                }
                if content_decl == "内容为自行拍摄" {
                    let date = decl.shoot_date.get_untracked().trim().to_string();
                    let region = split_region(&decl.shoot_region.get_untracked());
                    item["shootDate"] = json!(date);
                    item["shootRegion"] = json!(region);
                }
            }
            if !portrait.trim().is_empty() {
                item["coverPortrait"] = json!(portrait.trim());
            }
            if !landscape.trim().is_empty() && (pid == "douyin" || pid == "tencent") {
                item["coverLandscape"] = json!(landscape.trim());
            }
            items.push(item);
        }

        submitting.set(true);
        spawn_local(async move {
            let req = json!({
                "videoPath": video,
                "items": items,
                "autoStart": true,
                "requestId": format!(
                    "ui_{:.0}_{:.0}",
                    js_sys::Date::now(),
                    js_sys::Math::random() * 1_000_000_000.0
                ),
            });
            match submit_publish(req).await {
                Ok(res) => {
                    let n = res.task_ids.len();
                    submitted_count.set(Some(n));
                    if let Some(id) = draft_id.get_untracked() {
                        spawn_local(async move {
                            let _ = delete_draft(&id).await;
                        });
                        draft_id.set(None);
                    }
                    show_toast(
                        &ctx,
                        "success",
                        &format!("已提交发布任务（{} 个平台），可在任务中心查看进度", n),
                    );
                    refresh_tasks(ctx);
                    submitting.set(false);
                }
                Err(e) => {
                    show_toast(&ctx, "error", &e);
                    submitting.set(false);
                }
            }
        });
    };

    view! {
        <div class="page publish-page">
            {move || {
                if ctx.settings.get().fake_mode {
                    Some(view! {
                        <div class="banner banner-fake">
                            <b>"演练模式"</b>
                            <span>"：不会真正提交到任何平台，仅用于验证界面、任务队列与 MCP 链路。可在「设置」中关闭。"</span>
                        </div>
                    })
                } else {
                    None
                }
            }}
            <div class="publish-dock">
                <div class="publish-dock-info">
                    {move || {
                        let issues = compute_blockers();
                        let selected = selected_count();
                        let (dot_cls, headline) = if video_analyzing.get() {
                            (
                                "dock-pulse",
                                "正在分析视频并自动生成封面…".to_string(),
                            )
                        } else if issues.is_empty() {
                            (
                                "status-dot ready",
                                format!("发布准备就绪 · 已选 {} 个平台", selected),
                            )
                        } else {
                            (
                                "status-dot warn",
                                format!("还有 {} 项待处理 · 已选 {} 个平台", issues.len(), selected),
                            )
                        };
                        view! {
                            <div class="dock-status-line">
                                <span class=dot_cls></span>
                                <span class="dock-headline">{headline}</span>
                                {move || submitted_count.get().map(|n| view! {
                                    <button
                                        type="button"
                                        class="dock-success-link"
                                        on:click=move |_| ctx.view.set(View::Tasks)
                                    >
                                        {format!("已提交发布任务（{} 个平台）· 查看进度 →", n)}
                                    </button>
                                })}
                            </div>
                        }.into_any()
                    }}
                    {move || {
                        let issues = compute_blockers();
                        if video_analyzing.get() {
                            return view! { <div class="dock-checks"></div> }.into_any();
                        }
                        if issues.is_empty() {
                            return view! {
                                <div class="dock-checks">
                                    <span class="dock-chip ok"><span class="dock-chip-dot"></span>"视频就绪"</span>
                                    <span class="dock-chip ok"><span class="dock-chip-dot"></span>{format!("{} 个平台账号就绪", selected_count())}</span>
                                    <span class="dock-chip ok"><span class="dock-chip-dot"></span>"声明与封面已检查"</span>
                                    <span class="dock-chip subtle">"提交后按平台顺序在后台执行"</span>
                                </div>
                            }.into_any();
                        }
                        view! {
                            <div class="dock-checks">
                                <For
                                    each={move || issues.clone()}
                                    key=|b| format!("{}|{}", b.text, b.action)
                                    children={move |b| {
                                        let action = b.action.clone();
                                        let clickable = !action.is_empty();
                                        view! {
                                            <button
                                                type="button"
                                                class="dock-issue-chip"
                                                disabled=!clickable
                                                on:click=move |_| handle_issue(action.clone())
                                            >
                                                <span class="issue-dot"></span>
                                                <span>{b.text.clone()}</span>
                                                {clickable.then(|| view! { <span class="issue-go">"›"</span> })}
                                            </button>
                                        }
                                    }}
                                />
                            </div>
                        }.into_any()
                    }}
                </div>
                <button
                    class="btn btn-primary btn-lg publish-btn"
                    disabled=move || submitting.get() || video_analyzing.get() || selected_count() == 0
                    on:click=submit
                >
                    <Icon name="send"/>
                    <span>
                        {move || {
                            if submitting.get() {
                                "正在提交…".to_string()
                            } else if video_analyzing.get() {
                                "正在生成封面…".to_string()
                            } else if selected_count() == 0 {
                                "请先选择发布平台".to_string()
                            } else {
                                format!("一键发布到 {} 个平台", selected_count())
                            }
                        }}
                    </span>
                </button>
            </div>

            <div class="publish-grid">
                <div class="col-left">
                    <section class="sheet source-sheet" id="source-step">
                        <div class="sheet-head">
                            <span class="sheet-index">"01"</span>
                            <div class="sheet-heading">
                                <div class="sheet-title">"视频素材"</div>
                                <div class="sheet-desc">"mp4 / mov。选择后自动预览，并从视频中抓取封面候选帧"</div>
                            </div>
                        </div>
                        <div class="video-pick" class:has-file=move || !video_path.get().is_empty()>
                            <div class="video-pick-icon"><Icon name="video"/></div>
                            <div class="video-pick-body">
                                <div class="video-pick-name">
                                    {move || {
                                        let p = video_path.get();
                                        if p.is_empty() { "尚未选择视频文件".to_string() } else { file_name(&p) }
                                    }}
                                </div>
                                <div class="video-pick-path">
                                    {move || {
                                        let p = video_path.get();
                                        if p.is_empty() { "仅支持 mp4 / mov 格式，点击右侧按钮选择本地视频并自动分析".to_string() } else { p }
                                    }}
                                </div>
                            </div>
                            <button class="btn btn-ghost" disabled=move || video_analyzing.get() on:click=pick_video>
                                <Icon name="upload"/>
                                {move || {
                                    if video_analyzing.get() {
                                        "分析中…".to_string()
                                    } else if video_path.get().is_empty() {
                                        "选择视频".to_string()
                                    } else {
                                        "更换视频".to_string()
                                    }
                                }}
                            </button>
                        </div>
                        {move || {
                            let p = video_path.get();
                            if p.is_empty() {
                                return None;
                            }
                            let src = convert_file_src(&p);
                            let poster = video_analysis
                                .get()
                                .and_then(|a| a.poster)
                                .unwrap_or_default();
                            Some(view! {
                                <div class="video-preview-wrap">
                                    <video
                                        class="video-preview"
                                        controls=true
                                        preload="metadata"
                                        playsinline=true
                                        src=src
                                        poster=poster
                                    ></video>
                                    <div class="video-preview-meta">
                                        {move || {
                                            if video_analyzing.get() {
                                                view! {
                                                    <div class="video-meta-row analyzing">
                                                        <span class="mini-spinner"></span>
                                                        <span>"正在分析视频并自动抓取封面帧…"</span>
                                                    </div>
                                                }.into_any()
                                            } else if let Some(info) = video_analysis.get() {
                                                view! {
                                                    <div class="video-meta-row">
                                                        <span>{format!(
                                                            "时长 {:.1}s · {}×{} · {:.0} fps",
                                                            info.duration, info.width, info.height, info.fps
                                                        )}</span>
                                                        <span class="video-meta-ok">{format!(
                                                            "已自动抓取 {} 张候选封面帧，可在右侧直接点选更换首图",
                                                            info.frames.len()
                                                        )}</span>
                                                    </div>
                                                }.into_any()
                                            } else {
                                                let err = video_error.get();
                                                if err.is_empty() {
                                                    view! { <div class="video-meta-row">"等待分析视频…"</div> }.into_any()
                                                } else {
                                                    view! {
                                                        <div class="video-meta-row error">
                                                            <span>{format!("自动抓取封面失败：{err}")}</span>
                                                        </div>
                                                    }.into_any()
                                                }
                                            }
                                        }}
                                    </div>
                                </div>
                            })
                        }}
                    </section>

                    <section class="sheet copy-sheet" id="copy-step">
                        <div class="sheet-head">
                            <span class="sheet-index">"02"</span>
                            <div class="sheet-heading">
                                <div class="sheet-title">"文案与时间"</div>
                                <div class="sheet-desc">"作为默认文案；各平台的标题与简介可在右侧单独覆盖"</div>
                            </div>
                        </div>
                        <div class="field field-title">
                            <div class="field-label">
                                <span>"视频标题"<span class="optional">"（选填）"</span></span>
                                <span class="field-hint">{move || format!("{}/30", title.get().chars().count())}</span>
                            </div>
                            <input
                                class="input"
                                type="text"
                                placeholder="视频默认标题（选填，抖音、微博最多 30 字；各平台可单独覆盖）"
                                prop:value=move || title.get()
                                on:input=move |ev| title.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field field-desc">
                            <div class="field-label">
                                <span>"视频简介"</span>
                                <span class="field-hint">{move || format!("{}/1000", desc.get().chars().count())}</span>
                            </div>
                            <textarea
                                class="textarea desc-area"
                                placeholder="补充视频默认简介（可选）；各平台可在右侧填写独立视频简介覆盖"
                                prop:value=move || desc.get()
                                on:input=move |ev| desc.set(event_target_value(&ev))
                            ></textarea>
                        </div>
                        <div class="field field-tags">
                            <div class="field-label">
                                <span>"话题标签"</span>
                                <span class="field-hint">{move || format!("{}/9", tags.get().len())}</span>
                            </div>
                            <div class="tag-list">
                                <For
                                    each={move || tags.get()}
                                    key=|t| t.clone()
                                    children={move |t| {
                                        let t_remove = t.clone();
                                        view! {
                                            <span class="tag-chip">
                                                <span>{format!("#{}", t)}</span>
                                                <button
                                                    type="button"
                                                    class="tag-remove"
                                                    title="移除标签"
                                                    on:click=move |_| {
                                                        tags.update(|list| list.retain(|x| x != &t_remove));
                                                    }
                                                >"×"</button>
                                            </span>
                                        }
                                    }}
                                />
                            </div>
                            <div class="tag-input-row">
                                <input
                                    class="input"
                                    type="text"
                                    placeholder="输入话题后按 Enter 或点击添加（空格 / 逗号可一次添加多个，不带 #）"
                                    prop:value=move || tag_input.get()
                                    on:input=move |ev| tag_input.set(event_target_value(&ev))
                                    on:keydown=move |ev| {
                                        if ev.key() == "Enter" {
                                            ev.prevent_default();
                                            add_tags_action();
                                        }
                                    }
                                />
                                <button class="btn btn-ghost" on:click=add_tags>"添加"</button>
                            </div>
                            <div class="rmb-hint">"话题标签最多 9 个，会作为平台话题提交；重复标签自动忽略。"</div>
                        </div>
                        <div class="field schedule-field" id="schedule-field">
                            <div class="schedule-title">"发布时间"</div>
                            <label class="check-wrap small">
                                <input
                                    type="checkbox"
                                    prop:checked=move || schedule_enabled.get()
                                    on:change=move |ev| schedule_enabled.set(event_target_checked(&ev))
                                />
                                <span>"定时发布（微博暂不支持，将立即发布）"</span>
                            </label>
                            <input
                                class="input"
                                type="datetime-local"
                                prop:disabled=move || !schedule_enabled.get()
                                prop:value=move || schedule.get()
                                on:input=move |ev| schedule.set(event_target_value(&ev))
                            />
                            <div class="schedule-presets">
                                <span class="schedule-preset-label">"快捷时间"</span>
                                <button
                                    type="button"
                                    class="chip-btn"
                                    on:click=move |_| {
                                        schedule.set(schedule_one_hour_later());
                                        schedule_enabled.set(true);
                                    }
                                >"1 小时后"</button>
                                <button
                                    type="button"
                                    class="chip-btn"
                                    on:click=move |_| {
                                        schedule.set(schedule_next_hour(20));
                                        schedule_enabled.set(true);
                                    }
                                >{next_evening_label}</button>
                                <button
                                    type="button"
                                    class="chip-btn"
                                    on:click=move |_| {
                                        schedule.set(schedule_at_next(1, 10));
                                        schedule_enabled.set(true);
                                    }
                                >"明天 10:00"</button>
                                <button
                                    type="button"
                                    class="chip-btn ghost"
                                    on:click=move |_| schedule.set(String::new())
                                >"清空"</button>
                            </div>
                        </div>
                    </section>
                </div>

                <div class="col-right">
                    <section class="preset-card" aria-label="声明方案">
                        <div class="preset-head preset-head-row">
                            <div class="preset-heading">
                                <div class="card-title preset-title">"声明方案"</div>
                                <div class="preset-desc">"一键写入四平台；之后仍可逐平台调整"</div>
                            </div>
                            <span class="preset-save-hint">
                                <Icon name="shield"/>
                                "自定义映射自动保存"
                            </span>
                        </div>
                        <div class="preset-grid">
                            <div class="preset-item preset-original">
                                <button type="button" class="preset-btn" on:click=move |_| apply_preset_ui(PresetKind::Original)>
                                    <span class="preset-ico">"原"</span>
                                    <span class="preset-text">
                                        <b>
                                            "原创"
                                            <span class=move || if ctx.preset_overrides.get().original.is_empty() { "preset-badge default" } else { "preset-badge custom" }>
                                                {move || if ctx.preset_overrides.get().original.is_empty() { "默认" } else { "已自定义" }}
                                            </span>
                                        </b>
                                        <small>"套用原创声明设置"</small>
                                    </span>
                                </button>
                                <div class="preset-item-foot">
                                    <button
                                        type="button"
                                        class="link-btn preset-edit-btn"
                                        on:click=move |_| open_preset_editor(PresetKind::Original)
                                    >"自定义"</button>
                                </div>
                            </div>
                            <div class="preset-item preset-repost">
                                <button type="button" class="preset-btn" on:click=move |_| apply_preset_ui(PresetKind::Repost)>
                                    <span class="preset-ico">"转"</span>
                                    <span class="preset-text">
                                        <b>
                                            "转载"
                                            <span class=move || if ctx.preset_overrides.get().repost.is_empty() { "preset-badge default" } else { "preset-badge custom" }>
                                                {move || if ctx.preset_overrides.get().repost.is_empty() { "默认" } else { "已自定义" }}
                                            </span>
                                        </b>
                                        <small>"套用转载声明设置"</small>
                                    </span>
                                </button>
                                <div class="preset-item-foot">
                                    <button
                                        type="button"
                                        class="link-btn preset-edit-btn"
                                        on:click=move |_| open_preset_editor(PresetKind::Repost)
                                    >"自定义"</button>
                                </div>
                            </div>
                            <div class="preset-item preset-ai">
                                <button type="button" class="preset-btn" on:click=move |_| apply_preset_ui(PresetKind::Ai)>
                                    <span class="preset-ico">"AI"</span>
                                    <span class="preset-text">
                                        <b>
                                            "AI 生成"
                                            <span class=move || if ctx.preset_overrides.get().ai.is_empty() { "preset-badge default" } else { "preset-badge custom" }>
                                                {move || if ctx.preset_overrides.get().ai.is_empty() { "默认" } else { "已自定义" }}
                                            </span>
                                        </b>
                                        <small>"套用 AI 生成标注设置"</small>
                                    </span>
                                </button>
                                <div class="preset-item-foot">
                                    <button
                                        type="button"
                                        class="link-btn preset-edit-btn"
                                        on:click=move |_| open_preset_editor(PresetKind::Ai)
                                    >"自定义"</button>
                                </div>
                            </div>
                        </div>
                    </section>
                    <section class="platform-studio sticky-card" id="platform-studio">
                        <div class="studio-head">
                            <div>
                                <div class="studio-title">"播出通道"</div>
                            </div>
                            <div class="studio-sub">
                                {move || format!(
                                    "已选 {}/{} 路 · 点击通道切换设置",
                                    selected_count(),
                                    ctx.platforms.get().len()
                                )}
                            </div>
                        </div>
                        <div class="studio-main">
                            <div class="studio-rail">
                                <For
                                    each={move || ctx.platforms.get()}
                                    key=|p| p.id.clone()
                                    children={move |p| {
                                        let pid_active = p.id.clone();
                                        let pid_click = p.id.clone();
                                        let pid_missing = p.id.clone();
                                        let pid_status_cls = p.id.clone();
                                        let pid_status_txt = p.id.clone();
                                        let pid_value = p.id.clone();
                                        let selected = match p.id.as_str() {
                                            "douyin" => sel_douyin,
                                            "kuaishou" => sel_kuaishou,
                                            "tencent" => sel_tencent,
                                            _ => sel_weibo,
                                        };
                                        view! {
                                            <div
                                                class="rail-item"
                                                class:active=move || active_platform.get() == pid_active
                                                class:missing=move || !ctx.accounts.get().iter().any(|a| a.platform == pid_missing && a.has_cookie && a.status != "invalid")
                                                on:click=move |_| active_platform.set(pid_click.clone())
                                            >
                                                <input
                                                    type="checkbox"
                                                    class="rail-check"
                                                    prop:checked=move || selected.get()
                                                    on:change=move |ev| selected.set(event_target_checked(&ev))
                                                />
                                                <span class="rail-ico" style=format!("background:{}", p.color)><PlatformLogo platform=pid_value.clone()/></span>
                                                <span class="rail-name">{p.name.clone()}</span>
                                                <span class=move || {
                                                    let ok = ctx.accounts.get().iter().any(|a| a.platform == pid_status_cls && a.has_cookie && a.status != "invalid");
                                                    if ok { "rail-count ready" } else { "rail-count missing" }
                                                }>
                                                    {move || {
                                                        let accounts = ctx.accounts.get();
                                                        if accounts.iter().any(|a| a.platform == pid_status_txt && a.has_cookie && a.status != "invalid") {
                                                            "已登录".to_string()
                                                        } else if accounts.iter().any(|a| a.platform == pid_status_txt) {
                                                            "已失效".to_string()
                                                        } else {
                                                            "未登录".to_string()
                                                        }
                                                    }}
                                                </span>
                                            </div>
                                        }
                                    }}
                                />
                            </div>
                            <div class="studio-settings">
                                {move || {
                                    let pid = active_platform.get();
                                    let Some(meta) = ctx.platforms.get().into_iter().find(|p| p.id == pid) else {
                                        return view! { <div class="empty-inline">"正在加载平台信息…"</div> }.into_any();
                                    };
                                    let Some(decl) = decls.for_platform(&pid) else {
                                        return view! { <div class="empty-inline">"未知平台"</div> }.into_any();
                                    };
                                    let Some(extra) = extras.for_platform(&pid) else {
                                        return view! { <div class="empty-inline">"未知平台"</div> }.into_any();
                                    };
                                    view! {
                                        <PlatformSettings
                                            meta=meta
                                            decl=decl
                                            extra=extra
                                            cover_portrait=cover_portrait
                                            cover_landscape=cover_landscape
                                            video_analysis=video_analysis
                                            video_analyzing=video_analyzing
                                        />
                                    }.into_any()
                                }}
                            </div>
                        </div>
                    </section>
                </div>
            </div>

            {move || {
                let Some(kind) = editor_kind.get() else { return None; };
                let platforms = ctx.platforms.get();
                Some(view! {
                    <div class="modal-mask">
                        <div class="modal preset-editor-modal">
                            <div class="modal-title">{format!("自定义「{}」一键套用", kind.label())}</div>
                            <div class="modal-sub">
                                "为四个平台分别选择点击该按钮时写入的声明 / 视频类型 / 原创开关；保存后下次自动沿用，未自定义时使用系统默认映射。"
                            </div>
                            <div class="preset-editor-list">
                                <For
                                    each={move || platforms.clone()}
                                    key=|p| p.id.clone()
                                    children={move |p| {
                                        let pname = p.name.clone();
                                        let pcolor = p.color.clone();
                                        let decl_label = p.declaration.label.clone();
                                        let options = p.declaration.options.clone();
                                        let supports_video_type = p.declaration.supports_video_type;
                                        let vt_options = p.declaration.video_type_options.clone();
                                        let supports_original = p.declaration.supports_original;
                                        let pid_logo = p.id.clone();
                                        let pid_content_val = p.id.clone();
                                        let pid_content_change = p.id.clone();
                                        let pid_vt_val = p.id.clone();
                                        let pid_vt_change = p.id.clone();
                                        let pid_orig_check = p.id.clone();
                                        let pid_orig_disabled = p.id.clone();
                                        let pid_orig_change = p.id.clone();
                                        view! {
                                            <div class="preset-editor-row">
                                                <div class="preset-editor-platform">
                                                    <span class="platform-mark small" style=format!("background:{}", pcolor)>
                                                        <PlatformLogo platform=pid_logo/>
                                                    </span>
                                                    <div class="preset-editor-platform-text">
                                                        <b>{pname}</b>
                                                        <small>{format!("{}映射", decl_label)}</small>
                                                    </div>
                                                </div>
                                                <div class="preset-editor-fields">
                                                    <label class="preset-editor-field">
                                                        <span>{format!("{}选项", decl_label)}</span>
                                                        <select
                                                            class="select"
                                                            prop:value=move || {
                                                                editor_actions.get().get(&pid_content_val)
                                                                    .map(|a| a.content_declaration.clone())
                                                                    .unwrap_or_default()
                                                            }
                                                            on:change=move |ev| {
                                                                let v = event_target_value(&ev);
                                                                let pid_c = pid_content_change.clone();
                                                                editor_actions.update(|map| {
                                                                    if let Some(a) = map.get_mut(&pid_c) {
                                                                        a.content_declaration = v.clone();
                                                                        if pid_c == "tencent" && v == "内容为转载" {
                                                                            a.is_original = Some(false);
                                                                        }
                                                                    }
                                                                });
                                                            }
                                                        >
                                                            <For
                                                                each={move || options.clone()}
                                                                key=|o| o.value.clone()
                                                                children={|o| view! { <option value=o.value.clone()>{o.label.clone()}</option> }}
                                                            />
                                                        </select>
                                                    </label>
                                                    {if supports_video_type {
                                                        Some(view! {
                                                            <label class="preset-editor-field">
                                                                <span>"视频类型"</span>
                                                                <select
                                                                    class="select"
                                                                    prop:value=move || {
                                                                        editor_actions.get().get(&pid_vt_val)
                                                                            .and_then(|a| a.video_type.clone())
                                                                            .unwrap_or_default()
                                                                    }
                                                                    on:change=move |ev| {
                                                                        let v = event_target_value(&ev);
                                                                        let pid_v = pid_vt_change.clone();
                                                                        editor_actions.update(|map| {
                                                                            if let Some(a) = map.get_mut(&pid_v) {
                                                                                a.video_type = Some(v.clone());
                                                                            }
                                                                        });
                                                                    }
                                                                >
                                                                    <For
                                                                        each={move || vt_options.clone()}
                                                                        key=|o| o.value.clone()
                                                                        children={|o| view! { <option value=o.value.clone()>{o.label.clone()}</option> }}
                                                                    />
                                                                </select>
                                                            </label>
                                                        })
                                                    } else {
                                                        None
                                                    }}
                                                    {if supports_original {
                                                        Some(view! {
                                                            <label class="preset-editor-check">
                                                                <input
                                                                    type="checkbox"
                                                                    prop:checked=move || {
                                                                        editor_actions.get().get(&pid_orig_check)
                                                                            .and_then(|a| a.is_original)
                                                                            .unwrap_or(false)
                                                                    }
                                                                    disabled=move || {
                                                                        editor_actions.get().get(&pid_orig_disabled)
                                                                            .map(|a| a.content_declaration == "内容为转载")
                                                                            .unwrap_or(false)
                                                                    }
                                                                    on:change=move |ev| {
                                                                        let checked = event_target_checked(&ev);
                                                                        let pid_o = pid_orig_change.clone();
                                                                        editor_actions.update(|map| {
                                                                            if let Some(a) = map.get_mut(&pid_o) {
                                                                                a.is_original = Some(checked);
                                                                            }
                                                                        });
                                                                    }
                                                                />
                                                                <span>"同时声明原创"</span>
                                                            </label>
                                                        })
                                                    } else {
                                                        None
                                                    }}
                                                </div>
                                            </div>
                                        }
                                    }}
                                />
                            </div>
                            {move || editor_error.get().map(|e| view! { <div class="preset-editor-error">{e}</div> })}
                            <div class="preset-editor-actions">
                                <button
                                    type="button"
                                    class="btn btn-ghost btn-sm preset-reset-btn"
                                    disabled=move || editor_saving.get()
                                    on:click=reset_preset_editor
                                >"恢复默认"</button>
                                <div class="preset-editor-actions-right">
                                    <button
                                        type="button"
                                        class="btn btn-ghost btn-sm"
                                        disabled=move || editor_saving.get()
                                        on:click=close_preset_editor
                                    >"取消"</button>
                                    <button
                                        type="button"
                                        class="btn btn-primary btn-sm"
                                        disabled=move || editor_saving.get()
                                        on:click=save_preset_editor
                                    >
                                        {move || if editor_saving.get() { "保存中…" } else { "保存自定义" }}
                                    </button>
                                </div>
                            </div>
                        </div>
                    </div>
                })
            }}
        </div>
    }
}

// ---------------------------------------------------------------------------
// 账号矩阵：左侧平台/账号，右侧真实内嵌浏览器（Tauri 子 WebView / WKWebView）
// ---------------------------------------------------------------------------
fn pick_default_account(accounts: &[Account], platform: &str) -> Option<String> {
    accounts
        .iter()
        .filter(|a| a.platform == platform)
        .find(|a| a.has_cookie && a.status == "valid")
        .or_else(|| {
            accounts
                .iter()
                .find(|a| a.platform == platform && a.has_cookie)
        })
        .or_else(|| accounts.iter().find(|a| a.platform == platform))
        .map(|a| a.id.clone())
}

fn stage_bounds() -> Option<EmbeddedBounds> {
    let win = web_sys::window()?;
    let doc = win.document()?;
    let el = doc.get_element_by_id("embedded-stage")?;
    let rect = el.get_bounding_client_rect();
    let (x, y, width, height) = (rect.x(), rect.y(), rect.width(), rect.height());
    if x.is_finite() && y.is_finite() && width.is_finite() && height.is_finite() && width >= 40.0 && height >= 40.0 {
        Some(EmbeddedBounds { x, y, width, height })
    } else {
        None
    }
}

fn bounds_similar(a: &EmbeddedBounds, b: &EmbeddedBounds) -> bool {
    (a.x - b.x).abs() < 0.5
        && (a.y - b.y).abs() < 0.5
        && (a.width - b.width).abs() < 0.5
        && (a.height - b.height).abs() < 0.5
}

#[component]
fn AccountsView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    // 从发布页「去账号矩阵登录」带入的平台优先，否则默认抖音
    let pending_platform = ctx.pending_accounts_platform.get_untracked();
    let came_from_publish = pending_platform.is_some();
    let initial_platform = pending_platform.unwrap_or_else(|| "douyin".to_string());
    ctx.pending_accounts_platform.set(None);
    let selected_platform = RwSignal::new(initial_platform);
    let selected_account = RwSignal::new(String::new());
    // 是否处于“新账号扫码登录”模式（右侧打开平台登录页，登录成功后落库为账号）
    let fresh_login = RwSignal::new(false);
    let embedded = RwSignal::new(Option::<EmbeddedStatus>::None);
    let opening = RwSignal::new(false);
    let open_error = RwSignal::new(Option::<String>::None);
    let delete_confirm = RwSignal::new(false);
    let checking = RwSignal::new(false);
    let delete_esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && delete_confirm.get_untracked() {
            ev.prevent_default();
            delete_confirm.set(false);
        }
    });
    on_cleanup(move || delete_esc.remove());
    let alive = Arc::new(AtomicBool::new(true));
    let last_bounds = Arc::new(Mutex::new(Option::<EmbeddedBounds>::None));
    // 打开请求采用 latest-wins 队列：打开过程中连续点击平台只保留最后一次请求，避免旧请求被丢弃或串页
    let pending_open: Arc<Mutex<Option<(String, Option<String>, bool)>>> = Arc::new(Mutex::new(None));
    let open_running = Arc::new(AtomicBool::new(false));

    let active_account = Memo::new(move |_| {
        let id = selected_account.get();
        if id.is_empty() {
            return None;
        }
        ctx.accounts.get().into_iter().find(|a| a.id == id)
    });

    // 统一的“打开内嵌浏览器”入口：计算视口位置后调用 Rust 创建/切换真实子 WebView
    let last_bounds_for_open = last_bounds.clone();
    let alive_for_open = alive.clone();
    let pending_for_open = pending_open.clone();
    let running_for_open = open_running.clone();
    let open_embedded: Arc<dyn Fn(String, Option<String>, bool) + Send + Sync> =
        Arc::new(move |platform, account_id, fresh| {
            if let Ok(mut slot) = pending_for_open.lock() {
                *slot = Some((platform, account_id, fresh));
            }
            if running_for_open.swap(true, Ordering::SeqCst) {
                // 已有 worker 在处理队列，它会在当前请求完成后自动取出最新请求
                return;
            }
            let bounds_slot = last_bounds_for_open.clone();
            let alive_task = alive_for_open.clone();
            let pending = pending_for_open.clone();
            let running = running_for_open.clone();
            spawn_local(async move {
                loop {
                    if !alive_task.load(Ordering::Relaxed) {
                        running.store(false, Ordering::SeqCst);
                        return;
                    }
                    let next = pending.lock().ok().and_then(|mut slot| slot.take());
                    let Some((platform, account_id, fresh)) = next else {
                        running.store(false, Ordering::SeqCst);
                        return;
                    };
                    opening.set(true);
                    open_error.set(None);
                    delete_confirm.set(false);
                    embedded.set(None);

                    let mut found = None;
                    for _ in 0..50 {
                        if !alive_task.load(Ordering::Relaxed) {
                            opening.set(false);
                            running.store(false, Ordering::SeqCst);
                            return;
                        }
                        if let Some(b) = stage_bounds() {
                            found = Some(b);
                            break;
                        }
                        gloo_timers::future::TimeoutFuture::new(40).await;
                    }
                    let Some(bounds) = found else {
                        opening.set(false);
                        open_error.set(Some("内嵌浏览器区域尚未就绪，请点击重试".into()));
                        continue;
                    };
                    let result = embedded_open(&platform, account_id.as_deref(), fresh, &bounds).await;
                    if !alive_task.load(Ordering::Relaxed) {
                        // 打开过程中已离开账号矩阵：确保刚创建的子 WebView 被关闭
                        let _ = embedded_close().await;
                        opening.set(false);
                        running.store(false, Ordering::SeqCst);
                        return;
                    }
                    match result {
                        Ok(st) => {
                            *bounds_slot.lock().unwrap() = Some(bounds);
                            embedded.set(Some(st));
                        }
                        Err(e) => {
                            embedded.set(None);
                            open_error.set(Some(e));
                        }
                    }
                    opening.set(false);
                }
            });
        });

    // 进入账号矩阵：刷新账号列表，选中平台默认账号；没有账号时直接打开扫码登录页
    let alive_init = alive.clone();
    let open_init = open_embedded.clone();
    spawn_local(async move {
        if let Ok(list) = fetch_accounts().await {
            ctx.accounts.set(list);
        }
        gloo_timers::future::TimeoutFuture::new(120).await;
        if !alive_init.load(Ordering::Relaxed) {
            return;
        }
        let accounts = ctx.accounts.get_untracked();
        let platform = selected_platform.get_untracked();
        let best = pick_default_account(&accounts, &platform);
        let fresh = best.is_none();
        selected_account.set(best.clone().unwrap_or_default());
        fresh_login.set(fresh);
        open_init(platform, best, fresh);
    });

    // 轮询内嵌浏览器状态：登录成功后同步账号列表并提示
    let alive_poll = alive.clone();
    spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(650).await;
            if !alive_poll.load(Ordering::Relaxed) {
                break;
            }
            if opening.get_untracked() {
                continue;
            }
            let Some(cur) = embedded.get_untracked() else {
                continue;
            };
            if !cur.active {
                continue;
            }
            let Ok(st) = embedded_status().await else {
                continue;
            };
            if !alive_poll.load(Ordering::Relaxed) {
                break;
            }
            if !st.active {
                embedded.set(None);
                continue;
            }
            let was_pending = embedded
                .get_untracked()
                .map(|s| s.pending_login)
                .unwrap_or(false);
            let created = was_pending && !st.pending_login && st.logged_in;
            let saved_now = st.saved_now;
            let platform = st.platform.clone();
            let account_id = st.account_id.clone();
            if embedded.get_untracked().as_ref() != Some(&st) {
                embedded.set(Some(st));
            }
            if saved_now || created {
                if let Ok(list) = fetch_accounts().await {
                    ctx.accounts.set(list);
                }
                if created
                    || (saved_now
                        && (fresh_login.get_untracked() || selected_account.get_untracked().is_empty()))
                {
                    selected_account.set(account_id);
                    fresh_login.set(false);
                }
                if saved_now {
                    let label = platform_label(&platform);
                    let msg = if created {
                        format!("{label} 登录成功，账号已保存并同步登录态")
                    } else {
                        format!("{label} 登录成功，登录态已更新")
                    };
                    show_toast(&ctx, "success", &msg);
                }
            }
        }
    });

    // 视口变化（窗口缩放 / 布局变化）时同步子 WebView 的 bounds
    let alive_bounds = alive.clone();
    let bounds_slot = last_bounds.clone();
    spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(200).await;
            if !alive_bounds.load(Ordering::Relaxed) {
                break;
            }
            if opening.get_untracked() {
                continue;
            }
            if !embedded.get_untracked().map(|s| s.active).unwrap_or(false) {
                continue;
            }
            let Some(b) = stage_bounds() else {
                continue;
            };
            let changed = {
                let guard = bounds_slot.lock().unwrap();
                guard
                    .as_ref()
                    .map(|old| !bounds_similar(old, &b))
                    .unwrap_or(true)
            };
            if changed && crate::ipc::embedded_set_bounds(&b).await.is_ok() {
                *bounds_slot.lock().unwrap() = Some(b);
            }
        }
    });

    // 离开账号矩阵时关闭子 WebView（会先静默同步一次最新登录态）
    let alive_cleanup = alive.clone();
    on_cleanup(move || {
        alive_cleanup.store(false, Ordering::Relaxed);
        spawn_local(async move {
            let _ = embedded_close().await;
        });
    });

    let do_action = move |action: &'static str| {
        spawn_local(async move {
            if let Err(e) = embedded_action(action).await {
                show_toast(&ctx, "error", &e);
            }
        });
    };

    let display_url = move || {
        if let Some(st) = embedded.get() {
            if !st.url.trim().is_empty() && st.url != "about:blank" {
                return st.url;
            }
        }
        platform_manage_url(&selected_platform.get()).to_string()
    };

    let browser_status = move || -> (String, &'static str) {
        if opening.get() {
            return ("正在打开页面".to_string(), "browser-pill loading");
        }
        if let Some(st) = embedded.get() {
            if st.logged_in {
                return ("已登录".to_string(), "browser-pill ok");
            }
            if st.pending_login {
                return ("等待扫码登录".to_string(), "browser-pill wait");
            }
            return ("请扫码登录".to_string(), "browser-pill wait");
        }
        if open_error.get().is_some() {
            return ("打开失败".to_string(), "browser-pill err");
        }
        ("正在准备".to_string(), "browser-pill loading")
    };

    let open_platform = open_embedded.clone();
    let open_account = open_embedded.clone();
    let open_placeholder = open_embedded.clone();
    let open_confirm_bar = open_embedded.clone();
    let open_add_head = open_embedded.clone();

    view! {
        <div class="page accounts-page">
            <div class="toolbar">
                <div class="toolbar-info">
                    <span class="toolbar-pill">
                        <span class="live-dot"></span>
                        {move || format!("{} 个账号在线", ctx.accounts.get().iter().filter(|a| a.status == "valid").count())}
                    </span>
                    <span class="toolbar-note">
                        "点击左侧平台即可在右侧直接操作平台真实网页；每个平台保留 1 个账号，未登录可直接扫码。"
                    </span>
                </div>
                <div class="toolbar-actions">
                    {came_from_publish.then(|| view! {
                        <button class="btn btn-primary btn-sm" on:click=move |_| ctx.view.set(View::Publish)>
                            <Icon name="back"/>
                            "返回发布中心"
                        </button>
                    })}
                    <button class="btn btn-ghost btn-sm" on:click=move |_| refresh_accounts(ctx)>
                        <Icon name="refresh"/>"刷新"
                    </button>
                </div>
            </div>

            <div class="matrix-workspace">
                <aside class="card matrix-side">
                    <div class="matrix-side-head">
                        <div class="card-title">"平台与账号"</div>
                    </div>
                    <div class="matrix-platform-list">
                        <For
                            each={move || ctx.platforms.get()}
                            key=|p| p.id.clone()
                            children={move |p| {
                                let open_click = open_platform.clone();
                                let pid_set = p.id.clone();
                                let pid_active = p.id.clone();
                                let pid_count = p.id.clone();
                                let pid_mark = p.id.clone();
                                view! {
                                    <button
                                        type="button"
                                        class="matrix-platform"
                                        class:active=move || selected_platform.get() == pid_active
                                        on:click=move |_| {
                                            let pid = pid_set.clone();
                                            let accounts = ctx.accounts.get_untracked();
                                            let best = pick_default_account(&accounts, &pid);
                                            let fresh = best.is_none();
                                            selected_platform.set(pid.clone());
                                            selected_account.set(best.clone().unwrap_or_default());
                                            fresh_login.set(fresh);
                                            open_click(pid, best, fresh);
                                        }
                                    >
                                        <span class="platform-mark" style=format!("background:{}", p.color)>
                                            <PlatformLogo platform=pid_mark.clone()/>
                                        </span>
                                        <span class="matrix-platform-text">
                                            <b>{p.name.clone()}</b>
                                            <small>
                                                {move || {
                                                    let all = ctx.accounts.get().into_iter().filter(|a| a.platform == pid_count).count();
                                                    if all == 0 { "未连接账号".to_string() } else { format!("{} 个账号", all) }
                                                }}
                                            </small>
                                        </span>
                                        <span class="matrix-platform-arrow">"›"</span>
                                    </button>
                                }
                            }}
                        />
                    </div>
                    <div class="matrix-accounts">
                        <div class="matrix-accounts-head">
                            <span>{move || format!("{} 账号", platform_label(&selected_platform.get()))}</span>
                            {move || {
                                let pid = selected_platform.get();
                                let has_account = ctx.accounts.get().iter().any(|a| a.platform == pid);
                                if has_account || fresh_login.get() {
                                    return None;
                                }
                                let open_click = open_add_head.clone();
                                Some(view! {
                                    <button
                                        class="link-btn"
                                        disabled=move || opening.get()
                                        on:click=move |_| {
                                            let pid = selected_platform.get_untracked();
                                            selected_account.set(String::new());
                                            fresh_login.set(true);
                                            open_click(pid, None, true);
                                        }
                                    >"扫码登录"</button>
                                })
                            }}
                        </div>
                        <div class="matrix-account-list">
                            {move || {
                                fresh_login.get().then(|| view! {
                                    <div class="matrix-account pending active">
                                        <span class="account-avatar small pending"><span class="spinner tiny"></span></span>
                                        <span class="matrix-account-text">
                                            <b>"平台扫码登录"</b>
                                            <span class="badge badge-warn">"等待扫码"</span>
                                        </span>
                                    </div>
                                })
                            }}
                            {move || {
                                let pid = selected_platform.get();
                                let list: Vec<Account> = ctx
                                    .accounts
                                    .get()
                                    .into_iter()
                                    .filter(|a| a.platform == pid)
                                    .collect();
                                if list.is_empty() && !fresh_login.get() {
                                    return view! {
                                        <div class="matrix-empty">"暂无账号，右侧会直接打开平台扫码登录页"</div>
                                    }.into_any();
                                }
                                let open_account_for_list = open_account.clone();
                                view! {
                                    <For
                                        each={move || {
                                            let p = selected_platform.get();
                                            ctx.accounts
                                                .get()
                                                .into_iter()
                                                .filter(|a| a.platform == p)
                                                .collect::<Vec<_>>()
                                        }}
                                        key=|a| format!("{}|{}|{}", a.id, a.status, a.has_cookie)
                                        children={move |a| {
                                            let open_click = open_account_for_list.clone();
                                            let id_click = a.id.clone();
                                            let pid_click = a.platform.clone();
                                            let id_active = a.id.clone();
                                            let id_badge_cls = a.id.clone();
                                            let id_badge_txt = a.id.clone();
                                            let base_cls = account_status_class(&a.status);
                                            let base_txt = account_status_label(&a.status);
                                            let name = a.account_name.clone();
                                            let initial = name
                                                .chars()
                                                .next()
                                                .map(|c| c.to_string())
                                                .unwrap_or_else(|| "?".into())
                                                .to_uppercase();
                                            view! {
                                                <button
                                                    type="button"
                                                    class="matrix-account"
                                                    class:active=move || selected_account.get() == id_active && !fresh_login.get()
                                                    on:click=move |_| {
                                                        let id = id_click.clone();
                                                        let pid = pid_click.clone();
                                                        selected_platform.set(pid.clone());
                                                        selected_account.set(id.clone());
                                                        fresh_login.set(false);
                                                        open_click(pid, Some(id), false);
                                                    }
                                                >
                                                    <span class="account-avatar small">{initial}</span>
                                                    <span class="matrix-account-text">
                                                        <b>{name}</b>
                                                        <span class=move || {
                                                            if let Some(st) = embedded.get() {
                                                                if st.active && st.account_id == id_badge_cls && !st.pending_login {
                                                                    return if st.logged_in { "badge badge-valid" } else { "badge badge-warn" };
                                                                }
                                                            }
                                                            base_cls
                                                        }>
                                                            {move || {
                                                                if let Some(st) = embedded.get() {
                                                                    if st.active && st.account_id == id_badge_txt && !st.pending_login {
                                                                        return if st.logged_in { "已登录" } else { "请扫码登录" };
                                                                    }
                                                                }
                                                                base_txt
                                                            }}
                                                        </span>
                                                    </span>
                                                </button>
                                            }
                                        }}
                                    />
                                }.into_any()
                            }}
                        </div>
                    </div>
                </aside>

                <section class="card matrix-main">
                    <div class="browser-bar">
                        {move || {
                            if delete_confirm.get() {
                                let Some(acc) = active_account.get() else {
                                    return view! {
                                        <div class="browser-confirm-inline">
                                            <div class="browser-confirm-text">"没有可删除的账号"</div>
                                        </div>
                                    }.into_any();
                                };
                                let open_after = open_confirm_bar.clone();
                                let del_id = acc.id.clone();
                                let del_name = acc.account_name.clone();
                                let del_platform = acc.platform.clone();
                                view! {
                                    <div class="browser-confirm-inline">
                                        <div class="browser-confirm-text">
                                            <Icon name="trash"/>
                                            <span>
                                                "确认删除账号「"{del_name.clone()}"」？本地加密 Cookie 与浏览器档案会一并清理，且不可恢复。"
                                            </span>
                                        </div>
                                        <div class="browser-confirm-actions">
                                            <button
                                                class="btn btn-ghost btn-sm"
                                                on:click=move |_| delete_confirm.set(false)
                                            >"取消"</button>
                                            <button
                                                class="btn btn-danger btn-sm"
                                                on:click=move |_| {
                                                    if checking.get_untracked() {
                                                        return;
                                                    }
                                                    let id = del_id.clone();
                                                    let name = del_name.clone();
                                                    let pid = del_platform.clone();
                                                    delete_confirm.set(false);
                                                    let open_after = open_after.clone();
                                                    spawn_local(async move {
                                                        match delete_account(&id).await {
                                                            Ok(()) => {
                                                                show_toast(&ctx, "info", &format!("已删除账号「{name}」"));
                                                                let list = fetch_accounts().await.unwrap_or_default();
                                                                ctx.accounts.set(list.clone());
                                                                let next = pick_default_account(&list, &pid);
                                                                let fresh = next.is_none();
                                                                selected_platform.set(pid.clone());
                                                                selected_account.set(next.clone().unwrap_or_default());
                                                                fresh_login.set(fresh);
                                                                embedded.set(None);
                                                                open_after(pid, next, fresh);
                                                            }
                                                            Err(e) => show_toast(&ctx, "error", &e),
                                                        }
                                                    });
                                                }
                                            >"确认删除"</button>
                                        </div>
                                    </div>
                                }.into_any()
                            } else {
                                view! {
                                    <div class="browser-nav">
                                        <button
                                            type="button"
                                            class="browser-nav-btn"
                                            title="后退"
                                            on:click=move |_| do_action("back")
                                        ><Icon name="back"/></button>
                                        <button
                                            type="button"
                                            class="browser-nav-btn"
                                            title="前进"
                                            on:click=move |_| do_action("forward")
                                        ><Icon name="forward"/></button>
                                        <button
                                            type="button"
                                            class="browser-nav-btn"
                                            title="刷新页面"
                                            on:click=move |_| do_action("reload")
                                        ><Icon name="refresh"/></button>
                                        <button
                                            type="button"
                                            class="browser-nav-btn"
                                            title="返回平台管理页"
                                            on:click=move |_| do_action("home")
                                        ><Icon name="home"/></button>
                                    </div>
                                    <div class="browser-address" title=move || display_url()>
                                        <Icon name="shield"/>
                                        <span class="browser-url">{move || display_url()}</span>
                                        <span class=move || { let (_, cls) = browser_status(); cls }>
                                            {move || { let (label, _) = browser_status(); label }}
                                        </span>
                                    </div>
                                    {move || {
                                        active_account.get().map(|acc| {
                                            let check_id = acc.id.clone();
                                            view! {
                                                <div class="browser-tools">
                                                    <button
                                                        type="button"
                                                        class="browser-tool-btn"
                                                        title="检测登录态"
                                                        aria-label="检测登录态"
                                                        disabled=move || checking.get()
                                                        on:click=move |_| {
                                                            if checking.get_untracked() {
                                                                return;
                                                            }
                                                            let id = check_id.clone();
                                                            checking.set(true);
                                                            spawn_local(async move {
                                                                match check_account(&id).await {
                                                                    Ok(updated) => {
                                                                        let ok = updated.status == "valid";
                                                                        show_toast(
                                                                            &ctx,
                                                                            if ok { "success" } else { "error" },
                                                                            &format!("{}：{}", updated.account_name, account_status_label(&updated.status)),
                                                                        );
                                                                        if let Ok(list) = fetch_accounts().await {
                                                                            ctx.accounts.set(list);
                                                                        }
                                                                    }
                                                                    Err(e) => show_toast(&ctx, "error", &e),
                                                                }
                                                                checking.set(false);
                                                            });
                                                        }
                                                    >
                                                        {move || if checking.get() {
                                                            view! { <span class="mini-spinner"></span> }.into_any()
                                                        } else {
                                                            view! { <Icon name="shield"/> }.into_any()
                                                        }}
                                                    </button>
                                                    <button
                                                        type="button"
                                                        class="browser-tool-btn danger"
                                                        title="删除账号"
                                                        aria-label="删除账号"
                                                        on:click=move |_| delete_confirm.set(true)
                                                    >
                                                        <Icon name="trash"/>
                                                    </button>
                                                </div>
                                            }
                                        })
                                    }}
                                }.into_any()
                            }
                        }}
                    </div>

                    <div class="embedded-stage" id="embedded-stage">
                        {move || {
                            if opening.get() {
                                return view! {
                                    <div class="embedded-placeholder">
                                        <span class="spinner"></span>
                                        <div class="embedded-placeholder-title">
                                            {format!("正在内嵌浏览器中打开{}…", platform_label(&selected_platform.get()))}
                                        </div>
                                        <div class="embedded-placeholder-sub">"直接加载平台真实网页，无需外部窗口"</div>
                                    </div>
                                }.into_any();
                            }
                            if let Some(err) = open_error.get() {
                                let open_retry = open_placeholder.clone();
                                return view! {
                                    <div class="embedded-placeholder error">
                                        <div class="embedded-placeholder-title">"内嵌浏览器打开失败"</div>
                                        <div class="embedded-placeholder-sub">{err}</div>
                                        <button
                                            class="btn btn-primary btn-sm"
                                            on:click=move |_| {
                                                let pid = selected_platform.get_untracked();
                                                let acc = selected_account.get_untracked();
                                                let fresh = fresh_login.get_untracked() || acc.is_empty();
                                                open_retry(pid, if fresh { None } else { Some(acc) }, fresh);
                                            }
                                        >"重试打开"</button>
                                    </div>
                                }.into_any();
                            }
                            if embedded.get().map(|s| s.active).unwrap_or(false) {
                                // 真实子 WebView 会覆盖在此区域上方；保留纯色占位避免加载瞬间闪黑
                                return view! {
                                    <div class="embedded-placeholder quiet"></div>
                                }.into_any();
                            }
                            view! {
                                <div class="embedded-placeholder">
                                    <span class="spinner"></span>
                                    <div class="embedded-placeholder-title">"正在准备内嵌浏览器…"</div>
                                </div>
                            }.into_any()
                        }}
                    </div>
                </section>
            </div>
        </div>
    }
}

// ---------------------------------------------------------------------------
// 任务中心
// ---------------------------------------------------------------------------
#[component]
fn TasksView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let tab = RwSignal::new("all");
    let platform_filter = RwSignal::new("all".to_string());
    let state_filter = RwSignal::new("all".to_string());
    let query = RwSignal::new(String::new());
    let detail_group = RwSignal::new(Option::<String>::None);
    let drawer_esc = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && detail_group.get_untracked().is_some() {
            ev.prevent_default();
            detail_group.set(None);
        }
    });
    on_cleanup(move || drawer_esc.remove());

    // 任务列表以「发布任务」为单位：同一次提交的多个平台子任务聚合为一条记录。
    let filtered = Memo::new(move |_| {
        let source = if tab.get() == "history" {
            ctx.history.get()
        } else {
            ctx.tasks.get()
        };
        let groups = group_tasks(source);
        let pf = platform_filter.get();
        let sf = state_filter.get();
        let q = query.get().trim().to_lowercase();
        groups
            .into_iter()
            .filter(|g| {
                if pf != "all" && !g.tasks.iter().any(|t| t.platform == pf) {
                    return false;
                }
                if sf != "all" && group_bucket(g) != sf {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                g.key.to_lowercase().contains(&q)
                    || g.tasks.iter().any(|t| {
                        t.title.to_lowercase().contains(&q)
                            || t.account_name.to_lowercase().contains(&q)
                            || t.id.to_lowercase().contains(&q)
                            || platform_label(&t.platform).contains(&q)
                            || t.platform.to_lowercase().contains(&q)
                    })
            })
            .collect::<Vec<_>>()
    });

    view! {
        <div class="page tasks-page">
            <section class="task-command">
            <div class="toolbar">
                <div class="tabs">
                    <button class:active=move || tab.get() == "all" on:click=move |_| tab.set("all")>"全部任务"</button>
                    <button class:active=move || tab.get() == "history" on:click=move |_| tab.set("history")>"发布历史"</button>
                </div>
                <div class="toolbar-actions">
                    <button class="btn btn-ghost btn-sm" on:click=move |_| refresh_tasks(ctx)>
                        <Icon name="refresh"/>"刷新"
                    </button>
                </div>
            </div>
            <div class="task-filters">
                <select
                    class="select filter-select"
                    prop:value=move || platform_filter.get()
                    on:change=move |ev| platform_filter.set(event_target_value(&ev))
                >
                    <option value="all">"全部平台"</option>
                    <option value="douyin">"抖音"</option>
                    <option value="kuaishou">"快手"</option>
                    <option value="tencent">"视频号"</option>
                    <option value="weibo">"微博"</option>
                </select>
                <select
                    class="select filter-select"
                    prop:value=move || state_filter.get()
                    on:change=move |ev| state_filter.set(event_target_value(&ev))
                >
                    <option value="all">"全部状态"</option>
                    <option value="active">"进行中"</option>
                    <option value="reviewing">"审核中 / 已提交"</option>
                    <option value="published">"已发布"</option>
                    <option value="failed">"失败 / 未通过"</option>
                </select>
                <input
                    class="input filter-search"
                    type="text"
                    placeholder="搜索标题 / 账号 / 平台 / 任务 ID"
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                />
                <span class="filter-count">
                    {move || format!("共 {} 个发布任务", filtered.get().len())}
                </span>
            </div>
            </section>
            <div class="stats-row task-stats">
                <div class="stat-card">
                    <div class="stat-label">"进行中"</div>
                    <div class="stat-value">
                        {move || group_tasks(ctx.tasks.get()).iter().filter(|g| group_bucket(g) == "active").count()}
                    </div>
                    <div class="stat-foot">"排队与发布中的发布任务"</div>
                </div>
                <div class="stat-card warn-card">
                    <div class="stat-label">"审核中 / 已提交"</div>
                    <div class="stat-value">
                        {move || group_tasks(ctx.tasks.get()).iter().filter(|g| group_bucket(g) == "reviewing").count()}
                    </div>
                    <div class="stat-foot">"等待平台审核或转码"</div>
                </div>
                <div class="stat-card success">
                    <div class="stat-label">"已发布"</div>
                    <div class="stat-value">
                        {move || group_tasks(ctx.tasks.get()).iter().filter(|g| group_bucket(g) == "published").count()}
                    </div>
                    <div class="stat-foot">"全部平台已确认发布"</div>
                </div>
                <div class="stat-card danger">
                    <div class="stat-label">"失败 / 未通过"</div>
                    <div class="stat-value">
                        {move || group_tasks(ctx.tasks.get()).iter().filter(|g| group_bucket(g) == "failed").count()}
                    </div>
                    <div class="stat-foot">"存在失败平台，可重试或到后台处理"</div>
                </div>
            </div>
            <div class="task-list">
                {move || {
                    let list = filtered.get();
                    if list.is_empty() {
                        let has_filter = platform_filter.get() != "all"
                            || state_filter.get() != "all"
                            || !query.get().trim().is_empty();
                        let empty_text = if has_filter {
                            "没有符合筛选条件的发布任务"
                        } else if tab.get() == "history" {
                            "暂无发布历史"
                        } else {
                            "暂无任务，去发布中心提交第一条视频吧"
                        };
                        view! {
                            <div class="empty-state">
                                <div class="empty-icon"><Icon name="tasks"/></div>
                                <div>{empty_text}</div>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <For
                                each=move || filtered.get()
                                key=|g| g.key.clone()
                                children={move |g| view! { <TaskRow initial=g detail_group=detail_group /> }}
                            />
                        }.into_any()
                    }
                }}
            </div>
            <TaskDetailDrawer detail_group=detail_group />
        </div>
    }
}

/// 单个发布任务卡片：一次视频发布（可能包含多个平台子任务），整卡操作作用于全部平台。
#[component]
fn TaskRow(initial: TaskGroup, detail_group: RwSignal<Option<String>>) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let group = RwSignal::new(initial);
    let group_key = group.get_untracked().key.clone();

    // 任务列表按发布任务 key 复用同一张卡片，进度/状态更新时原地刷新。
    Effect::new(move |_| {
        let key = group_key.clone();
        let found = group_tasks(ctx.tasks.get())
            .into_iter()
            .find(|g| g.key == key)
            .or_else(|| group_tasks(ctx.history.get()).into_iter().find(|g| g.key == key));
        if let Some(g) = found {
            if group.get_untracked() != g {
                group.set(g);
            }
        }
    });

    let cancel_busy = RwSignal::new(false);
    let retry_busy = RwSignal::new(false);
    let refresh_busy = RwSignal::new(false);

    let on_cancel = move |_| {
        if cancel_busy.get_untracked() {
            return;
        }
        let ids: Vec<String> = group
            .get_untracked()
            .tasks
            .into_iter()
            .filter(|t| matches!(t.status.as_str(), "queued" | "running"))
            .map(|t| t.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        cancel_busy.set(true);
        spawn_local(async move {
            let mut ok = 0usize;
            let mut last_err: Option<String> = None;
            for id in ids {
                match cancel_task(&id).await {
                    Ok(_) => ok += 1,
                    Err(e) => last_err = Some(e),
                }
            }
            cancel_busy.set(false);
            match last_err {
                Some(e) => show_toast(&ctx, "error", &e),
                None => show_toast(&ctx, "info", &format!("已取消发布任务下的 {ok} 个平台子任务")),
            }
            refresh_tasks(ctx);
        });
    };

    let on_retry = move |_| {
        if retry_busy.get_untracked() {
            return;
        }
        let ids: Vec<String> = group
            .get_untracked()
            .tasks
            .into_iter()
            .filter(|t| matches!(t.status.as_str(), "failed" | "cancelled"))
            .map(|t| t.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        retry_busy.set(true);
        spawn_local(async move {
            let mut ok = 0usize;
            let mut last_err: Option<String> = None;
            for id in ids {
                match retry_task(&id).await {
                    Ok(_) => ok += 1,
                    Err(e) => last_err = Some(e),
                }
            }
            retry_busy.set(false);
            match last_err {
                Some(e) => show_toast(&ctx, "error", &e),
                None => show_toast(&ctx, "info", &format!("已重新排队 {ok} 个平台子任务")),
            }
            refresh_tasks(ctx);
        });
    };

    let on_refresh = move |_| {
        if refresh_busy.get_untracked() {
            return;
        }
        let accounts = ctx.accounts.get_untracked();
        let ids: Vec<String> = group
            .get_untracked()
            .tasks
            .iter()
            .filter(|t| task_can_refresh(t, &accounts))
            .map(|t| t.id.clone())
            .collect();
        if ids.is_empty() {
            return;
        }
        refresh_busy.set(true);
        spawn_local(async move {
            let mut ok = 0usize;
            let mut last_err: Option<String> = None;
            let mut last_label = String::new();
            for id in ids {
                match refresh_task_status(&id).await {
                    Ok(updated) => {
                        ok += 1;
                        if let Some(label) = updated
                            .result
                            .as_ref()
                            .and_then(|r| r.get("publishStatus"))
                            .and_then(|s| s.get("label"))
                            .and_then(|v| v.as_str())
                        {
                            last_label = label.to_string();
                        }
                    }
                    Err(e) => last_err = Some(e),
                }
            }
            refresh_busy.set(false);
            if ok > 0 {
                let suffix = if last_label.is_empty() {
                    String::new()
                } else {
                    format!("（最新：{last_label}）")
                };
                show_toast(&ctx, "success", &format!("已回查 {ok} 个平台状态{suffix}"));
            }
            if let Some(e) = last_err {
                show_toast(&ctx, "error", &e);
            }
            refresh_tasks(ctx);
        });
    };

    view! {
        <div class="task-card task-group-card">
            <div class="task-main">
                <div class="task-line1">
                    <span class="task-title">{move || group_title(&group.get())}</span>
                    <span class=move || group_badge(&group.get()).1>{move || group_badge(&group.get()).0}</span>
                    {move || group.get().tasks.iter().any(|t| t.awaiting_input.is_some()).then(|| view! {
                        <span class="badge badge-warn">"等待验证码"</span>
                    })}
                </div>
                <div class="task-meta">
                    <span>{move || format!("发布任务 {}", group.get().key)}</span>
                    <span>"·"</span>
                    <span>{move || format!("{} 个平台", group.get().tasks.len())}</span>
                    <span>"·"</span>
                    <span>{move || format!("更新于 {}", short_time(&group_updated_at(&group.get())))}</span>
                    {move || {
                        let retries: i64 = group.get().tasks.iter().map(|t| t.retry_count).sum();
                        (retries > 0).then(|| view! {
                            <span class="task-meta-extra">{format!("· 自动重试 {retries} 次")}</span>
                        })
                    }}
                </div>
                <div class="task-platforms">
                    <For
                        each={move || group.get().tasks}
                        key=|t| t.id.clone()
                        children={move |t| view! { <TaskPlatformRow group=group task_id=t.id.clone() /> }}
                    />
                </div>
                <div class="progress thin">
                    <div class="progress-bar" style=move || format!("width:{}%", group_progress(&group.get()))></div>
                </div>
            </div>
            <div class="task-actions">
                {move || {
                    let g = group.get();
                    let key = g.key.clone();
                    let active = g.tasks.iter().any(|t| matches!(t.status.as_str(), "queued" | "running"));
                    let retryable = g.tasks.iter().any(|t| matches!(t.status.as_str(), "failed" | "cancelled"));
                    let accounts = ctx.accounts.get();
                    let candidates = g
                        .tasks
                        .iter()
                        .filter(|t| {
                            t.status == "success"
                                && task_is_real(t)
                                && matches!(t.platform.as_str(), "douyin" | "kuaishou" | "tencent")
                        })
                        .count();
                    let refresh_ready = g.tasks.iter().filter(|t| task_can_refresh(t, &accounts)).count();
                    let refresh_title = if refresh_ready > 0 {
                        "立即回查各平台审核状态"
                    } else if candidates > 0 {
                        "账号登录态失效，请到账号矩阵重新扫码登录后再回查"
                    } else {
                        "暂无可回查的平台（仅真实模式且已提交成功的抖音 / 快手 / 视频号）"
                    };
                    view! {
                        <button
                            class="btn btn-ghost btn-sm"
                            on:click=move |_| detail_group.set(Some(key.clone()))
                        >"详情"</button>
                        {retryable.then(|| view! {
                            <button
                                class="btn btn-ghost btn-sm"
                                disabled=move || retry_busy.get()
                                title="重新排队该发布任务下全部失败 / 已取消的平台子任务"
                                on:click=on_retry.clone()
                            >
                                {move || if retry_busy.get() { "重试中…" } else { "重试" }}
                            </button>
                        })}
                        {active.then(|| view! {
                            <button
                                class="btn btn-ghost btn-sm"
                                disabled=move || cancel_busy.get()
                                title="取消该发布任务下全部排队 / 运行中的平台子任务"
                                on:click=on_cancel.clone()
                            >
                                {move || if cancel_busy.get() { "取消中…" } else { "取消" }}
                            </button>
                        })}
                        {(candidates > 0).then(|| view! {
                            <button
                                class="btn btn-ghost btn-sm"
                                disabled=move || refresh_busy.get() || refresh_ready == 0
                                title=refresh_title
                                on:click=on_refresh.clone()
                            >
                                {move || if refresh_busy.get() { "回查中…" } else if refresh_ready > 0 { "回查状态" } else { "无法回查" }}
                            </button>
                        })}
                    }
                }}
            </div>
        </div>
    }
}

/// 发布任务下的单个平台子任务行（响应式读取所属发布任务的最新子任务数据）。
#[component]
fn TaskPlatformRow(group: RwSignal<TaskGroup>, task_id: String) -> impl IntoView {
    let task = Memo::new(move |_| {
        group
            .get()
            .tasks
            .into_iter()
            .find(|t| t.id == task_id)
    });

    view! {
        {move || {
            let Some(t) = task.get() else {
                return None;
            };
            let (badge_label, badge_cls) = task_publish_badge(&t);
            let row_cls = match t.status.as_str() {
                "queued" | "running" => "task-platform-row active",
                "failed" | "cancelled" => "task-platform-row failed",
                _ if task_is_failed(&t) => "task-platform-row failed",
                _ => "task-platform-row",
            };
            let active = matches!(t.status.as_str(), "queued" | "running");
            let result = t.result.as_ref();
            let log_file = result
                .and_then(|r| r.get("logFile"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let code = result
                .and_then(|r| r.get("errorCode"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let artifacts = result
                .and_then(|r| r.get("failureArtifacts"))
                .and_then(Value::as_array)
                .map(|a| a.len())
                .unwrap_or(0);
            let hint = error_code_hint(&code).to_string();
            let show_diag = !log_file.is_empty() || !hint.is_empty() || artifacts > 0;
            let updated_text = format!("更新于 {}", short_time(&t.updated_at));
            Some(view! {
                <div class=row_cls>
                    <span class="tp-ico" style=format!("background:{}", platform_color(&t.platform))>
                        <PlatformLogo platform=t.platform.clone()/>
                    </span>
                    <div class="tp-main">
                        <div class="tp-head">
                            <span class="tp-name">{platform_label(&t.platform)}</span>
                            <span class="tp-account">{t.account_name.clone()}</span>
                            <span class=badge_cls>{badge_label}</span>
                            {t.awaiting_input.is_some().then(|| view! {
                                <span class="badge badge-warn">"等待验证码"</span>
                            })}
                            <span class="tp-time">{updated_text}</span>
                        </div>
                        <div class="tp-msg">{t.message.clone()}</div>
                        {show_diag.then(|| view! {
                            <div class="task-diagnostic">
                                {(!hint.is_empty()).then(|| view! { <span class="task-error-hint">{hint.clone()}</span> })}
                                {(!code.is_empty()).then(|| view! { <span class="task-error-code">{format!("错误码 {code}")}</span> })}
                                {(artifacts > 0).then(|| view! { <span>{format!("失败现场 {artifacts} 个文件")}</span> })}
                                {(!log_file.is_empty()).then(|| view! {
                                    <span class="task-log-path" title=log_file.clone()>{format!("日志：{log_file}")}</span>
                                })}
                            </div>
                        })}
                        <TaskPublishStatusBox task=t.clone()/>
                        {active.then(|| view! {
                            <div class="progress thin tp-progress">
                                <div class="progress-bar" style=format!("width:{}%", t.progress.clamp(0, 100))></div>
                            </div>
                        })}
                    </div>
                </div>
            })
        }}
    }
}

/// 平台子任务的审核状态块（平台状态 / 最近检查 / 平台原文 / 自动回查提示 / 状态变更记录）。
#[component]
fn TaskPublishStatusBox(task: Task) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        {move || -> Option<AnyView> {
            let t = task.clone();
            let status = task_publish_status(&t).cloned()?;
            let state = status
                .get("state")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_string();
            let label = status
                .get("label")
                .and_then(Value::as_str)
                .unwrap_or(state.as_str())
                .to_string();
            let checked = status
                .get("checkedAt")
                .and_then(Value::as_str)
                .map(short_minute)
                .unwrap_or_default();
            let raw = status
                .get("raw")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str())
                        .collect::<Vec<_>>()
                        .join(" / ")
                })
                .unwrap_or_default();
            let checks = status.get("checks").and_then(Value::as_u64).unwrap_or(1);
            let history: Vec<(String, String, String)> = status
                .get("history")
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let st = e.get("state")?.as_str()?.to_string();
                            let lb = e
                                .get("label")
                                .and_then(Value::as_str)
                                .unwrap_or(st.as_str())
                                .to_string();
                            let tm = e
                                .get("checkedAt")
                                .and_then(Value::as_str)
                                .map(short_minute)
                                .unwrap_or_default();
                            Some((tm, lb, st))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let is_real = task_is_real(&t);
            let account_invalid = ctx
                .accounts
                .get()
                .iter()
                .any(|a| a.id == t.account_id && a.status == "invalid");
            let can_auto_platform =
                is_real && matches!(t.platform.as_str(), "douyin" | "kuaishou" | "tencent");
            let auto_hint = if t.platform == "weibo" {
                "微博暂不支持自动回查，请到微博后台查看".to_string()
            } else if !is_real {
                String::new()
            } else if account_invalid {
                "账号登录态已失效，请到账号矩阵重新扫码登录后再回查".to_string()
            } else {
                match state.as_str() {
                    "published" => "平台已审核通过并发布".to_string(),
                    "failed" => "平台审核未通过，请到平台后台查看原因".to_string(),
                    "draft" => "草稿已保存，尚未提交发布".to_string(),
                    _ if can_auto_platform && checks > 14 => {
                        "自动回查已暂停，可手动点击「回查状态」".to_string()
                    }
                    _ if can_auto_platform => {
                        format!("后台将自动回查审核状态（第 {} 次检查）", checks)
                    }
                    _ => String::new(),
                }
            };
            let value_cls = match state.as_str() {
                "published" => "task-status-value ok",
                "failed" => "task-status-value err",
                "reviewing" | "submitted" => "task-status-value wait",
                _ => "task-status-value",
            };
            let history_count = history.len().saturating_sub(1);
            Some(
                view! {
                    <div class="task-status-box">
                        <div class="task-status-main">
                            <span class="task-status-label">"平台状态"</span>
                            <span class=value_cls>{label}</span>
                            <span class="task-status-time">
                                {if checked.is_empty() { "尚未回查".to_string() } else { format!("最近检查 {checked}") }}
                            </span>
                        </div>
                        {(!raw.is_empty() || !auto_hint.is_empty()).then(|| view! {
                            <div class="task-status-sub">
                                {(!raw.is_empty()).then(|| view! { <span>{format!("平台原文：{raw}")}</span> })}
                                {(!auto_hint.is_empty()).then(|| view! { <span>{auto_hint.clone()}</span> })}
                            </div>
                        })}
                        {(history_count > 0).then(|| view! {
                            <details class="status-history">
                                <summary>{format!("状态变更记录（{} 次）", history_count)}</summary>
                                <div class="status-history-list">
                                    <For
                                        each=move || history.clone()
                                        key=|(time, label, state)| format!("{time}|{label}|{state}")
                                        children={|(time, label, state)| {
                                            let cls = match state.as_str() {
                                                "published" => "status-history-item ok",
                                                "failed" => "status-history-item err",
                                                _ => "status-history-item",
                                            };
                                            view! {
                                                <div class=cls>
                                                    <span>{time}</span>
                                                    <span>{label}</span>
                                                </div>
                                            }
                                        }}
                                    />
                                </div>
                            </details>
                        })}
                    </div>
                }.into_any(),
            )
        }}
    }
}

/// 发布任务详情抽屉：顶部按平台切换子任务，下方展示该平台的审核状态、日志与参数。
#[component]
fn TaskDetailDrawer(detail_group: RwSignal<Option<String>>) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let active_task = RwSignal::new(Option::<String>::None);
    let log_text = RwSignal::new(String::new());
    let log_loading = RwSignal::new(false);
    let log_task_id = RwSignal::new(String::new());

    // 打开或切换发布任务时回到第一个平台子任务
    Effect::new(move |_| {
        let _ = detail_group.get();
        active_task.set(None);
    });

    // 当前激活的平台子任务变化时读取其日志尾部
    Effect::new(move |_| {
        let Some(key) = detail_group.get() else {
            return;
        };
        let group = group_tasks(ctx.tasks.get())
            .into_iter()
            .find(|g| g.key == key)
            .or_else(|| group_tasks(ctx.history.get()).into_iter().find(|g| g.key == key));
        let Some(g) = group else {
            return;
        };
        let chosen = active_task
            .get()
            .filter(|id| g.tasks.iter().any(|t| &t.id == id))
            .or_else(|| g.tasks.first().map(|t| t.id.clone()));
        let Some(chosen) = chosen else {
            return;
        };
        if log_task_id.get_untracked() == chosen {
            return;
        }
        log_task_id.set(chosen.clone());
        log_text.set("正在读取日志…".into());
        log_loading.set(true);
        spawn_local(async move {
            let text = match fetch_task_log_tail(&chosen, Some(200)).await {
                Ok(t) => t,
                Err(e) => format!("读取日志失败：{e}"),
            };
            if log_task_id.get_untracked() == chosen {
                log_text.set(text);
                log_loading.set(false);
            }
        });
    });

    view! {
        {move || {
            let Some(key) = detail_group.get() else {
                return None;
            };
            let group = group_tasks(ctx.tasks.get())
                .into_iter()
                .find(|g| g.key == key)
                .or_else(|| group_tasks(ctx.history.get()).into_iter().find(|g| g.key == key));
            let Some(g) = group else {
                return Some(view! {
                    <div class="drawer-layer">
                        <div class="drawer-mask" on:click=move |_| detail_group.set(None)></div>
                        <aside class="task-drawer">
                            <div class="drawer-head">
                                <div class="drawer-title">"发布任务不存在"</div>
                                <button class="btn btn-ghost btn-sm" on:click=move |_| detail_group.set(None)>"关闭"</button>
                            </div>
                        </aside>
                    </div>
                }.into_any());
            };
            let chosen_id = active_task
                .get()
                .filter(|id| g.tasks.iter().any(|t| &t.id == id))
                .or_else(|| g.tasks.first().map(|t| t.id.clone()))
                .unwrap_or_default();
            let Some(t) = g.tasks.iter().find(|t| t.id == chosen_id) else {
                return None;
            };
            let status = task_publish_status(t).cloned();
            let state = task_effective_state(t);
            let (badge_label, badge_cls) = task_publish_badge(t);
            let status_label = status
                .as_ref()
                .and_then(|s| s.get("label"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let checked = status
                .as_ref()
                .and_then(|s| s.get("checkedAt"))
                .and_then(Value::as_str)
                .map(short_time)
                .unwrap_or_else(|| "尚未回查".to_string());
            let checks = status
                .as_ref()
                .and_then(|s| s.get("checks"))
                .and_then(Value::as_u64)
                .unwrap_or(1);
            let raw = status
                .as_ref()
                .and_then(|s| s.get("raw"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>().join(" / "))
                .unwrap_or_default();
            let history: Vec<(String, String, String)> = status
                .as_ref()
                .and_then(|s| s.get("history"))
                .and_then(Value::as_array)
                .map(|arr| {
                    arr.iter()
                        .filter_map(|e| {
                            let st = e.get("state")?.as_str()?.to_string();
                            let lb = e
                                .get("label")
                                .and_then(Value::as_str)
                                .unwrap_or(st.as_str())
                                .to_string();
                            let tm = e
                                .get("checkedAt")
                                .and_then(Value::as_str)
                                .map(short_time)
                                .unwrap_or_default();
                            Some((tm, lb, st))
                        })
                        .collect()
                })
                .unwrap_or_default();
            let log_file = t
                .result
                .as_ref()
                .and_then(|r| r.get("logFile"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let error_code = t
                .result
                .as_ref()
                .and_then(|r| r.get("errorCode"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let error_hint = error_code_hint(&error_code).to_string();
            let artifacts: Vec<String> = t
                .result
                .as_ref()
                .and_then(|r| r.get("failureArtifacts"))
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let payload_pretty = t
                .payload
                .as_ref()
                .filter(|v| !v.is_null())
                .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                .unwrap_or_default();
            let result_pretty = t
                .result
                .as_ref()
                .filter(|v| !v.is_null())
                .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
                .unwrap_or_default();
            let (group_badge_label, group_badge_cls) = group_badge(&g);
            let total = g.tasks.len();
            let title = group_title(&g);
            let group_updated = short_time(&group_updated_at(&g));
            let group_key_label = g.key.clone();
            let group_progress_pct = group_progress(&g);
            let any_awaiting = g.tasks.iter().any(|t| t.awaiting_input.is_some());
            let manual_log_id = t.id.clone();
            let tabs = g
                .tasks
                .iter()
                .map(|tab_task| {
                    let tid = tab_task.id.clone();
                    let tid_click = tab_task.id.clone();
                    let is_active = tid == chosen_id;
                    let (tab_badge_label, tab_badge_cls) = task_publish_badge(tab_task);
                    let icon_color = platform_color(&tab_task.platform);
                    view! {
                        <button
                            type="button"
                            class="drawer-platform-tab"
                            class:active=is_active
                            on:click=move |_| {
                                log_text.set("正在读取日志…".into());
                                active_task.set(Some(tid_click.clone()));
                            }
                        >
                            <span class="dp-ico" style=format!("background:{}", icon_color)>
                                <PlatformLogo platform=tab_task.platform.clone()/>
                            </span>
                            <span class="dp-text">
                                <b>{platform_label(&tab_task.platform)}</b>
                                <small>{tab_task.account_name.clone()}</small>
                            </span>
                            <span class=tab_badge_cls>{tab_badge_label}</span>
                        </button>
                    }
                })
                .collect_view();
            Some(view! {
                <div class="drawer-layer">
                    <div class="drawer-mask" on:click=move |_| detail_group.set(None)></div>
                    <aside class="task-drawer" role="dialog" aria-modal="true" aria-label="发布任务详情">
                        <div class="drawer-head">
                            <div class="drawer-head-main">
                                <span class="drawer-group-mark"><Icon name="send"/></span>
                                <div>
                                    <div class="drawer-title">{title}</div>
                                    <div class="drawer-sub">
                                        {format!("{} 个平台 · 发布任务 {} · 更新于 {}", total, group_key_label, group_updated)}
                                    </div>
                                </div>
                            </div>
                            <button class="btn btn-ghost btn-sm" on:click=move |_| detail_group.set(None)>"关闭"</button>
                        </div>
                        <div class="drawer-body">
                            <div class="drawer-badges">
                                <span class=group_badge_cls>{group_badge_label}</span>
                                {any_awaiting.then(|| view! { <span class="badge badge-warn">"等待验证码"</span> })}
                                <span class="badge badge-unknown">{format!("总进度 {}%", group_progress_pct)}</span>
                            </div>
                            <div class="progress thin">
                                <div class="progress-bar" style=format!("width:{}%", group_progress_pct)></div>
                            </div>
                            <div class="drawer-platform-tabs" role="tablist" aria-label="平台子任务">
                                {tabs}
                            </div>
                            <div class="drawer-platform-head">
                                <span class="tp-ico" style=format!("background:{}", platform_color(&t.platform))>
                                    <PlatformLogo platform=t.platform.clone()/>
                                </span>
                                <div class="drawer-platform-title">
                                    <b>{format!("{} · {}", platform_label(&t.platform), t.account_name)}</b>
                                    <small>{format!("任务 {} · 更新于 {}", t.id, short_time(&t.updated_at))}</small>
                                </div>
                            </div>
                            <div class="drawer-badges">
                                <span class=badge_cls>{badge_label}</span>
                                {(!t.awaiting_input.as_deref().unwrap_or("").is_empty()).then(|| view! { <span class="badge badge-warn">"等待验证码"</span> })}
                                <span class="badge badge-unknown">{format!("状态 {}", t.status)}</span>
                                <span class="badge badge-unknown">{format!("进度 {}%", t.progress.clamp(0, 100))}</span>
                                {(t.retry_count > 0).then(|| view! { <span class="badge badge-warn">{format!("自动重试 {} 次", t.retry_count)}</span> })}
                            </div>
                            <div class="task-msg">{t.message.clone()}</div>
                            <div class="progress thin">
                                <div class="progress-bar" style=format!("width:{}%", t.progress.clamp(0, 100))></div>
                            </div>
                            <div class="drawer-kv-grid">
                                <div class="drawer-kv"><span>"创建时间"</span><code>{short_time(&t.created_at)}</code></div>
                                <div class="drawer-kv"><span>"更新时间"</span><code>{short_time(&t.updated_at)}</code></div>
                                <div class="drawer-kv"><span>"账号 ID"</span><code>{t.account_id.clone()}</code></div>
                                <div class="drawer-kv"><span>"任务 ID"</span><code>{t.id.clone()}</code></div>
                                <div class="drawer-kv"><span>"心跳时间"</span><code>{t.heartbeat_at.as_deref().map(short_time).unwrap_or_else(|| "—".into())}</code></div>
                                <div class="drawer-kv"><span>"下次自动回查"</span><code>{t.status_next_check_at.as_deref().map(short_time).unwrap_or_else(|| "—".into())}</code></div>
                            </div>
                            {status.map(|_| {
                                let history_count = history.len().saturating_sub(1);
                                Some(view! {
                                    <section class="drawer-section">
                                        <div class="drawer-section-title">"平台审核状态"</div>
                                        <div class="drawer-kv-grid">
                                            <div class="drawer-kv"><span>"状态"</span><code>{if status_label.is_empty() { state.clone() } else { status_label.clone() }}</code></div>
                                            <div class="drawer-kv"><span>"最近检查"</span><code>{checked.clone()}</code></div>
                                            <div class="drawer-kv"><span>"检查次数"</span><code>{format!("{} / 14", checks)}</code></div>
                                            <div class="drawer-kv"><span>"失败回查次数"</span><code>{t.status_fail_count.to_string()}</code></div>
                                        </div>
                                        {(!raw.is_empty()).then(|| view! { <div class="drawer-note">{format!("平台原文：{raw}")}</div> })}
                                        {(history_count > 0).then(|| view! {
                                            <div class="status-history-list">
                                                <For
                                                    each=move || history.clone()
                                                    key=|(time, label, state)| format!("{time}|{label}|{state}")
                                                    children={|(time, label, state)| {
                                                        let cls = match state.as_str() {
                                                            "published" => "status-history-item ok",
                                                            "failed" => "status-history-item err",
                                                            _ => "status-history-item",
                                                        };
                                                        view! { <div class=cls><span>{time}</span><span>{label}</span></div> }
                                                    }}
                                                />
                                            </div>
                                        })}
                                    </section>
                                })
                            }).flatten()}
                            {(!error_hint.is_empty() || !error_code.is_empty()).then(|| view! {
                                <section class="drawer-section">
                                    <div class="drawer-section-title">"错误诊断"</div>
                                    <div class="task-diagnostic">
                                        {(!error_hint.is_empty()).then(|| view! { <span class="task-error-hint">{error_hint.clone()}</span> })}
                                        {(!error_code.is_empty()).then(|| view! { <span class="task-error-code">{format!("错误码 {error_code}")}</span> })}
                                    </div>
                                </section>
                            })}
                            {(!artifacts.is_empty()).then(|| view! {
                                <section class="drawer-section">
                                    <div class="drawer-section-title">{format!("失败现场（{} 个文件）", artifacts.len())}</div>
                                    <div class="drawer-actions">
                                        <button class="btn btn-ghost btn-sm" on:click=move |_| {
                                            spawn_local(async move { let _ = open_data_subdir("failures").await; });
                                        }>"打开失败现场目录"</button>
                                    </div>
                                    <pre class="drawer-pre">{artifacts.join("\n")}</pre>
                                </section>
                            })}
                            <section class="drawer-section">
                                <div class="drawer-section-title">"发布日志"</div>
                                <div class="drawer-actions">
                                    <button
                                        class="btn btn-ghost btn-sm"
                                        disabled=move || log_loading.get()
                                        on:click=move |_| {
                                            let id = manual_log_id.clone();
                                            log_task_id.set(id.clone());
                                            log_text.set("正在读取日志…".into());
                                            log_loading.set(true);
                                            spawn_local(async move {
                                                let text = match fetch_task_log_tail(&id, Some(200)).await {
                                                    Ok(t) => t,
                                                    Err(e) => format!("读取日志失败：{e}"),
                                                };
                                                if log_task_id.get_untracked() == id {
                                                    log_text.set(text);
                                                    log_loading.set(false);
                                                }
                                            });
                                        }
                                    >
                                        {move || if log_loading.get() { "读取中…" } else { "刷新日志" }}
                                    </button>
                                    <button class="btn btn-ghost btn-sm" on:click=move |_| {
                                        spawn_local(async move { let _ = open_data_subdir("logs").await; });
                                    }>"打开日志目录"</button>
                                    {(!log_file.is_empty()).then(|| view! {
                                        <span class="task-log-path" title=log_file.clone()>{format!("日志：{log_file}")}</span>
                                    })}
                                </div>
                                <pre class="drawer-pre log-viewer">{move || log_text.get()}</pre>
                            </section>
                            {(!payload_pretty.is_empty()).then(|| view! {
                                <section class="drawer-section">
                                    <div class="drawer-section-title">"发布参数"</div>
                                    <pre class="drawer-pre">{payload_pretty.clone()}</pre>
                                </section>
                            })}
                            {(!result_pretty.is_empty()).then(|| view! {
                                <section class="drawer-section">
                                    <div class="drawer-section-title">"结果数据"</div>
                                    <pre class="drawer-pre">{result_pretty.clone()}</pre>
                                </section>
                            })}
                        </div>
                    </aside>
                </div>
            }.into_any())
        }}
    }
}

// ---------------------------------------------------------------------------
// 设置
// ---------------------------------------------------------------------------
#[component]
fn SettingsView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let ping_result = RwSignal::new(Option::<Result<Value, String>>::None);
    let ping_running = RwSignal::new(false);

    let save_now = move || {
        let s = ctx.settings.get_untracked();
        spawn_local(async move {
            match update_settings(&s).await {
                Ok(updated) => {
                    ctx.settings.set(updated);
                }
                Err(e) => {
                    show_toast(&ctx, "error", &format!("保存设置失败：{e}"));
                    if let Ok(original) = fetch_settings().await {
                        ctx.settings.set(original);
                    }
                }
            }
        });
    };
    let toggle_fake = move |ev| {
        let v = event_target_checked(&ev);
        ctx.settings.update(|s| s.fake_mode = v);
        save_now();
    };
    let toggle_headless = move |ev| {
        let v = event_target_checked(&ev);
        ctx.settings.update(|s| s.headless = v);
        save_now();
    };
    let on_history_input = move |ev| {
        let text = event_target_value(&ev);
        if let Ok(n) = text.trim().parse::<i64>() {
            ctx.settings.update(|s| s.max_history = n.clamp(10, 500));
        }
    };
    let on_history_change = move |_| {
        let current = ctx.settings.get_untracked().max_history.clamp(10, 500);
        ctx.settings.update(|s| s.max_history = current);
        save_now();
    };
    let run_ping = move |_| {
        if ping_running.get_untracked() {
            return;
        }
        ping_running.set(true);
        ping_result.set(None);
        spawn_local(async move {
            let res = worker_ping().await;
            ping_result.set(Some(res));
            ping_running.set(false);
        });
    };

    let maintenance_msg = RwSignal::new(String::new());
    let cache_msg = RwSignal::new(String::new());
    let backups = RwSignal::new(Vec::<BackupInfo>::new());
    let selected_backup = RwSignal::new(String::new());
    let restore_confirm = RwSignal::new(false);
    let restoring = RwSignal::new(false);
    let restore_msg = RwSignal::new(String::new());
    let load_backups = move || {
        spawn_local(async move {
            if let Ok(list) = fetch_backups().await {
                let current = selected_backup.get_untracked();
                if current.is_empty() || !list.iter().any(|b| b.path == current) {
                    selected_backup.set(list.first().map(|b| b.path.clone()).unwrap_or_default());
                }
                backups.set(list);
            }
        });
    };
    load_backups();
    let esc_handle = window_event_listener(leptos::ev::keydown, move |ev| {
        if ev.key() == "Escape" && restore_confirm.get_untracked() && !restoring.get_untracked() {
            ev.prevent_default();
            restore_confirm.set(false);
        }
    });
    on_cleanup(move || esc_handle.remove());
    let open_dir = move |kind: &'static str| {
        spawn_local(async move {
            match open_data_subdir(kind).await {
                Ok(path) => show_toast(&ctx, "info", &format!("已打开 {path}")),
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let do_backup = move |_| {
        spawn_local(async move {
            match backup_database().await {
                Ok(path) => {
                    maintenance_msg.set(format!("最近备份：{path}"));
                    show_toast(&ctx, "success", "数据库一致性备份完成");
                    load_backups();
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let do_restore = move |_| {
        if restoring.get_untracked() {
            return;
        }
        let path = selected_backup.get_untracked();
        if path.is_empty() {
            show_toast(&ctx, "error", "请先选择要恢复的备份文件");
            return;
        }
        restoring.set(true);
        spawn_local(async move {
            match restore_database(&path).await {
                Ok(_) => {
                    restoring.set(false);
                    restore_confirm.set(false);
                    restore_msg.set("已从备份恢复并重新加载数据（恢复前的数据已保存为 pre_restore 备份）".to_string());
                    show_toast(&ctx, "success", "备份恢复成功，数据已重新加载");
                    if let Ok(s) = fetch_settings().await {
                        ctx.settings.set(s);
                    }
                    if let Ok(list) = fetch_preset_overrides().await {
                        ctx.preset_overrides.set(list);
                    }
                    if let Ok(list) = fetch_accounts().await {
                        ctx.accounts.set(list);
                    }
                    if let Ok(list) = fetch_tasks(100).await {
                        ctx.tasks.set(list);
                    }
                    if let Ok(list) = fetch_history(100).await {
                        ctx.history.set(list);
                    }
                    if let Ok(info) = fetch_app_info().await {
                        ctx.info.set(Some(info));
                    }
                    load_backups();
                }
                Err(e) => {
                    restoring.set(false);
                    show_toast(&ctx, "error", &e);
                }
            }
        });
    };
    let do_cleanup = move |_| {
        spawn_local(async move {
            match cleanup_rebuildable_cache().await {
                Ok(n) => {
                    cache_msg.set(format!("已清理 {n} 项可重建缓存（封面帧 / 失败现场）"));
                    show_toast(&ctx, "success", &format!("已清理 {n} 项可重建缓存"));
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };

    let mcp_snippet = move || {
        let cmd = info_field(ctx, &["mcp", "command"]);
        format!(
            "{{\n  \"mcpServers\": {{\n    \"video-publisher\": {{\n      \"command\": \"{}\",\n      \"args\": [\"--mcp\"]\n    }}\n  }}\n}}",
            cmd
        )
    };

    view! {
        <div class="page settings-page">
            <div class="toolbar">
                <div class="toolbar-info">
                    <span class="toolbar-pill">
                        <Icon name="shield"/>
                        <span>"本地优先 · 数据不出机"</span>
                    </span>
                    <span class="toolbar-note">"配置演练 / 真实运行模式、检查 Worker 环境，并复制 MCP 客户端接入配置。"</span>
                </div>
            </div>

            <div class="settings-grid">
                <section class="card theme-card">
                    <div class="theme-row">
                        <div class="theme-copy">
                            <div class="card-title">"界面主题"</div>
                            <p class="setting-desc">"深色为夜间导播台，浅色为日间演播室；切换立即生效并保存在本机，下次启动沿用。"</p>
                        </div>
                        <div class="theme-switch" role="group" aria-label="界面主题">
                            <button
                                type="button"
                                class:active=move || ctx.theme.get() == "dark"
                                aria-pressed=move || if ctx.theme.get() == "dark" { "true" } else { "false" }
                                on:click=move |_| ctx.theme.set("dark".to_string())
                            >
                                <Icon name="moon"/><span>"深色"</span>
                            </button>
                            <button
                                type="button"
                                class:active=move || ctx.theme.get() == "light"
                                aria-pressed=move || if ctx.theme.get() == "light" { "true" } else { "false" }
                                on:click=move |_| ctx.theme.set("light".to_string())
                            >
                                <Icon name="sun"/><span>"浅色"</span>
                            </button>
                            <button
                                type="button"
                                class:active=move || ctx.theme.get() == "auto"
                                aria-pressed=move || if ctx.theme.get() == "auto" { "true" } else { "false" }
                                on:click=move |_| ctx.theme.set("auto".to_string())
                            >
                                <Icon name="auto"/><span>"跟随系统"</span>
                            </button>
                        </div>
                    </div>
                </section>

                <section class="card">
                    <div class="card-title">"运行模式"</div>
                    <label class="setting-row">
                        <div>
                            <div class="setting-name">"演练模式（不访问真实平台）"</div>
                            <div class="setting-desc">"开启后，发布与登录态检测由 worker 本地模拟；账号矩阵右侧的内嵌浏览器仍加载平台真实页面，供扫码登录与查看、管理作品。"</div>
                        </div>
                        <input class="switch" type="checkbox" prop:checked=move || ctx.settings.get().fake_mode on:change=toggle_fake />
                    </label>
                    <label class="setting-row">
                        <div>
                            <div class="setting-name">"无头浏览器（Headless）"</div>
                            <div class="setting-desc">"真实模式下发布、检测与作品管理任务使用无头 Chromium；登录与平台页面始终显示在账号矩阵右侧的自定义内嵌浏览器中，不弹出外部窗口。"</div>
                        </div>
                        <input class="switch" type="checkbox" prop:checked=move || ctx.settings.get().headless on:change=toggle_headless />
                    </label>
                    <div class="setting-row">
                        <div>
                            <div class="setting-name">"历史保留条数"</div>
                            <div class="setting-desc">"界面查询上限，并在启动/保存设置时自动清理超出该数量的已完成任务（10–500）。"</div>
                        </div>
                        <input class="input input-sm" type="number" min="10" max="500" prop:value=move || ctx.settings.get().max_history.to_string() on:input=on_history_input on:change=on_history_change />
                    </div>
                    <div class="setting-actions">
                        <span class="setting-autosave">
                            <Icon name="shield"/>
                            "更改即时生效并自动保存"
                        </span>
                    </div>
                </section>

                <section class="card">
                    <div class="card-title">"Worker 自检"</div>
                    <p class="setting-desc">"检查 Python worker、patchright 与 social-auto-upload 主线是否就绪（按当前演练/真实模式）。"</p>
                    <button class="btn btn-ghost" disabled=move || ping_running.get() on:click=run_ping>
                        {move || if ping_running.get() { "自检中…" } else { "运行 worker 自检" }}
                    </button>
                    {move || {
                        ping_result.get().map(|res| view! {
                            <pre class="code-block">{
                                match res {
                                    Ok(v) => serde_json::to_string_pretty(&v).unwrap_or_default(),
                                    Err(e) => format!("自检失败：{e}"),
                                }
                            }</pre>
                        })
                    }}
                </section>

                <section class="card">
                    <div class="card-title">"数据与维护"</div>
                    <p class="setting-desc">"发布日志与失败现场自动保留最近 200 份；日志目录为 0600 文件，不含 Cookie 明文。清理仅移除可重建的封面帧缓存与失败现场，不影响账号、Cookie、浏览器档案与数据库。"</p>
                    <div class="maintenance-actions">
                        <button class="btn btn-ghost btn-sm" on:click=move |_| open_dir("logs")>"打开日志目录"</button>
                        <button class="btn btn-ghost btn-sm" on:click=move |_| open_dir("failures")>"打开失败现场"</button>
                        <button class="btn btn-primary btn-sm" on:click=do_backup>"备份数据库"</button>
                        <button class="btn btn-ghost btn-sm" on:click=move |_| open_dir("backups")>"备份目录"</button>
                        <button class="btn btn-ghost btn-sm" on:click=do_cleanup>"清理可重建缓存"</button>
                    </div>
                    <div class="backup-row">
                        <select
                            class="select filter-select backup-select"
                            prop:value=move || selected_backup.get()
                            disabled=move || restoring.get() || backups.get().is_empty()
                            on:change=move |ev| selected_backup.set(event_target_value(&ev))
                        >
                            <option value="">"暂无备份"</option>
                            <For
                                each=move || backups.get()
                                key=|b| b.path.clone()
                                children={|b| view! {
                                    <option value=b.path.clone()>{format!("{} · {:.1} KB", b.name, b.size_bytes as f64 / 1024.0)}</option>
                                }}
                            />
                        </select>
                        <button
                            class="btn btn-ghost btn-sm"
                            disabled=move || restoring.get() || backups.get().is_empty() || selected_backup.get().is_empty()
                            on:click=move |_| restore_confirm.set(true)
                        >"从备份恢复…"</button>
                    </div>
                    {move || restore_confirm.get().then(|| view! {
                        <div class="restore-confirm">
                            <span>"将覆盖当前数据库为所选备份（恢复前会自动保存 pre_restore 备份；有排队/运行中任务时会被拒绝）。确认恢复？"</span>
                            <div class="restore-confirm-actions">
                                <button class="btn btn-ghost btn-sm" disabled=move || restoring.get() on:click=move |_| restore_confirm.set(false)>"取消"</button>
                                <button class="btn btn-danger btn-sm" disabled=move || restoring.get() on:click=do_restore>
                                    {move || if restoring.get() { "恢复中…" } else { "确认恢复" }}
                                </button>
                            </div>
                        </div>
                    })}
                    {move || {
                        let msg = restore_msg.get();
                        (!msg.is_empty()).then(|| view! { <div class="maintenance-note">{msg}</div> })
                    }}
                    {move || {
                        let msg = maintenance_msg.get();
                        (!msg.is_empty()).then(|| view! { <div class="maintenance-note">{msg}</div> })
                    }}
                    {move || {
                        let msg = cache_msg.get();
                        (!msg.is_empty()).then(|| view! { <div class="maintenance-note">{msg}</div> })
                    }}
                </section>

                <section class="card">
                    <div class="card-title">"本机信息"</div>
                    <div class="kv"><span>"数据目录"</span><code>{move || info_field(ctx, &["dataDir"])}</code></div>
                    <div class="kv"><span>"Python"</span><code>{move || info_field(ctx, &["worker", "python"])}</code></div>
                    <div class="kv"><span>"Worker 脚本"</span><code>{move || info_field(ctx, &["worker", "script"])}</code></div>
                    <div class="kv"><span>"自动化内核"</span><code>{move || info_field(ctx, &["worker", "upstreamDir"])}</code></div>
                    <div class="kv"><span>"上游 Commit"</span><code>{move || info_field(ctx, &["worker", "upstreamCommit"])}</code></div>
                    <div class="kv"><span>"Chromium 目录"</span><code>{move || info_field(ctx, &["worker", "browsersPath"])}</code></div>
                </section>

                <section class="card">
                    <div class="card-title">"MCP 接入（Claude Desktop / Codex / OpenCode）"</div>
                    <p class="setting-desc">"在支持 stdio 的 MCP 客户端配置下面这段即可获得 9 个工具：platform_list、account_list、account_check、video_publish、task_list、task_get、task_refresh_status、task_cancel、publish_history。"</p>
                    <pre class="code-block">{mcp_snippet}</pre>
                    <div class="setting-desc">"提示：登录扫码仍在桌面端「账号矩阵」完成；MCP 负责账号查询、发布任务、平台状态回查与历史跟踪。"</div>
                </section>

                <section class="card">
                    <div class="card-title">"关于"</div>
                    <p class="setting-desc">"融媒发布台 v0.1.1 · Tauri 2 + Leptos 0.8（Rust）+ Python worker（patchright）+ social-auto-upload 主线。"</p>
                    <p class="setting-desc">"数据与 Cookie 仅保存在本机；Cookie 使用 Keychain 主密钥 + AES-256-GCM 加密落盘。内部测试版本，未签名分发。"</p>
                </section>
            </div>
        </div>
    }
}
