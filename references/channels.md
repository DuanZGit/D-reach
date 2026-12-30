# 通道速查：每个通道擅长什么、不擅长什么

选路时看这张表。`auto` 档先让 classifier.dev 判场景（判不出退回 `pickByIntent` 关键词正则）自动选路；**判不出又没把握时先看这里，再用 `channels` 显式指定**。社交媒体、真实体验、测评和避坑查询优先跑 `xhs,bili,zhihu`。

## 一、免费通道（免 Key，不记账）

### `qianfan` 百度千帆 · 生成式综合答案
- **擅长**：中文「是什么 / 怎么样 / 有哪些」这类综述性问题。直接给一段成文答案，能当线索用。
- **不擅长**：**给的不是来源**，摘要可能编造或过时；英文问题弱；要精确数据（价格、日期、参数）不可靠。
- **代价**：免费。
- **别用它做**：需要可点击来源、需要精确数字、英文技术问题。

### `tf` TinyFish Search · 全网搜索
- **擅长**：什么都搜得到一点的万金油。$0/次，结果干净、去广告。英文强于中文。
- **不擅长**：中文本地生活（酒店/门店/活动）覆盖薄；每次只回 5 条左右，深挖要换通道。
- **代价**：$0 但计次（走 TinyFish 账户额度，当前余额 $12）。
- **别用它做**：需要 20 条以上候选、需要精确时效过滤。

### `gh` GitHub 仓库搜索 · 找现成项目
- **擅长**：**「有没有现成的开源项目 / 库 / 轮子」**。按 ★ 数排序，直接给仓库名、star、一句话简介。实测「Home Assistant floorplan」→ ha-floorplan 1737★。
- **不擅长**：只认英文关键词（中文 query 抽不出英文词就是 0 命中）；不是代码搜索，搜不到具体函数。
- **代价**：免 Key，10 次/分钟（共享出口 IP，并发多了会 403，过一分钟自愈）。
- **别用它做**：中文问题、找文档（用 fcdev）、找报错答案（用 se）。

### `xhs` 国内版小红书 · 真实体验/避坑
- **擅长**：**种草、避坑、探店、值不值**这类「人怎么说」。景区好不好玩、酒店踩不踩雷、某产品真实体验。
- **路由**：fanout 使用可选 `xhs` CLI，搜索超时 22 秒，冷却 2 分钟。
- **状态**：缺少 `xhs` CLI 时标记未配置并跳过，不增加故障连败。搜索需要用户已有有效登录态；工具不会自动登录。
- **不擅长**：技术问题；需要精确数据；需要可引用权威来源。
- **笔记与评论读取**：见 `extensions/d-reach-xhs/SKILL.md`。

### `bili` B 站 · 视频实测/教程
- **擅长**：**装机、评测、教程、实测**类长视频。硬件选购、软件教程、实机体验。
- **不擅长**：纯文字结论（要自己看视频）；搜索是多词 AND，「智能家居 值得买 评测」会 0 条（脚本已自动退到前 2 词→首词）。
- **代价**：**需登录态**（`~/.config/bilibili-skill`）。设了 **5 分钟最小间隔**。
- **状态**：缺少可选 `bilibili` CLI 时标记未配置并跳过，不增加故障连败。
- **别用它做**：要快速拿到一句话答案的场景。

### `fcdev` Firecrawl Developer Index · 编程一手源
- **擅长**：**官方文档、API 参数、GitHub README、issue**。7000 万+ 编程文档索引，查「某个 API 怎么调」「某个库的参数」最准。
- **不擅长**：非技术话题完全无用；中文文档覆盖少。
- **代价**：没 key 走 keyless 免费档（IP 级额度，耗尽后 429 要等十几小时，实测 `retry_after_seconds: 40699`）；有 key 时优先走 key，请求前过 `gate firecrawl`、成功后记 1 credit（受 firecrawl 月度额度闸门）。
- **别用它做**：问旅行、问产品评测、问新闻。

### `se` StackExchange · 报错排障
- **擅长**：**报错信息、异常行为、配置冲突**。答案质量最高，通常带「为什么」和「怎么验证」。
- **不擅长**：只有技术话题；中文问题没有；问「怎么做某个功能」这种设计题弱。
- **代价**：免费。
- **别用它做**：非报错类的「怎么实现」、非技术问题。

### `hn` Hacker News · 深度技术讨论
- **擅长**：技术选型观点、行业趋势、某个工具的真实使用反馈（评论区常有踩坑经验）。
- **不擅长**：噪音大、时效短；非技术话题无用；中文零覆盖。
- **代价**：免费。
- **别用它做**：查具体 API、查报错、查中文内容。

### `jj` 掘金 · 中文技术长尾
- **擅长**：中文技术实战文章、踩坑记录、中文教程。
- **不擅长**：**只对技术问题有用**。实测拿「宜兴窑湖小镇 万圣节 烟花 门票」问它，返回「掘金签约季」「MarsCode 助力烟花绽放」—— 纯字面匹配，零相关信息。内容质量参差。
- **代价**：免费。
- **别用它做**：任何非技术的中文问题。

### `zhihu` 知乎站内搜索 · 开放平台官方 API
- **擅长**：中文经验帖、测评、避坑、行业讨论——知乎站内的问题/回答/文章，结果带**赞同数/评论数/发布时间**，能直接判断可信度与时效。
- **不擅长**：技术报错；需要一手权威数据（知乎是二手经验）。
- **代价**：需 `ZHIHU_SEARCH_API_KEY`（开放平台个人中心新建 Access Secret）；`Count` 最大 10；日限免 5000 次。
- **别用它做**：英文内容、官方文档、需要精确数字的场景。

### `zhihuall` 知乎全网搜索 · 同一 key
- **擅长**：中文全网通用搜索，**不只知乎站内**（返回 gafei.com、新浪等外部站点），带权威分级与发布时间。日限免 5000 次，是中文路由的重要来源之一。
- **不擅长**：英文内容；外文权威源仍要 Serper / Exa。
- **代价**：`Count` 最大 20，fanout 用 8；`SearchDB` 可选 `all|realtime|static`，默认 all。
- **别用它做**：需要官方一手文档的技术问题。

### `zhihuhot` 知乎热榜 · deep 档
- **擅长**：当下全站热点（问题+文章两类），看「今天大家在讨论什么」。
- **不擅长**：**与查询词无关** —— 接口没有 query 参数，无论搜什么返回的都是同一份热榜。
- **代价**：100 次/日限免，故只在 `--deep` 或 `--on zhihuhot` 时跑；结果与 query 无关，不能当检索证据。

### `zhida` 知乎直答 · deep 档
- **擅长**：知乎直答 AI 摘要（`zhida-fast-1p5` / `zhida-thinking-1p5` / `zhida-agent`，OpenAI 兼容 `/v1/chat/completions`）。
- **不擅长**：**没有来源链接**（与千帆同性质），统计里单列为「只给 AI 摘要」。
- **代价**：100 次/日限免，deep 档才跑。

### 知乎开放平台其余能力（不做通道，需要时手打）
同一把 `ZHIHU_SEARCH_API_KEY` 还能用，但**不适合做检索通道**，所以没接进 fanout：
- **问题发现**（100/日）：`/api/v1/content/question_recommend` —— 返回相关问题列表，与检索目标重复。
- **创作能力 / 知识库 / 用户数据**（500 / 500 / 10000 每日）：都是**本人知乎账号**的内容与收藏，与外部检索无关。
- **小工具**（10/日）：PDF 解析、PPT 生成。
- 额度统一查：`GET https://developer.zhihu.com/api/v1/quota`（不消耗额度），已接进 `scripts/quota_probe.py`，`d_reach_quota` 与网关面板能看到全部 9 项。

### `brave` Brave Search · 自有索引（base 档）
- **擅长**：**自有索引，不经 Google/Bing**（这两家已关停或限制搜索 API），长尾查询不会被转手给第三方；英文网页质量高，实测中文也能用。AIMultiple 独立评测 agent 质量第一（14.89）。
- **不擅长**：中文社区内容（知乎/小红书/B站仍要原生通道）。
- **代价**：需 `BRAVE_API_KEY`；每月 $5 免费 credits = **1,000 次/月**（$5/1,000 requests），用完 429，`quota.py` 记 `brave` 月度 1000 上限后自动 gate 停掉。50 qps。
- **端点**：`GET https://api.search.brave.com/res/v1/web/search?q=&count=8`，Header `X-Subscription-Token`。另有 Answers（$4/千次 + token 费）和 LLM Context 端点，未接。

### `segfault` SegmentFault · 中文技术长尾
- **擅长**：中文技术问答，偏后端/运维。
- **不擅长**：同上，**只对技术有用**；内容比掘金更旧，很多答案停在 2020 年。
- **代价**：免费。
- **别用它做**：非技术问题、需要最新信息的技术问题。

### `serper` Serper Google · 本地生活/电商最强
- **擅长**：**真 Google 结果**。实测查「宜兴窑湖小镇 门票」直接给出成人票 ¥60、双人票 ¥115、优待票 ¥30、开放时间 09:00–22:00、热线 0510-68106666 —— 这是千帆和 TinyFish 都拿不到的。中文自动切 `gl=cn&hl=zh-cn`。
- **不擅长**：依赖 Google 的排序和索引；部分结果带 `google.com/goto?url=` 跳转链接；技术文档不如 `fcdev` 精准。
- **代价**：**2,500 次一次性赠送**（不是每月重置），之后 $1.00/1,000 次。已用 `quota.py` 记账。
- **别用它做**：查 API 参数、查报错。

### `tavily` Tavily keyless · 免费正文摘录
- **擅长**：**无账号无 key**。结果不只给标题，`content` 是 1300–1500 字的正文摘录 —— 实测查「杭州西湖门票 2026」直接给出雷峰塔 40 元、三潭印月 20 元、城隍阁 30 元的价目明细，比 `serper` 的标题+两行 snippet 强一档。2.4s，中文 query 5/5 命中。
- **不擅长**：按 IP 限速（官方称约 30 次/IP/小时），超额 429；结果条数上限 20。
- **代价**：0（不记账）。带 `X-Tavily-Access-Mode: keyless` 头即可。
- **别用它做**：高频批量抓取（会撞 IP 限额）。

### `parallel` Parallel MCP · 免费搜索/抓取/判断
- **擅长**：**无 key 无账号**的 MCP 服务（`https://mcp.parallel.ai/mcp`），三个工具：`web_search`（带 excerpts + `publish_date`）、`web_fetch`（正文抽取）、`web_decisions`（类型化判断）。实测搜索结果带整段正文和发布日期，对「最新/时效」类问题友好。
- **不擅长**：需走 MCP 握手（脚本 `scripts/mcp_call.py` 已封装）；匿名限流；`web_decisions` 的 schema 挑剔（三种类型的 criteria 形状各不相同，错一个字段整轮 400）。
- **代价**：0（不记账）。
- **别用它做**：需要精确控制检索域的场景（它不接受 includeDomains 类参数）。

### `youcom` You.com 搜索 · 按需快搜
- **擅长**：官方定价页明写「No API key, no account, no credit card」，免 Key 档走 `https://api.you.com/mcp?profile=free` 的 `you-search`。官方称 p50 0.4s（实测 2.2s），结果带 `page_age` 日期和 `contents.highlights` 整段摘录，中文实测质量高（门票类问题直接给出各景点票价）。
- **不擅长**：免 Key 免费档每天 100 次；该网关会 **403 掉 `Python-urllib` 默认 UA**（`scripts/mcp_call.py` 里已固定 `d-reach/1.0`）。
- **代价**：免 Key 档 0（不记账，受免 Key 100 次/天限制）。配 `YOU_API_KEY` 时走官方 REST，按次计费（Standard $5/1k），请求前过 `gate youcom` 的 100 次/天闸门、成功后记一次账；**有付费 key 时不做中英双查**（只打一版，避免一轮扣两次）。
- **别用它做**：一天超过 100 次的批量检索；也不在自动底座候选池里（只在模型点名或显式 channels 时跑）。

### `anysearch` AnySearch · 垂直专库
- **擅长**：每天 1000 次免费（10 QPS），20+ 垂直领域（法律、医疗、金融等专库）—— 这是现有通道没有的角度。返回的 `content` 字段是整篇清理后的正文。
- **不擅长**：**通用 query 质量一般** —— 实测中文泛搜会捞回站点旧文（2020 年的页面），摘要里还混着站点面包屑；`snippet` 字段常是侧栏推荐语，所以解析器优先取 `content`。
- **代价**：带 key 与匿名**共享同一个 daily free quota**，带 key 只是让额度不按 IP 算（共享出口 IP 更稳）。Pro $3-5/1000 次。
- **别用它做**：当通用搜索主力（中文用 `youcom` / `serper` / `tf`，英文用 `exa`）；它的价值在垂直专库。

### `keenable` Keenable · 语义索引
- **接口**：`POST https://api.keenable.ai/v1/search`，header `X-API-Key`；无 key 时 `POST /v1/search/public` + `X-Keenable-Title`。body：`query` / `mode`（`pro` 或 `realtime`）/ `max_results` / `snippet_max_length` / `published_after`（支持 `7d` 这种相对偏移）/ `exclude_domains`。响应 `results[].{title,url,snippet,published_at}`。
- **擅长**：面向 AI 的语义检索，中英文都行，结果带发布日期；官方给每月 10 万次免费额度（约 $400），无 key 也有公共端点。
- **不擅长**：`snippet` 常是带 markdown 表格/换行的片段，解析器会压成一行；只支持单站点 `site`，多站要用 `site:` 运算符。
- **代价**：带 key 每月 10 万次免费，超额 $4/1,000 次（402 `insufficient_credits` 不重试）；无 key 按 IP 限速、不计费。不记 quota。
- **别用它做**：把 `mode` 写成 `pro`/`realtime` 之外的值（400）。

### `monid` Monid 网关（免费 sft 社媒 29 个端点；付费 search1api 需显式 `--paid`，deep 档）
- **接口（默认免费）**：`POST https://api.monid.ai/v1/run`，header `Authorization: Bearer $MONID_API_KEY`；provider `sft`，`--monid-tool <name>` 选端点（不传时按 query/域名里的平台关键词选搜索端点，无线索默认 reddit）。$0/次。
- **免费端点（29 个）**：
  - Instagram：`ig_profile` `/free/instagram/profile`、`ig_posts` `/free/instagram/posts`、`ig_reels` `/free/instagram/reels`、`ig_comments` `/free/instagram/comments`
  - LinkedIn：`li_search` `/free/linkedin/search`、`li_enrich` `/free/linkedin/enrich`
  - People：`people_enrich` `/free/people/enrich`（取 work email）、`people_search` `/free/people/search-by-description`（约 1 分钟，3/min 30/day）
  - Reddit：`reddit_search` `/free/reddit/search`、`reddit_subreddit` `/free/reddit/subreddit-posts`、`reddit_post` `/free/reddit/post`、`reddit_comments` `/free/reddit/comments`、`reddit_user` `/free/reddit/user`
  - TikTok：`tiktok_search` `/free/tiktok/search`、`tiktok_videos` `/free/tiktok/videos`、`tiktok_video` `/free/tiktok/video`、`tiktok_comments` `/free/tiktok/comments`、`tiktok_profile` `/free/tiktok/profile`、`tiktok_transcript` `/free/tiktok/transcript`
  - X：`x_search` `/free/x/search`、`x_profile` `/free/x/profile`、`x_replies` `/free/x/replies`、`x_followers` `/free/x/followers`
  - YouTube：`youtube_search` `/free/youtube/search`、`youtube_video` `/free/youtube/video`、`youtube_comments` `/free/youtube/comments`、`youtube_channel` `/free/youtube/channel`、`youtube_channel_videos` `/free/youtube/channel-videos`、`youtube_transcript` `/free/youtube/transcript`
- **参数映射**：query 对搜索类端点=检索词（有 `--en` 用英文版），对资料/内容类端点=handle/URL/ID；`--n` 按端点上限自动 clamp；`--recency` 映射 reddit/tiktok 的 `postedWithin`；`--monid-args '<json>'` 覆盖/补充任意请求 body 字段（如 `{"sort":"new"}`、LinkedIn 的 `{"company":"OpenAI"}`）。
- **免费限额**：sft 免费社媒工具共享 50/时、200/天，全部 sft 端点共享 300/天（00:00 UTC 重置，空结果不计）；已按 `monid_free` 记 200/天。
- **接口（付费，显式开启）**：`--paid` 或 `D_REACH_MONID_PAID=1` 且未指定 `--monid-tool` 时改走 provider `search1api`、endpoint `/search`（`output.results[].{title,link,snippet,published_date}`），$0.001/次（预充值余额，余额不足 402 按凭据类挂起），已记 `monid` 300 次/月保守线 ≈ $0.30。
- **擅长**：社媒搜索/主页/帖子/评论/粉丝/关注者/视频/转录/人物/LinkedIn 资料；一条通道覆盖 29 个免费端点。
- **不擅长**：免费端点只覆盖社媒与人物资料，不含通用网页；免费额度按工作区共享；单对象端点输出不是列表，解析器会拼成一行（transcript 保留长文本，约 1200 字）。
- **别用它做**：默认或自动类别里跑付费 search1api（会花钱）；付费必须显式加 `--paid`；同时传 `--paid` 和 `--monid-tool` 时按免费端点走。

### `fcs` Firecrawl v2 Search · 全文搜索
- **接口**：`POST https://api.firecrawl.dev/v2/search`；默认请求 8 条结果，显式 `--n` 可调整（v2 上限 100），读取 `data.web`。
- **擅长**：结果质量高 —— 实测同时命中 GitHub issue、官方文档、论文 PDF、Reddit 讨论。适合「要几篇靠谱长文」的场景。
- **不擅长**：中文覆盖不如 `serper`；结果数较多时 credits 消耗随 `limit` 增加。
- **代价**：基础 Search 每 10 条 2 credits、向上取整；按响应的 `creditsUsed` 记账（免费 1,000/月）。
- **别用它做**：本地生活、要 20 条以上候选。

### `wiki` Wikipedia · 概念/人物/术语/地名
- **擅长**：**0.7 秒、完全免费、无限量**。查「X 是什么 / X 是谁 / X 的历史」，比任何搜索通道都快都准。自动处理繁简重定向和疑问句（「紫砂壶是什么」会先剥掉「是什么」再搜）。
- **不擅长**：只覆盖有词条的东西 —— 产品型号、价格、时事、小众工具都没有。
- **代价**：0。
- **别用它做**：查最新信息、查商品价格、查某个库的 API。

### `oalex` OpenAlex · 学术元数据
- **擅长**：2.5 亿篇论文的**元数据**（标题、作者、引用数、DOI、摘要）。找某领域的代表作、看引用关系最准。
- **不擅长**：只给元数据和摘要，**不给全文**；中文论文覆盖少。
- **代价**：免费。
- **别用它做**：要读论文正文（用 `fcres`）、要中文资料。

### `crossref` Crossref · DOI 权威元数据
- **擅长**：DOI 校验、期刊/会议正式元数据、引用格式。和 `oalex` 互补，`crossref` 更权威但覆盖略窄。
- **不擅长**：同上，无全文。
- **代价**：免费。
- **别用它做**：找内容（它只确认「这篇存在」）。

## 二、限额通道（`--on` 点名会自动进 deep 档，会记账）

### `langsearch` · 时效 + 限域搜索
- **擅长**：**要最新信息**（新闻、发布、价格变动、政策）和**限定站点**的搜索。一次可回 20 条，是唯一能压数量的通道。
- **不擅长**：中文相关性一般（中文优先走 `qianfan`）；深度技术内容弱。
- **代价**：限额，本月已用 77 次。
- **别用它做**：中文综述性问题、深度技术排障。

### `exa` · 语义搜索
- **擅长**：英文语义搜索，问「有没有类似 X 的项目/文章」这类模糊需求。理解长句意图强于关键词匹配。
- **不擅长**：中文弱；结果偏博客/文章，官方文档不如 `fcdev`。
- **代价**：限额，本月已用 78 次。
- **别用它做**：中文问题、查具体 API 参数。

### `fcres` Firecrawl Research · 学术论文全文
- **擅长**：**论文正文**（`oalex` 只给摘要，要读全文用它）。论文端点不耗 credits。
- **不擅长**：只覆盖论文；非学术无用。
- **代价**：限额（论文端点除外）。
- **别用它做**：非学术问题。

### `bd` BrightData Google —— 已退役（2026-11-22 从代码移除）
- 搜索档 2026-11-04 就从 SECTIONS 摘掉（实测 31.4s，超 25s 硬超时必失败；`serper` 快 17 倍覆盖同一需求），2026-11-22 连残留函数和 `--on` 里的名字一并删除。
- **仍保留的能力**：BrightData 只作为**抓取档**（`d_reach_fetch` 第 9 档，强反爬站点），额度 5,000 次/月。要恢复搜索档，得重写 `f_bd` 并加回 SECTIONS + 深度循环。

## 三、怎么组合

| 问题 | 组合 | 为什么 |
|---|---|---|
| 中文「是什么」 | `qianfan` | 摘要够用，不用搜 |
| 中文要来源 | `qianfan,tf` | 一个给线索一个给链接 |
| 英文技术选型 | `se,fcdev,hn` | 排障 + 文档 + 观点 |
| 查 API 参数 | `fcdev,qianfan` | 文档索引最准 |
| 报错 | `se,fcdev` | StackExchange 是终点 |
| 最新政策/价格 | `langsearch,tf` | 只有它能限时效 |
| 学术找论文 | `oalex,crossref` | 元数据免费且全 |
| 读论文正文 | `fcres` | 唯一给全文的 |
| 本地生活/酒店/门票 | `serper,fcs,qianfan` | Serper 直接给票价和营业时间 |
| 对比选型 | `fcs,exa,tf` | Firecrawl v2 Search 质量高 + 语义 + 全网 |
| 真实体验/避坑 | `xhs,bili,zhihu` | 社区笔记、视频实测与中文经验 |
| X 是什么 / 是谁 | `wiki,qianfan` | 维基 0.7s 免费，比搜索快十倍 |

## 四、规则没命中时怎么办

工具输出开头会写「**未命中已知场景**」，并列出通道菜单。这时：

1. 看问题本质属于上面哪一行，用 `channels` 指定；
2. 实在判断不了，`profile=base` 运行默认启用清单中的 base 路由（最多 23 条）；`deep` 最多运行 44 条注册路由；
3. 只有确认免费通道拿不到，才上 `serper` / `fcs` / `exa` 这些限额档。

## 五、已验证不可用（别再重复踩）

2026-11-04 逐个实测过，这些「看起来免费」的通道**不能接**，记一笔免得以后重复调研：

| 候选 | 实测结果 | 结论 |
|---|---|---|
| DuckDuckGo `html.duckduckgo.com/html/?q=` | 202 + 零结果 | 反爬拦截，无正文 |
| DuckDuckGo Instant Answer API | 只回即时答案卡 | 不是网页搜索，拿不到结果列表 |
| Semantic Scholar `graph/v1/paper/search` | 429 | 无 key 直接限流 |
| grep.app `/api/search` | 429 | 共享出口 IP 被限流 |
| Google Custom Search JSON API | 停新客 | 拿不到 key |
| Bing Web Search API | 2025-08-11 退役 | 端点已下线 |
| SerpApi | 250 次/月 + 无 CORS | 额度太小，不值一路 |
| SearXNG 公共实例 | 不稳定 | 要自建才有意义 |
| Brave Search API | 2026-02 起免费档要绑卡 | 有卡门槛，不接 |
| Linkup | 需注册 key（送 4000 次，之后每月补 $20） | 暂不接，等现有免费路跑一阵 |

已经接进来的等价免费路：`tavily`（正文摘录）、`parallel`（搜索/抓取/判断）、`wiki`、
`serper`（一次性 2500 次）。找新通道前先看这张表，别把时间花在 429 和 202 上。
