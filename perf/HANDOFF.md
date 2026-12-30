# d-reach 优化任务交接书（续跑）

> 本文由上一轮子代理 `df` 的任务书原文导出，**任务内容与验收标准完全未改动**。
> 上一轮在 2026-12-06 00:17:42 因 pi-web 重启被中断（不是失败、不是完成）。
> 中断时正在做任务 C（性能冲刺），已完成部分见文末「续跑现状」。

---

你是子代理 df，负责把 d-reach 插件剩余的优化任务全部做完。你没有本对话的上下文，下面是完整交代。

## 仓库与环境

- 仓库：`/home/duanz/projects/d-reach`（git，origin `https://github.com/DuanZGit/D-reach.git`，分支 master，HEAD `a4dc6f0` = release `@duanz/pi-d-reach@1.0.1`）。
- pi 实际加载的插件是 `~/.pi/agent/extensions/d-reach` → 软链到本仓库 `plugin/`。安装副本在 `~/.config/magpie/library/skills/d-reach`（也是 git 仓库，release.sh 会 pull）。
- 运行时状态目录 `~/.agent-reach/`（channels.json / history.jsonl / quota.json / fetch-dead.json / social-last.json / fetch-store/ / search-cache/ / rounds/ / checks/）。**不要手工改这些文件**，只在隔离临时目录里做测试；需要覆盖路径时用环境变量：`D_REACH_HEALTH`、`D_REACH_HISTORY`、`D_REACH_QUOTA_FILE`、`D_REACH_STORE_DIR`、`D_REACH_CACHE_DIR`、`D_REACH_DEAD_FILE`、`D_REACH_SOCIAL_LAST`、`D_REACH_CHECK_DIR`、`D_REACH_LAST_RUN`、`D_REACH_SKIP_PROBE=1`。
- 关键文件：`plugin/index.ts`（约 4160 行）、`plugin/pwa.ts`（约 1150 行）、`plugin/runtime.ts`（新建，约 770 行）、`plugin/scripts/render.mjs`、`scripts/fanout.sh`（约 1940 行）、`scripts/quota.py`、`scripts/quota_probe.py`、`scripts/mcp_call.py`、`scripts/gateway.py`、`scripts/route_config.py`、`scripts/smoke.sh`、`scripts/publish-npm.mjs`、`scripts/release.sh`、`SKILL.md`、`references/`。
- pi 的扩展加载器（用于写集成测试，不要直接 `node` 跑 `.ts`）：
  - loader：`/home/duanz/.npm-global/lib/node_modules/@agegr/pi-web/node_modules/@earendil-works/pi-coding-agent/dist/core/extensions/loader.js` 的 `loadExtensions([...], cwd)`
  - jiti：`/home/duanz/.npm-global/lib/node_modules/@agegr/pi-web/node_modules/@earendil-works/pi-coding-agent/dist/core/extensions/jiti-loader.js` 的 `createJiti`
  - jiti CLI：`/home/duanz/.pi/agent/npm/node_modules/.bin/jiti`
  - 插件用到的 `Type` 来自 `@earendil-works/pi-ai`，必须走上面的 loader/jiti 别名解析，直接 jiti 会报 `Cannot read properties of undefined (reading 'Object')`。
- 本机：`python3` 3.12、`node` v26、`curl` 8.5.0（**开启了 file/gopher/ftp/dict 协议**）、`bash`、`playwright`（python 包可用）、`/usr/local/bin/chromium`。
- 约束：`pi-cmd-guard` 会硬拦 `cat .env` / `systemctl cat` / 裸 `env`·`printenv` / `/proc/*/environ`；不要打印任何密钥值。改生产文件前先备份到 `/tmp`，校验必须在重启服务之前。

## 已完成（第一批，**不要回退、不要重做**）

工作区里有未提交改动，已在隔离临时目录验证通过：
- 新增 `plugin/runtime.ts`：`runCommand`（detached 进程组 + AbortSignal/超时 SIGTERM→SIGKILL）、`fetchWithTimeout`/`fetchTextWithTimeout`、`atomicWriteFile`、`withFileLock`（进程内 FIFO + `O_EXCL` 跨进程锁 + 死 PID 回收）、`QUOTA_LIMITS`/`UNIT_PRICE_USD`/`SPEND_WARN_USD`/`RETIRED_CHANNELS`/`normalizeQuotaBucket`/`suspendRemainingMs`/`summarizeQuotaAndHealth`。
- `plugin/index.ts`、`plugin/pwa.ts`：全 7 个工具透传 AbortSignal（中止返回 `details.aborted: true` 且不写缓存）、状态写入加锁/原子写、`d_reach_quota` 账本聚合（按当前 UTC 月/日归零、展示上限/裕度线/美元花费/官方余额、过滤退役通道与已过期挂起）、`rewriteQuery` 15s 超时 + 输入截断 500 字、`findSegments` 输出封顶 24000 字、social 非 JSON 回退 12000 字、video 文本 40000 字。
- `scripts/fanout.sh`：健康状态锁内按通道重放合并（不再整份覆盖）、`social_gate` 加锁、`f_tf`/`f_parallel`/`f_youcom`/`f_wiki`/`f_qianfan` 超时与 `D_REACH_MCP_BUDGET`、过期挂起不再报「要你出手」。
- `scripts/quota.py`（跨月/跨日归零）、`scripts/quota_probe.py`（共用 `quota.json.lock` + 进程唯一临时文件）、`scripts/gateway.py`（复用 quota.py 限额、忽略过期挂起）、`scripts/mcp_call.py`（`D_REACH_MCP_BUDGET` 总预算）、`scripts/test_quota.py`（新增跨月归零 + 并发锁用例）、`scripts/publish-npm.mjs`（打包列表加 `runtime.ts`）。

**先跑一遍基线自检确认这批还在**：`python3 scripts/test_quota.py`、`python3 -m py_compile scripts/quota.py scripts/quota_probe.py scripts/gateway.py scripts/mcp_call.py`、`bash -n scripts/fanout.sh`、`node scripts/publish-npm.mjs --dry-run`。有任何一项红，先修好再往下做。

## 任务 A：P0 安全（必须做完，逐条验证）

按符号名定位，不要依赖行号（第一批改动后行号已变）。

A1. **重定向协议绕过 + 校验失败被吞**（`plugin/index.ts` 的 `curlOnce` / `curlFollow`）
- `curlOnce` 没有 `--proto`/`--proto-redir` 限制，本机 curl 开着 `file`/`gopher`/`ftp`/`dict`。恶意站 `302 Location: file:///etc/passwd` 时，`curlFollow` 里对跳转目标的校验写成 `inspectTarget(next).catch(() => null)`，把 `BlockedTarget` 吞成 `null` 放行，curl 直接读本地文件，且 `http_code=000` 不触发 `>=400`，文件内容被当正文交给模型。
- 修法：① `curlOnce` 加 `--proto =http,https`（凡是会跟随跳转的 curl 都要加，含 `viaJina`/`viaMarkdownNew`/`viaBrightdata` 等用 `-sL` 的远程档）；② 跳转目标校验**失败即拒绝**（fail-closed，抛 `BlockedTarget`），绝不能把校验异常当成放行；③ 只允许 http/https scheme 的跳转目标，非 http(s) 一律拒；④ 用 `--resolve <host>:<port>:<ip>` 把已校验的解析结果钉住，缩小 DNS rebinding 窗口；⑤ `EC_HOSTS` 判定改用已有的 `hostMatchesDomain()`，不要用 `endsWith`（`eviljd.com` 会误命中）。

A2. **Playwright 事后拦截**（历史：`viaPlaywright` 已随本地浏览器档移除，`plugin/scripts/render.mjs` 仍保留给 browser-worker 复用）
- 现在是页面渲染完才校验 `finalUrl`，`render.mjs` 没有 `page.route()` 拦截器：公网页重定向或内嵌 `<iframe src="http://127.0.0.1:...">` 时，真实请求已经打到内网。
- 修法：`render.mjs` 在 `newPage()` 后装 `page.route("**/*", ...)`，对每个请求 URL 做本机/内网/非 http(s) 判定并 `route.abort()`；`allow_private` 语义要传进去（只有显式 `allow_private: true` 才放行本机/内网，且仅限本机档）。保留事后 `finalUrl` 校验作为第二道。

A3. **`allow_private` 缓存越权**（`plugin/index.ts` 的 fetch 工具）
- 15 分钟缓存命中在地址校验之前：某内网地址曾用 `allow_private: true` 抓过，之后不带该参数的调用会直接命中缓存拿到正文。
- 修法：存盘 meta 记录 `allow_private`；命中缓存时若 `meta.allow_private === true` 而本次未传 `allow_private`，不得直接返回（重新走校验或按拒绝处理）。

A4. **特殊分流失败被当成功并缓存**（`plugin/index.ts` 的 `fetchUrl` 调用 `routeSpecialUrl` 处 + `plugin/pwa.ts`）
- `routeSpecialUrl` 返回 `{ problem: true, text: "失败提示" }`（pi-web-access 缺失、GitHub 克隆失败、无 Gemini Key 抓 YouTube 等）时，调用方**没检查 `special.problem`**，直接当 `ok: true` 返回，还把报错文本当正文落盘缓存 15 分钟。
- 修法：检查 `problem`，为真则记为失败档（写进 `skipped`，给合适的 fail class）并继续走十档降级；绝不缓存。

## 任务 B：P1 费用与通道误杀（必须做完）

B1. **You.com 付费却当免费底座双查、且无额度闸门**
- 配了 `YOU_API_KEY` 后 `youcom` 走官方 REST 按次计费（`$5/1K`），但它仍写死在 `AUTO_BASE`（`plugin/index.ts`）里且属 `BILINGUAL`，每轮 `auto` 打 2 次（12/05 单日已扣 44 次）。
- `scripts/fanout.sh` 的 `f_youcom` 只在成功后 `charge youcom`，**请求前没调 `gate youcom`**，`quota.py` 的 `100/天` 上限形同虚设。
- 修法：`f_youcom` 请求前先 `gate`（越线就跳过并写明原因）；有付费 key 时默认不做中英双查（只打一版，或从 `AUTO_BASE` 移到模型按需补充），并同步 `plugin/index.ts` 的 `AUTO_BASE`/`why` 文案与 `SKILL.md`、`references/channels.md`。

B2. **`f_fcdev` 口径不一致**：`SECTIONS` 与 `SKILL.md` 标「免 Key 不限量」，但有 `FIRECRAWL_API_KEY` 时不经 `gate` 直接 `charge firecrawl`。统一成「先 gate 再 charge」或明确文档口径，二选一并让代码与文档一致。

B3. **GitHub 免 Key 403 被误判为凭据失效挂 6 小时**：`scripts/fanout.sh` 把 `gh` 的 HTTP 403 归为 `auth`（挂起 6 小时并提示换 key，而 `gh` 本来免 key；实测 12/05 已发生）。改成 `ratelimit` 短退避（1–2 分钟）；若存在 `GITHUB_TOKEN` 则带上以把 10 次/分提到 30 次/分。

B4. **Brave 双语并发自撞 1 QPS**：`brave` 在 `BILINGUAL` 里由 `launch()` 同时起 zh/en 两个子进程，直接撞 429（12/05 实测 4 次失败全是 Brave 429），而 `_DUALMARK` 只要一边成功就记 `ok`，掩盖持续 429。修法：低 QPS 通道在双语之间错峰（≥1.1s）或串行；`_DUALMARK` 要能反映单边持续失败。

## 任务 C：huashu-flash 性能冲刺（必须做，产出 `perf/` 全部交付物）

严格按技能执行：先读 `/home/duanz/.pi/agent/skills/magpie-skills/.skills/huashu-flash/SKILL.md`，再读它的 `references/measurement-protocol.md`、`references/playbook.md`、`references/brief-template.md`，以及 `scripts/bench.py`、`scripts/ratchet.py`。技能自带脚本是浏览器/Playwright 口径，d-reach 是 CLI/插件，所以：**沿用它的方法与交付物结构，测速台自己写**（放 `perf/bench/`），不要硬套浏览器指标。

- 核心操作与「能用」定义（自己定并写进 `perf/BRIEF.md`，不要停下来问用户，把假设写清楚）：
  - 操作 1：`d_reach` auto 档一轮检索。起点 = 工具调用开始；终点 = 拿到完整 markdown（退出码 0 且 stdout 含 `**汇总**`）。
  - 操作 2：`d_reach_fetch` 抓一篇普通文章。终点 = 拿到正文且通过 `judge`。
  - 操作 3：`d_reach_quota`。终点 = 输出账本。
- 目标：操作 1 的 p75 降到基线的一半（技能默认目标），用**配对交替测量**（A/B/A/B，各 ≥10 次，冷缓存，报 p50/p75/p95，不报平均数）。
- 确定性代理指标（先证明它跟真实耗时挂钩，再拿它当每步闸门）：一轮检索的子进程 fork 次数（`strace -f -e trace=execve` 计数或等价手段）、`python3` 调用次数、返回给模型的 stdout 字节数、HTTP 请求数、缓存命中路径耗时。
- 已知可优化点（自己再找）：`runFanout` 每轮无缓存地起 `bash fanout.sh --list --json` → `python3 route_config.py`，而 `fanout.sh` 启动期又再起 `route_config.py` + 3 次 `python3` 解析 DOMAINS + 2 次 CJK 检测 + 各通道内嵌 `python3 -c`，一轮 fork 30–60 次；`fanout.sh` 末尾同步跑 `quota_probe.py`（每 10 分钟给搜索加 1–12s 等待，应改异步/后台）；`wait` 无 straggler 软超时（单个慢通道拖住全部已返回结果）；7 个工具都没用 pi 的 `onUpdate` 推实时进度。
- 护栏（先在基线版本跑绿再动代码）：黄金输出测试（同 query+channels → 同一批来源 URL / 通道状态不变）、功能冒烟、基准上限棘轮（`perf/bench/ceilings.json`，只许降不许升）。
- 交付物：`perf/BRIEF.md`、`perf/基线.md`、`perf/实验日志.md`（每步：假设/做法/计数/前后 p75/是否保留，一个改动一个 commit）、`perf/报告.md`（配对前后对比表、每步贡献、没达标如实写、上线清单、回滚、风险）、`perf/bench/`（测速命令、棘轮上限、护栏测试）。
- 每一步：写下假设 → 做最小改动 → 跑棘轮和护栏（红就回退）→ 测量（没变快也回退）→ 记一条实验日志。

## 任务 D：P2/P3 质量项（时间允许就做，做完在报告里列清）

- 合并排序把同源双语算「2 源」（`fanout.sh` 合并段 `score = n * sum(...)` 被放大 4 倍）→ 按去重后的独立通道数计票，双语同时命中只作次级加分。
- `norm_url` 用去 `www.`/去 `ref*` 前缀参数后的 URL 当展示链接（会误杀 `ref=`/`reference=`/`ref_id=` 等业务参数，也会弄坏必须带 `www.` 的站）→ 归一化只用于去重键，展示保留原始 URL（仅剥 `utm_*`/`fbclid`/`gclid`）。
- `d_reach_check`：默认通道 `hn,se,youcom,parallel,tavily` 不走中英改写（中文核查全跳过 hn/se）；`domain_filter` 没传给 `fanout.sh --domains`，而是抓完前 5 篇再本地滤掉；queries 串行；`checks/` 无自动清理；返回正文缺 `EXTERNAL_BEGIN/END` 防注入边界。
- `d_reach_fetch({id, find})` 只做关键词查找时仍完整回传 12000 字正文再拼命中片段。
- `d_reach_social` 搜索前仍先跑 `probeSocial`；传了 `query` 漏传 `platform` 时报错文案是「登录态不可用」而非提示传 `platform`。
- 工具描述漂移：`d_reach` 的 channels 参数说明漏了 `gh/zhihu/zhihuall/zhihuhot/zhida/brave/youcom/anysearch`；`d_reach_fetch` 描述未提 GitHub 克隆/PR/YouTube/图片分流；`searchCacheKey` 没对 `domains` 排序，且 `detail=full` 缓存无法给 `detail=brief` 复用。
- `scripts/smoke.sh` 仍断言旧标题 `### 🔀 跨源共识`（已改名 `### 🔀 合并排序`），冒烟测试实际是坏的 → 修好并跑通。
- 补 `tsconfig.json` 并消掉 LSP 报的 9 条 TS 告警（`@earendil-works/pi-ai` 未导出 `Type`、`judge()` 签名缺 `textMarker?: RegExp`、5 个工具错误返回缺必填 `details`）；`publish-npm.mjs` 的 peerDep 写的是 `typebox` 需对齐。
- npm 包未声明对 `pi-web-access` 的依赖，但 `pwa.ts` 硬编码从 `~/.pi/agent/npm/node_modules/pi-web-access` 动态 import 8 个内部 `.ts` → 外部用户装包后相关功能不可用（叠加 A4 会变成静默假成功）。

## 验证门槛（全部绿才允许提交/发布）

1. `python3 scripts/test_quota.py`
2. `python3 -m py_compile scripts/*.py plugin/scripts/*.py`
3. `bash -n scripts/fanout.sh`
4. `node scripts/publish-npm.mjs --dry-run`（暂存区无软链、无密钥）
5. 插件集成测试（用上面的 loader + jiti，隔离临时目录）：7 工具 + 2 命令注册；A1–A4 的回归用例（302→`file://` 必须被拒且不返回本地文件内容；内网 URL 缓存不得在未传 `allow_private` 时命中；`special.problem` 不得当成功、不得写缓存；`render.mjs` 拦截器拦掉内网请求）；`d_reach_quota` 聚合与过期告警过滤；`withFileLock` 并发 + 死锁回收；`runCommand` 中止/超时清理孙进程；7 工具 AbortSignal 中止。
6. `bash scripts/smoke.sh`（修好后；需要真实外网，若网络不可用则如实记录「未验证」）
7. `perf/bench/` 护栏与棘轮全绿，且配对测量显示 p75 确实下降。

## 提交与发版（用户已授权「全部完成」）

- 每个逻辑批次一个 commit，commit message 用中文、跟仓库现有风格（例：`fix(security): 关闭重定向协议绕过与校验吞异常`）。
- **只 `git add` 明确要发的文件**，不要 `git add -A`；中文文件名加 `-c core.quotepath=off`；`.npm-build/`、`node_modules/` 已在 .gitignore，不要提交。
- 推送到 `origin master`。
- 最后跑 `scripts/release.sh`（bump patch → npm publish → git push → 回灌 `~/.config/magpie/library/skills/d-reach` → 核对 npm 版本）。**任何一项护栏红就停下，不要发布**，把失败原因写进报告。
- 不要执行 `systemctl restart pi-web` / `d_restart`（主会话会做）。
- 不要改 `~/.pi/agent/AGENTS.md`、不要写长期记忆。

## 汇报要求

把完整结果写到你的输出文件，并在最终回复里给出：
1. 每个文件改了什么（按批次）。
2. A/B/C/D 各项的完成状态（完成 / 部分 / 未做 + 原因）。
3. 验证结果逐条（通过 / 失败 / 未验证）。
4. `perf/报告.md` 的前后对比表（操作、口径、优化前 p75、优化后 p75、降幅、配对时段）。
5. commit 列表、npm 版本号、安装副本同步到的 commit。
6. 任何没做或需要用户拍板的事。

---

## 续跑现状（2026-12-06 00:30 核对，主会话写入）

### 上一轮实际跑到哪

- 运行时段：`00:09:42` → `00:17:42`（约 7 分 40 秒，74 轮推理、158 条消息）
- 中断原因：pi-web 重启，worker 作为子进程被一起终止（最后写入时间 `00:17:42.176` 与服务重启时刻完全一致）
- 死前最后一句 thinking：正在设计任务 C 的性能基准与集成测试

### 工作区当前状态（**已落盘，可直接续**）

`git status --short`：

```
 M SKILL.md
 M plugin/index.ts
 M plugin/pwa.ts
 M plugin/scripts/render.mjs
 M references/channels.md
 M scripts/fanout.sh
 M scripts/gateway.py
 M scripts/mcp_call.py
 M scripts/publish-npm.mjs
 M scripts/quota.py
 M scripts/quota_probe.py
 M scripts/smoke.sh
 M scripts/test_quota.py
?? .pi/
?? perf/
?? plugin/runtime.ts
```

`git diff --stat`：13 个 tracked 文件，`+1268 / -548`。最新提交仍是 `a4dc6f0 release: @duanz/pi-d-reach@1.0.1`，未 commit、未 push、未发版。

### 已建立的性能基线（任务 C 的第一步已完成）

- Gateway 基线：`ready` p75 = `238.7 ms`（p50 `234.3`、p95 `317.4`），`requests` p75 = `3.0`，`bytes_total` p75 = `44801.0`，10/10 成功
- Pipeline 基线：`allowlist + fanout`（4 路 mock）总墙钟 p75 = `700.39 ms`（`allowlist` p75 `71.00`，`fanout` p75 `635.10`）；`execve` 合计 `50`（allowlist 4 + fanout 46），`route_config.py` 调用 `2` 次，`python3` execve `17` 次
- 交付物已存在：`perf/BRIEF.md`、`perf/基线.md`、`perf/实验日志.md`、`perf/bench/{ceilings,gateway-base,pipeline-base}.json`

### 进度判定（按 A/B/C/D）

- **A（P0 安全）**：部分完成，需逐条复核 A1–A4 是否都已落地并有回归用例
- **B（P1 费用/误杀）**：部分完成，B1–B4 需逐条复核
- **C（huashu-flash 性能冲刺）**：只完成基线 + 棘轮；**优化与集成测试未做**，`perf/报告.md` 未写
- **D（P2/P3 质量项）**：部分完成

### 第一步该做什么

1. 跑一遍基线自检，确认第一批改动没坏：
   `python3 scripts/test_quota.py`、`python3 -m py_compile scripts/*.py plugin/scripts/*.py`、`bash -n scripts/fanout.sh`、`node scripts/publish-npm.mjs --dry-run`
2. 读 `perf/BRIEF.md` + `perf/基线.md` + `perf/实验日志.md`，接着做任务 C
3. 按 A → B → C → D 的顺序补齐未完成项；每一项都要有验证证据
4. 全部验证门槛绿了再 commit / push / release；任一红就停下并在报告里写清原因

### 环境补充

- 本机有 `playwright`（python 包）、`/usr/local/bin/chromium`、`curl 8.5.0`（开着 file/gopher/ftp/dict 协议，这正是 A1 要防的）
- 隔离测试必须用 `D_REACH_*` 环境变量，**严禁读写 `~/.agent-reach/`**
- 不要执行 `'/usr/bin/node' '/home/duanz/.pi/agent/npm/node_modules/@duanz/pi-d-restart/scripts/d-restart.mjs' --delay 3` / `d_restart`，主会话负责
- 不要改 `~/.pi/agent/AGENTS.md`、不要写长期记忆
