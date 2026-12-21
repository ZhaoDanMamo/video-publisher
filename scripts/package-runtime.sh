#!/usr/bin/env bash
# 生成自包含 macOS .app：把 Python runtime、site-packages、Worker 源码、upstream 与 Chromium
# 放入 VideoPublisher.app/Contents/Resources，不依赖项目目录或系统 Python/Chrome。
#
# 用法：
#   scripts/package-runtime.sh [--release] [--skip-build] [--no-browser] [--app <path>] [--out <path>]
#
# 默认输出：release/VideoPublisher.app（release/ 已被 .gitignore 忽略）。
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
source scripts/env.sh

RELEASE=0
SKIP_BUILD=0
WITH_BROWSER=1
APP_SRC=""
OUT=""

while [ $# -gt 0 ]; do
  case "$1" in
    --release) RELEASE=1 ;;
    --skip-build) SKIP_BUILD=1 ;;
    --no-browser) WITH_BROWSER=0 ;;
    --app) shift; APP_SRC="${1:-}" ;;
    --out) shift; OUT="${1:-}" ;;
    -h|--help)
      sed -n '2,10p' "$0"
      exit 0
      ;;
    *) echo "未知参数：$1" >&2; exit 2 ;;
  esac
  shift
done

if [ "$SKIP_BUILD" -eq 0 ]; then
  if [ "$RELEASE" -eq 1 ]; then
    bash "$ROOT/scripts/build.sh" --release
  else
    bash "$ROOT/scripts/build.sh"
  fi
fi

if [ -z "$APP_SRC" ]; then
  if [ "$RELEASE" -eq 1 ]; then
    APP_SRC="$ROOT/.cache/cargo-target/release/bundle/macos/VideoPublisher.app"
  else
    APP_SRC="$ROOT/.cache/cargo-target/debug/bundle/macos/VideoPublisher.app"
  fi
fi
if [ ! -d "$APP_SRC" ]; then
  echo "未找到应用包：$APP_SRC" >&2
  exit 1
fi
if [ -z "$OUT" ]; then
  OUT="$ROOT/release/VideoPublisher.app"
fi

echo "==> 复制应用壳：$APP_SRC -> $OUT"
rm -rf "$OUT"
mkdir -p "$(dirname "$OUT")"
if command -v ditto >/dev/null 2>&1; then
  ditto "$APP_SRC" "$OUT"
else
  cp -R "$APP_SRC" "$OUT"
fi

RES="$OUT/Contents/Resources"
mkdir -p "$RES/worker/upstream" "$RES/runtime"

echo "==> 复制 Worker 源码与 upstream（排除 .git / 缓存）"
cp "$ROOT"/worker/*.py "$RES/worker/"
rsync -a \
  --exclude '.git' \
  --exclude '__pycache__' \
  --exclude '*.pyc' \
  --exclude '.github' \
  --exclude 'media' \
  --exclude '.DS_Store' \
  --exclude 'logs' \
  --exclude 'cookies' \
  "$ROOT/worker/upstream/social-auto-upload/" \
  "$RES/worker/upstream/social-auto-upload/"
mkdir -p \
  "$RES/worker/upstream/social-auto-upload/logs" \
  "$RES/worker/upstream/social-auto-upload/cookies/douyin_uploader" \
  "$RES/worker/upstream/social-auto-upload/cookies/ks_uploader" \
  "$RES/worker/upstream/social-auto-upload/cookies/tencent_uploader" \
  "$RES/worker/upstream/social-auto-upload/cookies/weibo_uploader"
cp "$ROOT/worker/upstream/UPSTREAM_COMMIT" "$RES/worker/upstream/UPSTREAM_COMMIT"

echo "==> 复制 Python runtime"
PY_SRC="$(find "$ROOT/.toolchain/python" -maxdepth 1 -type d -name 'cpython-3.12.*' | head -1)"
if [ -z "$PY_SRC" ] || [ ! -x "$PY_SRC/bin/python3" ]; then
  echo "未找到项目内 Python runtime（.toolchain/python/cpython-3.12.*）" >&2
  exit 1
fi
rsync -a --exclude '__pycache__' "$PY_SRC/" "$RES/runtime/python/"

echo "==> 复制 site-packages（排除 editable 指向与 pip 缓存）"
SITE_SRC="$ROOT/.venv/lib/python3.12/site-packages"
rsync -a \
  --exclude '__pycache__' \
  --exclude '*.pyc' \
  --exclude '__editable__*' \
  --exclude '*.pth' \
  --exclude 'pip' \
  --exclude 'pip-*' \
  "$SITE_SRC/" "$RES/runtime/site-packages/"

if [ "$WITH_BROWSER" -eq 1 ]; then
  if [ -d "$PLAYWRIGHT_BROWSERS_PATH" ]; then
    echo "==> 复制 patchright Chromium（约 520MB）"
    rsync -a --exclude '.links' "$PLAYWRIGHT_BROWSERS_PATH/" "$RES/browser/"
  else
    echo "警告：未找到 Chromium 目录 $PLAYWRIGHT_BROWSERS_PATH，跳过浏览器打包" >&2
  fi
fi

echo "==> 自包含运行时自检（不依赖项目目录 / 系统 Python）"
BUNDLED_PY="$RES/runtime/python/bin/python3"
BUNDLED_SITE="$RES/runtime/site-packages"
BUNDLED_WORKER="$RES/worker/worker.py"
BUNDLED_UPSTREAM="$RES/worker/upstream/social-auto-upload"
TMP_DATA="$(mktemp -d "${TMPDIR:-/tmp}/vp-selfcheck-XXXXXX")"
trap 'rm -rf "$TMP_DATA"' EXIT

PYTHONPATH="$BUNDLED_SITE" "$BUNDLED_PY" -c 'import sys, cv2, numpy, patchright, loguru, segno; print("BUNDLED_PYTHON_OK", sys.version.split()[0], cv2.__version__)'
PING_FAKE="$(printf '{}' | env -i PATH="/usr/bin:/bin" HOME="$TMP_DATA" \
  PYTHONPATH="$BUNDLED_SITE" \
  VIDEO_PUBLISHER_DATA_DIR="$TMP_DATA/data" \
  VIDEO_PUBLISHER_UPSTREAM_DIR="$BUNDLED_UPSTREAM" \
  VIDEO_PUBLISHER_FAKE=1 \
  PYTHONUTF8=1 \
  "$BUNDLED_PY" "$BUNDLED_WORKER" ping --fake)"
echo "$PING_FAKE" | grep -q '"event": "result"' || { echo "bundled fake ping failed: $PING_FAKE" >&2; exit 1; }
PING_REAL="$(printf '{}' | env -i PATH="/usr/bin:/bin" HOME="$TMP_DATA" \
  PYTHONPATH="$BUNDLED_SITE" \
  VIDEO_PUBLISHER_DATA_DIR="$TMP_DATA/data" \
  VIDEO_PUBLISHER_UPSTREAM_DIR="$BUNDLED_UPSTREAM" \
  PLAYWRIGHT_BROWSERS_PATH="$RES/browser" \
  PYTHONUTF8=1 \
  "$BUNDLED_PY" "$BUNDLED_WORKER" ping)"
echo "$PING_REAL" | grep -q '"patchright": "ok"' || { echo "bundled real ping failed: $PING_REAL" >&2; exit 1; }
# 不经过项目目录，用 worker 目录内的 video_frames.py 做一次 OpenCV 导入检查
PYTHONPATH="$BUNDLED_SITE" "$BUNDLED_PY" "$RES/worker/video_frames.py" --help >/dev/null 2>&1 || true

echo "==> 自包含应用已生成：$OUT"
du -sh "$OUT" "$RES/worker" "$RES/runtime" ${WITH_BROWSER:+"$RES/browser"} 2>/dev/null || true
