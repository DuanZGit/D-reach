#!/usr/bin/env python3
"""极简 MCP streamable-HTTP 客户端：一次调用完成 initialize → tools/call。

只做 d-reach 需要的那一种用法：无认证、单次请求-响应、结果要 JSON。
不实现 SSE 长连接、不实现 notifications 队列、不实现 resumability ——
Parallel 的免费档三个工具都是「问一次答一次」，用不上那些。

用法:
  mcp_call.py <endpoint> <tool> '<json-args>'
  mcp_call.py https://mcp.parallel.ai/mcp web_search '{"objective":"...","search_queries":["..."]}'

成功: 把 tool 返回的第一个 content[].text 原样打到 stdout（通常是 JSON 字符串）
失败: 打一行 `MCP_ERROR: ...` 到 stdout 并退出码 1（调用方按文本判失败，不必解析 stderr）
"""
import json
import os
import sys
import threading
import time
import urllib.error
import urllib.request

PROTO = "2024-11-05"
TIMEOUT = 40


def _budget_secs() -> float:
    raw = os.environ.get("D_REACH_MCP_BUDGET", "").strip()
    if not raw:
        return 45.0
    try:
        val = float(raw)
        return val if val > 0 else 45.0
    except ValueError:
        return 45.0


def _post(
    endpoint: str, body: dict, session: str | None, timeout: float = TIMEOUT
) -> tuple[str, str | None]:
    data = json.dumps(body).encode()
    req = urllib.request.Request(endpoint, data=data, method="POST")
    req.add_header("Content-Type", "application/json")
    # 不声明 text/event-stream 时部分服务端只回 JSON，声明后回 SSE —— 两种都吃
    req.add_header("Accept", "application/json, text/event-stream")
    # 有些 MCP 网关（You.com）会 403 掉 Python-urllib 的默认 UA
    req.add_header("User-Agent", "d-reach/1.0")
    # 需要鉴权的 MCP 网关（如 TinyFish）走环境变量传 Bearer，别把 key 写进命令行
    _auth = os.environ.get("MCP_AUTH", "")
    if _auth:
        req.add_header("Authorization", _auth)
    req.add_header("MCP-Protocol-Version", PROTO)
    if session:
        req.add_header("Mcp-Session-Id", session)
    with urllib.request.urlopen(req, timeout=max(0.05, min(TIMEOUT, timeout))) as resp:
        raw = resp.read().decode("utf-8", "replace")
        sid = resp.headers.get("Mcp-Session-Id") or session
    return raw, sid


def _parse(raw: str) -> dict | None:
    """SSE 里取最后一条 data: 的 JSON；纯 JSON 响应直接解析。"""
    text = raw.strip()
    if text.startswith("{"):
        try:
            return json.loads(text)
        except json.JSONDecodeError:
            return None
    payloads = []
    for line in text.splitlines():
        if line.startswith("data:"):
            chunk = line[5:].strip()
            if chunk:
                payloads.append(chunk)
    for chunk in reversed(payloads):
        try:
            return json.loads(chunk)
        except json.JSONDecodeError:
            continue
    return None


def _notify(endpoint: str, session: str | None, timeout: float) -> None:
    """单向通知（notifications/initialized）：失败无所谓，只为满足 MCP 规范里的初始化完成标记。"""
    try:
        _post(
            endpoint,
            {"jsonrpc": "2.0", "method": "notifications/initialized"},
            session,
            timeout=timeout,
        )
    except (urllib.error.URLError, TimeoutError, OSError):
        pass


def _tool_call(
    endpoint: str, tool: str, args: dict, session: str | None, timeout: float
) -> tuple[bool, str]:
    """发一次 tools/call，返回 (是否成功, 正文或错误说明)。"""
    try:
        raw, _ = _post(
            endpoint,
            {
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {"name": tool, "arguments": args},
            },
            session,
            timeout=timeout,
        )
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        return False, f"tools/call 失败（{e}）"
    msg = _parse(raw) or {}
    if "error" in msg:
        err = msg["error"]
        return False, str(err.get("message", err) if isinstance(err, dict) else err)
    for block in (msg.get("result") or {}).get("content") or []:
        if block.get("type") == "text" and block.get("text"):
            return True, block["text"]
    return False, f"返回里没有 text 块（{raw[:160]}）"


def main() -> int:
    if len(sys.argv) < 4:
        print("MCP_ERROR: 用法 mcp_call.py <endpoint> <tool> '<json-args>'")
        return 1
    endpoint, tool, args_raw = sys.argv[1], sys.argv[2], sys.argv[3]
    try:
        args = json.loads(args_raw)
    except json.JSONDecodeError as e:
        print(f"MCP_ERROR: 参数不是合法 JSON（{e}）")
        return 1

    budget = _budget_secs()
    deadline = time.monotonic() + budget

    # 快路：部分 MCP 网关（Parallel 实测）不校验 initialize 状态，直接 tools/call 就回结果。
    # 跳过「initialize + notifications/initialized」两次握手 RTT（本机实测 2.3s → 0.9s）。
    # 失败再走完整握手，代价只是一次失败的请求（超时上限压到预算的 2/5，不让它吃掉重试预算）。
    rem = deadline - time.monotonic()
    if rem <= 0:
        print(f"MCP_ERROR: 总超时（{budget:g}s）")
        return 1
    ok, payload = _tool_call(endpoint, tool, args, None, min(6.0, rem * 0.4))
    if ok:
        print(payload)
        return 0

    rem = deadline - time.monotonic()
    if rem <= 0:
        print(f"MCP_ERROR: 总超时（{budget:g}s）")
        return 1
    try:
        raw, sid = _post(
            endpoint,
            {
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": PROTO,
                    "capabilities": {},
                    "clientInfo": {"name": "d-reach", "version": "1.0"},
                },
            },
            None,
            timeout=min(TIMEOUT, rem),
        )
    except (urllib.error.URLError, TimeoutError, OSError) as e:
        print(f"MCP_ERROR: initialize 失败（{e}）")
        return 1
    if not (_parse(raw) or {}).get("result"):
        print(f"MCP_ERROR: initialize 无 result（{raw[:160]}）")
        return 1

    # notifications/initialized 是单向通知，服务端可能回 202 空体，失败也无所谓。
    # 它要一个完整 RTT（本机 ~0.5s），而且 tools/call 并不依赖它被确认（Parallel 甚至完全不需要它）
    # → 丢到后台线程发，不等回包，把这一跳从关键路径上摘掉。
    rem = deadline - time.monotonic()
    if rem <= 0:
        print(f"MCP_ERROR: 总超时（{budget:g}s）")
        return 1
    threading.Thread(
        target=lambda: _notify(endpoint, sid, min(TIMEOUT, rem)), daemon=True
    ).start()

    rem = deadline - time.monotonic()
    if rem <= 0:
        print(f"MCP_ERROR: 总超时（{budget:g}s）")
        return 1
    ok, payload = _tool_call(endpoint, tool, args, sid, min(TIMEOUT, rem))
    if not ok:
        print(f"MCP_ERROR: {payload}")
        return 1
    print(payload)
    return 0


if __name__ == "__main__":
    sys.exit(main())
