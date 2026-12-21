use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::HashMap;
use wasm_bindgen::prelude::*;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = invoke, catch)]
    async fn tauri_invoke(cmd: &str, args: JsValue) -> Result<JsValue, JsValue>;

    #[wasm_bindgen(js_namespace = ["window", "__TAURI__", "core"], js_name = convertFileSrc)]
    fn tauri_convert_file_src(file_path: &str) -> String;
}

/// 将本地文件绝对路径转换为 WebView 可加载的 asset 协议 URL（需 Rust 侧先 allow_file）。
pub fn convert_file_src(path: &str) -> String {
    if path.trim().is_empty() {
        return String::new();
    }
    tauri_convert_file_src(path)
}

pub async fn invoke<T: DeserializeOwned>(cmd: &str, args: Value) -> Result<T, String> {
    let js_args = serde_wasm_bindgen::to_value(&args).map_err(|e| format!("参数序列化失败：{e}"))?;
    match tauri_invoke(cmd, js_args).await {
        Ok(value) => serde_wasm_bindgen::from_value(value).map_err(|e| format!("返回数据解析失败：{e}")),
        Err(err) => Err(js_error_message(err)),
    }
}

fn js_error_message(value: JsValue) -> String {
    if let Some(text) = value.as_string() {
        return text;
    }
    if let Some(obj) = value.dyn_ref::<js_sys::Object>() {
        if let Ok(msg) = js_sys::Reflect::get(obj, &JsValue::from_str("message")) {
            if let Some(text) = msg.as_string() {
                return text;
            }
        }
    }
    format!("{value:?}")
}

// ---------------------------------------------------------------------------
// 与 Rust models 对应的类型（camelCase）
// ---------------------------------------------------------------------------
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub label: String,
    pub value: String,
    pub note: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresetAction {
    pub content_declaration: String,
    pub video_type: Option<String>,
    pub is_original: Option<bool>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarationPresets {
    pub original: PresetAction,
    pub repost: PresetAction,
    pub ai: PresetAction,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PresetOverrides {
    #[serde(default)]
    pub original: HashMap<String, PresetAction>,
    #[serde(default)]
    pub repost: HashMap<String, PresetAction>,
    #[serde(default)]
    pub ai: HashMap<String, PresetAction>,
}

impl PresetOverrides {
    pub fn map(&self, kind: PresetKind) -> &HashMap<String, PresetAction> {
        match kind {
            PresetKind::Original => &self.original,
            PresetKind::Repost => &self.repost,
            PresetKind::Ai => &self.ai,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PresetKind {
    Original,
    Repost,
    Ai,
}

impl PresetKind {
    pub fn key(self) -> &'static str {
        match self {
            PresetKind::Original => "original",
            PresetKind::Repost => "repost",
            PresetKind::Ai => "ai",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            PresetKind::Original => "原创",
            PresetKind::Repost => "转载",
            PresetKind::Ai => "AI 生成",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeclarationMeta {
    pub label: String,
    pub options: Vec<SelectOption>,
    pub default_value: String,
    pub required: bool,
    pub supports_video_type: bool,
    pub video_type_options: Vec<SelectOption>,
    pub default_video_type: Option<String>,
    pub supports_original: bool,
    pub original_categories: Vec<String>,
    pub supports_extra_statement: bool,
    pub extra_statement_options: Vec<SelectOption>,
    pub supports_repost_source: bool,
    pub supports_shoot_info: bool,
    pub presets: DeclarationPresets,
    pub note: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformInfo {
    pub id: String,
    pub name: String,
    pub color: String,
    pub supports_schedule: bool,
    pub title_max_chars: Option<usize>,
    pub supports_tags: bool,
    pub supports_cover: bool,
    pub supports_dual_cover: bool,
    pub supports_collection: bool,
    pub cover_required: bool,
    pub login_hint: String,
    pub notes: String,
    pub fields: Vec<String>,
    pub declaration: DeclarationMeta,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub platform: String,
    pub account_name: String,
    pub nickname: String,
    pub status: String,
    pub cookie_file: Option<String>,
    pub has_cookie: bool,
    pub last_checked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub platform: String,
    pub account_id: String,
    pub account_name: String,
    pub title: String,
    pub status: String,
    pub progress: i64,
    pub message: String,
    pub payload: Option<Value>,
    pub result: Option<Value>,
    pub awaiting_input: Option<String>,
    #[serde(default)]
    pub heartbeat_at: Option<String>,
    #[serde(default)]
    pub publish_state: Option<String>,
    #[serde(default)]
    pub status_checked_at: Option<String>,
    #[serde(default)]
    pub status_checks: i64,
    #[serde(default)]
    pub status_next_check_at: Option<String>,
    #[serde(default)]
    pub status_fail_count: i64,
    #[serde(default)]
    pub batch_id: Option<String>,
    #[serde(default)]
    pub retry_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlatformWork {
    pub work_id: String,
    pub title: String,
    pub publish_time: String,
    pub url: Option<String>,
    pub cover_url: Option<String>,
    pub work_type: Option<String>,
    pub status: Option<String>,
    pub status_state: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoFrame {
    pub index: usize,
    pub time: f64,
    pub portrait_path: String,
    pub landscape_path: String,
    pub thumbnail: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VideoAnalysis {
    pub path: String,
    pub duration: f64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<VideoFrame>,
    pub poster: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub fake_mode: bool,
    pub headless: bool,
    pub max_history: i64,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            fake_mode: true,
            headless: true,
            max_history: 100,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedStatus {
    pub active: bool,
    pub platform: String,
    pub account_id: String,
    pub pending_login: bool,
    pub logged_in: bool,
    pub url: String,
    pub title: String,
    pub saved_now: bool,
    pub message: String,
}

impl Default for EmbeddedStatus {
    fn default() -> Self {
        Self {
            active: false,
            platform: String::new(),
            account_id: String::new(),
            pending_login: false,
            logged_in: false,
            url: String::new(),
            title: String::new(),
            saved_now: false,
            message: String::new(),
        }
    }
}


#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub name: String,
    pub payload: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified_at: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishResult {
    pub task_ids: Vec<String>,
}

pub async fn fetch_platforms() -> Result<Vec<PlatformInfo>, String> {
    invoke("platform_list", json!({})).await
}

pub async fn fetch_accounts() -> Result<Vec<Account>, String> {
    invoke("account_list", json!({})).await
}

pub async fn fetch_tasks(limit: i64) -> Result<Vec<Task>, String> {
    invoke("task_list", json!({ "limit": limit })).await
}

pub async fn fetch_history(limit: i64) -> Result<Vec<Task>, String> {
    invoke("history_list", json!({ "limit": limit })).await
}

pub async fn fetch_settings() -> Result<Settings, String> {
    invoke("settings_get", json!({})).await
}

pub async fn fetch_preset_overrides() -> Result<PresetOverrides, String> {
    invoke("preset_overrides_get", json!({})).await
}

pub async fn save_preset_override(
    kind: &str,
    actions: &HashMap<String, PresetAction>,
) -> Result<PresetOverrides, String> {
    invoke(
        "preset_override_save",
        json!({ "kind": kind, "actions": actions }),
    )
    .await
}

pub async fn reset_preset_override(kind: &str) -> Result<PresetOverrides, String> {
    invoke("preset_override_reset", json!({ "kind": kind })).await
}

pub async fn update_settings(settings: &Settings) -> Result<Settings, String> {
    invoke("settings_update", json!({ "settings": settings })).await
}

pub async fn fetch_app_info() -> Result<Value, String> {
    invoke("app_info", json!({})).await
}

pub async fn worker_ping() -> Result<Value, String> {
    invoke("worker_ping", json!({})).await
}

pub async fn pick_file(kind: &str) -> Result<Option<String>, String> {
    invoke("pick_file", json!({ "kind": kind })).await
}

pub async fn check_account(id: &str) -> Result<Account, String> {
    invoke("account_check", json!({ "id": id })).await
}

pub async fn delete_account(id: &str) -> Result<(), String> {
    invoke("account_delete", json!({ "id": id })).await
}

pub async fn submit_publish(request: Value) -> Result<PublishResult, String> {
    invoke("publish_submit", json!({ "request": request })).await
}

pub async fn cancel_task(id: &str) -> Result<Task, String> {
    invoke("task_cancel", json!({ "id": id })).await
}

pub async fn retry_task(id: &str) -> Result<Task, String> {
    invoke("task_retry", json!({ "id": id })).await
}

pub async fn submit_sms_code(id: &str, code: &str) -> Result<Task, String> {
    invoke("task_submit_sms_code", json!({ "id": id, "code": code })).await
}

pub async fn analyze_video(path: &str) -> Result<VideoAnalysis, String> {
    invoke("video_analyze", json!({ "path": path })).await
}

pub async fn allow_asset_file(path: &str) -> Result<(), String> {
    invoke("allow_asset_file", json!({ "path": path })).await
}

pub async fn refresh_task_status(id: &str) -> Result<Task, String> {
    invoke("task_refresh_status", json!({ "id": id })).await
}

pub async fn auto_refresh_status_once() -> Result<Option<Task>, String> {
    invoke("task_auto_refresh_once", json!({})).await
}

pub async fn fetch_task_log_tail(id: &str, max_lines: Option<usize>) -> Result<String, String> {
    invoke(
        "task_log_tail",
        json!({ "id": id, "maxLines": max_lines }),
    )
    .await
}

pub async fn fetch_drafts() -> Result<Vec<Draft>, String> {
    invoke("draft_list", json!({})).await
}

pub async fn save_draft(id: Option<&str>, name: &str, payload: Value) -> Result<Draft, String> {
    invoke("draft_save", json!({ "input": { "id": id, "name": name, "payload": payload } })).await
}

pub async fn delete_draft(id: &str) -> Result<(), String> {
    invoke("draft_delete", json!({ "id": id })).await
}

pub async fn open_data_subdir(kind: &str) -> Result<String, String> {
    invoke("open_data_subdir", json!({ "kind": kind })).await
}

pub async fn backup_database() -> Result<String, String> {
    invoke("backup_database", json!({})).await
}

pub async fn fetch_backups() -> Result<Vec<BackupInfo>, String> {
    invoke("list_backups", json!({})).await
}

pub async fn restore_database(path: &str) -> Result<String, String> {
    invoke("restore_database", json!({ "path": path })).await
}

pub async fn cleanup_rebuildable_cache() -> Result<usize, String> {
    invoke("cleanup_rebuildable_cache", json!({})).await
}

pub async fn fetch_works(platform: &str, account_id: &str) -> Result<Vec<PlatformWork>, String> {
    invoke("works_list", json!({ "platform": platform, "accountId": account_id })).await
}

pub async fn embedded_open(
    platform: &str,
    account_id: Option<&str>,
    fresh_login: bool,
    bounds: &EmbeddedBounds,
) -> Result<EmbeddedStatus, String> {
    invoke(
        "embedded_open",
        json!({
            "platform": platform,
            "accountId": account_id,
            "freshLogin": fresh_login,
            "bounds": bounds,
        }),
    )
    .await
}

pub async fn embedded_status() -> Result<EmbeddedStatus, String> {
    invoke("embedded_status", json!({})).await
}

pub async fn embedded_set_bounds(bounds: &EmbeddedBounds) -> Result<(), String> {
    invoke("embedded_set_bounds", json!({ "bounds": bounds })).await
}

pub async fn embedded_action(action: &str) -> Result<(), String> {
    invoke("embedded_action", json!({ "action": action })).await
}

pub async fn embedded_close() -> Result<(), String> {
    invoke("embedded_close", json!({})).await
}

pub async fn delete_work(
    platform: &str,
    account_id: &str,
    work_id: &str,
    title: &str,
) -> Result<Value, String> {
    invoke(
        "work_delete",
        json!({ "platform": platform, "accountId": account_id, "workId": work_id, "title": title }),
    )
    .await
}
