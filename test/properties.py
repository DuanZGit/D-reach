#!/usr/bin/env python3
"""d-reach 不变量属性测试：把历史上修过的 bug 固化成对「真实实现」的性质断言。

跑法：python3 test/properties.py    （离线，不依赖网络；需要 python3 + bash）
"""

import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SCRIPTS = ROOT / "scripts"
FANOUT = SCRIPTS / "fanout.sh"

FAILS = []


def check(name, cond, detail=""):
    if cond:
        print(f"  ✓ {name}")
    else:
        FAILS.append(name)
        print(f"  ✗ {name}{' — ' + detail if detail else ''}")


def load_module(name, path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    mod = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(mod)
    return mod


def fanout_env(tmp, **extra):
    env = dict(os.environ)
    env.update(
        HOME=str(tmp),
        D_REACH_HEALTH=str(tmp / "health.json"),
        D_REACH_QUOTA_FILE=str(tmp / "quota.json"),
        D_REACH_DEFAULTS_FILE=str(tmp / "defaults.json"),
        D_REACH_SOCIAL_LAST=str(tmp / "social.json"),
        D_REACH_HISTORY=str(tmp / "history.jsonl"),
        D_REACH_FP="test",
    )
    env.update(extra)
    return env


def run_fanout(tmp, args, **extra):
    return subprocess.run(
        ["bash", str(FANOUT), *args],
        capture_output=True,
        text=True,
        env=fanout_env(tmp, **extra),
        timeout=60,
    )


def main():
    route_config = load_module("route_config", SCRIPTS / "route_config.py")
    doctor = load_module("doctor", SCRIPTS / "doctor.py")
    quota = load_module("quota", SCRIPTS / "quota.py")
    socialfree = load_module("socialfree", SCRIPTS / "socialfree.py")

    print("[1] 路由注册表一致性（SECTIONS = BASE ∪ DEEP，且 doctor/--list 同步）")
    src = FANOUT.read_text(encoding="utf-8")
    base = re.search(r'^BASE_CHANNELS="([^"]*)"', src, re.M).group(1).split()
    deep = re.search(r'^DEEP_CHANNELS="([^"]*)"', src, re.M).group(1).split()
    entries, base_keys, deep_keys = route_config.parse_routes(FANOUT, " ".join(base), " ".join(deep))
    route_keys = {e["key"] for e in entries}
    check("SECTIONS 与 BASE/DEEP 同步", route_keys == set(base) | set(deep))
    check("BASE 与 DEEP 不相交", not (set(base) & set(deep)))
    check("doctor.CHANNELS 与 SECTIONS 同键", set(doctor.CHANNELS) == route_keys,
          f"多 {set(doctor.CHANNELS) - route_keys} 少 {route_keys - set(doctor.CHANNELS)}")
    check("doctor 每条通道有 hosts 与 cost", all(
        isinstance(m.get("hosts"), (list, tuple)) and m.get("cost") for m in doctor.CHANNELS.values()))

    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        listed = run_fanout(tmp, ["--list", "--json"])
        data = json.loads(listed.stdout)
        list_keys = [c["key"] for c in data["channels"]]
        check("--list --json 键集合 = SECTIONS", set(list_keys) == route_keys)
        check("--list --json 无重复键", len(list_keys) == len(set(list_keys)))
        check("--list --json 每项 tier 合法", all(c["tier"] in ("base", "deep") for c in data["channels"]))

    print("[2] 语言路由集合（NATIVE_EN ∩ NATIVE_ZH = ∅ 且 ⊆ 路由表）")
    def set_literal(name):
        body = re.search(rf"^{name} = \{{([^}}]*)\}}", src, re.M).group(1)
        return set(re.findall(r'"([^"]+)"', body))

    en, zh = set_literal("NATIVE_EN"), set_literal("NATIVE_ZH")
    check("EN/ZH 集合不相交", not (en & zh))
    check("EN/ZH 都在路由表内", (en | zh) <= route_keys, f"越界 {(en | zh) - route_keys}")
    skipmap_body = re.search(r"^SKIPMAP = \{([^}]*)\}", src, re.M).group(1)
    skipmap_keys = set(re.findall(r'"([a-z0-9_]+)"\s*:', skipmap_body))
    check("SKIPMAP 键都在路由表内", skipmap_keys <= route_keys, f"越界 {skipmap_keys - route_keys}")

    print("[3] NEEDS 渲染表：每个失败性质都有标题和说明")
    needs = set(re.findall(r'"([a-z]+)":\s*"', src[src.index("NEEDS = {"):src.index("NEEDS_TITLE = {")]))
    _nt = src.index("NEEDS_TITLE = {")
    needs_title = set(re.findall(r'"([a-z]+)":\s*"', src[_nt:src.index("NEEDS_TTL", _nt)]))
    check("NEEDS_TITLE 键 = NEEDS 键", needs == needs_title, f"{needs ^ needs_title}")
    check("NEEDS 至少含 login/ratelimit/notfound", {"login", "ratelimit", "notfound"} <= needs)

    print("[4] route_config 配置校验（坏配置不崩、降级为全部关闭）")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        bad = tmp / "defaults.json"
        bad.write_text(json.dumps({"enabledByDefault": ["nope"], "enabledForDeep": []}))
        data = route_config.load_data(FANOUT, bad, " ".join(base), " ".join(deep))
        check("未知通道写入 defaults_error", data["defaults_error"].startswith("defaults: "))
        check("坏配置下所有通道 default_on=False", all(not c["default_on"] for c in data["channels"]))
        dup = tmp / "dup.json"
        dup.write_text(json.dumps({"enabledByDefault": ["hn", "hn"], "enabledForDeep": []}))
        data = route_config.load_data(FANOUT, dup, " ".join(base), " ".join(deep))
        check("重复项去重", data["enabledByDefault"] == ["hn"])
        comma = tmp / "comma.json"
        comma.write_text(json.dumps({"enabledByDefault": ["hn,gh"], "enabledForDeep": []}))
        data = route_config.load_data(FANOUT, comma, " ".join(base), " ".join(deep))
        check("逗号串被拒", data["defaults_error"].startswith("defaults: "))
        missing = tmp / "missing.json"
        data = route_config.load_data(FANOUT, missing, " ".join(base), " ".join(deep))
        check("缺配置时 base 全开、deep 全开", data["enabledByDefault"] == base and data["enabledForDeep"] == deep)

    print("[5] quota 记账不变量（非负、裕度线、跨期归零、越线判定）")
    check("_nonneg_int 负数/垃圾→0", quota._nonneg_int(-5) == 0 and quota._nonneg_int("x") == 0 and quota._nonneg_int("3") == 3)
    check("_soft(None) 为 None", quota._soft(None) is None)
    check("_soft 留出 RESERVE 比例", quota._soft(1000) == int(1000 * (1 - quota.RESERVE)))
    from datetime import datetime, timezone
    now = datetime(2026, 12, 19, tzinfo=timezone.utc)
    d = {"serper": {"month": "2026-11", "day": "2026-12-18", "monthly": 99, "daily": 88}}
    quota._reset_stale_buckets(d, now=now)
    check("跨月跨日桶归零", d["serper"]["monthly"] == 0 and d["serper"]["daily"] == 0)
    d2 = {"serper": {"month": "2026-12", "day": "2026-12-19", "monthly": 5, "daily": 3}}
    quota._reset_stale_buckets(d2, now=now)
    check("当期桶原样保留", d2["serper"]["monthly"] == 5 and d2["serper"]["daily"] == 3)
    code, _ = quota._try({}, "serper", 1, consume=False)
    check("未越线 check 不扣额度", code == 0 and "serper" not in {})
    over = {"serper": {"month": "2026-12", "day": "2026-12-19", "monthly": quota.LIMITS["serper"][0], "daily": 0}}
    code, _ = quota._try(over, "serper", 1, consume=True)
    check("越免费线返回 1 且不记账", code == 1 and over["serper"]["monthly"] == quota.LIMITS["serper"][0])
    unknown, _ = quota._try({}, "not_a_service", 1, consume=False)
    check("未登记服务不记账不报错", unknown == 0)

    print("[6] socialfree 输出契约（schema 恒定、错误码不吞）")
    check("clean(None) 返回空串", socialfree.clean(None) == "")
    check("clean 截断到上限内", len(socialfree.clean("x" * 500, 10)) <= 11)
    it = socialfree.item(title="t", url="https://example.com/a")
    check("item 必含字段齐全", {"title", "canonical_url", "text", "author", "published", "metrics"} <= set(it))
    check("item url 是字符串", isinstance(it["canonical_url"], str))
    bad = socialfree.run_hot("nope", 3)
    check("未知热榜平台 → failed + unsupported", bad["status"] == "failed" and bad["errors"][0]["code"] == "unsupported")
    bad2 = socialfree.run_search("nope", "q", 3)
    check("未知搜索平台 → failed 且 errors 非空", bad2["status"] == "failed" and len(bad2["errors"]) > 0)
    orig_native = socialfree.NATIVE_SEARCH.get("reddit")
    try:
        def limited(*_a, **_k):
            raise socialfree.Limited("public_search_limited", "limited")
        socialfree.NATIVE_SEARCH["reddit"] = limited
        r = socialfree.run_search("reddit", "q", 3)
        check("原生源限流 → 错误码透传为 ratelimit 族", r["status"] == "failed" and r["errors"][0]["code"] == "public_search_limited")
        def broken(*_a, **_k):
            raise RuntimeError("boom")
        socialfree.NATIVE_SEARCH["reddit"] = broken
        orig_index = socialfree.search_index
        socialfree.search_index = lambda *a, **k: []
        r = socialfree.run_search("reddit", "q", 3)
        check("原生源崩溃回退匿名索引且仍返回 ok", r["status"] == "ok" and r["errors"] == [])
        socialfree.search_index = orig_index
    finally:
        if orig_native is None:
            socialfree.NATIVE_SEARCH.pop("reddit", None)
        else:
            socialfree.NATIVE_SEARCH["reddit"] = orig_native

    print("[7] fanout 行为：未知通道剔除，不报废整轮")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        bindir = tmp / "bin"
        bindir.mkdir()
        log = tmp / "curl.log"
        mock = bindir / "curl"
        mock.write_text('#!/bin/sh\necho "$@" >> "$CURL_LOG"\nexit 0\n')
        mock.chmod(0o755)
        r = run_fanout(tmp, ["test", "--on", "hn,no_such_channel", "--en", "test", "--n", "1"],
                       PATH=f"{bindir}:{os.environ['PATH']}", CURL_LOG=str(log))
        check("混着未知通道时退出码 0", r.returncode == 0, r.stderr[-200:])
        check("stderr 提示忽略未知通道", "忽略未知 --on 通道" in r.stderr)
        check("合法通道照常请求", "hn.algolia.com" in (log.read_text() if log.exists() else ""))
        only_bad = run_fanout(tmp, ["test", "--on", "no_such_channel", "--n", "1"])
        check("全是未知通道时 exit 2 且无 traceback", only_bad.returncode == 2 and "Traceback" not in only_bad.stderr)

    print("[8] fanout 行为：中文 query 不送只认英文的通道（se/hn/gh）")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        bindir = tmp / "bin"
        bindir.mkdir()
        log = tmp / "curl.log"
        mock = bindir / "curl"
        mock.write_text('#!/bin/sh\necho "$@" >> "$CURL_LOG"\nexit 0\n')
        mock.chmod(0o755)
        r = run_fanout(tmp, ["咖啡", "--on", "se,hn,gh", "--zh", "咖啡", "--en", ""],
                       PATH=f"{bindir}:{os.environ['PATH']}", CURL_LOG=str(log))
        called = log.read_text() if log.exists() else ""
        check("中文 query 没有请求 se/hn", "stackexchange" not in called and "hn.algolia" not in called)
        check("中文 query 没有请求 gh 搜索", "api.github.com/search" not in called)
        check("跳过文案标明中文自动跳过", "自动跳过" in r.stdout)

    print("[9] fanout 行为：额度闸门在请求之前（越免费线 → 0 次网络请求）")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        bindir = tmp / "bin"
        bindir.mkdir()
        log = tmp / "curl.log"
        mock = bindir / "curl"
        mock.write_text('#!/bin/sh\necho "$@" >> "$CURL_LOG"\nexit 0\n')
        mock.chmod(0o755)
        m = datetime.now(timezone.utc).strftime("%Y-%m")
        day = datetime.now(timezone.utc).strftime("%Y-%m-%d")
        (tmp / "quota.json").write_text(json.dumps({
            "serper": {"month": m, "day": day, "monthly": quota.LIMITS["serper"][0], "daily": 0}
        }))
        r = run_fanout(tmp, ["test", "--on", "serper", "--en", "test"],
                       PATH=f"{bindir}:{os.environ['PATH']}", CURL_LOG=str(log), SERPER_API_KEY="dummy")
        called = log.read_text() if log.exists() else ""
        check("越线后 curl 调用次数为 0", called.strip() == "", called[:200])
        check("跳过文案标明越免费线", "越免费线" in r.stdout)

    print("[10] fanout 行为：健康挂起未到期跳过、到期放行（不请求网络）")
    with tempfile.TemporaryDirectory() as td:
        tmp = Path(td)
        from datetime import timedelta
        now = datetime.now(timezone.utc)
        (tmp / "health.json").write_text(json.dumps({
            "hn": {"streak_fail": 3, "suspend_until": (now + timedelta(hours=1)).isoformat(timespec="seconds"), "suspend_secs": 600},
            "jj": {"streak_fail": 5, "suspend_until": (now - timedelta(hours=1)).isoformat(timespec="seconds"), "suspend_secs": 7200},
        }))
        (tmp / "defaults.json").write_text(json.dumps({"enabledByDefault": ["hn", "jj"], "enabledForDeep": []}))
        bindir = tmp / "bin"
        bindir.mkdir()
        log = tmp / "curl.log"
        mock = bindir / "curl"
        mock.write_text('#!/bin/sh\necho "$@" >> "$CURL_LOG"\nexit 0\n')
        mock.chmod(0o755)
        r = run_fanout(tmp, ["rust tokio", "--en", "rust tokio", "--n", "1"],
                       PATH=f"{bindir}:{os.environ['PATH']}", CURL_LOG=str(log))
        called = log.read_text() if log.exists() else ""
        check("未到期通道显示挂起中", "挂起中" in r.stdout or "限流中" in r.stdout or "先不打了" in r.stdout)
        check("未到期通道没有发请求", "hn.algolia.com" not in called)
        check("已到期通道照常发请求", "api.juejin.cn" in called or "juejin" in called.lower())
        # --on 显式点名 = 绕过健康挂起（约定行为）
        log.unlink(missing_ok=True)
        r2 = run_fanout(tmp, ["rust tokio", "--on", "hn", "--en", "rust tokio", "--n", "1"],
                        PATH=f"{bindir}:{os.environ['PATH']}", CURL_LOG=str(log))
        check("--on 显式点名可绕过挂起", "hn.algolia.com" in (log.read_text() if log.exists() else ""))

    print()
    if FAILS:
        print(f"失败 {len(FAILS)} 项：{', '.join(FAILS)}")
        return 1
    print("全部属性通过")
    return 0


if __name__ == "__main__":
    sys.exit(main())
