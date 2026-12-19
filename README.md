# 融媒发布台（video-publisher）

面向内容创作者的多平台视频发布桌面工具。第一版只做 **抖音 / 快手 / 视频号 / 微博** 的视频发布，并提供面向 Agent 的 **MCP** 服务。

- 目标平台：**macOS 本地版（Apple Silicon）**，Windows 版本后续再迁移。
- 当前状态：**v0.1.0-dev（M0 + 首个可运行纵向切片）**，可在本机运行并完成演练模式全流程；真实平台登录/发布**尚未实发验证**。

## 技术栈

| 层 | 选型 |
|---|---|
| 桌面壳 | Tauri 2.13（Rust，macOS WKWebView） |
| 前端 | Leptos 0.8（CSR，Rust → WASM）+ Trunk 0.22 + 手写 CSS；无 Vue / 无 JS 业务代码 / 不需要 Node |
| 本地核心 | Rust：tokio、rusqlite（bundled SQLite, WAL）、serde、tracing |
| 账号安全 | Cookie 使用 AES-256-GCM 加密保存；主密钥优先 macOS Keychain（未签名 CLI 可用 0600 文件兜底） |
| MCP | 官方 `rmcp` 3.16（stdio；8 个工具） |
| 自动化 | Python 3.12 worker + patchright Chromium（无界面、无 HTTP 端口）+ `social-auto-upload` 主线（固定 commit `ea11309`） |

明确**不使用**：Go / MyGo、Vue、Flask、Node 运行时、Electron、CloakBrowser。作品类型/声明的自动化交互流程参考并重写了 QianFan-Sync（Apache-2.0）中的部分页面选择器思路，详见 `NOTICE`。

## 项目隔离（全部只在新项目目录内）

项目根目录：`/Users/yangyang/workspace/video-publisher`。以下内容都由 `scripts/setup.sh` 安装到项目内部，不修改全局环境变量、不装全局包、不写全局缓存：

| 路径 | 内容 |
|---|---|
| `.toolchain/rustup`、`.toolchain/cargo` | 项目内 Rust 工具链（rustc/cargo 1.100.1）与 crates 缓存 |
| `.toolchain/python`、`.venv` | uv 安装的独立 Python 3.12.16 与项目虚拟环境 |
| `.toolchain/browsers` | patchright Chromium / headless shell（约 500MB） |
| `.toolchain/wasm-bindgen` | wasm-bindgen-cli 0.2.130（Trunk 使用） |
| `.toolchain/bin` | trunk、tauri-cli、uv 可执行文件 |
| `.cache/cargo-target` | Cargo 编译产物（`.cargo/config.toml` 指定） |
| `.cache/uv`、`.cache/pip` | Python 下载缓存 |
| `.cache/home` | 构建前端时临时 `HOME`，把 Trunk 工具缓存也限制在项目内 |
| `worker/upstream/social-auto-upload` | 固定 commit 的自动化内核（不入库，由 setup 克隆） |
| `.cache/dev-data` | 隔离开发数据目录：SQLite、Cookie 密文、主密钥、二维码临时文件、`app.db` |

**默认数据目录规则**：应用启动时自动向上查找 `worker/worker.py` 定位项目根；只要可执行文件在项目内，数据默认写入 `<项目>/.cache/dev-data`。只有未来独立分发、可执行文件脱离项目时，才回退到 `~/Library/Application Support/com.videopublisher.app`。也可用 `VIDEO_PUBLISHER_DATA_DIR` 显式覆盖。

启动隔离环境：

```bash
cd /Users/yangyang/workspace/video-publisher
source scripts/env.sh
```

环境变量（`RUSTUP_HOME`、`CARGO_HOME`、`UV_*`、`PLAYWRIGHT_BROWSERS_PATH`、`PATH` 等）只在当前 shell 生效。

## 当前已实现

- **界面（2026 现代桌面视觉）**：深色 Aurora 玻璃侧栏 + 浅色通透画布、半透明磨砂卡片与柔和层次阴影、内联 SVG 线性图标（无 emoji 主图标）、统一设计变量与圆角/间距体系；**四平台图标全部换成真实品牌 SVG**（抖音音符三色、快手相机、视频号双环、微博眼睛，来自 Simple Icons / Remix Icon，替换原先「抖/快/视/微」文字方块），在账号矩阵、发布平台栏、发布设置头与作品资产页统一使用；任务中心新增进行中/提交成功/失败统计卡，设置页采用分组卡片与代码面板；发布按钮改为视口底部固定悬浮 Dock（`position: fixed`，移除页面容器的 transform 动画避免 fixed 定位失效），滚动时始终可见可点；整体响应式适配窄窗口。
- **账号矩阵（应用内真实内嵌浏览器）**：左右分栏布局。左侧为平台列表与当前平台账号列表；右侧通过 Tauri 多 WebView（`Window::add_child` + 子 WKWebView）**在 App 内直接加载平台真实网页**，并带有原生浏览器工具栏（后退 / 前进 / 刷新 / 返回管理页、地址栏 URL、实时登录状态、检测登录态、删除账号）。
  - 未登录 / 登录失效：直接打开平台官方登录页（抖音创作者中心、快手 passport 扫码页、视频号助手登录页、微博 passport 扫码页），二维码就是平台真实页面，用户直接在右侧内嵌网页里扫码；
  - 已登录：直接打开平台创作者中心 / 作品管理页（抖音 `creator-micro/content/manage`、快手 `article/manage/video`、视频号 `platform/post/list`、微博首页），页面本身即展示真实头像/昵称与作品资产，可直接在平台网页里撤销 / 删除作品；
  - 每个账号使用独立的 `WKWebsiteDataStore`（`profile_identifier`），互不串号；打开已有账号时把数据库里加密的 Playwright `storage_state`（Cookie + localStorage）通过原生 `WKHTTPCookieStore` 注入（保留 `.douyin.com` 等域 Cookie 的前导点）并等待写入完成后导航；检测到登录成功后把 WKWebView 最新 Cookie/localStorage 反向写回同一 `storage_state` 格式并重新 AES-256-GCM 加密入库，供 Python worker 发布、检测与作品管理复用；新账号扫码成功后才落库；
  - **每个平台只保留 1 个账号**：平台未登录时左侧显示「扫码登录」，扫码成功后才落库；已有账号不再显示新增入口，登录失效时点击账号在右侧页面重新扫码会更新同一个账号，不会新增重复账号；支持检测登录态、删除账号（同时清理内嵌浏览器数据档案与 Chromium 持久化档案）。Cookie 明文不落盘。
  - 窗口默认尺寸提升为 1400×880（最小 1120×720），账号矩阵左侧平台/账号栏缩窄为 196px 并只保留图标、平台名、连接数量与账号名/状态；右侧浏览器工具栏改为紧凑图标按钮并确保地址栏、状态徽标、工具按钮不溢出。
- **作品资产 / 撤销发布**：账号矩阵右侧直接进入平台官方作品管理页进行查看与撤销/删除；独立「作品资产」页则复用账号持久化浏览器档案与 `worker/works.py` 读取抖音 / 快手 / 视频号作品列表（**作品封面缩略图**、标题、发布时间、平台状态、作品 ID；无标题作品靠封面区分），自动使用该平台唯一账号（无需选择账号），支持单条作品二次确认后撤销/删除并自动重新拉取列表确认移除；微博在独立作品资产页暂未适配并给出提示。封面地址由平台列表 JSON 自动提取（抖音 `video.cover.url_list`、快手 `coverUrls`、视频号 `objectDesc.media[].coverUrl`），加载失败时显示占位图。
- **发布中心**：选择视频/封面；**视频预览与自动封面**——选好视频后内嵌播放器直接播放本地视频并显示时长/分辨率/帧率，Rust 调用 `worker/video_frames.py`（OpenCV）自动抓取 6 张候选帧并生成 3:4 竖版与 4:3 横版裁剪封面，默认选中首帧作为首图/封面；**仿融媒宝发布设置面板**——右侧为发布平台图标栏（勾选/切换平台）+ 当前平台专属设置面板（**发布账号只读展示该平台唯一默认账号**，账号未登录/失效时展示「去登录」直达账号矩阵对应平台扫码、封面预览与「视频中截取 / 上传封面」、平台独立标题与字数计数、独立视频简介与字数计数、按平台真实字段的作品类型与声明），未填平台独立标题/简介时回退使用左侧视频默认标题/简介；左侧为视频预览、默认标题/简介、话题标签 chips（最多 9 个，支持 Enter 添加）与定时发布（含 1 小时后 / 今晚 20:00 / 明天 10:00 快捷时间）。**发布交互增强**：底部 `publish-dock` 实时做发布前检查，逐项列出待处理问题（未选视频、平台未登录/失效、微博缺封面、标题超限、未选声明、视频号声明冲突/自行拍摄缺日期地点、定时未选时间等），每个待处理项都是可点击 chip，点击直接选择视频、跳到账号矩阵对应平台登录、切换到对应平台设置并滚动到封面/标题/声明字段或定时字段；全部就绪后显示绿色检查 chip，提交成功后 Dock 显示「已提交 N 个任务 · 查看进度 →」直达任务中心。切换页面时发布页保活（仅隐藏不卸载），去账号矩阵扫码/查看作品后返回仍保留视频、标题、声明等未提交内容；右侧发布设置面板粘性吸顶并可独立滚动（不遮挡底部 Dock），左表单滚动时始终可调当前平台设置；未选择任何平台时发布按钮禁用并提示。**视频标题改为选填**（融媒宝一致，抖音/微博仅在非空时校验 ≤30 字；各平台独立标题仍可覆盖）；四平台独立勾选，各平台发布账号自动匹配唯一账号；**作品类型与声明**——顶部提供“原创 / 转载 / AI 生成”一键套用四平台，每个平台设置内可继续单独调整（抖音自主声明、快手作者声明、视频号视频标注 + 原创声明/原创类型/转载来源/拍摄时间地点、微博视频类型 + 内容声明 + 补充声明）；**一键套用支持按平台自定义**：每套预设（原创/转载/AI 生成）右侧有「自定义」入口，可在弹窗中分别设置四个平台的声明选项、微博视频类型与视频号原创开关；保存到 SQLite 后下次启动/下次点击直接沿用，未自定义时使用系统默认映射并在卡片上显示「默认」徽标与「默认映射」提示，可随时在弹窗「恢复默认」；校验（标题选填、非空时抖音/微博标题 ≤30 字、微博不支持定时、封面存在性、**微博封面必填且 < 5MB，缺失时后端自动抓取视频首帧兜底**、定时格式、声明选项合法性、视频号转载与原创冲突、自行拍摄时间地点必填）；一键提交多平台任务。
- **任务中心**：顺序任务队列；worker 进度/消息实时更新（**平滑进度**：worker 定时小步推进 + 上游日志阶段映射，前端 600ms 刷新并使用线性 CSS 过渡）；**平台状态回显**——发布完成后按平台页面显示「已发布 / 审核中 / 已提交 / 平台未通过 / 草稿已保存」徽标与消息，审核中任务可点击「刷新状态」回查抖音/快手/视频号作品管理页（微博暂不支持自动回查）；**抖音短信二次验证弹窗**（任务需要验证码时全局弹出输入框，提交后自动继续当前任务，也支持手动写入 `verify_code.txt` 兜底）；取消（终止 worker 进程组）；失败/取消重试；发布历史；结果 JSON 查看。
- **设置**：演练模式 / 真实模式切换；无头浏览器开关；历史条数；Worker 自检；本机信息；MCP 配置片段。
- **MCP（stdio）**：`platform_list`、`account_list`、`account_check`、`video_publish`（支持 `wait`）、`task_list`、`task_get`、`task_cancel`、`publish_history`。
- **自动化 worker**：JSON Lines 协议；演练模式（模拟登录二维码/校验/发布进度，并在结果中回显作品类型与声明）；真实模式直接调用 `social-auto-upload` 主线的四平台 `login/check/publish`，并通过 `worker/declaration_patches.py` 以子类补丁方式补齐声明自动化；同时通过 `allow_empty_title_on` 让上游原先的“标题必填”校验允许空标题（产品侧标题选填，空标题时不会写入占位文案）：抖音直传 `declaration`（不再隐式默认 AI）；快手补作者声明；视频号补视频标注 + 原创声明 + 转载来源/拍摄信息；微博补视频类型与新旧版内容声明；上游 `print`/日志重定向到 stderr 避免污染协议。`progress.py` 负责平滑进度（阶段上限 + 日志映射）；`publish_status.py` 负责发布后平台状态回显与任务状态回查。
- **账号持久化浏览器档案**：`worker/browser_profiles.py` 在导入上游模块前包装 `patchright.async_api.async_playwright`，把每次 `chromium.launch() + browser.new_context(storage_state=...)` 透明替换为 `launch_persistent_context(user_data_dir=<数据目录>/browser_profiles/<platform>_<accountId>)`；扫码登录与发布共用同一档案，`storage_state` 只用于补齐档案中缺失的 Cookie / localStorage，不覆盖档案中更新的状态，降低发布时被判定为新设备而触发短信验证的概率。删除账号时同步删除档案目录。
- **视频分析 / 自动封面**：`worker/video_frames.py` 使用项目 `.venv` 内置 OpenCV（不依赖 ffmpeg/ffprobe、不联网），按视频时长均匀抓取候选帧并保存裁剪好的 3:4 / 4:3 JPEG 到 `<数据目录>/derived_covers/v_<hash>/`；前端通过 Tauri asset 协议（`protocol-asset` + 运行时 `allow_file` 授权）播放本地视频与预览封面。
- **抖音短信验证码交互**：`worker/douyin_sms.py` 接管上游 `_read_verify_code`：优先实时消费 `<数据目录>/verify_code.txt`（由桌面端弹窗通过 Rust 命令写入），否则兼容上游目录文件；等待时上报 `sms_required` 事件，桌面端任意页面都会弹出输入框，提交后任务自动继续，无需重启或重建任务。
- **内嵌浏览器（开发环境实测）**：Tauri `unstable` 多 WebView 子 WKWebView 在「账号矩阵」右侧按占位区实时定位；四平台真实页面（抖音创作者中心 / 快手 passport 登录 / 视频号助手 / 微博 passport 登录）均可在内嵌浏览器加载；已有抖音账号从加密库注入 Cookie 后可直接进入已登录的抖音创作者中心管理页，WKWebView 回写的 92 条 Cookie（含 `.douyin.com` 域 Cookie 与 localStorage）重新加密入库后可被 Python worker 校验为「登录态有效」。真实扫码完成登录与发布仍需真实账号验收。
- **真实模式登录页冒烟（未扫码，worker 备用链路）**：在本机 headless patchright 下，四平台 worker 均已成功打开登录页并产出 `qr` 事件（base64 长度：抖音 2900、快手 688、微博 4496、视频号 60944）。说明 patchright Chromium、上游登录页导航与二维码提取链路可用；桌面端账号矩阵现已改用应用内嵌浏览器，worker `login` 仅保留为后端命令 / CLI 备用链路。
- **macOS 打包**：`tauri build` 生成 `VideoPublisher.app`（debug 约 58MB，不含 Python/Chromium 运行时）；无需 Apple 开发者账号、无需签名即可本机运行。
- **磁盘清理**：`scripts/clean.sh --build` 可清空 `.cache/cargo-target` / `.cache/uv` / `.cache/home` 等可重建缓存（保留 `.cache/dev-data` 账号数据、`.toolchain`、`.venv`、`worker/upstream`）；`scripts/clean.sh --stale` 只删历史构建哈希目录与 incremental 缓存，不删当前 `.app`。

## 界面截图（发布中心）

截图由 `scripts/screenshot_ui.py` 生成：无头 Chromium 加载真实 `dist` 前端，通过 mock `window.__TAURI__`（示例平台/账号/视频/封面，不访问平台、不写应用数据）驱动交互状态；用于视觉与交互回归，真实平台登录与发布仍以 `docs/ACCEPTANCE.md` 实机验收为准。

| 发布前检查：待处理项可点击直达 | 平台未登录：账号区「去登录」入口 |
|---|---|
| ![发布前检查](docs/screenshots/publish-blockers.png) | ![去登录入口](docs/screenshots/publish-account-entry.png) |

| 发布准备就绪：固定 Dock + 粘性发布设置 | 作品类型一键套用：按平台自定义 |
|---|---|
| ![发布就绪](docs/screenshots/publish-ready.png) | ![预设自定义](docs/screenshots/preset-editor.png) |

![提交成功](docs/screenshots/publish-submitted.png)

## 尚未完成 / 已知限制

- **未实发**：没有测试账号，真实平台的扫码登录完成、校验、发布、定时、抖音短信验证等尚未验证；真实模式 worker 已写好适配，登录页二维码已在四平台验证，发布链路需实发调校。内嵌浏览器已实测加载真实平台页面并可注入/回写已有账号登录态，但“在右侧内嵌网页里实际扫码完成四平台登录”仍需真实账号验收（尤其视频号微信二维码 iframe 跨域、微博扫码后跳转）。其中**四平台作品类型/声明自动化**（抖音自主声明不默认 AI、快手作者声明、视频号原创声明 + 视频标注及转载/自行拍摄弹窗、微博视频类型与新旧版内容声明）按上游与 QianFan-Sync 选择器实现，但尚未在真实账号上逐项确认页面 DOM/选项文案，首次实发时需重点核对。验收清单见 `docs/ACCEPTANCE.md`。
- **上游路径适配注意**：`social-auto-upload` 的 `conf.BASE_DIR` 必须是上游仓库根（用于加载 `utils/stealth.min.js` 等静态资源），因此 `worker/worker.py` 会把 `sau_commands.<platform>.resolve_account_file` 重写到应用数据目录的 Cookie 文件；抖音短信验证码优先通过桌面端弹窗写入数据目录 `verify_code.txt` 由 `douyin_sms.py` 实时消费（仍兼容手动写入上游根目录 `verify_code.txt`）。
- **持久化浏览器档案注意**：数据目录下 `browser_profiles/<platform>_<accountId>/` 是该账号的 Chromium 用户目录（包含设备指纹相关的本地状态与 Cookie），属于可清理的缓存；删除账号时会自动清理。若某些账号长期异常或需要彻底切换设备环境，可退出应用后删除对应目录重新扫码登录。无头模式仍可通过设置里的「无头浏览器」开关关闭以减少风控触发。
- **运行时打包未完成**：当前 `.app` 依赖项目内的 `.venv`、`.toolchain/browsers` 与 `worker/upstream`（通过项目根定位）；把 Python/Chromium/worker 打进 `.app` 资源目录的自包含打包是后续 M4 工作。macOS 轻量包 + Windows（`.msi`/NSIS）的分阶段打包方案、运行时目录布局、签名注意事项与磁盘控制规范见 [`docs/PACKAGING.md`](docs/PACKAGING.md)。
- **草稿/素材库**：后端已有 `drafts` 表与 `draft_list/draft_save/draft_delete` 命令，前端页面尚未做；视频素材按本地路径引用，不做复制。
- **真实模式下 `.app` 直接双击**：Tauri 应用无终端，worker stderr 日志不会显示；调试真实模式建议用 `scripts/run.sh` 从终端启动。
- **视频分析 / 自动封面**：`worker/video_frames.py` 基于项目 `.venv` 的 OpenCV 解码（不依赖 ffmpeg/ffprobe）；若遇到无法解码的编码/损坏文件会提示自动抓取失败，此时仍可手动上传本地封面图。`<数据目录>/derived_covers/` 为封面缓存目录，可随时清理。
- **视频时长/封面 / 进度 / 状态**：发布进度采用阶段化平滑推进（非真实上传字节百分比）；平台审核状态为管理页文本探测与作品管理页回查。
- **作品资产与撤销发布**：账号矩阵右侧直接使用平台官方作品管理页（撤销/删除即平台原生交互）；独立「作品资产」页的 `worker/works.py` 复用账号持久化浏览器档案打开作品管理页读取作品列表（含封面缩略图地址；页面直接加载平台 CDN 封面并带 `referrerpolicy=no-referrer`），并支持按作品标题定位卡片 → 删除菜单/复选 → 确认弹窗 → 重新拉取列表确认移除。各平台管理页 DOM 与文案可能改版，独立作品页自动化尚未在真实账号实发验证，失败时会返回明确提示而不会盲目重复删除；微博在独立作品资产页暂未适配。
- **本地视频预览**：通过 Tauri asset 协议加载选中的本地视频文件（仅在选中时授权该文件路径），不需要本地 HTTP 服务；如遇极端编码 WebView 无法播放但视频仍可上传。
- **MCP** 只提供 stdio；可选的本机 HTTP 模式未实现；MCP 的 `video_publish` 走与桌面端完全相同的发布链路，但账号登录扫码只能在桌面端完成。
- **Windows** 打包与 Windows 运行时未做（架构保持跨平台：Rust 核心与 Python worker 不依赖 macOS 专有接口，仅 Keychain/路径/进程清理有平台分支）。
- **依赖版本**：Tauri/Leptos/rmcp 版本已锁定在 `Cargo.lock`；Python 上游依赖由 `worker/upstream/social-auto-upload` 固定。

## 从零准备与运行

环境要求：macOS（Apple Silicon）、可访问 GitHub / crates.io / PyPI 的网络。不需要预装 Rust、Python 3.12、Node。

```bash
cd /Users/yangyang/workspace/video-publisher

# 1) 一次性准备隔离环境（幂等，可重复执行）
bash scripts/setup.sh

# 2) 构建（Leptos WASM + Tauri .app）
scripts/build.sh              # debug .app
# scripts/build.sh --release  # release .app

# 3) 运行（隔离数据目录 .cache/dev-data）
scripts/run.sh
```

> 开发期直接运行 `open .cache/cargo-target/debug/bundle/macos/VideoPublisher.app` 也可以（可执行文件在项目内，数据仍落在 `.cache/dev-data`）。

### 演练模式体验流程（无需真实账号）

1. 启动应用，进入「设置」开启 **演练模式** → 保存设置（也可以启动前 `export VIDEO_PUBLISHER_FAKE=1`）。
2. 进入「账号矩阵」：右侧内嵌浏览器始终加载平台真实网页（演练模式不会伪造登录/账号）；未登录时可直接看到平台官方二维码页面，切换平台、浏览器后退/刷新/地址栏状态均可用。
3. 若只需验证发布队列与任务链路，可先在真实模式完成一次扫码登录，再切回演练模式：进入「发布中心」选择任意本地视频文件（演练模式不检查文件是否存在）、填写标题，勾选平台并提交。
4. 在「任务中心」查看 worker 进度，约 2 秒后变为“发布成功（演练模式）”。

### 运行测试

```bash
scripts/test.sh
```

包含：
- `cargo test -p video-publisher --lib`：23 个测试（平台定义、声明元数据自洽与默认/校验、**一键套用自定义映射：平台选项/视频类型/原创冲突校验、默认映射补齐、SQLite 持久化跨 Core 重启沿用、恢复默认**、数据库 CRUD、旧库 `awaiting_input` 列迁移、AES-GCM 加解密/篡改/错误密钥/文件密钥、Core 演练端到端：登录→Cookie 加密→声明合法性校验→发布与声明回显→微博封面必填→历史→删除账号并清理持久化档案；短信验证码提交与校验；平台状态刷新前置校验；作品资产读取/删除前置校验；视频分析抓帧与微博缺失封面自动抓取首帧；`spawn_task` 在无 Tokio 运行时上下文中返回错误而非 panic 的回归测试；内嵌浏览器 4 组测试：账号档案 UUID 稳定隔离、四平台登录态判定、storage_state Cookie 转换/SameSite 规范化/localStorage 注入脚本、按账号状态选择平台入口 URL）。
- 运行 `scripts/worker_smoke.py`：不访问外网地验证 `browser_profiles.py`（持久化档案复用、Cookie/localStorage 种子补齐且不覆盖已更新状态）、`douyin_sms.py`、`progress.py`、`publish_status.py`（按标题定位「审核中 / 已发布」状态扫描）、`works.py`（作品列表解析、封面 URL 提取与卡片/触发器/可见文本查找 helper）、`allow_empty_title_on` 标题选填补丁。
- 构建 host 二进制并运行 `scripts/mcp_smoke.py`：真实拉起 `video-publisher --mcp`，验证 MCP `initialize`、`tools/list`（8 个工具）、`platform_list`（含四平台 `declaration` 选项与原创/转载/AI 预设、视频号原创能力、微博封面必填）、`account_list`、参数错误处理、`task_list`、`publish_history`。

界面截图回归（无头 Chromium + mock Tauri IPC，不访问平台/不写应用数据）：

```bash
source scripts/env.sh
python scripts/screenshot_ui.py --out docs/screenshots --scale 1
```

单独运行 worker 演练冒烟：

```bash
source scripts/env.sh
printf '{}' | python worker/worker.py ping --fake
printf '{"platform":"douyin","accountName":"demo"}' | python worker/worker.py login --fake
```

### 真实模式

在「设置」中关闭演练模式后：
- 账号矩阵 → 内嵌浏览器扫码登录：无账号的平台左侧显示「扫码登录」，右侧子 WKWebView 直接打开平台官方登录页，用手机扫码即可；每个平台只保留 1 个账号；检测到登录成功后，Rust 读取 WKWebView 最新 Cookie + localStorage，按 Playwright `storage_state` 格式 AES-256-GCM 加密入库（首次同步前明文只存在于内存与 WebKit 私有数据存储）。
- 已有账号点击平台：Rust 解密账号的 `storage_state`，通过原生 `WKHTTPCookieStore` 注入账号独立的 `WKWebsiteDataStore` 后导航到平台作品管理页；可直接在真实平台页面查看账号信息、作品并撤销/删除作品。离开页面或切换账号时会把最新登录态静默同步回数据库。
- 校验/发布：Rust 临时解密 Cookie 到 0600 文件，运行 worker 调用上游 `check`/`upload_video`，结束后重新加密并删除明文。检测/发布使用账号持久化 Chromium 档案（`<数据目录>/browser_profiles/<platform>_<accountId>`），首次运行会从内嵌浏览器写入的 `storage_state` 补齐 Cookie/localStorage；内嵌浏览器重新扫码成功后会自动清理旧 Chromium 档案以确保导入最新登录态。若发布仍触发抖音短信验证，桌面端会弹出验证码输入框，提交后任务自动继续。
- MCP 触发需要短信验证的任务时，`task_get` 的 `awaitingInput` 会显示 `sms_code`；可打开桌面端弹窗输入，或手动写入 `<数据目录>/verify_code.txt` 兜底。
- 目前还没有真实账号验证，真实模式属于“已接线、待实发”。

## MCP 接入

应用构建后，MCP 服务通过同一个可执行文件以 `--mcp` 参数启动（stdio）。在设置页可看到自动生成的本机路径配置，例如 Claude Desktop：

```json
{
  "mcpServers": {
    "video-publisher": {
      "command": "/Users/yangyang/workspace/video-publisher/.cache/cargo-target/debug/video-publisher",
      "args": ["--mcp"]
    }
  }
}
```

注意：
- MCP 客户端拉起进程时默认不继承 `VIDEO_PUBLISHER_DATA_DIR`；若希望 MCP 与桌面端共用同一份账号/任务数据，请把 `"env": {"VIDEO_PUBLISHER_DATA_DIR": "/Users/yangyang/workspace/video-publisher/.cache/dev-data"}` 一并写入配置（本机测试环境还需要 `VIDEO_PUBLISHER_KEY_FILE=1` 以使用文件主密钥，或确保 Keychain 可访问）。
- 演练模式开关保存在数据库 `settings` 表，MCP 进程与桌面端读同一数据库即共享模式。
- 扫码登录只能在桌面端完成；MCP 负责查账号、校验、发布、查询/取消任务、查历史。

## 目录结构

```
video-publisher/
├─ Cargo.toml / Cargo.lock      # Rust workspace（默认成员 src-tauri）
├─ rust-toolchain.toml          # stable + wasm32-unknown-unknown
├─ .cargo/config.toml           # target-dir → .cache/cargo-target（项目内）
├─ src-tauri/                   # Rust：Tauri 宿主 + 业务核心 + MCP
│  ├─ src/main.rs               # `--mcp` 与 GUI 双入口
│  ├─ src/lib.rs                # Tauri commands、产品配置、默认数据目录
│  ├─ src/core.rs               # 账号/登录/Cookie 保险箱/发布队列/worker 调度
│  ├─ src/embedded.rs           # 账号矩阵真实内嵌浏览器（Tauri 子 WKWebView / Cookie 注入与回写）
│  ├─ src/db.rs                 # SQLite schema 与 CRUD
│  ├─ src/crypto.rs             # AES-256-GCM + Keychain/文件主密钥
│  ├─ src/worker.rs             # worker 发现、命令构造、进程组清理
│  ├─ src/mcp.rs                # rmcp stdio server（8 个工具）
│  └─ tauri.conf.json           # 窗口、bundle、identifier
├─ frontend/                    # Leptos 0.8 前端（Rust → WASM）
│  ├─ src/main.rs               # 发布中心/账号管理/任务中心/设置 + 轮询
│  ├─ src/ipc.rs                # Tauri invoke 封装 + 类型
│  ├─ styles.css                # 手写界面样式
│  └─ Trunk.toml / index.html
├─ worker/
│  ├─ worker.py                 # JSON Lines 自动化 worker（fake + 真实适配）
│  ├─ declaration_patches.py    # 四平台作品类型/声明自动化的子类补丁
│  ├─ browser_profiles.py       # 账号持久化 Chromium 档案（patch async_playwright）
│  ├─ douyin_sms.py             # 抖音短信验证码实时消费与事件上报
│  ├─ progress.py               # 发布进度平滑推进与上游日志阶段映射
│  ├─ publish_status.py         # 发布后平台状态回显与作品管理页状态回查
│  ├─ works.py                  # 账号作品资产读取与撤销/删除（抖音/快手/视频号）
│  ├─ video_frames.py           # 视频抓帧 / 自动生成 3:4 与 4:3 封面（OpenCV）
│  ├─ protocol.md               # Rust ↔ Python 协议
│  └─ upstream/UPSTREAM_COMMIT  # 上游固定 commit
├─ scripts/
│  ├─ env.sh                    # source 后启用项目隔离环境
│  ├─ setup.sh                  # 一键准备隔离工具链与依赖
│  ├─ build.sh / run.sh / test.sh
│  ├─ clean.sh                  # 清理可重建构建缓存（--build / --stale），保留账号数据与工具链
│  ├─ worker_smoke.py           # 持久化档案 + 短信验证钩子冒烟
│  ├─ mcp_smoke.py
│  └─ screenshot_ui.py          # 无头 Chromium + mock IPC 发布页截图回归（不访问平台）
├─ docs/ARCHITECTURE.md / ACCEPTANCE.md / PACKAGING.md
├─ docs/screenshots/            # 发布中心界面截图（由 scripts/screenshot_ui.py 生成）
├─ NOTICE                       # 第三方许可说明
└─ app-icon.png / src-tauri/icons
```

## 许可证

本项目代码采用 MIT。自动化内核 `social-auto-upload` 为 MIT；详见 `NOTICE`。
