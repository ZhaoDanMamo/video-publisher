#!/usr/bin/env bash
# 用法：source scripts/env.sh
# 把 Rust / Python / uv / Chromium / 缓存全部限制在项目目录内，不污染全局环境。
if [ -z "${VIDEO_PUBLISHER_ROOT:-}" ]; then
  if [ -n "${ZSH_VERSION:-}" ]; then
    _vp_src="${(%):-%x}"
  else
    _vp_src="${BASH_SOURCE[0]:-$0}"
  fi
  VIDEO_PUBLISHER_ROOT="$(cd "$(dirname "$_vp_src")/.." && pwd)"
  unset _vp_src
fi
export VIDEO_PUBLISHER_ROOT
export RUSTUP_HOME="$VIDEO_PUBLISHER_ROOT/.toolchain/rustup"
export CARGO_HOME="$VIDEO_PUBLISHER_ROOT/.toolchain/cargo"
export CARGO_TARGET_DIR="$VIDEO_PUBLISHER_ROOT/.cache/cargo-target"
export UV_PYTHON_INSTALL_DIR="$VIDEO_PUBLISHER_ROOT/.toolchain/python"
export UV_CACHE_DIR="$VIDEO_PUBLISHER_ROOT/.cache/uv"
export PIP_CACHE_DIR="$VIDEO_PUBLISHER_ROOT/.cache/pip"
export PLAYWRIGHT_BROWSERS_PATH="$VIDEO_PUBLISHER_ROOT/.toolchain/browsers"
export VIDEO_PUBLISHER_UPSTREAM_DIR="$VIDEO_PUBLISHER_ROOT/worker/upstream/social-auto-upload"
export VIDEO_PUBLISHER_PROJECT_ROOT="$VIDEO_PUBLISHER_ROOT"
export XDG_CACHE_HOME="$VIDEO_PUBLISHER_ROOT/.cache/xdg"
export PATH="$VIDEO_PUBLISHER_ROOT/.toolchain/bin:$VIDEO_PUBLISHER_ROOT/.toolchain/cargo/bin:$VIDEO_PUBLISHER_ROOT/.toolchain/wasm-bindgen/bin:$VIDEO_PUBLISHER_ROOT/.venv/bin:$PATH"

# 默认数据目录（可覆盖）：开发/测试时建议使用独立目录，避免污染正式数据
export VIDEO_PUBLISHER_DATA_DIR="${VIDEO_PUBLISHER_DATA_DIR:-$VIDEO_PUBLISHER_ROOT/.cache/dev-data}"
# 本地未签名 CLI 环境默认用数据目录下的 0600 主密钥文件，避免反复弹 Keychain 授权；
# 需要验证 Keychain 时执行 `unset VIDEO_PUBLISHER_KEY_FILE`。
export VIDEO_PUBLISHER_KEY_FILE="${VIDEO_PUBLISHER_KEY_FILE:-1}"
