# d-reach 慢轮调查（p90 ≈ 125s）

> 结论先行：**125s 那批慢轮不是「很多通道一起慢」，而是 You.com 免 key MCP 的三步握手串行各卡 ~41s**（3 × 41 ≈ 123s）。
> 已由 d5d6542 给 `mcp_call.py` 加外层 `timeout 25` 压住（该 commit 之后 8 轮实测 0.7–25.7s，无一慢轮），
> 代价是 You.com 现在基本每轮都判超时失败。本文件只做诊断，**没有实现任何修法**。

数据来源：`~/.agent-reach/history.jsonl`（最近 200 轮，2026-11-25 → 2026-12-04，只读）、
`~/.agent-reach/rounds/*.md`（只读），以及 3 次临时打点实跑（打点代码已撤除，未提交）。

---

## 1. 慢轮画像（history 200 轮）

| 指标 | 值 |
|---|---|
| p50 / p90 / p95 / max | 6.1s / 125.2s / 126.8s / 132.5s |
| > 60s 的轮次 | 26 / 200（13%） |
| > 120s 的轮次 | 25 |
| ≤ 10s 的轮次 | 162 |
| 慢轮里 `on` 为空（base 全量） | 24 / 26 |
| 慢轮全部来自 `source=pi:*`（插件） | 26 / 26 |
| 慢轮耗时中位数 | 126.5s（**高度聚集在 125–129s**） |

「聚集在 125–129s」是本次调查最关键的线索：这不是长尾抖动，而是一个**固定成本的阻塞**。

### 1.1 先排除一个测量陷阱

`scripts/fanout.sh:789` 的 `D_REACH_T0` 默认值是在 `wait` **之后**才赋的：

```bash
wait
[ -n "${D_REACH_T0:-}" ] || D_REACH_T0=$(date +%s)
```

- 插件（`plugin/index.ts:671`）在 spawn 前注入 `D_REACH_T0`，所以 **pi 行的 `secs` 是真实墙钟**；
- 纯 CLI 调用没人注入，`secs` 只剩「渲染 + 写历史」的耗时 —— 这就是 CLI 行普遍 0.1–1.1s 的原因。

**因此：CLI 行的 secs 不能用来评估通道耗时；本报告的耗时分析只采信 pi 行和实测打点。**
（这也是一个待修的口径 bug，见 §5 建议 E。）

### 1.2 慢轮与 You.com 的相关性是 100%

| 分组 | 慢轮(>60s) | 快轮(≤60s) |
|---|---|---|
| pi 行且 `youcom=ok` | **25** | 1 |
| pi 行且 `youcom` 不在本轮结果里 | **0** | 133 |
| pi 行且 `youcom=fail` | 1 | 1 |

25 个慢轮里 You.com 全部是 `ok`（拿到了结果，只是很晚）。反过来，没有 You.com 的 pi 轮次一个都不慢。
同期 `parallel=ok 25/26`、`tf=ok 25/26`、`qianfan=ok 24/26` —— 主流通道在慢轮里都是正常的，
所以「某路失败拖慢整轮」的猜想不成立。

### 1.3 慢轮里的失败分布（不是主因，但是噪声源）

| 通道 | fail | skip | 备注 |
|---|---|---|---|
| `se` / `hn` / `crossref` | 0 | 15 / 15 / 15 | 中文 query 主动跳过，设计行为，不计故障 |
| `xhs` | 13 | 8 | 小红书 CLI 登录态/风控，22s 上限 |
| `tavily` | 6 | 3 | keyless 429 |
| `bili` | 0 | 5 | 冷却/无结果 |
| `brave` / `gh` | 2 / 2 | 2 / 2 | 限流 / 中文跳过 |
| `zhihu`/`zhihuall`/`oalex`/`youcom`/`fcdev`/`fcs` | 各 1 | — | 零星 |

这些加起来解释不了 125s：它们各自的单路上限都 ≤ 25s，且都在并发里跑。

---

## 2. 根因复现：You.com MCP 握手 3 × ~41s

`scripts/mcp_call.py` 的 `TIMEOUT = 40` 是**每个 HTTP 请求**的上限，不是整次调用的预算；
而一次 MCP 调用要串行发 3 个请求（`initialize` → `notifications/initialized` → `tools/call`）。

直接计时复现（2026-12-04，本机，单次正常搜索请求）：

```
$ python3 mc_time.py "https://api.you.com/mcp?profile=free" you-search '{"query":"rust tokio","count":3}'
  initialize: 41.2s ok 4189b
  notifications/initialized: 40.4s ok 0b
  tools/call: 41.5s ok 76280b
real 2m3.230s
```

- 每一步都恰好卡到 40s 客户端超时附近才返回 —— 服务端把连接挂住，直到客户端 `timeout=40` 触发前后才吐数据。
- 三步串行 ⇒ **理论最坏 3 × 40 = 120s**，实测 123.1s，与 history 里 125–129s 的聚集完全对上。
- 同一时刻 Parallel MCP 只有 `2.0 + 0.7 + 2.3 = 5.0s`（同一份 `mcp_call.py` 代码），
  说明问题在 **You.com 网关侧**，不是客户端实现。

时间线印证：

| 时间 | 事件 |
|---|---|
| ≤ 2026-12-04 01:02 | `f_youcom` 直接 `python3 mcp_call.py ...`，无外层封顶 → 慢轮 125–129s |
| 2026-12-04 01:04 | d5d6542 给 `f_parallel`/`f_youcom` 加 `timeout 25`（注释里写的正是「2026-12-04 实测 126s」） |
| 2026-12-04 01:04 之后 | 8 轮实测 0.7 / 1.0 / 1.0 / 4.5 / 4.5 / 5.6 / 5.8 / 25.7s，**慢轮消失** |
| 同期 | `channels.json` 里 `youcom` 变成 `code=timeout, streak_fail=3`，`last_err`：「urllib 握手 3 次各 ~15s 后空结果（curl 同一端点 3.8s 正常）」 |

即：**125s 已经被止血，但 You.com 这一路从「慢」变成「废」**。修法应解决握手本身，而不是靠封顶。

---

## 3. 每路理论上限 vs 实测耗时

理论值取脚本里显式的单路上限；实测取 3 次临时打点 base 全量（打点位置 `launch()`，已撤除）。

| 通道 | 单路上限（代码位置） | 理论最坏 | 实测 r1 / r2 / r3 (ms) | 实测最大 |
|---|---|---|---|---|
| `youcom` | 外层 `timeout 25`（fanout.sh:556），内层 `mcp_call.py TIMEOUT=40` ×3 | **25s（封顶后）/ 120s（封顶前）** | 25177 / 25324 / — | **25324** |
| `qianfan` | `run_command_with_timeout 50`（:415） | 50s | 6143 / 8172 / 7108 | 8172 |
| `wiki` | 7 次串行 `--max-time 12`（:671,683,705,714,725） | **84s** | 4455 / 7492 / 6711 | 7492 |
| `tf` | 3 次 `urlopen timeout=30`（:471） | **90s** | 5140 / 3892 / — | 5140 |
| `parallel` | 外层 `timeout 25`（:544） | 25s | 3765 / 5638 / — | 5638 |
| `fcs` | `--max-time 25`（:638） | 25s | 5063 / 2746 / — | 5063 |
| `serper` | `--max-time 20`（:520） | 20s | 4544 / 3866 / — | 4544 |
| `xhs` | `timeout 22`（:310） | 22s | 3014 / 3032 / 4686 | 4686 |
| `fcdev` | `--max-time 18`（:405/409） | 18s | 3784 / 2676 / 4109 | 4109 |
| `crossref` | `--max-time 12`（:390） | 12s | 3992 / 3439 / 2000 | 3992 |
| `tavily` | `--max-time 20`（:529） | 20s | 2638 / 3320 / — | 3320 |
| `anysearch` | `--max-time 22`（:573/577） | 22s | 3264 / 1373 / — | 3264 |
| `bili` | `timeout 22` + 兜底 `timeout 15`（:340/344） | **37s** | 1311 / 1485 / 2408 | 2408 |
| `se` | `--max-time 15`（:360） | 15s | 783 / 1077 / 2364 | 2364 |
| `jj` | `--max-time 12`（:375） | 12s | 1661 / 2320 / 1756 | 2320 |
| `hn` | `--max-time 12`（:371） | 12s | 2020 / 963 / 1523 | 2020 |
| `oalex` | `--max-time 12`（:381） | 12s | 1856 / 1354 / 1521 | 1856 |
| `gh` | `--max-time 12`（:261） | 12s | 1777 / 1529 / 1161 | 1777 |
| `brave` | `--max-time 20`（:624） | 20s | 1733 / 1939 / — | 1939 |
| `zhihuall` | `--max-time 20`（:593） | 20s | 1054 / 1005 / 1387 | 1387 |
| `zhihu` | `--max-time 20`（:585） | 20s | 980 / 857 / 1052 | 1052 |
| `segfault` | `--max-time 20`（:397） | 20s | 592 / 683 / 911 | 911 |
| `zhida` | `--max-time 45`（:610） | 45s | — | 未打点（该轮无 key/未跑） |
| `zhihuhot` | `--max-time 15`（:601） | 15s | — | 同上 |
| `langsearch` | `--max-time 30`（:489） | 30s | — | 未打点 |
| `exa` | `--max-time 20`（:497） | 20s | — | 未打点 |
| `fcres` | `--max-time 20`（:513） | 20s | — | 未打点 |
| `quota_probe` | `TIMEOUT=12` × 线程池 + `load_key` 8s | ~20s | 测试用 `D_REACH_SKIP_PROBE=1` 关闭 | — |

打点口径说明：
- r1 = `"best AI coding agent 2026"`，墙钟 **25.582s**；
- r2 = `"ntfy self-hosted push notification setup"`，墙钟 **25.748s**；
- r3 = 带 `--zh/--en` 双查，墙钟 **26.047s**；
- r3 的双查通道（`tf/serper/tavily/parallel/youcom/anysearch/fcs/brave/exa/langsearch`）走的是
  `launch()` 里 `BILINGUAL` 分支的子 shell，打点包在外层拿不到它们的耗时，故 r3 缺这些值（用 r1/r2 补）。

### 3.1 关键观察

1. **整轮墙钟 ≈ max(单路) + 常数**，不是 sum：所有通道并发，渲染约 0.5–1s。
2. 三次实测墙钟都是 **25.6s 左右，正好等于 You.com 的外层 25s 封顶** —— 也就是说封顶之后，
   整轮时长已经被「最慢的那一路」钉死，而不是被 p90 的 125s。
3. **理论最坏耗时排序**（当前代码，未封顶的）：`tf 90s` > `wiki 84s` > `qianfan 50s` >
   `zhida 45s` > `bili 37s` > `langsearch 30s` > `fcs/parallel/youcom 25s`。
   其中 `tf` 和 `wiki` 的上限远大于它们实测值（5.1s / 7.5s），是下一批「偶发慢轮」的候选。
4. 只有 `qianfan`（8.2s）、`wiki`（7.5s）、`tf`（5.1s）实测超过 5s；
   其余都在 5s 内 —— 与「base 全量本身只要 ~8s（去掉 youcom）」一致。

---

## 4. 慢轮主因排名

| # | 主因 | 证据 | 贡献 |
|---|---|---|---|
| 1 | **You.com MCP 三步握手各 ~41s**（`mcp_call.py` 只有单请求 40s 超时，无总预算） | 复现 41.2+40.4+41.5=123.1s；25/25 慢轮 youcom=ok；0/133 无 youcom 轮次慢 | **~120s / 125s** |
| 2 | `tf` 名义 3×30s=90s 无外层封顶（`fanout.sh:456-482`） | 实测仅 5.1s，但历史慢轮里 `tf` 均为 ok；上限高、尚未爆 | 潜在，未观测到 |
| 3 | `wiki` 最多 7 次串行 12s = 84s（`fanout.sh:660-733`） | 实测 4.4–7.5s；串行结构在 DNS/网络抖动时会叠加 | 潜在，未观测到 |
| 4 | `qianfan` 50s 上限（子进程整段） | 实测 6.1–8.2s，是第二慢的通道 | 潜在 |
| 5 | `xhs`（22s）+ `tavily`（20s）失败重试/等待 | 慢轮里 xhs fail 13、tavily fail 6；但两者都在 22s 内收尾 | 噪声，≤22s |

结论：**p90=125s 完全由 #1 解释**；#2–#4 是「还没踩到」的结构性风险，而不是已发生的慢轮原因。

---

## 5. 建议的修法（本次不实现）

**A. 整轮总时限（收益最大）**
在 `launch()` 之外加一个全局 deadline（例如 40–60s）：到点后不再等剩余子进程，
把已落盘的结果直接进渲染。实现上可以 `wait -n` 轮询 + `kill` 未完成进程组，
并在汇总行标注「N 路超时未计入」。这样即使某路卡死，整轮也有硬上界。

**B. 单路收紧**
- `tf`：3 次 `urlopen(timeout=30)` → 外层 `timeout 25`（与 parallel/youcom 一致），或把 30 降到 10。
- `wiki`：7 次串行请求 → 先并行发 4 个 opensearch/list=search，命中即停；或每次 6s。
- `qianfan`：50s → 25s（实测 ≤8.2s，50s 纯属浪费）。
- `zhida`：45s → 20s（AI 摘要，非来源）。
- `langsearch`：30s → 20s。

**C. 握手复用**
`mcp_call.py` 目前每次调用都重新 `initialize`。若同一轮里同一 endpoint 要打多次（中英双查就是 2 次），
应缓存 `Mcp-Session-Id` 复用会话，把 3 步降成 1 步（tools/call）。
对 You.com 而言更该验证：**能否跳过 `initialize` 直接 `tools/call`**（该网关是无状态免费档）。
另外 `mcp_call.py` 应支持总预算参数（如 `--budget 15`），让每个请求的 timeout 取 `min(剩余, 单步上限)`，
而不是三次各 40s。

**D. 失败快速放弃**
You.com 现在的表现是「每轮必超时 25s」。既然它已经把 `streak_fail` 推到 3，
应让它进入现有退避阶梯（`channels.json` 已有机制），避免每轮白等 25s。

**E. 修测量口径**
`D_REACH_T0` 的默认赋值应移到 `launch` 之前（`wait` 之前），否则 CLI 行的 `history.secs` 永远是渲染耗时，
既误导 p90 统计，也让「哪路慢」无法从历史里回看。

**F. 给 history 加逐路耗时**
把每路的耗时（本次打点用的那套）作为 `results[].ms` 正式写进 `history.jsonl`，
以后不需要临时改脚本就能做慢轮归因。

---

## 附：本次实测原始数据

```
r1 "best AI coding agent 2026"                    墙钟 25.582s
youcom=25177 qianfan=6143 tf=5140 fcs=5063 serper=4544 wiki=4455 crossref=3992
fcdev=3784 parallel=3765 anysearch=3264 xhs=3014 tavily=2638 hn=2020 oalex=1856
gh=1777 brave=1733 jj=1661 bili=1311 zhihuall=1054 zhihu=980 se=783 segfault=592
失败：youcom 超时、xhs CLI 退出码 1

r2 "ntfy self-hosted push notification setup"     墙钟 25.748s
youcom=25324 qianfan=8172 wiki=7492 parallel=5638 tf=3892 serper=3866 crossref=3439
tavily=3320 xhs=3032 fcs=2746 fcdev=2676 jj=2320 brave=1939 gh=1529 bili=1485
anysearch=1373 oalex=1354 se=1077 zhihuall=1005 hn=963 zhihu=857 segfault=683

r3 中英双查（--zh/--en）                           墙钟 26.047s
qianfan=7108 wiki=6711 xhs=4686 fcdev=4109 bili=2408 se=2364 crossref=2000
jj=1756 hn=1523 oalex=1521 zhihuall=1387 gh=1161 zhihu=1052 segfault=911
（双查通道打点缺失，见 §3 口径说明）
```
