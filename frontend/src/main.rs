mod ipc;

use ipc::*;
use leptos::prelude::*;
use serde_json::{json, Value};
use wasm_bindgen_futures::spawn_local;

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Publish,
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

fn main() {
    console_error_panic_hook::set_once();
    leptos::mount::mount_to_body(App);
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
            gloo_timers::future::TimeoutFuture::new(1500).await;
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
        View::Accounts => "账号管理",
        View::Tasks => "任务中心",
        View::Settings => "设置",
    };

    view! {
        <div class="app-shell">
            <aside class="sidebar">
                <div class="brand">
                    <div class="brand-logo">"▶"</div>
                    <div>
                        <div class="brand-name">"融媒发布台"</div>
                        <div class="brand-sub">"Rust · 四平台视频分发"</div>
                    </div>
                </div>
                <nav class="nav">
                    <button class="nav-item" class:active=move || view.get() == View::Publish on:click=move |_| view.set(View::Publish)>
                        <span class="nav-ico">"🚀"</span><span>"发布中心"</span>
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Accounts on:click=move |_| view.set(View::Accounts)>
                        <span class="nav-ico">"👤"</span><span>"账号管理"</span>
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Tasks on:click=move |_| view.set(View::Tasks)>
                        <span class="nav-ico">"📋"</span><span>"任务中心"</span>
                    </button>
                    <button class="nav-item" class:active=move || view.get() == View::Settings on:click=move |_| view.set(View::Settings)>
                        <span class="nav-ico">"⚙️"</span><span>"设置"</span>
                    </button>
                </nav>
                <div class="sidebar-foot">
                    <div class="mode-pill" class:fake=move || ctx.settings.get().fake_mode>
                        {move || if ctx.settings.get().fake_mode { "演练模式" } else { "真实模式" }}
                    </div>
                    <div class="foot-note">"数据仅保存在本机 · Cookie 加密"</div>
                </div>
            </aside>
            <main class="main">
                <header class="topbar">
                    <div class="topbar-title">{page_title}</div>
                    <div class="topbar-right">
                        <span class="status-dot" class:fake=move || ctx.settings.get().fake_mode></span>
                        {move || if ctx.settings.get().fake_mode {
                            "演练模式：不会访问真实平台"
                        } else {
                            "真实模式：本机浏览器自动化"
                        }}
                    </div>
                </header>
                <section class="content">
                    {move || match view.get() {
                        View::Publish => view! { <PublishView /> }.into_any(),
                        View::Accounts => view! { <AccountsView /> }.into_any(),
                        View::Tasks => view! { <TasksView /> }.into_any(),
                        View::Settings => view! { <SettingsView /> }.into_any(),
                    }}
                </section>
            </main>
            <ToastHost />
        </div>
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
fn PlatformCard(
    #[prop(into)] platform: String,
    #[prop(into)] name: String,
    #[prop(into)] color: String,
    #[prop(into)] note: String,
    selected: RwSignal<bool>,
    account: RwSignal<String>,
) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();

    let pid_effect = platform.clone();
    Effect::new(move |_| {
        let list = ctx.accounts.get();
        let current = account.get_untracked();
        let valid = !current.is_empty()
            && list.iter().any(|a| a.id == current && a.platform == pid_effect);
        if !valid {
            match list.iter().find(|a| a.platform == pid_effect) {
                Some(first) => account.set(first.id.clone()),
                None => account.set(String::new()),
            }
        }
    });

    let pid_list = platform.clone();
    let pid_hint = platform.clone();
    let pid_disabled_class = platform.clone();
    let pid_disabled_select = platform.clone();

    view! {
        <div class="platform-card" class:selected=move || selected.get() class:disabled=move || ctx.accounts.get().iter().all(|a| a.platform != pid_disabled_class)>
            <div class="platform-card-head">
                <label class="check-wrap">
                    <input
                        type="checkbox"
                        prop:checked=move || selected.get()
                        on:change=move |ev| selected.set(event_target_checked(&ev))
                    />
                    <span class="color-dot" style=format!("background:{color}")></span>
                    <span class="platform-name">{name}</span>
                </label>
                <span class="account-count">
                    {move || {
                        let n = ctx.accounts.get().iter().filter(|a| a.platform == pid_hint).count();
                        if n == 0 { "未添加账号".to_string() } else { format!("{n} 个账号") }
                    }}
                </span>
            </div>
            <select
                class="select"
                prop:value=move || account.get()
                on:change=move |ev| account.set(event_target_value(&ev))
                disabled=move || ctx.accounts.get().iter().all(|a| a.platform != pid_disabled_select)
            >
                <For
                    each={move || ctx.accounts.get().into_iter().filter(|a| a.platform == pid_list).collect::<Vec<_>>()}
                    key=|a| a.id.clone()
                    children={move |a| view! {
                        <option value=a.id.clone()>
                            {format!("{}（{}）", a.account_name, account_status_label(&a.status))}
                        </option>
                    }}
                />
            </select>
            <div class="platform-note">{note}</div>
        </div>
    }
}

#[component]
fn PublishView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();

    let video_path = RwSignal::new(String::new());
    let title = RwSignal::new(String::new());
    let desc = RwSignal::new(String::new());
    let tags = RwSignal::new(String::new());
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

    let pick_video = move |_| {
        spawn_local(async move {
            match pick_file("video").await {
                Ok(Some(path)) => video_path.set(path),
                Ok(None) => {}
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let pick_portrait = move |_| {
        spawn_local(async move {
            match pick_file("image").await {
                Ok(Some(path)) => cover_portrait.set(path),
                Ok(None) => {}
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let pick_landscape = move |_| {
        spawn_local(async move {
            match pick_file("image").await {
                Ok(Some(path)) => cover_landscape.set(path),
                Ok(None) => {}
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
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
        if (sel_weibo.get_untracked() || sel_douyin.get_untracked()) && title_val.chars().count() > 30 {
            show_toast(&ctx, "error", "抖音/微博标题最多 30 个字，请缩短标题");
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
            .split(|c: char| c == ',' || c == '，' || c == ' ' || c == '#' || c == ';' || c == '；')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let desc_val = desc.get_untracked();
        let portrait = cover_portrait.get_untracked();
        let landscape = cover_landscape.get_untracked();

        let mut items: Vec<Value> = Vec::new();
        for (pid, acc_id) in chosen {
            let schedule_for_platform = if schedule_on && pid != "weibo" {
                Some(schedule_val.trim().to_string())
            } else {
                None
            };
            let mut item = json!({
                "platform": pid,
                "accountId": acc_id,
                "title": title_val,
                "desc": desc_val,
                "tags": tag_vec,
                "schedule": schedule_for_platform,
            });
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
        <div class="page">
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
            <div class="publish-grid">
                <div class="col-left">
                    <section class="card">
                        <div class="card-title">"① 选择视频"</div>
                        <div class="video-pick" class:has-file=move || !video_path.get().is_empty()>
                            <div class="video-pick-icon">"🎬"</div>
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
                                        if p.is_empty() { "支持 mp4 / mov，建议使用竖版短视频".to_string() } else { p }
                                    }}
                                </div>
                            </div>
                            <button class="btn btn-ghost" on:click=pick_video>
                                {move || if video_path.get().is_empty() { "选择视频" } else { "更换视频" }}
                            </button>
                        </div>
                    </section>

                    <section class="card">
                        <div class="card-title">"② 填写发布文案"</div>
                        <div class="field">
                            <div class="field-label">
                                <span>"标题"</span>
                                <span class="field-hint">{move || format!("{} 字", title.get().chars().count())}</span>
                            </div>
                            <input
                                class="input"
                                type="text"
                                placeholder="输入视频标题（微博、抖音最多 30 字）"
                                prop:value=move || title.get()
                                on:input=move |ev| title.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field">
                            <div class="field-label"><span>"简介 / 描述"</span></div>
                            <textarea
                                class="textarea"
                                placeholder="补充视频简介（可选）"
                                prop:value=move || desc.get()
                                on:input=move |ev| desc.set(event_target_value(&ev))
                            ></textarea>
                        </div>
                        <div class="field">
                            <div class="field-label">
                                <span>"话题标签"</span>
                                <span class="field-hint">"用逗号或空格分隔，不带 #"</span>
                            </div>
                            <input
                                class="input"
                                type="text"
                                placeholder="例如：生活, 美食, 探店"
                                prop:value=move || tags.get()
                                on:input=move |ev| tags.set(event_target_value(&ev))
                            />
                        </div>
                        <div class="field">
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

                    <section class="card">
                        <div class="card-title">"③ 封面（可选）"</div>
                        <div class="cover-row">
                            <div class="cover-pick">
                                <div class="cover-pick-body">
                                    <div class="cover-pick-label">"3:4 竖版封面"</div>
                                    <div class="cover-pick-path">
                                        {move || {
                                            let p = cover_portrait.get();
                                            if p.is_empty() { "未选择（抖音 / 快手 / 视频号 / 微博）".to_string() } else { file_name(&p) }
                                        }}
                                    </div>
                                </div>
                                <button class="btn btn-ghost btn-sm" on:click=pick_portrait>"选择"</button>
                            </div>
                            <div class="cover-pick">
                                <div class="cover-pick-body">
                                    <div class="cover-pick-label">"4:3 横版封面"</div>
                                    <div class="cover-pick-path">
                                        {move || {
                                            let p = cover_landscape.get();
                                            if p.is_empty() { "未选择（抖音 / 视频号）".to_string() } else { file_name(&p) }
                                        }}
                                    </div>
                                </div>
                                <button class="btn btn-ghost btn-sm" on:click=pick_landscape>"选择"</button>
                            </div>
                        </div>
                    </section>
                </div>

                <div class="col-right">
                    <section class="card sticky-card">
                        <div class="card-title">"④ 选择分发平台与账号"</div>
                        <div class="platform-list">
                            <PlatformCard
                                platform="douyin"
                                name="抖音"
                                color="#161823"
                                note="支持定时 / 双封面 / 合集 / 自主声明"
                                selected=sel_douyin
                                account=acc_douyin
                            />
                            <PlatformCard
                                platform="kuaishou"
                                name="快手"
                                color="#FF5000"
                                note="支持定时 / 封面 / 合集"
                                selected=sel_kuaishou
                                account=acc_kuaishou
                            />
                            <PlatformCard
                                platform="tencent"
                                name="视频号"
                                color="#07C160"
                                note="支持定时 / 双封面 / 合集 / 短标题"
                                selected=sel_tencent
                                account=acc_tencent
                            />
                            <PlatformCard
                                platform="weibo"
                                name="微博"
                                color="#E6162D"
                                note="标题 ≤ 30 字 / 封面 < 5MB / 暂不支持定时"
                                selected=sel_weibo
                                account=acc_weibo
                            />
                        </div>
                        <div class="submit-area">
                            {move || {
                                let over = title.get().chars().count() > 30;
                                if over && (sel_weibo.get() || sel_douyin.get()) {
                                    Some(view! { <div class="warn-text">"当前标题超过 30 字，抖音/微博将无法提交"</div> })
                                } else {
                                    None
                                }
                            }}
                            <button class="btn btn-primary btn-lg" disabled=move || submitting.get() on:click=submit>
                                {move || {
                                    if submitting.get() {
                                        "正在提交…".to_string()
                                    } else {
                                        format!("一键发布到 {} 个平台", selected_count())
                                    }
                                }}
                            </button>
                            <div class="submit-hint">"任务将在后台按顺序执行；发布前请确认账号登录态有效"</div>
                        </div>
                    </section>
                </div>
            </div>
        </div>
    }
}

// ---------------------------------------------------------------------------
// 账号管理
// ---------------------------------------------------------------------------
#[component]
fn AccountsView() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    view! {
        <div class="page">
            <div class="page-head">
                <div>
                    <h2>"账号管理"</h2>
                    <p>"扫码登录一次，登录态以 Keychain + AES-GCM 加密保存在本机；失效后可重新检测或登录。"</p>
                </div>
                <button class="btn btn-ghost" on:click=move |_| refresh_accounts(ctx)>"刷新"</button>
            </div>
            <div class="account-grid">
                <For
                    each=move || ctx.platforms.get()
                    key=|p| p.id.clone()
                    children=|p| view! { <AccountPlatformCard platform=p /> }
                />
            </div>
            <QrModal />
        </div>
    }
}

#[component]
fn AccountPlatformCard(platform: PlatformInfo) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let adding = RwSignal::new(false);

    let pid_btn = platform.id.clone();
    let on_add = move |_| {
        if adding.get_untracked() {
            return;
        }
        adding.set(true);
        let pid = pid_btn.clone();
        spawn_local(async move {
            match start_login(&pid).await {
                Ok(ticket) => {
                    ctx.login.set(Some(ticket));
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
            adding.set(false);
        });
    };

    let pid_list = platform.id.clone();
    view! {
        <section class="card account-card">
            <div class="account-card-head">
                <div class="account-platform">
                    <span class="color-dot" style=format!("background:{}", platform.color)></span>
                    <span class="account-platform-name">{platform.name.clone()}</span>
                </div>
                <button class="btn btn-primary btn-sm" disabled=move || adding.get() on:click=on_add>
                    {move || if adding.get() { "启动中…" } else { "+ 扫码添加账号" }}
                </button>
            </div>
            <p class="account-hint">{platform.login_hint.clone()}</p>
            <div class="account-list">
                {move || {
                    let pid = pid_list.clone();
                    let list: Vec<Account> = ctx.accounts.get().into_iter().filter(|a| a.platform == pid_list).collect();
                    if list.is_empty() {
                        view! { <div class="empty-inline">"还没有账号，点击右上角按钮扫码添加"</div> }.into_any()
                    } else {
                        view! {
                            <For
                                each={move || ctx.accounts.get().into_iter().filter(|a| a.platform == pid).collect::<Vec<_>>()}
                                key=|a| (a.id.clone(), a.status.clone(), a.has_cookie, a.updated_at.clone())
                                children={|a| view! { <AccountRow account=a /> }}
                            />
                        }.into_any()
                    }
                }}
            </div>
        </section>
    }
}

#[component]
fn AccountRow(account: Account) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let id_check = account.id.clone();
    let id_delete = account.id.clone();
    let status_class = account_status_class(&account.status);

    let on_check = move |_| {
        let id = id_check.clone();
        spawn_local(async move {
            match check_account(&id).await {
                Ok(updated) => {
                    let ok = updated.status == "valid";
                    show_toast(
                        &ctx,
                        if ok { "success" } else { "error" },
                        &format!(
                            "{}：{}",
                            updated.account_name,
                            account_status_label(&updated.status)
                        ),
                    );
                    if let Ok(list) = fetch_accounts().await {
                        ctx.accounts.set(list);
                    }
                }
                Err(e) => show_toast(&ctx, "error", &e),
            }
        });
    };
    let name_for_delete = account.account_name.clone();
    let on_delete = move |_| {
        let id = id_delete.clone();
        let name = name_for_delete.clone();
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
        <div class="account-row">
            <div class="account-info">
                <div class="account-name-row">
                    <span class="account-name">{account.account_name.clone()}</span>
                    <span class=status_class>{account_status_label(&account.status)}</span>
                </div>
                <div class="account-sub">
                    {match &account.last_checked_at {
                        Some(t) => format!("最近检测：{}", short_time(t)),
                        None => "尚未检测登录态".to_string(),
                    }}
                </div>
            </div>
            <div class="account-actions">
                <button class="btn btn-ghost btn-sm" on:click=on_check>"检测"</button>
                <button class="btn btn-ghost btn-sm danger" on:click=on_delete>"删除"</button>
            </div>
        </div>
    }
}

#[component]
fn QrModal() -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let close = move |_| {
        if let Some(t) = ctx.login.get_untracked() {
            if !matches!(t.status.as_str(), "success" | "failed" | "cancelled") {
                spawn_local(async move {
                    let _ = login_cancel(&t.login_id).await;
                });
            }
        }
        ctx.login.set(None);
    };
    view! {
        {move || {
            ctx.login.get().map(|t| {
                let is_failed = t.status == "failed";
                let is_cancelled = t.status == "cancelled";
                let status_text = login_status_label(&t.status);
                let status_class = format!("badge login-{}", t.status);
                let platform = platform_label(&t.platform).to_string();
                let tip = match t.platform.as_str() {
                    "douyin" => "打开抖音 App → 扫一扫；若触发短信验证，请留意手机短信。",
                    "kuaishou" => "打开快手 App → 扫一扫，在手机上确认登录。",
                    "tencent" => "打开微信 → 扫一扫，在手机上确认登录视频号助手。",
                    "weibo" => "打开微博 App → 扫一扫，在手机上确认登录。",
                    _ => "请使用对应平台 App 扫码登录。",
                };
                view! {
                    <div class="modal-mask">
                        <div class="modal">
                            <div class="modal-head">
                                <div>
                                    <div class="modal-title">{format!("登录{platform}")}</div>
                                    <div class="modal-sub">{format!("本地账号别名：{}", t.account_name)}</div>
                                </div>
                                <button class="icon-btn" on:click=close>"✕"</button>
                            </div>
                            <div class="qr-area">
                                {if let Some(src) = t.qr_data_url.clone() {
                                    view! { <img class="qr-img" src=src alt="登录二维码" /> }.into_any()
                                } else if is_failed || is_cancelled {
                                    view! { <div class="qr-placeholder error">"✕"</div> }.into_any()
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
                                <span class=status_class>{status_text}</span>
                                <span class="qr-message">{t.message.clone()}</span>
                            </div>
                            <div class="progress">
                                <div class="progress-bar" style=format!("width:{}%", t.progress.clamp(0, 100))></div>
                            </div>
                            <div class="modal-tip">{tip}</div>
                            <div class="modal-actions">
                                <button class="btn btn-ghost" on:click=close>
                                    {if is_failed || is_cancelled { "关闭" } else { "取消登录" }}
                                </button>
                            </div>
                        </div>
                    </div>
                }
            })
        }}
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
        <div class="page">
            <div class="page-head">
                <div>
                    <h2>"任务中心"</h2>
                    <p>"发布任务按提交顺序依次执行；支持取消、重试与历史回看。"</p>
                </div>
                <button class="btn btn-ghost" on:click=move |_| refresh_tasks(ctx)>"刷新"</button>
            </div>
            <div class="tabs">
                <button class:active=move || tab.get() == "all" on:click=move |_| tab.set("all")>"全部任务"</button>
                <button class:active=move || tab.get() == "history" on:click=move |_| tab.set("history")>"发布历史"</button>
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
                                key=|t| (t.id.clone(), t.status.clone(), t.progress, t.updated_at.clone(), t.message.clone())
                                children=|t| view! { <TaskRow task=t /> }
                            />
                        }.into_any()
                    }
                }}
            </div>
        </div>
    }
}

#[component]
fn TaskRow(task: Task) -> impl IntoView {
    let ctx = expect_context::<AppCtx>();
    let can_cancel = matches!(task.status.as_str(), "queued" | "running");
    let can_retry = matches!(task.status.as_str(), "failed" | "cancelled");
    let status_class = task_status_class(&task.status);
    let status_text = task_status_label(&task.status);
    let result_pretty = task
        .result
        .as_ref()
        .filter(|v| !v.is_null())
        .map(|v| serde_json::to_string_pretty(v).unwrap_or_default());

    let id_cancel = task.id.clone();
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
    let id_retry = task.id.clone();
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

    view! {
        <div class="task-card">
            <div class="task-main">
                <div class="task-line1">
                    <span class="color-dot" style=format!("background:{}", platform_color(&task.platform))></span>
                    <span class="task-platform">{platform_label(&task.platform)}</span>
                    <span class="task-title">{task.title.clone()}</span>
                    <span class=status_class>{status_text}</span>
                </div>
                <div class="task-meta">
                    <span>{format!("账号：{}", task.account_name)}</span>
                    <span>"·"</span>
                    <span>{format!("任务 {}", task.id)}</span>
                    <span>"·"</span>
                    <span>{format!("更新于 {}", short_time(&task.updated_at))}</span>
                </div>
                <div class="task-msg">{task.message.clone()}</div>
                <div class="progress thin">
                    <div class="progress-bar" style=format!("width:{}%", task.progress.clamp(0, 100))></div>
                </div>
                {result_pretty.map(|pretty| view! {
                    <details class="task-result">
                        <summary>"查看结果数据"</summary>
                        <pre>{pretty}</pre>
                    </details>
                })}
            </div>
            <div class="task-actions">
                {can_cancel.then(|| view! {
                    <button class="btn btn-ghost btn-sm" on:click=on_cancel.clone()>"取消"</button>
                })}
                {can_retry.then(|| view! {
                    <button class="btn btn-ghost btn-sm" on:click=on_retry.clone()>"重试"</button>
                })}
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
            <div class="page-head">
                <div>
                    <h2>"设置"</h2>
                    <p>"第一版只包含视频发布与 MCP 能力；真实平台发布前请先用测试账号完成实发验收。"</p>
                </div>
            </div>

            <div class="settings-grid">
                <section class="card">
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
                            <div class="setting-desc">"真实模式下不显示 Chromium 窗口；遇到需要人工查看页面时可关闭。"</div>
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
                    <p class="setting-desc">"在支持 stdio 的 MCP 客户端配置下面这段即可获得 8 个工具：platform_list、account_list、account_check、video_publish、task_list、task_get、task_cancel、publish_history。"</p>
                    <pre class="code-block">{mcp_snippet}</pre>
                    <div class="setting-desc">"提示：登录扫码仍在桌面端「账号管理」完成；MCP 负责账号查询、发布任务与状态跟踪。"</div>
                </section>

                <section class="card">
                    <div class="card-title">"关于"</div>
                    <p class="setting-desc">"融媒发布台 v0.1.0 · Tauri 2 + Leptos 0.8（Rust）+ Python worker（patchright）+ social-auto-upload 主线。"</p>
                    <p class="setting-desc">"数据与 Cookie 仅保存在本机；Cookie 使用 Keychain 主密钥 + AES-256-GCM 加密落盘。内部测试版本，未签名分发。"</p>
                </section>
            </div>
        </div>
    }
}
