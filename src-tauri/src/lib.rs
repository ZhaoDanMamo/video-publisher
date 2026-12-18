pub mod core;
pub mod crypto;
pub mod db;
pub mod embedded;
pub mod error;
pub mod mcp;
pub mod models;
pub mod worker;

use crate::core::Core;
use crate::embedded::EmbeddedState;
use crate::error::{AppError, AppResult};
use crate::models::*;
use serde_json::Value;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use tauri::Manager;
use tauri_plugin_dialog::DialogExt;

/// 默认应用数据目录：
/// 1) 环境变量 VIDEO_PUBLISHER_DATA_DIR 优先；
/// 2) 开发/隔离模式（可执行文件位于项目内）自动使用 `<项目>/.cache/dev-data`，不写全局目录；
/// 3) 独立安装包（脱离项目目录）回退到 macOS 标准目录
///    ~/Library/Application Support/com.videopublisher.app。
pub fn default_data_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("VIDEO_PUBLISHER_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    if let Some(root) = crate::worker::find_project_root() {
        return root.join(".cache/dev-data");
    }
    let home = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join("Library/Application Support/com.videopublisher.app")
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------
#[tauri::command]
fn platform_list() -> Vec<PlatformInfo> {
    #[cfg(debug_assertions)]
    eprintln!("[cmd] platform_list invoked from frontend");
    models::platform_list()
}

#[tauri::command]
fn account_list(state: tauri::State<'_, Arc<Core>>) -> AppResult<Vec<Account>> {
    state.list_accounts()
}

#[tauri::command]
fn account_login_start(
    state: tauri::State<'_, Arc<Core>>,
    platform: String,
    account_name: Option<String>,
) -> AppResult<LoginTicket> {
    state.inner().login_start(&platform, account_name)
}

#[tauri::command]
fn account_login_status(state: tauri::State<'_, Arc<Core>>, login_id: String) -> AppResult<LoginTicket> {
    state.login_status(&login_id)
}

#[tauri::command]
fn account_login_cancel(state: tauri::State<'_, Arc<Core>>, login_id: String) -> AppResult<LoginTicket> {
    state.login_cancel(&login_id)
}

#[tauri::command]
async fn account_check(state: tauri::State<'_, Arc<Core>>, id: String) -> AppResult<Account> {
    let core = Arc::clone(state.inner());
    core.account_check(&id).await
}

#[tauri::command]
async fn account_delete(
    app: tauri::AppHandle,
    embedded_state: tauri::State<'_, EmbeddedState>,
    state: tauri::State<'_, Arc<Core>>,
    id: String,
) -> AppResult<()> {
    let core = Arc::clone(state.inner());
    let platform = core.get_account(&id).ok().map(|a| a.platform);
    embedded::close_if_account(&app, &embedded_state, &id);
    core.delete_account(&id)?;
    if let Some(platform) = platform {
        embedded::remove_profile(&app, &platform, &id).await;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// 账号矩阵内嵌浏览器（真实子 WebView）
// ---------------------------------------------------------------------------
#[tauri::command]
async fn embedded_open(
    app: tauri::AppHandle,
    embedded_state: tauri::State<'_, EmbeddedState>,
    state: tauri::State<'_, Arc<Core>>,
    platform: String,
    account_id: Option<String>,
    fresh_login: bool,
    bounds: EmbeddedBounds,
) -> AppResult<EmbeddedStatus> {
    let core = Arc::clone(state.inner());
    embedded::open(
        &app,
        &core,
        &embedded_state,
        &platform,
        account_id,
        fresh_login,
        bounds,
    )
    .await
}

#[tauri::command]
async fn embedded_status(
    app: tauri::AppHandle,
    embedded_state: tauri::State<'_, EmbeddedState>,
    state: tauri::State<'_, Arc<Core>>,
) -> AppResult<EmbeddedStatus> {
    let core = Arc::clone(state.inner());
    embedded::status(&app, &core, &embedded_state).await
}

#[tauri::command]
async fn embedded_set_bounds(
    app: tauri::AppHandle,
    embedded_state: tauri::State<'_, EmbeddedState>,
    bounds: EmbeddedBounds,
) -> AppResult<()> {
    embedded::set_bounds(&app, &embedded_state, bounds).await
}

#[tauri::command]
fn embedded_action(
    app: tauri::AppHandle,
    embedded_state: tauri::State<'_, EmbeddedState>,
    action: String,
) -> AppResult<()> {
    embedded::action(&app, &embedded_state, &action)
}

#[tauri::command]
async fn embedded_close(
    app: tauri::AppHandle,
    embedded_state: tauri::State<'_, EmbeddedState>,
    state: tauri::State<'_, Arc<Core>>,
) -> AppResult<()> {
    let core = Arc::clone(state.inner());
    embedded::close(&app, &core, &embedded_state).await
}

// 注意：凡内部调用 `Core::spawn_task`（依赖 Tokio runtime 上下文）的命令必须是 async fn，
// 否则 Tauri 会在主线程同步执行，`tokio::spawn` 会 panic 导致应用崩溃。
#[tauri::command]
async fn publish_submit(state: tauri::State<'_, Arc<Core>>, request: PublishRequest) -> AppResult<PublishResult> {
    let core = Arc::clone(state.inner());
    core.publish_submit(request)
}

#[tauri::command]
fn task_list(state: tauri::State<'_, Arc<Core>>, limit: Option<i64>) -> AppResult<Vec<Task>> {
    state.task_list(limit)
}

#[tauri::command]
fn history_list(state: tauri::State<'_, Arc<Core>>, limit: Option<i64>) -> AppResult<Vec<Task>> {
    state.history_list(limit)
}

#[tauri::command]
fn task_get(state: tauri::State<'_, Arc<Core>>, id: String) -> AppResult<Task> {
    state.task_get(&id)
}

#[tauri::command]
fn task_cancel(state: tauri::State<'_, Arc<Core>>, id: String) -> AppResult<Task> {
    state.task_cancel(&id)
}

#[tauri::command]
async fn task_retry(state: tauri::State<'_, Arc<Core>>, id: String) -> AppResult<Task> {
    let core = Arc::clone(state.inner());
    core.task_retry(&id)
}

#[tauri::command]
fn task_submit_sms_code(state: tauri::State<'_, Arc<Core>>, id: String, code: String) -> AppResult<Task> {
    state.inner().task_submit_sms_code(&id, &code)
}

#[tauri::command]
async fn task_refresh_status(state: tauri::State<'_, Arc<Core>>, id: String) -> AppResult<Task> {
    let core = Arc::clone(state.inner());
    core.task_refresh_status(&id).await
}

#[tauri::command]
async fn works_list(
    state: tauri::State<'_, Arc<Core>>,
    platform: String,
    account_id: String,
) -> AppResult<Vec<PlatformWork>> {
    let core = Arc::clone(state.inner());
    core.works_list(&platform, &account_id).await
}

#[tauri::command]
async fn work_delete(
    state: tauri::State<'_, Arc<Core>>,
    platform: String,
    account_id: String,
    work_id: String,
    title: String,
) -> AppResult<Value> {
    let core = Arc::clone(state.inner());
    core.work_delete(&platform, &account_id, &work_id, &title).await
}

#[tauri::command]
fn preset_overrides_get(state: tauri::State<'_, Arc<Core>>) -> AppResult<PresetOverrides> {
    state.get_preset_overrides()
}

#[tauri::command]
fn preset_override_save(
    state: tauri::State<'_, Arc<Core>>,
    kind: String,
    actions: HashMap<String, PresetAction>,
) -> AppResult<PresetOverrides> {
    state.save_preset_override(&kind, actions)
}

#[tauri::command]
fn preset_override_reset(
    state: tauri::State<'_, Arc<Core>>,
    kind: String,
) -> AppResult<PresetOverrides> {
    state.reset_preset_override(&kind)
}

#[tauri::command]
fn settings_get(state: tauri::State<'_, Arc<Core>>) -> AppResult<Settings> {
    state.get_settings()
}

#[tauri::command]
fn settings_update(state: tauri::State<'_, Arc<Core>>, settings: Settings) -> AppResult<Settings> {
    state.update_settings(settings)
}

#[tauri::command]
async fn worker_ping(state: tauri::State<'_, Arc<Core>>) -> AppResult<Value> {
    let core = Arc::clone(state.inner());
    core.worker_ping().await
}

#[tauri::command]
fn app_info(state: tauri::State<'_, Arc<Core>>) -> AppResult<Value> {
    #[cfg(debug_assertions)]
    eprintln!("[cmd] app_info invoked from frontend");
    Ok(state.app_info())
}

#[tauri::command]
fn draft_list(state: tauri::State<'_, Arc<Core>>) -> AppResult<Vec<Draft>> {
    state.list_drafts()
}

#[tauri::command]
fn draft_save(state: tauri::State<'_, Arc<Core>>, input: DraftInput) -> AppResult<Draft> {
    state.save_draft(input)
}

#[tauri::command]
fn draft_delete(state: tauri::State<'_, Arc<Core>>, id: String) -> AppResult<()> {
    state.delete_draft(&id)
}

#[tauri::command]
async fn pick_file(app: tauri::AppHandle, kind: Option<String>) -> AppResult<Option<String>> {
    let title = match kind.as_deref() {
        Some("image") => "选择图片文件",
        Some("video") => "选择视频文件",
        _ => "选择文件",
    };
    let picked = app.dialog().file().set_title(title).blocking_pick_file();
    match picked {
        Some(fp) => match fp.into_path() {
            Ok(path) => Ok(Some(path.to_string_lossy().to_string())),
            Err(e) => Err(AppError::Msg(format!("无法解析文件路径：{e}"))),
        },
        None => Ok(None),
    }
}

/// 分析本地视频：返回时长/分辨率与候选封面帧，并授权 WebView 通过 asset 协议播放该视频。
#[tauri::command]
async fn video_analyze(
    app: tauri::AppHandle,
    state: tauri::State<'_, Arc<Core>>,
    path: String,
) -> AppResult<VideoAnalysis> {
    let path = path.trim().to_string();
    if !std::path::Path::new(&path).is_file() {
        return Err(AppError::Msg(format!("视频文件不存在：{path}")));
    }
    // asset 协议校验时会对路径做 canonicalize，这里用同样的真实路径授权，避免符号链接导致 403
    let canonical = std::fs::canonicalize(&path).unwrap_or_else(|_| std::path::PathBuf::from(&path));
    app.asset_protocol_scope()
        .allow_file(&canonical)
        .map_err(|e| AppError::Msg(format!("无法授权预览本地视频：{e}")))?;
    let derived = state.inner().data_dir.join("derived_covers");
    let _ = std::fs::create_dir_all(&derived);
    let derived = std::fs::canonicalize(&derived).unwrap_or(derived);
    app.asset_protocol_scope()
        .allow_directory(&derived, true)
        .map_err(|e| AppError::Msg(format!("无法授权预览封面：{e}")))?;
    let core = Arc::clone(state.inner());
    let analyze_path = path.clone();
    let mut analysis = tokio::task::spawn_blocking(move || core.analyze_video(&analyze_path))
        .await
        .map_err(|e| AppError::Msg(format!("视频分析任务失败：{e}")))??;
    analysis.path = path;
    Ok(analysis)
}

/// 授权 WebView 通过 asset 协议预览用户手动选择的本地图片（封面）。
#[tauri::command]
fn allow_asset_file(app: tauri::AppHandle, path: String) -> AppResult<()> {
    let path = path.trim();
    if path.is_empty() {
        return Ok(());
    }
    let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| std::path::PathBuf::from(path));
    app.asset_protocol_scope()
        .allow_file(&canonical)
        .map_err(|e| AppError::Msg(format!("无法授权预览本地图片：{e}")))
}

pub fn run_app() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(|app| {
            let data_dir = default_data_dir();
            let core = Core::new(data_dir)?;
            app.manage(core);
            app.manage(EmbeddedState::default());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            platform_list,
            account_list,
            account_login_start,
            account_login_status,
            account_login_cancel,
            account_check,
            account_delete,
            embedded_open,
            embedded_status,
            embedded_set_bounds,
            embedded_action,
            embedded_close,
            publish_submit,
            task_list,
            history_list,
            task_get,
            task_cancel,
            task_retry,
            task_submit_sms_code,
            task_refresh_status,
            works_list,
            work_delete,
            preset_overrides_get,
            preset_override_save,
            preset_override_reset,
            settings_get,
            settings_update,
            worker_ping,
            app_info,
            draft_list,
            draft_save,
            draft_delete,
            pick_file,
            video_analyze,
            allow_asset_file,
        ])
        .run(tauri::generate_context!())
        .expect("error while running video-publisher");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn platform_list_has_exactly_four_platforms() {
        let list = models::platform_list();
        let ids: Vec<&str> = list.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, vec!["douyin", "kuaishou", "tencent", "weibo"]);
        assert_eq!(models::title_limit("weibo"), Some(30));
        assert!(!models::supports_schedule("weibo"));
    }
}
