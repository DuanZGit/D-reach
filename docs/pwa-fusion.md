# d-reach × pi-web-access 融合设计

> 目标：用户只看到 **d-reach 一套工具**，pi-web-access 的独有能力并进 d-reach。
> 实现：`plugin/pwa.ts`（新文件，不改 `index.ts` 已有函数）+ 几行注册/分流接线。
> 依据：pi-web-access v0.48（MIT，© Nico Bailon）源码与 README 实测（2026-12）。

## 1. 能力对照表

| pi-web-access 能力 | d-reach 现状 | 融合方式 | 理由 |
| --- | --- | --- | --- |
| `web_search`（多 provider 搜索 + responseId 存结果） | `d_reach` fanout 20+ 通道，**通道更多**、中英双查、免 key 优先 | **放弃** | 功能已被覆盖且更强；pi-web-access 的价值在 provider key，而 d-reach 通道自带。 |
| `fetch_content` 普通网页 Readability / RSC / defuddle 正文 | 十档降级（微信/cookie/curl/Playwright/TinyFish/Parallel/Jina/markdown.new/BrightData/archive）+ 微信、GBK、iframe | **复用 import**，作为**可选第 11 档** `extractReadable()` | 它的 Readability+RSC 对 Next.js/SPA 正文比 Jina 干净；但不该抢在现有十档前面（十档有 cookie/微信这些它没有的能力）。 |
| GitHub 仓库/`/tree/`/`/blob/` URL → 本地 clone + 真实文件内容 | 只有 `gh` 搜索（`gh` 通道），没有 clone | **复用 import** `github-extract.ts` | 需要 pi-web-access 的 clone 缓存、350MB 阈值、commit SHA、私有库走 `gh`。重写没意义。 |
| GitHub PR / issue（含 review thread、checks、评论锚点） | 无 | **复用 import** `github-issue-pr.ts`（`gh pr view` 优先，REST 兜底） | 同上，且它处理了 `gh` 版本字段兼容。 |
| YouTube 视频理解（Gemini → Gemini Web → Perplexity 兜底） | 只有 yt-dlp 字幕通道 | **复用 import** `youtube-extract.ts` | Gemini 视频理解没有替代品；凭据检测后无凭据给清晰提示。 |
| 本地视频文件理解 | 无 | **复用 import** `video-extract.ts` | 同上（50MB 内走 Gemini Files API）。 |
| 视频截帧（timestamp/frames，ffmpeg/yt-dlp） | 无 | **复用 import** `youtube-extract.ts` + `video-extract.ts` 的截帧函数 | 纯本地 ffmpeg，无凭据也能用，价值高。 |
| PDF → Markdown（endpoint / Datalab / Gemini / unpdf 四引擎） | `scripts/pdf2text.py` 抽文字层（扫描件明说需 OCR） | **放弃（暂缓）** | 四引擎全要额外凭据/服务；本地 `unpdf` 与现有 pdf2text 能力重叠。扫描件要 OCR 时再评估接 Datalab。 |
| 直链图片（解码 + 缩略图给模型看） | 十档会把二进制当正文/失败 | **复用 import** `extract.ts`，返回尺寸/mime 文字元信息 | 只回文字元信息（`d_reach_fetch` 返回纯文本）；要看图让 agent 直接读该 URL。 |
| `get_search_content`（responseId 分页/查找） | 无（d-reach 结果直接内联，`d_reach_fetch` 有 `max_chars` 截断） | **放弃** | d-reach 的设计是「一次给全 + 截断」，没有跨调用存全文的缓存层；引入它要复制整套 web-search-cache（1h TTL / 128 条 / 128MiB）。收益不足以抵消复杂度。 |
| `source_check`（claim → 带 offset/hash 的段落证据） | 无 | **独立实现**为 `d_reach_check` | 它的编排层与自己的搜索/缓存/curator 耦合；语义层是纯函数但价值在流程。用 d-reach fanout + `fetchUrl` 重写更短也更一致。 |
| `mode: "answer"` / `mode: "extract"`（另找模型读页面/结构化取值） | 无 | **放弃** | 需要 `fetch.answerProvider/answerModel` 配置和 Pi 模型注册表，且把页面内容发给第三方模型；当前需求没到。 |
| curator 服务器 / `/websearch` 面板 / activity monitor | 无 | **放弃** | 交互式 UI，与「一套工具」目标无关。 |
| `web_enable` 动态工具加载 | 无 | **放弃** | 只在需要延迟暴露工具时有意义；融合后 d-reach 工具数量不变（+2）。 |

## 2. 最终用户看到的工具清单

| 工具 | 来源 | 说明 |
| --- | --- | --- |
| `d_reach` | d-reach | 多通道中英双语搜索（不变） |
| `d_reach_fetch` | d-reach + pwa | 十档抓取；**新增**：GitHub 仓库/文件/PR/issue、YouTube、本地视频、直链图片先分流 |
| `d_reach_quota` | d-reach | 额度（不变） |
| `d_reach_social` | d-reach | B站/小红书（不变） |
| `d_reach_decide` | d-reach | 通道决策（不变） |
| `d_reach_check` | **新** | 对应 `source_check`：claim → 带 offset/sha 的段落证据 |
| `d_reach_video` | **新** | YouTube/本地视频理解 + 截帧（`prompt`/`timestamp`/`frames`）；`d_reach_fetch` 没有 prompt 参数，所以单独开一个 |

pi-web-access 的 4 个工具（`web_search`、`fetch_content`、`get_search_content`、`source_check`）全部隐藏，见下节。

## 3. 需要改的用户配置（由主会话执行，本分支不改）

### 3.1 隐藏 pi-web-access 的 4 个工具

配置文件：`~/.pi/agent/web-search.json`（该文件当前只有 `ssrf.allowRanges`）。
**保留** `packages` 里的 `npm:pi-web-access`，只关工具：

```json
{
  "ssrf": {
    "allowRanges": ["198.18.0.0/15"]
  },
  "tools": {
    "webSearch": { "enabled": false },
    "sourceCheck": { "enabled": false },
    "fetchContent": { "enabled": false },
    "getSearchContent": { "enabled": false }
  }
}
```

依据：pi-web-access `index.ts` 用 `isToolEnabled(config, "webSearch" | "sourceCheck" | "fetchContent" | "getSearchContent")` 决定是否 `registerTool`；关掉后工具不注册，但包内模块仍可被 `plugin/pwa.ts` import。
改完需**重启 pi** 生效（工具注册在扩展加载时决定）。

### 3.2 为什么不直接从 `settings.json` 的 `packages` 移除 `npm:pi-web-access`

`~/.pi/agent/settings.json` 里现在是 `"packages": ["../../sol-pi", "npm:pi-web-access", ...]`。

| 做法 | 代价 |
| --- | --- |
| 只关 `tools.*.enabled`（推荐） | 包仍在，`plugin/pwa.ts` 能 import 它的 GitHub/视频模块；升级 pi-web-access 时融合能力跟着升级。代价：包还在磁盘上、`/websearch` 等命令仍可用（命令开关在 `commands.*`，需要时也可关）。 |
| 从 packages 移除 | **GitHub 克隆 / YouTube / 本地视频 / 图片全部失效**，`routeSpecialUrl` 会返回「找不到已安装的 pi-web-access」。除非把 37k 行复制进 `plugin/vendor/`，否则不能移除。同时失去它的依赖（`unpdf`、`@mozilla/readability`、`defuddle`、`linkedom`、`turndown`、`undici` 等）与升级。 |

如果将来确实要彻底去掉这个包：把 `github-extract.ts`、`github-issue-pr.ts`、`github-api.ts`、`youtube-extract.ts`、`video-extract.ts`、`extract.ts` 及其依赖闭包复制到 `plugin/vendor/pi-web-access/`，保留 `LICENSE` 与版权头，并把 `pwaDir()` 指向 vendor 目录。当前不这么做：复制闭包涉及 20+ 文件、依赖 pi 的 jiti 与 `web-search.json`，维护成本高于收益。

## 4. 接线（主会话合并时做）

1. `plugin/index.ts` 头部（已在本分支加好）：
   ```ts
   import { registerPwaTools } from "./pwa.ts";
   ```
2. `plugin/index.ts` 末尾 `export default function dReachExtension(pi: ExtensionAPI)` 内，现有 `pi.registerTool(...)` 之后（已在本分支加好）：
   ```ts
   registerPwaTools(pi, fetchUrl);
   ```
3. **唯一需要新加的一处**：`fetchUrl` 开头（`plugin/index.ts:2050` 附近，`const EC_HOSTS = [...]` 之前）：
   ```ts
   const special = await routeSpecialUrl(url, { maxChars });
   if (special)
     return {
       ok: true as const,
       got: { via: special.via, text: special.text, chars: special.chars },
       skipped: [],
     };
   ```
   同时把头部 import 改成 `import { registerPwaTools, routeSpecialUrl } from "./pwa.ts";`。
   > 这段改动属于「抓取段」，由主会话在同事的抓取段改完之后合并，避免冲突。本分支只在 `/tmp/drp2` 的副本里验证过它可行（`d_reach_fetch` 对 GitHub blob URL 返回 `via: GitHub 克隆`）。
4. 可选第 11 档（普通网页兜底），插在 `attempts` 数组 `archive.today` 之后：
   ```ts
   ["pi-web-access 正文", async () => extractReadable(url, maxChars)],
   ```
   `extractReadable()` 返回 `{ via, text, chars } | null`，与十档约定一致。

## 5. 风险

1. **依赖 pi-web-access 的私有实现细节**：`plugin/pwa.ts` import 的是它的 `.ts` 源文件（靠 pi 的 jiti 转译），不是公开 API。它升级改内部函数名/签名时，融合层会在运行时抛错（`loadPwaModules()` 的错误会变成「GitHub 克隆失败：…」这类可读文本，不会崩进程）。缓解：`D_REACH_PWA_DIR` 可指向任意版本；升级后跑一次 `routeSpecialUrl` 冒烟。
2. **Node 直接跑不了**：`node: ERR_UNSUPPORTED_NODE_MODULES_TYPE_STRIPPING` —— 只有 pi 的 jiti 能 import `node_modules` 里的 `.ts`。所以 `pwa.ts` 必须在 pi 扩展运行时里用，独立脚本测试要走 jiti（见 README 测试段）。
3. **模块循环 import**：`extract.ts` 与 `github-extract.ts` / `youtube-extract.ts` 互相引用，**并发 import 会拿到半初始化模块**（实测报 `Cannot access 'NON_CODE_SEGMENTS' before initialization` / `undefined.join`）。`loadPwaModules()` 因此改成顺序 await，勿改回 `Promise.all`。
4. **视频需要凭据**：整片理解要 Gemini API key / Gemini Web 登录态 / Perplexity key；都没有时 `d_reach_video` 返回可执行说明（`isError: true`），截帧不需要凭据。缺 `ffmpeg`/`yt-dlp` 时只有截帧不可用。
5. **GitHub clone 落盘**：clone 到 `${tmpdir}/pi-github-repos/`，pi-web-access 自己按 session 清理；d-reach 侧不清理。长期跑会占磁盘，需要时在 `web-search.json` 设 `githubClone.clonePath`。
6. **SSRF/域名策略**：复用 `extract.ts` 时沿用它的 SSRF guard 与 `fetchContent.domainPolicy`；`web-search.json` 里已有 `ssrf.allowRanges` 会影响它。
7. **`d_reach_check` 不做语义判定**：只给 `unclear`（有段落）/ `missing-evidence`（无段落），与 `source_check` 的定位一致；结论仍由模型按出处判读。

## 6. 验证（已做）

在 `/tmp/drp2`（`plugin/` 副本 + `scripts/` 软链 + `/tmp/drp2-shim.mjs`）用 jiti 跑：

| 用例 | 结果 |
| --- | --- |
| 工具注册 | `d_reach, d_reach_fetch, d_reach_quota, d_reach_social, d_reach_decide, d_reach_check, d_reach_video` |
| `https://github.com/sindresorhus/is-online` | `via: GitHub 克隆`，4756 字符，含 `Repository cloned to: /tmp/pi-github-repos/...` |
| `.../blob/main/index.js` | `via: GitHub 克隆`，5325 字符，含文件正文（`publicIpv4`） |
| `.../issues/60` | `via: GitHub PR/Issue`，514 字符（`gh` 可用时走 `gh issue view`） |
| `https://youtu.be/dQw4w9WgXcQ` | `via: YouTube 视频理解`，无凭据 → 清晰说明（`problem: true`，不崩） |
| `/tmp/t6.mp4` + `frames: 2` | 2 张 JPEG，`timestamps: [1.5, 4.5]`，无需凭据 |
| 直链 PNG | `via: 图片`，返回尺寸/mime |
| 普通网页 URL | `routeSpecialUrl` 返回 `null`（交回十档） |
| `extractReadable(docs.python.org/...)` | `via: pi-web-access 正文`，13994 字符 |
| `d_reach_check("Python 3.13 移除了 GIL")` | `status: unclear`，5 来源 / 15 段落，artifact 落盘 `~/.agent-reach/checks/chk-*.json` |
| `d_reach_fetch` 接上分流后抓 GitHub blob URL | `via: GitHub 克隆`，5325 字符 |

LSP：`pilens_diagnostics(source=lsp, scope=paths, paths=[plugin/index.ts, plugin/pwa.ts])` → 0 error；
剩余 warning 全是环境类（工作区无 `node_modules`/`tsconfig` 导致的 `TS2307` 找不到 `node:*` 与 `@earendil-works/*`、`TS2580` 找不到 `process`）与既有 `index.ts` 的隐式 any，非本次新增代码的缺陷。
