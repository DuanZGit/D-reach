# d-reach

<p align="center"><a href="./README.zh-CN.md">中文</a> | <strong>English</strong></p>

<p align="center"><img src="https://raw.githubusercontent.com/DuanZGit/D-reach/master/docs/covers/d-reach.png" alt="d-reach cover" width="880"></p>

<p align="center"><strong>One question, <code><!-- AUTO:channels -->45<!-- /AUTO:channels --></code> channels at once</strong><br><sub>Bilingual query rewriting · cross-source dedupe · quota accounting · SSRF guard · 15-minute cache</sub></p>

<p align="center">
<a href="https://www.npmjs.com/package/@duanz/pi-d-reach"><img src="https://img.shields.io/npm/v/@duanz%2Fpi-d-reach.svg?style=flat-square" alt="npm"></a>
<a href="https://github.com/DuanZGit/D-reach/blob/master/LICENSE"><img src="https://img.shields.io/npm/l/@duanz%2Fpi-d-reach.svg?style=flat-square" alt="license"></a>
<a href="https://github.com/DuanZGit/D-reach"><img src="https://img.shields.io/badge/GitHub-DuanZGit%2FD--reach-181717?style=flat-square&logo=github" alt="GitHub"></a>
<img src="https://img.shields.io/badge/pi-extension%20%2B%20skill-34d399?style=flat-square" alt="pi extension + skill">
<img src="https://img.shields.io/badge/node-%E2%89%A520-339933?style=flat-square&logo=node.js&logoColor=white" alt="node">
</p>

<p align="center">
<code>pi install npm:@duanz/pi-d-reach</code>
</p>

<p align="center"><sub>Currently <code><!-- AUTO:version -->1.1.5<!-- /AUTO:version --></code> · <code><!-- AUTO:tools -->5<!-- /AUTO:tools --></code> tools · updated <!-- AUTO:updated -->2026-12-30<!-- /AUTO:updated --> · <a href="./CHANGELOG.md">Changelog</a></sub></p>

---

## The problem

No single search engine is good at everything:

- Chinese long-tail content only lives in Chinese indexes; primary English sources only in Western ones
- Papers, GitHub repos, error debugging, and video transcripts each have their own door
- Free tiers are finite — one careless fan-out can burn a month of quota
- Scraped page text is mostly navigation chrome, so the model reads a lot and learns little

d-reach arranges <!-- AUTO:channels -->45<!-- /AUTO:channels --> channels into a routing table: pick routes by query shape, run them
concurrently, dedupe across sources, and keep quota, caching, and private-network blocking
in one layer. You ask the question; the plumbing is not your job.

## Quick start

```bash
# Works out of the box — keyless channels cover everyday search
pi install npm:@duanz/pi-d-reach

# Or as a skill (readable by any harness)
git clone https://github.com/DuanZGit/D-reach.git ~/.agents/skills/d-reach
bash ~/.agents/skills/d-reach/scripts/fanout.sh --list
```

Run a round from the shell:

```bash
bash scripts/fanout.sh "ollama vs vllm"          # default tier
bash scripts/fanout.sh "ollama vs vllm" --deep   # adds papers, semantic, recency channels
```

### Zero-key channels

These work without any API key; the rest degrade to "not configured" and are skipped.

| Channel | What it does | Limit |
| --- | --- | --- |
| `gh`, `se`, `hn`, `jj`, `segfault` | GitHub / StackExchange / Hacker News / Juejin / SegmentFault | Keyless; `gh` 10 req/min, the rest unmetered |
| `fcdev` | Firecrawl Developer Index | Keyless IP quota; a key switches to credits |
| `oalex`, `crossref` | OpenAlex / Crossref academic metadata | Unmetered |
| `wiki` | Wikipedia concepts and people | Unmetered |
| `tavily`, `parallel` | Web search with excerpts | Keyless; rate-limited per IP (Tavily ~30 req/IP, then 429) |
| `youcom` | You.com web search | Keyless 100 req/day |
| `anysearch` | Web search plus 20+ vertical indexes | Keyless shared 1,000 req/day |
| `keenable` | Semantic index | Public endpoint, IP rate-limited |
| `xhs`, `bili` | Xiaohongshu / Bilibili | Need the local CLI and login state |
| deep social routes | Weibo, Douyin, Kuaishou, WeChat, YouTube, Reddit, X, TikTok, LinkedIn, Instagram, Facebook, Threads and hot lists | Public endpoints, no account or key |

## Five tools

Installed as a pi extension, no need to read SKILL.md first:

| Tool | What it does | Key args |
| --- | --- | --- |
| `d_reach` | Concurrent search, cross-source dedupe | `query`, `profile`(auto/quick/base/deep), `channels`, `detail` |
| `d_reach_fetch` | Fetch one URL through a 9-tier fallback | `url`, `max_chars`, `find` (search stored full text), `id` (paging) |
| `d_reach_quota` | Quota and channel health | `refresh=true` also runs official calibration |
| `d_reach_social` | Bilibili / Xiaohongshu / Twitter(X) login state, search, and fxtwitter post/article fetch | `platform`, `query` |
| `d_reach_decide` | Typed verdicts grounded in web evidence | `state`, `questions`(choice/score/noul) |

`d_reach_fetch` fallback chain: WeChat direct → cookie injection → curl →
TinyFish → Parallel → Jina Reader → markdown.new → BrightData → archive.today.
Local browser rendering (Lightpanda / Chromium) lives in the browser stack (`browser read` / `browser render`); `d_reach_fetch` is the external fallback.
The free tiers come first, paid ones last, and failures are classified
(network / anti-bot / paywall / login wall) so you know whether retrying helps.

## Tiered routing

`profile` decides how wide a round spreads:

| Tier | Behavior | When |
| --- | --- | --- |
| `auto` (default) | Health-ranked base (≤5) plus 0–2 model-picked categories | Almost always |
| `quick` | Fixed three routes: `qianfan + fcdev + tf` | Known-broad query, want speed |
| `base` | Base routes in the allowlist (<!-- AUTO:base -->23<!-- /AUTO:base --> total) | Research, cross-verification |
| `deep` | Base plus deep routes (<!-- AUTO:deep -->45<!-- /AUTO:deep --> total) | Deep dives, primary sources, papers |

How `auto` works (SearXNG-style category → engine groups): the base is picked each round from the free pool
`tf + anysearch + keenable + qianfan + parallel + tavily` by recent 60-round success rate (suspended or
< 0.5 success-rate channels drop out), up to 5 routes, queried in Chinese and English. The model picks 0–2
categories (`tech` / `academic` / `community` / `news` / `social` / `reference`) which expand into concrete
channels (≤4 per category, ≤6 total). If the model cannot decide, a regex fallback applies in the
order repo → academic → reviews → local → comparison → recency → docs → concept → debugging. Explicit
`channels` also accepts category names (e.g. `tech,academic`).

Which channels are on is controlled by the allowlist in `~/.agent-reach/fanout-defaults.json`;
see [`fanout-defaults.example.json`](https://github.com/DuanZGit/D-reach/blob/master/fanout-defaults.example.json). Disable a channel by
editing config, not scripts.

## Channels

<!-- AUTO:channels -->45<!-- /AUTO:channels --> channels in four groups. Per-channel strengths and
weaknesses are documented in [`references/channels.md`](https://github.com/DuanZGit/D-reach/blob/master/references/channels.md).

| Group | Channels |
| --- | --- |
| General search | Baidu Qianfan, TinyFish, Brave, Serper, Tavily, Parallel, You.com, AnySearch, Firecrawl Search, Exa, LangSearch |
| Technical primary sources | GitHub, StackExchange, Hacker News, Firecrawl Developer Index, Juejin, SegmentFault |
| Academic | OpenAlex, Crossref, Firecrawl Research Index |
| Community and vertical | Xiaohongshu, Bilibili, Zhihu (site / web / hot / direct answer), Wikipedia |

The nine-tier fetch fallback (TinyFish, Parallel, Jina Reader, BrightData, markdown.new,
archive.today and others) lives inside `d_reach_fetch` and is not one of these
<!-- AUTO:channels -->45<!-- /AUTO:channels --> search routes.

## Quota

Free tiers are finite. d-reach keeps accounts, warns past 70% of the line, and records real
consumption into `~/.agent-reach/quota.json`. The full quota table (how much each gives, reset
rules, downgrade paths) is in [`references/quota.md`](https://github.com/DuanZGit/D-reach/blob/master/references/quota.md).

```bash
python3 scripts/quota.py budget      # how much room is left (do this first)
python3 scripts/quota.py status      # raw counters
python3 scripts/quota_probe.py       # calibrate against official endpoints
```

Unmetered free channels (GitHub, StackExchange, HN, OpenAlex, Crossref, Juejin, SegmentFault,
Wikipedia, TinyFish search/fetch) carry the deep dives — they are rate-limited but consume no
monthly quota.

## Security

- Keys come only from environment variables or `~/.config/agents/env`. Nothing is hardcoded,
  nothing is written into markdown, and this repo carries no credentials.
- `scripts/load_key.sh` is the single entry point, resolving
  `$ENV → ~/.config/agents/env → <skill dir>/.env`; when missing it prints name / signup URL /
  how to write it / fallback, and never echoes the value.
- The fetch layer rejects loopback and private addresses by default and re-checks every redirect
  hop. `allow_private=true` opens only local channels; private URLs never reach a third party.
- Page text is wrapped in explicit external-content boundaries, so instructions inside a page
  are not executed as instructions.

Key list, login state, and official MCP endpoints: [`install-readme.md`](https://github.com/DuanZGit/D-reach/blob/master/install-readme.md#4-密钥清单按需填全部可选).

## Docs

| File | Contents |
| --- | --- |
| [`SKILL.md`](https://github.com/DuanZGit/D-reach/blob/master/SKILL.md) | Full routing table, research discipline, query rewriting |
| [`install-readme.md`](https://github.com/DuanZGit/D-reach/blob/master/install-readme.md) | Install, system deps, keys, official MCP access |
| [`references/channels.md`](https://github.com/DuanZGit/D-reach/blob/master/references/channels.md) | Capability boundaries per channel |
| [`references/search.md`](https://github.com/DuanZGit/D-reach/blob/master/references/search.md) | REST examples and parameters |
| [`references/scrape.md`](https://github.com/DuanZGit/D-reach/blob/master/references/scrape.md) | Fallback chain and anti-bot notes |
| [`references/social.md`](https://github.com/DuanZGit/D-reach/blob/master/references/social.md) | Social channels and login state |
| [`references/video.md`](https://github.com/DuanZGit/D-reach/blob/master/references/video.md) | Video transcripts and understanding |
| [`references/quota.md`](https://github.com/DuanZGit/D-reach/blob/master/references/quota.md) | Full quota table and downgrade paths |
| [`CHANGELOG.md`](https://github.com/DuanZGit/D-reach/blob/master/CHANGELOG.md) | What changed in each release |

## Credits

Built on the routing and tooling of the open-source
[Agent-Reach](https://github.com/Panniantong/Agent-Reach). Xiaohongshu goes through the
domestic `xhs` CLI; OpenCLI is only used by optional adapters.

## License

MIT © DuanZ
