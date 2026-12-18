use serde::{Deserialize, Serialize};
use serde_json::Value;

/// 平台能力与字段约束（同时用于前端渲染和 MCP 自描述）。
#[derive(Debug, Clone, Serialize, Deserialize)]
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
    pub login_hint: String,
    pub notes: String,
    pub fields: Vec<String>,
}

pub fn platform_list() -> Vec<PlatformInfo> {
    vec![
        PlatformInfo {
            id: "douyin".into(),
            name: "抖音".into(),
            color: "#161823".into(),
            supports_schedule: true,
            title_max_chars: Some(30),
            supports_tags: true,
            supports_cover: true,
            supports_dual_cover: true,
            supports_collection: true,
            login_hint: "打开抖音创作者中心，使用抖音 App 扫码登录".into(),
            notes: "标题建议不超过 30 字；支持 4:3 横版与 3:4 竖版双封面；发布时可能触发短信二次验证。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "schedule".into(),
                "coverPortrait".into(),
                "coverLandscape".into(),
                "collection".into(),
                "declaration".into(),
            ],
        },
        PlatformInfo {
            id: "kuaishou".into(),
            name: "快手".into(),
            color: "#FF5000".into(),
            supports_schedule: true,
            title_max_chars: None,
            supports_tags: true,
            supports_cover: true,
            supports_dual_cover: false,
            supports_collection: true,
            login_hint: "打开快手创作者平台，使用快手 App 扫码登录".into(),
            notes: "支持标题、简介、话题、封面与定时发布；合集必须已在平台侧存在。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "schedule".into(),
                "coverPortrait".into(),
                "collection".into(),
            ],
        },
        PlatformInfo {
            id: "tencent".into(),
            name: "视频号".into(),
            color: "#07C160".into(),
            supports_schedule: true,
            title_max_chars: None,
            supports_tags: true,
            supports_cover: true,
            supports_dual_cover: true,
            supports_collection: true,
            login_hint: "打开视频号助手，使用微信扫码登录".into(),
            notes: "支持 4:3 横版与 3:4 竖版双封面、合集、短标题与草稿；登录依赖微信扫码。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "schedule".into(),
                "coverPortrait".into(),
                "coverLandscape".into(),
                "shortTitle".into(),
                "category".into(),
                "collection".into(),
                "draft".into(),
            ],
        },
        PlatformInfo {
            id: "weibo".into(),
            name: "微博".into(),
            color: "#E6162D".into(),
            supports_schedule: false,
            title_max_chars: Some(30),
            supports_tags: true,
            supports_cover: true,
            supports_dual_cover: false,
            supports_collection: false,
            login_hint: "打开微博登录页，使用微博 App 扫码登录".into(),
            notes: "视频标题最多 30 个字；封面图片建议小于 5MB；当前主线实现不支持定时发布。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "coverPortrait".into(),
            ],
        },
    ]
}

pub fn is_valid_platform(id: &str) -> bool {
    matches!(id, "douyin" | "kuaishou" | "tencent" | "weibo")
}

pub fn platform_name(id: &str) -> Option<&'static str> {
    match id {
        "douyin" => Some("抖音"),
        "kuaishou" => Some("快手"),
        "tencent" => Some("视频号"),
        "weibo" => Some("微博"),
        _ => None,
    }
}

pub fn supports_schedule(id: &str) -> bool {
    matches!(id, "douyin" | "kuaishou" | "tencent")
}

pub fn title_limit(id: &str) -> Option<usize> {
    match id {
        "douyin" | "weibo" => Some(30),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    pub id: String,
    pub platform: String,
    pub account_name: String,
    pub nickname: String,
    /// valid | invalid | unknown | checking
    pub status: String,
    pub cookie_file: Option<String>,
    pub has_cookie: bool,
    pub last_checked_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub platform: String,
    pub account_id: String,
    pub account_name: String,
    pub title: String,
    /// queued | running | success | failed | cancelled
    pub status: String,
    pub progress: i64,
    pub message: String,
    pub payload: Option<Value>,
    pub result: Option<Value>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct PublishItem {
    pub platform: String,
    pub account_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub desc: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub schedule: Option<String>,
    #[serde(default)]
    pub cover: Option<String>,
    #[serde(default)]
    pub cover_portrait: Option<String>,
    #[serde(default)]
    pub cover_landscape: Option<String>,
    #[serde(default)]
    pub collection: Option<String>,
    #[serde(default)]
    pub short_title: Option<String>,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub declaration: Option<String>,
    #[serde(default)]
    pub draft: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishRequest {
    #[serde(default)]
    pub video_path: String,
    #[serde(default)]
    pub items: Vec<PublishItem>,
    #[serde(default = "default_true")]
    pub auto_start: bool,
}

impl Default for PublishRequest {
    fn default() -> Self {
        Self {
            video_path: String::new(),
            items: Vec::new(),
            auto_start: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishResult {
    pub task_ids: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Settings {
    pub fake_mode: bool,
    pub headless: bool,
    pub max_history: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoginTicket {
    pub login_id: String,
    pub platform: String,
    pub account_name: String,
    pub account_id: Option<String>,
    /// starting | waiting_scan | scanned | success | failed | cancelled
    pub status: String,
    pub message: String,
    pub qr_data_url: Option<String>,
    pub progress: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Draft {
    pub id: String,
    pub name: String,
    pub payload: Value,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct DraftInput {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub payload: Value,
}
