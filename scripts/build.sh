#!/usr/bin/env bash
# 构建前端（Leptos → WASM）与 macOS .app。
# 用法：scripts/build.sh [--release]
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
source scripts/env.sh

# 预置 Trunk 的 wasm-bindgen 缓存（放在项目 .cache/home 下，不写全局 ~/Library/Caches）
CACHE="$ROOT/.cache/home/Library/Caches/dev.trunkrs.trunk/wasm-bindgen-0.2.130"
if [ ! -x "$CACHE/wasm-bindgen" ] && [ -x "$ROOT/.toolchain/wasm-bindgen/bin/wasm-bindgen" ]; then
  mkdir -p "$CACHE"
  cp -f "$ROOT/.toolchain/wasm-bindgen/bin/"* "$CACHE/"
  chmod +x "$CACHE/"*
fi

echo "==> 构建 Leptos 前端（WASM）"
(cd frontend && HOME="$ROOT/.cache/home" trunk build --release)
ls -lh dist

echo "==> 构建 Tauri 应用"
if [ "${1:-}" = "--release" ]; then
  tauri build --bundles app
  echo "产物：$ROOT/.cache/cargo-target/release/bundle/macos/VideoPublisher.app"
else
  tauri build --debug --bundles app
  echo "产物：$ROOT/.cache/cargo-target/debug/bundle/macos/VideoPublisher.app"
fi
