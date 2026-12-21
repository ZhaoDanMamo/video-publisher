# 融媒发布台 · 演示导览手册

> 这是 **融媒发布台（video-publisher）** 的中文演示导览：用真实应用界面截图 + 操作流程，带你快速了解这个「一次编辑，一键分发抖音 / 快手 / 视频号 / 微博」的 macOS 桌面工具。

![融媒发布台 · 发布中心就绪态](../docs/screenshots/publish-ready.png)

## 目录

- [1. 演示说明与截图来源](#1-演示说明与截图来源)
- [2. 一分钟了解产品](#2-一分钟了解产品)
- [3. 界面与场景导览](#3-界面与场景导览)
  - [3.1 发布中心：一屏完成四平台发布](#31-发布中心一屏完成四平台发布)
  - [3.2 作品类型与声明：一键套用 + 按平台自定义](#32-作品类型与声明一键套用--按平台自定义)
  - [3.3 任务与审核：状态回显、时间线与日志抽屉](#33-任务与审核状态回显时间线与日志抽屉)
  - [3.4 作品资产：封面列表与撤销删除](#34-作品资产封面列表与撤销删除)
  - [3.5 系统设置：数据维护、备份恢复与 MCP 配置](#35-系统设置数据维护备份恢复与-mcp-配置)
  - [3.6 深色模式与视觉细节](#36-深色模式与视觉细节)
- [4. 演练模式体验步骤（无需真实账号）](#4-演练模式体验步骤无需真实账号)
- [5. 真实模式演示流程](#5-真实模式演示流程)
- [6. MCP 演示（让 Agent 调用发布能力）](#6-mcp-演示让-agent-调用发布能力)
- [7. 复现截图与回归测试](#7-复现截图与回归测试)
- [8. 演示场景与截图对照表](#8-演示场景与截图对照表)
- [9. 常见问题与注意事项](#9-常见问题与注意事项)

## 1. 演示说明与截图来源

- **截图来源**：本手册与根目录 README 中的截图由 [`scripts/screenshot_ui.py`](../scripts/screenshot_ui.py) 使用**真实构建产物 `dist` 前端**（Leptos WASM + 手写 CSS）在无头 Chromium 中渲染，通过 mock `window.__TAURI__` 注入示例平台/账号/视频/任务数据生成。
- **不接触真实平台**：截图过程不访问任何平台、不登录真实账号、不写应用数据；截图中的账号名、作品、任务均为演示数据。
- **与实机关系**：截图用于展示界面的真实渲染效果与交互状态；真实平台登录与发布验收清单见 [`../docs/ACCEPTANCE.md`](../docs/ACCEPTANCE.md)。
- **重新生成**：

  ```bash
  source scripts/env.sh
  python scripts/screenshot_ui.py --out docs/screenshots --scale 1
  ```

## 2. 一分钟了解产品

融媒发布台是一个本地优先的 macOS 桌面应用（Tauri 2 + Rust + Leptos WASM + Python Worker）：

1. **选一条视频**：本地预览、自动抓取 6 张候选封面帧，生成 3:4 竖版与 4:3 横版封面。
2. **填一次信息**：默认标题（选填）、简介、最多 9 个话题标签、定时发布（微博除外）。
3. **按平台微调**：右侧四平台图标栏自由勾选平台，每个平台可单独设置标题/简介/声明；顶部「原创 / 转载 / AI 生成」一键套用四平台。
4. **App 内扫码登录**：账号矩阵直接内嵌平台官方网页（WKWebView），在应用内扫码、查看作品、撤销删除，支持每账号独立数据档案。
5. **一键发布**：发布前检查 Dock 实时提示待处理项，点击即可直达修复；提交后进入任务中心查看进度与审核状态。
6. **Agent 联动**：同一可执行文件以 `--mcp` 提供 stdio MCP 服务（9 个工具），可查询账号、提交发布、跟踪/取消任务与回查平台状态。

## 3. 界面与场景导览

### 3.1 发布中心：一屏完成四平台发布

#### 发布前检查：所有待处理项可点击直达

选择视频前，底部悬浮 Dock 会汇总当前阻塞项（未选视频、平台未登录/失效、微博需要封面、标题超限、声明缺失等）。每个橙色 chip 都可点击：点击「选择视频素材」直接拉起文件选择；点击「快手未登录 · 去扫码登录」会带着目标平台跳转到账号矩阵；点击平台相关设置项会切换到对应平台并滚动到对应字段。

![发布前检查：待处理项可点击直达](../docs/screenshots/publish-blockers.png)

#### 账号未登录：平台面板提供「去登录」入口

每个平台只保留 1 个发布账号。账号未登录或登录失效时，平台设置面板显示「未登录账号，发布前需扫码登录」与「去登录」按钮，点击进入账号矩阵的对应平台（从发布页进入时工具栏显示「返回发布中心」，返回后发布页表单内容保留）。

![平台未登录：去登录入口](../docs/screenshots/publish-account-entry.png)

#### 发布准备就绪：固定 Dock + 粘性设置面板

- 左侧：本地视频预览（时长 / 分辨率 / 帧率）、默认标题（选填，显示字数）、视频简介、话题标签 chips、定时发布快捷项。
- 右侧：四平台勾选/切换栏 + 当前平台设置（只读默认账号、封面预览与更换、平台独立标题/简介、作品类型与声明）。
- 底部 Dock：待处理项清零后显示绿色「视频就绪 / 4 个平台账号就绪 / 声明与封面已检查」，主按钮显示「一键发布到 4 个平台」。Dock 固定在视口底部，左侧表单滚动时右侧设置面板粘性吸顶并可独立滚动。

![发布准备就绪：固定 Dock + 粘性发布设置](../docs/screenshots/publish-ready.png)

#### 作品类型一键套用：按平台自定义

顶部三张预设卡（原创 / 转载 / AI 生成）可一键同步四平台声明；每张卡右侧的「自定义」打开弹窗，可分别设置：

- 抖音：自主声明选项
- 快手：作者声明选项
- 视频号：视频标注选项 + 是否同时声明原创
- 微博：内容声明选项 + 视频类型

保存后写入 SQLite，下次启动/点击直接沿用；弹窗内可「恢复默认」。

![作品类型一键套用：按平台自定义](../docs/screenshots/preset-editor.png)

#### 提交成功：任务已进入队列

点击发布后，Dock 切换为「已提交 4 个任务 · 查看进度 →」，右上角弹出成功 Toast；点击链接直达「任务与审核」。

![提交成功：Dock 显示查看进度入口](../docs/screenshots/publish-submitted.png)

### 3.2 作品类型与声明：一键套用 + 按平台自定义

| 平台 | 声明 / 标注字段 |
|---|---|
| 抖音 | 自主声明（6 项，无独立原创开关；始终显式传入，避免上游默认 AI） |
| 快手 | 作者声明（5 项，声明选项设置失败 fail-closed 终止） |
| 视频号 | 视频标注（7 项）+ 原创声明 / 原创类型（原创时必填）+ 转载来源 / 拍摄日期与地点 |
| 微博 | 视频类型（原创 / 二创 / 转载）+ 内容声明（新旧版）+ 补充声明（可选） |

校验规则由前后端共同执行：平台合法性、账号归属与登录态、标题选填（非空时抖音/微博 ≤ 30 字）、微博不支持定时、微博封面必填且 < 5MB（缺失时后端自动抓取视频首帧兜底）、定时时间须晚于当前至少 1 分钟、简介长度（快手 500 / 其他 1000）、视频号转载与原创冲突、自行拍摄日期地点必填等。多平台提交采用两阶段校验，校验失败不会留下部分已创建任务。

### 3.3 任务与审核：状态回显、时间线与日志抽屉

#### 任务中心：审核状态回显、筛选、搜索与四格统计

任务卡片展示平台审核状态徽标（已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存）、平台原始文案、最近检查时间、状态变更记录、自动重试次数与错误码/日志路径。顶部四格统计（进行中 / 审核中已提交 / 已发布 / 失败未通过）配合平台/状态筛选和关键词搜索。

- 真实成功任务按 1/3/5/10 分钟退避自动回查平台审核状态（最多 14 次）；
- 支持手动「回查状态」；
- 微博暂不支持自动回查，无标题作品禁用回查以避免误读其他作品；
- 状态变为已发布/未通过时弹出 Toast 通知。

![任务中心：平台审核状态回显 / 筛选 / 状态时间线](../docs/screenshots/tasks-status.png)

#### 任务详情与日志抽屉

点击任务卡片「详情」打开右侧玻璃抽屉，集中展示：

- 平台审核状态、检查次数、失败回查次数、状态时间线；
- 心跳时间、下次自动回查、批次 / 请求 ID；
- 错误码与可读诊断提示、失败现场文件（截图 / 页面文本）；
- 发布日志尾部（`logs/task_<id>.log`，最多 64KB / 200 行），支持「刷新日志」「打开日志目录」；
- 发布参数与结果 JSON（含声明回显）。

![任务详情与日志抽屉](../docs/screenshots/task-detail-drawer.png)

#### 发布失败与自动重试

- 结构化错误码：`LOGIN_REQUIRED / TIMEOUT / RISK_CONTROL / FILE_ERROR / NETWORK / PLATFORM_UI / PLATFORM_REJECTED / SMS_REQUIRED / HEARTBEAT_TIMEOUT / WORKER_EXITED / WORKER_START_FAILED` 等。
- 可自动重试：`NETWORK / TIMEOUT / HEARTBEAT_TIMEOUT / WORKER_EXITED / WORKER_START_FAILED`（默认最多 2 次，延迟递增）。
- 不自动重试：`LOGIN_REQUIRED / RISK_CONTROL / PLATFORM_UI / PLATFORM_REJECTED / FILE_ERROR / SMS_REQUIRED`。
- 手动重试仅允许 `failed / cancelled` 任务，避免成功任务重复发布；抖音触发短信验证时全局弹窗输入验证码，任务自动继续。
- 取消任务会终止 Worker 进程组（Python + Chromium 子进程一并回收）。

### 3.4 作品资产：封面列表与撤销删除

账号矩阵右侧可直接在平台官方作品管理页查看/撤销作品；独立「作品资产」页则通过 `worker/works.py` 读取抖音 / 快手 / 视频号作品列表，自动使用该平台唯一账号，进入或切换平台即自动读取：

- 展示作品封面缩略图（62×82）、标题（无标题显示占位提示）、发布时间、平台状态与作品 ID；
- 支持「刷新作品」；点击「撤销并删除」弹出二次确认（带封面与标题），确认后自动重新拉取列表确认作品已移除；
- 无标题作品禁用自动删除并提示到平台后台处理；微博在独立页暂未适配。

![作品资产：封面缩略图 / 状态 / 撤销删除](../docs/screenshots/assets-works.png)

![删除确认：不可恢复二次确认](../docs/screenshots/assets-delete-confirm.png)

### 3.5 系统设置：数据维护、备份恢复与 MCP 配置

- 演练模式 / 真实模式开关（即时自动保存，无「保存设置」按钮）；
- 无头浏览器开关、历史条数；
- 「数据与维护」：打开日志 / 失败现场 / 备份目录，数据库一致性备份（`VACUUM INTO`，保留最近 10 份），从备份恢复（二次确认，恢复前自动生成 `pre_restore_*.db` 并校验 `quick_check`/表结构/无运行中任务），清理可重建缓存；
- 本机信息（数据目录、Python 版本、Worker 脚本、上游 commit、Chromium 目录）；
- MCP 配置片段（一键复制到 Claude Desktop / Codex / OpenCode 等）。

![系统设置：数据与维护 / 备份列表 / 恢复确认](../docs/screenshots/settings-maintenance.png)

### 3.6 深色模式与视觉细节

界面支持跟随系统 `prefers-color-scheme: dark` 自动切换深色模式；在 `prefers-reduced-transparency` 下自动回退高不透明度表面，在 `prefers-reduced-motion` 下减少动效，并提供 `:focus-visible` 键盘焦点样式与 `Escape` 关闭弹窗。

![深色模式（跟随系统）](../docs/screenshots/publish-dark.png)

## 4. 演练模式体验步骤（无需真实账号）

演练模式不访问真实平台、不发布真实视频，适合体验界面与任务链路：

1. **准备环境**

   ```bash
   bash scripts/setup.sh
   source scripts/env.sh
   scripts/build.sh
   scripts/run.sh
   ```

2. **开启演练模式**：进入左侧「系统设置」，打开「演练模式」开关（即时保存）；或启动前执行 `export VIDEO_PUBLISHER_FAKE=1`。
3. **查看账号矩阵（可选）**：进入「账号矩阵」，右侧内嵌网页始终加载平台真实页面（演练模式不会伪造登录/账号）；未登录时可看到平台官方二维码页面。
4. **准备一个可发布账号**：演练模式发布仍需要存在已登录账号。可先在真实模式完成一次平台扫码登录，再切回演练模式体验队列（也可在测试数据目录构造演练账号）。
5. **在发布中心提交**：
   - 点击「选择视频」，选择任意本地 `.mp4` / `.mov`（演练模式不检查文件是否存在）；
   - 填写标题/简介/话题，勾选平台（每个平台需要有效账号）；
   - 点击「一键发布到 N 个平台」。
6. **查看任务与审核**：
   - 进入「任务与审核」，查看平滑进度，约 2 秒后任务变为「发布成功（演练模式）」；
   - 打开「详情」查看演练结果 JSON（包含作品类型与声明回显）；
   - 在「系统设置 → 数据与维护」中可打开日志/失败现场目录或备份/恢复数据库。

> 演练模式不会写入真实平台；`worker/worker.py --fake` 可独立运行冒烟：
>
> ```bash
> source scripts/env.sh
> printf '{}' | python worker/worker.py ping --fake
> printf '{"platform":"douyin","accountName":"demo"}' | python worker/worker.py login --fake
> ```

## 5. 真实模式演示流程

> 真实模式需要真实平台账号与测试视频；截至当前版本，真实发布链路尚未完成实发验收，请按 [`../docs/ACCEPTANCE.md`](../docs/ACCEPTANCE.md) 逐项确认。

1. **关闭演练模式**：系统设置中关闭「演练模式」。
2. **账号矩阵扫码登录**：
   - 左侧选择平台（抖音 / 快手 / 视频号 / 微博），无账号时点击「扫码登录」；
   - 右侧子 WKWebView 直接加载平台官方登录页，用手机扫码；
   - 登录成功后账号自动落库并进入平台作品管理页，可直接查看账号与作品、撤销/删除作品；
   - 每个平台只保留 1 个账号，登录失效时重新扫码会更新同一账号。
3. **发布中心提交**：
   - 选择真实视频，等待自动抓帧与封面生成；
   - 按平台补充标题/简介/声明与封面；
   - 底部 Dock 检查全部通过后提交。
4. **任务与审核**：
   - 查看进度与平台状态回显；
   - 抖音触发短信验证时在弹窗输入验证码；
   - 真实成功任务会自动/手动回查审核状态（微博到后台查看）。
5. **作品资产**：进入「作品资产」页或直接在账号矩阵官方网页管理作品。

更多真实账号验收细节（逐平台步骤、布局检查、Cookie 注入回写、声明自动化核对项）见 [`../docs/ACCEPTANCE.md`](../docs/ACCEPTANCE.md)。

## 6. MCP 演示（让 Agent 调用发布能力）

1. 构建应用后，在「系统设置 → MCP 接入」复制配置（或手动写入 MCP 客户端配置）：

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

2. 重启 MCP 客户端，`tools/list` 应看到 9 个工具：

   `platform_list`、`account_list`、`account_check`、`video_publish`、`task_list`、`task_get`、`task_refresh_status`、`task_cancel`、`publish_history`。

3. 典型调用顺序：

   ```text
   platform_list        → 查看四平台字段约束、声明选项与原创/转载/AI 预设
   account_list         → 确认已登录账号与状态
   video_publish        → 提交发布任务（可指定 wait / requestId / allowDuplicate）
   task_get / task_list → 查看进度、结果、publishStatus 与 awaitingInput
   task_refresh_status  → 回查平台审核状态（抖音/快手/视频号）
   task_cancel          → 取消排队中或运行中的任务
   publish_history      → 查询发布历史
   ```

4. 说明：
   - 演练模式开关保存在 SQLite `settings` 表，MCP 与桌面端读同一数据库即共享模式；
   - 扫码登录只能在桌面端「账号矩阵」完成；
   - 抖音短信验证触发时，`task_get` 的 `awaitingInput` 为 `sms_code`，可在桌面端弹窗输入或写入 `<数据目录>/verify_code.txt`。

## 7. 复现截图与回归测试

```bash
# 1) 初始化环境（首次）
bash scripts/setup.sh
source scripts/env.sh

# 2) 运行完整测试（clippy + ruff + Rust 单测 + Worker 冒烟 + MCP 冒烟）
scripts/test.sh

# 3) 重新生成界面截图（无头 Chromium + mock IPC，不访问平台/不写应用数据）
python scripts/screenshot_ui.py --out docs/screenshots --scale 1

# 4) 单独运行 Worker 演练冒烟
printf '{}' | python worker/worker.py ping --fake
```

截图脚本生成以下文件：

| 文件 | 场景 |
|---|---|
| `publish-blockers.png` | 发布前检查：待处理项可点击直达 |
| `publish-account-entry.png` | 平台未登录：账号区「去登录」入口 |
| `publish-ready.png` | 发布准备就绪：固定 Dock + 粘性设置面板 |
| `preset-editor.png` | 作品类型一键套用：按平台自定义弹窗 |
| `publish-submitted.png` | 提交成功：Dock 显示查看进度入口 |
| `tasks-status.png` | 任务中心：审核状态、筛选与时间线 |
| `task-detail-drawer.png` | 任务详情与日志抽屉 |
| `assets-works.png` | 作品资产：封面列表与操作 |
| `assets-delete-confirm.png` | 作品删除二次确认弹窗 |
| `settings-maintenance.png` | 设置页：数据与维护 / 备份恢复确认 |
| `publish-dark.png` | 深色模式（跟随系统） |

## 8. 演示场景与截图对照表

| 演示场景 | 准备工作 | 关键观察点 | 对应截图 |
|---|---|---|---|
| 首次打开发布中心 | 启动应用 | 空状态提示、四平台预设卡、底部 Dock 待处理项 | `publish-blockers.png` |
| 账号缺失引导 | 仅抖音/视频号登录 | 切换快手平台，账号区显示「去登录」 | `publish-account-entry.png` |
| 完整发布准备 | 补齐四平台账号、选择视频 | 自动封面、标题/简介/话题/定时、Dock 全部就绪 | `publish-ready.png` |
| 声明预设自定义 | 点击预设卡「自定义」 | 四平台声明选项、视频号原创开关、微博视频类型 | `preset-editor.png` |
| 提交多平台任务 | 点击一键发布 | Toast + Dock 显示已提交任务数与查看进度入口 | `publish-submitted.png` |
| 审核状态跟踪 | 打开任务与审核 | 审核中/已发布/未通过徽标、平台原文、时间线、统计 | `tasks-status.png` |
| 任务排查 | 点击任务「详情」 | 错误码、日志尾部、发布参数与结果 JSON | `task-detail-drawer.png` |
| 作品管理 | 进入作品资产 | 封面缩略图、状态、无标题作品处理 | `assets-works.png` |
| 撤销作品确认 | 点击「撤销并删除」 | 不可恢复提示、封面+标题确认 | `assets-delete-confirm.png` |
| 数据维护 | 进入系统设置 | 备份列表、恢复二次确认、MCP 配置片段 | `settings-maintenance.png` |
| 深色模式 | 系统切换深色外观 | 磨砂深色表面与可读性 | `publish-dark.png` |

## 9. 常见问题与注意事项

**Q：截图是真实账号发布后的截图吗？**
A：不是。截图由真实前端构建产物 + mock 数据渲染，用于展示界面状态；不包含真实账号、Cookie 或平台数据。真实账号实发验收清单见 [`../docs/ACCEPTANCE.md`](../docs/ACCEPTANCE.md)。

**Q：演练模式可以模拟登录吗？**
A：演练模式不会伪造登录/账号。账号矩阵右侧内嵌浏览器始终加载平台真实网页；要体验发布队列，请先在真实模式扫码登录账号，或使用包含测试账号的数据目录。

**Q：数据保存在哪里？**
A：开发运行默认在 `<项目>/.cache/dev-data`；自包含 `.app` 默认在 `~/Library/Application Support/com.videopublisher.app`；可用 `VIDEO_PUBLISHER_DATA_DIR` 覆盖。Cookie 以 AES-256-GCM 密文存于 SQLite，不落明文。

**Q：删除作品后能恢复吗？**
A：不能。独立作品资产页的删除走平台侧撤销/删除逻辑，操作前有二次确认；删除后会重新拉取列表确认。无标题作品无法按标题自动定位，已禁用自动删除。

**Q：第一次构建很慢或占用磁盘较多？**
A：首次会下载项目内 Rust 工具链、Python 3.12、patchright Chromium（约 500MB）与 Cargo 依赖并编译；开发缓存可用 `scripts/clean.sh --stale` 或 `scripts/clean.sh --build` 清理（保留账号数据与工具链）。

**Q：真实发布失败怎么办？**
A：打开任务「详情」查看错误码、诊断提示、失败现场（`failures/` 截图与页面文本）以及 `logs/task_<id>.log` 日志尾部；常见错误码含义可在根目录 [`README.md`](../README.md) 与 [`../docs/ARCHITECTURE.md`](../docs/ARCHITECTURE.md) 中查看。
