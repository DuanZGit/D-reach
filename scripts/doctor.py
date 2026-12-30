#!/usr/bin/env python3
"""D-Reach 通道体检（doctor）：离线查依赖与状态，可选在线探活。

  doctor.py                    离线体检（不联网、不发查询）
  doctor.py --live             再对免费无配额通道各发一条最小查询探活
  doctor.py --matrix           通道 × 能力矩阵（成本、依赖、会发给谁）
  doctor.py --json             机器可读输出
  doctor.py --channels hn,gh   只看指定通道

退出码：0 启用通道全部就绪（含提醒）；2 有启用通道不可用（缺 key / 缺 CLI / 越免费线）；1 用法或配置错误。
"""
import argparse
import concurrent.futures
import json
import os
import re
import shutil
import subprocess
import sys
import time
from datetime import datetime, timezone
from pathlib import Path

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent
sys.path.insert(0, str(HERE))

import quota as quota_mod  # noqa: E402
import route_config  # noqa: E402

FANOUT = HERE / "fanout.sh"
LOAD_KEY = HERE / "load_key.sh"

# 通道元数据：依赖、成本、能力、外部去向。
# key 必须与 fanout.sh 的 SECTIONS 一一对应（缺/多都会在启动时报错）。
CHANNELS = {
    "qianfan": dict(
        required_keys=("BAIDU_API_KEY",),
        cost="免费(自带配额)", caps=("综合", "中文"),
        hosts=("qianfan.baidubce.com", "appbuilder.baidu.com"), live=False,
        note="内置 qianfan_search.py（5 个搜索 API 配额调度）；AI 浓缩回答，非来源链接"),
    "gh": dict(
        optional_keys=("GITHUB_TOKEN",), cli=("gh",),
        cost="免费", caps=("英文", "技术"),
        hosts=("api.github.com",), live=True,
        note="只认英文关键词"),
    "fcdev": dict(
        optional_keys=("FIRECRAWL_API_KEY",), quota="firecrawl", quota_optional=True,
        cost="免费(有 key 时计费)", caps=("英文", "技术"),
        hosts=("api.firecrawl.dev",), live=False,
        note="无 key 免费不限量；有 key 走 key 计费"),
    "se": dict(
        cost="免费", caps=("英文", "技术", "社区"),
        hosts=("api.stackexchange.com",), live=True),
    "hn": dict(
        cost="免费", caps=("英文", "技术", "社区"),
        hosts=("hn.algolia.com",), live=True),
    "jj": dict(
        cost="免费", caps=("中文", "技术", "社区"),
        hosts=("api.juejin.cn",), live=True),
    "zhihu": dict(
        required_keys=("ZHIHU_SEARCH_API_KEY",),
        cost="免费·需Key", caps=("中文", "社区"),
        hosts=("developer.zhihu.com",), live=False),
    "zhihuall": dict(
        required_keys=("ZHIHU_SEARCH_API_KEY",),
        cost="免费·需Key", caps=("中文", "综合"),
        hosts=("developer.zhihu.com",), live=False),
    "zhihuhot": dict(
        required_keys=("ZHIHU_SEARCH_API_KEY",),
        cost="免费·需Key", caps=("中文", "热榜/时效"),
        hosts=("developer.zhihu.com",), live=False,
        note="全站热榜，与查询词无关"),
    "zhida": dict(
        required_keys=("ZHIHU_SEARCH_API_KEY",),
        cost="免费·需Key", caps=("中文", "综合"),
        hosts=("developer.zhihu.com",), live=False,
        note="AI 摘要，非来源链接"),
    "brave": dict(
        required_keys=("BRAVE_API_KEY",), quota="brave",
        cost="限额", caps=("综合", "英文"),
        hosts=("api.search.brave.com",), live=False),
    "segfault": dict(
        cost="免费", caps=("中文", "技术", "社区"),
        hosts=("segmentfault.com",), live=True),
    "oalex": dict(
        cost="免费", caps=("学术",),
        hosts=("api.openalex.org",), live=True),
    "crossref": dict(
        cost="免费", caps=("学术",),
        hosts=("api.crossref.org",), live=True),
    "tf": dict(
        required_keys=("TINYFISH_API_KEY",),
        cost="免费·需Key", caps=("综合",),
        hosts=("agent.tinyfish.ai",), live=False,
        note="搜索 $0/次；抓取可能计费"),
    "serper": dict(
        required_keys=("SERPER_API_KEY",), quota="serper",
        cost="限额", caps=("综合",),
        hosts=("google.serper.dev",), live=False,
        note="2500 次一次性赠送，不按月重置"),
    "tavily": dict(
        cost="免费", caps=("综合",),
        hosts=("api.tavily.com",), live=True,
        note="约 30 次/IP 后 429"),
    "parallel": dict(
        cost="免费", caps=("综合",),
        hosts=("mcp.parallel.ai",), live=True),
    "youcom": dict(
        optional_keys=("YOU_API_KEY",), quota="youcom", quota_optional=True,
        cost="限额", caps=("综合",),
        hosts=("api.you.com",), live=False,
        note="有 key 走 REST 100 次/日；无 key 走免 key MCP"),
    "anysearch": dict(
        optional_keys=("ANYSEARCH_API_KEY",),
        cost="免费", caps=("综合",),
        hosts=("api.anysearch.com",), live=True,
        note="1000 次/天；带 key 不按 IP"),
    "keenable": dict(
        optional_keys=("KEENABLE_API_KEY",),
        cost="免费", caps=("综合",),
        hosts=("api.keenable.ai",), live=True,
        note="每月 10 万次免费（带 key）；无 key 走公共端点"),
    "monid": dict(
        required_keys=("MONID_API_KEY",), quota="monid_free",
        cost="免费（付费 search1api 需 --paid）", caps=("社媒",),
        hosts=("api.monid.ai",), live=False,
        note="默认 sft 免费社媒 29 个端点（reddit/tiktok/youtube/x/linkedin/instagram/people，$0，共享 200/天）；--monid-tool 选端点，--monid-args 覆盖请求字段；付费 search1api $0.001/次仅显式 --paid；deep 档"),
    "fcs": dict(
        required_keys=("FIRECRAWL_API_KEY",), quota="firecrawl",
        cost="限额", caps=("综合",),
        hosts=("api.firecrawl.dev",), live=False),
    "wiki": dict(
        cost="免费", caps=("中文", "英文", "百科"),
        hosts=("zh.wikipedia.org", "en.wikipedia.org"), live=True),
    "xhs": dict(
        cli=("xhs",), quota="xhs",
        cost="限额", caps=("中文", "社交/视频"),
        hosts=("本机 xhs CLI",), live=False,
        note="需登录态；冷却 2 分钟"),
    "bili": dict(
        cli=("bilibili",), quota="bili",
        cost="限额", caps=("中文", "社交/视频"),
        hosts=("本机 bilibili CLI",), live=False,
        note="需登录态；冷却 90 秒"),
    "weibo": dict(
        cost="免费", caps=("中文", "社交/视频"),
        hosts=("api.anysearch.com", "weibo.com"), live=False,
        note="自研免费层；热榜直连，搜索走匿名索引"),
    "douyin": dict(
        cost="免费", caps=("中文", "社交/视频"),
        hosts=("api.anysearch.com", "douyin.com"), live=False,
        note="自研免费层；搜索命中有限"),
    "kuaishou": dict(
        cost="免费", caps=("中文", "社交/视频"),
        hosts=("api.anysearch.com", "kuaishou.com"), live=False,
        note="自研免费层；仅公开样本"),
    "wechat": dict(
        cost="免费", caps=("中文", "综合"),
        hosts=("api.anysearch.com", "mp.weixin.qq.com"), live=False,
        note="自研免费层；索引可能只有标题"),
    "wchannels": dict(
        cost="免费", caps=("中文", "社交/视频"),
        hosts=("api.anysearch.com", "channels.weixin.qq.com"), live=False,
        note="自研免费层；分享页可能只有卡片"),
    "youtube": dict(
        cost="免费", caps=("英文", "社交/视频"),
        hosts=("www.youtube.com", "api.anysearch.com"), live=False,
        note="自研免费层；直连网页搜索，回退匿名索引"),
    "reddit": dict(
        cost="免费", caps=("英文", "社区"),
        hosts=("api.pullpush.io", "api.anysearch.com"), live=False,
        note="自研免费层；pullpush 公开检索，回退匿名索引"),
    "x": dict(
        cost="免费", caps=("英文", "社交/视频"),
        hosts=("api.anysearch.com", "x.com"), live=False,
        note="自研免费层；匿名索引 site:x.com"),
    "tiktok": dict(
        cost="免费", caps=("英文", "社交/视频"),
        hosts=("api.anysearch.com", "tiktok.com"), live=False,
        note="自研免费层；匿名索引 site:tiktok.com"),
    "linkedin": dict(
        cost="免费", caps=("英文", "社区"),
        hosts=("api.anysearch.com", "linkedin.com"), live=False,
        note="自研免费层；易限流"),
    "instagram": dict(
        cost="免费", caps=("英文", "社交/视频"),
        hosts=("api.anysearch.com", "instagram.com"), live=False,
        note="自研免费层；公开访问受限时无结果"),
    "facebook": dict(
        cost="免费", caps=("英文", "社交/视频"),
        hosts=("api.anysearch.com", "facebook.com"), live=False,
        note="自研免费层；公开页多只有摘要"),
    "threads": dict(
        cost="免费", caps=("英文", "社交/视频"),
        hosts=("api.anysearch.com", "threads.com"), live=False,
        note="自研免费层；匿名索引 site:threads.com"),
    "weibohot": dict(
        cost="免费", caps=("中文", "热榜/时效"),
        hosts=("weibo.com",), live=False,
        note="全站热搜，与查询词无关"),
    "douyinhot": dict(
        cost="免费", caps=("中文", "热榜/时效"),
        hosts=("douyin.com",), live=False,
        note="全站热榜，与查询词无关"),
    "kuaishouhot": dict(
        cost="免费", caps=("中文", "热榜/时效"),
        hosts=("kuaishou.com",), live=False,
        note="全站热榜，与查询词无关"),
    "langsearch": dict(
        required_keys=("LANGSEARCH_API_KEY",), quota="langsearch",
        cost="限额", caps=("综合", "热榜/时效"),
        hosts=("api.langsearch.com",), live=False),
    "exa": dict(
        required_keys=("EXA_API_KEY",), quota="exa",
        cost="限额", caps=("综合", "英文"),
        hosts=("api.exa.ai",), live=False),
    "fcres": dict(
        required_keys=("FIRECRAWL_API_KEY",),
        cost="免费·需Key", caps=("学术",),
        hosts=("api.firecrawl.dev",), live=False,
        note="论文端点官方免费，不记账"),
}

MATRIX_COLS = ("综合", "中文", "英文", "技术", "学术", "社区", "社交/视频", "热榜/时效", "百科")


def load_routes():
    src = FANOUT.read_text(encoding="utf-8")
    base = re.search(r'^BASE_CHANNELS="([^"]*)"', src, re.M)
    deep = re.search(r'^DEEP_CHANNELS="([^"]*)"', src, re.M)
    if not base or not deep:
        raise SystemExit("fanout.sh 里找不到 BASE_CHANNELS / DEEP_CHANNELS")
    entries, base_keys, deep_keys = route_config.parse_routes(
        FANOUT, base.group(1), deep.group(1))
    return entries, base_keys, deep_keys


def load_defaults(base_keys, deep_keys):
    path = Path(os.environ.get("D_REACH_DEFAULTS_FILE")
                or os.path.expanduser("~/.agent-reach/fanout-defaults.json"))
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        return (set(raw.get("enabledByDefault") or base_keys),
                set(raw.get("enabledForDeep") or deep_keys), str(path))
    except Exception:
        return set(base_keys), set(deep_keys), "（未配置，按全量 base+deep）"


def load_health():
    path = Path(os.environ.get("D_REACH_HEALTH")
                or os.path.expanduser("~/.agent-reach/channels.json"))
    try:
        raw = json.loads(path.read_text(encoding="utf-8"))
        return raw if isinstance(raw, dict) else {}
    except Exception:
        return {}


def health_for(health, key):
    v = health.get(key)
    if not isinstance(v, dict):
        for cand in (f"{key}·中", f"{key}·英"):
            if isinstance(health.get(cand), dict):
                v = health[cand]
                break
    return v if isinstance(v, dict) else {}


def key_present(name):
    """只问 load_key.sh 有没有，不取值、不打印。"""
    try:
        r = subprocess.run(["sh", str(LOAD_KEY), name], capture_output=True, timeout=5)
        return r.returncode == 0
    except Exception:
        return False


def cli_present(name):
    """PATH 之外也看 ~/.local/bin（pipx 安装的 CLI 常在非登录 shell 的 PATH 外）。"""
    if shutil.which(name):
        return True
    return (Path.home() / ".local/bin" / name).is_file()


def skill_dir_present(names):
    roots = [ROOT.parent, Path.home() / ".agents/skills",
             Path.home() / ".pi/agent/skills", Path("/var/minis/skills")]
    for name in names:
        for root in roots:
            if (root / name / "scripts" / "smart_search.py").is_file():
                return str(root / name)
    return None


def quota_state(svc, qdata):
    mo, day = quota_mod.LIMITS[svc]
    b = quota_mod._bucket(qdata, svc)
    used_m, used_d = b["monthly"], b["daily"]
    over = (mo and used_m >= mo) or (day and used_d >= day)
    near = (mo and used_m >= quota_mod._soft(mo)) or (day and used_d >= quota_mod._soft(day))
    detail = f"月 {used_m}/{mo or '不限'}, 日 {used_d}/{day or '不限'}"
    if over:
        return "over", detail
    if near:
        return "near", detail
    return "ok", detail


def suspend_left(v):
    u = v.get("suspend_until")
    if not u:
        return None
    try:
        d = (datetime.fromisoformat(u) - datetime.now(timezone.utc)).total_seconds()
        return int(d) if d > 0 else None
    except Exception:
        return None


def check_channel(key, name, tier, enabled, meta, health, qdata):
    issues, warnings = [], []
    deps = {"keys": [], "cli": [], "skill_dirs": []}

    for k in meta.get("required_keys", ()):
        ok = key_present(k)
        deps["keys"].append({"name": k, "required": True, "present": ok})
        if not ok:
            issues.append(f"缺 key `{k}`（写入 `~/.config/agents/env`）")
    for k in meta.get("optional_keys", ()):
        ok = key_present(k)
        deps["keys"].append({"name": k, "required": False, "present": ok})

    for c in meta.get("cli", ()):
        ok = cli_present(c)
        deps["cli"].append({"name": c, "present": ok})
        if not ok:
            issues.append(f"缺 CLI `{c}`")
    for d in meta.get("skill_dirs", ()):
        found = skill_dir_present((d,)) if len(meta["skill_dirs"]) == 1 else None
        deps["skill_dirs"].append({"name": d, "present": bool(found)})
    if meta.get("skill_dirs"):
        found = skill_dir_present(meta["skill_dirs"])
        deps["skill_dirs"] = [{"name": d, "present": found is not None and found.endswith(d)}
                              for d in meta["skill_dirs"]]
        if not found:
            issues.append("缺配套技能（baiduaisearchwithquota / baidu-ai-search）")

    qinfo = None
    svc = meta.get("quota")
    if svc:
        optional = meta.get("quota_optional")
        has_key = any(k["present"] for k in deps["keys"])
        if optional and not has_key:
            qinfo = {"service": svc, "state": "n/a", "detail": "无 key，不走计费路径"}
        else:
            st, detail = quota_state(svc, qdata)
            qinfo = {"service": svc, "state": st, "detail": detail}
            if st == "over":
                issues.append(f"{svc} 已越免费线（{detail}）")
            elif st == "near":
                warnings.append(f"{svc} 已过裕度线（{detail}）")

    v = health_for(health, key)
    left = suspend_left(v)
    hinfo = {"streak_fail": v.get("streak_fail", 0), "code": v.get("code") or "",
             "suspend_seconds_left": left}
    if left:
        mins = left // 60 + 1
        msg = f"挂起中（{v.get('code') or '连败'}，约 {mins} 分钟后重试）"
        if v.get("code") in ("login", "antibot", "auth", "ratelimit", "notfound", "setup"):
            issues.append(msg)
        else:
            warnings.append(msg)
    elif v.get("streak_fail", 0) >= 3:
        warnings.append(f"连续失败 {v['streak_fail']} 次")

    if not enabled:
        status = "disabled"
    elif issues:
        status = "unavailable"
    elif warnings:
        status = "warn"
    else:
        status = "ready"

    return {
        "key": key, "name": name, "tier": tier, "enabled": enabled,
        "status": status, "cost": meta.get("cost", "免费"),
        "deps": deps, "quota": qinfo, "health": hinfo,
        "caps": list(meta.get("caps", ())), "hosts": list(meta.get("hosts", ())),
        "note": meta.get("note", ""), "issues": issues, "warnings": warnings,
    }


def live_probe(key, timeout=30):
    q = "d-reach doctor probe"
    t0 = time.time()
    try:
        r = subprocess.run(
            ["bash", str(FANOUT), q, "--on", key, "--n", "1"],
            capture_output=True, text=True, timeout=timeout,
            env={**os.environ, "D_REACH_T0": str(t0)},
        )
        out = r.stdout or ""
        ms = int((time.time() - t0) * 1000)
        if re.search(r"^### (✅|⚪)", out, re.M):
            return {"ok": True, "ms": ms, "reason": "ok"}
        m = re.search(r"^### (❌|⚠️|🔇) .*?(?:—— (.*))?$", out, re.M)
        reason = (m.group(2) or m.group(1)) if m else f"exit {r.returncode}"
        return {"ok": False, "ms": ms, "reason": reason.strip()[:120]}
    except subprocess.TimeoutExpired:
        return {"ok": False, "ms": timeout * 1000, "reason": "探活超时"}
    except Exception as e:  # 探活失败只报告，不中断体检
        return {"ok": False, "ms": int((time.time() - t0) * 1000), "reason": str(e)[:120]}


STATUS_ICON = {"ready": "✅", "warn": "⚠️", "unavailable": "❌", "disabled": "⚪"}
STATUS_TEXT = {"ready": "就绪", "warn": "提醒", "unavailable": "不可用", "disabled": "未启用"}


def render_markdown(channels, defaults_path, live):
    enabled = [c for c in channels if c["enabled"]]
    n = {s: sum(1 for c in channels if c["status"] == s) for s in STATUS_ICON}
    lines = ["## D-Reach 通道体检（离线）\n",
             f"启用 {len(enabled)} 路 · 就绪 {n['ready']} · 提醒 {n['warn']} · 不可用 {n['unavailable']}"
             f" · 未启用 {n['disabled']}（共 {len(channels)} 路）",
             f"默认清单：`{defaults_path}`\n"]
    lines.append("| 通道 | 档 | 状态 | 成本 | 依赖 | 额度 | 说明 |")
    lines.append("|---|---|---|---|---|---|---|")
    for c in channels:
        if not c["enabled"]:
            continue
        dep = []
        for k in c["deps"]["keys"]:
            if k["required"]:
                dep.append(f"{'✓' if k['present'] else '✗'} {k['name']}")
        for cl in c["deps"]["cli"]:
            dep.append(f"{'✓' if cl['present'] else '✗'} {cl['name']}")
        if c["deps"]["skill_dirs"]:
            dep.append("✓ 配套技能" if any(d["present"] for d in c["deps"]["skill_dirs"]) else "✗ 配套技能")
        q = c["quota"]
        qtxt = f"{q['service']} {q['state']}" if q and q["state"] != "n/a" else "—"
        status = STATUS_ICON[c["status"]] + " " + STATUS_TEXT[c["status"]]
        note = c["note"] or "；".join(c["issues"] + c["warnings"])
        lines.append(f"| {c['key']} | {c['tier']} | {status} | {c['cost']} | "
                     f"{'；'.join(dep) or '—'} | {qtxt} | {note or '—'} |")
    off = [c["key"] for c in channels if not c["enabled"]]
    if off:
        lines.append(f"\n未启用（不在默认清单）：{', '.join(off)}")

    problems = [c for c in channels if c["enabled"] and (c["issues"] or c["warnings"])]
    if problems:
        lines.append("\n### 需要处理")
        for c in problems:
            for i in c["issues"]:
                lines.append(f"- ❌ **{c['key']}**：{i}")
            for w in c["warnings"]:
                lines.append(f"- ⚠️ **{c['key']}**：{w}")

    if live:
        probed = [c for c in channels if c.get("live")]
        if probed:
            lines.append("\n### 在线探活（免费无配额通道）")
            lines.append("| 通道 | 结果 | 耗时 | 说明 |")
            lines.append("|---|---|---|---|")
            for c in probed:
                lv = c["live"]
                lines.append(f"| {c['key']} | {'✅' if lv['ok'] else '❌'} | {lv['ms']}ms | {lv['reason']} |")
        skipped = [c["key"] for c in channels if c["enabled"] and "live" not in c]
        if skipped:
            lines.append(f"\n未探活（限额通道或需人工验证，避免消耗额度）：{', '.join(skipped)}")
    return "\n".join(lines)


def render_matrix(channels):
    lines = ["## D-Reach 通道能力矩阵\n",
             "| 通道 | 成本 | " + " | ".join(MATRIX_COLS) + " | 会发给 |",
             "|---" * (len(MATRIX_COLS) + 3) + "|"]
    for c in channels:
        cells = ["●" if col in c["caps"] else "·" for col in MATRIX_COLS]
        lines.append(f"| {c['key']} | {c['cost']} | " + " | ".join(cells) +
                     f" | {', '.join(c['hosts']) or '—'} |")
    lines.append("\n● = 该通道覆盖这类需求；成本列区分免费 / 限额 / 免费·需Key。"
                 "\n抓取、视频字幕、金融等非 fanout 通道见 `references/channels.md`。")
    return "\n".join(lines)


def main(argv=None):
    ap = argparse.ArgumentParser(description="D-Reach 通道体检")
    ap.add_argument("--json", action="store_true", help="机器可读输出")
    ap.add_argument("--live", action="store_true", help="在线探活免费无配额通道")
    ap.add_argument("--matrix", action="store_true", help="输出通道能力矩阵")
    ap.add_argument("--channels", help="只看指定通道，逗号分隔")
    args = ap.parse_args(argv)

    entries, base_keys, deep_keys = load_routes()
    route_keys = {e["key"] for e in entries}
    meta_keys = set(CHANNELS)
    missing = sorted(route_keys - meta_keys)
    extra = sorted(meta_keys - route_keys)
    if missing or extra:
        print(f"[doctor] 通道元数据与 fanout.sh 不同步：缺 {missing}，多 {extra}", file=sys.stderr)
        return 1

    only = {x.strip() for x in args.channels.split(",") if x.strip()} if args.channels else None
    if only:
        unknown = sorted(only - route_keys)
        if unknown:
            print(f"[doctor] 未知通道：{unknown}", file=sys.stderr)
            return 1

    default_on, deep_on, defaults_path = load_defaults(base_keys, deep_keys)
    health = load_health()
    qdata = quota_mod._load()

    channels = []
    for e in entries:
        key = e["key"]
        if only and key not in only:
            continue
        enabled = key in default_on or key in deep_on
        channels.append(check_channel(
            key, e["name"], e["tier"], enabled, CHANNELS[key], health, qdata))

    if args.live:
        targets = [c for c in channels if CHANNELS[c["key"]].get("live") and c["status"] != "disabled"]
        with concurrent.futures.ThreadPoolExecutor(max_workers=8) as pool:
            futs = {pool.submit(live_probe, c["key"]): c for c in targets}
            for fut in concurrent.futures.as_completed(futs):
                c = futs[fut]
                c["live"] = fut.result()
                if not c["live"]["ok"]:
                    c["warnings"].append(f"在线探活失败：{c['live']['reason']}")
                    if c["status"] == "ready":
                        c["status"] = "warn"

    enabled = [c for c in channels if c["enabled"]]
    exit_code = 2 if any(c["status"] == "unavailable" for c in enabled) else 0

    if args.json:
        payload = {
            "generated_at": datetime.now(timezone.utc).isoformat(timespec="seconds"),
            "defaults": defaults_path,
            "summary": {
                "enabled": len(enabled), "total": len(channels),
                "ready": sum(1 for c in channels if c["status"] == "ready"),
                "warn": sum(1 for c in channels if c["status"] == "warn"),
                "unavailable": sum(1 for c in channels if c["status"] == "unavailable"),
                "disabled": sum(1 for c in channels if c["status"] == "disabled"),
            },
            "exit_code": exit_code,
            "channels": channels,
        }
        print(json.dumps(payload, ensure_ascii=False, indent=2))
        return exit_code

    if args.matrix:
        print(render_matrix(channels))
        return exit_code

    print(render_markdown(channels, defaults_path, args.live))
    if exit_code:
        print("\n退出码 2：有启用通道不可用。修好依赖或从默认清单移除后再跑。")
    return exit_code


if __name__ == "__main__":
    sys.exit(main())
