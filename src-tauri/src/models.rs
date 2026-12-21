use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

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
    /// 平台发布页是否强制要求封面（目前微博为必填）。
    pub cover_required: bool,
    pub login_hint: String,
    pub notes: String,
    pub fields: Vec<String>,
    /// 作品类型 / 声明 / 标注相关字段的元数据与一键套用预设。
    pub declaration: DeclarationMeta,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SelectOption {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub note: Option<String>,
}

fn opt(value: &str) -> SelectOption {
    SelectOption {
        label: value.to_string(),
        value: value.to_string(),
        note: None,
    }
}

fn opt_note(value: &str, note: &str) -> SelectOption {
    SelectOption {
        label: value.to_string(),
        value: value.to_string(),
        note: Some(note.to_string()),
    }
}

/// “一键套用作品类型”时写入平台声明字段的动作。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresetAction {
    pub content_declaration: String,
    #[serde(default)]
    pub video_type: Option<String>,
    #[serde(default)]
    pub is_original: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeclarationPresets {
    /// 原创 / 自主创作
    pub original: PresetAction,
    /// 转载 / 素材来源于网络
    pub repost: PresetAction,
    /// AI 生成
    pub ai: PresetAction,
}

/// 用户为「原创 / 转载 / AI 生成」一键套用保存的自定义映射（按平台覆盖默认预设）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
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
    pub fn map(&self, kind: &str) -> Option<&HashMap<String, PresetAction>> {
        match kind {
            "original" => Some(&self.original),
            "repost" => Some(&self.repost),
            "ai" => Some(&self.ai),
            _ => None,
        }
    }

    pub fn map_mut(&mut self, kind: &str) -> Option<&mut HashMap<String, PresetAction>> {
        match kind {
            "original" => Some(&mut self.original),
            "repost" => Some(&mut self.repost),
            "ai" => Some(&mut self.ai),
            _ => None,
        }
    }

    pub fn get(&self, kind: &str, platform: &str) -> Option<&PresetAction> {
        self.map(kind)?.get(platform)
    }
}

pub fn is_valid_preset_kind(kind: &str) -> bool {
    matches!(kind, "original" | "repost" | "ai")
}

/// 平台在某套一键套用下的系统默认动作。
pub fn default_preset_action(platform: &str, kind: &str) -> Option<PresetAction> {
    let meta = declaration_meta(platform)?;
    Some(match kind {
        "original" => meta.presets.original,
        "repost" => meta.presets.repost,
        "ai" => meta.presets.ai,
        _ => return None,
    })
}

/// 校验并规范化用户自定义的一键套用动作（按平台真实字段）。
pub fn normalize_preset_action(platform: &str, mut action: PresetAction) -> Result<PresetAction, String> {
    let meta = declaration_meta(platform).ok_or_else(|| format!("不支持的平台：{platform}"))?;
    let label = platform_name(platform).unwrap_or(platform);
    action.content_declaration = action.content_declaration.trim().to_string();
    if !meta.options.iter().any(|o| o.value == action.content_declaration) {
        return Err(format!(
            "{label}：不支持的{}选项「{}」",
            meta.label, action.content_declaration
        ));
    }
    if meta.supports_video_type {
        let vt = action
            .video_type
            .take()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .or_else(|| meta.default_video_type.clone())
            .ok_or_else(|| format!("{label}：缺少视频类型"))?;
        if !meta.video_type_options.iter().any(|o| o.value == vt) {
            return Err(format!("{label}：不支持的视频类型「{vt}」"));
        }
        action.video_type = Some(vt);
    } else {
        action.video_type = None;
    }
    if meta.supports_original {
        action.is_original = Some(action.is_original.unwrap_or(false));
        if action.content_declaration == DECLARATION_CHANNELS_REPOST
            && action.is_original == Some(true)
        {
            return Err("视频号：视频标注为「内容为转载」时不能同时声明原创".into());
        }
    } else {
        action.is_original = None;
    }
    Ok(action)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeclarationMeta {
    /// 主字段名：抖音=自主声明；快手=作者声明；视频号=视频标注；微博=内容声明
    pub label: String,
    pub options: Vec<SelectOption>,
    pub default_value: String,
    pub required: bool,
    /// 微博：是否支持“视频类型（原创 / 二创 / 转载）”
    pub supports_video_type: bool,
    pub video_type_options: Vec<SelectOption>,
    pub default_video_type: Option<String>,
    /// 视频号：是否支持独立的“原创声明”开关
    pub supports_original: bool,
    /// 视频号：原创类型建议值（允许自由填写，以发布页为准）
    pub original_categories: Vec<String>,
    /// 微博：可选补充声明
    pub supports_extra_statement: bool,
    pub extra_statement_options: Vec<SelectOption>,
    /// 视频号：内容为转载时是否支持“转载来源”
    pub supports_repost_source: bool,
    /// 视频号：内容为自行拍摄时是否需要“拍摄时间 + 拍摄地点”
    pub supports_shoot_info: bool,
    pub presets: DeclarationPresets,
    pub note: String,
}

pub const DECLARATION_KS_NONE: &str = "内容无需添加声明";
pub const DECLARATION_DY_NONE: &str = "无需添加自主声明";
pub const DECLARATION_CHANNELS_NONE: &str = "无需标注";
pub const DECLARATION_CHANNELS_REPOST: &str = "内容为转载";
pub const DECLARATION_CHANNELS_SELF_SHOOT: &str = "内容为自行拍摄";
pub const DECLARATION_WEIBO_NONE: &str = "内容无需标注";
pub const WEIBO_VIDEO_TYPES: [&str; 3] = ["原创", "二创", "转载"];

fn preset(content: &str, video_type: Option<&str>, is_original: Option<bool>) -> PresetAction {
    PresetAction {
        content_declaration: content.to_string(),
        video_type: video_type.map(|s| s.to_string()),
        is_original,
    }
}

/// 四平台“作品类型 / 声明 / 标注”元数据（与 worker 的真实发布页自动化选项保持一致）。
pub fn declaration_meta(platform: &str) -> Option<DeclarationMeta> {
    match platform {
        "douyin" => Some(DeclarationMeta {
            label: "自主声明".into(),
            options: vec![
                opt_note(DECLARATION_DY_NONE, "不添加任何自主声明（默认）"),
                opt_note("内容由AI生成", "含 AI 生成合成内容时请如实选择"),
                opt_note("内容为转载信息", "转载他人内容时选择"),
                opt("内容为个人观点或见解"),
                opt("内容含营销推广信息"),
                opt("虚构演绎，仅供娱乐"),
            ],
            default_value: DECLARATION_DY_NONE.into(),
            required: true,
            supports_video_type: false,
            video_type_options: vec![],
            default_video_type: None,
            supports_original: false,
            original_categories: vec![],
            supports_extra_statement: false,
            extra_statement_options: vec![],
            supports_repost_source: false,
            supports_shoot_info: false,
            presets: DeclarationPresets {
                original: preset(DECLARATION_DY_NONE, None, None),
                repost: preset("内容为转载信息", None, None),
                ai: preset("内容由AI生成", None, None),
            },
            note: "抖音发布页「添加自主声明」为单选；界面始终会向发布页提交一个声明值，不会隐式默认成 AI 声明。".into(),
        }),
        "kuaishou" => Some(DeclarationMeta {
            label: "作者声明".into(),
            options: vec![
                opt_note(DECLARATION_KS_NONE, "不设置作者声明（默认，自动化直接跳过）"),
                opt_note("内容为AI生成", "含 AI 生成合成内容时请如实选择"),
                opt("演绎情节，仅供娱乐"),
                opt("个人观点，仅供参考"),
                opt_note("素材来源于网络", "素材来自网络 / 转载时选择"),
            ],
            default_value: DECLARATION_KS_NONE.into(),
            required: true,
            supports_video_type: false,
            video_type_options: vec![],
            default_video_type: None,
            supports_original: false,
            original_categories: vec![],
            supports_extra_statement: false,
            extra_statement_options: vec![],
            supports_repost_source: false,
            supports_shoot_info: false,
            presets: DeclarationPresets {
                original: preset(DECLARATION_KS_NONE, None, None),
                repost: preset("素材来源于网络", None, None),
                ai: preset("内容为AI生成", None, None),
            },
            note: "快手发布页「作者声明」为下拉单选；选择「内容无需添加声明」时 worker 会跳过该步骤，其余选项自动选择。".into(),
        }),
        "tencent" => Some(DeclarationMeta {
            label: "视频标注".into(),
            options: vec![
                opt_note(DECLARATION_CHANNELS_NONE, "不添加视频标注（默认）"),
                opt_note("含AI生成内容", "含 AI 生成合成内容时请如实选择"),
                opt("内容为虚构剧情，仅供娱乐"),
                opt("个人观点，仅供参考"),
                opt("内容包含营销广告"),
                opt_note(DECLARATION_CHANNELS_SELF_SHOOT, "需填写拍摄时间与拍摄地点"),
                opt_note(DECLARATION_CHANNELS_REPOST, "可填写转载来源"),
            ],
            default_value: DECLARATION_CHANNELS_NONE.into(),
            required: true,
            supports_video_type: false,
            video_type_options: vec![],
            default_video_type: None,
            supports_original: true,
            original_categories: vec![
                "生活".into(),
                "知识".into(),
                "影视".into(),
                "音乐".into(),
                "美食".into(),
                "旅游".into(),
                "搞笑".into(),
                "游戏".into(),
                "体育".into(),
                "时尚".into(),
                "科技".into(),
                "汽车".into(),
                "财经".into(),
                "情感".into(),
                "母婴".into(),
                "教育".into(),
                "健康".into(),
                "三农".into(),
                "职场".into(),
                "舞蹈".into(),
                "动漫".into(),
                "艺术".into(),
                "摄影".into(),
                "宠物".into(),
                "家居".into(),
                "手工".into(),
                "户外".into(),
                "综艺".into(),
                "纪录片".into(),
                "其他".into(),
            ],
            supports_extra_statement: false,
            extra_statement_options: vec![],
            supports_repost_source: true,
            supports_shoot_info: true,
            presets: DeclarationPresets {
                original: preset(DECLARATION_CHANNELS_NONE, None, Some(true)),
                repost: preset(DECLARATION_CHANNELS_REPOST, None, Some(false)),
                ai: preset("含AI生成内容", None, Some(false)),
            },
            note: "「视频标注」与「原创声明」是两个独立字段：开启原创声明需同意《视频号原创声明使用条款》并填写原创类型，且不得与「内容为转载」同时选择；视频标注选「内容为自行拍摄」时需填写拍摄日期与拍摄地点（国家/省/市）。".into(),
        }),
        "weibo" => Some(DeclarationMeta {
            label: "内容声明".into(),
            options: vec![
                opt_note(DECLARATION_WEIBO_NONE, "不标注（默认）"),
                opt_note("内容为转载", "转载内容选择"),
                opt_note("含AI生成内容", "含 AI 生成合成内容时请如实选择"),
                opt("含虚构演绎内容"),
                opt("个人观点，仅供参考"),
                opt("内容含营销信息"),
            ],
            default_value: DECLARATION_WEIBO_NONE.into(),
            required: true,
            supports_video_type: true,
            video_type_options: vec![opt("原创"), opt("二创"), opt("转载")],
            default_video_type: Some("原创".into()),
            supports_original: false,
            original_categories: vec![],
            supports_extra_statement: true,
            extra_statement_options: vec![
                opt("内容可能引人不适，请谨慎观看"),
                opt("内容含有高危险行为，请勿模仿"),
                opt("请理性适度消费"),
                opt("未成年人请在监护人指导下浏览"),
            ],
            supports_repost_source: false,
            supports_shoot_info: false,
            presets: DeclarationPresets {
                original: preset(DECLARATION_WEIBO_NONE, Some("原创"), None),
                repost: preset("内容为转载", Some("转载"), None),
                ai: preset("含AI生成内容", Some("原创"), None),
            },
            note: "「视频类型（原创 / 二创 / 转载）」与「内容声明」都是微博发布页必选项；旧版发布页只支持基础声明，若选择「个人观点，仅供参考 / 内容含营销信息」需要新版声明界面。".into(),
        }),
        _ => None,
    }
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
            cover_required: false,
            login_hint: "打开抖音创作者中心，使用抖音 App 扫码登录".into(),
            notes: "标题建议不超过 30 字；支持 4:3 横版与 3:4 竖版双封面；发布时可能触发短信二次验证。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "contentDeclaration".into(),
                "schedule".into(),
                "coverPortrait".into(),
                "coverLandscape".into(),
                "collection".into(),
            ],
            declaration: declaration_meta("douyin").unwrap(),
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
            cover_required: false,
            login_hint: "打开快手创作者平台，使用快手 App 扫码登录".into(),
            notes: "支持标题、简介、话题、封面与定时发布；合集必须已在平台侧存在。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "contentDeclaration".into(),
                "schedule".into(),
                "coverPortrait".into(),
                "collection".into(),
            ],
            declaration: declaration_meta("kuaishou").unwrap(),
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
            cover_required: false,
            login_hint: "打开视频号助手，使用微信扫码登录".into(),
            notes: "支持 4:3 横版与 3:4 竖版双封面、合集、短标题与草稿；登录依赖微信扫码。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "contentDeclaration".into(),
                "isOriginal".into(),
                "originalCategory".into(),
                "repostSource".into(),
                "shootDate".into(),
                "shootRegion".into(),
                "schedule".into(),
                "coverPortrait".into(),
                "coverLandscape".into(),
                "shortTitle".into(),
                "collection".into(),
                "draft".into(),
            ],
            declaration: declaration_meta("tencent").unwrap(),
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
            cover_required: true,
            login_hint: "打开微博登录页，使用微博 App 扫码登录".into(),
            notes: "标题最多 30 个字；视频发布必须上传封面且小于 5MB；当前主线实现不支持定时发布。".into(),
            fields: vec![
                "title".into(),
                "desc".into(),
                "tags".into(),
                "videoType".into(),
                "contentDeclaration".into(),
                "extraStatement".into(),
                "coverPortrait".into(),
            ],
            declaration: declaration_meta("weibo").unwrap(),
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

pub fn cover_required(id: &str) -> bool {
    id == "weibo"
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
    /// 正在等待用户补充的输入类型（目前为 "sms_code" 表示等待短信验证码）；无则 None。
    pub awaiting_input: Option<String>,
    /// worker 最近一次心跳时间（发布运行中用于卡死检测）。
    #[serde(default)]
    pub heartbeat_at: Option<String>,
    /// 平台发布状态摘要（published/reviewing/submitted/failed/draft/unknown），用于快速筛选与自动回查。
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
    /// 同一次批量提交的幂等批次 ID。
    #[serde(default)]
    pub batch_id: Option<String>,
    /// 自动重试已执行次数（手动重试会归零）。
    #[serde(default)]
    pub retry_count: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// 平台账号下的一件已发布作品（用于作品资产列表与撤销发布）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PlatformWork {
    #[serde(default)]
    pub work_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub publish_time: String,
    #[serde(default)]
    pub url: Option<String>,
    /// 平台返回的作品封面图 URL（列表页展示缩略图用）。
    #[serde(default)]
    pub cover_url: Option<String>,
    #[serde(default)]
    pub work_type: Option<String>,
    #[serde(default)]
    pub status: Option<String>,
    #[serde(default)]
    pub status_state: Option<String>,
}

/// 从视频中抓取的一帧候选封面（含 3:4 竖版与 4:3 横版裁剪文件，以及用于界面展示的缩略图 data URL）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoFrame {
    pub index: usize,
    pub time: f64,
    pub portrait_path: String,
    pub landscape_path: String,
    #[serde(default)]
    pub thumbnail: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct VideoAnalysis {
    pub path: String,
    pub duration: f64,
    pub fps: f64,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<VideoFrame>,
    /// 首帧缩略图 data URL，用于 `<video poster>` 立即展示
    pub poster: Option<String>,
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
    pub draft: bool,
    // ---------------- 作品类型 / 声明 / 标注 ----------------
    /// 抖音=自主声明；快手=作者声明；视频号=视频标注；微博=内容声明。
    #[serde(default)]
    pub content_declaration: Option<String>,
    /// 微博：视频类型（原创 / 二创 / 转载）。
    #[serde(default)]
    pub video_type: Option<String>,
    /// 视频号：是否声明原创（与视频标注相互独立）。
    #[serde(default)]
    pub is_original: Option<bool>,
    /// 视频号：原创类型（原创声明开启时可选，以发布页选项为准）。
    #[serde(default)]
    pub original_category: Option<String>,
    /// 视频号：转载来源（视频标注=内容为转载时使用）。
    #[serde(default)]
    pub repost_source: Option<String>,
    /// 视频号：拍摄日期 YYYY-MM-DD（视频标注=内容为自行拍摄时必填）。
    #[serde(default)]
    pub shoot_date: Option<String>,
    /// 视频号：拍摄地点，按国家/省/市顺序（视频标注=内容为自行拍摄时必填）。
    #[serde(default)]
    pub shoot_region: Option<Vec<String>>,
    /// 微博：可选补充声明（仅新版内容声明界面支持）。
    #[serde(default)]
    pub extra_statement: Option<String>,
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
    /// 客户端幂等键：同一次提交重复到达时复用已有任务，避免重复发布。
    #[serde(default)]
    pub request_id: Option<String>,
    /// 允许 24 小时内相同平台/账号/视频/标题/简介重复发布（默认拒绝，防误重复发布）。
    #[serde(default)]
    pub allow_duplicate: bool,
}

impl Default for PublishRequest {
    fn default() -> Self {
        Self {
            video_path: String::new(),
            items: Vec::new(),
            auto_start: true,
            request_id: None,
            allow_duplicate: false,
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

/// 账号矩阵右侧内嵌浏览器视口在窗口客户区中的逻辑坐标（CSS 像素）。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedBounds {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 内嵌平台浏览器（子 WebView）的实时状态。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct EmbeddedStatus {
    pub active: bool,
    pub platform: String,
    pub account_id: String,
    /// 尚未落库的新扫码账号（登录成功后转为 false 并写入数据库）。
    pub pending_login: bool,
    pub logged_in: bool,
    pub url: String,
    pub title: String,
    /// 本次状态轮询刚刚把登录态同步进数据库（前端据此提示并刷新账号列表）。
    pub saved_now: bool,
    pub message: String,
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

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BackupInfo {
    pub name: String,
    pub path: String,
    pub size_bytes: u64,
    pub modified_at: String,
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

/// 校验并归一化后的声明配置（写入任务 payload 传给 worker）。
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct NormalizedDeclaration {
    pub content_declaration: String,
    pub video_type: Option<String>,
    pub is_original: bool,
    pub original_category: Option<String>,
    pub repost_source: Option<String>,
    pub shoot_date: Option<String>,
    pub shoot_region: Option<Vec<String>>,
    pub extra_statement: Option<String>,
}

fn clean_text(value: &Option<String>) -> Option<String> {
    value
        .as_ref()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

/// 根据平台规则校验并归一化“类型 / 声明”字段。所有拒绝都返回用户可读的中文错误。
pub fn normalize_declaration(platform: &str, item: &PublishItem) -> Result<NormalizedDeclaration, String> {
    let meta = declaration_meta(platform).ok_or_else(|| format!("不支持的平台：{platform}"))?;
    let label = platform_name(platform).unwrap_or(platform);

    let content = clean_text(&item.content_declaration).unwrap_or_else(|| meta.default_value.clone());
    if !meta.options.iter().any(|o| o.value == content) {
        return Err(format!("{label}：不支持的{}「{content}」", meta.label));
    }
    let mut out = NormalizedDeclaration {
        content_declaration: content.clone(),
        ..Default::default()
    };

    if platform == "weibo" {
        let video_type = clean_text(&item.video_type).unwrap_or_else(|| {
            meta.default_video_type.clone().unwrap_or_else(|| "原创".to_string())
        });
        if !WEIBO_VIDEO_TYPES.contains(&video_type.as_str()) {
            return Err(format!("微博：不支持的视频类型「{video_type}」（可选：原创 / 二创 / 转载）"));
        }
        let extra = clean_text(&item.extra_statement);
        if let Some(extra) = &extra {
            if !meta.extra_statement_options.iter().any(|o| &o.value == extra) {
                return Err(format!("微博：不支持的补充声明「{extra}」"));
            }
        }
        out.video_type = Some(video_type);
        out.extra_statement = extra;
    }

    if platform == "tencent" {
        let is_original = item.is_original.unwrap_or(false);
        if is_original && content == DECLARATION_CHANNELS_REPOST {
            return Err("视频号：视频标注为「内容为转载」时不能同时声明原创".into());
        }
        out.is_original = is_original;
        if is_original {
            let cat = clean_text(&item.original_category).ok_or_else(|| {
                "视频号：开启原创声明时必须填写原创类型（以发布页「原创类型」选项为准，如 生活/知识/影视）"
                    .to_string()
            })?;
            if cat.chars().count() > 30 {
                return Err("视频号：原创类型过长（最多 30 个字符）".into());
            }
            out.original_category = Some(cat);
        }
        if content == DECLARATION_CHANNELS_REPOST {
            if let Some(src) = clean_text(&item.repost_source) {
                if src.chars().count() > 200 {
                    return Err("视频号：转载来源过长（最多 200 字）".into());
                }
                out.repost_source = Some(src);
            }
        }
        if content == DECLARATION_CHANNELS_SELF_SHOOT {
            let date = clean_text(&item.shoot_date)
                .ok_or_else(|| "视频号：选择「内容为自行拍摄」时必须填写拍摄日期（YYYY-MM-DD）".to_string())?;
            if chrono::NaiveDate::parse_from_str(&date, "%Y-%m-%d").is_err() {
                return Err(format!("视频号：拍摄日期格式应为 YYYY-MM-DD（当前「{date}」）"));
            }
            let region: Vec<String> = item
                .shoot_region
                .clone()
                .unwrap_or_default()
                .into_iter()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect();
            if region.is_empty() {
                return Err("视频号：选择「内容为自行拍摄」时必须填写拍摄地点（如 中国/广东/深圳）".into());
            }
            if region.len() > 3 {
                return Err("视频号：拍摄地点最多填写三级（国家/省/市）".into());
            }
            out.shoot_date = Some(date);
            out.shoot_region = Some(region);
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn declaration_metadata_is_self_consistent() {
        for platform in ["douyin", "kuaishou", "tencent", "weibo"] {
            let meta = declaration_meta(platform).unwrap();
            assert!(!meta.label.is_empty());
            assert!(meta.options.len() >= 5, "{platform} options too few");
            assert!(
                meta.options.iter().any(|o| o.value == meta.default_value),
                "{platform} default value missing from options"
            );
            for (name, action) in [
                ("original", &meta.presets.original),
                ("repost", &meta.presets.repost),
                ("ai", &meta.presets.ai),
            ] {
                assert!(
                    meta.options.iter().any(|o| o.value == action.content_declaration),
                    "{platform}.{name} preset declaration not in options: {}",
                    action.content_declaration
                );
                if let Some(vt) = &action.video_type {
                    assert!(meta.video_type_options.iter().any(|o| &o.value == vt));
                }
            }
            // 关键语义：AI 预设必须包含 AI 字样，转载预设包含转载/网络字样
            assert!(meta.presets.ai.content_declaration.contains("AI"));
            assert!(
                meta.presets.repost.content_declaration.contains("转载")
                    || meta.presets.repost.content_declaration.contains("网络")
            );
        }
        let tencent = declaration_meta("tencent").unwrap();
        assert!(tencent.supports_original);
        assert_eq!(tencent.presets.repost.is_original, Some(false));
        assert_eq!(tencent.presets.original.is_original, Some(true));
        assert_eq!(tencent.presets.ai.is_original, Some(false));
        let weibo = declaration_meta("weibo").unwrap();
        assert!(weibo.supports_video_type);
        assert_eq!(weibo.presets.repost.video_type.as_deref(), Some("转载"));
        assert_eq!(weibo.presets.original.video_type.as_deref(), Some("原创"));
    }

    #[test]
    fn normalize_defaults_and_validation() {
        // 默认值
        let d = normalize_declaration("douyin", &PublishItem::default()).unwrap();
        assert_eq!(d.content_declaration, DECLARATION_DY_NONE);
        let w = normalize_declaration("weibo", &PublishItem::default()).unwrap();
        assert_eq!(w.video_type.as_deref(), Some("原创"));
        assert_eq!(w.content_declaration, DECLARATION_WEIBO_NONE);

        // 非法选项
        let bad = PublishItem { content_declaration: Some("乱填".into()), ..Default::default() };
        assert!(normalize_declaration("douyin", &bad).is_err());
        let bad = PublishItem { video_type: Some("三创".into()), ..Default::default() };
        assert!(normalize_declaration("weibo", &bad).is_err());
        let bad = PublishItem { extra_statement: Some("乱填".into()), ..Default::default() };
        assert!(normalize_declaration("weibo", &bad).is_err());

        // 视频号：转载 + 原创 冲突
        let conflict = PublishItem {
            content_declaration: Some("内容为转载".into()),
            is_original: Some(true),
            ..Default::default()
        };
        assert!(normalize_declaration("tencent", &conflict).is_err());

        // 视频号：转载来源只在转载时保留
        let repost = PublishItem {
            content_declaration: Some("内容为转载".into()),
            repost_source: Some("  某媒体  ".into()),
            is_original: Some(false),
            ..Default::default()
        };
        let n = normalize_declaration("tencent", &repost).unwrap();
        assert_eq!(n.repost_source.as_deref(), Some("某媒体"));
        let not_repost = PublishItem {
            content_declaration: Some("无需标注".into()),
            repost_source: Some("应被忽略".into()),
            ..Default::default()
        };
        assert!(normalize_declaration("tencent", &not_repost).unwrap().repost_source.is_none());

        // 视频号：自行拍摄必须填日期和地点
        let shoot_missing = PublishItem {
            content_declaration: Some("内容为自行拍摄".into()),
            ..Default::default()
        };
        assert!(normalize_declaration("tencent", &shoot_missing).is_err());
        let shoot_bad_date = PublishItem {
            content_declaration: Some("内容为自行拍摄".into()),
            shoot_date: Some("2026/12/18".into()),
            shoot_region: Some(vec!["中国".into(), "广东".into(), "深圳".into()]),
            ..Default::default()
        };
        assert!(normalize_declaration("tencent", &shoot_bad_date).is_err());
        let shoot_ok = PublishItem {
            content_declaration: Some("内容为自行拍摄".into()),
            shoot_date: Some("2026-12-18".into()),
            shoot_region: Some(vec![" 中国 ".into(), "广东".into(), "深圳".into(), "".into()]),
            ..Default::default()
        };
        let n = normalize_declaration("tencent", &shoot_ok).unwrap();
        assert_eq!(n.shoot_date.as_deref(), Some("2026-12-18"));
        assert_eq!(n.shoot_region.unwrap(), vec!["中国", "广东", "深圳"]);

        // 视频号：原创声明 + 原创类型
        let original_missing = PublishItem { is_original: Some(true), ..Default::default() };
        assert!(normalize_declaration("tencent", &original_missing).is_err());
        let original = PublishItem {
            is_original: Some(true),
            original_category: Some("知识".into()),
            ..Default::default()
        };
        let n = normalize_declaration("tencent", &original).unwrap();
        assert!(n.is_original);
        assert_eq!(n.original_category.as_deref(), Some("知识"));
        let non_original = PublishItem {
            is_original: Some(false),
            original_category: Some("应被忽略".into()),
            ..Default::default()
        };
        assert!(normalize_declaration("tencent", &non_original).unwrap().original_category.is_none());
    }

    #[test]
    fn preset_overrides_validate_and_defaults() {
        // 每平台每套默认预设都应合法
        for p in ["douyin", "kuaishou", "tencent", "weibo"] {
            for kind in ["original", "repost", "ai"] {
                let action = default_preset_action(p, kind).unwrap();
                let normalized = normalize_preset_action(p, action).unwrap();
                assert_eq!(normalize_preset_action(p, normalized.clone()).unwrap(), normalized, "{p}/{kind}");
            }
        }
        // 非法声明选项拒绝
        let bad = PresetAction {
            content_declaration: "不存在的声明".into(),
            video_type: None,
            is_original: None,
        };
        assert!(normalize_preset_action("douyin", bad).is_err());
        // 微博视频类型默认补全并校验
        let wb = normalize_preset_action(
            "weibo",
            PresetAction {
                content_declaration: "内容为转载".into(),
                video_type: None,
                is_original: Some(true),
            },
        )
        .unwrap();
        assert_eq!(wb.video_type.as_deref(), Some("原创"));
        assert_eq!(wb.is_original, None);
        let bad_vt = normalize_preset_action(
            "weibo",
            PresetAction {
                content_declaration: "内容为转载".into(),
                video_type: Some("三创".into()),
                is_original: None,
            },
        );
        assert!(bad_vt.is_err());
        // 视频号：转载与原创声明冲突
        let conflict = normalize_preset_action(
            "tencent",
            PresetAction {
                content_declaration: "内容为转载".into(),
                video_type: None,
                is_original: Some(true),
            },
        );
        assert!(conflict.is_err());
        let ok_tencent = normalize_preset_action(
            "tencent",
            PresetAction {
                content_declaration: "无需标注".into(),
                video_type: Some("ignored".into()),
                is_original: Some(true),
            },
        )
        .unwrap();
        assert_eq!(ok_tencent.is_original, Some(true));
        assert_eq!(ok_tencent.video_type, None);
    }
}
