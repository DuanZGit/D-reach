#!/usr/bin/env python3
"""quota 记账路径 A/B 测速：带 key 通道（exa）走 quota check/use 的端到端墙钟。

A = scripts/quota-rs 不存在（回退 python3 scripts/quota.py）
B = scripts/quota-rs 存在（原生二进制）
每轮 A/B 各用独立 HOME 与 quota 文件，交替运行；隔离目录，不碰 ~/.agent-reach/。

用法：python3 perf/bench/quota.py --runs 10 --out perf/bench/quota-now.json
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
SCRIPTS = ROOT / "scripts"
QUERY = "react performance optimization"
ZH = "react 性能优化"
EN = "react performance optimization"

MOCK_CURL = r"""#!/usr/bin/env bash
out=""; prev=""
for a in "$@"; do if [ "$prev" = "-o" ]; then out="$a"; fi; prev="$a"; done
want_w=0; case "$*" in *http_code*) want_w=1 ;; esac
if [ -n "$out" ]; then
  case "$(basename "$out")" in
    exa.json) printf '%s' '{"results":[{"title":"React performance guide","url":"https://example.com/exa/1","snippet":"memoization and rendering"}]}' > "$out" ;;
    *) : > "$out" ;;
  esac
fi
[ "$want_w" = "1" ] && printf '200'
exit 0
"""


def make_tree(tmp: Path, name: str, with_rs: bool) -> Path:
    scripts = tmp / name
    shutil.copytree(SCRIPTS, scripts, ignore=shutil.ignore_patterns("__pycache__"))
    if not with_rs:
        (scripts / "quota-rs").unlink(missing_ok=True)
    return scripts


def make_env(tmp: Path, home: Path, bin_dir: Path, qfile: Path) -> dict:
    env = dict(os.environ)
    env.update({
        "HOME": str(home),
        "PATH": f"{bin_dir}:{env.get('PATH', '')}",
        "D_REACH_DEFAULTS_FILE": str(tmp / "fanout-defaults.json"),
        "D_REACH_HEALTH": str(tmp / "channels.json"),
        "D_REACH_QUOTA_FILE": str(qfile),
        "D_REACH_HISTORY": str(tmp / "history.jsonl"),
        "D_REACH_SOCIAL_LAST": str(tmp / "social-last.json"),
        "D_REACH_SKIP_PROBE": "1",
        "EXA_API_KEY": "dummy",
    })
    return env


def run_once(scripts: Path, env: dict) -> tuple[float, subprocess.CompletedProcess]:
    t0 = time.perf_counter()
    p = subprocess.run(
        ["bash", str(scripts / "fanout.sh"), QUERY, "--on", "exa",
         "--zh", ZH, "--en", EN],
        env=env, capture_output=True, text=True, timeout=180,
    )
    return round((time.perf_counter() - t0) * 1000, 2), p


def pct(values, p):
    v = sorted(values)
    if len(v) == 1:
        return round(v[0], 1)
    return round(statistics.quantiles(v, n=100, method="inclusive")[p - 1], 1)


def summarize(values):
    return {"p50": pct(values, 50), "p75": pct(values, 75), "p95": pct(values, 95),
            "min": round(min(values), 1), "max": round(max(values), 1)}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=10)
    ap.add_argument("--out", required=True)
    args = ap.parse_args()

    tmp = Path(tempfile.mkdtemp(prefix="dreach-quota-bench-"))
    try:
        bin_dir = tmp / "bin"
        bin_dir.mkdir()
        curl = bin_dir / "curl"
        curl.write_text(MOCK_CURL)
        curl.chmod(0o755)

        trees = {"A": make_tree(tmp, "scripts-A", with_rs=False),
                 "B": make_tree(tmp, "scripts-B", with_rs=True)}
        homes = {k: tmp / f"home-{k}" for k in trees}
        qfiles = {k: tmp / f"quota-{k}.json" for k in trees}
        for h in homes.values():
            h.mkdir()

        samples = {"A": [], "B": []}
        for i in range(args.runs):
            for label in ("A", "B"):
                env = make_env(tmp, homes[label], bin_dir, qfiles[label])
                ms, p = run_once(trees[label], env)
                if p.returncode != 0:
                    print(f"{label} run {i+1} 失败: {p.returncode} {p.stderr[:300]}",
                          file=sys.stderr)
                    sys.exit(2)
                samples[label].append(ms)

        qa = json.loads(qfiles["A"].read_text())
        qb = json.loads(qfiles["B"].read_text())
        result = {
            "started": time.strftime("%Y-%m-%d %H:%M:%S"),
            "runs_count": args.runs,
            "channels": "exa",
            "summary": {k: summarize(v) for k, v in samples.items()},
            "quota_state_equal": qa == qb,
            "quota_A": qa,
            "quota_B": qb,
            "samples": samples,
        }
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(result, ensure_ascii=False, indent=1) + "\n")
        s = result["summary"]
        print(f"n={args.runs}  A(python) p50={s['A']['p50']} p75={s['A']['p75']}  "
              f"B(rust) p50={s['B']['p50']} p75={s['B']['p75']}  "
              f"p75 降幅={round((1 - s['B']['p75'] / s['A']['p75']) * 100, 1)}%  "
              f"quota_state_equal={qa == qb}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
