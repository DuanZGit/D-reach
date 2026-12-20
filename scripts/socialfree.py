#!/usr/bin/env python3
"""d-reach 免费社媒通道：自研实现，纯标准库，只打公开端点（无账号、无 key）。

用法：
  socialfree.py hot <weibo|douyin|kuaishou> [--limit N]
  socialfree.py search <platform> <query> [--limit N]

输出 JSON：
  {"status": "ok"|"failed",
   "items": [{"title", "canonical_url", "text", "author", "published", "metrics"}],
   "errors": [{"code": "...", "message": "..."}]}

失败码：public_search_limited（限流/匿名额度用尽）、public_search_unavailable（上游不可用）。
"""
from __future__ import annotations

import argparse
import json
import random
import re
import sys
import urllib.error
import urllib.parse
import urllib.request

UA = ("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 "
      "(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
MOBILE_UA = ("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) "
             "AppleWebKit/605.1.15 (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1")

ANYSEARCH_URL = "https://api.anysearch.com/v1/search"

# 没有稳定公开搜索接口的平台：用 anysearch 匿名索引做 site: 限定查询
SITE_QUERY = {
    "weibo": "site:weibo.com",
    "douyin": "site:douyin.com",
    "kuaishou": "site:kuaishou.com",
    "wechat": "site:mp.weixin.qq.com",
    "wechat_channels": "site:weixin.qq.com/sph",
    "x": "site:x.com",
    "tiktok": "site:tiktok.com",
    "linkedin": "site:linkedin.com",
    "instagram": "site:instagram.com",
    "facebook": "site:facebook.com",
    "threads": "site:threads.com",
}


class Limited(RuntimeError):
    def __init__(self, code: str = "public_search_limited", message: str = "公开接口限流或额度用尽"):
        super().__init__(message)
        self.code = code


class Unavailable(RuntimeError):
    def __init__(self, code: str = "public_search_unavailable", message: str = "公开接口不可用"):
        super().__init__(message)
        self.code = code


def http(method: str, url: str, headers: dict | None = None, body: bytes | None = None,
         timeout: float = 15.0) -> tuple[int, bytes]:
    hdrs = {"User-Agent": UA, "Accept": "*/*"}
    hdrs.update(headers or {})
    req = urllib.request.Request(url, data=body, method=method, headers=hdrs)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, resp.read()
    except urllib.error.HTTPError as e:
        return e.code, e.read()[:8192]
    except Exception as e:
        raise Unavailable(message=f"请求失败：{type(e).__name__}") from e


def jload(raw: bytes):
    try:
        return json.loads(raw.decode("utf-8", "replace"))
    except ValueError as e:
        raise Unavailable(message="响应不是合法 JSON") from e


def clean(text: str | None, n: int = 0) -> str:
    text = re.sub(r"<[^>]+>", " ", text or "")
    text = re.sub(r"\s+", " ", text).strip()
    return text[:n] if n else text


def item(title="", url="", text="", author="", published="", **metrics) -> dict:
    return {
        "title": clean(title, 120),
        "canonical_url": url,
        "text": clean(text, 300),
        "author": clean(author, 60),
        "published": published,
        "metrics": {k: v for k, v in metrics.items() if v not in (None, "", 0)},
    }


# ---------------- 热榜 ----------------

def hot_weibo(limit: int) -> list[dict]:
    st, raw = http("GET", "https://weibo.com/ajax/statuses/hot_band",
                   {"Referer": "https://weibo.com/hot/search", "Accept": "application/json"})
    if st != 200:
        raise Unavailable(message=f"微博热搜返回 HTTP {st}")
    d = jload(raw)
    rows = (d.get("data") or {}).get("band_list") or []
    out = []
    for idx, e in enumerate(rows[:limit], 1):
        word = clean(e.get("word") or e.get("note"))
        if not word:
            continue
        out.append(item(
            title=word,
            url="https://s.weibo.com/weibo?q=" + urllib.parse.quote("#" + word + "#"),
            text=e.get("category") or e.get("flag_desc") or "",
            heat=e.get("raw_hot") or e.get("num") or idx,
        ))
    if not out:
        raise Unavailable(message="微博热搜为空")
    return out


def hot_douyin(limit: int) -> list[dict]:
    st, raw = http("GET", "https://www.iesdouyin.com/web/api/v2/hotsearch/billboard/word/",
                   {"Referer": "https://www.iesdouyin.com/", "Accept": "application/json"})
    d = jload(raw) if st == 200 else {}
    words = d.get("word_list") if isinstance(d, dict) else None
    if not isinstance(words, list) or not words:
        raise Unavailable(message=f"抖音热榜不可用（HTTP {st}）")
    out: list[dict] = []
    seen: set[str] = set()
    for e in words:
        if not isinstance(e, dict):
            continue
        word = clean(e.get("word"))
        if not word or word in seen:
            continue
        seen.add(word)
        out.append(item(
            title=word,
            url="https://www.douyin.com/search/" + urllib.parse.quote(word, safe=""),
            heat=e.get("hot_value"),
        ))
        if len(out) >= limit:
            break
    if not out:
        raise Unavailable(message="抖音热榜为空")
    return out


def hot_kuaishou(limit: int) -> list[dict]:
    body = json.dumps({
        "operationName": "visionHotRank",
        "variables": {"page": "home"},
        "query": ("query visionHotRank($page: String) { visionHotRank(page: $page) { "
                  "result items { rank name hotValue iconUrl photoIds } } }"),
    }).encode("utf-8")
    st, raw = http("POST", "https://www.kuaishou.com/graphql", {
        "Content-Type": "application/json",
        "Referer": "https://www.kuaishou.com/?isHome=1",
        "Origin": "https://www.kuaishou.com",
    }, body)
    if st != 200:
        raise Unavailable(message=f"快手热榜返回 HTTP {st}")
    d = jload(raw)
    rows = (((d.get("data") or {}).get("visionHotRank") or {}).get("items")) or []
    out = []
    for idx, r in enumerate(rows[:limit], 1):
        name = clean(r.get("name"))
        if not name:
            continue
        ids = r.get("photoIds") or []
        url = (f"https://www.kuaishou.com/short-video/{ids[0]}" if ids else
               "https://www.kuaishou.com/search/video?searchKey=" + urllib.parse.quote(name))
        out.append(item(title=name, url=url, heat=r.get("hotValue")))
    if not out:
        raise Unavailable(message="快手热榜为空")
    return out


# ---------------- 平台直连搜索 ----------------

def _walk(node, key: str):
    """在任意嵌套 JSON 里收集指定 key 的 dict 值。"""
    if isinstance(node, dict):
        for k, v in node.items():
            if k == key and isinstance(v, dict):
                yield v
            yield from _walk(v, key)
    elif isinstance(node, list):
        for v in node:
            yield from _walk(v, key)


def search_youtube(q: str, limit: int) -> list[dict]:
    url = "https://www.youtube.com/results?" + urllib.parse.urlencode({"search_query": q, "hl": "en"})
    st, raw = http("GET", url, {"Accept-Language": "en-US,en;q=0.9"})
    if st != 200:
        raise Unavailable(message=f"YouTube 搜索返回 HTTP {st}")
    text = raw.decode("utf-8", "replace")
    m = re.search(r"var ytInitialData\s*=\s*(\{.*?\});\s*</script>", text, re.S)
    if not m:
        raise Unavailable(message="YouTube 页面结构变了，找不到 ytInitialData")
    try:
        data = json.loads(m.group(1))
    except ValueError as e:
        raise Unavailable(message="YouTube ytInitialData 解析失败") from e
    out: list[dict] = []
    for v in _walk(data, "videoRenderer"):
        vid = v.get("videoId")
        if not vid:
            continue
        title = "".join(r.get("text", "") for r in (v.get("title") or {}).get("runs") or [])
        owner = "".join(r.get("text", "") for r in (v.get("ownerText") or {}).get("runs") or [])
        out.append(item(
            title=title or vid,
            url=f"https://www.youtube.com/watch?v={vid}",
            text=(v.get("publishedTimeText") or {}).get("simpleText") or "",
            author=owner,
            published=(v.get("publishedTimeText") or {}).get("simpleText") or "",
            views=(v.get("viewCountText") or {}).get("simpleText") or "",
        ))
        if len(out) >= limit:
            break
    if not out:
        raise Unavailable(message="YouTube 无结果")
    return out


def search_reddit(q: str, limit: int) -> list[dict]:
    url = "https://api.pullpush.io/reddit/search/submission/?" + urllib.parse.urlencode(
        {"q": q, "size": max(limit * 2, 10)})
    st, raw = http("GET", url, {"Accept": "application/json"})
    if st == 429:
        raise Limited()
    if st != 200:
        raise Unavailable(message=f"reddit 检索返回 HTTP {st}")
    rows = (jload(raw).get("data") or []) if isinstance(jload(raw), dict) else []
    out = []
    for r in rows:
        title = clean(r.get("title"))
        link = r.get("permalink") or ""
        if not title or not link:
            continue
        out.append(item(
            title=title,
            url="https://www.reddit.com" + link if link.startswith("/") else link,
            text=r.get("selftext") or "",
            author=r.get("author") or "",
            score=r.get("score"),
            comments=r.get("num_comments"),
        ))
        if len(out) >= limit:
            break
    return out


def _weibo_cookie() -> str:
    form = urllib.parse.urlencode({
        "cb": "visitor_gray_callback",
        "fp": '{"os":"2","browser":"Chrome131,0,0,0","fonts":"undefined","screenInfo":"1440*900*24","plugins":""}',
    }).encode("utf-8")
    st, raw = http("POST", "https://visitor.passport.weibo.cn/visitor/genvisitor2",
                   {"Content-Type": "application/x-www-form-urlencoded", "Referer": "https://passport.weibo.com/"},
                   form, timeout=10)
    m = re.search(r'"tid"\s*:\s*"([^"]+)"', raw.decode("utf-8", "replace")) if st == 200 else None
    if not m:
        return ""
    inc = "https://passport.weibo.com/visitor/visitor?" + urllib.parse.urlencode({
        "a": "incarnate", "t": m.group(1), "w": "2", "c": "095", "gc": "",
        "cb": "cross_domain", "from": "weibo", "_rand": f"0.{random.randint(10**9, 10**10-1)}",
    })
    st2, raw2 = http("GET", inc, {"Referer": "https://passport.weibo.com/"}, timeout=10)
    t2 = raw2.decode("utf-8", "replace") if st2 == 200 else ""
    sub = re.search(r'"sub"\s*:\s*"([^"]+)"', t2)
    if not sub:
        return ""
    cookie = f"SUB={sub.group(1)}"
    subp = re.search(r'"subp"\s*:\s*"([^"]+)"', t2)
    if subp:
        cookie += f"; SUBP={subp.group(1)}"
    return cookie


def search_weibo(q: str, limit: int) -> list[dict]:
    cid = urllib.parse.quote(f"100103type=1&q={q}")
    url = f"https://m.weibo.cn/api/container/getIndex?containerid={cid}&page_type=searchall&page=1"
    headers = {"User-Agent": MOBILE_UA, "Referer": "https://m.weibo.cn/", "Accept": "application/json"}
    cookie = _weibo_cookie()
    if cookie:
        headers["Cookie"] = cookie
    st, raw = http("GET", url, headers)
    if st in (302, 403, 429):
        raise Limited()
    if st != 200:
        raise Unavailable(message=f"微博搜索返回 HTTP {st}")
    d = jload(raw)
    cards = (d.get("data") or {}).get("cards") if isinstance(d, dict) else None
    if not isinstance(cards, list):
        raise Unavailable(message="微博搜索没有返回 cards")
    out: list[dict] = []
    for card in cards:
        group = card.get("card_group") if isinstance(card.get("card_group"), list) else [card]
        for entry in group:
            mb = entry.get("mblog")
            if not isinstance(mb, dict):
                continue
            mid = str(mb.get("id") or mb.get("mid") or "")
            text = clean(mb.get("text"), 200)
            if not text:
                continue
            out.append(item(
                title=text,
                url=f"https://m.weibo.cn/detail/{mid}" if mid else "",
                text=text,
                author=(mb.get("user") or {}).get("screen_name") or "",
                published=mb.get("created_at") or "",
                likes=mb.get("attitudes_count"),
                comments=mb.get("comments_count"),
                shares=mb.get("reposts_count"),
            ))
            if len(out) >= limit:
                return out
    return out


# ---------------- anysearch 匿名索引 ----------------

def search_index(platform: str, q: str, limit: int) -> list[dict]:
    prefix = SITE_QUERY.get(platform, "")
    full = f"{prefix} {q}".strip()
    body = json.dumps({"query": full, "max_results": min(10, max(6, limit * 2))},
                      ensure_ascii=False).encode("utf-8")
    st, raw = http("POST", ANYSEARCH_URL, {"Content-Type": "application/json", "Accept": "application/json"}, body)
    if st in (402, 429):
        raise Limited(code="public_quota_exhausted", message="anysearch 匿名额度用尽或限流")
    if st != 200:
        raise Unavailable(message=f"anysearch 返回 HTTP {st}")
    d = jload(raw)
    if not isinstance(d, dict) or d.get("code") not in (0, "0"):
        raise Unavailable(message="anysearch 返回非 0 状态")
    rows = ((d.get("data") or {}).get("results")) or []
    out = []
    for r in rows:
        url = r.get("url") or ""
        if not isinstance(url, str):
            continue
        title = clean(r.get("title")) or clean(r.get("snippet"), 60)
        if not url or not title:
            continue
        out.append(item(
            title=title,
            url=url,
            text=r.get("snippet") or r.get("content") or "",
            published=r.get("published_at") or "",
        ))
        if len(out) >= limit:
            break
    return out


# ---------------- 入口 ----------------

NATIVE_SEARCH = {
    "weibo": search_weibo,
    "youtube": search_youtube,
    "reddit": search_reddit,
}

PLATFORMS = set(SITE_QUERY) | set(NATIVE_SEARCH)


def run_search(platform: str, query: str, limit: int) -> dict:
    if platform not in NATIVE_SEARCH and platform not in SITE_QUERY:
        return {"status": "failed", "items": [],
                "errors": [{"code": "unsupported", "message": f"不支持的平台：{platform}"}]}
    native = NATIVE_SEARCH.get(platform)
    if native is not None:
        try:
            items = native(query, limit)
            if items:
                return {"status": "ok", "items": items, "errors": []}
        except Limited as e:
            return {"status": "failed", "items": [], "errors": [{"code": e.code, "message": str(e)}]}
        except Exception:
            pass  # 直连失败就落到匿名索引兜底
    try:
        items = search_index(platform, query, limit)
        return {"status": "ok", "items": items, "errors": []}
    except (Limited, Unavailable) as e:
        return {"status": "failed", "items": [], "errors": [{"code": e.code, "message": str(e)}]}


def run_hot(platform: str, limit: int) -> dict:
    fn = {"weibo": hot_weibo, "douyin": hot_douyin, "kuaishou": hot_kuaishou}.get(platform)
    if fn is None:
        return {"status": "failed", "items": [], "errors": [{"code": "unsupported", "message": "未知热榜平台"}]}
    try:
        return {"status": "ok", "items": fn(limit), "errors": []}
    except (Limited, Unavailable) as e:
        return {"status": "failed", "items": [], "errors": [{"code": e.code, "message": str(e)}]}


def main() -> int:
    ap = argparse.ArgumentParser(description="d-reach 免费社媒通道")
    sub = ap.add_subparsers(dest="cmd", required=True)
    ph = sub.add_parser("hot")
    ph.add_argument("platform")
    ph.add_argument("--limit", type=int, default=8)
    ps = sub.add_parser("search")
    ps.add_argument("platform")
    ps.add_argument("query")
    ps.add_argument("--limit", type=int, default=6)
    args = ap.parse_args()

    if args.cmd == "hot":
        result = run_hot(args.platform, args.limit)
    else:
        if args.platform not in PLATFORMS:
            result = {"status": "failed", "items": [],
                      "errors": [{"code": "unsupported", "message": f"不支持的平台：{args.platform}"}]}
        else:
            result = run_search(args.platform, args.query, args.limit)
    json.dump(result, sys.stdout, ensure_ascii=False)
    sys.stdout.write("\n")
    return 0  # fanout 依 JSON 判状态，退出码恒 0


if __name__ == "__main__":
    raise SystemExit(main())
