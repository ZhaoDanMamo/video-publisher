# 验收清单

## A. 当前可验证（无真实账号，演练模式）

- [x] 项目目录隔离：Rust/uv/Python/Chromium/trunk/tauri-cli/wasm-bindgen 缓存均在项目 `.toolchain` / `.venv` / `.cache` 内。
- [x] 从零脚本可重复安装：`bash scripts/setup.sh`（幂等）。
- [x] 前端 WASM 构建：`frontend` → `dist`（Trunk 0.22 + wasm-bindgen 0.2.130）。
- [x] Tauri debug `.app` 构建：`VideoPublisher.app`（ad-hoc 本地运行，不需要 Apple 开发者账号）。
- [x] GUI 启动冒烟：进程存活、SQLite 初始化、前端 WASM 通过 Tauri IPC 成功调用 `platform_list` 与 `app_info`。
- [x] Rust 单测：15 项全部通过（见 `scripts/test.sh`，含 `spawn_task` 运行时上下文回归、`tasks.awaiting_input` 旧库自动迁移、短信验证码提交写文件/校验/清除等待状态、删除账号清理持久化档案、视频分析抓取 6 张候选帧/裁剪封面与微博缺失封面自动抓取首帧）。
- [x] Core 演练端到端：扫码登录 → 二维码事件 → Cookie 加密入库并删除明文 → 登录态检查 → 标题/平台/定时校验 → 声明选项校验（非法值拒绝）→ 发布任务队列 → worker 进度事件 → 成功结果（含声明字段回显）→ 微博封面必填校验 → 历史 → 删除账号并清理持久化浏览器档案。
- [x] 视频预览与自动封面：`video_analyze` 调用 `worker/video_frames.py` 生成 6 帧候选封面（3:4 竖版 + 4:3 横版裁剪 JPEG 与缩略图 data URL），默认首帧作为封面；前端内嵌 `<video>` 预览、候选帧条点击更换首图、支持上传本地图片覆盖封面；Tauri asset 协议按文件运行时授权，无本地 HTTP 端口。
- [x] Worker 侧冒烟（`scripts/worker_smoke.py`）：`browser_profiles.py` 首次以 Cookie/localStorage 种子补齐登录态、再次启动复用同一持久化档案且不被旧种子覆盖；`douyin_sms.py` 等待时上报 `sms_required`、读取并消费 `<数据目录>/verify_code.txt` 后上报 `sms_submitted`、验证码错误/过期时可再次要求输入、兼容上游目录 `verify_code.txt`。
- [x] 短信验证码交互：`task_submit_sms_code` 校验 4–8 位数字后写入数据目录 `verify_code.txt`（0600）并清除 `awaitingInput`；前端全局弹窗在任务 `awaitingInput == "sms_code"` 时出现，支持提交验证码或取消任务；任务结束/失败/取消/重试自动清理等待状态与残留文件。
- [x] 任务中心已包含「等待验证码」徽标；`docs/ARCHITECTURE.md`、`worker/protocol.md` 已记录 `sms_required` / `sms_submitted` 事件与持久化档案机制。
- [x] 作品类型/声明元数据：`platform_list` 返回四平台 `declaration`（抖音 6 项自主声明、快手 5 项作者声明、视频号 7 项视频标注 + 原创声明/原创类型/转载来源/拍摄信息、微博视频类型 + 6 项内容声明 + 4 项补充声明）及原创/转载/AI 三套预设；单测校验选项自洽。
- [x] 前端声明交互：顶部“作品类型（一键套用四平台）”原创/转载/AI 生成按钮；每平台卡片内独立控件（微博视频类型分段按钮、视频号原创开关/原创类型/转载来源/拍摄日期与地点条件字段、微博补充声明）；提交前校验并按新字段组装请求。
- [x] Worker 演练：结果 `declaration` 回显收到的声明字段（`contentDeclaration`/`videoType`/`isOriginal` 等）。
- [x] 任务取消/重试：代码路径已实现（真实取消会终止 worker 进程组）。
- [x] MCP stdio：`initialize`、`tools/list`（8 个工具）、`platform_list`（含声明选项与预设断言）、`account_list`、`video_publish` 参数错误、`task_list`、`publish_history`。
- [x] 无 Go / Vue / Node / Electron / Flask / CloakBrowser 依赖；作品类型/声明自动化参考 QianFan-Sync 的交互流程与选择器（Apache-2.0），已在 `NOTICE` 归属。

## B. 真实账号实发验收（待测试账号）

> 已先完成无账号的真实模式登录页冒烟：四平台均能打开登录页并产出二维码（base64 长度：抖音 2900、快手 688、微博 4496、视频号 60944），未扫码、未登录。以下带账号的流程仍待验收。

> 前置：设置中关闭「演练模式」，准备好四平台测试账号与一段测试视频（建议 10–30 秒、竖版 1080×1920 mp4，配一张 3:4 封面与一张 4:3 封面）。

### 账号登录（逐平台）
- [ ] 抖音：账号管理 → 扫码添加 → 二维码出现 → 扫码 → 状态变“登录成功”；Cookie 密文入库、明文文件不存在。
- [ ] 快手：同上。
- [ ] 视频号：同上（微信扫码 + 手机确认）。
- [ ] 微博：同上。
- [ ] 每个账号点击「检测」，状态应为「登录有效」；手动破坏/过期 Cookie 后应变为「已失效」。
- [ ] 持久化档案：每个平台完成扫码登录后，`<数据目录>/browser_profiles/<platform>_<accountId>/` 应生成该账号的 Chromium 档案目录；「检测」与发布复用同一目录，不因每次启动 worker 而重建。若 profile 锁异常，关闭应用删除该目录后应能重新扫码恢复。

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
  - [ ] 视频标注：分别选择「无需标注」「含AI生成内容」「内容为转载」「内容为自行拍摄」发布，确认标注正确；选「内容为转载」时可填转载来源并确认弹窗；选「内容为自行拍摄」时确认拍摄日期与地点（如 中国/广东/深圳）能选中且弹窗可确定。
  - [ ] 原创声明：开启原创并填写原创类型（以发布页实际选项为准）发布，确认勾选生效且无原创类型下拉文案不匹配；确认「内容为转载」+ 原创会被拒绝。
- [ ] 微博：立即发布成功；复核标题（≤30 字）/正文/话题/封面（<5MB）；确认不传定时；未选封面时提交应被拒绝。
  - [ ] 视频类型：分别选「原创」「二创」「转载」发布，确认发布页类型正确。
  - [ ] 内容声明：分别选「内容无需标注」「内容为转载」「含AI生成内容」「含虚构演绎内容」「个人观点，仅供参考」「内容含营销信息」发布，确认新旧版界面下声明正确（旧版界面选择后两项应提前报错提示，而非静默跳过）；新版界面测试补充声明（如 请理性适度消费）。
- [ ] 一键套用：分别点击「原创 / 转载 / AI 生成」，确认四平台卡片内声明同步变化；再单平台修改后提交，任务结果 `declaration` 回显与界面一致。
- [ ] 多平台一次提交：四个平台任务按顺序执行且互不阻塞；任一失败不影响其他平台。
- [ ] 取消运行中任务：worker 与 Chromium 子进程被回收，无残留进程。
- [ ] 失败任务重试：重新入队并成功。
- [ ] 重启应用后账号、任务、历史保留；Cookie 仍可解密使用。

### MCP（真实模式）
- [ ] Claude Desktop / Codex / OpenCode 配置 `command = 可执行文件, args=["--mcp"]`，能列出 8 个工具。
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
- 微博 `list`/发布失败重试与风控提示。
- **作品类型/声明自动化未实发**：以下选择器与流程来自上游及 QianFan-Sync 参考，线上页面可能已改版，首次实发需逐项核对：
  - 抖音：上游 `set_self_declaration` 对「无需添加自主声明」等 6 个选项的文本匹配与下拉 DOM（已确保 `declaration` 始终显式传入）。
  - 快手：作者声明下拉（label「作者声明 / 补充说明 / 声明」→ 兄弟 `.ant-select` 或 placeholder / `input[placeholder]` → `.ant-select-item-option`）；页面无作者声明入口或选项不存在时会报错终止。
  - 视频号：视频标注 `.mark-tag-select` / `.mark-tag-option .option-main`；转载来源弹窗 `textarea.repost-textarea` 与「完成/确定」；自行拍摄弹窗拍摄日期 `weui-desktop-picker` 与地点级联 `.location-cascader`；原创声明（新版 `.declare-original-checkbox` + `.declare-original-dialog` 原创类型下拉 / 旧版「视频为原创」label + 条款弹窗）。
  - 微博：视频类型 `label.woo-radio-main` / `span.woo-radio-checked`；新版内容声明（`请进行内容声明` → `[class*="_panel_"]` → `[class*="_optionLabel"]` → `.woo-button-content`「确定」）与旧版（`内容声明` → `button` 文本，文案映射：含AI生成内容→内容由AI生成、含虚构演绎内容→内容为虚构演绎）；旧版不支持「个人观点，仅供参考 / 内容含营销信息」与补充声明（旧版补充声明会被忽略并在日志记录）。
