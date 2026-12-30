# 更新日志

由 `scripts/sync-readme.mjs` 从 git 历史自动生成，不要手改。

当前版本：`1.1.6`

## 1.1.6 — 2026-12-30

- fix(release): 包描述通道数改从 README 自动取值 (7ea42f0)
- docs(changelog): 补未发布提交记录 (5136d0b)
- docs(release): 更新包描述为九档抓取 (cff48e0)
- refactor(fetch): 移除 d-reach 本地浏览器渲染档 (538341b)
- chore(agents): 补仓库改动同步 README 规则 (9da82cf)
- docs(readme): 统一通道与抓取档口径，补零 Key 通道表 (c0cf88f)

## 1.1.5 — 2026-12-30

- feat(channels): monid 接入全部 29 个免费 sft 端点（--monid-tool 选择器） (d5b0f40)
- refactor(render): 用 net.BlockList 重写 SSRF 校验并补 6to4/Teredo 拦截 (15305be)

## 1.1.4 — 2026-12-30

- feat(channels): monid 默认免费 sft 社媒搜索，付费 search1api 需显式 --paid (1106cfa)

## 1.1.3 — 2026-12-30

- feat(channels): 接入 Monid 网关 search1api 通道（付费 deep 档，按次记账） (c290c2c)
- docs: 补 AGENTS.md 的 Git 使用说明 (8a7d74b)
- perf(render): 自适应静默窗口替固定 SETTLE_MS，导出 renderPage 供常驻 worker 复用 (26648f4)
- fix(render): 本地 Playwright 渲染套 browser-cap 的 2G 内存上限 (8f11b8c)

## 1.1.2 — 2026-12-24

- 版本发布

## 1.1.1 — 2026-12-23

- feat(routing): 按 SearXNG 口径重做路由与分流（类别路由 + 健康度动态底座 + 合并多样性） (62ddc28)

## 1.1.0 — 2026-12-23

- feat(social): d_reach_social 接入 Twitter(X) 通道（体检+搜索，登录态读 ~/.config/twitter-cli/env） (52d5a0a)
- feat(channels): 接入 Keenable 语义搜索通道（base 档、中英双查、进 AUTO_BASE） (22311d5)

## 1.0.9 — 2026-12-20

- feat(native): 纳入 Rust 加速模块源码（dreach-rs / quota-rs）与性能基准；二进制不入库 (d93192f)
- feat(qianfan): 千帆搜索内置为 scripts/qianfan_search.py（5 API 配额调度），去掉外部技能依赖；修 socialfree 未知平台校验 (b0d05e8)

## 1.0.8 — 2026-12-19

- fix(release): 回灌安装副本改为全量镜像+校验，不再因非 git 目录静默跳过 (e74fa0e)
- test: 属性测试固化历史 bug 的不变量；清理 perf 快照与 A/B 旧副本 (e00a783)

## 1.0.7 — 2026-12-19

- feat(channels): 16 路免费社媒通道（自研公开端点：热榜直连 + 匿名索引） (96b91a2)
- feat(doctor): 通道体检脚本（离线依赖/额度/健康 + --live 探活 + --matrix 能力矩阵） (87624dd)
- release: 1.0.6 (sync-readme after bump, English-default docs) (df98be5)
- docs: English-default README (README.md=EN, README.zh-CN.md=中文), English npm description (d0d78d2)
- opus55-migrate: pi-web-access 改为 d-reach 自带依赖，pi 不再把它当扩展加载 (c54d556)
- opus55-migrate: 精简 d-reach 描述，执行纪律移入正文 (9e33cba)

## 1.0.5 — 2026-12-12

- perf(search): MCP 免握手直发 tools/call、initialized 通知后台发；D_REACH_TIMING 分段计时埋点 (851ed0f)
- feat(fetch): curl 之后加 Lightpanda 渲染档（十一档），风控站 6 小时备忘录；集成用例 14–19 + fetch 棘轮 (37c759d)

## 1.0.4 — 2026-12-06

- fix(release): 先定版本号再同步文档；dry-run 预览包内版号正确 (df4ec27)
- docs: 中英双语 README + 封面图 + 额度表拆分 + 发版自动同步脚本 (67f55be)

## 1.0.3 — 2026-12-06

- fix(tools): find 模式瘦身、check 并行与站点过滤下沉、social 默认通道 (cd1d250)
- docs(perf): 补提交与发版记录（1.0.2） (12cb328)

## 1.0.2 — 2026-12-06

- test: 集成测试 12 项 + 性能基准/棘轮 + 配对测量数据 (2bf0c61)
- perf(gateway): 路由缓存 + 文本 gzip + 首屏内联 state (4ead6da)
- fix(fanout): 计费闸门前置、限流归因修正，启动期合并为一个 python prelude (53c0a29)
- feat(plugin): 拆出 runtime.ts，工具层加协议白名单、私网拦截与中止传播 (eceaeab)

## 1.0.1 — 2026-12-04

- feat(release): scripts/release.sh 一条命令走完打包→npm→GitHub→回灌→对账；--dry-run 不再改仓库版本号 (b09570c)
- feat(npm): 加发布脚本 scripts/publish-npm.mjs，把 d-reach 打包成 @duanz/pi-d-reach 发 npm（软链摊平、密钥扫描、官方源） (e4877da)
- fix(quota): 按次计费行去掉多余的 $ 前缀，单价显示成「0.5 美分」 (2974c1e)
- fix: You.com 改走官方 REST（免 Key MCP 握手 40s+ 导致英文查询全超时）；额度表加入按次计费折算与 $20/月 警戒线 (48a74e6)
- merge: 接线 pi-web-access 专用分流到 fetchUrl（地址校验之后）；timeout --foreground 让中止能杀掉 MCP 子进程 (7c8498c)
- Merge branch 'fix/pwa' into integrate/hardening (dc8b80c)
- Merge branch 'fix/search' into integrate/hardening (e2bdb20)
- Merge branch 'fix/fetch' into integrate/hardening (62b61e6)
- fix(fetch): 收紧 cookie 域名、默认拒绝内网、全文存盘与翻页查找 (8bd2d8d)
- feat: 融合 pi-web-access 能力进 d-reach（pwa.ts） (0d45bbb)
- feat(search): 停止即中止、15 分钟结果缓存、时间/站点过滤 (70850b8)
- fix(fanout): 并发写入加锁合并 + 时间/网站过滤，附超时调查报告 (420399d)
- feat: 每轮中英双查 —— 通用网页通道中英各查一遍、社区站按本站语言、auto 改为固定免费底座+模型补专项、合并结果标中/英 (d5d6542)
- feat(skill): 调研纪律写入 frontmatter description (ec92889)
- feat: forbid product names in first-round research queries (cba0b40)
- fix(fanout): captcha 按 antibot 挂起 6 小时，不再每 2 分钟重撞风控 (66d9754)
- feat: fold SKILL.md model-facing knowledge into tool descriptions (aaca257)
- feat: migrate Firecrawl fanout search to v2 (fc00bd4)
- fix: resolve symlinked $0 so plugin/scripts can find route_config.py (a041475)
- feat: add configurable routes and XHS fanout (38d3f92)
- chore: 移除 yuanbao 与 BrightData 搜索残留，deep 档 28→27 路 (89a19fd)
- plugin/scripts 改为软链接指向 ~/.pi/agent/skills/d-reach/scripts（单一真源） (9819c03)
- feat: 接入 Brave Search 与腾讯元宝搜索（WSA）通道 (be78615)
- feat(quota): d_reach_quota 展示知乎 9 项当日限免额度 (714a552)
- feat(zhihu): 全网搜索/热榜/直答三路接入 + 9 项额度纳入校准面板 (57c7051)
- feat: 接入知乎开放平台站内搜索通道（zhihu） (ab48c22)
- feat: 失败按性质分级（照 Agent-Reach 错误码分层） (f19d0b7)
- fix: 国内电商只给 curl+Jina 两次机会，78s→秒级结论（实测京东商品页十档必被登录墙挡住） (da29eac)
- fix: 中文 query 不再送 se/hn、登录墙四档即停手、判档非 JSON 兜底、汇总不把 AI 摘要算来源 (c9653c4)
- fix: review 清理五处噪音与假结果 (aed4519)
- feat: 英文检索扩到语义搜索通道，维基中英双语取长 (5c6aa8c)
- feat: LLM 判档同时输出英文检索词，英文通道改用英文 query (15c3db3)
- feat: 判档改为 LLM 直接选通道，修 B 站中文切词与 GitHub 中文跳过 (a31a540)
- feat: 接入 You.com 免 key MCP + AnySearch 垂直专库 (d139ad0)
- refactor: 摘掉 BrightData 搜索通道（Google 31.4s 必超时，Serper 快 17 倍） (1611aaa)
- fix(fcdev): 有 Firecrawl key 时走 key，不再撞 keyless IP 额度 (6b8175e)
- fix: 小红书/B站回默认档，冷却降到 2 分钟/90 秒 (3f690ea)
- feat: 接入 GitHub 仓库搜索 + 小红书/B站，新增 repo/social 判档场景 (9b89f1a)
- fix: 未知通道不再报废整轮检索，channels 参数补完整名单 (d547f79)
- feat: 判档改用 classifier.dev + 404 早退 + 返回骨架合并 (166ca2c)
- feat: 跨源共识排序 + 挂起到期重试 + 冒烟测试 + 模型判档 (243931c)
- fix(brightdata): 改用 format:json 拿真实状态码，404 不再被当成功 (f5090a7)
- fix(plugin): 档位路数文案对齐实际（base 14 / deep 18） (1471cec)
- feat: 接入 Tavily keyless / Parallel MCP / markdown.new，抓取补状态码判定 (c711729)
- fix(wiki): 无对应条目记 0 命中，不再留 404 被误判成通道故障 (1d6cc1d)
- 手机端入口改到侧栏底部操作条：模型/技能/设置 同排的「路由」 (50b64a3)
- 手机端浮动球恢复但低打扰：34px、半透明、贴边 (445be6e)
- 手机端顶部栏入口：按 aria-label 找图标锚点，纯图标样式 (7fc4f98)
- 手机端隐藏 d-reach 浮动球：窄屏/触屏下挡输入法 (2c677e0)
- 网关历史可点开回放：每轮 markdown 落 rounds/，点条目恢复该轮详情 (18d263c)
- 网关跟上新通道：额度上限补 serper、文案 9→12 路 (e0709f5)
- 接入三个新通道：Serper Google、Firecrawl /search、Wikipedia (183c017)
- 规则没命中时明说自己没把握，并当场给通道菜单 (5454132)
- 路由按真实使用场景细分：加本地生活/对比选型/时效/文档四档 (e5b75fb)
- 路由页记住历史：每轮查询落 history.jsonl，标明哪个会话发起的 (a19fa77)
- 网关连线照 magpie：全部通道都画线、滚动重画、独立线色 (168eb96)
- pi-web 顶部栏入口：中英文按钮都认，直连时回退本机网关 (bfc3432)
- skill 版同步抓取链升级：八档顺序 + 假成功的六种形态 (f3d29cc)
- 抓取链：本地 Playwright 档 + 八档判据加固 (334fff6)
- fix(gateway): 连线加几何保护，窄容器不再画成竖线 (4750b85)
- feat(gateway): 放大镜沿连线从 hub 分发到各通道（照 magpie 的飞行实现） (6da09d5)
- fix(gateway): 按容器宽度适配（学 magpie），换个放大镜图标 (cd3a9d8)
- fix(drawer): 等 DOM 就绪再注入 + 顶部工具栏入口 (0c4ae06)
- feat: 真正嵌进 pi-web —— client chunk 注入加载器，UI 由网关下发 (7fbaf35)
- fix(deps): 千帆配套技能不在本仓，补安装指引 + fanout 双目录探测 (79be8ae)
- feat: pi-web 侧滑抽屉（油猴）+ 网关 PWA (ad9a5a4)
- feat(gateway): 支持挂在反代子路径 + 回环免 key，可挂到 pi-web 同域名 /reach/ (1c9928c)
- docs: 插件改为自包含目录安装（plugin/ 整体软链），补四个工具说明 (e421762)
- refactor: 插件自包含（plugin/ 带自己的 scripts），不再依赖 skill 目录 (0372b46)
- fix(plugin): 小红书切回 xiaohongshu-cli —— 逆向版连 search 都要 200MB 浏览器 (1933934)
- chore: 社交 CLI 全换最新并适配插件 (066e8db)
- feat(plugin): d_reach_social —— 社交平台先体检再搜，错误翻译成修复指引 (8e3b457)
- refactor(plugin): 把抓网页与额度查询也做成工具，不再要求读文档拼命令 (b245e69)
- feat(plugin): profile=auto 按意图选通道（三级路由第 1 条真正落地） (c13b164)
- feat: pi 插件版（与 skill 并行，不替代） (61ded4e)
- fix(gateway): 修窄屏横向溢出 + 重做来源明细 (7d2805b)
- feat(gateway): 照 magpie 路由页重写视觉与布局 (fe56d1c)
- feat(gateway): 局域网开放 + key 鉴权 + 克制动效 (e9274e5)
- feat: 本地可视化网关 gateway.py（页面 + /api/state + /api/search） (c21fa9e)
- Revert "chore: 移除 DeepWiki 相关内容（不再使用该 wiki 功能）" (101066c)
- chore: 移除 DeepWiki 相关内容（不再使用该 wiki 功能） (dd6b573)
- ponytail: 删 refund、精简 health schema、补最小自检 (2458729)
- feat(A档): 通道健康状态 + 两段式记账 + 错误判定修正 + 路由表砍到可执行集 (68773fb)
- feat: 官方额度自动校准 quota_probe.py，fanout 结束自动跑 (346e7d9)
- docs: 标注 Exa/LangSearch MCP 已挂载 + opencli 2.0.2 依赖说明 (4eec65c)
- feat: BrightData zone 参数化 + --on/--n 参数校验 + MCP 端点实测校正 (03c48bc)
- fix: 对齐官方免费政策 + 修 5 个会出错的实现问题 (1cfa295)
- public release prep: add install-readme (deps + key list + official MCP endpoints), add LICENSE, remove encrypted secrets bundle, fix fanout --list (6856b94)
- meta: pin upstream reference in SKILL.md frontmatter (93e9cfd)
- fix: TinyFish tf 通道补 Mcp-Session-Id —— hosted MCP 强制会话头，缺失 400 (2d6c0e5)
- feat: TinyFish 接入 —— fanout tf 通道（hosted MCP，$0/次）+ 路由表双入口层 (5196a57)
- feat: cn.bing 投毒闸门 + 通道失效清单（2026-10-05 实测） (defbac0)
- fix: c2 实测暴露的三个通道短板修复（短词化 / Crossref 中文跳过 / BD 超时 25s） (2efb24b)
- feat: fanout 硬约束化（RED LINE + 缺口自动升级）＋ c2 实测结论 (eb1693a)
- feat: 并行铺开器 fanout.sh —— 搜索深度广度升级（全加全扩） (92eba3f)
- chore: gitignore __pycache__ / *.pyc（测试运行副产物） (d3ad486)
- docs: LangSearch 补 max_characters 兼容名 + MCP 不额外给额度 + 官方12页全查证实数值仅在 Dashboard (a129ad5)
- feat: 接入 LangSearch 免费渠道（$0 全功能，token 三线限额） (7eb2e74)
- fix: 去重 SKILL.md 凭据接口节（rebase 三方合并将远端 22 行插入应用了两次） (078c10b)
- chore: gitignore scripts/load_key.sh（本机取 Key 入口，按用户决定不入库） (3bf6f70)
- chore: extensions 补 upstream pin 元数据 (Panniantong/Agent-Reach@da5044d) (553ec32)
- feat: 调研强度分级(L1/L2/L3) + 30% 裕度三态记账 + 探活教训回写 (fffcae2)
- feat: 统一凭据查找链脚本（env→~/.config/agents/env→skill/.env→四要素报错） (2902c5d)
- docs: 凭据接口节（load_key 查找链 + BYOK 引导，零凭据分发） (c76d152)
- Revert "docs: 新设备密钥配置流程（secrets.enc 分发协议，口令由用户输入）" (083bf85)
- docs: 新设备密钥配置流程（secrets.enc 分发协议，口令由用户输入） (84bb86d)
- d-reach: 细分国内网络环境路由 + 新增 8 个免 Key 免费通道 (5655da9)
- xhs 重新登录 + 真正的 cookie 恢复流程（HTTP QR 被验证码拦，走 browser_use） (3f2b373)
- SKILL.md 自查修正（DNS 修法 + social.md 描述） (94217dc)
- 补测收尾：YouTube/opencli 本机不可用如实标注 (30059f7)
- SKILL.md: 撤回「沙箱出口只到 ug」的错误结论 (74a09b4)
- audit 第三轮：全通道实测，修掉两处会静默骗人的文档 (95705da)
- 重构：删统一执行器，路由交回 agent；115KB→41KB (00ba07d)
- fix: real search execution, no double quota, no firecrawl in fallback (721243a)
- fix: real search execution, no double quota, no firecrawl in fallback (7b97892)
- refactor: rewrite SKILL.md per official skill-creator principles (e79152b)
- add encrypted credentials bundle (AES-256 + PBKDF2 600k) (5a49a3f)
- refactor: generalize paths, rename extensions, remove dead code (e27b886)
- D-Reach: unified search/scrape router with free-tier quota protection (fd03fca)
