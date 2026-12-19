#!/usr/bin/env bash
# 清理可重建的构建缓存，降低项目内隐藏目录占用。
#
# 用法：
#   scripts/clean.sh            # 等同 --build：删除 Rust cargo-target / uv / Trunk 缓存（需重新构建 .app）
#   scripts/clean.sh --stale    # 不删除当前 .app：清理旧的历史构建哈希目录与 incremental 缓存
#   scripts/clean.sh --build    # 同上默认模式
#
# 始终保留：.cache/dev-data（账号 / Cookie / SQLite / 封面缓存）、.toolchain（工具链与 Chromium）、.venv、worker/upstream
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MODE="${1:---build}"

remove_pycache() {
  find worker scripts -name "__pycache__" -type d -prune -exec rm -rf {} + 2>/dev/null || true
}

case "$MODE" in
  --stale|stale)
    echo "==> 清理旧的视频发布器构建输出（保留最新 2 个哈希目录与当前 .app）"
    BUILD_ROOT="$ROOT/.cache/cargo-target/debug/build/video-publisher"
    if [ -d "$BUILD_ROOT" ]; then
      # 按修改时间倒序保留最新 2 个目录（当前构建 + 最近测试构建）
      ls -1t "$BUILD_ROOT" | tail -n +3 | while IFS= read -r d; do
        [ -n "$d" ] && rm -rf "$BUILD_ROOT/$d"
      done
    fi
    rm -rf "$ROOT/.cache/cargo-target/debug/incremental"
    remove_pycache
    ;;
  --build|build|"")
    echo "==> 清理 Rust / uv / Trunk 构建缓存（保留账号数据、.toolchain、.venv、worker/upstream）"
    if pgrep -f "VideoPublisher.app/Contents/MacOS/video-publisher" >/dev/null 2>&1; then
      echo "提示：检测到 VideoPublisher 仍在运行；清理后需要重新执行 scripts/build.sh 与 scripts/run.sh。" >&2
    fi
    rm -rf "$ROOT/.cache/cargo-target" "$ROOT/.cache/uv" "$ROOT/.cache/home" "$ROOT/dist"
    remove_pycache
    ;;
  --help|-h)
    sed -n '2,12p' "$0"
    exit 0
    ;;
  *)
    echo "未知参数：$MODE（支持 --build | --stale）" >&2
    exit 2
    ;;
esac

echo "==> 当前项目占用："
du -sh "$ROOT" "$ROOT/.cache" "$ROOT/.toolchain" "$ROOT/.venv" 2>/dev/null || true
echo "提示：clean 不会删除 .cache/dev-data（账号与登录态）；需要彻底重置数据请手动备份/删除该目录。"
