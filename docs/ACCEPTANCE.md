# 验收清单

## A. 当前可验证（无真实账号，演练模式）

- [x] 项目目录隔离：Rust/uv/Python/Chromium/trunk/tauri-cli/wasm-bindgen 缓存均在项目 `.toolchain` / `.venv` / `.cache` 内。
- [x] 从零脚本可重复安装：`bash scripts/setup.sh`（幂等）。
- [x] 前端 WASM 构建：`frontend` → `dist`（Trunk 0.22 + wasm-bindgen 0.2.130）。
- [x] Tauri debug `.app` 构建：`VideoPublisher.app`（ad-hoc 本地运行，不需要 Apple 开发者账号）。
- [x] GUI 启动冒烟：进程存活、SQLite 初始化、前端 WASM 通过 Tauri IPC 成功调用 `platform_list` 与 `app_info`；夜间导播台视觉重构后重新构建验证通过（左侧通道栏、顶部站台指示灯、粘性播出状态带、双栏发布工作纸、四路播出通道、固定深色主题、候选封面帧默认展开、自动保存设置页）。
- [x] 发布任务多平台聚合：一次视频发布提交只生成一个发布任务（各平台子任务共享 `batch_id`；无 `requestId` 时后端自动生成 `pub_*`，同 `requestId` 幂等复用同一批），单测 `publish_groups_multi_platform_into_single_batch` 验证 4 平台同组、两次提交不同组；任务中心按发布任务渲染卡片（标题 + 聚合徽标 + 平台子任务行）、统计四格按聚合状态互斥计数、筛选/搜索（标题/账号/平台/任务 ID）按组生效，详情抽屉按平台标签页切换并分别加载日志；mock 截图与文档截图已更新。
- [x] 视频格式限制（仅 mp4 / mov）：`pick_file` 视频对话框仅显示 `mp4` / `mov`；前端选择后与提交前校验（非 mp4/mov 时不设置视频并提示「仅支持 mp4 / mov 格式的视频文件，请重新选择」）；后端 `analyze_video` / `extract_auto_cover` / `publish_submit`（含 MCP）按扩展名忽略大小写校验并拒绝其他格式，单测 `video_format_only_mp4_mov_is_accepted` 通过。
- [x] 夜间导播台界面重构（离线截图回归）：全局使用左侧 `.sidebar` 通道栏（品牌标记与 `app-icon.png` 同源、01–04 编号导航、实时通道状态（点击平台通道跳转账号矩阵对应平台）、底部运行模式卡）；发布页改为「粘性播出状态带 + 左侧素材/文案连续工作纸 + 右侧声明方案行式三预设与四路播出通道」双栏工作区（移除旧 `rundown-rail`）；任务、设置与账号页同步换用数字账本/平台索引/配对双列排版；`frontend/styles.css` 全量重写为固定深色导播台主题，应用图标重绘为橙色信号播放图形并经 `tauri icon` 重建全部图标，打包本地 Noto Sans SC 可变字体（101 个 unicode-range 分片）。1400×880 与 1120×720 实测无横向溢出，`scripts/screenshot_ui.py` 全流程通过并更新 `docs/screenshots/`。
- [x] 界面主题（深色 / 浅色 / 跟随系统）：`系统设置 → 界面主题` 三档切换（默认深色）；点击后 `<html data-theme>` 立即切换并写入 `localStorage.vp_theme`，刷新/重启沿用；「跟随系统」按 `prefers-color-scheme` 解析并监听系统外观切换（实测 light↔dark 实时变化）。浅色主题下发布中心、任务、资产、账号矩阵、设置、抽屉与弹窗均通过 1400×880 与 1120×720 截图回归，无数值溢出或不可读文字；`publish-light.png` 纳入截图脚本输出。
- [x] 视频号上传与登录态修复（离线验证 + 真实页面读取验证）：视频号发布页是 WUJIE 微前端（主文档 `<WUJIE-APP>` open shadow DOM），`PatchedTencentVideo` 改为全部用 Playwright 定位器（可穿透 shadow DOM）读取页面：`open_upload_page` 轮询「发表视频」入口 → 点开 → 等 `input[type=file]` 表单就绪即返回（用复制档案实测约 6 秒进入 `/platform/post/create`，替代原来约 55 秒的固定 8s 登录等待 + 两轮 networkidle）；`_tencent_upload_state` 逐 frame 识别 发表按钮 disabled/enabled（含 `weui-desktop-btn_disabled` 类）、上传中 / 上传成功 / 上传失败 / 视频预览与登录页文案，真实页面读取到「发表」禁用态与表单提示、`fill_description` / `fill_title_and_tags` / `set_short_title` 写入成功（复制档案实测）；`worker_smoke.py` 新增 open shadow root 页面用例验证定位器穿透（`tencent upload state smoke` 通过）；等待默认超时 1200s + 失败重传 + 登录跳转立即报错；发布进程内四平台 `validate_base_args` 的 `cookie_auth` 均用本地 Cookie 预检；`strip_ansi_sequences` 单测去除日志 ANSI 序列（`task_log_tail` 输出纯文本）。
- [ ] 视频号实机复测：用真实账号在桌面端登录视频号（扫码 / 微信快捷登录）→ 切换其他平台后再点回视频号应直接进入已登录页面（不再要求重新扫码）；发布视频授权等待应在上传完成后自动继续、不再停在「正在上传视频中」；若登录态被平台踢下线，日志与任务错误应快速显示「登录态已失效」，而非等待 30 分钟。
- [x] Rust 单测：40 项全部通过（见 `scripts/test.sh`，含 `spawn_task` 运行时上下文回归、发布校验两阶段原子性与任务状态原子转换、同平台重复/标签超限/成功任务禁止重试校验、启动恢复超 45 分钟无进展旧任务、发布日志 `logFile` 落盘、requestId 幂等/24h 重复内容指纹拦截与 force 放行/定时未来时间/简介长度校验、跨进程账号文件锁互斥与释放、版本化数据库迁移与状态调度候选/历史清理、数据库备份恢复（运行中任务拒绝、路径白名单、quick_check、pre_restore 自动备份）、**平台状态 checks 累加与状态变更时间线合并（含旧任务兼容）**、`tasks.awaiting_input` 旧库自动迁移、短信验证码提交写文件/校验/清除等待状态、平台状态刷新前置校验（微博/演练/无 Cookie/无标题可回查）、无标题回查定位文本（描述优先、其次话题 `#a #b`）与无标题任务进入自动回查调度、删除账号清理持久化档案、视频分析抓取 6 张候选帧/裁剪封面与微博缺失封面自动抓取首帧；**一键套用自定义映射 2 项：平台选项/视频类型/原创冲突校验与默认补齐、SQLite 持久化跨重启沿用与恢复默认**；内嵌浏览器 4 项：账号档案 UUID 稳定隔离、四平台登录态判定、storage_state Cookie 转换/SameSite 规范化/localStorage 注入脚本、按账号状态选择入口 URL；原生 Cookie 注入 2 项：`ns_cookie_http_only_only_when_true`（仅 httpOnly=true 才写 HttpOnly 属性，其余为 false）与 `cookies_from_state_preserve_leading_dot_and_flags`；视频号转载来源必填断言）。
- [x] Core 演练端到端：扫码登录 → 二维码事件 → Cookie 加密入库并删除明文 → 登录态检查 → 标题/平台/定时校验 → 声明选项校验（非法值拒绝）→ 发布任务队列 → worker 进度事件 → 成功结果（含声明字段回显）→ 微博封面必填校验 → 历史 → 删除账号并清理持久化浏览器档案。
- [x] 发布页交互（仿融媒宝）：右侧平台图标栏支持勾选发布/点击切换；当前平台设置面板含**只读默认账号**（每平台 1 个账号，无下拉选择）、封面预览（候选封面帧默认直接展开、点选即换首图，「视频中截取」可收起/展开，「上传封面」更换首图）、平台独立标题与独立简介（带字数计数与回退提示）、作品类型/声明控件；左侧视频预览、默认标题（标题选填）/简介、话题标签 chips（最多 9 个）与定时发布；提交时按平台合并独立标题/简介与默认值，空标题允许提交，仅非空时校验抖音/微博 30 字限制。
- [x] 视频预览与自动封面：`video_analyze` 调用 `worker/video_frames.py` 生成 6 帧候选封面（3:4 竖版 + 4:3 横版裁剪 JPEG 与缩略图 data URL），默认首帧作为封面；前端内嵌 `<video>` 预览、候选帧条点击更换首图、支持上传本地图片覆盖封面；Tauri asset 协议按文件运行时授权，无本地 HTTP 端口。
- [x] Worker 侧冒烟（`scripts/worker_smoke.py`）：`browser_profiles.py` 首次以 Cookie/localStorage 种子补齐登录态、再次启动复用同一持久化档案且不被旧种子覆盖；`douyin_sms.py` 等待时上报 `sms_required`、读取并消费 `<数据目录>/verify_code.txt` 后上报 `sms_submitted`、验证码错误/过期时可再次要求输入、兼容上游目录 `verify_code.txt`；`publish_status.py` 按标题定位「审核中 / 已发布」状态（标题匹配不到时不误报其他作品状态），无标题时取列表最上方作品 / 按描述定位，快手 `.video-item` 卡片按发布时间匹配目标作品且不被标签页文字干扰，open shadow DOM 页面（视频号 WUJIE 风格）穿透定位与登录提示检测；`progress.py` 阶段/日志推进映射；`allow_empty_title_on` 空标题校验放行且恢复原值；本地 Cookie 预检与视频号上传状态探测（open shadow DOM 内禁用/可用「发表」按钮、上传中/上传完成/上传失败、正在处理文件 croping 阶段、网络出错、iframe 表单、登录页文案）及无头 UA 清理（`navigator.userAgent` 不含 HeadlessChrome）冒烟通过。
- [x] 平台状态回显与自动回查：worker 结果写入 `publishStatus {state,label,source,raw,checkedAt}`，Rust 补充 `checks` 与 `history`（发布落库 checks=1 + 首条历史；每次回查累加 checks，状态变化时追加以 `checkedAt` 排序的变更记录，最多 20 条）；前端任务徽标映射为 已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存，任务卡片展示最近检查时间、平台原文、自动回查提示与「状态变更记录」折叠时间线；真实成功任务后台按 1/3/5/10 分钟退避自动回查（最多 14 次，发布运行期间暂停），失败按指数退避重试，手动「回查状态」随时可用（抖音/快手/视频号；无标题作品也可回查；微博提示到后台查看）；worker 状态扫描有标题时只采信标题定位到作品卡片的状态（或微博成功弹层），无标题时快手按 `.video-item` 卡片发布时间匹配目标作品、抖音/视频号优先按描述（或话题）定位后取列表最新作品状态，用 Playwright 定位器穿透视频号 open shadow DOM 并过滤导航/标签栏文字，避免误报其他作品状态；同一账号的发布/检测/作品/状态回查通过账号级异步锁串行，避免 Chromium 持久化档案并发冲突。
- [x] 账号矩阵真实内嵌浏览器（开发环境实测，非自绘仿真）：Tauri 开启 `unstable` 多 WebView，右侧通过 `Window::add_child` 挂载真实子 WKWebView，并由前端 200ms 同步占位区 `getBoundingClientRect()` 到 `embedded_set_bounds`；四平台真实页面均可加载（抖音创作者中心 / 快手 passport 登录 / 视频号助手 `/login.html` / 微博 passport 扫码页）；占位区 CSS bounds 实测为 `(479,185,867,637)`、主 WebView 安全区偏移 `(0,32)`、子 WebView 原生 bounds `(479,217,867,637)` 对应 1400×880 窗口布局（左侧平台/账号栏 196px），子 WebView 精确落在右侧占位区、不再上移盖住浏览器工具栏。
- [x] 内嵌浏览器登录态双向同步（开发环境实测）：已有抖音账号的加密 `storage_state`（53 条 Cookie，其中 37 条 `.domain` 域 Cookie）经原生 `WKHTTPCookieStore` 注入后，内嵌 WKWebView 直接进入已登录的抖音创作者中心管理页（不再出现扫码提示）；页面加载后原生读取到 92 条 Cookie（41 条带前导点域 Cookie）与 6 个 localStorage origins，写回 Playwright `storage_state` 后重新加密入库；解密该密文交给 Python worker 执行真实 `check`，返回「登录态有效」。说明“内嵌浏览器扫码/登录态 → 加密库 → Python worker 发布/检测”链路贯通（真实扫码动作仍需真实账号验收）。
- [x] 无标题作品状态回查（离线验证 + 真实页面读取验证）：`task_refresh_status` 不再因标题为空拒绝，自动回查 SQL 去掉 `TRIM(title) <> ''` 限制；后端从 payload 提取描述（优先）或 `#话题` 作为 `caption`，并把 `submittedAt` 作为 `publishedAt` 传给 worker（Rust 单测 `status_lookup_caption_prefers_desc_then_tags` 与 `due_status_task_scheduler_and_prune_and_columns` 覆盖）；前端移除无标题禁用回查与「无标题作品无法按标题定位回查」提示；`publish_status.py` 改为 Playwright 定位器扫描：快手用 `.video-item` 卡片读取状态并按发布时间就近匹配（复制真实快手档案的「已发布」无标题作品实测命中 `source=published_at`），通用路径在真实快手管理页忽略标签栏、命中卡片状态（`source=latest`），标题不存在时返回空不误读；视频号 WUJIE open shadow DOM 场景在 `worker_smoke.py` 中验证。
- [x] 侧边栏通道状态可点击跳转（离线截图验证）：`.sidebar-channels` 中每个 `.side-channel` 改为 `<button>`（hover/active/focus-visible 样式、`title` 提示），点击设置 `pending_accounts_platform` 并跳转「02 账号矩阵」；无头截图 harness 实测点击「视频号」后导航高亮账号矩阵、`.matrix-platform.active` 为「视频号 · 1 个账号」，鼠标样式为 pointer。
- [x] 视频号登录态「存不住」二次定位与修复（Swift WKWebView 实测 + Rust 单测）：根因是 macOS `build_ns_cookie` 无论 `http_only` 真假都会写入 `HttpOnly` 属性，而 `NSHTTPCookie` 只要出现该键就把 Cookie 标为 HttpOnly；视频号页面脚本通过 `document.cookie` 读 `sessionid` 决定是否跳登录页，因此每次注入后打开 `/platform/post/list` 都被重定向到 `/login.html` 要求重新扫码（即使用相同数据库 Cookie 文件在 Chromium 中可正常登录）。用复制的 `storage_state` 在独立 WKWebView 中复现：写入 HttpOnly 键时必跳登录页；去掉该键（保留 `SameSite=None; Secure`）后同一 Cookie + localStorage 可直接停留在 `/platform/post/list` 已登录页。修复为仅在 `http_only=true` 时添加 `HttpOnly` 属性，Rust 单测 `ns_cookie_http_only_only_when_true` / `cookies_from_state_preserve_leading_dot_and_flags` 通过；Windows 路径原本即调用 `http_only(c.http_only)` 无需修改。
- [x] 视频号上传仍卡住二次定位与修复（JS 包分析 + 真实页面读取 + 离线验证）：日志显示上传后「取消上传」很快消失、页面不再出现「上传」提示且「发表」按钮一直禁用；分析视频号前端 bundle 确认上传后流程还会调用 `post/post_clip_video` 裁剪，并在浏览器内用 RhinoMediaSuite(WASM) 抽首帧上传封面，`producingFirstFrame=true` 时 `disablePostTip=封面生成中，请等待完成后再` 会永久禁用发表按钮；同时页面内置无头检测脚本会检测 UA 中的 `HeadlessChrome`。修复：`browser_profiles` 为无头页面统一把 UA 改写为普通 Chrome（CDP `Network.setUserAgentOverride` + init script，已验证 JS 与请求头均不含 HeadlessChrome）；`PatchedTencentVideo.open_upload_page` 通过路由改写 `auth_data` 开启 `enableAllowNoThumbCover` / `enableAllowAstraThumbCover` 跳过页面自动抽帧（实测创建页 auth_data 返回 true 且表单正常）；短标题提前填写并改用页面合法字符格式化（修复上游中文逗号补位使 `shortTitleValid=false`）；`_tencent_upload_state` 新增 `phase`（uploading/croping/preview/error/idle）与 `disabledReason`（读取 popover 文案），`wait_for_upload_complete` 卡在「正在处理文件」45 秒自动删除重传、重试用尽保存失败现场并报明确错误，预览出现后按钮禁用 180 秒也会保存 `failures/fail_tencent_publish_*.png` 并输出禁用原因，日志每 30 秒附带阶段与禁用提示；`worker_smoke.py` 的 shadow DOM 用例覆盖 croping/网络出错阶段，全部通过。真实账号完整视频号发布仍需复测（见下方待验收项）。
- [x] 视频号封面生成步骤阻塞修复（真实失败现场截图定位）：真实任务 `task_13b78c0563d2` 在开启 `enableAllowNoThumbCover` 后仍卡在「封面生成中，请等待完成后再」，失败现场 `fail_tencent_publish_preview_stuck_20261225_162050.png` 显示新版「封面预览 · 个人主页卡片 3:4 / 分享卡片 4:3 · 生成中」+ 视频预览；查看 bundle 确认新版 `PostCoverPreview` 的 `generateFirstNonBlackFrame` 无条件调用 RhinoMediaSuite(WASM)，不像旧版 `PostVideoCover` 会检查 `enableAllowNoThumbCover`，因此补丁改为同时把 `auth_data.switchInfo.enablePostShareCoverUrl` 置为 false，回退到旧封面组件；旧组件在 `enableAllowNoThumbCover=true` 下立即跳过抽帧并清除 `producingFirstFrame`，`enableAllowAstraThumbCover=true` 使 `disablePostTip` 清空且 `validPost` 允许无封面提交，发表按钮即可用。实测 auth_data 响应改写日志为 `(None, 1, 1) -> (True, True, False)`；等待循环移除了预览阶段的 `set_thumbnail` 兜底点击（旧选择器不匹配新版封面编辑器，只会空等并可能误点隐藏弹窗），预览卡住上限改为 120 秒并保存现场截图。
- [x] 视频号原创声明与当前页面适配（真实页面只读实测 + 离线验证）：账号 `auth_data.entranceInfo.originalEntranceInfo.contactAdditionalFlag = 0` 时页面不渲染「声明原创」入口（无原创声明资格）；此前流程在此抛出「未找到声明原创入口」导致整单失败。现改为记录警告并跳过原创声明继续发布，worker 结果消息/声明对象标注 `originalSkipped`，前端提示改为「若账号无原创权限，发布时会自动跳过原创声明」；同时按当前 bundle 适配新版「声明原创」复选框 `.declare-original-checkbox` → `.declare-original-dialog`「原创权益」弹窗（协议区 `.original-proto-wrapper`，按钮以 `weui-desktop-btn_disabled` 类判断可用，已无原创类型下拉，旧版界面仍兼容）。真实 page 上验证了「声明原创缺失→跳过」与视频标注下拉 7 项读取并成功选择「个人观点，仅供参考」（`probe-decl`，不提交）。`wait_for_upload_complete` 去掉了上传提示消失即提前返回的分支，只有「发表」按钮真正可用才继续提交。
- [x] 视频号转载来源必填：真实发布页「添加转载来源」弹窗在来源为空时「完成」按钮保持禁用（上一轮任务因此在弹窗确认处失败）。前端把「转载来源」标为必填并加入发布阻塞项与提交前校验，后端 `normalize_declaration` 对视频号「内容为转载」缺来源返回明确错误（models 单测新增断言），MCP 字段说明与平台备注同步更新。
- [x] 标题选填与单平台单账号（开发/离线验证）：前端不再拦截空标题，后端 `publish_submit` 空标题放行（Rust 单测覆盖），MCP `title` 字段改为可选；worker `allow_empty_title_on` 对四平台上游校验放行空标题且恢复空值不写占位文案；`embedded::open` 扫码请求若平台已有账号则复用而不新建；账号矩阵已有账号时隐藏「扫码登录」入口；`works` 实测抖音账号当前唯一作品无标题（`item_title/desc` 为空）时仍可凭封面缩略图区分。
- [x] 四平台真实品牌图标：`PlatformLogo` 组件内联真实平台 SVG（抖音三色音符、快手相机、视频号双环、微博眼睛），已替换账号矩阵平台列表、发布平台栏与发布设置头原文字图标；容器保留平台品牌底色与居中比例。
- [x] 作品类型一键套用自定义（实现 + 单测）：每套预设（原创/转载/AI 生成）提供「自定义」弹窗，四平台分别选择声明选项、微博视频类型、视频号原创开关；默认时卡片显示「默认」徽标与「默认映射 · 点击自定义可按平台调整」提示，自定义后显示「已自定义 / 沿用上次自定义映射」；`preset_override_save/reset` 写入 SQLite，Rust 单测覆盖非法选项拒绝、视频号转载+原创冲突拒绝、缺省平台补默认、跨 Core 重启沿用与恢复默认；应用启动时 `preset_overrides_get` 自动加载。

- [x] 内嵌浏览器登录态判定防误判：抖音登录页可见 `#douyin_login_comp_*`、快手游客页 `a.login`/`main#login-form`、视频号二维码容器/iframe 的可见 DOM 探针；连续 2 轮命中才确认登录，新扫码账号需先观察到登录页；`SameSite=None` 非 Secure Cookie 规范化为 `Lax`；登录成功后 1.4s 检查并导航到作品管理页。
- [x] 已移除独立「作品资产」页及相关功能：删除前端 `AssetsView` / `WorkCover` / `PlatformWork` / `fetch_works` / `delete_work` 与侧栏「作品资产」菜单（左侧导航重新编号为发布中心 01 / 账号矩阵 02 / 任务与审核 03 / 系统设置 04，顶栏站台指示灯与页码改为 04 制），同步移除 `works_list` / `work_delete` Tauri 命令、`Core::works_list/work_delete`、worker `works` 方法与 `worker/works.py`、相关样式/测试/mock 与 `assets-works.png` / `assets-delete-confirm.png` 截图；作品的查看、撤销与删除统一在「账号矩阵」右侧内嵌的平台官方作品管理页中完成。
- [x] 前端内嵌浏览器交互保护：打开请求采用 latest-wins 队列（打开过程中连续点击平台只保留最新目标，不丢请求、不串页）；离开账号矩阵时先隐藏再同步关闭子 WebView，打开途中离开会立即补发 `embedded_close` 防止残留浮层；删除账号时关闭内嵌页并清理 `WKWebsiteDataStore` profile 与 Chromium 档案；切换账号/平台时隐藏旧页面并在登录态同步后关闭；从发布页「去登录」进入时工具栏提供「返回发布中心」。
- [x] 稳定性与少交互自检：worker 超时/取消以进程组回收 Python + Chromium；排队任务启动使用原子 `queued → running` 更新并前后复查取消状态；多平台发布两阶段校验后再统一建任务（失败不残留半成品），拒绝同平台重复任务与超过 9 个话题标签；成功任务禁止重试；启动时恢复超过 45 分钟无进展的旧任务为可重试失败态；发布 worker stderr 落盘 `logs/task_<id>.log`（0600）并在 result 写入 `logFile`；状态/作品接口检测登录失效时自动标记账号 `invalid` 并停止自动回查；设置开关/输入即时自动保存；短信验证码弹窗支持 Enter 提交且验证中防重复提交。截图回归已更新为夜间播控台视觉（`docs/screenshots/` 11 张）。
- [x] 全面优化（离线可验证）：跨进程账号文件锁（flock）与本地互斥；worker 5s 心跳 + 120s 无心跳强制终止进程组 + 启动清理遗留 orphan worker；日志/失败现场保留 200 份；`requestId` 请求幂等、定时未来时间与简介长度校验、真实视频可读非空、任务重试仅限失败/取消；SQLite `user_version=3` 迁移与 `tasks` 状态摘要列/索引/旧库回填/历史清理；Rust 侧持久化自动回查调度 `task_auto_refresh_once`（checks/失败退避、跨重启、跳过失效账号和运行中任务）与前端自适应轮询（活跃 250ms / 空闲 1.5s）和状态变化 Toast；结构化 `errorCode`、失败截图/页面文本 `failures/`、任务卡片诊断（错误码/日志路径/发布参数）；任务中心平台与状态筛选、搜索、四格统计；发布草稿 900ms 防抖自动保存与启动恢复、提交成功清理；设置页数据维护（打开日志/失败现场/备份目录、`VACUUM INTO` 数据库备份保留 10 份、清理可重建缓存）；固定深色播控主题、减少动效、focus-visible。
- [x] P3 剩余项（离线可验证）：自包含 `.app` 打包脚本（`scripts/package-runtime.sh` / `scripts/build.sh --self-contained`）生成 `release/VideoPublisher.app`（875MB：Python runtime 291MB + Chromium 520MB + Worker/upstream 4.5MB），`--self-check` 实测 `bundled=true`、`projectRoot=null`、bundled fake/real ping 均 ok；数据库恢复命令 + 设置页备份下拉/二次确认/自动 pre_restore 备份与恢复后重载；24h 重复内容保护（`content_hash` 列 + `allowDuplicate` 覆盖）；`cargo clippy -D warnings` + `ruff check` 接入 `scripts/test.sh`；Escape 关闭确认弹窗、短信输入 autofocus。
- [x] 多平台并发与自动重试、任务详情日志抽屉：发布信号量默认并发 4（与四平台一致，可被 `VIDEO_PUBLISHER_PUBLISH_CONCURRENCY` 1–4 覆盖，`default_publish_concurrency_is_four` 单测通过），不同账号并发/同账号串行单测通过；临时错误自动重试策略与 `retry_count` 持久化、手动重试归零、`schedule_auto_retry` 上限/状态校验单测通过；任务详情抽屉（审核状态/时间线/错误码/失败现场/参数与结果/日志尾部刷新与打开目录）及截图 `task-detail-drawer.png`。
- [x] 截图回归已更新为夜间导播台视觉，任务中心状态页、任务详情抽屉、固定深色 / 浅色主题回归截图（`docs/screenshots/` 共 10 张：publish-blockers / publish-account-entry / publish-ready / preset-editor / publish-submitted / tasks-status / task-detail-drawer / settings-maintenance / publish-dark / publish-light；原作品资产与删除确认截图已随页面移除）。
- [x] 平滑进度：worker `ProgressTracker` 约束阶段上限并每 0.25s 小步推进 + loguru 日志阶段映射；Rust 支持浮点进度；前端有进行中任务时每 250ms 轮询（空闲 1.5s，账号/历史每 1.5s），TaskRow 按发布任务 key 复用并用 `width 220ms linear` 过渡更新进度条。
- [x] 发布提速（2026-12-25）：`worker.py` 本地 Cookie 快速预检替代抖音/快手/视频号发布前的浏览器 `cookie_auth` 预检（省去每平台一次 Chromium 启动与 2.5s / 3s / 8s 固定等待）；失败路径 `_confirm_login_invalid` 轻量页面判定登录失效并归类 LOGIN_REQUIRED；`default_publish_concurrency_is_four` 与 `worker_smoke.py` 的 cookie precheck 用例通过；前端实测活跃任务 `task_list` 轮询 1.5s 内 6 次（250ms），进度条每 260ms 采样持续前进。
- [x] 短信验证码交互：`task_submit_sms_code` 校验 4–8 位数字后写入数据目录 `verify_code.txt`（0600）并清除 `awaitingInput`；前端全局弹窗在任务 `awaitingInput == "sms_code"` 时出现，支持提交验证码或取消任务；任务结束/失败/取消/重试自动清理等待状态与残留文件。
- [x] 任务中心已包含「等待验证码」徽标；`docs/ARCHITECTURE.md`、`worker/protocol.md` 已记录 `sms_required` / `sms_submitted` 事件与持久化档案机制。
- [x] 作品类型/声明元数据：`platform_list` 返回四平台 `declaration`（抖音 6 项自主声明、快手 5 项作者声明、视频号 7 项视频标注 + 原创声明/原创类型/转载来源/拍摄信息、微博视频类型 + 6 项内容声明 + 4 项补充声明）及原创/转载/AI 三套预设；单测校验选项自洽。
- [x] 前端声明交互：顶部“作品类型（一键套用四平台）”原创/转载/AI 生成按钮；每平台卡片内独立控件（微博视频类型分段按钮、视频号原创开关/原创类型/转载来源/拍摄日期与地点条件字段、微博补充声明）；提交前校验并按新字段组装请求。
- [x] Worker 演练：结果 `declaration` 回显收到的声明字段（`contentDeclaration`/`videoType`/`isOriginal` 等）。
- [x] 任务取消/重试：代码路径已实现（真实取消会终止 worker 进程组）。
- [x] MCP stdio：`initialize`、`tools/list`（9 个工具，新增 `task_refresh_status`）、`platform_list`（含声明选项与预设断言）、`account_list`、`video_publish` 参数错误、`task_list`、`publish_history`、`task_refresh_status` 错误处理。
- [x] 发布交互优化（无头 Chromium + mock Tauri IPC，`scripts/screenshot_ui.py`，不访问平台/不写应用数据，生成 `docs/screenshots/` 10 张 1400×880 截图）：
  - 顶部播出状态带：实时汇总未选视频 / 未选平台 / 账号未登录或失效 / 微博缺封面 / 标题超限 / 声明缺失或冲突 / 定时未选时间等；全部可点击定位（`video` 触发选视频、`accounts:<pid>` 跳转账号矩阵并带入平台、`platform:<pid>:<section>` 切换通道并滚动到封面/标题/声明字段、`schedule` 滚动到定时字段）；无待处理项时显示绿色检查项；提交成功后显示「已提交 N 个任务 · 查看进度」入口。
  - 默认发布账号四平台统一初始化：`PublishView` 顶层 Effect 监听账号列表，mock 补齐四平台账号后 4 个平台栏均变为「已登录」且可提交 4 个任务（修复此前仅当前打开的平台面板初始化账号、其他平台 `acc_*` 为空导致误判/提交失败的问题）。
  - 待处理项点击回归：35 字默认标题时状态带出现「抖音/微博标题超过 30 字」，点击抖音项后四路播出通道切到抖音并滚动到 `#platform-title-section`；点击快手「去登录」进入账号矩阵并选中快手。顶部状态带吸顶时，带内 `scroll-margin-top` 保证目标字段不被遮挡。
  - 发布页保活：切到账号矩阵再返回发布中心，视频/标题/平台选择与当前平台 Tab 状态保留（`.view-keepalive.view-hidden` 仅隐藏不卸载）。
  - 粘性播出状态带与双栏工作纸：1400×880 下 `.content` 滚动时 `.publish-dock` 固定在顶部且无顶部缝隙，左侧连续工作纸与右侧声明方案/四路通道保持对齐；窗口 ≤1280px 收窄侧栏与右栏，≤960px 改单列。
  - 最小窗口 1120×720 布局无横向溢出：左栏工作纸与 370px 右栏通道对齐，状态带待处理项自动换行；视频分析期间禁用「更换视频」按钮；未勾选任何平台时发布按钮禁用并显示「请先选择发布平台」；话题输入支持 Enter 添加，定时提供「1 小时后 / 今晚 20:00 / 明天 10:00 / 清空」快捷项（20:00 已过时顺延到明晚）。
- [x] 无 Go / Vue / Node / Electron / Flask / CloakBrowser 依赖；作品类型/声明自动化参考 QianFan-Sync 的交互流程与选择器（Apache-2.0），已在 `NOTICE` 归属。

- [x] Windows x64 交叉打包（离线可验证部分）：`scripts/package-windows.sh` 产出 `release/VideoPublisher-windows-x64.zip`（402MB，解压约 1.0GB：`video-publisher.exe` PE32+ x86-64 release、Windows Python 3.12.16、win_amd64 site-packages、Worker/upstream、Chromium 1208 + headless shell）与 `release/VideoPublisher-windows-x64-setup.exe`（269MB NSIS 安装包）；校验 exe/installer PE 架构、worker 源码哈希一致、无 editable `.pth`/`.git`、zip/setup 均有 `.sha256`。
- [ ] Windows 实机验证：Windows 10/11 x64 运行便携版或安装包，执行 `video-publisher.exe --self-check`、验证 WebView2 Runtime、内嵌浏览器登录态 Cookie、真实发布/状态回查、安装/卸载。

## B. 真实账号实发验收（待测试账号）

> 已先完成无账号的真实模式登录页冒烟（worker 备用链路）：四平台均能打开登录页并产出二维码（base64 长度：抖音 2900、快手 688、微博 4496、视频号 60944）；内嵌浏览器已实测加载四平台真实页面并完成已有抖音账号的 Cookie 注入/回写。以下带账号的真实扫码、发布等流程仍待验收。

> 前置：设置中关闭「演练模式」，准备好四平台测试账号与一段测试视频（建议 10–30 秒、竖版 1080×1920 mp4，配一张 3:4 封面与一张 4:3 封面）。

### 账号矩阵内嵌浏览器与账号登录（逐平台）
- [ ] 打开「账号矩阵」：左侧点击「抖音」，右侧内嵌浏览器应直接显示平台真实网页（非应用自绘卡片、无外部 Chromium 窗口）；地址栏显示 `creator.douyin.com/...`，浏览器后退/前进/刷新/返回管理页按钮可用。
- [ ] 抖音（未登录/新账号）：右侧平台页面显示官方扫码登录二维码 → 用抖音 App 扫码确认 → 无需离开 App，状态徽标变为「已登录」，左侧账号列表自动出现该平台唯一账号；页面应进入 `/creator-micro/content/manage` 作品管理页，显示真实头像/昵称与作品列表，可直接在网页内撤销/删除作品；关闭并重启应用后点击该账号仍直接进入已登录页面（Cookie 由加密库注入）。
- [ ] 快手：无账号平台左侧显示「扫码登录」→ 右侧显示 passport 官方扫码页 → 扫码 → 自动回到快手作品管理页（`cp.kuaishou.com/article/manage/video`）并显示登录账号昵称与作品；重启后仍保持登录。
- [ ] 视频号：无账号平台左侧显示「扫码登录」→ 右侧显示视频号助手登录页（含微信二维码 iframe）→ 微信扫码 + 手机确认 → 跳到 `/platform/post/list` 显示账号与作品；重启后仍保持登录。
- [ ] 微博：无账号平台左侧显示「扫码登录」→ 右侧显示微博 passport 登录二维码 → 扫码 → 自动回到 weibo.com 登录态首页；重启后仍保持登录。
- [ ] 单平台单账号：任意平台已有账号后，左侧不再出现「扫码登录」/新增入口；删除账号后重新显示「扫码登录」并可重新绑定；不得出现同一平台两个账号。点击「检测登录态」应更新库中状态并弹 Toast。
- [ ] 布局：默认 1400×880 窗口下账号矩阵右侧工具栏完整显示、无横向溢出或按钮截断；缩小到最小宽度 1120 时左侧平台/账号栏为 220px，地址栏省略显示且检测/删除图标按钮仍完整可见。
- [ ] 登录态失效恢复：在平台网页内退出登录或等待 Cookie 过期后，状态徽标应显示「请扫码登录」；直接在右侧页面扫码后可恢复，不重复创建同平台重复账号，且旧 Chromium 持久化档案被清理，随后发布/检测使用新登录态。
- [ ] 删除账号：点击「删除账号」→ 同栏内联确认 → 账号消失、若当前打开该账号则内嵌页关闭并自动切到下一个账号或新扫码页；本地密文、Chromium 档案、WKWebView 数据档案均被清理。
- [ ] 离开「账号矩阵」进入其它页面时，子 WebView 必须立即消失，不得悬浮遮挡其它页面内容；快速切换平台/账号无错位、无空白残留。
- [ ] 持久化 Chromium 档案（worker 侧）：账号扫码登录后首次执行检测/发布时生成 `<数据目录>/browser_profiles/<platform>_<accountId>/`；其后检测与发布复用同一目录，不因每次启动 worker 而重建。若 profile 锁异常，关闭应用删除该目录后应能重新检测/发布恢复。

### 视频发布（逐平台）
- [ ] 抖音：立即发布成功；复核标题/简介/话题/竖版封面；测试定时发布。
  - [ ] 声明：分别选择「无需添加自主声明」「内容由AI生成」「内容为转载信息」等发布后，在抖音作品详情确认声明与所选一致（尤其确认选择“无需添加自主声明”时**不会**被标成 AI 生成）。
  - [ ] 短信验证：若平台触发二次验证，任务中心/任意页面应自动弹出应用内「需要短信验证」输入框（任务带「等待验证码」徽标、`task.awaitingInput = sms_code`）；输入手机收到的验证码提交后无需重建任务，worker 继续发布成功；输错/过期时弹窗能再次出现；取消任务后弹窗关闭且 worker/Chromium 被回收。
  - [ ] 持久化档案：同一账号连续发布（含应用重启后）应复用 `<数据目录>/browser_profiles/douyin_<accountId>/`；确认多次发布后短信验证触发频率是否降低（记录实际次数与间隔）；删除账号后该档案目录被清理。
  - [ ] 无桌面弹窗路径兼容：任务等待验证码时手动写入 `<数据目录>/verify_code.txt` 或上游根目录 `verify_code.txt`，worker 也能消费并继续。
  - [ ] 封面：不选任何封面直接发布微博时，后端应自动抓取视频首帧作为封面并发布成功；分别点击候选帧 1–6 再发布，确认平台实际封面随之变化；上传本地自定义封面后发布，确认使用自定义图；检查 `<数据目录>/derived_covers/` 生成对应文件且封面 < 5MB。
- [ ] 视频预览：选择视频后应在「① 选择视频」区域显示可播放的视频画面、时长/分辨率/帧率；播放、暂停、拖动进度条正常；切换视频后预览、候选帧与封面同步刷新。若视频格式无法分析，应显示错误提示且仍可手动上传封面。
- [ ] 快手：立即发布成功；复核标题/简介/话题/封面；测试定时发布。
  - [ ] 声明：分别选择「内容无需添加声明」「内容为AI生成」「素材来源于网络」发布，确认作者声明生效且未误选。
- [ ] 视频号：立即发布成功；复核双封面/短标题/合集（可选）/草稿模式；测试定时发布。
  - [ ] 视频标注：分别选择「无需标注」「含AI生成内容」「内容为转载」「内容为自行拍摄」发布，确认标注正确；选「内容为转载」时须填写转载来源（必填）并确认弹窗；选「内容为自行拍摄」时确认拍摄日期与地点（如 中国/广东/深圳）能选中且弹窗可确定。
  - [ ] 原创声明：开启原创并填写原创类型（以发布页实际选项为准）发布，确认勾选生效且无原创类型下拉文案不匹配；确认「内容为转载」+ 原创会被拒绝。
- [ ] 微博：立即发布成功；复核标题（≤30 字）/正文/话题/封面（<5MB）；确认不传定时；未选封面时提交应被拒绝。
  - [ ] 视频类型：分别选「原创」「二创」「转载」发布，确认发布页类型正确。
  - [ ] 内容声明：分别选「内容无需标注」「内容为转载」「含AI生成内容」「含虚构演绎内容」「个人观点，仅供参考」「内容含营销信息」发布，确认新旧版界面下声明正确（旧版界面选择后两项应提前报错提示，而非静默跳过）；新版界面测试补充声明（如 请理性适度消费）。
- [ ] 一键套用：分别点击「原创 / 转载 / AI 生成」，确认四平台声明同步变化；再单平台修改后提交，任务结果 `declaration` 回显与界面一致。
- [ ] 发布悬浮按钮：发布页滚动到任意位置时「一键发布到 N 个平台」悬浮 Dock 始终固定在**应用窗口底部**（不随内容滚动、不落到页面内容末尾），底部留白不遮挡表单；单平台发布无需滚动即可点击。CSS/滚动模拟已通过（滚动前后 Dock `bottom` 恒为视口底部 18px），仍需在打包后的 WKWebView 窗口内目视确认。
- [ ] 标题选填体验：清空左侧视频标题、不填平台独立标题，选择可用账号并提交（建议先用无敏感内容的测试视频）应能正常入队/提交，不再提示“请填写视频标题”；到平台管理页确认标题为空且未出现占位文案（若平台自身要求标题会返回平台错误则应明确提示，不静默改填）。
- [ ] 发布账号展示：发布中心每个平台设置面板只读显示该平台唯一账号，不出现下拉选择框；未登录平台显示“未登录账号，请先到「账号矩阵」扫码登录”。
- [ ] 平台图标：账号矩阵左侧平台列表、发布页右侧平台栏/设置头均应显示真实的抖音音符 / 快手相机 / 视频号双环 / 微博眼睛 SVG 图标，背景为对应平台品牌色，不再出现「抖/快/视/微」文字方块。
- [ ] 一键套用自定义：首次打开发布页，原创/转载/AI 生成三套预设均显示「默认」徽标与默认映射提示；点击某套「自定义」→ 按四平台改声明/微博视频类型/视频号原创开关 → 保存 → 关闭并重启应用后该套仍显示「已自定义」且点击套用时右侧四平台字段等于保存值；视频号选择「内容为转载」时原创勾选自动取消且禁用；修改后未保存直接取消不应影响已有映射；点击「恢复默认」后恢复系统默认并重新显示「默认」徽标。
- [ ] 平台独立字段：右侧切换平台仅显示当前平台设置；在抖音/微博填写平台独立标题（≤30 字）与独立简介后提交，任务 payload 中 `title`/`desc` 应使用覆盖值；清空后提交应回退使用左侧默认标题/简介；视频号独立标题限制 16 字、快手独立简介限制 500 字；话题标签 chips 支持添加/删除/去重且最多 9 个。
- [x] 独立「作品资产」页已移除：作品查看、撤销与删除统一在账号矩阵右侧内嵌平台官方网页内完成，不再提供 `works_list` / `work_delete` 自动化接口、独立页面与菜单入口。
- [ ] 撤销发布/删除作品：对一条测试作品点击「撤销并删除」→ 二次确认后执行，页面提示成功后重新读取列表，目标作品应消失；到平台后台确认作品已删除。遇到同名作品应拒绝自动删除；遇到删除入口改版应提示失败且不误删其它作品。
- [ ] 发布状态回显：分别在各平台发布一条视频后观察任务中心徽标、平台状态面板与消息——若平台进入审核，应显示「审核中」或「已提交」而不是直接“发布成功”；保持应用运行等待自动回查（1/3/5 分钟退避）或点击「回查状态」，抖音/快手/视频号应能从作品管理页读回最新状态（如变为「已发布」或「未通过」）并出现「状态变更记录」时间线；微博应显示提交/处理中并提示到后台查看；成功任务结果 JSON 中应含 `publishStatus {state,label,source,raw,checkedAt,checks,history}`；无标题作品同样应能自动/手动回查（快手按发布时间匹配卡片，抖音/视频号按描述或列表最新作品定位），不得误读其他作品状态。
- [ ] 进度条体验：真实发布过程中进度应持续平滑推进（每 1–2 秒有可见变化，不会长时间停在 10%/40% 后整段跳到 100%），阶段文案随「启动浏览器 / 检查登录态 / 上传视频 / 填写信息 / 声明 / 封面 / 提交发布 / 确认状态」变化；任务完成后平滑到 100%。
- [ ] 多平台一次提交：四个平台任务按顺序执行且互不阻塞；任一失败不影响其他平台。
- [ ] 取消运行中任务：worker 与 Chromium 子进程被回收，无残留进程。
- [ ] 失败任务重试：重新入队并成功。
- [ ] 重启应用后账号、任务、历史保留；Cookie 仍可解密使用。

### MCP（真实模式）
- [ ] Claude Desktop / Codex / OpenCode 配置 `command = 可执行文件, args=["--mcp"]`，能列出 9 个工具。
- [ ] `account_list` 返回已登录账号；`account_check` 能更新状态。
- [ ] `video_publish`（可先 `wait=false`）返回 taskIds；`task_get`/`task_list` 能观察到成功/失败终态。
- [ ] 任务需要短信验证码时，`task_get` 返回 `awaitingInput = sms_code`；在桌面端弹窗提交验证码（或手动写入 `<数据目录>/verify_code.txt`）后任务继续至成功。
- [ ] `publish_history` 返回历史记录。

## C. 已知未验证项（实发时重点记录）

- 真实登录二维码事件是否四平台都能从上游 `qrcode_callback` 拿到图片（上游回调 payload 字段名/图片形式可能不同）。
- 上游发布函数的具体参数兼容性：`declaration`、`collection`、`draft`、`short_title`、`category`、pull 封面文件名等。
- 定时发布时间格式：产品层校验 `YYYY-MM-DD HH:MM`，上游内部要求平台时间窗口可能更严格。
- 抖音短信二次验证：应用内弹窗与 `douyin_sms.py` 钩子已实现且有离线冒烟，但真实平台上弹窗出现时机（上游 `_read_verify_code` 调用频率）、错误验证码后是否再次弹出 `sms_required`、以及任务页面刷新后弹窗仍能出现需实发确认；MCP 侧仍无专用验证码提交工具（可打开桌面端输入或写 `verify_code.txt` 兜底）。
- 视频预览：Tauri asset 协议 + WKWebView `<video>` 播放本地视频尚未在桌面端实机验收（尤其不同编码 mp4/mov、大文件 Range 拖动、中文/空格路径）；`video_frames.py` 基于 OpenCV，部分手机旋转元数据或特殊编码的封面方向/解码兼容性需实发观察，失败时界面会提示并可手动选图。
- 账号持久化浏览器档案（`browser_profiles.py`）对四平台登录/检测/发布的实际影响尚未实发验证：需确认 patchright `launch_persistent_context` 与上游 `context.storage_state` 回写、登录页二维码提取、微博/视频号 `channel="chrome"/"chromium"` 启动参数均兼容；并记录复用档案后抖音短信二次验证是否减少、是否出现 profile 锁冲突或 Cookie 不同步。
- 发布状态扫描与回查尚未在真实平台页面验收：抖音/快手/视频号管理页状态 DOM 文案（审核中/已发布/审核未通过等）、标题截断后的匹配、自动/手动回查时的列表加载等待时间与登录态有效性需实测调整；为避免误报，标题匹配不到时现在返回“未识别到状态”而不再整页兜底；微博暂不支持自动回查，只做发布时提交页状态探测（成功弹层 → 处理中/审核中）。
- 视频号草稿模式不应误判为发布状态；快手 `status=0` 全部作品页与抖音/视频号默认管理页的筛选逻辑需实发确认。
- 进度事件基于上游日志关键字映射 + 定时小步推进，非真实上传字节进度；若上游日志文案变更，阶段文案可能退回定时推进（不影响单调递增）。
- 独立作品资产自动化接口（`works` / `works.py`）已整体移除，不再需要验收；作品查看、撤销与删除统一在账号矩阵官方网页内操作。
- 内嵌浏览器采用 Tauri `unstable` 多 WebView（子 WKWebView），不是 iframe 嵌入；子 WebView 是原生 NSView，层级始终高于主 WKWebView HTML，因此任何弹出层（如短信验证码弹窗、删除确认）都避免覆盖在页面区域上方。平台真实登录页的扫码、验证码、风控、跨域 iframe（尤其视频号微信二维码、微博登录跳转）需真实账号实测；若平台页面改版导致登录提示 DOM 探针失效，状态可能只依据 Cookie/URL 判断（可通过 `VIDEO_PUBLISHER_DEBUG_EMBEDDED=1` 启动查看 `[embedded]` 日志）。
- 内嵌浏览器账号数据档案依赖 macOS 14+ 的 `WKWebsiteDataStore(identifier:)` 实现隔离；macOS 11–13 会退化到默认数据存储（同一平台多账号可能共享 Cookie，但每次打开仍会用加密库中的账号 Cookie 注入，退出/切换会同步）。本项目目标环境为 Apple Silicon 新系统，旧系统未实机验证。
- 内嵌子 WebView 的窗口缩放/布局对齐目前由前端 200ms 轮询 bounds（在窗口拖动缩放极端场景下可能有最多 200ms 的瞬时错位），未做原生自动布局约束；另内嵌页内 Kuaishou/Tencent 登录后若平台未自动跳到作品管理页，Rust 会在 1.4s 后主动导航一次。
- 微博 `list`/发布失败重试与风控提示。
- **作品类型/声明自动化未实发**：以下选择器与流程来自上游及 QianFan-Sync 参考，线上页面可能已改版，首次实发需逐项核对：
  - 抖音：上游 `set_self_declaration` 对「无需添加自主声明」等 6 个选项的文本匹配与下拉 DOM（已确保 `declaration` 始终显式传入）。
  - 快手：作者声明下拉（label「作者声明 / 补充说明 / 声明」→ 兄弟 `.ant-select` 或 placeholder / `input[placeholder]` → `.ant-select-item-option`）；页面无作者声明入口或选项不存在时会报错终止。
  - 视频号：视频标注 `.mark-tag-select` / `.mark-tag-option .option-main`；转载来源弹窗 `textarea.repost-textarea` 与「完成/确定」；自行拍摄弹窗拍摄日期 `weui-desktop-picker` 与地点级联 `.location-cascader`；原创声明（新版 `.declare-original-checkbox` + `.declare-original-dialog` 原创类型下拉 / 旧版「视频为原创」label + 条款弹窗）。
  - 微博：视频类型 `label.woo-radio-main` / `span.woo-radio-checked`；新版内容声明（`请进行内容声明` → `[class*="_panel_"]` → `[class*="_optionLabel"]` → `.woo-button-content`「确定」）与旧版（`内容声明` → `button` 文本，文案映射：含AI生成内容→内容由AI生成、含虚构演绎内容→内容为虚构演绎）；旧版不支持「个人观点，仅供参考 / 内容含营销信息」与补充声明（旧版补充声明会被忽略并在日志记录）。
