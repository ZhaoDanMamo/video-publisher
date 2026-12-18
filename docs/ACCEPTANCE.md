# 验收清单

## A. 当前可验证（无真实账号，演练模式）

- [x] 项目目录隔离：Rust/uv/Python/Chromium/trunk/tauri-cli/wasm-bindgen 缓存均在项目 `.toolchain` / `.venv` / `.cache` 内。
- [x] 从零脚本可重复安装：`bash scripts/setup.sh`（幂等）。
- [x] 前端 WASM 构建：`frontend` → `dist`（Trunk 0.22 + wasm-bindgen 0.2.130）。
- [x] Tauri debug `.app` 构建：`VideoPublisher.app`（ad-hoc 本地运行，不需要 Apple 开发者账号）。
- [x] GUI 启动冒烟：进程存活、SQLite 初始化、前端 WASM 通过 Tauri IPC 成功调用 `platform_list` 与 `app_info`。
- [x] Rust 单测：9 项全部通过（见 `scripts/test.sh`）。
- [x] Core 演练端到端：扫码登录 → 二维码事件 → Cookie 加密入库并删除明文 → 登录态检查 → 标题/平台/定时校验 → 发布任务队列 → worker 进度事件 → 成功结果 → 历史 → 删除账号。
- [x] 任务取消/重试：代码路径已实现（真实取消会终止 worker 进程组）。
- [x] MCP stdio：`initialize`、`tools/list`（8 个工具）、`platform_list`、`account_list`、`video_publish` 参数错误、`task_list`、`publish_history`。
- [x] 无 Go / Vue / Node / Electron / Flask / CloakBrowser 依赖。

## B. 真实账号实发验收（待测试账号）

> 已先完成无账号的真实模式登录页冒烟：四平台均能打开登录页并产出二维码（base64 长度：抖音 2900、快手 688、微博 4496、视频号 60944），未扫码、未登录。以下带账号的流程仍待验收。

> 前置：设置中关闭「演练模式」，准备好四平台测试账号与一段测试视频（建议 10–30 秒、竖版 1080×1920 mp4，配一张 3:4 封面与一张 4:3 封面）。

### 账号登录（逐平台）
- [ ] 抖音：账号管理 → 扫码添加 → 二维码出现 → 扫码 → 状态变“登录成功”；Cookie 密文入库、明文文件不存在。
- [ ] 快手：同上。
- [ ] 视频号：同上（微信扫码 + 手机确认）。
- [ ] 微博：同上。
- [ ] 每个账号点击「检测」，状态应为「登录有效」；手动破坏/过期 Cookie 后应变为「已失效」。

### 视频发布（逐平台）
- [ ] 抖音：立即发布成功；复核标题/简介/话题/竖版封面；测试定时发布；测试触发短信验证码时的处理路径（当前 worker 需靠上游 `verify_code.txt` 机制，桌面端输入交互待补）。
- [ ] 快手：立即发布成功；复核标题/简介/话题/封面；测试定时发布。
- [ ] 视频号：立即发布成功；复核双封面/短标题/合集（可选）/草稿模式；测试定时发布。
- [ ] 微博：立即发布成功；复核标题（≤30 字）/正文/话题/封面（<5MB）；确认不传定时。
- [ ] 多平台一次提交：四个平台任务按顺序执行且互不阻塞；任一失败不影响其他平台。
- [ ] 取消运行中任务：worker 与 Chromium 子进程被回收，无残留进程。
- [ ] 失败任务重试：重新入队并成功。
- [ ] 重启应用后账号、任务、历史保留；Cookie 仍可解密使用。

### MCP（真实模式）
- [ ] Claude Desktop / Codex / OpenCode 配置 `command = 可执行文件, args=["--mcp"]`，能列出 8 个工具。
- [ ] `account_list` 返回已登录账号；`account_check` 能更新状态。
- [ ] `video_publish`（可先 `wait=false`）返回 taskIds；`task_get`/`task_list` 能观察到成功/失败终态。
- [ ] `publish_history` 返回历史记录。

## C. 已知未验证项（实发时重点记录）

- 真实登录二维码事件是否四平台都能从上游 `qrcode_callback` 拿到图片（上游回调 payload 字段名/图片形式可能不同）。
- 上游发布函数的具体参数兼容性：`declaration`、`collection`、`draft`、`short_title`、`category`、pull 封面文件名等。
- 定时发布时间格式：产品层校验 `YYYY-MM-DD HH:MM`，上游内部要求平台时间窗口可能更严格。
- 抖音短信二次验证在无终端桌面场景下的交互（当前 worker 未实现 UI 输入验证码，依赖上游 `verify_code.txt`）。
- 微博 `list`/发布失败重试与风控提示。
