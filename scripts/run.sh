#!/usr/bin/env bash
# 以“项目隔离”方式启动已构建的 .app（数据目录固定在新项目 .cache/dev-data）。
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
source scripts/env.sh
BIN="$ROOT/.cache/cargo-target/debug/bundle/macos/VideoPublisher.app/Contents/MacOS/video-publisher"
if [ "${1:-}" = "--release" ]; then
  BIN="$ROOT/.cache/cargo-target/release/bundle/macos/VideoPublisher.app/Contents/MacOS/video-publisher"
fi
if [ ! -x "$BIN" ]; then
  echo "尚未构建 .app，请先运行 scripts/build.sh" >&2
  exit 1
fi
echo "启动：$BIN"
echo "数据目录：$VIDEO_PUBLISHER_DATA_DIR"
exec "$BIN" "$@"
