#!/usr/bin/env python3
"""网关测速台（HTTP 层，无浏览器）：隔离 HOME/数据目录起 gateway.py，量 /api/state 与 / 的响应时间。

用法:
  python3 perf/bench/gateway.py --runs 20 --out perf/bench/gateway-now.json
  python3 perf/bench/gateway.py --runs 20 --labeled A --out /tmp/gw-A.json

口径：同一进程内顺序请求，每轮 /api/state 与 / 各一次；HOME 与全部 D_REACH_*
指向临时目录，绝不读写 ~/.agent-reach/。--cold 让每轮重启网关（覆盖进程启动成本），
默认复用同一进程（看的是稳态首屏/刷新延迟）。
"""
import argparse
import json
import os
import shutil
import socket
import statistics
import subprocess
import sys
import tempfile
import time
import urllib.request
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
GATEWAY = ROOT / "scripts" / "gateway.py"


def free_port():
    s = socket.socket()
    s.bind(("127.0.0.1", 0))
    port = s.getsockname()[1]
    s.close()
    return port


def make_env(tmp: Path):
    home = tmp / "home"
    home.mkdir(parents=True, exist_ok=True)
    env = dict(os.environ)
    env.update({
        "HOME": str(home),
        "D_REACH_DEFAULTS_FILE": str(tmp / "fanout-defaults.json"),
        "D_REACH_HEALTH": str(tmp / "channels.json"),
        "D_REACH_QUOTA_FILE": str(tmp / "quota.json"),
        "D_REACH_HISTORY": str(tmp / "history.jsonl"),
        "D_REACH_STORE_DIR": str(tmp / "fetch-store"),
    })
    return env


def wait_ready(port, deadline=15.0):
    end = time.time() + deadline
    while time.time() < end:
        try:
            with socket.create_connection(("127.0.0.1", port), timeout=0.3):
                return True
        except OSError:
            time.sleep(0.05)
    return False


def get(port, path):
    t0 = time.perf_counter()
    with urllib.request.urlopen(f"http://127.0.0.1:{port}{path}", timeout=30) as resp:
        body = resp.read()
    return round((time.perf_counter() - t0) * 1000, 2), len(body)


def pct(values, p):
    v = sorted(values)
    if not v:
        return None
    if len(v) == 1:
        return round(v[0], 1)
    return round(statistics.quantiles(v, n=100, method="inclusive")[p - 1], 1)


def summarize(values):
    return {"p50": pct(values, 50), "p75": pct(values, 75), "p95": pct(values, 95),
            "min": round(min(values), 1), "max": round(max(values), 1)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=20)
    ap.add_argument("--out", required=True)
    ap.add_argument("--label", default="")
    ap.add_argument("--cold", action="store_true", help="每轮重启网关进程（含启动成本）")
    ap.add_argument("--gateway", default=str(GATEWAY),
                    help="被测 gateway.py 路径（A/B 时指向副本，默认仓库内 scripts/gateway.py）")
    args = ap.parse_args()

    tmp = Path(tempfile.mkdtemp(prefix="dreach-gw-"))
    env = make_env(tmp)
    runs = []
    proc = None
    port = None

    def start():
        nonlocal proc, port
        port = free_port()
        proc = subprocess.Popen([sys.executable, str(Path(args.gateway).resolve()), "--port", str(port)],
                                env=env, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
        if not wait_ready(port):
            err = b""
            if proc.poll() is not None and proc.stderr:
                err = proc.stderr.read()[:400]
            raise SystemExit(f"gateway 没起来: {err.decode(errors='replace')}")

    def stop():
        nonlocal proc
        if proc and proc.poll() is None:
            proc.terminate()
            try:
                proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                proc.kill()
                proc.wait(timeout=5)
        proc = None

    try:
        if not args.cold:
            start()
            get(port, "/api/state")          # 预热：首请求会付一次路由清单成本
        for i in range(args.runs):
            if args.cold:
                start()
            t0 = time.perf_counter()
            state_ms, state_bytes = get(port, "/api/state")
            index_ms, index_bytes = get(port, "/")
            total_ms = round((time.perf_counter() - t0) * 1000, 2)
            runs.append({"run": i + 1, "state_ms": state_ms, "state_bytes": state_bytes,
                         "index_ms": index_ms, "index_bytes": index_bytes,
                         "total_ms": total_ms})
            if args.cold:
                stop()
            time.sleep(0.02)
        summary = {
            "state_ms": summarize([r["state_ms"] for r in runs]),
            "index_ms": summarize([r["index_ms"] for r in runs]),
            "total_ms": summarize([r["total_ms"] for r in runs]),
            "state_bytes_p75": pct([r["state_bytes"] for r in runs], 75),
        }
        result = {"started": time.strftime("%Y-%m-%d %H:%M:%S"), "label": args.label,
                  "runs_count": args.runs, "cold_start": args.cold,
                  "summary": summary, "runs": runs}
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(result, ensure_ascii=False, indent=1), encoding="utf-8")
        print(f"label={args.label or '-'} n={args.runs} cold={args.cold}")
        for key in ("state_ms", "index_ms", "total_ms"):
            s = summary[key]
            print(f"  {key:9s} p50={s['p50']:8.1f} p75={s['p75']:8.1f} p95={s['p95']:8.1f}")
        print(f"  state_bytes_p75={summary['state_bytes_p75']}")
    finally:
        stop()
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
