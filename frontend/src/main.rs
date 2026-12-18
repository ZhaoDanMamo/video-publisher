mod ipc;

use ipc::*;
use leptos::prelude::*;
use serde_json::{json, Value};
use wasm_bindgen_futures::spawn_local;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Publish,
    Assets,
    Accounts,
    Tasks,
    Settings,
}

#[derive(Clone, Debug, PartialEq)]
struct Toast {
    id: u64,
    kind: String,
    message: String,
}

#[derive(Clone, Copy)]
struct AppCtx {
    platforms: RwSignal<Vec<PlatformInfo>>,
    accounts: RwSignal<Vec<Account>>,
    tasks: RwSignal<Vec<Task>>,
    history: RwSignal<Vec<Task>>,
    settings: RwSignal<Settings>,
    info: RwSignal<Option<Value>>,
    toast: RwSignal<Option<Toast>>,
    login: RwSignal<Option<LoginTicket>>,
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

/// 任务中心显示用状态：成功任务进一步回显平台审核/发布状态。
fn task_publish_badge(task: &Task) -> (&'static str, &'static str) {
    if task.status == "success" {
        let state = task
            .result
            .as_ref()
            .and_then(|r| r.get("publishStatus"))
            .and_then(|s| s.get("state"))
            .and_then(|v| v.as_str())
            .unwrap_or("");
        match state {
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

fn work_status_badge(work: &PlatformWork) -> (String, &'static str) {
    let state = work.status_state.as_deref().unwrap_or("");
    let (default_label, class) = match state {
        "published" => ("已发布", "badge badge-valid"),
        "reviewing" => ("审核中", "badge badge-warn"),
        "submitted" => ("已提交", "badge badge-running"),
        "failed" => ("未通过", "badge badge-invalid"),
        _ => ("状态未知", "badge badge-unknown"),
    };
    let label = work
        .status
        .clone()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| default_label.to_string());
    (label, class)
}

fn login_status_label(status: &str) -> &'static str {
    match status {
        "starting" => "启动中",
        "waiting_scan" => "等待扫码",
        "scanned" => "已扫码，请确认",
        "success" => "登录成功",
        "failed" => "登录失败",
        "cancelled" => "已取消",
        _ => "处理中",
    }
}

fn file_name(path: &str) -> String {
    path.rsplit('/').next().unwrap_or(path).to_string()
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

    fn apply_preset(&self, kind: PresetKind, platforms: &[PlatformInfo]) -> usize {
        let mut applied = 0;
        for p in platforms {
            let Some(decl) = self.for_platform(&p.id) else { continue };
            let action = match kind {
                PresetKind::Original => &p.declaration.presets.original,
                PresetKind::Repost => &p.declaration.presets.repost,
                PresetKind::Ai => &p.declaration.presets.ai,
            };
            decl.apply(action);
            applied += 1;
        }
        applied
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PresetKind {
    Original,
    Repost,
    Ai,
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

fn platform_icon(id: &str) -> &'static str {
    match id {
        "douyin" => "抖",
        "kuaishou" => "快",
        "tencent" => "视",
        "weibo" => "微",
        _ => "•",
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
        _ => view! {
            <svg class="svg-icon" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="1.8" aria-hidden="true">
                <circle cx="12" cy="12" r="8"/>
            </svg>
        }.into_any(),
    }
}

#[component]
fn App() -> impl IntoView {
    let view = RwSignal::new(View::Publish);
    let ctx = AppCtx {
        platforms: RwSignal::new(Vec::new()),
        accounts: RwSignal::new(Vec::new()),
        tasks: RwSignal::new(Vec::new()),
        history: RwSignal::new(Vec::new()),
        settings: RwSignal::new(Settings::default()),
        info: RwSignal::new(None),
        toast: RwSignal::new(None),
        login: RwSignal::new(None),
    };
    provide_context(ctx);

    // 首次加载
    spawn_local(async move {
        if let Ok(list) = fetch_platforms().await {
            ctx.platforms.set(list);
        }
        if let Ok(s) = fetch_settings().await {
            ctx.settings.set(s);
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

    // 任务与账号轮询（本地 SQLite，开销很小）
    spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(600).await;
            if let Ok(list) = fetch_tasks(100).await {
                if ctx.tasks.get_untracked() != list {
                    ctx.tasks.set(list);
                }
            }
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
    });

    // 登录会话快速轮询
    spawn_local(async move {
        loop {
            gloo_timers::future::TimeoutFuture::new(600).await;
            let Some(ticket) = ctx.login.get_untracked() else { continue };
            if matches!(ticket.status.as_str(), "success" | "failed" | "cancelled") {
                continue;
            }
            if let Ok(updated) = login_status(&ticket.login_id).await {
                if updated.status == "success" {
                    ctx.login.set(None);
                    show_toast(
                        &ctx,
                        "success",
                        &format!(
                            "{} 登录成功，账号「{}」已加密保存",
                            platform_label(&updated.platform),
                            updated.account_name
                        ),
                    );
                    if let Ok(list) = fetch_accounts().await {
                        ctx.accounts.set(list);
                    }
                } else if updated != ticket {
                    ctx.login.set(Some(updated));
                }
            }
        }
    });

    let page_title = move || match view.get() {
        View::Publish => "发布中心",
        View::Assets => "作品资产",
        View::Accounts => "账号矩阵",
        View::Tasks => "任务与审核",
        View::Settings => "系统设置",
    };
    let page_sub = move || match view.get() {
        View::Publish => "上传视频、自动抓取封面并一键分发到四个平台",
        View::Assets => "查看已发作品资产并撤销 / 删除作品",
        View::Accounts => "扫码连接平台账号，本地加密保存登录态",
        View::Tasks => "实时查看发布进度与平台审核状态",
        View::Settings => "运行模式、Worker 自检与 MCP 接入",
    };

    view! {
        <div class="app-shell">
            <aside class="sidebar">
                <div class="brand">
                    <div class="brand-logo"><Icon name="spark"/></div>
                    <div class="brand-text">
                        <div class="brand-name">"融媒发布台"</div>
                        <div class="brand-sub">"MediaFlow Studio"</div>
                    </div>
                </div>
                <div class="nav-caption">"工作台"</div>
                <nav class="nav">
                    <button class="nav-item" class:active=move || view.get() == View::Publish on:click=move |_| view.set(View::Publish)>
                        <span class="nav-ico"><Icon name="rocket"/></span>
                        <span class="nav-text">"发布中心"</span>
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Assets on:click=move |_| view.set(View::Assets)>
                        <span class="nav-ico"><Icon name="assets"/></span>
                        <span class="nav-text">"作品资产"</span>
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Accounts on:click=move |_| view.set(View::Accounts)>
                        <span class="nav-ico"><Icon name="users"/></span>
                        <span class="nav-text">"账号矩阵"</span>
                        {move || {
                            let n = ctx.accounts.get().len();
                            (n > 0).then(|| view! { <span class="nav-num">{n}</span> })
                        }}
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Tasks on:click=move |_| view.set(View::Tasks)>
                        <span class="nav-ico"><Icon name="tasks"/></span>
                        <span class="nav-text">"任务与审核"</span>
                        {move || {
                            let n = ctx.tasks.get().iter().filter(|t| matches!(t.status.as_str(), "queued" | "running")).count();
                            (n > 0).then(|| view! { <span class="nav-num accent">{n}</span> })
                        }}
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Settings on:click=move |_| view.set(View::Settings)>
                        <span class="nav-ico"><Icon name="settings"/></span>
                        <span class="nav-text">"系统设置"</span>
                    </button>
                </nav>
                <div class="sidebar-foot">
                    <div class="mode-card" class:fake=move || ctx.settings.get().fake_mode>
                        <div class="mode-card-head">
                            <span class="status-dot" class:fake=move || ctx.settings.get().fake_mode></span>
                            <span>{move || if ctx.settings.get().fake_mode { "演练模式" } else { "真实模式" }}</span>
                        </div>
                        <div class="mode-card-sub">
                            {move || if ctx.settings.get().fake_mode { "本地模拟 · 不访问平台" } else { "Chromium 自动化 · 四平台分发" }}
                        </div>
                    </div>
                    <div class="foot-note">
                        <Icon name="shield"/>
                        <span>"数据仅保存在本机 · Cookie 加密"</span>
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
                        <div class="mode-chip" class:fake=move || ctx.settings.get().fake_mode>
                            <span class="status-dot" class:fake=move || ctx.settings.get().fake_mode></span>
                            <span>{move || if ctx.settings.get().fake_mode { "演练模式" } else { "真实模式" }}</span>
                        </div>
                    </div>
                </header>
                <section class="content">
                    {move || match view.get() {
                        View::Publish => view! { <PublishView /> }.into_any(),
                        View::Assets => view! { <AssetsView /> }.into_any(),
                        View::Accounts => view! { <AccountsView /> }.into_any(),
                        View::Tasks => view! { <TasksView /> }.into_any(),
                        View::Settings => view! { <SettingsView /> }.into_any(),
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
    let last_task = RwSignal::new(String::new());

    let pending = Memo::new(move |_| {
        ctx.tasks
            .get()
            .into_iter()
            .find(|t| t.status == "running" && t.awaiting_input.as_deref() == Some("sms_code"))
    });

    Effect::new(move |_| {
        let current_id = pending.get().map(|t| t.id).unwrap_or_default();
        if current_id != last_task.get_untracked() {
            last_task.set(current_id);
            code.set(String::new());
            err.set(String::new());
            submitting.set(false);
        }
    });

    view! {
        {move || {
            pending.get().map(|task| {
                let id_submit = task.id.clone();
                let on_submit = move |_| {
                    if submitting.get_untracked() {
                        return;
                    }
                    let value = code.get_untracked().trim().to_string();
                    if value.is_empty() {
                        err.set("请输入短信验证码".into());
                        return;
                    }
                    submitting.set(true);
                    err.set(String::new());
                    let task_id = id_submit.clone();
                    spawn_local(async move {
                        match submit_sms_code(&task_id, &value).await {
                            Ok(_) => {
                                submitting.set(false);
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
                };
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
                                    <div class="modal-kicker">"SECURITY CHECK"</div>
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
                                placeholder="请输入短信验证码"
                                prop:value=move || code.get()
                                on:input=move |ev| {
                                    let v: String = event_target_value(&ev)
                                        .chars()
                                        .filter(|c| c.is_ascii_digit())
                                        .take(8)
                                        .collect();
                                    code.set(v);
                                }
                            />
                            {move || {
                                let msg = err.get();
                                (!msg.is_empty()).then(|| view! { <div class="sms-error">{msg}</div> })
                            }}
                            <div class="sms-actions">
                                <button class="btn btn-ghost" on:click=on_cancel>"取消任务"</button>
                                <button class="btn btn-primary" disabled=move || submitting.get() on:click=on_submit>
                                    {move || if submitting.get() { "提交中…" } else { "提交验证" }}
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
    account: RwSignal<String>,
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
    let show_frames = RwSignal::new(false);

    Effect::new(move |_| {
        let list = ctx.accounts.get();
        let current = account.get_untracked();
        let valid = !current.is_empty() && list.iter().any(|a| a.id == current && a.platform == pid);
        if !valid {
            match list.iter().find(|a| a.platform == pid) {
                Some(first) => account.set(first.id.clone()),
                None => account.set(String::new()),
            }
        }
    });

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

    view! {
        <div class="settings-panel">
            <div class="settings-head">
                <div class="settings-platform">
                    <span class="rail-ico" style=format!("background:{}", color)>{platform_icon(pid)}</span>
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
                <div class="settings-label"><span>"发布账号"</span><span class="req">"*"</span></div>
                <select
                    class="select"
                    prop:value=move || account.get()
                    on:change=move |ev| account.set(event_target_value(&ev))
                    disabled=move || ctx.accounts.get().iter().all(|a| a.platform != pid)
                >
                    <option value="">"请选择账号"</option>
                    <For
                        each={move || ctx.accounts.get().into_iter().filter(|a| a.platform == pid).collect::<Vec<_>>()}
                        key=|a| a.id.clone()
                        children={move |a| view! {
                            <option value=a.id.clone()>
                                {format!("{}（{}）", a.account_name, account_status_label(&a.status))}
                            </option>
                        }}
                    />
                </select>
            </div>

            <div class="settings-section">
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
                            on:click=move |_| show_frames.update(|v| *v = !*v)
                        >
                            {move || if show_frames.get() { "收起截取" } else { "视频中截取" }}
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
                        return Some(view! {
                            <div class="rmb-hint">"请先在左侧选择视频，再使用「视频中截取」选择首图。"</div>
                        }.into_any());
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

            <div class="settings-section">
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

            <div class="settings-section">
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
                                <span class="rmb-warn-inline">"（若账号无原创权限会导致发布失败）"</span>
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
                                <div class="decl-label"><span>"转载来源"</span><span class="decl-optional">"选填，建议填写"</span></div>
                                <input
                                    class="input decl-input"
                                    type="text"
                                    placeholder="如：某某媒体 / 原文链接 / 作者名"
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
    let decls = AllDecls::new();
    let extras = AllExtras::new();
    let active_platform = RwSignal::new("douyin".to_string());

    let pick_video = move |_| {
        spawn_local(async move {
            match pick_file("video").await {
                Ok(Some(path)) => {
                    // 先授权 asset 协议，确保 <video> 立即加载成功
                    let _ = allow_asset_file(&path).await;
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
    let add_tags = move |_| {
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

    let apply_original = move |_| {
        let list = ctx.platforms.get_untracked();
        let n = decls.apply_preset(PresetKind::Original, &list);
        if n == 0 {
            show_toast(&ctx, "error", "平台信息尚未加载完成，请稍后再试");
            return;
        }
        show_toast(
            &ctx,
            "success",
            "已套用「原创」：视频号开启原创声明（请在卡片中填写原创类型）；其余平台不添加 AI/转载声明",
        );
    };
    let apply_repost = move |_| {
        let list = ctx.platforms.get_untracked();
        let n = decls.apply_preset(PresetKind::Repost, &list);
        if n == 0 {
            show_toast(&ctx, "error", "平台信息尚未加载完成，请稍后再试");
            return;
        }
        show_toast(
            &ctx,
            "success",
            "已套用「转载」：四平台已切换为转载 / 素材来源于网络，视频号保持非原创（可补充转载来源）",
        );
    };
    let apply_ai = move |_| {
        let list = ctx.platforms.get_untracked();
        let n = decls.apply_preset(PresetKind::Ai, &list);
        if n == 0 {
            show_toast(&ctx, "error", "平台信息尚未加载完成，请稍后再试");
            return;
        }
        show_toast(
            &ctx,
            "success",
            "已套用「AI生成」：四平台已如实标注含 AI 生成内容（视频号不声明原创，微博视频类型保持原创）",
        );
    };

    let selected_count = move || {
        [sel_douyin.get(), sel_kuaishou.get(), sel_tencent.get(), sel_weibo.get()]
            .iter()
            .filter(|b| **b)
            .count()
    };

    let submit = move |_| {
        if submitting.get_untracked() {
            return;
        }
        let video = video_path.get_untracked();
        if video.trim().is_empty() {
            show_toast(&ctx, "error", "请先选择要发布的视频文件");
            return;
        }
        if video_analyzing.get_untracked() {
            show_toast(&ctx, "error", "正在分析视频并自动抓取封面，请稍候…");
            return;
        }
        let title_val = title.get_untracked().trim().to_string();
        if title_val.is_empty() {
            show_toast(&ctx, "error", "请填写视频标题");
            return;
        }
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
                && accs.iter().any(|a| a.id == acc_id && a.platform == pid && a.has_cookie);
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
            });
            match submit_publish(req).await {
                Ok(res) => {
                    show_toast(
                        &ctx,
                        "success",
                        &format!("已提交 {} 个发布任务，可在任务中心查看进度", res.task_ids.len()),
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
            <section class="card preset-card">
                <div class="preset-head">
                    <div>
                        <div class="card-kicker">"SMART PRESETS"</div>
                        <div class="card-title preset-title">"作品类型一键套用"</div>
                        <div class="preset-desc">"按融媒宝习惯批量设置原创 / 转载 / AI 生成，自动同步四平台声明、标注与视频类型；仍可在右侧单平台微调。"</div>
                    </div>
                </div>
                <div class="preset-grid">
                    <button type="button" class="preset-btn preset-original" on:click=apply_original>
                        <span class="preset-ico">"原"</span>
                        <span class="preset-text">
                            <b>"原创"</b>
                            <small>"不添加 AI / 转载声明；视频号自动开启原创声明"</small>
                        </span>
                    </button>
                    <button type="button" class="preset-btn preset-repost" on:click=apply_repost>
                        <span class="preset-ico">"转"</span>
                        <span class="preset-text">
                            <b>"转载"</b>
                            <small>"四平台标记转载或素材来源于网络；视频号保持非原创"</small>
                        </span>
                    </button>
                    <button type="button" class="preset-btn preset-ai" on:click=apply_ai>
                        <span class="preset-ico">"AI"</span>
                        <span class="preset-text">
                            <b>"AI 生成"</b>
                            <small>"四平台如实标注含 AI 生成内容；视频号不声明原创"</small>
                        </span>
                    </button>
                </div>
            </section>
            <div class="publish-grid">
                <div class="col-left">
                    <section class="card">
                        <div class="card-head">
                            <div>
                                <div class="card-title">"视频素材"</div>
                                <div class="card-subtitle">"支持 mp4 / mov，选择后自动预览并抓取封面候选帧"</div>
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
                                        if p.is_empty() { "点击右侧按钮选择本地视频，或拖放文件到窗口".to_string() } else { p }
                                    }}
                                </div>
                            </div>
                            <button class="btn btn-ghost" on:click=pick_video>
                                <Icon name="upload"/>
                                {move || if video_path.get().is_empty() { "选择视频" } else { "更换视频" }}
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
                                                            "已自动抓取 {} 张候选封面，可在右侧「封面 → 视频中截取」更换首图",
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

                    <section class="card">
                        <div class="card-head">
                            <div>
                                <div class="card-title">"视频信息"</div>
                                <div class="card-subtitle">"作为默认标题与简介，各平台可在右侧单独覆盖"</div>
                            </div>
                        </div>
                        <div class="field">
                            <div class="field-label">
                                <span>"视频标题"</span>
                                <span class="field-hint">{move || format!("{}/30", title.get().chars().count())}</span>
                            </div>
                            <input
                                class="input"
                                type="text"
                                placeholder="输入视频默认标题（抖音、微博最多 30 字；各平台可单独覆盖）"
                                prop:value=move || title.get()
                                on:input=move |ev| title.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field">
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
                        <div class="field">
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
                                    placeholder="输入话题后点击添加（空格 / 逗号可一次添加多个，不带 #）"
                                    prop:value=move || tag_input.get()
                                    on:input=move |ev| tag_input.set(event_target_value(&ev))
                                />
                                <button class="btn btn-ghost" on:click=add_tags>"添加"</button>
                            </div>
                            <div class="rmb-hint">"话题标签最多 9 个，会作为平台话题提交；重复标签自动忽略。"</div>
                        </div>
                        <div class="field schedule-field">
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
                        </div>
                    </section>
                </div>

                <div class="col-right">
                    <section class="card sticky-card platform-studio">
                        <div class="studio-head">
                            <div>
                                <div class="card-kicker">"PLATFORM SETTINGS"</div>
                                <div class="studio-title">"发布设置"</div>
                            </div>
                            <div class="studio-sub">"勾选平台，点击图标切换专属设置"</div>
                        </div>
                        <div class="studio-main">
                            <div class="studio-rail">
                                <For
                                    each={move || ctx.platforms.get()}
                                    key=|p| p.id.clone()
                                    children={move |p| {
                                        let pid_active = p.id.clone();
                                        let pid_click = p.id.clone();
                                        let pid_disabled = p.id.clone();
                                        let pid_count = p.id.clone();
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
                                                class:disabled=move || ctx.accounts.get().iter().all(|a| a.platform != pid_disabled)
                                                on:click=move |_| active_platform.set(pid_click.clone())
                                            >
                                                <input
                                                    type="checkbox"
                                                    class="rail-check"
                                                    prop:checked=move || selected.get()
                                                    on:change=move |ev| selected.set(event_target_checked(&ev))
                                                />
                                                <span class="rail-ico" style=format!("background:{}", p.color)>{platform_icon(&pid_value)}</span>
                                                <span class="rail-name">{p.name.clone()}</span>
                                                <span class="rail-count">
                                                    {move || {
                                                        let n = ctx.accounts.get().iter().filter(|a| a.platform == pid_count).count();
                                                        if n == 0 { "未添加".to_string() } else { format!("{} 个", n) }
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
                                    let account = match pid.as_str() {
                                        "douyin" => acc_douyin,
                                        "kuaishou" => acc_kuaishou,
                                        "tencent" => acc_tencent,
                                        _ => acc_weibo,
                                    };
                                    view! {
                                        <PlatformSettings
                                            meta=meta
                                            account=account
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
            <div class="publish-dock">
                <div class="publish-dock-info">
                    {move || {
                        let over = title.get().chars().count() > 30;
                        if over && (sel_weibo.get() || sel_douyin.get()) {
                            view! {
                                <div class="warn-text dock-warn">
                                    "默认标题超过 30 字：可在右侧为抖音/微博填写「平台独立标题」，或缩短默认标题"
                                </div>
                            }.into_any()
                        } else {
                            view! {
                                <div class="dock-status">
                                    <span class="live-dot"></span>
                                    <span>{format!("已选择 {} 个平台 · 任务按顺序在后台执行", selected_count())}</span>
                                </div>
                            }.into_any()
                        }
                    }}
                </div>
                <button class="btn btn-primary btn-lg publish-btn" disabled=move || submitting.get() on:click=submit>
                    <Icon name="send"/>
                    <span>
                        {move || {
                            if submitting.get() {
                                "正在提交…".to_string()
                            } else {
                                format!("一键发布到 {} 个平台", selected_count())
                            }
                        }}
                    </span>
                </button>
            </div>
        </div>
    }
}

// ---------------------------------------------------------------------------
// 作品资产 / 撤销发布
// ---------------------------------------------------------------------------
#[component]
fn AssetsView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let platform = RwSignal::new("douyin".to_string());
    let account = RwSignal::new(String::new());
    let works = RwSignal::new(Vec::<PlatformWork>::new());
    let loaded = RwSignal::new(false);
    let loading = RwSignal::new(false);
    let error = RwSignal::new(String::new());
    let confirm = RwSignal::new(Option::<PlatformWork>::None);
    let deleting = RwSignal::new(false);

    Effect::new(move |_| {
        let pid = platform.get();
        let list = ctx.accounts.get();
        let current = account.get_untracked();
        let valid = !current.is_empty() && list.iter().any(|a| a.id == current && a.platform == pid);
        if !valid {
            match list.iter().find(|a| a.platform == pid) {
                Some(first) => account.set(first.id.clone()),
                None => account.set(String::new()),
            }
        }
    });

    let platform_tabs: Vec<(&'static str, &'static str)> = vec![
        ("douyin", "抖音"),
        ("kuaishou", "快手"),
        ("tencent", "视频号"),
        ("weibo", "微博"),
    ];

    let load_works = move |_| {
        if loading.get_untracked() {
            return;
        }
        let pid = platform.get_untracked();
        if pid == "weibo" {
            works.set(Vec::new());
            loaded.set(false);
            error.set("微博账号资产管理与撤销发布暂未适配，请到微博后台处理。".into());
            return;
        }
        let acc = account.get_untracked();
        if acc.is_empty() {
            show_toast(&ctx, "error", "请先在「账号矩阵」添加并登录对应平台账号");
            return;
        }
        loading.set(true);
        error.set(String::new());
        spawn_local(async move {
            match fetch_works(&pid, &acc).await {
                Ok(list) => {
                    works.set(list);
                    loaded.set(true);
                    loading.set(false);
                }
                Err(e) => {
                    works.set(Vec::new());
                    loaded.set(true);
                    loading.set(false);
                    error.set(e);
                }
            }
        });
    };

    let do_delete = move |_| {
        if deleting.get_untracked() {
            return;
        }
        let Some(work) = confirm.get_untracked() else { return };
        let pid = platform.get_untracked();
        let acc = account.get_untracked();
        deleting.set(true);
        spawn_local(async move {
            match delete_work(&pid, &acc, &work.work_id, &work.title).await {
                Ok(_) => {
                    deleting.set(false);
                    confirm.set(None);
                    show_toast(&ctx, "success", "已撤销并删除作品，正在刷新列表");
                    match fetch_works(&pid, &acc).await {
                        Ok(list) => {
                            works.set(list);
                            loaded.set(true);
                        }
                        Err(e) => error.set(e),
                    }
                }
                Err(e) => {
                    deleting.set(false);
                    confirm.set(None);
                    show_toast(&ctx, "error", &e);
                }
            }
        });
    };

    view! {
        <div class="page assets-page">
            <div class="toolbar">
                <div class="toolbar-info">
                    <span class="toolbar-pill">
                        <span class="live-dot"></span>
                        "账号资产 · 支持撤销发布"
                    </span>
                    <span class="toolbar-note">
                        "复用账号持久化浏览器档案访问平台作品管理页；删除操作不可恢复，请谨慎确认。"
                    </span>
                </div>
            </div>

            <section class="card asset-panel">
                <div class="asset-controls">
                    <div class="asset-platform-tabs">
                        <For
                            each=move || platform_tabs.clone()
                            key=|(id, _)| id.to_string()
                            children={move |(id, label)| {
                                let id_click = id.to_string();
                                let id_active = id.to_string();
                                view! {
                                    <button
                                        type="button"
                                        class="asset-tab"
                                        class:active=move || platform.get() == id_active
                                        on:click=move |_| {
                                            platform.set(id_click.clone());
                                            works.set(Vec::new());
                                            loaded.set(false);
                                            error.set(String::new());
                                        }
                                    >
                                        <span class="asset-tab-ico" style=format!("background:{}", platform_color(id))>
                                            {platform_icon(id)}
                                        </span>
                                        <span>{label}</span>
                                    </button>
                                }
                            }}
                        />
                    </div>
                    <div class="asset-account-row">
                        <select
                            class="select asset-account-select"
                            prop:value=move || account.get()
                            on:change=move |ev| {
                                account.set(event_target_value(&ev));
                                works.set(Vec::new());
                                loaded.set(false);
                                error.set(String::new());
                            }
                            disabled=move || {
                                let pid = platform.get();
                                pid == "weibo"
                                    || ctx.accounts.get().iter().all(|a| a.platform != pid)
                            }
                        >
                            <option value="">"选择已登录账号"</option>
                            <For
                                each={move || {
                                    let pid = platform.get();
                                    ctx.accounts
                                        .get()
                                        .into_iter()
                                        .filter(|a| a.platform == pid)
                                        .collect::<Vec<_>>()
                                }}
                                key=|a| a.id.clone()
                                children={move |a| view! {
                                    <option value=a.id.clone()>
                                        {format!("{}（{}）", a.account_name, account_status_label(&a.status))}
                                    </option>
                                }}
                            />
                        </select>
                        <button
                            class="btn btn-primary btn-sm"
                            disabled=move || {
                                loading.get() || platform.get() == "weibo" || account.get().is_empty()
                            }
                            on:click=load_works
                        >
                            <Icon name="refresh"/>
                            {move || if loading.get() { "读取中…" } else { "读取作品" }}
                        </button>
                    </div>
                </div>
                <div class="asset-hint">
                    "当前支持抖音 / 快手 / 视频号作品列表与删除；删除后会重新拉取列表确认作品已移除。微博暂未适配。"
                </div>
            </section>

            <section class="card asset-list-card">
                {move || {
                    let pid = platform.get();
                    if loading.get() {
                        return Some(view! {
                            <div class="asset-state">
                                <span class="spinner"></span>
                                <div>
                                    <div class="asset-state-title">{format!("正在读取{}账号作品…", platform_label(&pid))}</div>
                                    <div class="asset-state-sub">"将通过账号持久化浏览器档案打开平台作品管理页"</div>
                                </div>
                            </div>
                        }.into_any());
                    }
                    let err = error.get();
                    if !err.is_empty() {
                        return Some(view! {
                            <div class="asset-state error">
                                <div class="asset-state-title">"未能读取或操作作品"</div>
                                <div class="asset-state-sub">{err}</div>
                            </div>
                        }.into_any());
                    }
                    if pid == "weibo" {
                        return Some(view! {
                            <div class="asset-state">
                                <div class="asset-state-title">"微博作品资产管理与撤销暂未适配"</div>
                                <div class="asset-state-sub">"当前版本先支持抖音、快手、视频号；微博请到平台后台处理。"</div>
                            </div>
                        }.into_any());
                    }
                    if !loaded.get() {
                        return Some(view! {
                            <div class="asset-state">
                                <div class="asset-state-title">"选择账号并读取作品"</div>
                                <div class="asset-state-sub">"读取后可在此查看作品状态，并执行撤销 / 删除。"</div>
                            </div>
                        }.into_any());
                    }
                    let list = works.get();
                    if list.is_empty() {
                        return Some(view! {
                            <div class="asset-state">
                                <div class="asset-state-title">"没有读取到视频作品"</div>
                                <div class="asset-state-sub">"账号可能尚未发布视频，或平台列表接口暂未返回数据。"</div>
                            </div>
                        }.into_any());
                    }
                    Some(view! {
                        <div class="work-list">
                            <div class="work-list-head">
                                <span>{format!("共 {} 个作品", list.len())}</span>
                                <span class="toolbar-note">"按平台返回顺序（通常最新在前）"</span>
                            </div>
                            <For
                                each=move || works.get()
                                key=|w| format!("{}|{}", w.work_id, w.title)
                                children={move |w| {
                                    let (status_label, status_cls) = work_status_badge(&w);
                                    let title_text = if w.title.trim().is_empty() {
                                        "（无标题作品）".to_string()
                                    } else {
                                        w.title.clone()
                                    };
                                    let time_text = if w.publish_time.trim().is_empty() {
                                        "发布时间未知".to_string()
                                    } else {
                                        format!("发布于 {}", w.publish_time)
                                    };
                                    let id_text = if w.work_id.trim().is_empty() {
                                        String::new()
                                    } else {
                                        format!("作品 ID {}", w.work_id)
                                    };
                                    let w_click = w.clone();
                                    view! {
                                        <div class="work-row">
                                            <div class="work-main">
                                                <div class="work-title-line">
                                                    <span class="work-title">{title_text}</span>
                                                    <span class=status_cls>{status_label}</span>
                                                </div>
                                                <div class="work-meta">
                                                    <span>{time_text}</span>
                                                    {(!id_text.is_empty()).then(|| view! {
                                                        <span class="work-id">{format!(" · {}", id_text)}</span>
                                                    })}
                                                </div>
                                            </div>
                                            <div class="work-actions">
                                                <button
                                                    class="btn btn-ghost btn-sm danger"
                                                    on:click=move |_| confirm.set(Some(w_click.clone()))
                                                >"撤销并删除"</button>
                                            </div>
                                        </div>
                                    }
                                }}
                            />
                        </div>
                    }.into_any())
                }}
            </section>

            {move || {
                confirm.get().map(|work| {
                    let title = if work.title.trim().is_empty() {
                        "（无标题作品）".to_string()
                    } else {
                        work.title.clone()
                    };
                    view! {
                        <div class="modal-mask">
                            <div class="modal confirm-modal">
                                <div class="modal-kicker">"DANGER ZONE"</div>
                                <div class="modal-title">"撤销并删除作品？"</div>
                                <p class="sms-desc">
                                    "将从平台账号中删除以下作品，操作不可恢复。删除后会自动刷新作品列表确认结果。"
                                </p>
                                <div class="confirm-target">
                                    {format!("{} · {}", platform_label(&platform.get()), title)}
                                </div>
                                <div class="sms-actions">
                                    <button
                                        class="btn btn-ghost"
                                        disabled=move || deleting.get()
                                        on:click=move |_| confirm.set(None)
                                    >"取消"</button>
                                    <button
                                        class="btn btn-danger"
                                        disabled=move || deleting.get()
                                        on:click=do_delete
                                    >
                                        {move || if deleting.get() { "正在删除…" } else { "确认删除" }}
                                    </button>
                                </div>
                            </div>
                        </div>
                    }
                })
            }}
        </div>
    }
}

// ---------------------------------------------------------------------------
// 账号矩阵：左侧平台/账号，右侧内置浏览器视图（二维码 / 账号信息 / 作品资产）
// ---------------------------------------------------------------------------
#[component]
fn AccountWorksPanel(
    platform: String,
    account_id: String,
    reload_tick: RwSignal<u32>,
) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let works = RwSignal::new(Vec::<PlatformWork>::new());
    let loaded = RwSignal::new(false);
    let loading = RwSignal::new(false);
    let error = RwSignal::new(String::new());
    let confirm = RwSignal::new(Option::<PlatformWork>::None);
    let deleting = RwSignal::new(false);

    let effect_platform = platform.clone();
    let effect_account = account_id.clone();
    Effect::new(move |_| {
        reload_tick.get();
        let pid = effect_platform.clone();
        let acc = effect_account.clone();
        if pid == "weibo" {
            works.set(Vec::new());
            loaded.set(true);
            loading.set(false);
            error.set("微博作品资产管理与撤销发布暂未适配，请到微博后台处理。".into());
            return;
        }
        if acc.is_empty() {
            return;
        }
        loading.set(true);
        error.set(String::new());
        spawn_local(async move {
            match fetch_works(&pid, &acc).await {
                Ok(list) => {
                    works.set(list);
                    loaded.set(true);
                    loading.set(false);
                }
                Err(e) => {
                    works.set(Vec::new());
                    loaded.set(true);
                    loading.set(false);
                    error.set(e);
                }
            }
        });
    });

    let delete_platform = platform.clone();
    let delete_account_id = account_id.clone();
    let do_delete = move |_| {
        if deleting.get_untracked() {
            return;
        }
        let Some(work) = confirm.get_untracked() else { return };
        let pid = delete_platform.clone();
        let acc = delete_account_id.clone();
        deleting.set(true);
        spawn_local(async move {
            match delete_work(&pid, &acc, &work.work_id, &work.title).await {
                Ok(_) => {
                    deleting.set(false);
                    confirm.set(None);
                    show_toast(&ctx, "success", "已撤销并删除作品，正在刷新作品列表");
                    reload_tick.update(|n| *n += 1);
                }
                Err(e) => {
                    deleting.set(false);
                    confirm.set(None);
                    show_toast(&ctx, "error", &e);
                }
            }
        });
    };

    view! {
        <div class="embedded-works">
            <div class="embedded-works-head">
                <div>
                    <div class="embedded-section-title">"账号作品资产"</div>
                    <div class="embedded-section-sub">
                        {move || {
                            if loading.get() {
                                "正在读取平台作品…".to_string()
                            } else if loaded.get() && error.get().is_empty() {
                                format!("共 {} 个视频作品 · 支持撤销 / 删除", works.get().len())
                            } else {
                                "读取后可在此撤销或删除作品".to_string()
                            }
                        }}
                    </div>
                </div>
                <button
                    class="btn btn-ghost btn-sm"
                    disabled=move || loading.get()
                    on:click=move |_| reload_tick.update(|n| *n += 1)
                >
                    <Icon name="refresh"/>
                    {move || if loading.get() { "读取中…" } else { "刷新作品" }}
                </button>
            </div>
            <div class="embedded-works-body">
                {move || {
                    if loading.get() {
                        return view! {
                            <div class="asset-state">
                                <span class="spinner"></span>
                                <div class="asset-state-title">"正在读取平台作品列表…"</div>
                                <div class="asset-state-sub">"通过该账号的持久化浏览器档案访问平台作品管理页"</div>
                            </div>
                        }.into_any();
                    }
                    let err = error.get();
                    if !err.is_empty() {
                        return view! {
                            <div class="asset-state error">
                                <div class="asset-state-title">"未能读取作品资产"</div>
                                <div class="asset-state-sub">{err}</div>
                            </div>
                        }.into_any();
                    }
                    if !loaded.get() {
                        return view! {
                            <div class="asset-state">
                                <div class="asset-state-title">"准备读取作品…"</div>
                            </div>
                        }.into_any();
                    }
                    let list = works.get();
                    if list.is_empty() {
                        return view! {
                            <div class="asset-state">
                                <div class="asset-state-title">"暂无视频作品"</div>
                                <div class="asset-state-sub">"该账号还没有发布视频，或平台列表暂未返回数据。"</div>
                            </div>
                        }.into_any();
                    }
                    view! {
                        <div class="work-list">
                            <For
                                each=move || works.get()
                                key=|w| format!("{}|{}", w.work_id, w.title)
                                children={move |w| {
                                    let (status_label, status_cls) = work_status_badge(&w);
                                    let title_text = if w.title.trim().is_empty() {
                                        "（无标题作品）".to_string()
                                    } else {
                                        w.title.clone()
                                    };
                                    let time_text = if w.publish_time.trim().is_empty() {
                                        "发布时间未知".to_string()
                                    } else {
                                        format!("发布于 {}", w.publish_time)
                                    };
                                    let id_text = if w.work_id.trim().is_empty() {
                                        String::new()
                                    } else {
                                        format!("作品 ID {}", w.work_id)
                                    };
                                    let w_click = w.clone();
                                    view! {
                                        <div class="work-row">
                                            <div class="work-main">
                                                <div class="work-title-line">
                                                    <span class="work-title">{title_text}</span>
                                                    <span class=status_cls>{status_label}</span>
                                                </div>
                                                <div class="work-meta">
                                                    <span>{time_text}</span>
                                                    {(!id_text.is_empty()).then(|| view! {
                                                        <span class="work-id">{format!(" · {}", id_text)}</span>
                                                    })}
                                                </div>
                                            </div>
                                            <div class="work-actions">
                                                <button
                                                    class="btn btn-ghost btn-sm danger"
                                                    on:click=move |_| confirm.set(Some(w_click.clone()))
                                                >"撤销并删除"</button>
                                            </div>
                                        </div>
                                    }
                                }}
                            />
                        </div>
                    }.into_any()
                }}
            </div>
            {move || {
                confirm.get().map(|work| {
                    let title = if work.title.trim().is_empty() {
                        "（无标题作品）".to_string()
                    } else {
                        work.title.clone()
                    };
                    let on_delete_confirm = do_delete.clone();
                    view! {
                        <div class="modal-mask">
                            <div class="modal confirm-modal">
                                <div class="modal-kicker">"DANGER ZONE"</div>
                                <div class="modal-title">"撤销并删除作品？"</div>
                                <p class="sms-desc">
                                    "将从平台账号中删除以下作品，操作不可恢复。删除后会自动刷新作品列表确认结果。"
                                </p>
                                <div class="confirm-target">
                                    {format!("{} · {}", platform_label(&platform), title)}
                                </div>
                                <div class="sms-actions">
                                    <button
                                        class="btn btn-ghost"
                                        disabled=move || deleting.get()
                                        on:click=move |_| confirm.set(None)
                                    >"取消"</button>
                                    <button
                                        class="btn btn-danger"
                                        disabled=move || deleting.get()
                                        on:click=on_delete_confirm
                                    >
                                        {move || if deleting.get() { "正在删除…" } else { "确认删除" }}
                                    </button>
                                </div>
                            </div>
                        </div>
                    }
                })
            }}
        </div>
    }
}

#[component]
fn AccountsView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let selected_platform = RwSignal::new("douyin".to_string());
    let selected_account = RwSignal::new(String::new());
    let auto_started = RwSignal::new(String::new());
    let login_starting = RwSignal::new(false);
    let force_login = RwSignal::new(false);
    let reload_tick = RwSignal::new(0u32);
    let had_ticket = RwSignal::new(false);

    let launch_login = move |pid: String| {
        if login_starting.get_untracked() {
            return;
        }
        login_starting.set(true);
        spawn_local(async move {
            match start_login(&pid).await {
                Ok(ticket) => ctx.login.set(Some(ticket)),
                Err(e) => show_toast(&ctx, "error", &e),
            }
            login_starting.set(false);
        });
    };

    // 选中平台变化或账号变化时，自动选一个可用账号
    Effect::new(move |_| {
        let pid = selected_platform.get();
        let accounts = ctx.accounts.get();
        let current = selected_account.get_untracked();
        let valid = !current.is_empty() && accounts.iter().any(|a| a.id == current && a.platform == pid);
        if !valid {
            let next = accounts
                .iter()
                .filter(|a| a.platform == pid && a.has_cookie && a.status != "invalid")
                .map(|a| a.id.clone())
                .next()
                .or_else(|| accounts.iter().find(|a| a.platform == pid).map(|a| a.id.clone()))
                .unwrap_or_default();
            selected_account.set(next);
        }
    });

    // 未登录或无可用账号时，自动展示该平台的登录二维码（每个平台自动触发一次，避免死循环）
    Effect::new(move |_| {
        let pid = selected_platform.get();
        let accounts = ctx.accounts.get();
        let usable = accounts
            .iter()
            .any(|a| a.platform == pid && a.has_cookie && a.status != "invalid");
        let need_login = !usable || force_login.get();
        if !need_login {
            return;
        }
        let ticket = ctx.login.get();
        let any_busy = ticket
            .as_ref()
            .map(|t| !matches!(t.status.as_str(), "success" | "failed" | "cancelled"))
            .unwrap_or(false);
        if any_busy {
            return;
        }
        if auto_started.get_untracked() == pid {
            return;
        }
        auto_started.set(pid.clone());
        launch_login(pid);
    });

    // 登录成功时 App 轮询会把 ctx.login 清空，此时退出“重新扫码”状态
    Effect::new(move |_| {
        if ctx.login.get().is_some() {
            had_ticket.set(true);
        } else if had_ticket.get_untracked() {
            had_ticket.set(false);
            force_login.set(false);
        }
    });

    let active_account = Memo::new(move |_| {
        let id = selected_account.get();
        ctx.accounts.get().into_iter().find(|a| a.id == id)
    });
    let active_usable = Memo::new(move |_| {
        active_account
            .get()
            .map(|a| a.has_cookie && a.status != "invalid")
            .unwrap_or(false)
    });
    let pane_ticket = Memo::new(move |_| {
        let pid = selected_platform.get();
        ctx.login.get().filter(|t| t.platform == pid)
    });

    let do_check = move |id: String| {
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
        });
    };
    let do_delete = move |account: Account| {
        let id = account.id.clone();
        let name = account.account_name.clone();
        spawn_local(async move {
            match delete_account(&id).await {
                Ok(()) => {
                    show_toast(&ctx, "info", &format!("已删除账号「{name}」"));
                    if let Ok(list) = fetch_accounts().await {
                        ctx.accounts.set(list);
                    }
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };

    view! {
        <div class="page accounts-page">
            <div class="toolbar">
                <div class="toolbar-info">
                    <span class="toolbar-pill">
                        <span class="live-dot"></span>
                        {move || format!("{} 个账号在线", ctx.accounts.get().iter().filter(|a| a.status == "valid").count())}
                    </span>
                    <span class="toolbar-note">
                        "点击左侧平台，在右侧内置浏览器视图查看登录二维码、账号信息与作品资产，并可直接撤销 / 删除作品。"
                    </span>
                </div>
                <button class="btn btn-ghost btn-sm" on:click=move |_| refresh_accounts(ctx)>
                    <Icon name="refresh"/>"刷新"
                </button>
            </div>

            <div class="matrix-workspace">
                <aside class="card matrix-side">
                    <div class="matrix-side-head">
                        <div class="card-kicker">"PLATFORMS"</div>
                        <div class="card-title">"平台与账号"</div>
                    </div>
                    <div class="matrix-platform-list">
                        <For
                            each={move || ctx.platforms.get()}
                            key=|p| p.id.clone()
                            children={move |p| {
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
                                            if let Some(t) = ctx.login.get_untracked() {
                                                if t.platform != pid
                                                    && !matches!(t.status.as_str(), "success" | "failed" | "cancelled")
                                                {
                                                    let lid = t.login_id.clone();
                                                    spawn_local(async move {
                                                        let _ = login_cancel(&lid).await;
                                                    });
                                                    ctx.login.set(None);
                                                }
                                            }
                                            selected_platform.set(pid);
                                            selected_account.set(String::new());
                                            auto_started.set(String::new());
                                            force_login.set(false);
                                        }
                                    >
                                        <span class="platform-mark" style=format!("background:{}", p.color)>
                                            {platform_icon(&pid_mark)}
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
                            <button
                                class="link-btn"
                                disabled=move || login_starting.get()
                                on:click=move |_| {
                                    let pid = selected_platform.get_untracked();
                                    force_login.set(true);
                                    auto_started.set(pid.clone());
                                    launch_login(pid);
                                }
                            >"+ 扫码添加"</button>
                        </div>
                        <div class="matrix-account-list">
                            {move || {
                                let pid = selected_platform.get();
                                let list: Vec<Account> = ctx
                                    .accounts
                                    .get()
                                    .into_iter()
                                    .filter(|a| a.platform == pid)
                                    .collect();
                                if list.is_empty() {
                                    return view! {
                                        <div class="matrix-empty">"暂无账号，右侧会展示登录二维码"</div>
                                    }.into_any();
                                }
                                let _ = list;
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
                                        key=|a| format!("{}|{}", a.id, a.status)
                                        children={move |a| {
                                            let id_click = a.id.clone();
                                            let id_active = a.id.clone();
                                            let status_cls = account_status_class(&a.status);
                                            let initial = a
                                                .account_name
                                                .chars()
                                                .next()
                                                .map(|c| c.to_string())
                                                .unwrap_or_else(|| "?".into())
                                                .to_uppercase();
                                            view! {
                                                <button
                                                    type="button"
                                                    class="matrix-account"
                                                    class:active=move || selected_account.get() == id_active && !force_login.get()
                                                    on:click=move |_| {
                                                        selected_account.set(id_click.clone());
                                                        force_login.set(false);
                                                    }
                                                >
                                                    <span class="account-avatar small">{initial}</span>
                                                    <span class="matrix-account-text">
                                                        <b>{a.account_name.clone()}</b>
                                                        <span class=status_cls>{account_status_label(&a.status)}</span>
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
                    <div class="embedded-browser">
                        <div class="browser-bar">
                            <div class="browser-dots"><span></span><span></span><span></span></div>
                            <div class="browser-address">
                                <Icon name="shield"/>
                                <span class="browser-url">{move || platform_manage_url(&selected_platform.get())}</span>
                                <span class="browser-pill">"内置浏览器视图"</span>
                            </div>
                            <button
                                class="icon-btn"
                                title="刷新"
                                on:click=move |_| reload_tick.update(|n| *n += 1)
                            >
                                <Icon name="refresh"/>
                            </button>
                        </div>
                        <div class="embedded-page">
                            {move || {
                                let pid = selected_platform.get();
                                let account = active_account.get();
                                let usable = active_usable.get();
                                let show_login = force_login.get() || !usable;
                                if !show_login {
                                    let acc = account.unwrap();
                                    let initial = acc
                                        .account_name
                                        .chars()
                                        .next()
                                        .map(|c| c.to_string())
                                        .unwrap_or_else(|| "?".into())
                                        .to_uppercase();
                                    let acc_id = acc.id.clone();
                                    let acc_check = acc.clone();
                                    let acc_delete = acc.clone();
                                    let pid_relogin = pid.clone();
                                    let status_note = if acc.status == "valid" { "登录有效" } else { "登录态待检测" };
                                    view! {
                                        <div class="embedded-account-view">
                                            <div class="embedded-profile">
                                                <div class="profile-avatar">{initial}</div>
                                                <div class="profile-main">
                                                    <div class="profile-name-line">
                                                        <span class="profile-name">{acc.account_name.clone()}</span>
                                                        <span class="badge badge-valid">{status_note}</span>
                                                    </div>
                                                    <div class="profile-meta">
                                                        {format!("{} · 本地持久化浏览器档案已就绪，可直接访问账号作品资产", platform_label(&pid))}
                                                    </div>
                                                </div>
                                                <div class="profile-actions">
                                                    <button
                                                        class="btn btn-ghost btn-sm"
                                                        on:click=move |_| do_check(acc_check.id.clone())
                                                    >"检测登录态"</button>
                                                    <button
                                                        class="btn btn-ghost btn-sm"
                                                        on:click=move |_| {
                                                            force_login.set(true);
                                                            auto_started.set(pid_relogin.clone());
                                                            launch_login(pid_relogin.clone());
                                                        }
                                                    >"重新扫码"</button>
                                                    <button
                                                        class="btn btn-ghost btn-sm danger"
                                                        on:click=move |_| do_delete(acc_delete.clone())
                                                    >"删除账号"</button>
                                                </div>
                                            </div>
                                            <AccountWorksPanel
                                                platform=pid.clone()
                                                account_id=acc_id
                                                reload_tick=reload_tick
                                            />
                                        </div>
                                    }.into_any()
                                } else {
                                    let ticket = pane_ticket.get();
                                    let invalid_note = account
                                        .as_ref()
                                        .filter(|a| a.has_cookie && a.status == "invalid")
                                        .map(|a| format!("账号「{}」登录态已失效，请重新扫码登录", a.account_name));
                                    view! {
                                        <div class="embedded-login-view">
                                            <div class="embedded-login-card">
                                                <span class="platform-mark big" style=format!("background:{}", platform_color(&pid))>
                                                    {platform_icon(&pid)}
                                                </span>
                                                <div class="embedded-login-kicker">"SCAN TO LOGIN"</div>
                                                <h3>{format!("登录{}", platform_label(&pid))}</h3>
                                                <p class="embedded-login-desc">
                                                    {format!(
                                                        "使用{} App 扫描二维码登录；登录态会自动加密保存，并立即展示账号信息与作品资产。",
                                                        platform_label(&pid)
                                                    )}
                                                </p>
                                                {invalid_note.map(|n| view! { <div class="warn-text">{n}</div> })}
                                                {match ticket {
                                                    Some(t) if matches!(t.status.as_str(), "failed" | "cancelled") => {
                                                        let pid_retry = pid.clone();
                                                        view! {
                                                            <div class="embedded-login-error">
                                                                <div class="asset-state-title">{login_status_label(&t.status)}</div>
                                                                <div class="asset-state-sub">{t.message.clone()}</div>
                                                            </div>
                                                            <button class="btn btn-primary" on:click=move |_| launch_login(pid_retry.clone())>
                                                                "重新获取二维码"
                                                            </button>
                                                        }.into_any()
                                                    }
                                                    Some(t) => {
                                                        let ticket_id = t.login_id.clone();
                                                        view! {
                                                            <div class="embedded-qr-wrap">
                                                                {if let Some(src) = t.qr_data_url.clone() {
                                                                    view! { <img class="qr-img" src=src alt="登录二维码" /> }.into_any()
                                                                } else {
                                                                    view! {
                                                                        <div class="qr-placeholder">
                                                                            <div class="spinner"></div>
                                                                            <span>"正在获取二维码…"</span>
                                                                        </div>
                                                                    }.into_any()
                                                                }}
                                                            </div>
                                                            <div class="qr-status-row">
                                                                <span class=format!("badge login-{}", t.status)>{login_status_label(&t.status)}</span>
                                                                <span class="qr-message">{t.message.clone()}</span>
                                                            </div>
                                                            <div class="progress">
                                                                <div class="progress-bar" style=format!("width:{}%", t.progress.clamp(0, 100))></div>
                                                            </div>
                                                            <button
                                                                class="btn btn-ghost btn-sm embedded-cancel"
                                                                on:click=move |_| {
                                                                    let id = ticket_id.clone();
                                                                    spawn_local(async move {
                                                                        match login_cancel(&id).await {
                                                                            Ok(updated) => {
                                                                                ctx.login.set(Some(updated));
                                                                                show_toast(&ctx, "info", "已取消登录");
                                                                            }
                                                                            Err(e) => show_toast(&ctx, "error", &e),
                                                                        }
                                                                    });
                                                                }
                                                            >"取消登录"</button>
                                                        }.into_any()
                                                    }
                                                    None => {
                                                        let pid_get = pid.clone();
                                                        view! {
                                                            <div class="embedded-login-wait">
                                                                <div class="spinner"></div>
                                                                <div class="asset-state-title">
                                                                    {move || if login_starting.get() { "正在启动登录并获取二维码…" } else { "准备获取登录二维码" }}
                                                                </div>
                                                                <button
                                                                    class="btn btn-primary"
                                                                    disabled=move || login_starting.get()
                                                                    on:click=move |_| launch_login(pid_get.clone())
                                                                >
                                                                    {move || if login_starting.get() { "启动中…" } else { "获取登录二维码" }}
                                                                </button>
                                                            </div>
                                                        }.into_any()
                                                    }
                                                }}
                                            </div>
                                        </div>
                                    }.into_any()
                                }
                            }}
                        </div>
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

    view! {
        <div class="page tasks-page">
            <div class="toolbar">
                <div class="tabs">
                    <button class:active=move || tab.get() == "all" on:click=move |_| tab.set("all")>"全部任务"</button>
                    <button class:active=move || tab.get() == "history" on:click=move |_| tab.set("history")>"发布历史"</button>
                </div>
                <button class="btn btn-ghost btn-sm" on:click=move |_| refresh_tasks(ctx)>
                    <Icon name="refresh"/>"刷新"
                </button>
            </div>
            <div class="stats-row">
                <div class="stat-card">
                    <div class="stat-label">"进行中"</div>
                    <div class="stat-value">
                        {move || ctx.tasks.get().iter().filter(|t| matches!(t.status.as_str(), "queued" | "running")).count()}
                    </div>
                    <div class="stat-foot">"排队与发布中的任务"</div>
                </div>
                <div class="stat-card success">
                    <div class="stat-label">"提交成功"</div>
                    <div class="stat-value">
                        {move || ctx.tasks.get().iter().filter(|t| t.status == "success").count()}
                    </div>
                    <div class="stat-foot">"含平台审核中与已发布"</div>
                </div>
                <div class="stat-card danger">
                    <div class="stat-label">"失败 / 取消"</div>
                    <div class="stat-value">
                        {move || ctx.tasks.get().iter().filter(|t| matches!(t.status.as_str(), "failed" | "cancelled")).count()}
                    </div>
                    <div class="stat-foot">"可重试或重新提交"</div>
                </div>
            </div>
            <div class="task-list">
                {move || {
                    let list = if tab.get() == "history" { ctx.history.get() } else { ctx.tasks.get() };
                    if list.is_empty() {
                        let empty_text = if tab.get() == "history" { "暂无发布历史" } else { "暂无任务，去发布中心提交第一条视频吧" };
                        view! {
                            <div class="empty-state">
                                <div class="empty-icon">"📭"</div>
                                <div>{empty_text}</div>
                            </div>
                        }.into_any()
                    } else {
                        view! {
                            <For
                                each=move || if tab.get() == "history" { ctx.history.get() } else { ctx.tasks.get() }
                                key=|t| t.id.clone()
                                children=|t| view! { <TaskRow initial=t /> }
                            />
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
}

#[component]
fn TaskRow(initial: Task) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let task = RwSignal::new(initial);
    let task_id = task.get_untracked().id.clone();
    let result_pretty = Memo::new(move |_| {
        task.get()
            .result
            .as_ref()
            .filter(|v| !v.is_null())
            .map(|v| serde_json::to_string_pretty(v).unwrap_or_default())
    });

    // 任务列表按 id 复用同一个 TaskRow，进度/状态更新时只更新响应式内容，进度条才能平滑过渡。
    Effect::new(move |_| {
        let id = task_id.clone();
        let found = ctx
            .tasks
            .get()
            .into_iter()
            .find(|t| t.id == id)
            .or_else(|| ctx.history.get().into_iter().find(|t| t.id == id));
        if let Some(t) = found {
            if task.get_untracked() != t {
                task.set(t);
            }
        }
    });

    let refreshing = RwSignal::new(false);
    let id_cancel = task.get_untracked().id.clone();
    let on_cancel = move |_| {
        let id = id_cancel.clone();
        spawn_local(async move {
            match cancel_task(&id).await {
                Ok(_) => {
                    show_toast(&ctx, "info", "已取消任务");
                    refresh_tasks(ctx);
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let id_retry = task.get_untracked().id.clone();
    let on_retry = move |_| {
        let id = id_retry.clone();
        spawn_local(async move {
            match retry_task(&id).await {
                Ok(_) => {
                    show_toast(&ctx, "info", "任务已重新排队");
                    refresh_tasks(ctx);
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let id_refresh = task.get_untracked().id.clone();
    let on_refresh = move |_| {
        if refreshing.get_untracked() {
            return;
        }
        refreshing.set(true);
        let id = id_refresh.clone();
        spawn_local(async move {
            match refresh_task_status(&id).await {
                Ok(updated) => {
                    refreshing.set(false);
                    let label = updated
                        .result
                        .as_ref()
                        .and_then(|r| r.get("publishStatus"))
                        .and_then(|s| s.get("label"))
                        .and_then(|v| v.as_str())
                        .unwrap_or("已更新");
                    show_toast(&ctx, "success", &format!("平台状态：{label}"));
                    refresh_tasks(ctx);
                }
                Err(e) => {
                    refreshing.set(false);
                    show_toast(&ctx, "error", &e);
                }
            }
        });
    };

    view! {
        <div class="task-card">
            <div class="task-main">
                <div class="task-line1">
                    <span class="color-dot" style=move || format!("background:{}", platform_color(&task.get().platform))></span>
                    <span class="task-platform">{move || platform_label(&task.get().platform)}</span>
                    <span class="task-title">{move || task.get().title.clone()}</span>
                    <span class=move || task_publish_badge(&task.get()).1>
                        {move || task_publish_badge(&task.get()).0}
                    </span>
                    {move || {
                        if task.get().awaiting_input.is_some() {
                            Some(view! { <span class="badge badge-warn">"等待验证码"</span> })
                        } else {
                            None
                        }
                    }}
                </div>
                <div class="task-meta">
                    <span>{move || format!("账号：{}", task.get().account_name)}</span>
                    <span>"·"</span>
                    <span>{move || format!("任务 {}", task.get().id)}</span>
                    <span>"·"</span>
                    <span>{move || format!("更新于 {}", short_time(&task.get().updated_at))}</span>
                </div>
                <div class="task-msg">{move || task.get().message.clone()}</div>
                <div class="progress thin">
                    <div class="progress-bar" style=move || format!("width:{}%", task.get().progress.clamp(0, 100))></div>
                </div>
                {move || {
                    result_pretty.get().map(|pretty| view! {
                        <details class="task-result">
                            <summary>"查看结果数据"</summary>
                            <pre>{pretty}</pre>
                        </details>
                    })
                }}
            </div>
            <div class="task-actions">
                {move || {
                    let t = task.get();
                    let can_cancel = matches!(t.status.as_str(), "queued" | "running");
                    let can_retry = matches!(t.status.as_str(), "failed" | "cancelled");
                    let is_real = t
                        .result
                        .as_ref()
                        .and_then(|r| r.get("fake"))
                        .and_then(|v| v.as_bool())
                        == Some(false);
                    let can_refresh = t.status == "success"
                        && is_real
                        && matches!(t.platform.as_str(), "douyin" | "kuaishou" | "tencent");
                    view! {
                        {can_cancel.then(|| view! {
                            <button class="btn btn-ghost btn-sm" on:click=on_cancel.clone()>"取消"</button>
                        })}
                        {can_retry.then(|| view! {
                            <button class="btn btn-ghost btn-sm" on:click=on_retry.clone()>"重试"</button>
                        })}
                        {can_refresh.then(|| view! {
                            <button class="btn btn-ghost btn-sm" disabled=move || refreshing.get() on:click=on_refresh.clone()>
                                {move || if refreshing.get() { "刷新中…" } else { "刷新状态" }}
                            </button>
                        })}
                    }
                }}
            </div>
        </div>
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

    let toggle_fake = move |ev| {
        let v = event_target_checked(&ev);
        ctx.settings.update(|s| s.fake_mode = v);
    };
    let toggle_headless = move |ev| {
        let v = event_target_checked(&ev);
        ctx.settings.update(|s| s.headless = v);
    };
    let on_history_change = move |ev| {
        let text = event_target_value(&ev);
        if let Ok(n) = text.trim().parse::<i64>() {
            ctx.settings.update(|s| s.max_history = n.clamp(10, 500));
        }
    };
    let save = move |_| {
        let s = ctx.settings.get_untracked();
        spawn_local(async move {
            match update_settings(&s).await {
                Ok(updated) => {
                    ctx.settings.set(updated);
                    show_toast(&ctx, "success", "设置已保存");
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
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
                <section class="card">
                    <div class="card-kicker">"PREFERENCES"</div>
                    <div class="card-title">"运行模式"</div>
                    <label class="setting-row">
                        <div>
                            <div class="setting-name">"演练模式（不访问真实平台）"</div>
                            <div class="setting-desc">"开启后，登录、校验与发布均由 worker 本地模拟，用于验证界面、任务队列和 MCP 链路。"</div>
                        </div>
                        <input class="switch" type="checkbox" prop:checked=move || ctx.settings.get().fake_mode on:change=toggle_fake />
                    </label>
                    <label class="setting-row">
                        <div>
                            <div class="setting-name">"无头浏览器（Headless）"</div>
                            <div class="setting-desc">"真实模式下登录/检测/发布均不显示 Chromium 窗口；登录二维码与平台资产直接展示在账号矩阵右侧内置浏览器视图中。"</div>
                        </div>
                        <input class="switch" type="checkbox" prop:checked=move || ctx.settings.get().headless on:change=toggle_headless />
                    </label>
                    <div class="setting-row">
                        <div>
                            <div class="setting-name">"历史保留条数"</div>
                            <div class="setting-desc">"仅影响界面查询上限（10–500）。"</div>
                        </div>
                        <input class="input input-sm" type="number" min="10" max="500" prop:value=move || ctx.settings.get().max_history.to_string() on:input=on_history_change />
                    </div>
                    <div class="setting-actions">
                        <button class="btn btn-primary" on:click=save>"保存设置"</button>
                    </div>
                </section>

                <section class="card">
                    <div class="card-kicker">"DIAGNOSTICS"</div>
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
                    <div class="card-kicker">"SYSTEM"</div>
                    <div class="card-title">"本机信息"</div>
                    <div class="kv"><span>"数据目录"</span><code>{move || info_field(ctx, &["dataDir"])}</code></div>
                    <div class="kv"><span>"Python"</span><code>{move || info_field(ctx, &["worker", "python"])}</code></div>
                    <div class="kv"><span>"Worker 脚本"</span><code>{move || info_field(ctx, &["worker", "script"])}</code></div>
                    <div class="kv"><span>"自动化内核"</span><code>{move || info_field(ctx, &["worker", "upstreamDir"])}</code></div>
                    <div class="kv"><span>"上游 Commit"</span><code>{move || info_field(ctx, &["worker", "upstreamCommit"])}</code></div>
                    <div class="kv"><span>"Chromium 目录"</span><code>{move || info_field(ctx, &["worker", "browsersPath"])}</code></div>
                </section>

                <section class="card">
                    <div class="card-kicker">"INTEGRATION"</div>
                    <div class="card-title">"MCP 接入（Claude Desktop / Codex / OpenCode）"</div>
                    <p class="setting-desc">"在支持 stdio 的 MCP 客户端配置下面这段即可获得 8 个工具：platform_list、account_list、account_check、video_publish、task_list、task_get、task_cancel、publish_history。"</p>
                    <pre class="code-block">{mcp_snippet}</pre>
                    <div class="setting-desc">"提示：登录扫码仍在桌面端「账号管理」完成；MCP 负责账号查询、发布任务与状态跟踪。"</div>
                </section>

                <section class="card">
                    <div class="card-kicker">"ABOUT"</div>
                    <div class="card-title">"关于"</div>
                    <p class="setting-desc">"融媒发布台 v0.1.0 · Tauri 2 + Leptos 0.8（Rust）+ Python worker（patchright）+ social-auto-upload 主线。"</p>
                    <p class="setting-desc">"数据与 Cookie 仅保存在本机；Cookie 使用 Keychain 主密钥 + AES-256-GCM 加密落盘。内部测试版本，未签名分发。"</p>
                </section>
            </div>
        </div>
    }
}
