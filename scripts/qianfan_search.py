#!/usr/bin/env python3
"""百度千帆搜索通道（d-reach 内置，无第三方依赖）。

只保留 fanout 需要的 5 个搜索类 API（smart_search_pro / smart_search /
baike_content / baike_search / baidu_search），按优先级调度；免费额度剩
<=20% 自动跳过避免计费；配额计数沿用 ~/.baidu_search_quota.json（跨天自动
重置）。凭据查找链：$BAIDU_API_KEY → ~/.config/agents/env → 仓库 .env。

用法：
  qianfan_search.py search '查询词' [--force API]
  qianfan_search.py status
  qianfan_search.py reset
"""

import argparse
import json
import os
import sys
import urllib.parse
import urllib.request
from datetime import date
from pathlib import Path

QUOTA_FILE = Path.home() / ".baidu_search_quota.json"
META_FILE = QUOTA_FILE.with_suffix(".meta.json")
ROOT = Path(__file__).resolve().parent.parent

DEFAULT_QUOTA = {
    "smart_search_pro": {"limit": 100, "used": 0, "name": "高性能版智能搜索", "price": "0.06 元/次"},
    "smart_search": {"limit": 100, "used": 0, "name": "智能搜索生成", "price": "0.036 元/次"},
    "baike_content": {"limit": 100, "used": 0, "name": "百度百科（详情）", "price": "0.036 元/次"},
    "baike_search": {"limit": 50, "used": 0, "name": "百度百科（搜索）", "price": "0.036 元/次"},
    "baidu_search": {"limit": 50, "used": 0, "name": "百度搜索", "price": "0.036 元/次"},
}
ORDER = ["smart_search_pro", "smart_search", "baike_content", "baike_search", "baidu_search"]
BASE = "https://qianfan.baidubce.com/v2/ai_search/"
APPBUILDER = "https://appbuilder.baidu.com/v2/baike/lemma/"


def load_quota() -> dict:
    try:
        data = json.loads(QUOTA_FILE.read_text())
    except Exception:
        data = {}
    return {
        k: {"limit": d["limit"], "used": int(data.get(k, {}).get("used", 0)),
            "name": d["name"], "price": d["price"]}
        for k, d in DEFAULT_QUOTA.items()
    }


def save_quota(quota: dict) -> None:
    QUOTA_FILE.parent.mkdir(parents=True, exist_ok=True)
    persist = {k: {"limit": v["limit"], "used": v["used"]} for k, v in quota.items()}
    QUOTA_FILE.write_text(json.dumps(persist, indent=2, ensure_ascii=False))


def auto_reset(quota: dict) -> None:
    today = date.today().isoformat()
    try:
        last = json.loads(META_FILE.read_text()).get("last_reset", today)
    except Exception:
        last = today
    if last != today:
        for v in quota.values():
            v["used"] = 0
        save_quota(quota)
        META_FILE.write_text(json.dumps({"last_reset": today}, indent=2))


def get_key() -> str:
    key = os.environ.get("BAIDU_API_KEY", "")
    if not key:
        for f in (Path.home() / ".config/agents/env", ROOT / ".env"):
            if not f.is_file():
                continue
            for line in f.read_text(errors="ignore").splitlines():
                if line.startswith("BAIDU_API_KEY="):
                    key = line.split("=", 1)[1].strip().strip('"').strip("'")
                    break
            if key:
                break
    if not key:
        raise RuntimeError(
            "缺少 BAIDU_API_KEY：到 https://console.bce.baidu.com/qianfan/overview 申请，"
            "写入 ~/.config/agents/env（BAIDU_API_KEY=...）"
        )
    return key


def _request(url: str, key: str, payload=None, params=None) -> dict:
    if params:
        url = f"{url}?{urllib.parse.urlencode(params)}"
    data = json.dumps(payload).encode() if payload is not None else None
    req = urllib.request.Request(url, data=data, method="POST" if data else "GET", headers={
        "Authorization": f"Bearer {key}",
        "X-Appbuilder-From": "openclaw",
        "Content-Type": "application/json",
    })
    with urllib.request.urlopen(req, timeout=25) as r:
        raw = r.read().decode("utf-8", "replace")
    try:
        return json.loads(raw)
    except ValueError as e:
        raise RuntimeError(f"响应不是 JSON: {raw[:200]}") from e


def _ai_search(key, query, edition, endpoint):
    body: dict = {
        "messages": [{"role": "user", "content": query}],
        "resource_type_filter": [{"type": "web", "top_k": 10}],
    }
    if endpoint == "web_summary":
        body.update({"instruction": "你是一个专业、简洁的AI助手，用中文回答用户问题。",
                     "stream": False, "model": "non_thinking"})
    else:
        body.update({"edition": edition, "search_source": "baidu_search_v2"})
    res = _request(BASE + endpoint, key, payload=body)
    if "error" in res:
        raise RuntimeError(res["error"].get("message", "Unknown error"))
    if "code" in res:
        raise RuntimeError(res.get("message", "Unknown error"))
    if endpoint == "web_summary":
        choices = res.get("choices") or []
        return choices[0].get("message", {}).get("content", "") if choices else ""
    refs = res.get("references") or []
    for item in refs:
        item.pop("snippet", None)
    return refs


def _baike_content(key, query):
    res = _request(APPBUILDER + "get_content", key,
                   params={"search_type": "lemmaTitle", "search_key": query})
    if "request_id" not in res:
        raise RuntimeError(f"百度百科查询失败: {res}")
    r = res.get("result", {})
    return {"lemma_id": r.get("lemma_id"), "title": r.get("lemma_title"),
            "description": r.get("lemma_desc"), "summary": r.get("summary"),
            "url": r.get("url")}


def _baike_search(key, query):
    res = _request(APPBUILDER + "get_list_by_title", key, params={"lemma_title": query})
    if "request_id" not in res:
        raise RuntimeError(f"百度百科搜索失败: {res}")
    return [{"lemma_id": i.get("lemma_id"), "title": i.get("lemma_title"),
             "description": i.get("lemma_desc"), "url": i.get("url")}
            for i in (res.get("result") or [])]


def call_api(key: str, api: str, query: str):
    if api == "smart_search_pro":
        return _ai_search(key, query, None, "web_summary")
    if api == "smart_search":
        return _ai_search(key, query, "standard", "web_search")
    if api == "baidu_search":
        return _ai_search(key, query, "lite", "web_search")
    if api == "baike_content":
        return _baike_content(key, query)
    if api == "baike_search":
        return _baike_search(key, query)
    raise ValueError(f"Unknown API: {api}")


def status(quota: dict) -> str:
    lines = [f"百度千帆搜索配额（{date.today().isoformat()}，超出按价计费）"]
    for k in ORDER:
        v = quota[k]
        rem = v["limit"] - v["used"]
        mark = " ❌" if rem <= 0 else (" ⚠️" if rem <= v["limit"] * 0.2 else "")
        lines.append(f"{v['name']}: {v['used']}/{v['limit']}{mark}（超出 {v['price']}）")
    return "\n".join(lines)


def search(quota: dict, query: str, force: str | None = None):
    key = get_key()
    apis = [force] if force else ORDER
    for api in apis:
        v = quota.get(api)
        if v is None:
            raise ValueError(f"Unknown API: {api}")
        if not force and v["limit"] > 0 and v["used"] >= v["limit"]:
            print(f"[调度] {v['name']} 每日免费额度已用完 ({v['used']}/{v['limit']})，跳过")
            continue
        if not force and v["limit"] > 0 and v["limit"] - v["used"] <= v["limit"] * 0.2:
            print(f"[⚠️ 自动跳过] {v['name']} 免费额度剩余 {v['limit'] - v['used']} 次 (≤20%)，切到下一个 API 以避免按 {v['price']} 计费")
            continue
        try:
            result = call_api(key, api, query)
        except Exception as e:  # 单个 API 失败换下一个
            print(f"[调度] {v['name']} 失败: {e}")
            continue
        v["used"] += 1
        save_quota(quota)
        print(f"[调度] 使用 {v['name']} ({v['used']}/{v['limit']})")
        return result
    raise RuntimeError("所有 API 均不可用或配额已用完")


def main() -> int:
    p = argparse.ArgumentParser(description="百度千帆搜索通道（d-reach 内置）")
    sub = p.add_subparsers(dest="cmd")
    sp = sub.add_parser("search")
    sp.add_argument("query")
    sp.add_argument("--force", dest="force_api", default=None)
    sub.add_parser("status")
    sub.add_parser("reset")
    args = p.parse_args()

    quota = load_quota()
    auto_reset(quota)
    if args.cmd == "status":
        print(status(quota))
        return 0
    if args.cmd == "reset":
        for v in quota.values():
            v["used"] = 0
        save_quota(quota)
        META_FILE.write_text(json.dumps({"last_reset": date.today().isoformat()}, indent=2))
        print(status(quota))
        return 0
    if args.cmd == "search":
        try:
            result = search(quota, args.query, args.force_api)
        except Exception as e:
            print(f"Error: {e}", file=sys.stderr)
            return 1
        print(result if isinstance(result, str) else json.dumps(result, indent=2, ensure_ascii=False))
        print("\n--- 配额状态 ---")
        print(status(quota))
        return 0
    p.print_help()
    return 1


if __name__ == "__main__":
    sys.exit(main())
