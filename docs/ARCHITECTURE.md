# 架构说明（v0.1.0-dev）

## 总览

```
┌──────────────────────────── Tauri 2 应用（VideoPublisher.app）───────────────────────────┐
│  WKWebView（Leptos 0.8 CSR，内嵌 WASM + 手写 CSS）                                        │
│      │  window.__TAURI__.core.invoke(command, args)  （进程内 IPC，无监听端口）              │
│      ▼                                                                                   │
│  Tauri commands（src-tauri/src/lib.rs）                                                   │
│      │                                                                                   │
│      ▼                                                                                   │
│  Core（src-tauri/src/core.rs，tokio 运行时）                                               │
│   ├─ SQLite（rusqlite bundled，WAL，`.cache/dev-data/app.db`）                            │
│   ├─ Cookie 保险箱：Keychain / 0600 文件主密钥 + AES-256-GCM；运行 worker 时临时解密       │
│   ├─ 登录管理：std 子进程 + 读取线程 + 登录态会话表；取消 = kill(-pid)                    │
│   ├─ 发布队列：tokio 串行 gate → tokio worker 子进程；进度/结果写库；取消/重试            │
│   └─ app_info / settings / drafts                                                         │
│                                                                                           │
│  同二进制 `--mcp` 入口（src-tauri/src/mcp.rs，rmcp 3.16）                                  │
│   └─ stdio MCP Server，8 个工具，直接复用 Core 的 SQLite/队列/校验逻辑                    │
└───────────────────────────────────────┬──────────────────────────────────────────────────┘
                                        │ stdin 一行 JSON；stdout 每行 JSON 事件（JSON Lines）
                         ┌──────────────▼───────────────┐
                         │ worker/worker.py（无界面）    │
                         │  ├─ --fake：演练登录/校验/发布 │
                         │  └─ 真实：social-auto-upload  │
                         │      主线 + patchright Chromium│
                         └───────────────────────────────┘
```

## 关键设计决策

1. **Rust 负责所有产品逻辑**：UI、IPC、SQLite、任务队列、校验、Cookie 加密、MCP、进程管理都在 Rust 进程内；Python 只做浏览器自动化，不能监听端口也不能直接被 MCP/前端调用。
2. **Worker 协议是 JSON Lines**：Rust 每次操作起一个 worker 子进程（`std_command` 用于长驻登录，`tokio_command` 用于 check/publish/ping）；worker 将真实 stdout 复制为协议通道后把 fd 1 重定向到 stderr，避免上游 `print`/日志污染协议。详见 `worker/protocol.md`。
3. **Cookie 保险箱**：
   - 上游路径约定：`conf.BASE_DIR` 保持为 `worker/upstream/social-auto-upload`（上游用 `BASE_DIR/utils/stealth.min.js` 等静态资源）；worker 在真实模式下重写 `sau_commands.<platform>.resolve_account_file`，使上游按应用数据目录的 `cookies/{platform}_{alias}.json` 读取登录态。
   - 主密钥 32 字节：优先存 Keychain（service `com.videopublisher.app`，account `cookie-master-key`）；失败时退回 `<data_dir>/master.key`（0600）。
   - 登录成功：worker 写出 `cookies/{platform}_{alias}.json` → Rust 读取 → AES-256-GCM（12 字节随机 nonce）加密存 `accounts.cookie_blob` → 删除明文。
   - 校验/发布：Rust 解密到 `cookies/`（目录 0700、文件 0600）→ 运行 worker → `reseal_cookie` 重新加密（若上游刷新了 Cookie）→ 删除明文。
   - 数据库只存密文；任务/登录日志不包含 Cookie 内容。
4. **无本地 HTTP 端口**：Tauri 2 使用进程内 IPC（`withGlobalTauri` + `window.__TAURI__.core.invoke`），没有 Flask/axum 服务、没有 CORS、没有未鉴权本地 API 风险；MCP 默认使用 stdio（由客户端 spawn），也不暴露端口。
5. **平台白名单与约束**：`models::platform_list()` 是唯一平台元数据源（含每平台 `declaration` 选项、默认值与原创/转载/AI 预设）；`publish_submit` 在后端再次校验（不只依赖前端），校验项包括平台合法性、账号归属与登录态、标题必填与长度（微博/抖音 30 字）、微博不支持定时、定时格式、封面路径存在性与微博封面大小、微博封面必填、`normalize_declaration` 声明选项合法性、视频号转载/原创冲突与自行拍摄时间地点必填。不合法的声明直接拒绝，不静默降级。
6. **作品类型与声明模型**：
   - 元数据：抖音 `contentDeclaration`（自主声明 6 项，无独立原创开关）；快手 `contentDeclaration`（作者声明 5 项）；视频号 `contentDeclaration`（视频标注 7 项）+ `isOriginal` 独立原创声明 + `originalCategory`（原创时必填）+ `repostSource`（转载时选填）+ `shootDate`/`shootRegion`（自行拍摄时必填）；微博 `videoType`（原创/二创/转载）+ `contentDeclaration` + `extraStatement`（可选补充声明）。
   - 一键预设：`declaration.presets.{original,repost,ai}` 定义四平台映射，前端“原创 / 转载 / AI 生成”按钮按 `platform_list` 返回的预设写入各平台表单，仍可单平台微调；MCP 调用方可直接读取同一份预设自行套用。
   - 自动化：`worker/worker.py` 将归一化后的字段写入 worker 请求；抖音直接传上游 `declaration`（若为空上游会默认选择“内容由AI生成”，因此始终显式传入）；快手/视频号/微博由 `worker/declaration_patches.py` 的 `Patched*` 子类在既有 `main()` 流程中接管声明步骤（不修改上游文件），用户显式选择的非空选项设置失败时抛错终止（fail-closed）；演练模式在任务结果 `declaration` 中回显收到的声明字段。
7. **进程清理**：所有 worker 子进程 `setsid()` 进入新会话/进程组；取消或退出时 `kill(-pid, SIGTERM/SIGKILL)` 回收 Python 与 Chromium 子进程。
8. **演练模式**：`settings.fake_mode`（初始值可由 `VIDEO_PUBLISHER_FAKE=1` 提供）传给 worker `--fake`，完整跑通登录二维码事件、Cookie 加密、校验、队列、进度、历史，并回显作品类型/声明字段，不访问真实平台。
9. **账号持久化浏览器档案**：`worker/browser_profiles.py` 在每个真实操作（login/check/publish）导入上游模块前，包装 `patchright.async_api.async_playwright`：上游 `chromium.launch()` 返回的 Browser 代理在 `new_context()` 时改为 `launch_persistent_context(<data_dir>/browser_profiles/<platform>_<accountId>, ...)`，并关闭启动自带的空白页；上游传入的 `storage_state` 作为种子只补齐档案中缺失的 Cookie（`context.add_cookies`）与 localStorage（`add_init_script` 仅写入缺失键），不覆盖持久化档案中较新的状态。登录与发布共用同一档案以保持设备指纹连续；worker 请求携带 `accountId`，Rust 删除账号时同步删除该档案目录；`context.storage_state(path=...)` 仍将刷新后的 Cookie 写回文件供 Rust 重新加密。
10. **抖音短信二次验证**：`publish` 任务运行中若平台要求短信验证，`worker/douyin_sms.py` 包装上游 `_read_verify_code`：优先实时消费 `<data_dir>/verify_code.txt`（由 Rust `task_submit_sms_code` 校验 4–8 位数字后以 0600 写入），同时兼容上游目录 `verify_code.txt`；没有验证码时输出一次 `sms_required` 事件，读到后输出 `sms_submitted`。Core 在 `tasks` 表新增 `awaiting_input` 列（旧库自动 `ALTER TABLE` 迁移），`sms_required` 置为 `sms_code`、提交/结束/取消/重试时清除；前端在任意页面检测到等待任务即弹出全局验证码输入框，提交后任务继续，无需重建。旧版数据库迁移与状态流转有单测覆盖。
11. **视频预览与自动封面**：Tauri 开启 `protocol-asset` 特性与 `assetProtocol.enable`；`video_analyze` 命令先对选中视频做 `asset_protocol_scope().allow_file(canonical)` 与 `derived_covers` 目录授权，再在 `spawn_blocking` 中调用 `worker/video_frames.py`（OpenCV）返回 `VideoAnalysis`（时长/分辨率/帧率/6 张候选帧缩略图 data URL 及落盘的 3:4 竖版、4:3 横版裁剪 JPEG 路径）；前端用 `<video controls>` 通过 `convertFileSrc` 播放本地视频，默认把首帧路径写入 `coverPortrait` / `coverLandscape`，点击候选帧或上传本地图片（`allow_asset_file` 授权预览）即可更换首图。`publish_submit` 对 `cover_required` 平台（微博）在未传封面时自动调用 `extract_auto_cover` 抓取首帧兜底，再执行 <5MB 与文件存在性校验。派生封面缓存位于 `<data_dir>/derived_covers/v_<hash>/`。
12. **仿融媒宝发布页布局**：左侧为视频预览与默认视频信息（标题、简介、话题标签 chips、定时发布）；右侧为平台图标栏（勾选是否发布 + 点击切换当前设置平台）与当前平台设置面板（账号、封面预览/「视频中截取」/「上传封面」、平台独立标题、独立视频简介、作品类型与声明）。平台独立标题/简介保存在前端 `PlatformExtra` 中，提交时非空则覆盖默认值写入该平台 `PublishItem.title`/`desc`（后端本来就是按平台逐项校验与传参，无需额外 schema 变更）；标题上限按平台校验（抖音/微博 30 字，视频号独立标题输入 16 字上限）。
13. **发布状态回显与平滑进度**：
    - 状态回显：`worker/publish_status.py` 通过 `browser_profiles` 的上下文关闭前钩子，在发布成功关闭浏览器前扫描当前管理/结果页（优先按标题定位作品卡片，只取可见文本，避免隐藏模板误判），将 `publishStatus {state,label,raw,checkedAt}` 写入 `result.data`。任务状态仍为 `success`（提交动作完成），前端从 `result.publishStatus.state` 映射徽标「已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存」，任务消息同步为对应文案。已完成任务点击「刷新状态」调用新 Tauri 命令 `task_refresh_status` → Rust `Core::task_refresh_status` → worker `status` 子命令打开平台作品管理页按标题重新扫描（抖音/快手/视频号；微博暂不支持自动回查）。
    - 平滑进度：`worker/progress.py` 的 `ProgressTracker` 每 0.55s 小步推进但受当前阶段上限约束，并通过 loguru sink 把上游日志关键字映射到阶段（启动浏览器/校验/打开页面/上传/填写信息/声明/合集/封面/提交/平台已接收）；Rust 进度解析支持浮点并四舍五入为整数入库；前端任务/账号轮询由 1500ms 缩短至 600ms，任务列表 `<For>` 改为按 task id 复用 `TaskRow`（内部响应式更新）使 `.progress-bar` 的 `width 0.55s linear` 过渡持续生效，避免大段跳动。
14. **账号矩阵内置浏览器视图与作品资产/撤销**：
    - 登录：`Core::login_start` 按设置的 headless 参数调起 worker `login`，worker 访问平台真实登录页并把二维码经 `qr` 事件推送到前端；账号矩阵右侧内置浏览器视图（Leptos 原生渲染，含模拟地址栏、刷新按钮、平台管理与作品管理页 URL）在未登录/登录失效时自动触发并展示实时二维码与登录状态，登录成功后自动切换为账号信息与作品资产视图。说明：该视图不是 iframe 嵌入平台页面（平台禁止第三方 iframe 登录），而是应用内直接访问平台数据并可视化呈现；所有真实访问仍由同一持久化浏览器档案完成。
    - 作品资产：`worker/works.py`（worker 方法 `works`，`action=list/delete`）复用同一持久化档案打开作品管理页；抖音通过页内 `fetch('/janus/douyin/creator/pc/work_list')`，快手拦截 `photo/list` 响应，视频号拦截 `mmfinderassistant-bin/post/post_list` 响应，解析为 `PlatformWork {workId,title,publishTime,url,workType,status,statusState}`；状态通过 `publish_status._scan_page` 尽力补充。
    - 撤销发布：`Core::work_delete` → worker `works/delete` 按标题在管理页标记作品卡片（`_MARK_CARD_JS` 优先选择包含交互元素的卡片，多个同名作品会 fail-safe 拒绝），尝试勾选复选框批量删除（快手）或「…」触发器菜单 → 删除 → 确认弹窗（`_FIND_TEXT_JS` / `_FIND_CONFIRM_JS` 只匹配可见元素），随后重新拉取列表确认作品消失；任一步无法确认都会报错且不重复删除。
    - 前端账号矩阵（`AccountsView`）：左侧平台 + 账号列表，右侧 `AccountWorksPanel` / 登录二维码视图；独立「作品资产」页（`AssetsView`）同样展示/删除作品。发布页提交按钮移入固定底部悬浮 Dock（`.publish-dock`，`position: fixed`），并移除 `.page` 动画中的 transform（避免其成为 fixed 子元素的包含块导致按钮随页面滚动），页面预留底部空间。

## 平台映射

| 业务平台 | 平台键 | 上游模块 | 定时 | 标题上限 | 封面 | 声明 / 标注 |
|---|---|---|---|---|---|---|
| 抖音 | `douyin` | `uploader.douyin_uploader.main` | 支持 | 30（产品层约束） | 3:4 + 4:3 | 自主声明 6 项（无独立原创开关） |
| 快手 | `kuaishou` | `uploader.ks_uploader.main` | 支持 | 无 | 单封面（3:4 优先） | 作者声明 5 项（补丁选择） |
| 视频号 | `tencent` | `uploader.tencent_uploader.main` | 支持 | 无 | 3:4 + 4:3，支持草稿/短标题/合集 | 视频标注 7 项 + 原创声明/原创类型 + 转载来源/拍摄信息 |
| 微博 | `weibo` | `uploader.weibo_uploader.main` | 不支持 | 30 | 单封面必填（<5MB） | 视频类型（原创/二创/转载）+ 内容声明 + 补充声明 |

> 上游主线 `sau_commands/tencent.py` 实际默认注册了定时参数，微博模块无定时参数；产品层按 `models::supports_schedule` 控制。

## 数据表

- `accounts(id, platform, account_name, nickname, status, cookie_file, cookie_blob, last_checked_at, created_at, updated_at)`，`UNIQUE(platform, account_name)`。
- `tasks(id, platform, account_id, account_name, title, status, progress, message, payload_json, result_json, awaiting_input, created_at, updated_at)`；`awaiting_input` 为 `sms_code` 时表示任务正在等待用户输入短信验证码（旧库启动时自动补列）。
- `settings(key, value)`：`fake_mode`、`headless`、`max_history`。
- `drafts(id, name, payload_json, created_at, updated_at)`（后端就绪，前端待接）。
- 文件系统：`cookies/`（运行期临时明文 Cookie，0600）、`qrcodes/`、`browser_profiles/<platform>_<accountId>/`（账号持久化 Chromium 档案，删除账号时清理）、`verify_code.txt`（运行短信验证时的临时验证码文件，0600，任务结束清理）、`derived_covers/v_<hash>/`（视频自动抓取的候选封面与裁剪封面缓存）。

## 后续演进

- **真实模式调校**：拿到测试账号后按 `docs/ACCEPTANCE.md` 跑实发；根据失败日志修正 worker 参数映射（封面、草稿等字段已透传上游请求结构但未逐项实测；四平台作品类型/声明自动化已按 QianFan-Sync/上游选择器实现，需逐一确认页面 DOM、选项文案与弹窗流程是否与当前线上版本一致）；同时验证账号持久化浏览器档案对抖音短信二次验证的降低效果，以及应用内短信验证码弹窗在真实发布中的端到端流程。
- **自包含 .app**：把 Python venv、Chromium、worker 源码复制进 `VideoPublisher.app/Contents/Resources/`，`WorkerConfig::discover` 已预留 `../Resources/worker` 探测分支；随后脱离项目目录也能运行（数据目录回退到 Application Support）。
- **Windows 迁移**：Rust 代码仅 `worker.rs` 进程组、`crypto.rs` Keychain 有 `cfg(unix)` 分支；替换为 Job Object / Windows Credential Manager + DPAPI，Windows 运行时组装（python embeddable、chromium win64）与 WebView2 检查即可。
- **Agent 能力**：MCP 现为 stdio 8 工具；如需桌面端常驻 + MCP 子进程共享登录态，可增加 Unix Socket 控制通道与本机 HTTP（仅 127.0.0.1 + Token）。
