# 检索性能冲刺 · 简报（2026-12-12）

## 口径

一次 `d_reach` 检索 = 从工具调用开始，到**全部通道合并完、返回结果**为止（= `execute()` 墙钟）。
不接受「先回一部分结果」这类改返回节奏的做法。

## 目标

真实检索端到端 p75 降一半。

用户给的现状（`~/.agent-reach/history.jsonl`，12-06 之后 81 条）：p50 7.2s / p75 11.1s / p95 16.3s。
本次基线复核后按 deep/非 deep 拆开：deep=1（18 条）p50 12.3 / p75 16.3；deep=0（63 条）p50 6.9 / p75 10.0。

## 硬约束

- **不动慢尾巴**：`wait_stragglers` 15s 软超时、连败熔断、通道集合都不改。
- 不改：工具入参与返回结构、缓存键语义、计费/额度口径、中英双语每通道各查一遍的行为。
- 护栏先绿后改、改完再绿。
- 检索预算 ≤ 40 次真实检索，优先免费底座（tf/parallel/anysearch/tavily），每轮间隔 ≥ 3s。
- 状态路径全部用 `D_REACH_*` 隔离到临时目录，不污染 `~/.agent-reach/`（例外见报告「额度消耗」一节）。

## 已知前提

- GitHub 通道 401 已修（`~/.config/agents/env` 的 `GITHUB_TOKEN` 换成有效 token），基线在这之后测。
- 另一个子 agent 正在同一仓库改 `d_reach_fetch`（`fetchUrl`/`viaPlaywright`/`viaLightpanda`、fetch 工具描述）。本次不碰那些区域，也不整仓 stash/checkout/reset。

## 交付

`perf/2026-12-12-search/`：本简报、`基线.md`、`实验日志.md`、`报告.md`、`bench.mjs`（测速台）、`runs/`（原始样本）。
