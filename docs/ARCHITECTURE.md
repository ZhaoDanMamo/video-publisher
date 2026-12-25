# 架构说明（v0.1.1-dev）

## 总览

```
┌──────────────────────────── Tauri 2 应用（VideoPublisher.app）───────────────────────────┐
│  主 WKWebView（Leptos 0.8 CSR，内嵌 WASM + 手写 CSS）                                     │
│   └─ 账号矩阵页：左侧平台/账号列表 + 浏览器工具栏；右侧占位区坐标经 IPC 同步给子 WebView   │
│  子 WKWebView（Tauri unstable multiwebview，每个账号独立 WKWebsiteDataStore）             │
│   └─ 直接加载平台真实网页（扫码登录 / 创作者中心 / 作品管理页，原生撤销删除）              │
│      │  window.__TAURI__.core.invoke(command, args)  （进程内 IPC，无监听端口）              │
│      ▼                                                                                   │
│  Tauri commands（src-tauri/src/lib.rs）                                                   │
│      ├─ embedded（src-tauri/src/embedded.rs，子 WebView 生命周期 / Cookie 注入与回写）     │
│      ▼                                                                                   │
│  Core（src-tauri/src/core.rs，tokio 运行时）                                               │
│   ├─ SQLite（rusqlite bundled，WAL，`.cache/dev-data/app.db`）                            │
│   ├─ Cookie 保险箱：Keychain / 0600 文件主密钥 + AES-256-GCM；运行 worker 时临时解密       │
│   ├─ 登录管理（备用 worker login 子进程）/ 内嵌浏览器登录态双向同步（storage_state）      │
│   ├─ 发布队列：tokio 信号量并发 + 账号锁 → worker 子进程；进度/结果写库；取消/重试      │
│   └─ app_info / settings / drafts                                                         │
│                                                                                           │
│  同二进制 `--mcp` 入口（src-tauri/src/mcp.rs，rmcp 3.16）                                  │
│   └─ stdio MCP Server，9 个工具，直接复用 Core 的 SQLite/队列/校验逻辑                    │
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
2. **Worker 协议是 JSON Lines**：Rust 每次操作起一个 worker 子进程（`tokio_command` 用于 check/publish/works/status/ping；`std_command` 长驻 `login` 子进程及 `account_login_*` 命令保留为 CLI/备用链路，桌面端账号矩阵现已改用应用内嵌浏览器扫码）；worker 将真实 stdout 复制为协议通道后把 fd 1 重定向到 stderr，避免上游 `print`/日志污染协议。详见 `worker/protocol.md`。
3. **Cookie 保险箱**：
   - 上游路径约定：`conf.BASE_DIR` 保持为 `worker/upstream/social-auto-upload`（上游用 `BASE_DIR/utils/stealth.min.js` 等静态资源）；worker 在真实模式下重写 `sau_commands.<platform>.resolve_account_file`，使上游按应用数据目录的 `cookies/{platform}_{alias}.json` 读取登录态。
   - 主密钥 32 字节：优先存 Keychain（service `com.videopublisher.app`，account `cookie-master-key`）；失败时退回 `<data_dir>/master.key`（0600）。
   - 登录态写入（单一路径）：账号矩阵内嵌浏览器检测到登录成功后，Rust 读取子 WKWebView 的 Cookie（macOS 原生 `WKHTTPCookieStore`，保留 `.douyin.com` 等 Domain 前导点）与 localStorage，合并成 Playwright `storage_state` JSON（`{cookies, origins}`）→ AES-256-GCM（12 字节随机 nonce）加密存 `accounts.cookie_blob`；备用 worker `login` 生成的明文 `cookies/{platform}_{alias}.json` 同样由 Rust 加密入库后删除。
   - 校验/发布/作品任务：Rust 解密到 `cookies/`（目录 0700、文件 0600）→ 运行 worker → `reseal_cookie` 重新加密（若上游刷新了 Cookie）→ 删除明文。`browser_profiles._seed_context` 把 storage_state 作为种子补齐 Chromium 持久化档案中缺失的 Cookie 与 localStorage。
   - 数据库只存密文；任务/登录日志不包含 Cookie 内容。
4. **无本地 HTTP 端口**：Tauri 2 使用进程内 IPC（`withGlobalTauri` + `window.__TAURI__.core.invoke`），没有 Flask/axum 服务、没有 CORS、没有未鉴权本地 API 风险；MCP 默认使用 stdio（由客户端 spawn），也不暴露端口。
5. **平台白名单与约束**：`models::platform_list()` 是唯一平台元数据源（含每平台 `declaration` 选项、默认值与原创/转载/AI 默认预设）；用户自定义的一键套用映射单独持久化在 `settings.declaration_preset_overrides`（`preset_overrides_get` / `preset_override_save` / `preset_override_reset` 命令，按 `original|repost|ai` 存四平台映射），`Core::save_preset_override` 用 `normalize_preset_action` 按平台真实选项校验并规范化：非法声明/视频类型拒绝、微博视频类型缺省补「原创」、视频号「内容为转载 + 原创」拒绝，未提交的平台自动补齐系统默认值，恢复默认仅清空对应预设；`publish_submit` 在后端再次校验（不只依赖前端），校验项包括平台合法性、账号归属与登录态、**标题选填**（非空时限制长度：微博/抖音 30 字；与融媒宝一致，worker 侧通过 `allow_empty_title_on` 放行上游空标题校验且表单不写占位文案）、微博不支持定时、定时格式、封面路径存在性与微博封面大小、微博封面必填、`normalize_declaration` 声明选项合法性、视频号转载/原创冲突与自行拍摄时间地点必填。不合法的声明直接拒绝，不静默降级。
6. **作品类型与声明模型**：
   - 元数据：抖音 `contentDeclaration`（自主声明 6 项，无独立原创开关）；快手 `contentDeclaration`（作者声明 5 项）；视频号 `contentDeclaration`（视频标注 7 项）+ `isOriginal` 独立原创声明 + `originalCategory`（原创时必填）+ `repostSource`（转载时选填）+ `shootDate`/`shootRegion`（自行拍摄时必填）；微博 `videoType`（原创/二创/转载）+ `contentDeclaration` + `extraStatement`（可选补充声明）。
   - 一键预设：`declaration.presets.{original,repost,ai}` 定义四平台映射，前端“原创 / 转载 / AI 生成”按钮按 `platform_list` 返回的预设写入各平台表单，仍可单平台微调；MCP 调用方可直接读取同一份预设自行套用。
   - 自动化：`worker/worker.py` 将归一化后的字段写入 worker 请求；抖音直接传上游 `declaration`（若为空上游会默认选择“内容由AI生成”，因此始终显式传入）；快手/视频号/微博由 `worker/declaration_patches.py` 的 `Patched*` 子类在既有 `main()` 流程中接管声明步骤（不修改上游文件），用户显式选择的非空选项设置失败时抛错终止（fail-closed）；演练模式在任务结果 `declaration` 中回显收到的声明字段。
7. **进程清理**：所有 worker 子进程 `setsid()` 进入新会话/进程组；取消或退出时 `kill(-pid, SIGTERM/SIGKILL)` 回收 Python 与 Chromium 子进程。
8. **演练模式**：`settings.fake_mode`（初始值可由 `VIDEO_PUBLISHER_FAKE=1` 提供）传给 worker `--fake`，完整跑通登录二维码事件、Cookie 加密、校验、队列、进度、历史，并回显作品类型/声明字段，不访问真实平台。
9. **账号持久化浏览器档案**：`worker/browser_profiles.py` 在每个真实操作（login/check/publish/status/works）导入上游模块前，包装 `patchright.async_api.async_playwright`：上游 `chromium.launch()` 返回的 Browser 代理在 `new_context()` 时改为 `launch_persistent_context(<data_dir>/browser_profiles/<platform>_<accountId>, ...)`，并关闭启动自带的空白页；上游传入的 `storage_state` 作为种子只补齐档案中缺失的 Cookie（`context.add_cookies`）与 localStorage（`add_init_script` 仅写入缺失键），不覆盖持久化档案中较新的状态。发布/检测/作品管理共用同一 Chromium 档案以保持设备指纹连续；内嵌浏览器新扫码或重新登录成功后，Rust 会删除该账号旧的 Chromium 档案，确保下次 worker 从最新 `storage_state` 种子重建档案、避免旧 Cookie 阻挡新登录态导入。worker 请求携带 `accountId`，Rust 删除账号时同步删除该档案目录；`context.storage_state(path=...)` 仍将刷新后的 Cookie 写回文件供 Rust 重新加密。
10. **抖音短信二次验证**：`publish` 任务运行中若平台要求短信验证，`worker/douyin_sms.py` 包装上游 `_read_verify_code`：优先实时消费 `<data_dir>/verify_code.txt`（由 Rust `task_submit_sms_code` 校验 4–8 位数字后以 0600 写入），同时兼容上游目录 `verify_code.txt`；没有验证码时输出一次 `sms_required` 事件，读到后输出 `sms_submitted`。Core 在 `tasks` 表新增 `awaiting_input` 列（旧库自动 `ALTER TABLE` 迁移），`sms_required` 置为 `sms_code`、提交/结束/取消/重试时清除；前端在任意页面检测到等待任务即弹出全局验证码输入框，提交后任务继续，无需重建。旧版数据库迁移与状态流转有单测覆盖。
11. **视频预览与自动封面**：Tauri 开启 `protocol-asset` 特性与 `assetProtocol.enable`；`video_analyze` 命令先对选中视频做 `asset_protocol_scope().allow_file(canonical)` 与 `derived_covers` 目录授权，再在 `spawn_blocking` 中调用 `worker/video_frames.py`（OpenCV）返回 `VideoAnalysis`（时长/分辨率/帧率/6 张候选帧缩略图 data URL 及落盘的 3:4 竖版、4:3 横版裁剪 JPEG 路径）；前端用 `<video controls>` 通过 `convertFileSrc` 播放本地视频，默认把首帧路径写入 `coverPortrait` / `coverLandscape`，点击候选帧或上传本地图片（`allow_asset_file` 授权预览）即可更换首图。`publish_submit` 对 `cover_required` 平台（微博）在未传封面时自动调用 `extract_auto_cover` 抓取首帧兜底，再执行 <5MB 与文件存在性校验。派生封面缓存位于 `<data_dir>/derived_covers/v_<hash>/`。
12. **仿融媒宝发布页布局与发布交互**：左侧为视频预览与默认视频信息（标题选填、简介、话题标签 chips 支持 Enter 添加、定时发布含「1 小时后 / 今晚 20:00 / 明天 10:00 / 清空」快捷时间）；右侧为平台品牌图标栏（真实 SVG 图标，勾选是否发布 + 点击切换当前设置平台，显示已登录/未登录/已失效）与当前平台设置面板（**发布账号只读展示该平台唯一默认账号，无下拉选择**；账号不可用时显示「去登录」按钮，带目标平台跳转账号矩阵；封面预览/「视频中截取」/「上传封面」、平台独立标题、独立视频简介、作品类型与声明）。顶部「作品类型一键套用」的每套预设显示「默认」/「已自定义」徽标与说明；点击「自定义」打开 `preset-editor-modal`，按四平台编辑 `PresetAction { contentDeclaration, videoType?, isOriginal? }`（视频号选择「内容为转载」时自动取消并禁用原创开关，微博展示视频类型下拉），保存后更新 `AppCtx.preset_overrides` 并持久化，下次点击直接沿用保存值；弹窗「恢复默认」清空该套覆盖。四平台默认账号由 `PublishView` 顶层单个 `Effect` 监听 `ctx.accounts` 统一初始化/纠正并写回 `acc_*` 信号（当前账号有效则保留，否则优先选该平台可用账号），不依赖当前打开的是哪个平台面板；提交仍按平台发送 `accountId`。平台独立标题/简介保存在前端 `PlatformExtra` 中，提交时非空则覆盖默认值写入该平台 `PublishItem.title`/`desc`；标题上限按平台校验（抖音/微博 30 字，视频号独立标题输入 16 字上限），空标题直接放行。MCP 的 `McpPublishItem.title` 同步改为可选（`Option<String>`）。
    - **发布前检查 Dock**：底部 `.publish-dock` 调用 `compute_blockers()` 实时汇总待处理项（未选视频、分析中、未选平台、账号未登录/登录失效、微博缺封面、定时开启但未选时间、抖音/微博有效标题超过 30 字、声明为空、微博未选视频类型、视频号转载与原创冲突/开启原创未填原创类型/自行拍摄缺日期地点），全部可点击定位：`video` 触发选视频，`accounts:<pid>` 设置 `pending_accounts_platform` 并跳转账号矩阵（`AccountsView` 自动选中并打开对应平台登录/管理页），`platform:<pid>:<section>` 切换平台并在渲染后滚动到 `platform-cover-section` / `platform-title-section` / `platform-decl-section`，`schedule` 滚动到 `schedule-field`；`video_analyzing` 时 Dock 显示脉冲进度并禁用发布按钮，未选任何平台时发布按钮禁用并提示；无待处理项时显示绿色「视频就绪 / N 个平台账号就绪 / 声明与封面已检查」chips；提交成功后显示「已提交 N 个任务 · 查看进度 →」直达任务中心。视频分析期间禁用「更换视频」按钮防止并发分析竞态。
    - **页面保活与粘性面板**：`<PublishView>` 始终挂载在 `.view-keepalive` 中，仅当 `view != Publish` 时加 `.view-hidden { display:none }`，去账号矩阵扫码/查看作品后返回仍保留视频、标题、声明、预设等未提交表单状态。右侧 `.platform-studio.sticky-card` 为 `position: sticky; top: 0; max-height: calc(100vh - 204px); overflow-y: auto`，在 `.publish-grid` 拉伸列内吸顶并独立滚动，左表单滚动时始终可见且不压到底部 Dock；窗口宽度 ≤1180px 单列布局时恢复静态/自然高度。
    - **截图回归**：`scripts/screenshot_ui.py` 使用项目内 patchright Chromium 无头加载 `dist`，通过注入 `window.__TAURI__` mock（含 serde-wasm-bindgen 参数可能为 `Map` 的归一化处理）驱动界面状态截图（发布页待处理项、去登录入口、就绪、预设编辑器、提交成功；任务中心、日志抽屉；作品资产与删除确认；设置页数据维护与深色模式），不访问平台也不写应用数据；`--scale 1 --out docs/screenshots` 生成文档截图。
13. **发布状态回显与平滑进度**：
    - 状态回显：`worker/publish_status.py` 通过 `browser_profiles` 的上下文关闭前钩子，在发布成功关闭浏览器前扫描当前管理/结果页（只采信按标题定位到目标作品卡片的状态或微博成功弹层，不做整页可见兜底，避免误读其他作品状态），将 `publishStatus {state,label,source,raw,checkedAt}` 写入 `result.data`；Rust 在发布成功落库时补齐 `checks=1` 与首条 `history`，回查时累加 `checks` 并仅在状态变化时追加历史（最多 20 条）。任务状态仍为 `success`（提交动作完成），前端任务卡片显示徽标「已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存」、最近检查时间、平台原文与「状态变更记录」时间线；真实成功任务由前端后台调度按 checks 退避（1/3/5/10 分钟，最多 14 次，发布任务排队/运行期间暂停）自动调用 `task_refresh_status`，也可手动点「回查状态」；无标题作品禁用回查，微博暂不支持自动回查并提示到后台查看。`Core::task_refresh_status` 与 `publish_submit`/`account_check`/`works_list`/`work_delete` 共享账号级 `profile_locks` 异步锁，避免同一持久化 Chromium 档案并发冲突。
    - 平滑进度：`worker/progress.py` 的 `ProgressTracker` 每 0.55s 小步推进但受当前阶段上限约束，并通过 loguru sink 把上游日志关键字映射到阶段（启动浏览器/校验/打开页面/上传/填写信息/声明/合集/封面/提交/平台已接收）；Rust 进度解析支持浮点并四舍五入为整数入库；前端任务/账号轮询由 1500ms 缩短至 600ms，任务列表 `<For>` 改为按 task id 复用 `TaskRow`（内部响应式更新）使 `.progress-bar` 的 `width 0.55s linear` 过渡持续生效，避免大段跳动。
14. **账号矩阵：真实内嵌浏览器 + 作品资产/撤销**：
    - **坐标与安全区补偿**：前端 `getBoundingClientRect()` 相对主 WKWebView **可见内容区**左上角，而 `Window::add_child` / `Webview::set_bounds` 相对窗口 contentView 原生左上角。主 WKWebView 覆盖到标题栏区域（实测 `safeAreaInsets.top = 32`，主视图高 881 而 DOM `innerHeight = 849`）；若直接传 CSS 坐标，子 WebView 会整体上移 32px 盖住浏览器工具栏。`query_main_content_insets` 在主线程读取主 WKWebView `safeAreaInsets`（异步命令线程通过 channel 等待），创建与每次 `embedded_set_bounds` 都把 `(left, top)` 加到子 WebView 原生坐标上（实测 CSS `(479,185,867,637)` → native `(479,217,867,637)`），并在查询超时回退缓存值；全屏/不同标题栏安全区变化也会自动跟随。
    - **真实子 WebView（`src-tauri/src/embedded.rs`）**：在 `Cargo.toml` 为 Tauri 开启 `unstable` 特性，使用 `Window::add_child(WebviewBuilder, position, size)` 在主窗口内容区内创建独立子 WKWebView（label `embedded-<seq>`），直接加载平台真实网页。前端 `AccountsView` 在右侧放占位元素 `#embedded-stage`，以 200ms 轮询占位区 `getBoundingClientRect()`（CSS 像素即 Tauri 逻辑坐标），通过 `embedded_set_bounds` 同步子 WebView 的 `Rect`；切换账号/平台时隐藏并关闭旧实例后创建新 WebView，离开账号矩阵（`on_cleanup`）时先隐藏再同步关闭，避免遮挡其它页面。
    - **账号隔离数据档案**：`profile_identifier(profile_id(platform, account_id))` 为每个账号派生稳定的 16 字节 UUID，映射到独立 `WKWebsiteDataStore`（macOS 14+ 持久化；旧系统退化为默认 store）。新扫码使用临时 pending `account_id`，登录成功落库时沿用同一 id，之后的子 WebView 档案与该账号绑定；删除账号时调用 `AppHandle::remove_profile` 清理。
    - **登录态注入（Cookie + localStorage）**：打开已有账号时，Rust 从 `accounts.cookie_blob` 解密得到 Playwright `storage_state`；macOS 上通过 `with_webview` 拿到原生 `WKWebView`，直接向 `config.websiteDataStore().httpCookieStore()` 写入 `NSHTTPCookie` 并等待 `setCookies:completionHandler:` 完成后再 `navigate()`。**不能**用 Tauri 的 `Webview::set_cookie`：它依赖 `cookie::Cookie::domain()`，会剥掉 `.douyin.com` 的前导点，把域 Cookie 降级为 host-only 导致子域请求不携带登录态。`origins[].localStorage` 通过 `initialization_script` 在文档开头按 `location.origin` 补齐缺失键。
    - **登录态回写**：状态轮询（650ms）调用 `embedded_status`；检测到登录成功且 `!cookies_synced` / 新扫码 / 重新登录（`saw_logged_out`）时，Rust 通过原生 `getAllCookies` 读取全部 Cookie（保留 Domain 前导点与 HttpOnly/Secure/SameSite/Expires），并在页面内 `eval_with_callback` 读取当前 origin localStorage，合并进旧 origins 后写回同一个 Playwright `storage_state` 结构并重新加密入库；`just_saved` 仅返回一次，前端据此刷新账号列表并提示。非 Secure Cookie 的 `SameSite=None` 会规范化为 `Lax`，避免 Chromium 拒绝导入。首次打开已登录账号时静默同步、不弹提示。
    - **平台地址与登录判定**：
      - 入口（已登录/管理页）：抖音 `creator.douyin.com/creator-micro/content/manage`；快手 `cp.kuaishou.com/article/manage/video?status=0`；视频号 `channels.weixin.qq.com/platform/post/list`；微博 `weibo.com/`。
      - 登录（未登录）：抖音复用管理页（平台直接展示扫码）；快手直达 passport 登录页（回调到作品管理页；cp 首页未登录只有介绍与“立即登录”）；视频号管理页会自动跳转 `/login.html`；微博直达 passport 扫码页（游客访问 weibo.com 会被重定向到 `/newlogin` 且带游客 SUB，不能用 SUB 单独判断）。
      - 登录判定 `is_logged_in`：抖音 = 宿主属于 `douyin.com` 且存在非空 `sessionid`/`sessionid_ss`；快手 = 非 passport 域 + 存在 `passToken`/`userId`/`kuaishou.web.cp.api*`（游客 Cookie 不含这些）；视频号 = `channels.weixin.qq.com` 且 path 以 `/platform` 开头且不含 login；微博 = `weibo.com` 域名且 path 不是 `/newlogin`、`/login`、`/signup`、`/sso` 且存在非空 SUB。另用可见 DOM 登录提示探针（抖音 `#douyin_login_comp_*`、快手 `main#login-form`/`a.login`、视频号 `.login-qrcode-wrap`/`.qrcode-wrap`/二维码 iframe；只算可见元素，避免隐藏登录弹层误判）排除“旧 Cookie 仍在但服务端已失效、页面显示登录框”的情况；并要求连续 2 次轮询命中才确认登录（新扫码账号还必须先观察到平台登录页），防止重定向/首屏渲染瞬间误判。新扫码/重新登录成功后延迟 1.4s 检查当前 URL，如未落在管理页则主动导航到管理页（抖音/快手/视频号）。
    - **每平台单账号**：`embedded::open` 在新建/扫码请求前先查该平台是否已有账号；有则复用该账号（重新登录只刷新它的 Cookie/登录态），无则生成 pending id，登录成功后才 `upsert_account` 落库。前端左侧只有该平台无账号且未在登录中时才显示「扫码登录」，已有账号不再出现新增入口；删除账号后自动切换到平台扫码登录。后端 `login` 备用链路与 MCP 仍按账号表工作，正常 UI 流程不会产生同平台第二个账号。
    - **前端账号矩阵（`AccountsView`）**：左侧缩窄为 196px（窄屏 168px）只展示平台图标/名称/连接数与账号名/状态；右侧浏览器工具栏改为紧凑布局（28px 导航按钮、图标型检测/删除按钮带 title 提示、地址栏 `min-width:0` 可收缩），避免窄窗口下工具按钮溢出；状态徽标：正在打开页面/已登录/等待扫码登录/请扫码登录/打开失败；删除账号同栏内联确认（不改变视口高度）。Tauri 窗口默认 1400×880（最小 1120×720）。打开请求在前端有序排队并处理组件卸载竞态（打开途中离开页面会立即 `embedded_close`）。`embedded_stage` 内仅渲染加载/错误占位，真实内容由子 WKWebView 覆盖显示；微博同样可直接在平台页面内查看与管理。
    - **独立作品资产页与 worker 自动化（`AssetsView` / `worker/works.py`）**：仍保留独立「作品资产」页与 `works_list`/`work_delete` 接口；账号改为只读展示该平台唯一账号（无下拉选择），切换平台自动选中。`worker/works.py`（`action=list/delete`）复用同一 Chromium 持久化档案打开作品管理页；抖音通过页内 `fetch('/janus/douyin/creator/pc/work_list')`，快手拦截 `photo/list` 响应，视频号拦截 `mmfinderassistant-bin/post/post_list` 响应，解析为 `PlatformWork`，并用 `_extract_cover_url` 递归从作品 JSON 提取封面 URL（抖音 `video.cover.url_list`、快手 `coverUrls`/`coverUrl`、视频号 `objectDesc.media[].coverUrl`，缺字段时尝试含 cover/thumb/poster 的任意字段）；快手 DOM 兜底同时读取 `.video-item` 内封面 img/背景图。前端 `WorkCover` 组件展示 62×82 封面缩略图（懒加载、`referrerpolicy=no-referrer`、失败显示视频占位），删除确认弹窗也显示封面缩略图；撤销时按标题标记作品卡片（多个同名作品 fail-safe 拒绝）→ 复选框批量删除或「…」触发器菜单 → 删除 → 确认弹窗（只匹配可见元素）→ 重新拉取列表确认作品消失；微博返回未适配提示。账号矩阵中的撤销/删除直接走平台官方页面原生交互，不依赖该自动化脚本。
    - **发布悬浮 Dock**：发布页提交按钮位于 `.publish-dock`（`position: fixed; bottom: 18px`），并移除 `.page` 进场动画中的 `transform`（否则在 WKWebView 中会成为 fixed 子元素的包含块，导致 Dock 随页面滚动落到内容末尾）；`publish-page` 底部留白 124px 且发布 Dock 采用玻璃背景/两行检查区；`.content:has(.accounts-page)` 让账号矩阵页面锁定为视口高度，避免子 WebView 与主页面滚动错位。

15. **真实平台品牌图标**：前端 `PlatformLogo` 组件内联品牌 SVG（抖音三色音符：Remix Icon TikTok note + 青/红偏移层；快手相机、微博眼睛：Simple Icons / Remix Icon；视频号双环：Remix Icon `wechat-channels-fill`），统一替换文字图标；容器保留各平台品牌底色（抖音 `#161823`、快手 `#FF5000`、视频号 `#07C160`、微博 `#E6162D`），`.platform-logo` 以 64% 比例居中，适配账号矩阵平台列表、发布平台栏/设置头、作品资产 Tab 与预设编辑器小图标。

16. **Liquid Glass（液态玻璃）视觉与自检稳定性修复**：
    - 视觉：`frontend/styles.css` 在 Clean Desktop 基础层之上追加 Liquid Glass 材质层——多色环境光渐变背景、侧栏/卡片/统计卡/任务卡/账号矩阵/弹窗的 `backdrop-filter: blur + saturate` 半透明磨砂、白色高光内描边与柔和外阴影、胶囊形悬浮发布 Dock、12–22px 同心圆角与渐变高光主按钮；支持 `prefers-reduced-transparency: reduce` 回退高不透明度表面；不改变原有网格/响应式断点与交互结构（覆盖层末尾仍重申 ≤1180/980/900/760px 规则）。
    - 少交互：候选封面帧默认展开（选视频后 6 张帧缩略图直接可点，`show_frames` 默认 true）；设置页开关/历史条数变更即调用 `settings_update` 自动保存（失败提示并回读原设置恢复），移除保存按钮；`AssetsView` 进入/切换平台后 `Effect` 自动调用一次 `works_list`（手动按钮改为「刷新作品」/「重新读取」）；账号矩阵工具栏在从发布页 `pending_accounts_platform` 进入时显示「返回发布中心」；短信验证码弹窗支持 Enter 提交并在提交后保持禁用直到任务等待态被刷新清除。
    - 稳定性：`core::run_task` / `run_worker_json` 超时使用 `terminate_process_group` 回收 worker 及 Chromium 子进程；`db::mark_task_running_if_queued` 以 `UPDATE ... WHERE status='queued'` 原子转换任务状态，`run_task` 在启动前与 spawn 后复查取消状态（取消后立即结束进程组且不发布）；`publish_submit` 先完成所有平台校验/自动封面准备，再统一创建任务并启动（校验失败不留下部分任务；拒绝同平台重复任务与超过 9 个话题标签）；`Core::new` 调用 `db::recover_stale_tasks` 将超过 45 分钟无进展的 `running/queued` 任务恢复为可重试失败（阈值跨进程安全，不误伤 MCP 共享库中正在执行的任务）；`task_retry` 仅允许失败/取消任务；`run_task` 将 worker stderr 追加到 `<数据目录>/logs/task_<id>.log`（目录 0700/文件 0600），成功/失败结果写入 `logFile`；Core 新增账号级 `profile_locks`，发布/登录态检测/作品读取与删除/状态回查串行使用同一账号档案避免并发锁冲突；平台状态回查/作品接口检测到登录失效时自动标记账号 `invalid`，前端停止自动回查并提示重新扫码；平台状态回查增加 `checks`/`history` 时间线、保守标题匹配与自动退避调度，无标题作品禁用回查；前端内嵌浏览器打开请求改为 latest-wins 队列（`pending_open` + `open_running`），快速切换平台时由单一 worker 循环取最新请求。

17. **全面稳定性与体验优化（离线可验证）**：
    - 跨进程锁：`Core::lock_profile` 在进程内 `AsyncMutex` 之外使用 `<data>/browser_profiles/.locks/<account>.lock` 的 `flock(LOCK_EX|LOCK_NB)` 轮询锁；发布等待 35 分钟、其他操作 3–5 分钟超时并返回可读错误。
    - 心跳与孤儿回收：worker 独立 `_heartbeat_loop` 每 5 秒发 `heartbeat` 事件；`run_task` 对 `lines.next_line()` 做 120 秒心跳超时（`VIDEO_PUBLISHER_HEARTBEAT_TIMEOUT_SECS` 可调）与 30 分钟总超时，触发即 `terminate_process_group`；`workers/task_<id>.pid`（0600）记录 PID 并在结束时 Drop 清理，启动时 `cleanup_orphan_workers` 仅针对数据库已非 running 的遗留 pid 文件（经 `ps` 校验含 `worker.py`）结束进程组；`logs/` 与 `failures/` 各保留最近 200 份。
    - 数据层：`db::migrate_schema` 使用 `PRAGMA user_version=3` 幂等补列（`heartbeat_at/publish_state/status_checked_at/status_checks/status_next_check_at/status_fail_count/batch_id`），建索引并从 `result_json.publishStatus` 回填旧任务摘要；`publish_submit` 支持 `requestId` 幂等批次（同 ID 返回已有任务/补启动 queued 任务），事务批量创建任务；`update_settings`/启动时 `prune_finished_tasks(max_history)`；`find_due_status_task` 按到期时间、checks≤14、平台、非失效账号且无运行中任务筛选回查候选。
    - 状态调度：`Core::auto_refresh_status_once` 由 Tauri 命令 `task_auto_refresh_once` 暴露，成功回查累加 checks 并写入 `status_next_check_at`（1/3/5/10 分钟退避），失败写 `status_fail_count` 与 `2^n` 分钟退避（上限 30 分钟），状态变化追加 `history`；前端 `spawn_local` 每 15s 调一次，仅在返回 Some 时刷新列表。
    - 错误码与失败现场：worker `runner()` 捕获异常分类 `errorCode` 并调用 `browser_profiles.capture_failure_artifacts` 保存页面 PNG + 可见文本到 `failures/`；`run_task` 将 `errorCode`、`logFile`、`failureArtifacts` 写入失败 result，失败错误为 `LOGIN_REQUIRED` 时自动标记账号失效。
    - 前端：任务中心支持平台/状态筛选与搜索、四格统计（进行中/审核中已提交/已发布/失败未通过）、状态变化 Toast 通知、诊断行（错误提示/错误码/日志路径/失败现场）和发布参数折叠；`PublishView` 以 900ms 防抖自动保存文案与平台设置到 `publish-autosave` 草稿并在启动恢复、提交成功删除；设置页维护操作（打开目录/数据库备份/缓存清理）；CSS 增加系统深色模式、reduced-motion 与 focus-visible。

18. **自包含打包、备份恢复、重复内容保护与质量门禁**：
    - `WorkerConfig::discover` 优先识别当前可执行文件旁的 `Resources/{worker,runtime,browser}`：`python=Resources/runtime/python/bin/python3`、`site_packages=Resources/runtime/site-packages`（通过 `PYTHONPATH` 注入）、`upstream=Resources/worker/upstream/social-auto-upload`、`browsers=Resources/browser`、`bundled=true`；不再向上查找项目根，`default_data_dir()` 在自包含 bundle 下回退标准 Application Support，开发期仍为 `<项目>/.cache/dev-data`。`--self-check` 输出配置并运行 bundled fake/real `ping`。`scripts/package-runtime.sh` 使用 `ditto`/`rsync` 生成 `release/VideoPublisher.app`，排除 `.git`/`__pycache__`/editable `.pth`，并用 `env -i` 隔离环境自检。
    - 数据库恢复：`Core::backup_database/list_backups/restore_database`；恢复校验 canonical 路径必须位于 `backups/`、扩展名 `.db`、`PRAGMA quick_check=ok`、包含 tasks/accounts/settings 表、当前无 queued/running 任务；先 `VACUUM INTO pre_restore_*.db`，再释放旧连接并原子覆盖 `app.db`（清理 `-wal/-shm`）、重新 `db::open` 迁移；前端恢复后重新拉取 settings/accounts/tasks/history/preset_overrides/app_info。
    - 重复内容保护：`tasks.content_hash`（迁移 `user_version=4` + 索引）由 `content_fingerprint` 生成（平台+账号+标题+简介+排序标签+视频路径/大小/mtime）；事务内查询 24 小时内 `queued/running/success` 同哈希任务并拒绝，`PublishRequest.allow_duplicate` / MCP `allow_duplicate` 可强制放行；`requestId` 幂等优先于重复检查。
    - 静态门禁与键盘：`scripts/test.sh` 先跑 `cargo clippy -p video-publisher --lib --bins -- -D warnings` 与 `ruff check worker scripts`（`ruff.toml` 仅启用正确性规则），`scripts/setup.sh` 安装 clippy 与 ruff；前端通过 `window_event_listener(ev::keydown)` 注册 Escape 关闭预设/删除/恢复确认弹窗，短信输入 `autofocus`。

19. **多平台并发、自动重试与日志抽屉**：
    - `Core::publish_semaphore: Arc<Semaphore>` 替代原全局 `publish_gate`，默认 permits=2（`VIDEO_PUBLISHER_PUBLISH_CONCURRENCY` 1–4）；`run_task` 获取 permit 后仍按 `account_id` 获取 `profile_locks`（进程内锁 + 跨进程 flock），保证不同账号并行、同账号串行。`publish_runs_different_accounts_concurrently` 单测验证两个平台任务同时 running。
    - 自动重试：`is_retryable_error` 仅放行 `NETWORK/TIMEOUT/HEARTBEAT_TIMEOUT/WORKER_EXITED/WORKER_START_FAILED`；`maybe_schedule_auto_retry` 在失败落库后读取任务，`db::schedule_auto_retry` 原子更新 `status='queued', retry_count+1`（仅 failed 且未达上限），按 `auto_retry_delay_secs` 延迟后再次执行 `run_task`；默认最多 2 次、基础延迟 5s，可由环境变量覆盖；手动 `task_retry` 调用 `reset_task_for_retry` 清零 `retry_count`；`tasks.retry_count` 迁移 `user_version=5`。
    - 日志/详情：`Core::task_log_tail` 校验任务 ID 字符、从 `logs/task_<id>.log` 取末尾 64KB 并按最多 200 行返回（过长前缀提示「仅显示日志尾部」）；Tauri 命令 `task_log_tail` 供前端任务详情抽屉展示并刷新日志；抽屉另展示 publishStatus 时间线、心跳/下次回查/批次、errorCode/失败现场、payload/result JSON，支持 Escape/遮罩关闭。
20. **Windows x64 交叉打包**：`scripts/package-windows.sh` 在 macOS 通过 OrbStack Docker（`rust:latest` + `cargo-xwin`，`--platform linux/amd64`，`CARGO_BUILD_JOBS=1` 防 OOM）交叉编译 release `video-publisher.exe`（PE32+ x86-64）；Windows Python 来自 python-build-standalone `cpython-3.12.16+20261215-x86_64-pc-windows-msvc-install_only.tar.gz`；依赖由 `uv pip install --python-platform x86_64-pc-windows-msvc --python-version 3.12 --target` 解析 win_amd64 wheels；Chromium 使用 Playwright CFT 145.0.7632.6 `chrome-win64.zip` + `chrome-headless-shell-win64.zip`，解压为 `resources/browser/chromium-1208` / `chromium_headless_shell-1208` 并写 `INSTALLATION_COMPLETE/DEPENDENCIES_VALIDATED`。`scripts/windows-installer.nsi` 通过 Debian `nsis` 编译为按用户安装的 setup exe（`$LOCALAPPDATA\Programs\VideoPublisher`）。Windows 运行适配：`WorkerConfig` 查找 `exe/resources/{worker,runtime/python,browser}` 并注入 `PYTHONPATH`；`default_data_dir` 使用 `%APPDATA%\com.videopublisher.app`；`terminate_process_group` 用 `taskkill /PID /T /F`；子进程 `creation_flags(CREATE_NO_WINDOW)`；`keyring` 启用 `windows-native`。

21. **夜间播控台界面重构（当前实现；此前纸质台 / Liquid Glass 等为历史方案）**：
    - 外壳：`App` 的全局左侧栏替换为横向顶部 `.masthead`（品牌、五个主导航项、运行模式与本地加密提示），`.topbar` 以大字号页面标题和 `01 / 05` 场记页码承担页面身份；`.content` 仍为统一滚动区，账号矩阵页用 `.app-shell.view-accounts` 固定工作区高度，避免子 WebView 与页面滚动错位。
    - 发布中心：提交区 `.publish-dock` 从视口底部 fixed 悬浮层改为 `.content` 顶部的 sticky 播出状态带；`.publish-grid` 为 `76px minmax(0,1fr) minmax(388px,460px)` 三栏——左侧 `.rundown-rail` 用 01/02/03 步骤索引跳转，中央 `.col-left` 把「视频素材 / 文案与时间」合成一张连续 `.sheet` 工作纸，右栏 `.col-right` 先置紧凑 `.preset-card`（声明方案），再接 `.platform-studio`（2×2 四路「播出通道」+ 平台设置）。≤1280px 收起索引，≤900px 改单列。
    - 其它页面：作品资产改为 `.asset-browser` 左平台索引 + 右侧 2 列作品列表；任务页将标签/筛选合并为 `.task-command`，四格统计连成一条 `.task-stats` 数字账本，任务卡用序号 + 细线时间轴；设置页改为非对称 `.settings-grid`（运行模式通栏、数据维护跨两行、Worker/本机/关于在右侧、MCP 横跨左栏）；账号矩阵平台列表加 `01–04` 序号并保持左侧索引 + 右侧内嵌浏览器。
    - 视觉系统：`styles.css` 全量重写为固定深色「夜间播控台」——深石墨中性色阶、冷白文字、单一信号橙 `#ff6042`、6–18px 同心圆角、细 hairline、带场记编号的区块与 `.rundown-step` 步骤索引；无背景渐变、彩色发光、磨砂玻璃或循环装饰动画。`frontend/fonts/` 打包 Noto Sans SC 可变字体（`fontface.css` 101 个 unicode-range 分片），由 `index.html` 经 Trunk copy 到 `/fonts/`，不依赖外网或系统字体。
    - 响应式与验证：截图回归按 1400×880 与 1120×720 两档检查布局（文档截图仍为 1400×880）；`scripts/screenshot_ui.py` 的 `.preset-card`、`.nav-item`、`.rail-item`、`.rail-count.ready` 等状态钩子保持兼容，截图脚本继续生成 `docs/screenshots/` 的 11 张图。`publish-dark.png` 为同一固定主题的回归快照；`prefers-reduced-motion` / `:focus-visible` / `Escape` 关闭弹窗与抽屉仍有效。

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
- `settings(key, value)`：`fake_mode`、`headless`、`max_history`，以及 `declaration_preset_overrides`（JSON：`{original:{platform:PresetAction}, repost:{...}, ai:{...}}`，未自定义时为空对象）。
- `drafts(id, name, payload_json, created_at, updated_at)`（后端就绪，前端待接）。
- 文件系统：`cookies/`（运行期临时明文 Cookie，0600）、`qrcodes/`、`logs/`（发布 worker stderr 日志 `task_<taskId>.log`，0600，结果 JSON 的 `logFile` 指向该路径）、`browser_profiles/<platform>_<accountId>/`（账号持久化 Chromium 档案，删除账号时清理）、`verify_code.txt`（运行短信验证时的临时验证码文件，0600，任务结束清理）、`derived_covers/v_<hash>/`（视频自动抓取的候选封面与裁剪封面缓存）。内嵌浏览器数据由 WebKit 按 `profile_identifier` 管理的 `WKWebsiteDataStore` 保存（不写入应用数据目录内的明文文件），删除账号时调用 `remove_profile` 清理。

## 后续演进

- **真实模式调校**：拿到测试账号后按 `docs/ACCEPTANCE.md` 跑实发；根据失败日志修正 worker 参数映射（封面、草稿等字段已透传上游请求结构但未逐项实测；四平台作品类型/声明自动化已按 QianFan-Sync/上游选择器实现，需逐一确认页面 DOM、选项文案与弹窗流程是否与当前线上版本一致）；同时验证账号持久化浏览器档案对抖音短信二次验证的降低效果，以及应用内短信验证码弹窗在真实发布中的端到端流程。
- **自包含 .app**：完整方案见 `docs/PACKAGING.md`（开发缓存清理 `scripts/clean.sh`、macOS `.app/Contents/Resources/{worker,runtime}` 布局、轻量安装包首次按需下载 Chromium 到 `~/Library/Caches/com.videopublisher.app/browsers` 或离线完整包、`WorkerConfig::discover` 资源路径适配、签名公证）。原则：发布包只带 Rust 二进制 + WASM 前端 + Worker 源码 + Python runtime/site-packages；绝不包含 `.cache/cargo-target`、`.toolchain` 整套开发工具链或测试缓存。
- **Windows 迁移**：按 `docs/PACKAGING.md` 在 Windows 构建机/CI 上产出 WebView2 版 `.msi`/NSIS；Rust 侧需补齐 `worker.rs` Job Object 进程组、`crypto.rs` Windows keyring/DPAPI、`embedded.rs` WebView2 `ICoreWebView2CookieManager`（替代 macOS WKHTTPCookieStore 实现，保留域 Cookie 前导点），Python runtime 使用 Windows 独立环境。当前 `embedded.rs` 的 Cookie 原生注入/读取为 macOS 实现，非 macOS 仍回退 Tauri `set_cookie/cookies`（受 Domain 前导点限制）。
- **Agent 能力**：MCP 现为 stdio 9 工具；如需桌面端常驻 + MCP 子进程共享登录态，可增加 Unix Socket 控制通道与本机 HTTP（仅 127.0.0.1 + Token）。
