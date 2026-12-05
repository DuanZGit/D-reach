#!/usr/bin/env python3
"""棘轮校验：把一次测量结果和 perf/bench/ceilings.json 比，只许降不许升。

用法:
  python3 perf/bench/ratchet.py --gateway perf/bench/gateway-ready-ab-inline.json
  python3 perf/bench/ratchet.py --http perf/bench/gateway-ab-opt-r2.json \
                                --pipeline perf/bench/pipeline-ab-opt-r3.json

- `--gateway`  接 huashu-flash `bench.py` 的输出（浏览器口径，ready/requests/bytes_total）
- `--http`     接 `perf/bench/gateway.py` 的输出（HTTP 层，/api/state 墙钟）
- `--pipeline` 接 `perf/bench/pipeline.py` 的输出（检索主链路墙钟 + 确定性计数）

任一指标超过上限 → 退出码 1 并打印哪条超了。
"""
import argparse
import json
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
CEILINGS = Path(__file__).resolve().parent / "ceilings.json"


def pick_gateway(doc):
    """bench.py 输出：paired 时取 B（优化后）那侧，否则取 A/summary。"""
    if "results" in doc:
        side = "B" if doc.get("paired") and "B" in doc["results"] else "A"
        return doc["results"][side]["summary"]
    return doc.get("summary", {})


def collect(gateway=None, http=None, pipeline=None):
    got = {}
    if gateway:
        s = pick_gateway(json.loads(Path(gateway).read_text(encoding="utf-8")))
        for metric, key in (
            ("ready", "gateway_home::ready_p75"),
            ("requests", "gateway_home::requests_p75"),
            ("bytes_total", "gateway_home::bytes_total_p75"),
        ):
            if metric in s and s[metric].get("p75") is not None:
                got[key] = s[metric]["p75"]
    if http:
        s = json.loads(Path(http).read_text(encoding="utf-8"))["summary"]
        if s.get("state_ms", {}).get("p75") is not None:
            got["gateway_api_state::state_p75"] = s["state_ms"]["p75"]
    if pipeline:
        doc = json.loads(Path(pipeline).read_text(encoding="utf-8"))
        s = doc["summary"]
        if s.get("total_ms", {}).get("p75") is not None:
            got["pipeline::total_p75"] = s["total_ms"]["p75"]
        counts = doc.get("deterministic_counts", {}).get("fanout", {})
        if counts.get("python3_execve") is not None:
            got["pipeline::python3_execve"] = counts["python3_execve"]
        if counts.get("route_config_execve") is not None:
            got["pipeline::route_config_execve"] = counts["route_config_execve"]
    return got


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--gateway", help="bench.py 输出 JSON")
    ap.add_argument("--http", help="perf/bench/gateway.py 输出 JSON")
    ap.add_argument("--pipeline", help="perf/bench/pipeline.py 输出 JSON")
    ap.add_argument("--ceilings", default=str(CEILINGS))
    args = ap.parse_args()
    if not any((args.gateway, args.http, args.pipeline)):
        ap.error("至少给一个 --gateway / --http / --pipeline")

    ceilings = json.loads(Path(args.ceilings).read_text(encoding="utf-8"))
    got = collect(args.gateway, args.http, args.pipeline)
    if not got:
        print("没有可比对的指标（输入文件里缺字段）", file=sys.stderr)
        return 2

    bad = []
    for key in sorted(got):
        limit = ceilings.get(key)
        val = got[key]
        if limit is None:
            print(f"  --   {key} = {val}（未设上限）")
            continue
        if val > limit:
            bad.append((key, val, limit))
            print(f"  NG   {key} = {val} > 上限 {limit}")
        else:
            print(f"  PASS {key} = {val} <= 上限 {limit}")

    if bad:
        print(f"\n棘轮破了 {len(bad)} 条：只许降不许升。", file=sys.stderr)
        return 1
    print("\n棘轮全绿。")
    return 0


if __name__ == "__main__":
    sys.exit(main())
