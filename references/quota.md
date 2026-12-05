# 额度一览：每家给多少、怎么重置、超了往哪降级

> 数字口径：**2026-10-26 对官方定价页核实**。厂商改政策频繁，长期使用前建议自己再核一次。
>
> 记账实现在 `scripts/quota.py`；每次 `fanout.sh` 跑完还会调 `scripts/quota_probe.py`
> 去官方接口校准真实剩余（10 分钟内复用上次结果，不拖慢本轮）。

## 一、限额通道

| 通道 | 免费额度 | 重置规则 | 超限降级 |
| --- | --- | --- | --- |
| BrightData（MCP / Unlocker） | 5,000 requests / 月 | 月 | Jina → browser_use |
| Exa | $10 余额 / 月 ≈ 2,500 次 Lite search | 每月 1 日重置 | 百度千帆 → BrightData |
| LangSearch | 每日 token 额度（官方不给固定请求数，起始 5 RPS） | 00:00 UTC | cn.bing 已弃用 → BrightData |
| Firecrawl Free | 1,000 credits / 月（约 500 次 search 或 1,000 页抓取） | 月，不结转 | BrightData → Jina |
| Firecrawl Research Index | **论文端点完全免费，不耗 credits**（官方 Billing FAQ 明确） | — | — |
| Firecrawl Developer Index | 免 API key | — | — |
| 百度千帆搜索 | 400 / 日（**由独立技能 [baiduaisearchwithquota](https://github.com/Stan-Xia/zhisou-skill) 自己记账**，非本技能扣；不在本仓，需单独 clone） | 日 | BrightData → Exa |
| Jina Reader | 免 key 约 20 RPM；有 key 约 200 RPM（按 token 计） | 分钟级 | BrightData |
| TinyFish search / fetch | **$0/次**（30 搜/分、150 抓/分） | 分钟级 | — |
| Serper | 2,500 次（**一次性，不重置**） | 不重置 | 换 Exa / LangSearch |
| You.com | 100 次 / 日（免 key MCP） | 日 | 千帆 → Brave |
| AnySearch | 1,000 次 / 日 | 日 | 千帆 → Brave |
| Brave Search | 免费档有速率限制（1 请求/秒） | 秒级 | 千帆 → Serper |

## 二、免 Key 不限量（不记账）

`gh` / `yt-dlp` / DeepWiki / StackExchange / HN / OpenAlex / Crossref / 掘金 / SegmentFault /
Wikipedia / Tavily keyless / Parallel keyless。

这些是深挖的主力 —— 不消耗额度，所以 `--deep` 档才敢一次铺开 27 条。

## 三、30% 裕度

日线与月线都按上限的 **70%** 设线（`D_REACH_RESERVE` 可调）。过线只提示不阻断，
剩下 30% 留给突发任务。占用一次的动作语义：

```bash
python3 scripts/quota.py use brightdata
# exit 0 = 正常
# exit 2 = 已过裕度线（仍记账）
# exit 1 = 越免费线（不记账，调用方应放弃该通道）
```

## 四、官方额度校准

能查到真实剩余的只有两家：

| 服务 | 接口 |
| --- | --- |
| Firecrawl | `GET /v2/team/credit-usage` |
| TinyFish | MCP `get_wallet` |

BrightData 需要 token 具备 account 读权限；Exa / Jina / LangSearch 没有公开额度接口 ——
这些继续用本地计数兜底。

```bash
python3 scripts/quota_probe.py          # 校准并写入 quota.json 的 _official 段
python3 scripts/quota_probe.py --quiet  # fanout.sh 自动调用时的静默模式
python3 scripts/quota.py budget         # 看校准后的剩余
```

## 五、密钥申请入口

| 变量 | 申请地址 |
| --- | --- |
| `LANGSEARCH_API_KEY` | langsearch.com/dashboard |
| `EXA_API_KEY` | dashboard.exa.ai |
| `FIRECRAWL_API_KEY` | firecrawl.dev |
| `BRIGHTDATA_APITOKEN` | brightdata.com |
| `TINYFISH_API_KEY` | agent.tinyfish.ai/api-keys |
| `BAIDU_API_KEY` | qianfan.console.baidu.com |
| `JINA_API_KEY` | jina.ai（仅手打时用，fanout 不读） |

完整密钥清单（含登录态、官方 MCP 接入）见 [`../install-readme.md`](../install-readme.md#4-密钥清单按需填全部可选)。
