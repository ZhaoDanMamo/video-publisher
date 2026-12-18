use crate::core::Core;
use crate::models::*;
use rmcp::{
    handler::server::{router::tool::ToolRouter, wrapper::Parameters},
    model::{Implementation, ServerCapabilities, ServerConfig},
    tool, tool_handler, tool_router, transport::stdio, ServerHandler, ServiceExt,
};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Deserialize, JsonSchema)]
pub struct AccountCheckArgs {
    /// 账号 ID（来自 account_list）
    pub account_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskIdArgs {
    /// 任务 ID（来自 video_publish / task_list）
    pub task_id: String,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct TaskListArgs {
    /// 返回条数上限，默认 50，最大 500
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct McpPublishItem {
    /// 平台键：douyin | kuaishou | tencent | weibo
    pub platform: String,
    /// 账号 ID（来自 account_list）
    pub account_id: String,
    /// 标题（微博/抖音最多 30 字）
    pub title: String,
    /// 简介/正文
    #[serde(default)]
    pub desc: Option<String>,
    /// 话题列表（不带 #）
    #[serde(default)]
    pub tags: Option<Vec<String>>,
    /// 定时发布时间（YYYY-MM-DD HH:MM，北京时间；微博与视频号草稿不支持）
    #[serde(default)]
    pub schedule: Option<String>,
    /// 竖版封面或单封面路径
    #[serde(default)]
    pub cover: Option<String>,
    /// 3:4 竖版封面路径（抖音/视频号）
    #[serde(default)]
    pub cover_portrait: Option<String>,
    /// 4:3 横版封面路径（抖音/视频号）
    #[serde(default)]
    pub cover_landscape: Option<String>,
    /// 合集名称（需平台侧已存在）
    #[serde(default)]
    pub collection: Option<String>,
    /// 短标题（视频号）
    #[serde(default)]
    pub short_title: Option<String>,
    /// 原创分类（视频号）
    #[serde(default)]
    pub category: Option<String>,
    /// 自主声明（抖音）
    #[serde(default)]
    pub declaration: Option<String>,
    /// 视频号：保存为草稿（不直接发布）
    #[serde(default)]
    pub draft: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
pub struct VideoPublishArgs {
    /// 本地视频文件绝对路径（mp4/mov）
    pub video_path: String,
    /// 要发布的平台与账号组合，每项对应一个独立任务
    pub items: Vec<McpPublishItem>,
    /// true 时等待所有任务到达终态（成功/失败/取消）再返回，默认 false
    #[serde(default)]
    pub wait: Option<bool>,
    /// wait=true 时的最长等待秒数，默认 600，范围 5–1800
    #[serde(default)]
    pub wait_timeout_seconds: Option<u64>,
}

#[derive(Clone)]
pub struct McpServer {
    core: Arc<Core>,
    tool_router: ToolRouter<Self>,
}

#[tool_router]
impl McpServer {
    pub fn new(core: Arc<Core>) -> Self {
        Self {
            core,
            tool_router: Self::tool_router(),
        }
    }

    #[tool(description = "列出第一版支持的四个平台（抖音/快手/视频号/微博）及发布字段约束")]
    async fn platform_list(&self) -> Result<String, String> {
        serde_json::to_string_pretty(&platform_list()).map_err(|e| e.to_string())
    }

    #[tool(description = "列出本地已添加的账号及其登录态（valid/invalid/unknown/checking）")]
    async fn account_list(&self) -> Result<String, String> {
        let accounts = self.core.list_accounts().map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&accounts).map_err(|e| e.to_string())
    }

    #[tool(description = "校验指定账号的登录态（真实模式会启动无头浏览器；演练模式检查本地演练 Cookie）")]
    async fn account_check(&self, Parameters(args): Parameters<AccountCheckArgs>) -> Result<String, String> {
        let account = self
            .core
            .account_check(&args.account_id)
            .await
            .map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&account).map_err(|e| e.to_string())
    }

    #[tool(description = "提交多平台视频发布任务。每项包含平台、账号与各自的标题/简介/话题/封面/定时等；默认立即返回 taskIds，可用 task_get/task_list 查询进度。发布前请先调用 platform_list 和 account_list。")]
    async fn video_publish(&self, Parameters(args): Parameters<VideoPublishArgs>) -> Result<String, String> {
        let request = PublishRequest {
            video_path: args.video_path,
            items: args
                .items
                .into_iter()
                .map(|i| PublishItem {
                    platform: i.platform,
                    account_id: i.account_id,
                    title: i.title,
                    desc: i.desc.unwrap_or_default(),
                    tags: i.tags.unwrap_or_default(),
                    schedule: i.schedule,
                    cover: i.cover,
                    cover_portrait: i.cover_portrait,
                    cover_landscape: i.cover_landscape,
                    collection: i.collection,
                    short_title: i.short_title,
                    category: i.category,
                    declaration: i.declaration,
                    draft: i.draft.unwrap_or(false),
                })
                .collect(),
            auto_start: true,
        };
        let result = self.core.publish_submit(request).map_err(|e| e.to_string())?;
        let wait = args.wait.unwrap_or(false);
        if wait {
            let timeout_secs = args.wait_timeout_seconds.unwrap_or(600).clamp(5, 1800);
            let deadline = tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
            loop {
                let mut all_terminal = true;
                for id in &result.task_ids {
                    if let Ok(task) = self.core.task_get(id) {
                        if !matches!(task.status.as_str(), "success" | "failed" | "cancelled") {
                            all_terminal = false;
                            break;
                        }
                    }
                }
                if all_terminal || tokio::time::Instant::now() >= deadline {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(800)).await;
            }
        }
        let mut tasks = Vec::new();
        for id in &result.task_ids {
            if let Ok(task) = self.core.task_get(id) {
                tasks.push(task);
            }
        }
        let payload = json!({
            "taskIds": result.task_ids,
            "tasks": tasks,
        });
        serde_json::to_string_pretty(&payload).map_err(|e| e.to_string())
    }

    #[tool(description = "列出最近的发布任务（包含排队中、运行中及已完成），默认 50 条")]
    async fn task_list(&self, Parameters(args): Parameters<TaskListArgs>) -> Result<String, String> {
        let limit = args.limit.map(|n| n as i64);
        let tasks = self.core.task_list(limit).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&tasks).map_err(|e| e.to_string())
    }

    #[tool(description = "查询单个发布任务的详细状态、进度、消息与结果")]
    async fn task_get(&self, Parameters(args): Parameters<TaskIdArgs>) -> Result<String, String> {
        let task = self.core.task_get(&args.task_id).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&task).map_err(|e| e.to_string())
    }

    #[tool(description = "取消排队中或运行中的发布任务；已结束的任务会原样返回")]
    async fn task_cancel(&self, Parameters(args): Parameters<TaskIdArgs>) -> Result<String, String> {
        let task = self.core.task_cancel(&args.task_id).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&task).map_err(|e| e.to_string())
    }

    #[tool(description = "查询发布历史（成功、失败、已取消的任务），按更新时间倒序")]
    async fn publish_history(&self, Parameters(args): Parameters<TaskListArgs>) -> Result<String, String> {
        let limit = args.limit.map(|n| n as i64);
        let tasks = self.core.history_list(limit).map_err(|e| e.to_string())?;
        serde_json::to_string_pretty(&tasks).map_err(|e| e.to_string())
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for McpServer {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build())
            .with_server_info(Implementation::new("video-publisher", env!("CARGO_PKG_VERSION")))
            .with_instructions(
                "融媒发布台 MCP：四平台视频发布（抖音/快手/视频号/微博）。发布前先调用 platform_list 与 account_list；扫码登录在桌面端「账号管理」完成；video_publish 默认立即返回 taskIds，可用 task_get / task_list 查询进度，publish_history 查看历史。",
            )
    }
}

/// 以 stdio 方式运行 MCP Server（供 Claude Desktop / Codex / OpenCode 等客户端拉起）。
pub fn run_stdio(data_dir: PathBuf) -> anyhow::Result<()> {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(false)
        .try_init();

    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    rt.block_on(async move {
        let core = Core::new(data_dir).map_err(|e| anyhow::anyhow!(e.to_string()))?;
        let server = McpServer::new(core);
        let service = server
            .serve(stdio())
            .await
            .map_err(|e| anyhow::anyhow!("MCP serve error: {e:?}"))?;
        service
            .waiting()
            .await
            .map_err(|e| anyhow::anyhow!("MCP wait error: {e:?}"))?;
        Ok::<(), anyhow::Error>(())
    })
}
