# 融媒发布台（video-publisher）

> 面向内容创作者的多平台视频发布桌面工具：一次编辑，一键分发 **抖音 / 快手 / 视频号 / 微博**；内置真实浏览器账号矩阵（作品查看与管理直接在官方网页内完成）、审核状态跟踪与面向 Agent 的 **MCP** 服务。

![License](https://img.shields.io/badge/license-MIT-22c55e.svg)
![Platform](https://img.shields.io/badge/platform-macOS%2011%2B%20(Apple%20Silicon)-111827.svg)
![Tauri](https://img.shields.io/badge/Tauri-2.13-24C8DB.svg)
![Rust](https://img.shields.io/badge/Rust-2021-dea584.svg)
![Leptos](https://img.shields.io/badge/Leptos-0.8%20WASM-e11d48.svg)
![Python](https://img.shields.io/badge/Python-3.12-3776AB.svg)
![MCP](https://img.shields.io/badge/MCP-stdio%20%C2%B7%209%20tools-6366f1.svg)
![Status](https://img.shields.io/badge/status-v0.1.1--dev-f59e0b.svg)

![融媒发布台 · 发布中心](docs/screenshots/publish-ready.png)

[项目简介](#项目简介) · [界面截图](#界面截图) · [功能特性](#功能特性) · [技术栈](#技术栈) · [快速开始](#快速开始) · [演练模式](#演练模式无需真实账号) · [真实模式](#真实模式) · [MCP 接入](#mcp-接入) · [演示导览](demo/README.md) · [文档](#项目文档) · [许可证](#许可证)

## 项目简介

**融媒发布台（video-publisher）** 是一个本地优先的 macOS 桌面应用：上传一条视频，自动抓取候选封面，分别设置四个平台的标题、简介、话题、定时与作品类型声明，然后一键提交多平台发布任务。所有业务逻辑与数据都在本机完成——Rust 负责界面通信、SQLite、任务队列、Cookie 加密与 MCP，Python Worker 只负责无界面浏览器自动化，不监听任何本地端口。

- **当前版本**：`v0.1.1-dev`（Windows x64 安装包与便携版、macOS 自包含打包）。
- **支持平台**：抖音、快手、视频号、微博（视频发布）。
- **目标平台**：macOS 11+（Apple Silicon）。Windows 版本尚未移植，适配方案见 [`docs/PACKAGING.md`](docs/PACKAGING.md)。
- **当前验证状态**：演练模式全流程、Rust/Worker/MCP 自动化测试与界面截图回归均已跑通；四平台真实登录页二维码、内嵌浏览器加载真实页面与抖音账号登录态注入/回写已实测；**真实账号的完整扫码登录与真实发布尚未实发验证**，清单见 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md)。

### 核心亮点

| 能力 | 说明 |
|---|---|
| 四平台一键分发 | 发布中心一屏完成选视频、自动抓封面、四平台独立设置与发布前检查，一次提交多平台任务 |
| 应用内真实账号矩阵 | 内嵌平台官方网页（WKWebView），在 App 内直接扫码登录、查看创作者中心与作品，无需切浏览器 |
| 审核状态回查 | 任务完成后自动/手动回查平台审核状态（审核中 / 已发布 / 未通过等），带状态时间线与失败诊断 |
| 本地安全隔离 | Cookie 使用 AES-256-GCM 加密（Keychain 或 0600 文件主密钥）；无本地 HTTP 端口；明文不落盘 |
| 面向 Agent 的 MCP | 同一可执行文件以 `--mcp` 启动 stdio MCP Server，提供 9 个工具查账号、发布、取消、回查状态 |
| 自包含打包 | 一键生成内置 Python 运行时、Worker 与 Chromium 的 `VideoPublisher.app`，不依赖项目目录或系统 Python/Chrome |

## 界面截图

> 以下截图由 [`scripts/screenshot_ui.py`](scripts/screenshot_ui.py) 使用**真实 `dist` 前端** + mock Tauri IPC 生成（示例数据，不访问真实平台、不写应用数据），用于视觉与交互回归；真实平台实机验收以 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) 为准。更多图文导览见 [`demo/README.md`](demo/README.md)。

### 发布中心

| 发布前检查：待处理项可点击直达 | 平台未登录：账号区「去登录」入口 |
|---|---|
| ![发布前检查](docs/screenshots/publish-blockers.png) | ![去登录入口](docs/screenshots/publish-account-entry.png) |

| 发布准备就绪：粘性播出状态带 + 双栏工作纸 | 声明方案：一键套用，按平台自定义 |
|---|---|
| ![发布就绪](docs/screenshots/publish-ready.png) | ![预设自定义](docs/screenshots/preset-editor.png) |

| 提交成功：播出状态带显示「查看进度」入口 | 浅色主题「日间演播室」（设置 → 界面主题） |
|---|---|
| ![提交成功](docs/screenshots/publish-submitted.png) | ![浅色主题](docs/screenshots/publish-light.png) |

### 任务与设置

| 任务中心：一次视频发布 = 一个发布任务（内含四平台子任务） | 发布任务详情：平台标签页切换 + 日志抽屉 |
|---|---|
| ![任务状态](docs/screenshots/tasks-status.png) | ![任务详情抽屉](docs/screenshots/task-detail-drawer.png) |

| 设置页：数据与维护 / 备份列表 / 恢复确认 |
|---|
| ![数据维护](docs/screenshots/settings-maintenance.png) |

## 功能特性

### 发布中心

- **视频预览与自动封面**：选择本地视频（**仅支持 mp4 / mov 格式**，选择器按扩展名过滤；选择后与提交时前后端都会再校验并拦截其他格式）后内嵌播放器直接播放，显示时长 / 分辨率 / 帧率；Rust 调用 `worker/video_frames.py`（OpenCV，不依赖 ffmpeg/ffprobe、不联网）均匀抓取 6 张候选帧，生成 3:4 竖版与 4:3 横版裁剪封面并默认选中首帧，候选帧缩略图默认直接展开，点击即换首图，也支持「上传封面」替换。
- **平台专属设置**：右侧「播出通道」以 2×2 通道条展示四平台品牌图标，勾选参与发布 / 点击切换当前通道；当前平台设置包含只读展示该平台唯一发布账号（未登录/失效时提供「去登录」直达账号矩阵）、封面预览与更换、平台独立标题（带字数计数，留空回退默认标题）、独立视频简介、按平台真实字段的作品类型与声明。
- **默认视频信息**：标题选填（与融媒宝一致；非空时抖音/微博限制 ≤ 30 字），简介，话题标签 chips（最多 9 个，支持 Enter 添加），定时发布（含「1 小时后 / 今晚 20:00 / 明天 10:00 / 清空」快捷时间；微博不支持定时）。
- **作品类型与声明**：
  - 抖音：自主声明 6 项；快手：作者声明 5 项；视频号：视频标注 7 项 + 原创声明（账号无原创资格时自动跳过并在日志/结果提示）/原创类型/转载来源（选「内容为转载」时必填）/拍摄日期地点；微博：视频类型（原创/二创/转载）+ 内容声明 + 补充声明。
  - 顶部「原创 / 转载 / AI 生成」一键套用四平台，并支持每套预设按平台「自定义」：可在弹窗中分别设置四平台声明选项、微博视频类型与视频号原创开关，保存到 SQLite 后下次沿用，可随时「恢复默认」。
- **顶部播出状态带**：发布页顶部的粘性状态带实时汇总待处理项（未选视频、平台未登录/失效、微博缺封面、标题超限、声明缺失/冲突、定时未选时间等），每个待处理项都是可点击的文字入口，点击直接选视频、跳到账号矩阵对应平台登录、切换平台并滚动到对应字段；全部就绪后显示绿色检查项。提交成功后显示「已提交发布任务（N 个平台）· 查看进度 →」直达任务中心。
- **少打断交互**：发布页切换页面保活（去账号矩阵扫码/查看作品后返回仍保留未提交表单）；页面采用「素材/文案连续工作纸 + 声明方案/四路播出通道」双栏结构，工作纸标题带 01/02 索引徽标；表单内容 900ms 防抖自动保存为草稿并在下次启动恢复，提交成功后清理。

### 账号矩阵（应用内真实内嵌浏览器）

> 独立「作品资产」页已移除：作品查看、撤销与删除统一在账号矩阵右侧内嵌的平台官方作品管理页中完成。

- 通过 Tauri 多 WebView（`Window::add_child` + 子 WKWebView）在 App 内右侧直接加载平台真实网页，带有原生浏览器工具栏（后退 / 前进 / 刷新 / 返回管理页、地址栏、实时登录状态、检测登录态、删除账号）。
- **未登录 / 登录失效**：打开平台官方登录页（抖音创作者中心、快手 passport 扫码页、视频号助手登录页、微博 passport 扫码页），二维码即平台真实页面，直接在右侧内嵌网页里扫码。
- **已登录**：打开平台创作者中心/作品管理页（抖音 `creator-micro/content/manage`、快手 `article/manage/video`、视频号 `platform/post/list`、微博首页），页面直接展示真实账号与作品，可直接在官方网页中撤销/删除作品。
- **每个平台只保留 1 个账号**：平台未登录时显示「扫码登录」，扫码成功后才落库；已有账号不显示新增入口，登录失效时重新扫码会更新同一账号。支持检测登录态、删除账号（同步清理内嵌浏览器数据档案与 Chromium 持久化档案）。
- **登录态双向同步**：每个账号使用独立 `WKWebsiteDataStore`（`profile_identifier`），互不串号；打开已有账号时把数据库里加密的 Playwright `storage_state`（Cookie + localStorage）经原生 `WKHTTPCookieStore` 注入（保留 `.douyin.com` 等域 Cookie 前导点；仅在 `httpOnly=true` 时才写入 HttpOnly 属性，避免把视频号 `sessionid` 误标为 HttpOnly 导致页面脚本读不到而反复跳登录页）；检测登录成功后把最新 Cookie/localStorage 写回 `storage_state` 并重新 AES-256-GCM 加密入库，供 Python Worker 复用。Cookie 明文不落盘。
- **界面与适配**：左侧平台/账号栏紧凑展示图标、平台名、账号名与状态；右侧工具栏按钮紧凑不溢出；默认窗口 1400×880（最小 1120×720）；从发布页「去登录」进入时提供「返回发布中心」。

### 任务与审核

- **任务队列与并发**：SQLite 持久化队列，默认最多 4 个任务并发（`VIDEO_PUBLISHER_PUBLISH_CONCURRENCY` 可调 1–4），一次四平台发布可同时开始；不同账号/平台并发发布，同一账号通过账号级锁 + 跨进程 `flock` 串行，避免 Chromium 档案冲突。
- **平滑进度**：Worker 阶段进度每 0.25 秒小步推进 + 上游日志阶段映射；前端存在进行中 / 等待验证码任务时每 250ms 轮询（空闲 1.5s，账号与发布历史每 1.5s 同步），进度条使用 220ms 线性过渡；取消任务会终止 Worker 进程组（含 Python 与 Chromium 子进程）。
- **发布提速**：发布前用本地 Cookie 文件快速校验（平台域 / 非空 / 未过期）替代上游发布流程内（`validate_base_args` / `douyin_setup` / `ks_setup` / `tencent_setup`）各自再启动一次 Chromium 做 cookie_auth 预检（原本每平台多一次浏览器启动 + 2.5–8 秒固定页面等待）；真正上传仍走账号持久化浏览器档案。若上传失败，失败路径再启动一次轻量页面判定登录态，确认失效时归类为 `LOGIN_REQUIRED` 并提示重新扫码。
- **视频号上传健壮性**：视频号发布页是 WUJIE 微前端（表单渲染在主文档 open shadow root 内），发布流程用 Playwright 定位器（可穿透 shadow DOM）读取「发表 / 发布」按钮状态、上传阶段与登录文案；首页点「发表视频」后等表单上传输入框就绪即返回（实测约 6 秒）。针对上传后卡住做了完整处理：无头模式把 UA 中的 `HeadlessChrome` 改写为普通 Chrome（JS 与请求头一致，规避视频号反无头检测）；改写 `auth_data` 特性开关开启「允许无封面 / Astra 封面」并关闭新版封面编辑器开关（`enablePostShareCoverUrl=false`，回退到尊重无封面开关的旧封面组件），跳过浏览器内 WASM 抽首帧封面导致的「发表」按钮永久禁用；短标题提前填写且只保留页面允许字符（修复上游补位中文逗号被判非法）；状态机区分上传中 / 正在处理文件 / 视频预览 / 上传出错，并读取按钮 popover 禁用原因；「正在处理文件」卡住 45 秒自动删除重传，预览出现后按钮仍禁用 120 秒会保存失败现场截图并给出明确原因；上传失败自动重传（最多 3 次）。等待默认上限 1200 秒（`VIDEO_PUBLISHER_TENCENT_UPLOAD_TIMEOUT_SECS` 可调），每 30 秒日志附带「阶段 + 发表按钮状态 + 页面片段 + 禁用提示」；等待以「发表」按钮真正可用为唯一完成条件（不再提前返回）。声明阶段：当前版视频号原创声明改为「声明原创」复选框 + 「原创权益」弹窗（协议文本 `.original-proto-wrapper`、无原创类型下拉），已适配新旧两版界面；账号没有原创声明资格（页面不渲染入口）时记录警告并跳过原创声明继续发布，结果消息与 `declaration.originalSkipped` 会注明，不再整单失败。
- **平台审核状态回查**：发布完成即回显「已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存」；真实成功任务按 1/3/5/10 分钟退避自动回查（最多 14 次，跨重启延续），也可手动「回查状态」；状态变化写入时间线，并在变为已发布/未通过时弹出 Toast。无标题作品同样可回查：快手按作品卡片发布时间匹配目标作品，抖音 / 视频号优先按描述（或话题）定位、否则取列表最新作品状态；视频号管理页使用可穿透 shadow DOM 的定位器。微博暂不支持自动回查。
- **发布任务多平台聚合**：一次视频发布提交 = 一个「发布任务」（各平台子任务共享 `batchId`；Worker 队列仍按平台子任务独立执行 / 重试 / 回查）。任务中心卡片以发布任务为单位展示标题、聚合徽标（进行中 / 待审核 / 已发布 / 部分失败 x/y）、整体进度与各平台子任务行（平台标识、账号、状态徽标、消息与审核状态）；整卡操作（详情 / 重试 / 取消 / 回查状态）作用于该发布任务下对应子任务。
- **发布任务详情与日志抽屉**：顶部按平台标签页切换子任务，下方展示当前平台的审核状态、检查次数、失败回查次数、状态时间线、心跳/下次回查信息、错误码与诊断提示、失败现场文件、发布参数/结果 JSON，并可查看 `logs/task_<id>.log` 日志尾部（最多 64KB / 200 行，读取时自动去除 loguru 的 ANSI 颜色控制序列）与打开日志目录。
- **失败处理与自动重试**：Worker 失败写入结构化 `errorCode`（`LOGIN_REQUIRED / TIMEOUT / RISK_CONTROL / FILE_ERROR / NETWORK / PLATFORM_UI / SMS_REQUIRED` 等）与失败现场截图/页面文本（`<数据目录>/failures/`）。`NETWORK / TIMEOUT / HEARTBEAT_TIMEOUT / WORKER_EXITED / WORKER_START_FAILED` 自动重试（默认最多 2 次、延迟递增），登录失效/风控/平台拒绝等不自动重试；手动重试仅允许失败/取消任务。
- **抖音短信二次验证**：任务需要验证码时全局弹出输入框，提交后任务自动继续（也支持手动写入 `<数据目录>/verify_code.txt` 兜底）。
- **任务中心**：按发布任务聚合展示与统计（进行中 / 审核中已提交 / 已发布 / 失败未通过四格，按整次发布的平台子任务聚合判定）；支持按平台、状态筛选与标题 / 账号 / 平台 / 任务 ID 搜索；发布历史。
- **稳定性保护**：Worker 每 5 秒心跳，120 秒无心跳自动终止进程组并标记 `HEARTBEAT_TIMEOUT`；启动时恢复超过 45 分钟无进展的旧任务、清理遗留 Worker 进程组；日志/失败现场各保留最近 200 份；`requestId` 幂等去重；24 小时内相同内容（平台+账号+标题+简介+标签+视频指纹）重复提交默认拒绝（MCP 可传 `allowDuplicate=true` 强制发布）。

### 设置与数据维护

- 演练模式 / 真实模式切换、无头浏览器开关、历史条数，**所有更改即时生效并自动保存**（保存失败回读恢复）。
- Worker 自检、本机信息、MCP 配置片段。
- 「数据与维护」：打开日志 / 失败现场 / 备份目录；SQLite `VACUUM INTO` 一致性备份（保留最近 10 份）；从备份恢复（校验 `PRAGMA quick_check`、必要表、备份目录白名单、无运行中任务，恢复前自动生成 `pre_restore_*.db` 并在前端重新加载数据）；清理可重建的封面与失败现场缓存。
- 视觉与可访问性：夜间导播台视觉（默认深色「夜间导播台」/ 可切换浅色「日间演播室」，详见下方「界面主题」；左侧 01–04 通道式主导航与实时通道状态（点击通道可跳转到账号矩阵对应平台）、顶栏站台指示灯与页码、信号橙 `#ff6a3d` 主色与琥珀渐变、四路播出通道、粘性播出状态带；应用图标为信号橙圆角底座 + 象牙白播放三角 + 三道广播弧线），内置自托管 Noto Sans SC 可变字体（不依赖系统字体或外网）；支持 `prefers-reduced-motion`、`:focus-visible` 焦点样式与 `Escape` 关闭弹窗。
- **界面主题**：`系统设置 → 界面主题` 提供「深色 / 浅色 / 跟随系统」三档切换（默认深色）；选择即时生效并保存在本机 `localStorage`（`vp_theme`），重启后沿用；「跟随系统」实时跟随 macOS / Windows 的 `prefers-color-scheme` 外观变化。浅色主题共用同一套布局与组件，仅替换为墨蓝灰纸面底 + 白色卡片 + 深色文字与加深状态色，视频预览和封面候选帧仍保持深色底。

### MCP 服务（stdio，9 个工具）

同一可执行文件以 `--mcp` 启动 MCP Server（官方 `rmcp` 3.16），与桌面端共用 SQLite、账号与设置：

| 工具 | 说明 |
|---|---|
| `platform_list` | 列出支持的四个平台及发布字段约束、声明选项与一键预设 |
| `account_list` | 列出本地已添加账号及其登录态 |
| `account_check` | 校验指定账号登录态（真实模式启动无头浏览器，演练模式检查本地演练 Cookie） |
| `video_publish` | 提交一次视频发布（即一个发布任务，返回 `batchId` 与各平台子任务 `taskIds`；支持 `wait`、`requestId`、`allowDuplicate`） |
| `task_list` | 列出最近平台子任务（含排队中、运行中与已完成；同一次发布的子任务共享 `batchId`） |
| `task_get` | 查询任务状态、进度、结果、`publishStatus` 及等待输入状态（如 `sms_code`） |
| `task_refresh_status` | 回查已完成任务在平台的当前状态（抖音/快手/视频号） |
| `task_cancel` | 取消排队中或运行中的任务 |
| `publish_history` | 查询发布历史（成功、失败、已取消的平台子任务，可按 `batchId` 归为一个发布任务） |

> 扫码登录只能在桌面端「账号矩阵」完成；MCP 负责账号查询、登录态校验、发布、任务跟踪/取消与状态回查。

## 技术栈

| 层 | 选型 |
|---|---|
| 桌面壳 | Tauri 2.13（Rust，macOS WKWebView；开启 `unstable` 多 WebView） |
| 前端 | Leptos 0.8（CSR，Rust → WASM）+ Trunk 0.22 + 手写 CSS；无 Vue / 无 JS 业务代码 / 不需要 Node |
| 本地核心 | Rust：tokio、rusqlite（bundled SQLite, WAL）、serde、tracing |
| 账号安全 | Cookie 使用 AES-256-GCM 加密保存；主密钥优先 macOS Keychain（未签名 CLI 可用 0600 文件兜底） |
| MCP | 官方 `rmcp` 3.16（stdio；9 个工具） |
| 自动化 | Python 3.12 Worker + patchright Chromium（无界面、无 HTTP 端口）+ `social-auto-upload` 主线（固定 commit `ea11309`） |
| 视频分析 | OpenCV（项目虚拟环境内置），按视频抓帧并生成 3:4 / 4:3 裁剪封面 |

明确**不使用**：Go / MyGo、Vue、Flask、Node 运行时、Electron、CloakBrowser。作品类型/声明的自动化交互流程参考并重写了 QianFan-Sync（Apache-2.0）中的部分页面选择器思路，详见 [`NOTICE`](NOTICE)。

### 架构简图

```text
┌──────────────────────── VideoPublisher.app（Tauri 2）────────────────────────┐
│  主 WKWebView：Leptos 0.8 前端（WASM）                                        │
│  账号矩阵：子 WKWebView（每账号独立 WKWebsiteDataStore，加载平台真实网页）      │
│        │ 进程内 IPC（无本地 HTTP 端口）                                        │
│        ▼                                                                      │
│  Tauri commands / Core（Rust，tokio）                                         │
│   ├─ SQLite（WAL）  ├─ Cookie 保险箱（AES-256-GCM）                            │
│   ├─ 发布队列（并发信号量 + 账号锁）  ├─ 自动状态回查调度                       │
│   └─ 同二进制 --mcp 入口（rmcp stdio Server，9 个工具）                        │
└───────────────────────────────┬───────────────────────────────────────────────┘
                                │ stdin/stdout JSON Lines（无网络端口）
                 ┌──────────────▼───────────────┐
                 │ worker/worker.py（Python 3.12）│
                 │  ├─ --fake：演练登录/校验/发布  │
                 │  └─ 真实：social-auto-upload   │
                 │       + patchright Chromium   │
                 └───────────────────────────────┘
```

更完整的设计决策、数据表与协议见 [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) 与 [`worker/protocol.md`](worker/protocol.md)。

## 快速开始

### 环境要求

- macOS（Apple Silicon，macOS 11+）。
- 可访问 GitHub / crates.io / PyPI 的网络（首次初始化需要下载工具链、Python 包与 Chromium）。
- 不需要预装 Rust、Python 3.12、Node；首次初始化与构建建议预留 3GB 以上磁盘空间。

### 1. 克隆仓库

```bash
git clone https://github.com/ZhaoDanMamo/video-publisher.git
cd video-publisher
```

### 2. 一次性准备隔离环境

所有工具链、Python、浏览器与缓存都安装在项目目录内部，不改动全局环境变量、不装全局包、不写全局缓存：

```bash
bash scripts/setup.sh
source scripts/env.sh
```

| 项目内路径 | 内容 |
|---|---|
| `.toolchain/rustup`、`.toolchain/cargo` | 项目内 Rust 工具链（rustc/cargo）与 crates 缓存 |
| `.toolchain/python`、`.venv` | 项目独立 Python 3.12 与虚拟环境 |
| `.toolchain/browsers` | patchright Chromium / headless shell（约 500MB） |
| `.toolchain/wasm-bindgen` | wasm-bindgen-cli 0.2.130（Trunk 使用） |
| `.toolchain/bin` | trunk、tauri-cli、uv 可执行文件 |
| `.cache/cargo-target` | Cargo 编译产物（`.cargo/config.toml` 指定） |
| `.cache/uv`、`.cache/pip`、`.cache/home` | Python 与前端构建缓存（Trunk 的 HOME 也限制在项目内） |
| `worker/upstream/social-auto-upload` | 固定 commit 的自动化内核（不入库，由 setup 克隆） |
| `.cache/dev-data` | 隔离开发数据目录：SQLite、Cookie 密文、主密钥、日志、浏览器档案等 |

`source scripts/env.sh` 设置的环境变量只在当前 shell 生效。

### 3. 构建与运行

```bash
# debug .app（输出：.cache/cargo-target/debug/bundle/macos/VideoPublisher.app）
scripts/build.sh

# 运行（开发数据目录 .cache/dev-data）
scripts/run.sh
```

其他构建方式：

```bash
# release .app
scripts/build.sh --release

# 自包含 .app：内置 Python runtime、site-packages、Worker 与 Chromium
scripts/build.sh --release --self-contained
# 等价于 scripts/package-runtime.sh --release；输出 release/VideoPublisher.app（约 875MB，未签名）

# 单独打包（可加 --no-browser 生成不含 Chromium 的轻量包）
scripts/package-runtime.sh --skip-build

# 自包含产物自检
release/VideoPublisher.app/Contents/MacOS/video-publisher --self-check

# 清理可重建缓存（保留 .cache/dev-data、.toolchain、.venv、worker/upstream）
scripts/clean.sh --stale
scripts/clean.sh --build
```

**数据目录规则**：

1. 开发期可执行文件位于项目目录内 → 默认写入 `<项目>/.cache/dev-data`；
2. 自包含 `.app`（脱离项目目录）→ 默认使用 `~/Library/Application Support/com.videopublisher.app`；
3. 始终可用 `VIDEO_PUBLISHER_DATA_DIR=/path/to/data` 显式覆盖。

### 4. 运行测试与质量门禁

```bash
scripts/test.sh
```

包含：

- **静态门禁**：`cargo clippy -p video-publisher --lib --bins -- -D warnings` + `ruff check worker scripts`。
- **Rust 单测 / Core 演练端到端**（40 项）：平台与声明元数据、发布校验两阶段原子性、同平台重复/标签超限/成功任务禁止重试、旧任务超时恢复、`requestId` 幂等、24h 重复内容指纹拦截与放行、定时/简介长度校验、跨进程账号文件锁、版本化数据库迁移（`user_version` 至 5）、备份恢复与 `pre_restore` 校验、平台状态时间线、无标题回查定位文本（描述 / 话题）与状态调度、发布日志落盘、一键套用自定义映射与持久化、AES-GCM 加密/篡改/密钥、演练全流程、短信验证码、视频抓帧与自动封面、内嵌浏览器登录态判定/Cookie 规范化与原生 NSHTTPCookie 注入（HttpOnly 仅在 true 时设置）、视频号转载来源必填校验等。
- **Worker 冒烟**（`scripts/worker_smoke.py`，不访问外网）：持久化浏览器档案复用、短信验证码钩子、进度阶段映射、发布状态扫描（标题 / 描述 / 无标题最新作品、快手作品卡片与发布时间、shadow DOM 穿透）与登录失效探测、视频号上传状态探测（含 shadow DOM、正在处理文件/网络出错阶段）、无头 UA 清理、本地 Cookie 预检与空标题补丁等。
- **MCP stdio 冒烟**（`scripts/mcp_smoke.py`）：真实拉起 `video-publisher --mcp`，验证 `initialize`、`tools/list`（9 个工具）、`platform_list`、`account_list`、参数错误处理、`task_list`、`publish_history`、`task_refresh_status` 等。

界面截图回归（无头 Chromium + mock Tauri IPC，不访问平台、不写应用数据）：

```bash
source scripts/env.sh
python scripts/screenshot_ui.py --out docs/screenshots --scale 1
```

单独运行 Worker 演练冒烟：

```bash
source scripts/env.sh
printf '{}' | python worker/worker.py ping --fake
printf '{"platform":"douyin","accountName":"demo"}' | python worker/worker.py login --fake
```

## 演练模式（无需真实账号）

演练模式用于在不接触真实平台的情况下体验/回归发布队列、校验、进度、历史与界面交互：

1. 启动应用，进入「系统设置」开启 **演练模式**（开关即时自动保存；也可以启动前 `export VIDEO_PUBLISHER_FAKE=1`）。
2. 进入「账号矩阵」：右侧内嵌浏览器始终加载平台真实网页（演练模式不会伪造登录/账号）；未登录时可看到平台官方二维码页面，切换平台、浏览器后退/刷新/地址栏均可用。
3. 若只需验证发布队列与任务链路，可先在真实模式完成一次扫码登录，再切回演练模式；或使用带演练账号的测试库。进入「发布中心」选择任意本地视频（演练模式不检查文件是否存在）、填写标题，勾选平台并提交。
4. 进入「任务与审核」查看 Worker 进度，约 2 秒后变为「发布成功（演练模式）」，汇集声明字段回显、发布历史与结果 JSON。

> 更完整的演示流程、界面说明与截图见 [`demo/README.md`](demo/README.md)。

## 真实模式

在「系统设置」中关闭演练模式后：

1. **登录**：进入「账号矩阵」→ 点击平台「扫码登录」→ 右侧内嵌网页打开平台官方登录页 → 手机扫码。登录成功后 Rust 读取子 WKWebView 的最新 Cookie + localStorage，按 Playwright `storage_state` 格式 AES-256-GCM 加密入库（首次同步前明文只存在于内存与 WebKit 私有数据存储）。
2. **查看与撤销作品**：点击已有账号，Rust 解密 `storage_state` 并通过原生 `WKHTTPCookieStore` 注入账号独立的 `WKWebsiteDataStore` 后导航到平台作品管理页；离开页面或切换账号时会把最新登录态静默同步回数据库。
3. **校验与发布**：Rust 临时解密 Cookie 到 0600 文件，运行 Worker 调用上游 `check` / 发布流程，结束后重新加密并删除明文。检测/发布使用账号持久化 Chromium 档案（`<数据目录>/browser_profiles/<platform>_<accountId>`），首次运行会从 `storage_state` 补齐 Cookie/localStorage；内嵌浏览器重新扫码成功后自动清理旧档案以导入最新登录态。
4. **抖音短信验证**：若发布触发短信验证，桌面端弹出验证码输入框，提交后任务自动继续；MCP 触发时可通过 `task_get` 的 `awaitingInput` 查看状态，并在桌面端输入或写入 `<数据目录>/verify_code.txt` 兜底。

> **重要说明**：由于缺少真实测试账号，四平台「完整扫码登录 + 真实发布 + 声明自动化」尚未完成实发验收；Worker 四平台登录页二维码提取与内嵌浏览器加载/注入/回写已有实测记录。首次实发请按 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) 逐项核对，尤其是视频号微信二维码 iframe 跨域、微博扫码跳转与四平台声明页面 DOM/文案。

## MCP 接入

应用构建后，MCP 服务通过同一个可执行文件以 `--mcp` 参数启动（stdio）。在「系统设置」页可看到自动生成的本机路径配置，例如 Claude Desktop / Codex / OpenCode：

```json
{
  "mcpServers": {
    "video-publisher": {
      "command": "/ABSOLUTE/PATH/video-publisher/.cache/cargo-target/debug/video-publisher",
      "args": ["--mcp"],
      "env": {
        "VIDEO_PUBLISHER_DATA_DIR": "/ABSOLUTE/PATH/video-publisher/.cache/dev-data",
        "VIDEO_PUBLISHER_KEY_FILE": "1"
      }
    }
  }
}
```

注意：

- 请把路径替换为本机实际路径；使用自包含 `release/VideoPublisher.app` 时，可执行文件位于 `release/VideoPublisher.app/Contents/MacOS/video-publisher`。
- MCP 客户端拉起进程时默认不继承 `VIDEO_PUBLISHER_DATA_DIR`；若希望 MCP 与桌面端共用同一份账号/任务数据，请把 `env.VIDEO_PUBLISHER_DATA_DIR` 一并写入配置。本地开发/未签名环境还需要 `VIDEO_PUBLISHER_KEY_FILE=1` 使用文件主密钥，或确保 Keychain 可访问。
- 演练模式开关保存在数据库 `settings` 表，MCP 进程与桌面端读同一数据库即共享模式。
- 扫码登录只能在桌面端完成；MCP 负责账号查询、登录态校验、发布、任务查询/取消、状态回查与历史查询。

## 数据目录与隐私安全

- **Cookie 保险箱**：登录态写入数据库前使用 AES-256-GCM（12 字节随机 nonce）加密；主密钥 32 字节，优先存 macOS Keychain（service `com.videopublisher.app`，account `cookie-master-key`），失败时回退 `<数据目录>/master.key`（0600）。`scripts/env.sh` 在开发环境默认设置 `VIDEO_PUBLISHER_KEY_FILE=1`，避免反复触发 Keychain 授权。
- **明文不持久化**：Worker 运行期间临时解密 Cookie 到 `cookies/`（目录 0700、文件 0600），结束后重新加密并删除明文；发布日志与任务结果不包含 Cookie 内容。
- **无本地网络端口**：前端通过 Tauri 进程内 IPC 调用 Rust 命令；MCP 使用 stdin/stdout，不暴露 HTTP/WebSocket 端口。
- **账号隔离**：内嵌浏览器每个账号独立 `WKWebsiteDataStore`；Worker 每个账号独立 Chromium 持久化档案；删除账号时同步清理两者。
- **本地数据**：SQLite（`app.db`）、日志（`logs/`，任务日志 0600）、失败现场（`failures/`）、自动封面缓存（`derived_covers/`）、备份（`backups/`）均位于数据目录中。

### 常用环境变量

| 变量 | 默认值 | 说明 |
|---|---|---|
| `VIDEO_PUBLISHER_DATA_DIR` | 开发期 `<项目>/.cache/dev-data`；自包含包 `Application Support` | 覆盖应用数据目录 |
| `VIDEO_PUBLISHER_FAKE` | 未设置 | `1` 时以演练模式初始化 |
| `VIDEO_PUBLISHER_KEY_FILE` | 未设置（`scripts/env.sh` 默认 `1`） | `1` 时使用数据目录下 0600 主密钥文件 |
| `VIDEO_PUBLISHER_PUBLISH_CONCURRENCY` | `4` | 发布并发数（1–4） |
| `VIDEO_PUBLISHER_AUTO_RETRY_MAX` | `2` | 临时错误自动重试次数上限 |
| `VIDEO_PUBLISHER_AUTO_RETRY_DELAY_SECS` | `5` | 自动重试基础延迟秒数 |
| `VIDEO_PUBLISHER_HEARTBEAT_TIMEOUT_SECS` | `120` | Worker 心跳超时秒数 |
| `VIDEO_PUBLISHER_UPSTREAM_DIR` | `worker/upstream/social-auto-upload` | 上游仓库目录 |
| `RUST_LOG` | — | Rust 日志级别（如 `info` / `debug`） |

## 打包与分发

- **自包含 macOS 应用**：`scripts/package-runtime.sh`（或 `scripts/build.sh --self-contained`）生成 `release/VideoPublisher.app`，把 Python 3.12 runtime、site-packages、Worker/上游源码与 patchright Chromium 全部放入 `Contents/Resources/{runtime,worker,browser}`，排除 `.git` / 缓存 / editable `.pth`；脚本使用 `env -i` 隔离环境执行 bundled Python 导入检查及 fake/real `ping` 自检。
- **运行时发现**：`WorkerConfig::discover` 优先识别可执行文件旁 `Resources/{worker,runtime,browser}`，自动注入 `PYTHONPATH` 与 `PLAYWRIGHT_BROWSERS_PATH`；自包含 bundle 默认数据目录切换到标准 `Application Support`。
- **未签名说明**：当前未做 Apple Developer ID 签名与公证，仅在本地以 ad-hoc/未签名方式运行；对外分发需按 [`docs/PACKAGING.md`](docs/PACKAGING.md) 完成签名、公证与嵌套二进制处理。
- **Windows x64 打包（已产出交叉构建产物）**：`scripts/package-windows.sh` 通过 Docker `cargo-xwin` 交叉编译 release `video-publisher.exe`，并打包 Windows Python 3.12.16 运行时、win_amd64 wheels、Worker/upstream、Windows Chromium 1208 + headless shell；支持生成便携 zip 与 NSIS 安装包：
  - `release/VideoPublisher-windows-x64.zip`（约 402 MB，解压运行 `VideoPublisher/video-publisher.exe`）
  - `release/VideoPublisher-windows-x64-setup.exe`（约 269 MB，NSIS Modern UI 2 中文安装向导：欢迎页/组件选择/安装目录/进度/完成页；组件页可勾选「创建桌面快捷方式」「创建开始菜单快捷方式」（默认勾选），完成页可勾选「立即启动 融媒发布台」；安装到 `%LOCALAPPDATA%\Programs\VideoPublisher`，带卸载器，卸载保留 `%APPDATA%` 用户数据）
  - 同名 `.sha256` 校验文件
  - 用法：`scripts/package-windows.sh --build`；额外生成安装包：`scripts/package-windows.sh --installer --no-zip`
  - 适配：`WorkerConfig` 识别 `exe/resources/{worker,runtime/python,browser}`，数据目录使用 `%APPDATA%\com.videopublisher.app`，子进程 `CREATE_NO_WINDOW`，取消/超时用 `taskkill /PID /T /F` 回收进程树，`keyring` 启用 `windows-native` 并保留文件主密钥兜底。
  - 说明：已在 macOS 完成交叉编译与包内容/哈希校验；Windows 10/11 实机运行、WebView2 内嵌登录态与真实发布仍需 Windows 机器验收（详见 [`docs/PACKAGING.md`](docs/PACKAGING.md) 与 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md)）。

## 项目文档

| 文档 | 内容 |
|---|---|
| [`demo/README.md`](demo/README.md) | 中文演示导览：功能场景、截图说明、演练流程与 MCP 演示 |
| [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) | 架构、关键设计决策、平台映射、数据表与演进计划 |
| [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) | 可验证项与真实账号实发验收清单 |
| [`docs/PACKAGING.md`](docs/PACKAGING.md) | macOS / Windows 打包布局、签名与体积控制方案 |
| [`worker/protocol.md`](worker/protocol.md) | Rust ↔ Python Worker 的 JSON Lines 协议 |
| [`NOTICE`](NOTICE) | 第三方组件与上游项目许可说明 |
| [`LICENSE`](LICENSE) | MIT 许可证 |

## 目录结构

```text
video-publisher/
├─ Cargo.toml / Cargo.lock      # Rust workspace（默认成员 src-tauri）
├─ rust-toolchain.toml          # stable + wasm32-unknown-unknown
├─ .cargo/config.toml           # target-dir → .cache/cargo-target（项目内）
├─ src-tauri/                   # Rust：Tauri 宿主 + 业务核心 + MCP
│  ├─ src/main.rs               # `--mcp`、`--self-check` 与 GUI 双入口
│  ├─ src/lib.rs                # Tauri commands、产品配置、默认数据目录
│  ├─ src/core.rs               # 账号/登录/Cookie 保险箱/发布队列/worker 调度
│  ├─ src/embedded.rs           # 账号矩阵真实内嵌浏览器（子 WKWebView / Cookie 注入与回写）
│  ├─ src/db.rs                 # SQLite schema、迁移与 CRUD
│  ├─ src/crypto.rs             # AES-256-GCM + Keychain/文件主密钥
│  ├─ src/worker.rs             # worker 发现、命令构造、进程组清理
│  ├─ src/mcp.rs                # rmcp stdio server（9 个工具）
│  └─ tauri.conf.json           # 窗口、bundle、identifier
├─ frontend/                    # Leptos 0.8 前端（Rust → WASM）
│  ├─ src/main.rs               # 发布中心/账号矩阵/任务中心/设置 + 轮询
│  ├─ src/ipc.rs                # Tauri invoke 封装 + 类型
│  ├─ styles.css                # 夜间播控台视觉与响应式布局
│  ├─ fontface.css / fonts/     # 本地自托管 Noto Sans SC 可变字体（按 unicode-range 分片）
│  └─ Trunk.toml / index.html
├─ worker/
│  ├─ worker.py                 # JSON Lines 自动化 worker（fake + 真实适配）
│  ├─ declaration_patches.py    # 四平台作品类型/声明自动化的子类补丁
│  ├─ browser_profiles.py       # 账号持久化 Chromium 档案（patch async_playwright）
│  ├─ douyin_sms.py             # 抖音短信验证码实时消费与事件上报
│  ├─ progress.py               # 发布进度平滑推进与上游日志阶段映射
│  ├─ publish_status.py         # 发布后平台状态回显与作品管理页状态回查
│  ├─ video_frames.py           # 视频抓帧 / 自动生成 3:4 与 4:3 封面（OpenCV）
│  ├─ protocol.md               # Rust ↔ Python 协议
│  └─ upstream/UPSTREAM_COMMIT  # 上游固定 commit
├─ scripts/
│  ├─ env.sh                    # source 后启用项目隔离环境
│  ├─ setup.sh                  # 一键准备隔离工具链与依赖
│  ├─ build.sh / run.sh / test.sh
│  ├─ package-runtime.sh        # 生成自包含 release/VideoPublisher.app
│  ├─ clean.sh                  # 清理可重建构建缓存（--build / --stale）
│  ├─ worker_smoke.py           # Worker 侧冒烟测试
│  ├─ mcp_smoke.py              # MCP stdio 冒烟测试
│  └─ screenshot_ui.py          # 无头 Chromium + mock IPC 界面截图回归
├─ demo/
│  └─ README.md                 # 中文演示导览手册（带截图）
├─ docs/
│  ├─ ARCHITECTURE.md / ACCEPTANCE.md / PACKAGING.md
│  └─ screenshots/              # 界面截图（由 scripts/screenshot_ui.py 生成）
├─ ruff.toml                    # Python 静态检查配置
├─ NOTICE / LICENSE             # 第三方许可说明与 MIT 许可证
└─ app-icon.png / src-tauri/icons
```

## 已知限制

- **真实账号实发未验证**：没有真实测试账号，四平台完整扫码登录、发布、定时、抖音短信二次验证与声明自动化的真实链路尚未实发确认；上游与 QianFan-Sync 选择器可能随平台页面改版失效，首次实发需按 [`docs/ACCEPTANCE.md`](docs/ACCEPTANCE.md) 重点核对。
- **微博能力边界**：自动状态回查仅支持抖音/快手/视频号，微博作品请在账号矩阵内嵌网页或平台后台查看与管理。
- **Windows 未移植**：当前只支持 macOS Apple Silicon；Windows 的 Job Object 进程管理、Windows 凭证库、WebView2 Cookie 管理、安装器与依赖打包待后续实现，方案见 [`docs/PACKAGING.md`](docs/PACKAGING.md)。
- **签名与公证**：自包含包约 875MB（含 Python runtime 与 Chromium），未做 Developer ID 签名与公证，对外分发会被 Gatekeeper 拦截；轻量包按需下载 Chromium 的首次启动下载器尚未实现。
- **进度是阶段化估算**：发布进度由阶段上限 + 日志映射平滑推进，并非真实上传字节百分比；平台审核状态来自作品管理页文本探测。
- **平台页面自动化依赖 DOM**：`publish_status.py`、`declaration_patches.py` 依赖平台页面结构；改版后可能返回明确失败提示（fail-closed，不会盲目重复删除或降级声明）。
- **本地视频预览**：通过 Tauri asset 协议授权单个本地文件，不需要本地 HTTP 服务；极端编码 WebView 无法播放但视频仍可上传。视频抓帧基于 OpenCV，遇到无法解码的文件会提示，可手动上传封面。
- **MCP 仅 stdio**：未实现本机 HTTP 模式；扫码登录只能在桌面端完成。
- **草稿/素材库 UI**：后端已有 `drafts` 表与命令（发布页自动草稿已使用），独立素材库页面尚未实现；视频按本地路径引用，不复制文件。
- **真实模式下 `.app` 无终端日志**：直接双击 `.app` 时 Worker stderr 不显示在终端，调试建议用 `scripts/run.sh`，或从任务详情/日志抽屉查看 `logs/task_<id>.log`。

## 开源协作与贡献

欢迎提交 Issue 和 Pull Request：

- **报告问题**：请附上 macOS 版本、操作步骤、复现截图、相关任务日志尾部或错误码；**不要**在 Issue 中粘贴 Cookie、`storage_state`、主密钥、`app.db` 或真实账号敏感信息。
- **开发约定**：保持「Rust 负责产品逻辑、Python 只做浏览器自动化、无本地 HTTP 端口」的架构边界；不引入全局环境依赖；新功能尽量补充单测/冒烟测试。
- **提交前检查**：运行 `scripts/test.sh`；如改动界面，运行 `scripts/screenshot_ui.py` 更新截图并检查窄窗口（1120×720）与深色模式。
- **不要提交**：`.cache/`、`.toolchain/`、`.venv/`、`dist/`、`release/`、`worker/upstream/social-auto-upload/`、真实 Cookie/账号数据、`__pycache__` 等（均已在 `.gitignore` 中忽略）。

## 致谢

- [`social-auto-upload`](https://github.com/dreammis/social-auto-upload)（MIT）：四平台自动化内核。
- [Tauri](https://tauri.app/)（Apache-2.0 / MIT）、[Leptos](https://leptos.dev/)（MIT）、[rmcp](https://github.com/modelcontextprotocol/rust-sdk)（Apache-2.0）、[patchright / Playwright](https://github.com/Kaliiiiiiiiii-Vinyzu/patchright-python)（Apache-2.0）。
- [`QianFan-Sync`](https://github.com/QianFan-Sync/QianFan-Sync)（Apache-2.0）：作品类型/声明自动化交互流程与页面选择器思路参考（仅参考思路并重写为补丁子类，未使用其前端/后端框架）。
- 平台品牌图标参考 Simple Icons / Remix Icon 图形并在前端内联为 SVG。

## 许可证

本项目代码采用 [MIT License](LICENSE)，Copyright (c) 2026 video-publisher contributors。

第三方组件与上游项目的许可与归属说明详见 [`NOTICE`](NOTICE)。
