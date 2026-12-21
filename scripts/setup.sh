#!/usr/bin/env bash
# 一键准备项目隔离环境。
# 所有工具链、Python、浏览器、缓存都落在项目目录内（.toolchain / .venv / .cache），不改动全局环境。
# 用法：bash scripts/setup.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
source scripts/env.sh

mkdir -p .toolchain/bin .cache/home worker/upstream

echo "==> [1/8] Rust 工具链（项目内 .toolchain/rustup + .toolchain/cargo）"
if [ ! -x "$CARGO_HOME/bin/rustc" ]; then
  curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs -o .toolchain/rustup-init.sh
  CARGO_HOME="$CARGO_HOME" RUSTUP_HOME="$RUSTUP_HOME" sh .toolchain/rustup-init.sh \
    -y --no-modify-path --profile minimal --default-toolchain stable
fi
export PATH="$ROOT/.toolchain/cargo/bin:$PATH"
rustc --version
rustup component add clippy >/dev/null
rustup target add wasm32-unknown-unknown >/dev/null

echo "==> [2/8] uv + Python 3.12（项目内 .toolchain/python 与 .venv）"
if [ ! -x "$ROOT/.toolchain/bin/uv" ]; then
  curl -LsSf https://astral.sh/uv/install.sh | env UV_INSTALL_DIR="$ROOT/.toolchain/bin" UV_NO_MODIFY_PATH=1 sh
fi
uv python install 3.12
if [ ! -x "$ROOT/.venv/bin/python" ]; then
  uv venv --python 3.12 .venv
fi

echo "==> [3/8] trunk v0.22.2（项目内 .toolchain/bin/trunk）"
if [ ! -x "$ROOT/.toolchain/bin/trunk" ]; then
  curl -fSL -o .toolchain/trunk.tar.gz \
    https://github.com/trunk-rs/trunk/releases/download/v0.22.2/trunk-aarch64-apple-darwin.tar.gz
  tar -xzf .toolchain/trunk.tar.gz -C .toolchain/bin
  rm -f .toolchain/trunk.tar.gz
fi
trunk --version

echo "==> [4/8] tauri-cli 2.13.1（项目内 .toolchain/bin/tauri）"
if [ ! -x "$ROOT/.toolchain/bin/tauri" ]; then
  curl -fSL -o .toolchain/tauri-cli.zip \
    https://github.com/tauri-apps/tauri/releases/download/tauri-cli-v2.13.1/cargo-tauri-aarch64-apple-darwin.zip
  mkdir -p .toolchain/tauri-cli-tmp
  unzip -oq .toolchain/tauri-cli.zip -d .toolchain/tauri-cli-tmp
  cp .toolchain/tauri-cli-tmp/cargo-tauri .toolchain/bin/tauri
  chmod +x .toolchain/bin/tauri
  rm -rf .toolchain/tauri-cli-tmp .toolchain/tauri-cli.zip
fi
tauri --version

echo "==> [5/8] social-auto-upload 主线（固定 commit，仅克隆到 worker/upstream/）"
UPSTREAM="$ROOT/worker/upstream/social-auto-upload"
PINNED="$(tr -d '[:space:]' < worker/upstream/UPSTREAM_COMMIT)"
if [ ! -d "$UPSTREAM/.git" ]; then
  git clone --depth 1 https://github.com/dreammis/social-auto-upload.git "$UPSTREAM"
fi
if [ "$(git -C "$UPSTREAM" rev-parse HEAD)" != "$PINNED" ]; then
  git -C "$UPSTREAM" fetch --depth 1 origin "$PINNED"
  git -C "$UPSTREAM" checkout -q FETCH_HEAD
fi
cat > "$UPSTREAM/conf.py" <<'PY'
# 由 video-publisher setup 生成：BASE_DIR 必须保持为上游仓库根目录，
# 因为上游代码会用 BASE_DIR 定位 utils/stealth.min.js 等静态资源；
# 账号 Cookie 文件路径由 worker 显式传入（位于应用数据目录）。
from pathlib import Path

BASE_DIR = Path(__file__).parent.resolve()
XHS_SERVER = "http://127.0.0.1:11901"
LOCAL_CHROME_PATH = ""
LOCAL_CHROME_HEADLESS = True
DEBUG_MODE = False
YT_PROXY = None
BROWSER_LAUNCH_ARGS = []
PY
echo "    upstream commit: $(git -C "$UPSTREAM" rev-parse HEAD)"

echo "==> [6/8] Python 依赖 + patchright Chromium（项目内 .venv 与 .toolchain/browsers）"
uv pip install --python "$ROOT/.venv/bin/python" -e "$UPSTREAM" ruff
if ! find "$PLAYWRIGHT_BROWSERS_PATH" -maxdepth 1 -type d -name 'chromium-*' 2>/dev/null | grep -q .; then
  "$ROOT/.venv/bin/patchright" install chromium
fi
du -sh "$PLAYWRIGHT_BROWSERS_PATH"

echo "==> [7/8] wasm-bindgen-cli 0.2.130（项目内 .toolchain/wasm-bindgen）"
if [ ! -x "$ROOT/.toolchain/wasm-bindgen/bin/wasm-bindgen" ]; then
  cargo install wasm-bindgen-cli --version 0.2.130 --locked --root "$ROOT/.toolchain/wasm-bindgen"
fi
# Trunk 默认把工具缓存在 $HOME/Library/Caches；构建脚本会把 HOME 指向 .cache/home，
# 这里预置 wasm-bindgen，避免从 GitHub Release 缓慢下载。
CACHE="$ROOT/.cache/home/Library/Caches/dev.trunkrs.trunk/wasm-bindgen-0.2.130"
mkdir -p "$CACHE"
cp -f "$ROOT/.toolchain/wasm-bindgen/bin/"* "$CACHE/"
chmod +x "$CACHE/"*

echo "==> [8/8] 完成"
echo "    source scripts/env.sh"
echo "    scripts/build.sh        # 构建前端 + debug .app"
echo "    scripts/test.sh         # 运行测试"
