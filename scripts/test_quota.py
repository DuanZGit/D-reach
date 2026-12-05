#!/usr/bin/env python3
"""quota.py 的最小自检 —— 逻辑坏了会红，不测实现细节。

跑：python3 scripts/test_quota.py
"""
import concurrent.futures
import json
import os
import subprocess
import sys
import tempfile
from datetime import datetime, timedelta, timezone
from pathlib import Path

SCRIPTS_DIR = Path(__file__).resolve().parent
QUOTA = SCRIPTS_DIR / "quota.py"


def run(env, *args):
    r = subprocess.run([sys.executable, str(QUOTA), *args],
                       capture_output=True, text=True, env=env)
    return r.returncode, r.stdout


def main():
    now = datetime.now(timezone.utc)
    cur_month = now.strftime("%Y-%m")
    cur_day = now.strftime("%Y-%m-%d")
    same_month_other_day = f"{cur_month}-{'02' if now.day == 1 else '01'}"
    prev_month_dt = now.replace(day=1) - timedelta(days=1)
    prev_month = prev_month_dt.strftime("%Y-%m")
    prev_month_day = f"{prev_month}-15"

    with tempfile.TemporaryDirectory() as d:
        f = Path(d) / "quota.json"
        env = {**os.environ, "D_REACH_QUOTA_FILE": str(f)}
        monthly = lambda: json.loads(f.read_text())["firecrawl"]["monthly"]

        # 1) check 只看不记 —— 两段式记账的前提
        rc, _ = run(env, "check", "firecrawl")
        assert rc == 0, f"check 应返回 0，实际 {rc}"
        assert not f.exists() or monthly() == 0, "check 不该记账"

        # 2) use 才记账
        assert run(env, "use", "firecrawl")[0] == 0
        assert monthly() == 1, f"use 后应记 1，实际 {monthly()}"

        # 3) 过裕度线（70%）返回 2，但仍然记账
        f.write_text(json.dumps({"firecrawl": {"month": cur_month, "day": cur_day,
                                               "monthly": 750, "daily": 0}}))
        rc, _ = run(env, "use", "firecrawl")
        assert rc == 2, f"750/1000 应返回 2（过裕度线），实际 {rc}"
        assert monthly() == 751, "过裕度线仍要记账"

        # 4) 越免费线返回 1，且不记账
        f.write_text(json.dumps({"firecrawl": {"month": cur_month, "day": cur_day,
                                               "monthly": 1000, "daily": 0}}))
        rc, _ = run(env, "use", "firecrawl")
        assert rc == 1, f"1000/1000 应返回 1（越线），实际 {rc}"
        assert monthly() == 1000, "越线不该记账"

        # 5) 跨日归零但保留月计数
        f.write_text(json.dumps({"firecrawl": {"month": cur_month, "day": same_month_other_day,
                                               "monthly": 50, "daily": 40}}))
        rc, _ = run(env, "use", "firecrawl")
        assert rc == 0, f"跨日 use 应返回 0，实际 {rc}"
        b = json.loads(f.read_text())["firecrawl"]
        assert b["daily"] == 1 and b["monthly"] == 51, f"跨日归零错了：{b}"

        # 6) 跨月归零（月和日都归零，并清理同文件里的过时月桶）
        f.write_text(json.dumps({
            "firecrawl": {"month": prev_month, "day": prev_month_day, "monthly": 888, "daily": 99},
            "brightdata": {"month": prev_month, "day": prev_month_day, "monthly": 55, "daily": 5},
        }))
        rc, _ = run(env, "use", "firecrawl")
        assert rc == 0, f"跨月 use 应返回 0，实际 {rc}"
        data = json.loads(f.read_text())
        assert data["firecrawl"]["monthly"] == 1 and data["firecrawl"]["daily"] == 1, (
            f"跨月归零错了：{data['firecrawl']}"
        )
        assert data["brightdata"]["monthly"] == 0 and data["brightdata"]["daily"] == 0, (
            f"写回时应顺带归零旧服务月桶：{data['brightdata']}"
        )

        # 7) 并发互斥：20 个 quota.py use 与 10 个 quota_probe.py 保存交错运行，不丢计数、不损坏 JSON
        f.unlink(missing_ok=True)
        probe_script = "\n".join([
            "import os, sys",
            f"sys.path.insert(0, {str(SCRIPTS_DIR)!r})",
            "import quota_probe",
            "idx = sys.argv[1]",
            "with quota_probe._locked():",
            "    d = quota_probe.load()",
            "    d['_official'] = {'firecrawl': {'state': 'ok', 'remaining': 900, 'total': 1000, 'seq': idx}}",
            "    quota_probe.save(d)",
        ])

        def worker(i):
            if i < 20:
                r = subprocess.run([sys.executable, str(QUOTA), "use", "firecrawl"],
                                   capture_output=True, text=True, env=env)
                assert r.returncode == 0, f"并发 use 失败: {r.returncode} {r.stdout} {r.stderr}"
            else:
                r = subprocess.run([sys.executable, "-c", probe_script, str(i)],
                                   capture_output=True, text=True, env=env)
                assert r.returncode == 0, f"并发 probe 保存失败: {r.returncode} {r.stderr}"

        with concurrent.futures.ThreadPoolExecutor(max_workers=16) as ex:
            list(ex.map(worker, range(30)))

        final_data = json.loads(f.read_text())
        assert final_data["firecrawl"]["monthly"] == 20, (
            f"并发计数丢失：{final_data['firecrawl']}"
        )
        assert final_data["_official"]["firecrawl"]["state"] == "ok", (
            f"_official 丢失：{final_data}"
        )

    print("quota.py 自检通过（check 不记 / use 记 / 裕度 2 / 越线 1 / 跨日归零 / 跨月归零 / 并发锁）")


if __name__ == "__main__":
    main()
