# 打包与跨平台方案（macOS + Windows）

> 目标：开发期继续使用项目内隔离环境（`.toolchain` / `.venv` / `.cache`），发布期产出**不依赖项目目录、也不依赖目标机器全局环境**的桌面安装包；同时避免把开发缓存带进安装包或无限占用磁盘。
>
> **发布版核心原则是客户端私有隔离**：安装器把应用运行所需的 Python runtime、site-packages、Worker 源码与 Chromium 安装到客户端自己的目录（或客户端专属用户目录），不要求目标机器预装 Python / Node / Chrome / Rust，也不要求用户手动配置 `PATH` 或环境变量。开发期 `.toolchain` / `.venv` 只是构建机工具，不随发布包分发。本应用运行时只用内嵌 SQLite 与本地 Worker 子进程，不需要另外安装 MySQL / Redis / RabbitMQ 等外部服务。

## 1. 先区分三类体积

| 类别 | 位置 | 是否随安装包分发 | 说明 |
|---|---|---|---|
| 源码 | Git 跟踪文件（目前约 1.7 MB） | 否 | 与运行时体积无关 |
| 开发缓存 | `.cache/cargo-target`、`.cache/uv`、`.cache/home` | **否** | Rust 调试符号、历史构建哈希目录、包下载缓存；可随时重建 |
| 开发工具链 | `.toolchain`、`.venv`、`worker/upstream` | **否**（只取必要运行文件） | 仅开发/构建环境使用 |
| 用户数据 | macOS `~/Library/Application Support/com.videopublisher.app`；Windows `%APPDATA%\com.videopublisher.app` | 否 | SQLite、加密 Cookie、账号浏览器档案；不放在安装目录 |
| 运行缓存 | macOS `~/Library/Caches/com.videopublisher.app`；Windows `%LOCALAPPDATA%\com.videopublisher.app` | 否 | Chromium、视频抓帧封面缓存；可随时清理重建 |
| 发布产物 | `.dmg` / `.msi` / `.app` / 解压目录 | 是 | 只含 Rust 二进制、WASM 前端、Worker 源码与运行时 |

当前占用大的原因是开发缓存：反复构建不同 feature/dependency 时，Cargo 在 `debug/build/video-publisher/<hash>/out/` 下留下了几十份历史输出（每份约 0.9–1.1 GB 的 `.a`/`.rlib` 调试中间产物）。

清理：

```bash
scripts/clean.sh --stale   # 只删历史构建哈希目录 + incremental，保留当前 .app
scripts/clean.sh --build   # 删除全部 Rust/uv/Trunk 缓存；下次 scripts/build.sh 重新编译
# 始终保留 .cache/dev-data（账号数据）与 .toolchain/.venv/worker/upstream
```

## 2. 发布时的目录结构

Rust 主程序仍是单个 Tauri 2 可执行文件（前端 WASM 已编译进二进制），Python Worker 作为资源随包分发。

### macOS（Apple Silicon，`aarch64-apple-darwin`）

```text
VideoPublisher.app/Contents/
├── MacOS/video-publisher              # Tauri 可执行文件（GUI + --mcp 双入口）
└── Resources/
    ├── worker/
    │   ├── worker.py                  # 包含 declaration_patches、browser_profiles、works 等
    │   ├── video_frames.py
    │   └── upstream/social-auto-upload/   # 只放运行所需源码与 utils/stealth.min.js，不含 .git
    └── runtime/
        ├── python/                    # 可重定位 Python 3.12（python-build-standalone）
        │   └── bin/python3
        └── site-packages/             # patchright、playwright、opencv-python-headless、numpy、loguru 等
```

### Windows（x64 优先，`x86_64-pc-windows-msvc`）

安装目录（推荐每用户安装 `%LOCALAPPDATA%\Programs\VideoPublisher`，无需管理员权限；若装到 `C:\Program Files\VideoPublisher` 则安装时需要提权）：

```text
%LOCALAPPDATA%\Programs\VideoPublisher\        # 客户端私有安装目录
├── video-publisher.exe                        # Tauri 可执行文件（GUI + --mcp）
├── WebView2Loader.dll（由 Tauri 处理）
└── resources\
    ├── worker\                                # 同 macOS（仅运行所需源码与 upstream，不含 .git）
    ├── runtime\
    │   ├── python\                            # Windows 可重定位/嵌入式 Python 3.12
    │   │   └── python.exe
    │   └── site-packages\                     # 四平台 Windows wheel（patchright/opencv/numpy/loguru 等）
    └── browser\                               # 离线完整版安装时解压的 patched Chromium
        └── chromium-<version>\...
```

- **不依赖系统 Python / Node / 全局 Chrome**：Python runtime、依赖包、Worker、Chromium 都在客户端目录；Worker 子进程使用安装目录里的 `resources\runtime\python\python.exe`，`PLAYWRIGHT_BROWSERS_PATH` 指向安装目录 `resources\browser`（若安装到只读的 Program Files，则 Chromium 解压到客户端私有缓存 `%LOCALAPPDATA%\VideoPublisher\browser`）。
- **可写数据与安装目录分离**：SQLite、加密 Cookie、账号浏览器档案写入 `%APPDATA%\VideoPublisher`；Chromium 解压缓存、派生封面等写入 `%LOCALAPPDATA%\VideoPublisher`。这样升级/卸载安装目录不会误删账号，也避免 Program Files 无写权限。
- **WebView2 与 VC++ 运行时**：WebView2 Runtime 是 Windows 系统共享组件（Win10/11 通常已带），由安装器检测并在缺失时用微软 Evergreen Bootstrapper 安装；完全离线环境可在安装包内附带离线 WebView2 安装器（或固定版本运行时放客户端目录）。MSVC C 运行库优先随 Rust 静态链接（`+crt-static`），否则把 VC++ Redistributable 作为安装前置打进安装器。

> Worker 运行时不要用 `--target` 把 macOS/Windows 的 venv 混在一起；每个平台在各自构建机/CI 上分别安装 `requirements`。Python 包里的原生扩展（OpenCV、cryptography 等）必须目标平台 wheel。

### 浏览器（Chromium）两种策略

Patchright 需要匹配版本的 patched Chromium（当前 `.toolchain/browsers` 约 520 MB/平台，属于最大运行时体积）。**无论哪种策略，都只使用客户端自己的 Chromium，绝不复用目标机器上的系统 Chrome/Edge。**

- **默认推荐：离线完整包（安装即具备完整环境）**：安装包内置 Chromium 压缩包（或作为安装器内的可选组件），安装时解压到客户端私有目录（安装目录 `resources\browser` 或 `%LOCALAPPDATA%\VideoPublisher\browser`），校验版本与 SHA-256；安装完成即可离线运行，不依赖首次启动联网。Chromium 压缩包应在安装时解压，避免把未压缩的 500 MB 嵌套 Helper 可执行文件直接塞进 macOS `.app` 做深度签名/公证，也避免安装目录初次启动时的大量写入。
- **可选：轻量安装包（首次联网获取 Chromium）**：只带 Python runtime 与 Worker；首次进入真实模式/首次发布前自动下载匹配版本 Chromium 到客户端专属缓存目录，校验 SHA-256，带进度与重试，支持内网镜像/离线导入。仍属于客户端私有隔离，只是把 Chromium 的落盘时机推迟到首次运行。
- **离线内网交付**：使用离线完整包，或在安装介质旁放独立 `browser-offline.zip`，安装器校验后解压到客户端目录，全程无需外网。

体积预估（因版本而异）：

| 组成 | 未压缩 | 压缩安装包增量 |
|---|---|---|
| Rust 二进制 + WASM 前端（release） | 约 30–60 MB | 约 15–30 MB |
| Python runtime + site-packages | 约 180–260 MB | 约 70–110 MB |
| Worker 源码 + upstream | < 5 MB | < 2 MB |
| Chromium（单独下载/离线包） | 约 300–550 MB | 约 150–220 MB |

因此：
- 轻量安装包（首次联网下载 Chromium）：约 **80–150 MB**
- 离线完整包：约 **300–500 MB**

## 3. 代码层需要适配的点

### 已完成/易做（与平台无关）

- 前端 WASM 与 Tauri 2 配置跨平台；`tauri build` 在哪个平台构建就产出该平台安装包（macOS 上不能直接产出可用的 Windows WebView2 安装包）。
- `WorkerConfig::discover()` 已预留按可执行文件位置找 Worker 的分支；打包阶段只需扩展资源目录布局：
  - macOS：`exe/../Resources/worker`、`exe/../Resources/runtime/python/bin/python3`
  - Windows：`exe/resources/worker`、`exe/resources/runtime/python/python.exe`
  - 默认数据目录：macOS `Application Support`；Windows `%APPDATA%`
  - 浏览器路径：从运行缓存目录读取，并注入 `PLAYWRIGHT_BROWSERS_PATH`
- `scripts/build.sh` / `tauri.conf.json` 的 `bundle.resources` 只复制 `worker` 与 `runtime`（排除 `.git`、`__pycache__`、测试、`node_modules`）。

### macOS 专属

- 代码签名：Developer ID Application + Hardened Runtime；若内置 Python/Chromium 可执行文件，需要逐个签名嵌套二进制；**推荐把 Python runtime 作为 `.app` 资源内签名，Chromium 首次下载到缓存目录**（不进 app bundle）。
- 公证：`xcrun notarytool submit ... && xcrun stapler staple`；未签名/未公证版本可继续本地 ad-hoc 运行，但分发会被 Gatekeeper 拦截。
- Tauri 的 `embedded.rs` 已用 macOS WKWebView（含 `safeAreaInsets` 偏移、WKHTTPCookieStore 原生 Cookie 注入/读取）；这是 macOS 实现，Windows 见下。

### Windows 专属（迁移时）

1. **构建环境**：必须在 Windows runner（例如 GitHub Actions `windows-latest`）上执行 `tauri build`，产出 `.msi`（WiX）或 NSIS `.exe`；安装器负责把 `resources\runtime`、`resources\worker`、Chromium 压缩包安装/解压到客户端私有目录，并检测/引导安装 WebView2 Runtime（Tauri 的 WebView2 安装策略兜底）。
2. **`worker.rs`**：
   - 现在 `std_command`/`tokio_command` 用 Unix `setsid()`，`terminate_process_group` 用 `kill(-pid)`；Windows 改为 Win32 Job Object（`CreateJobObjectW` + `AssignProcessToJobObject` + `TerminateJobObject`），或先 `taskkill /PID <pid> /T /F` 做兼容层。
   - Python 路径候选加 `runtime/python/python.exe`；隐藏子进程控制台窗口（`CREATE_NO_WINDOW`）。
3. **`crypto.rs`**：`keyring` 目前 features 只有 `apple-native`；Windows 开启 `windows-native` 或 DPAPI 兜底，保持 32 字节主密钥与 AES-256-GCM 格式一致。
4. **`embedded.rs`**（内嵌浏览器）：
   - macOS WKHTTPCookieStore 读写是 `#[cfg(target_os = "macos")]`；Windows 的 WebView2 对应实现是 `ICoreWebView2CookieManager`（`GetCookies` / `CreateCookie` / `AddOrUpdateCookie`），同样必须保留 Domain 前导点与 HttpOnly/Secure/SameSite；
   - `profile_identifier` 在 Tauri 2.13 已支持 WebView2 profile；`remove_profile` 同样可用；
   - Windows 没有标题栏安全区（`safeAreaInsets` 视为 `(0,0)`），但需确认 WebView2 子控件坐标相对于窗口客户区；
   - `window.add_child`（`unstable` feature）在 Windows 上创建子 WebView2，API 已支持。
5. **Worker 依赖**：`opencv-python-headless`、`patchright`、`playwright` 等按 Windows wheel 安装；`video_frames.py` 的视频解码路径复用 OpenCV；`worker/worker.py` 中仅用标准库与跨平台路径。
6. **自动化启动**：Windows 上 patchright 要使用 `channel="chromium"` / 对应 win64 浏览器版本，`PLAYWRIGHT_BROWSERS_PATH` 指向缓存目录；无头模式、代理等保持现有参数。
7. **Windows 打包体积**：不要复制 macOS `.toolchain`；在 Windows CI 生成独立 `runtime` 与 `.msi`。

### Linux（以后可选）

Tauri 2 + WebKitGTK 可构建，但当前声明只支持 macOS/Windows；`embedded.rs` 需 Linux WebKitGTK CookieManager 实现，Worker 进程组已有 Unix `setsid()` 基础。

## 4. 推荐的分阶段实施顺序

1. **阶段 0（已完成/当前）**：`scripts/clean.sh` 清理构建缓存；开发期 `.cache` 不再累积 44 个历史构建目录；发布文档固定资源布局。
2. **阶段 1（macOS 自包含，已落地）**：`scripts/package-runtime.sh`（默认内置 Chromium，`--no-browser` 可生成轻量包）与 `scripts/build.sh --self-contained` 生成 `release/VideoPublisher.app`（约 875MB），`VideoPublisher.app/Contents/MacOS/video-publisher --self-check` 可验证 bundled=true、projectRoot=null 与 bundled worker fake/real ping；下列签名/公证与首次下载器仍可按发布需要继续扩展。原始规划：
   - 增加 `scripts/package-runtime.sh`：用 `uv`/standalone Python 生成 `runtime/python` + `runtime/site-packages`，复制 worker 源码（不含 `.git`），生成轻量 `.app`/`.dmg`；
   - 扩展 `WorkerConfig::discover` 的 `Resources` 路径查找与数据/缓存目录（Application Support / Caches）；
   - 首次运行 Chromium 下载器（校验版本+sha256，写入 Caches），提供环境变量/设置项指定离线浏览器包；
   - 验证从 `/Applications` 启动、删除开发目录后仍可运行、MCP `--mcp` 自包含调用。
3. **阶段 2（Windows 移植，已产出交叉打包产物）**：
   - 已落地：`scripts/package-windows.sh` 使用 Docker `cargo-xwin`（`rust:latest`，`--platform linux/amd64`，单并发防 OOM）交叉编译 release `video-publisher.exe`；从 python-build-standalone 下载 Windows Python 3.12.16、`uv pip install --python-platform x86_64-pc-windows-msvc` 解析 win_amd64 wheels、Playwright CFT Chrome 145.0.7632.6（chromium-1208 + headless shell）并组装 `resources/{worker,runtime,browser}`；`release/VideoPublisher-windows-x64.zip`（402MB）与 Docker+NSIS 生成的 `release/VideoPublisher-windows-x64-setup.exe`（269MB，NSIS MUI2 中文向导：自定义品牌图标/头图/欢迎图、组件页桌面与开始菜单快捷方式勾选、完成页立即启动勾选）均已产出。
   - 代码适配：`worker.rs` 增加 `CREATE_NO_WINDOW`、`terminate_process_group` 使用 `taskkill /PID /T /F`；`crypto.rs` 的 `keyring` 启用 `windows-native`（失败回退文件主密钥）；`default_data_dir` 使用 `%APPDATA%\com.videopublisher.app`；`WorkerConfig` 识别 `resources/{worker,runtime/python,browser}` 并注入 `PYTHONPATH`。
   - 待在真实 Windows 机器验证：zip/安装器运行、`--self-check`、WebView2 Runtime 检测、内嵌浏览器登录态（当前非 macOS 仍走 Tauri Cookie 回退，完整 WebView2 CookieManager 可继续实现）、发布与状态回查实机回归、卸载。
4. **阶段 3（发布工程）**：代码签名/公证、自动更新、崩溃日志；默认产出「离线完整包」（Python runtime + worker + Chromium 压缩包全部装入客户端私有目录，安装即用），同时保留轻量安装包（首次按需下载 Chromium 到客户端私有缓存）供可选分发。

## 5. 磁盘控制规范

- **开发目录**只保留源码、`.toolchain`、`.venv`、`worker/upstream`、`.cache/dev-data`（账号数据）与当前构建目录；`scripts/clean.sh --stale` 可在不重编的情况下清历史构建目录，`--build` 彻底清缓存。
- **发布产物**单独放到 `release/` 或 CI artifact，不提交 Git；安装包只含运行时（不含 `.git`、`cargo-target`、`.toolchain` 全套、测试/研究缓存）。
- **CI** 使用缓存但设置清理策略：`dtolnay/rust-toolchain` + `Swatinem/rust-cache`，只缓存 `~/.cargo/registry` 与必要的 `target` 子目录（避免缓存整个 `debug/build` 历史目录）；Python 使用 `uv cache prune` / Playwright 浏览器缓存 key 带版本号。
- `.gitignore` 继续忽略 `.cache/`、`.toolchain/`、`.venv/`、`src-tauri/gen/`、`worker/upstream/social-auto-upload/`、`dist/`，避免误提交大文件。
