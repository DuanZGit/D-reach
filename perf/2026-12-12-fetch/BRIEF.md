# BRIEF：d_reach_fetch 加 Lightpanda 档（2026-12-12）

## 核心操作
`d_reach_fetch(url)` 一次调用 → 拿到通过 `judge()` 的正文。测的起点是 `tool.execute`
进入，终点是 `execute` 返回且 `details.via` 存在；不是「返回了任何字节」。

## 目标
会走到渲染档的页面，p75 从基线降一半（≥50%）。上线条件：护栏全绿 + 配对测量确实变快。

## 改法
在 `plugin/index.ts` 的 `fetchUrl()` 里，curl 直连之后、Playwright 之前插入
`viaLightpanda` 一档：

- Lightpanda 不达标（空/风控/404/过短）→ 照旧降级到 Playwright，十档语义不丢，变十一档。
- 空输出允许重试一次；风控页不重试。
- 语义树 `semantic_tree_text` 要清洗成纯文本再交给 `judge()`（剥行号、`[i]`、角色名）。
- Lightpanda 属本机档 → 进 `LOCAL_STAGES`；`allow_private=false` 时内网目标不进本机档；
  浏览器跟随后 finalUrl 变更同样过 `inspectHopUrl`。
- `EC_HOSTS`（电商域名）分支不加 Lightpanda。
- 工具描述「十档降级」→「十一档」；SKILL.md / README.md / references/scrape.md 同步。

## 不动
工具入参与返回结构、SSRF/allow_private 语义、检索链路（`scripts/fanout.sh`、
`rewriteQuery`）——另一位 agent 正在改那块。

## 环境
- 仓库 `/home/duanz/projects/d-reach`，HEAD `25b923f`（1.0.4 发版点）。
- Lightpanda 1.0.8：`/home/duanz/.local/bin/lightpanda`，命令
  `lightpanda fetch --dump semantic_tree_text --wait-ms 2000 --json URL`。
- `--dump markdown` 会静默 0 字节、退出码 0 → 禁用；一次多 URL 不可靠 → 只传一个。
- 基线插件副本：`/tmp/dreach-base/plugin/`（`git archive HEAD plugin` 解出）。

## 测量协议（huashu-flash）
- 冷缓存：每次 `fresh=true`，每轮清死档记录；HOST/cache/store 全隔离到 mkdtemp。
- URL 集：`bench/urls.json`，8 个用户指定 + 3 个补充（知乎问题页 / 36kr / Product Hunt）。
- 配对：`bench/paired.mjs`，A/B 交替，偶数轮 A→B、奇数轮 B→A，≥10 轮。
- 报告 p50/p75/p95 与 RSS，不用平均数。
- 站点礼貌：同 host 间隔 ≥2s，单站总请求 ≤30。

## 护栏
1. `node test/integration.mjs`（新增 14–18：空输出兜底 / 风控不重试 / 达标直用 /
   内网不调本机档 / finalUrl 跳内网被拦 + 清洗断言）
2. `bash scripts/smoke.sh`
3. `python3 perf/bench/ratchet.py --http … --pipeline …`
4. `python3 perf/bench/ratchet.py --fetch perf/2026-12-12-fetch/raw/paired.json`