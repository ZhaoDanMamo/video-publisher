#!/usr/bin/env bash
# 运行自动化测试：Rust 单测 + Core 演练端到端 + MCP stdio 冒烟。
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"
source scripts/env.sh

echo "==> 静态门禁：cargo clippy + ruff"
cargo clippy -p video-publisher --lib --bins -- -D warnings
"$ROOT/.venv/bin/ruff" check worker scripts

echo "==> cargo test (Rust 单元测试 + Core 演练端到端)"
if [ "${1:-}" = "--with-e2e" ]; then
  cargo test -p video-publisher --lib -- --include-ignored
else
  cargo test -p video-publisher --lib
fi

echo "==> Worker 侧冒烟（短信验证钩子 + 持久化浏览器档案）"
"$ROOT/.venv/bin/python" -m py_compile worker/worker.py worker/declaration_patches.py worker/browser_profiles.py worker/douyin_sms.py worker/video_frames.py worker/progress.py worker/publish_status.py worker/works.py
"$ROOT/.venv/bin/python" scripts/worker_smoke.py

echo "==> 构建 host 二进制（供 MCP 冒烟使用）"
cargo build -p video-publisher

echo "==> MCP stdio 冒烟"
"$ROOT/.venv/bin/python" scripts/mcp_smoke.py

echo "==> 全部测试通过"
