#!/usr/bin/env python3
"""MCP stdio 冒烟测试：启动 `video-publisher --mcp`，验证 initialize / tools/list / 工具调用。"""
from __future__ import annotations

import json
import os
import select
import shutil
import subprocess
import sys
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
BIN = Path(
    os.environ.get(
        "VIDEO_PUBLISHER_BIN",
        str(ROOT / ".cache/cargo-target/debug/video-publisher"),
    )
)
DATA_DIR = ROOT / ".cache/mcp-smoke-data"


def send(proc: subprocess.Popen, payload: dict) -> None:
    assert proc.stdin is not None
    proc.stdin.write(json.dumps(payload, ensure_ascii=False) + "\n")
    proc.stdin.flush()


def read_response(proc: subprocess.Popen, wanted_id: int, timeout: float = 30.0) -> dict:
    assert proc.stdout is not None
    deadline = time.time() + timeout
    while time.time() < deadline:
        remaining = max(0.0, deadline - time.time())
        ready, _, _ = select.select([proc.stdout], [], [], remaining)
        if not ready:
            break
        line = proc.stdout.readline()
        if not line:
            break
        line = line.strip()
        if not line:
            continue
        try:
            msg = json.loads(line)
        except json.JSONDecodeError:
            print(f"[non-json stdout] {line[:200]}", file=sys.stderr)
            continue
        if msg.get("id") == wanted_id:
            return msg
    raise TimeoutError(f"no response for id={wanted_id}")


def tool_text(resp: dict) -> str:
    result = resp.get("result") or {}
    content = result.get("content") or []
    return "\n".join(c.get("text", "") for c in content if isinstance(c, dict))


def main() -> int:
    if not BIN.is_file():
        print(f"binary not found: {BIN}", file=sys.stderr)
        return 2
    shutil.rmtree(DATA_DIR, ignore_errors=True)
    DATA_DIR.mkdir(parents=True, exist_ok=True)

    env = os.environ.copy()
    env.update(
        {
            "VIDEO_PUBLISHER_DATA_DIR": str(DATA_DIR),
            "VIDEO_PUBLISHER_FAKE": "1",
            "VIDEO_PUBLISHER_KEY_FILE": "1",
            "VIDEO_PUBLISHER_PROJECT_ROOT": str(ROOT),
            "RUST_LOG": "warn",
        }
    )
    proc = subprocess.Popen(
        [str(BIN), "--mcp"],
        stdin=subprocess.PIPE,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
        env=env,
    )
    try:
        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": {"name": "mcp-smoke", "version": "0.1.0"},
                },
            },
        )
        init = read_response(proc, 1)
        server_info = (init.get("result") or {}).get("serverInfo") or {}
        print("initialize ->", json.dumps(server_info, ensure_ascii=False))
        assert "result" in init, init
        send(proc, {"jsonrpc": "2.0", "method": "notifications/initialized"})

        send(proc, {"jsonrpc": "2.0", "id": 2, "method": "tools/list", "params": {}})
        tools_resp = read_response(proc, 2)
        tools = (tools_resp.get("result") or {}).get("tools") or []
        names = sorted(t["name"] for t in tools)
        print("tools/list ->", len(names), names)
        expected = sorted(
            [
                "account_check",
                "account_list",
                "platform_list",
                "publish_history",
                "task_cancel",
                "task_get",
                "task_list",
                "task_refresh_status",
                "video_publish",
            ]
        )
        assert names == expected, f"unexpected tools: {names}"

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "tools/call",
                "params": {"name": "platform_list", "arguments": {}},
            },
        )
        platforms = json.loads(tool_text(read_response(proc, 3)))
        print("platform_list ->", [p["name"] for p in platforms])
        assert [p["id"] for p in platforms] == ["douyin", "kuaishou", "tencent", "weibo"]
        by_id = {p["id"]: p for p in platforms}
        assert len(by_id["douyin"]["declaration"]["options"]) == 6
        assert len(by_id["kuaishou"]["declaration"]["options"]) == 5
        assert by_id["tencent"]["declaration"]["supportsOriginal"] is True
        assert by_id["tencent"]["declaration"]["supportsShootInfo"] is True
        assert by_id["weibo"]["declaration"]["supportsVideoType"] is True
        assert by_id["weibo"]["coverRequired"] is True
        for p in platforms:
            meta = p["declaration"]
            opts = {o["value"] for o in meta["options"]}
            assert meta["defaultValue"] in opts
            for kind in ("original", "repost", "ai"):
                assert meta["presets"][kind]["contentDeclaration"] in opts, (p["id"], kind)
        print(
            "declarations ->",
            {
                p["id"]: {
                    "label": p["declaration"]["label"],
                    "options": len(p["declaration"]["options"]),
                    "aiPreset": p["declaration"]["presets"]["ai"]["contentDeclaration"],
                }
                for p in platforms
            },
        )

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 4,
                "method": "tools/call",
                "params": {"name": "account_list", "arguments": {}},
            },
        )
        accounts = json.loads(tool_text(read_response(proc, 4)))
        print("account_list ->", accounts)
        assert accounts == []

        # 空 items 应返回可读错误（isError=true）
        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 5,
                "method": "tools/call",
                "params": {
                    "name": "video_publish",
                    "arguments": {"video_path": "/tmp/demo.mp4", "items": []},
                },
            },
        )
        err_resp = read_response(proc, 5)
        err_text = tool_text(err_resp)
        print("video_publish(empty) -> isError=", (err_resp.get("result") or {}).get("isError"), err_text)
        assert (err_resp.get("result") or {}).get("isError") is True
        assert "至少选择一个发布平台" in err_text

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 6,
                "method": "tools/call",
                "params": {"name": "task_list", "arguments": {"limit": 10}},
            },
        )
        tasks = json.loads(tool_text(read_response(proc, 6)))
        print("task_list ->", tasks)
        assert tasks == []

        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 7,
                "method": "tools/call",
                "params": {"name": "publish_history", "arguments": {}},
            },
        )
        history = json.loads(tool_text(read_response(proc, 7)))
        print("publish_history ->", history)
        assert history == []

        # 回查不存在的任务应返回可读错误（MCP 新增 task_refresh_status 工具）
        send(
            proc,
            {
                "jsonrpc": "2.0",
                "id": 8,
                "method": "tools/call",
                "params": {"name": "task_refresh_status", "arguments": {"task_id": "task_missing"}},
            },
        )
        refresh_resp = read_response(proc, 8)
        refresh_text = tool_text(refresh_resp)
        print("task_refresh_status(missing) -> isError=", (refresh_resp.get("result") or {}).get("isError"), refresh_text)
        assert (refresh_resp.get("result") or {}).get("isError") is True
        assert "任务不存在" in refresh_text
        print("MCP_SMOKE_OK")
        return 0
    finally:
        try:
            proc.stdin.close()  # type: ignore[union-attr]
        except Exception:
            pass
        try:
            proc.wait(timeout=5)
        except subprocess.TimeoutExpired:
            proc.kill()
        stderr = proc.stderr.read() if proc.stderr else ""
        if stderr.strip():
            print("--- mcp stderr (tail) ---", file=sys.stderr)
            print(stderr[-2000:], file=sys.stderr)


if __name__ == "__main__":
    raise SystemExit(main())
