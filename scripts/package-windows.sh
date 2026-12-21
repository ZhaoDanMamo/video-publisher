#!/usr/bin/env bash
# 打包 Windows x64 免安装便携版（VideoPublisher-windows-x64.zip）。
#
# 组成：
#   VideoPublisher/video-publisher.exe                 # Rust/Tauri Windows 可执行文件（cargo-xwin 交叉编译）
#   VideoPublisher/resources/worker/                   # Worker 源码 + upstream + video_frames.py
#   VideoPublisher/resources/runtime/python/           # Python 3.12 Windows 可重定位运行时
#   VideoPublisher/resources/runtime/site-packages/    # Windows wheel 依赖（patchright/opencv/numpy/...）
#   VideoPublisher/resources/browser/                  # Windows Chromium 1208 + headless shell
#
# 用法：
#   scripts/package-windows.sh                 # 使用已构建 exe；缺失时再交叉编译
#   scripts/package-windows.sh --build         # 强制在 Docker 中 cargo-xwin 重新构建 exe
#   scripts/package-windows.sh --refresh-runtime  # 重新下载/安装 Windows 运行时依赖
#   scripts/package-windows.sh --no-zip        # 只组装目录，不压缩 zip
#   scripts/package-windows.sh --installer     # 额外用 Docker + NSIS 生成安装包 .exe
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
source scripts/env.sh

DO_BUILD=0
DO_ZIP=1
DO_INSTALLER=0
REFRESH=0
for arg in "$@"; do
  case "$arg" in
    --build) DO_BUILD=1 ;;
    --no-zip) DO_ZIP=0 ;;
    --installer) DO_INSTALLER=1 ;;
    --refresh-runtime) REFRESH=1 ;;
    -h|--help)
      sed -n '2,20p' "$0"
      exit 0
      ;;
    *) echo "未知参数：$arg" >&2; exit 2 ;;
  esac
done

WIN_CACHE="$ROOT/.cache/win-runtime"
WIN_TARGET="$ROOT/.cache/win-target"
EXE="$WIN_TARGET/x86_64-pc-windows-msvc/release/video-publisher.exe"
PY_VER="3.12.16"
PY_TAG="20261215"
PY_URL="https://github.com/astral-sh/python-build-standalone/releases/download/${PY_TAG}/cpython-${PY_VER}+${PY_TAG}-x86_64-pc-windows-msvc-install_only.tar.gz"
CHROME_VERSION="145.0.7632.6"
CHROME_WIN_URL="https://cdn.playwright.dev/builds/cft/${CHROME_VERSION}/win64/chrome-win64.zip"
HEADLESS_WIN_URL="https://cdn.playwright.dev/builds/cft/${CHROME_VERSION}/win64/chrome-headless-shell-win64.zip"

mkdir -p "$WIN_CACHE" "$WIN_TARGET"

if [ "$DO_BUILD" -eq 1 ] || [ ! -f "$EXE" ]; then
  echo "==> Docker cargo-xwin 交叉编译 Windows x64 可执行文件"
  mkdir -p "$ROOT/.cache/win-cargo-home" "$WIN_TARGET"
  docker run --rm --platform linux/amd64 \
    -v "$ROOT":/work -w /work \
    -e CARGO_HOME=/work/.cache/win-cargo-home \
    -e CARGO_TARGET_DIR=/work/.cache/win-target \
    -e CARGO_BUILD_JOBS=1 \
    rust:latest bash -c '
      set -euo pipefail
      export DEBIAN_FRONTEND=noninteractive
      apt-get update -qq
      apt-get install -y -qq --no-install-recommends clang lld llvm ca-certificates >/dev/null
      export RUSTUP_TOOLCHAIN=1.100.1
      rustup target add x86_64-pc-windows-msvc >/dev/null
      if [ ! -x /work/.cache/win-cargo-home/bin/cargo-xwin ]; then
        cargo install cargo-xwin --locked --root /work/.cache/win-cargo-home
      fi
      cargo xwin build --release -p video-publisher --target x86_64-pc-windows-msvc --bin video-publisher
    '
fi

if [ ! -f "$EXE" ]; then
  echo "未找到 Windows 可执行文件：$EXE" >&2
  exit 1
fi

echo "==> 准备 Windows Python 运行时 $PY_VER"
PY_DIR="$WIN_CACHE/python"
if [ "$REFRESH" -eq 1 ] || [ ! -x "$PY_DIR/python.exe" ]; then
  rm -rf "$PY_DIR" "$WIN_CACHE/python-extract"
  if [ ! -s "$WIN_CACHE/python.tar.gz" ] || [ "$REFRESH" -eq 1 ]; then
    curl --http1.1 -fL --retry 5 --retry-all-errors -o "$WIN_CACHE/python.tar.gz" "$PY_URL"
  fi
  mkdir -p "$WIN_CACHE/python-extract"
  tar -xzf "$WIN_CACHE/python.tar.gz" -C "$WIN_CACHE/python-extract"
  mv "$WIN_CACHE/python-extract/python" "$PY_DIR"
  rm -rf "$WIN_CACHE/python-extract" "$PY_DIR/Lib/test" "$PY_DIR/Lib/tkinter"
  find "$PY_DIR" -name '*.pdb' -delete 2>/dev/null || true
  find "$PY_DIR" -type d -name '__pycache__' -prune -exec rm -rf {} + 2>/dev/null || true
fi

echo "==> 准备 Windows site-packages（uv 解析 win_amd64 wheel）"
SITE_DIR="$WIN_CACHE/site-packages"
if [ "$REFRESH" -eq 1 ] || [ ! -d "$SITE_DIR/patchright" ] || [ ! -d "$SITE_DIR/cv2" ]; then
  rm -rf "$SITE_DIR"
  mkdir -p "$SITE_DIR"
  uv pip install \
    --python-platform x86_64-pc-windows-msvc \
    --python-version 3.12 \
    --target "$SITE_DIR" \
    'loguru==0.7.3' \
    'opencv-python>=4.13.0.92' \
    'patchright==1.58.2' \
    'qrcode==8.2' \
    'requests==2.32.3' \
    'segno>=1.6.6' \
    'tinycss2>=1.4.0,<2'
  rm -rf "$SITE_DIR/bin" "$SITE_DIR/include" "$SITE_DIR/share"
  find "$SITE_DIR" -type d -name '__pycache__' -prune -exec rm -rf {} + 2>/dev/null || true
  find "$SITE_DIR" -name '*.pyc' -delete 2>/dev/null || true
  find "$SITE_DIR" -maxdepth 1 \( -name '__editable__*' -o -name '*.pth' \) -delete 2>/dev/null || true
fi

BROWSER_DIR="$WIN_CACHE/browser"
if [ ! -f "$BROWSER_DIR/chromium-1208/chrome-win64/chrome.exe" ] || [ "$REFRESH" -eq 1 ]; then
  echo "==> 准备 Windows Chromium ${CHROME_VERSION}（chromium-1208）"
  if [ ! -s "$WIN_CACHE/chrome-win64.zip" ] || [ "$REFRESH" -eq 1 ]; then
    curl -fL --retry 3 -o "$WIN_CACHE/chrome-win64.zip" "$CHROME_WIN_URL"
  fi
  rm -rf "$WIN_CACHE/browser-extract"
  mkdir -p "$WIN_CACHE/browser-extract"
  unzip -q -o "$WIN_CACHE/chrome-win64.zip" -d "$WIN_CACHE/browser-extract"
  rm -rf "$BROWSER_DIR/chromium-1208"
  mkdir -p "$BROWSER_DIR/chromium-1208"
  mv "$WIN_CACHE/browser-extract/chrome-win64" "$BROWSER_DIR/chromium-1208/chrome-win64"
  touch "$BROWSER_DIR/chromium-1208/INSTALLATION_COMPLETE" "$BROWSER_DIR/chromium-1208/DEPENDENCIES_VALIDATED"
fi
if [ ! -f "$BROWSER_DIR/chromium_headless_shell-1208/chrome-headless-shell-win64/chrome-headless-shell.exe" ] || [ "$REFRESH" -eq 1 ]; then
  if [ ! -s "$WIN_CACHE/chrome-headless-shell-win64.zip" ] || [ "$REFRESH" -eq 1 ]; then
    curl -fL --retry 3 -o "$WIN_CACHE/chrome-headless-shell-win64.zip" "$HEADLESS_WIN_URL"
  fi
  rm -rf "$WIN_CACHE/browser-extract"
  mkdir -p "$WIN_CACHE/browser-extract"
  unzip -q -o "$WIN_CACHE/chrome-headless-shell-win64.zip" -d "$WIN_CACHE/browser-extract"
  rm -rf "$BROWSER_DIR/chromium_headless_shell-1208"
  mkdir -p "$BROWSER_DIR/chromium_headless_shell-1208"
  mv "$WIN_CACHE/browser-extract/chrome-headless-shell-win64" \
    "$BROWSER_DIR/chromium_headless_shell-1208/chrome-headless-shell-win64"
  touch "$BROWSER_DIR/chromium_headless_shell-1208/INSTALLATION_COMPLETE" \
    "$BROWSER_DIR/chromium_headless_shell-1208/DEPENDENCIES_VALIDATED"
  rm -rf "$WIN_CACHE/browser-extract"
fi

echo "==> 组装 Windows 便携目录"
OUT_ROOT="$ROOT/release/VideoPublisher-windows-x64"
APP="$OUT_ROOT/VideoPublisher"
RES="$APP/resources"
rm -rf "$OUT_ROOT"
mkdir -p "$RES/worker/upstream" "$RES/runtime" "$RES/browser"

cp "$EXE" "$APP/video-publisher.exe"
cp "$ROOT"/worker/*.py "$RES/worker/"
rsync -a \
  --exclude '.git' --exclude '__pycache__' --exclude '*.pyc' --exclude '.github' --exclude 'media' \
  --exclude '.DS_Store' --exclude 'logs' --exclude 'cookies' \
  "$ROOT/worker/upstream/social-auto-upload/" "$RES/worker/upstream/social-auto-upload/"
# 上游运行时会向 BASE_DIR 下写 logs / cookies；打包时排除本地开发残留并预建空目录。
mkdir -p \
  "$RES/worker/upstream/social-auto-upload/logs" \
  "$RES/worker/upstream/social-auto-upload/cookies/douyin_uploader" \
  "$RES/worker/upstream/social-auto-upload/cookies/ks_uploader" \
  "$RES/worker/upstream/social-auto-upload/cookies/tencent_uploader" \
  "$RES/worker/upstream/social-auto-upload/cookies/weibo_uploader"
cp "$ROOT/worker/upstream/UPSTREAM_COMMIT" "$RES/worker/upstream/UPSTREAM_COMMIT"
cp -R "$PY_DIR" "$RES/runtime/python"
cp -R "$SITE_DIR" "$RES/runtime/site-packages"
cp -R "$BROWSER_DIR/chromium-1208" "$RES/browser/"
cp -R "$BROWSER_DIR/chromium_headless_shell-1208" "$RES/browser/"

cat > "$APP/README-Windows.txt" <<'EOF'
融媒发布台 Windows x64 便携版
============================

启动：双击 video-publisher.exe

目录说明：
  video-publisher.exe                  主程序（GUI 与 --mcp 双入口）
  resources\worker\                    Python Worker 源码与 upstream
  resources\runtime\python\            Python 3.12 可重定位运行时
  resources\runtime\site-packages\     Windows 依赖（patchright / opencv / numpy / loguru 等）
  resources\browser\                   patchright Chromium 1208 + headless shell

数据目录：%APPDATA%\com.videopublisher.app
  包含 app.db、master.key、cookies/、logs/、failures/、backups/、browser_profiles/
  如 Keychain/Windows 凭据不可用，可设置环境变量 VIDEO_PUBLISHER_KEY_FILE=1 强制使用文件密钥。

自检（可选，命令提示符）：
  video-publisher.exe --self-check
  结果同时写入 %APPDATA%\com.videopublisher.app\self-check.json（命令行未显示时直接查看该文件）

MCP：
  在支持 stdio 的 MCP 客户端配置 command=video-publisher.exe, args=["--mcp"]。

说明：
  - 首次真实模式发布会使用内置 Chromium，不依赖系统 Chrome/Edge 或系统 Python。
  - 内嵌浏览器使用系统 WebView2 Runtime（Windows 10/11 通常自带；缺失时需安装 Evergreen Runtime）。
  - 未经代码签名，SmartScreen 可能提示“仍要运行”。
EOF

echo "==> 校验打包内容"
EXPECT=(
  "$APP/video-publisher.exe"
  "$RES/worker/worker.py"
  "$RES/worker/video_frames.py"
  "$RES/worker/upstream/social-auto-upload/conf.py"
  "$RES/runtime/python/python.exe"
  "$RES/runtime/site-packages/patchright/driver/package/browsers.json"
  "$RES/browser/chromium-1208/chrome-win64/chrome.exe"
  "$RES/browser/chromium_headless_shell-1208/chrome-headless-shell-win64/chrome-headless-shell.exe"
)
for f in "${EXPECT[@]}"; do
  [ -e "$f" ] || { echo "缺少打包文件：$f" >&2; exit 1; }
done
if [ -d "$RES/worker/upstream/social-auto-upload/.git" ]; then
  echo "错误：upstream 仍包含 .git" >&2
  exit 1
fi
file "$APP/video-publisher.exe" | sed 's#^#    #'
ls "$RES/runtime/site-packages/cv2" | head -5 | sed 's#^#    cv2/ #'
du -sh "$APP" "$RES/worker" "$RES/runtime" "$RES/browser"

if [ "$DO_ZIP" -eq 1 ]; then
  ZIP="$ROOT/release/VideoPublisher-windows-x64.zip"
  echo "==> 压缩 $ZIP"
  rm -f "$ZIP"
  (cd "$OUT_ROOT" && zip -q -r -6 "$ZIP" VideoPublisher)
  HASH_CMD="shasum -a 256"
  command -v shasum >/dev/null 2>&1 || HASH_CMD="sha256sum"
  (cd "$ROOT/release" && $HASH_CMD "$(basename "$ZIP")" > "$(basename "$ZIP").sha256")
  ls -lh "$ZIP" "$ZIP.sha256"
  cat "$ZIP.sha256"
fi

if [ "$DO_INSTALLER" -eq 1 ]; then
  echo "==> 生成安装向导图形资源并编译 NSIS 现代界面安装包"
  "$ROOT/.venv/bin/python" "$ROOT/scripts/make-installer-assets.py" "$OUT_ROOT" "$ROOT/app-icon.png"
  cp "$ROOT/src-tauri/icons/icon.ico" "$OUT_ROOT/installer-icon.ico"
  docker run --rm --platform linux/amd64 \
    -e HOST_UID="$(id -u)" \
    -e HOST_GID="$(id -g)" \
    -v "$OUT_ROOT":/pkg \
    -v "$ROOT/scripts":/scripts:ro \
    debian:bookworm-slim bash -c '
      set -euo pipefail
      export DEBIAN_FRONTEND=noninteractive
      apt-get update -qq
      apt-get install -y -qq --no-install-recommends nsis >/dev/null
      cd /pkg
      cp /scripts/windows-installer.nsi ./windows-installer.nsi
      rm -f VideoPublisher-windows-x64-setup.exe
      makensis -V2 windows-installer.nsi
      chown "${HOST_UID}:${HOST_GID}" VideoPublisher-windows-x64-setup.exe
    '
  SETUP="$ROOT/release/VideoPublisher-windows-x64-setup.exe"
  mv -f "$OUT_ROOT/VideoPublisher-windows-x64-setup.exe" "$SETUP"
  HASH_CMD="shasum -a 256"
  command -v shasum >/dev/null 2>&1 || HASH_CMD="sha256sum"
  (cd "$ROOT/release" && $HASH_CMD "$(basename "$SETUP")" > "$(basename "$SETUP").sha256")
  ls -lh "$SETUP" "$SETUP.sha256"
  cat "$SETUP.sha256"
fi

echo "==> Windows 便携版打包完成：$OUT_ROOT/VideoPublisher"
