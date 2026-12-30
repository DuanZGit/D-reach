# d-reach

<p align="center"><strong>中文</strong> | <a href="./README.md">English</a></p>

<p align="center"><img src="https://raw.githubusercontent.com/DuanZGit/D-reach/master/docs/covers/d-reach.png" alt="d-reach cover" width="880"></p>

<p align="center"><strong>一次提问，<code><!-- AUTO:channels -->45<!-- /AUTO:channels --></code> 条通道同时出发</strong><br><sub>中英双语改写 · 跨源去重合并 · 额度记账 · SSRF 防护 · 15 分钟缓存</sub></p>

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

<p align="center"><sub>当前 <code><!-- AUTO:version -->1.1.5<!-- /AUTO:version --></code> · <code><!-- AUTO:tools -->5<!-- /AUTO:tools --></code> 个工具 · 更新于 <!-- AUTO:updated -->2026-12-30<!-- /AUTO:updated --> · <a href="./CHANGELOG.md">更新日志</a></sub></p>

---

## 它解决什么

搜索这件事，单家做不好：

- 中文长尾只有国内索引有，英文一手源只有境外索引有
- 论文、GitHub 仓库、报错排障、视频字幕，各有各的入口
- 免费额度是有限的，闷头并发一轮就把一个月的量烧掉
- 网页正文抓回来一堆导航栏，模型读完也找不到答案

d-reach 把 <!-- AUTO:channels -->45<!-- /AUTO:channels --> 条通道排成一张路由表，按问题特征自动选路、并发跑完、跨源去重，
再把额度、缓存、私网拦截这些脏活收在一层里。你是问问题，不是管管道。

## 30 秒上手

```bash
# 装好就能用，不用配 key（免 key 通道已经够日常检索）
pi install npm:@duanz/pi-d-reach

# 或者当技能用（任何 harness 都能读）
git clone https://github.com/DuanZGit/D-reach.git ~/.agents/skills/d-reach
bash ~/.agents/skills/d-reach/scripts/fanout.sh --list
```

命令行直接跑一轮：

```bash
bash scripts/fanout.sh "ollama vs vllm"          # 默认档：按正向清单并发
bash scripts/fanout.sh "ollama vs vllm" --deep   # 深调研：加论文/语义/时效通道
```

### 零 Key 可用通道

下面这些通道不配任何 API key 也能跑；其余通道未配置时标记跳过，不影响本轮。

| 通道 | 干什么 | 限制 |
| --- | --- | --- |
| `gh`、`se`、`hn`、`jj`、`segfault` | GitHub / StackExchange / Hacker News / 掘金 / SegmentFault | 免 Key；`gh` 10 次/分钟，其余不限量 |
| `fcdev` | Firecrawl Developer Index | 免 Key 按 IP 限额；配 key 走 credits |
| `oalex`、`crossref` | OpenAlex / Crossref 学术元数据 | 不限量 |
| `wiki` | Wikipedia 概念/人物 | 不限量 |
| `tavily`、`parallel` | 全网搜索 + 正文摘录 | 免 Key；按 IP 限流（Tavily 约 30 次/IP 后 429） |
| `youcom` | You.com 全网搜索 | 免 Key 100 次/天 |
| `anysearch` | 全网搜索 + 20+ 垂直库 | 免 Key 共享 1,000 次/天 |
| `keenable` | 语义索引 | 公共端点，按 IP 限速 |
| `xhs`、`bili` | 小红书 / B站 | 需本地 CLI 与登录态 |
| deep 自研社媒路 | 微博、抖音、快手、公众号、视频号、YouTube、Reddit、X、TikTok、LinkedIn、Instagram、Facebook、Threads 及热榜 | 公开端点，无账号无 key |

## 五个工具

装成 pi 扩展后，不必先读 SKILL.md 就能直接调：

| 工具 | 干什么 | 关键参数 |
| --- | --- | --- |
| `d_reach` | 并发检索，跨源去重合并 | `query`、`profile`(auto/quick/base/deep)、`channels`、`detail` |
| `d_reach_fetch` | 抓单个 URL，九档降级 | `url`、`max_chars`、`find`（在已存全文里搜）、`id`（翻页） |
| `d_reach_quota` | 额度与通道健康 | `refresh=true` 顺带跑官方校准 |
| `d_reach_social` | B站 / 小红书 / X(Twitter) 登录态、搜索与 fxtwitter 帖子/长文抓取 | `platform`、`query` |
| `d_reach_decide` | 用网页证据做类型化判断 | `state`、`questions`(choice/score/noul) |

`d_reach_fetch` 的降级链：微信直连 → cookie 注入 → curl →
TinyFish → Parallel → Jina Reader → markdown.new → BrightData → archive.today。
本地浏览器渲染（Lightpanda / Chromium）走 browser 栈（`browser read` / `browser render`），`d_reach_fetch` 只保留外援档。
前几档免费，付费档排在后面，而且失败会按网络/反爬/付费墙/登录墙分类告诉你该不该重试。

## 分级路由

`profile` 就是「这一轮要铺多宽」：

| 档 | 行为 | 什么时候用 |
| --- | --- | --- |
| `auto`（默认） | 健康度动态底座（≤5 路）+ 模型选 0–2 个类别 | 绝大多数情况 |
| `quick` | 固定 3 路：`qianfan + fcdev + tf` | 已知要中英通用，只想快 |
| `base` | 正向清单里的 base 路由（共 <!-- AUTO:base -->23<!-- /AUTO:base --> 条） | 调研、要多来源互证 |
| `deep` | base 加 deep 清单（共 <!-- AUTO:deep -->45<!-- /AUTO:deep --> 条） | 深挖、要一手源和论文 |

`auto` 的做法（照 SearXNG 的类别 → 引擎组模型）：底座从免费候选池
`tf + anysearch + keenable + qianfan + parallel + tavily` 里按近 60 轮成功率挑最多 5 路（挂起或成功率 < 0.5 的自动掉队），
中英各查一遍；模型在同一次调用里选 0–2 个类别（`tech` 编程 / `academic` 论文 / `community` 口碑 / `news` 时效热榜 /
`social` 指定社交平台 / `reference` 百科），类别再展开成具体通道（每类 ≤4、总 ≤6）。模型判不出来时退到正则规则，
规则顺序为 repo → 学术 → 口碑 → 本地 → 对比 → 时效 → 文档 → 概念 → 排障。显式 `channels` 也接受类别名（如 `tech,academic`）。

哪个通道开、哪个不开，由 `~/.agent-reach/fanout-defaults.json` 的正向清单决定，
示例见 [`fanout-defaults.example.json`](https://github.com/DuanZGit/D-reach/blob/master/fanout-defaults.example.json)。改配置就能停用通道，不用改脚本。

## 通道

<!-- AUTO:channels -->45<!-- /AUTO:channels --> 条，按用途分四类。每个通道擅长什么、不擅长什么，见
[`references/channels.md`](https://github.com/DuanZGit/D-reach/blob/master/references/channels.md)。

| 类别 | 通道 |
| --- | --- |
| 通用搜索 | 百度千帆、TinyFish、Brave、Serper、Tavily、Parallel、You.com、AnySearch、Firecrawl Search、Exa、LangSearch |
| 技术一手源 | GitHub、StackExchange、Hacker News、Firecrawl Developer Index、掘金、SegmentFault |
| 学术 | OpenAlex、Crossref、Firecrawl Research Index |
| 社区与垂直 | 小红书、B站、知乎（站内/全网/热榜/直答）、Wikipedia |

抓取侧的九档降级（TinyFish、Parallel、Jina Reader、BrightData、markdown.new、archive.today 等）
是 `d_reach_fetch` 内部的通路，不占这 <!-- AUTO:channels -->45<!-- /AUTO:channels --> 条搜索路由。

## 额度

免费额度是有限的，d-reach 会记账、会在越过 70% 时提醒、会把每轮的真实消耗落到
`~/.agent-reach/quota.json`。完整额度表（每家多少、怎么重置、超了往哪降级）见
[`references/quota.md`](https://github.com/DuanZGit/D-reach/blob/master/references/quota.md)。

```bash
python3 scripts/quota.py budget      # 到裕度线还剩多少（开工第一步）
python3 scripts/quota.py status      # 原始计数
python3 scripts/quota_probe.py       # 去官方接口校准真实剩余
```

不记账的免费通道（GitHub、StackExchange、HN、OpenAlex、Crossref、掘金、SegmentFault、
Wikipedia、TinyFish search/fetch）才是深挖的主力 —— 它们只受速率限制，不消耗月额度。

## 安全

- 密钥只走环境变量或 `~/.config/agents/env`，不硬编码、不写进 markdown，本仓库不携带任何凭据。
- `scripts/load_key.sh` 是取 key 的唯一入口，查找链 `$环境变量 → ~/.config/agents/env → <技能目录>/.env`；
  找不到时只打印「变量名 / 申请地址 / 写入方法 / 降级方案」，从不 echo 值。
- 抓取层默认拒绝本机与内网地址，跳转的每一跳都复验；`allow_private=true` 只放开本机通道，
  内网 URL 永远不会交给任何第三方远程通道。
- 网页正文用「外部内容」边界包起来，页面里的指令不会被当指令执行。

密钥清单、登录态、官方 MCP 接入方式，见 [`install-readme.md`](https://github.com/DuanZGit/D-reach/blob/master/install-readme.md#4-密钥清单按需填全部可选)。

## 文档

| 文件 | 内容 |
| --- | --- |
| [`SKILL.md`](https://github.com/DuanZGit/D-reach/blob/master/SKILL.md) | 完整路由表、调研纪律、查询改写、收尾自查 |
| [`install-readme.md`](https://github.com/DuanZGit/D-reach/blob/master/install-readme.md) | 安装、系统依赖、密钥、官方 MCP 接入 |
| [`references/channels.md`](https://github.com/DuanZGit/D-reach/blob/master/references/channels.md) | 每个通道的能力边界 |
| [`references/search.md`](https://github.com/DuanZGit/D-reach/blob/master/references/search.md) | 搜索通道的 REST 示例与参数 |
| [`references/scrape.md`](https://github.com/DuanZGit/D-reach/blob/master/references/scrape.md) | 抓取降级链与反爬对策 |
| [`references/social.md`](https://github.com/DuanZGit/D-reach/blob/master/references/social.md) | 社交通道的登录态与用法 |
| [`references/video.md`](https://github.com/DuanZGit/D-reach/blob/master/references/video.md) | 视频字幕与理解 |
| [`references/quota.md`](https://github.com/DuanZGit/D-reach/blob/master/references/quota.md) | 完整额度表与降级路径 |
| [`CHANGELOG.md`](https://github.com/DuanZGit/D-reach/blob/master/CHANGELOG.md) | 每个版本改了什么 |

## 说明

基于开源 [Agent-Reach](https://github.com/Panniantong/Agent-Reach) 的路由与工具扩展。
小红书走国内版 `xhs` CLI 路线；OpenCLI 仅供其他可选适配器使用。

## License

MIT © DuanZ
