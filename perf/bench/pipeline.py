#!/usr/bin/env python3
"""检索主链路测速台：隔离 HOME + mock curl，测 allowlist 与 fanout 端到端墙钟。

用法:
  python3 perf/bench/pipeline.py --runs 10 --out perf/bench/pipeline-now.json
  python3 perf/bench/pipeline.py --runs 10 --label A   # 结果里带 label，便于 A/B 配对

口径与 perf/基线.md 一致：同一 query、4 路 mock 通道（hn,se,gh,anysearch）、
D_REACH_* 与 HOME 全隔离到临时目录，绝不读写 ~/.agent-reach/。
确定性代理计数用 strace -f -e trace=execve 统计。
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
FANOUT = ROOT / "scripts" / "fanout.sh"
QUERY = "react performance optimization"
ZH = "react 性能优化"
EN = "react performance optimization"
ON = "hn,se,gh,anysearch"

MOCK_PAYLOAD = {
    "hn.json": {"hits": [
        {"title": "React performance optimization guide", "url": "https://example.com/hn/1",
         "points": 120, "num_comments": 33},
        {"title": "Profiling React apps", "url": "https://example.com/hn/2",
         "points": 88, "num_comments": 12},
    ]},
    "se.json": {"items": [
        {"title": "Why is my React component slow?", "link": "https://example.com/se/1",
         "score": 42, "answer_count": 3, "is_answered": True},
    ]},
    "gh.json": {"items": [
        {"full_name": "acme/react-profiler", "stargazers_count": 1200,
         "html_url": "https://github.com/acme/react-profiler", "description": "profiler"},
    ]},
    "anysearch.json": {"code": 0, "data": {"results": [
        {"title": "React perf checklist", "url": "https://example.com/as/1",
         "content": "# React perf checklist >> A long enough body text about memoization and rendering."},
    ]}},
}

MOCK_CURL = r"""#!/usr/bin/env bash
# mock curl：按 -o 的目标文件名吐出固定 JSON，-w '%{http_code}' 时回 200
out=""
prev=""
for a in "$@"; do
  if [ "$prev" = "-o" ]; then out="$a"; fi
  prev="$a"
done
want_w=0
case "$*" in *http_code*) want_w=1 ;; esac
if [ -n "$out" ]; then
  case "$(basename "$out")" in
    hn.json) printf '%s' '{"hits":[{"title":"React performance optimization guide","url":"https://example.com/hn/1","points":120,"num_comments":33},{"title":"Profiling React apps","url":"https://example.com/hn/2","points":88,"num_comments":12}]}' > "$out" ;;
    se.json) printf '%s' '{"items":[{"title":"Why is my React component slow?","link":"https://example.com/se/1","score":42,"answer_count":3,"is_answered":true}]}' > "$out" ;;
    gh.json) printf '%s' '{"items":[{"full_name":"acme/react-profiler","stargazers_count":1200,"html_url":"https://github.com/acme/react-profiler","description":"profiler"}]}' > "$out" ;;
    anysearch.json) printf '%s' '{"code":0,"data":{"results":[{"title":"React perf checklist","url":"https://example.com/as/1","content":"# React perf checklist >> A long enough body text about memoization and rendering."}]}}' > "$out" ;;
    *) : > "$out" ;;
  esac
fi
[ "$want_w" = "1" ] && printf '200'
exit 0
"""


def pct(values, p):
    v = sorted(x for x in values if x is not None)
    if not v:
        return None
    if len(v) == 1:
        return round(v[0], 1)
    return round(statistics.quantiles(v, n=100, method="inclusive")[p - 1], 1)


def summarize(values):
    return {
        "p50": pct(values, 50), "p75": pct(values, 75), "p95": pct(values, 95),
        "min": round(min(values), 1), "max": round(max(values), 1),
    }


def make_env(tmp: Path):
    home = tmp / "home"
    home.mkdir(parents=True, exist_ok=True)
    bin_dir = tmp / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    curl = bin_dir / "curl"
    curl.write_text(MOCK_CURL, encoding="utf-8")
    curl.chmod(0o755)
    env = dict(os.environ)
    env.update({
        "HOME": str(home),
        "PATH": f"{bin_dir}:{env.get('PATH', '')}",
        "D_REACH_DEFAULTS_FILE": str(tmp / "fanout-defaults.json"),
        "D_REACH_HEALTH": str(tmp / "channels.json"),
        "D_REACH_QUOTA_FILE": str(tmp / "quota.json"),
        "D_REACH_HISTORY": str(tmp / "history.jsonl"),
        "D_REACH_SOCIAL_LAST": str(tmp / "social-last.json"),
        "D_REACH_STORE_DIR": str(tmp / "fetch-store"),
        "D_REACH_CACHE_DIR": str(tmp / "search-cache"),
        "D_REACH_SKIP_PROBE": "1",
    })
    return env


def run_cmd(cmd, env, strace_out=None):
    t0 = time.perf_counter()
    if strace_out:
        cmd = ["strace", "-f", "-qq", "-s", "512", "-e", "trace=execve", "-o", strace_out] + cmd
    proc = subprocess.run(cmd, env=env, capture_output=True, text=True, timeout=180)
    return round((time.perf_counter() - t0) * 1000, 2), proc


def count_execve(path):
    ok = total = py = rc = curl = 0
    for line in Path(path).read_text(errors="replace").splitlines():
        if "execve(" not in line:
            continue
        total += 1
        if "= 0" in line or "= 0x" in line:
            ok += 1
    # strace 输出只记失败行有 = -1；成功行无 = -1
    ok = total - sum(1 for l in Path(path).read_text(errors="replace").splitlines()
                     if "execve(" in l and "= -1" in l)
    for line in Path(path).read_text(errors="replace").splitlines():
        if "execve(" not in line or "= -1" in line:
            continue
        body = line.split("execve(", 1)[1]
        if 'python3' in body:
            py += 1
        if "route_config.py" in body:
            rc += 1
        if '"/usr/bin/curl"' in body or '/bin/curl"' in body or "bin/curl" in body:
            curl += 1
    return {"execve_total": ok, "python3_execve": py,
            "route_config_execve": rc, "curl_execve": curl}


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--runs", type=int, default=10)
    ap.add_argument("--out", required=True)
    ap.add_argument("--label", default="")
    ap.add_argument("--fanout", default=str(FANOUT),
                    help="被测 fanout.sh 路径（A/B 时指向脚本副本，默认仓库内 scripts/fanout.sh）")
    args = ap.parse_args()
    fanout_path = str(Path(args.fanout).resolve())

    tmp = Path(tempfile.mkdtemp(prefix="dreach-bench-"))
    try:
        env = make_env(tmp)
        runs, allow, fano = [], [], []
        for i in range(args.runs):
            a_ms, p1 = run_cmd(["bash", fanout_path, "--list", "--json"], env)
            time.sleep(0.05)
            f_ms, p2 = run_cmd(["bash", fanout_path, QUERY, "--on", ON,
                                "--zh", ZH, "--en", EN], env)
            if p1.returncode != 0 or p2.returncode != 0:
                print(f"run {i+1} 失败: allow={p1.returncode} {p1.stderr[:200]} "
                      f"fanout={p2.returncode} {p2.stderr[:300]}", file=sys.stderr)
                sys.exit(2)
            allow.append(a_ms)
            fano.append(a_ms + f_ms)
            runs.append({"run": i + 1, "allowlist_ms": a_ms, "fanout_ms": f_ms,
                         "total_ms": round(a_ms + f_ms, 2)})

        counts = {}
        for name, cmd in (("allowlist", ["bash", fanout_path, "--list", "--json"]),
                          ("fanout", ["bash", fanout_path, QUERY, "--on", ON,
                                      "--zh", ZH, "--en", EN])):
            so = tmp / f"strace-{name}.txt"
            _ms, proc = run_cmd(cmd, env, strace_out=str(so))
            c = count_execve(so)
            c["rc"] = proc.returncode
            counts[name] = c
        counts["combined_execve"] = counts["allowlist"]["execve_total"] + counts["fanout"]["execve_total"]
        counts["combined_python3_execve"] = counts["allowlist"]["python3_execve"] + counts["fanout"]["python3_execve"]
        counts["combined_route_config_execve"] = (counts["allowlist"]["route_config_execve"]
                                                  + counts["fanout"]["route_config_execve"])

        result = {
            "started": time.strftime("%Y-%m-%d %H:%M:%S"),
            "label": args.label,
            "runs_count": args.runs,
            "query": QUERY,
            "channels": ON,
            "summary": {
                "allowlist_ms": summarize([r["allowlist_ms"] for r in runs]),
                "fanout_ms": summarize([r["fanout_ms"] for r in runs]),
                "total_ms": summarize([r["total_ms"] for r in runs]),
            },
            "deterministic_counts": counts,
            "runs": runs,
        }
        Path(args.out).parent.mkdir(parents=True, exist_ok=True)
        Path(args.out).write_text(json.dumps(result, ensure_ascii=False, indent=1) + "\n",
                                  encoding="utf-8")
        s = result["summary"]
        print(f"label={args.label or '-'} n={args.runs}")
        for k in ("allowlist_ms", "fanout_ms", "total_ms"):
            print(f"  {k:12s} p50={s[k]['p50']:8.2f} p75={s[k]['p75']:8.2f} p95={s[k]['p95']:8.2f}")
        print(f"  execve={counts['combined_execve']} python3={counts['combined_python3_execve']} "
              f"route_config={counts['combined_route_config_execve']}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
