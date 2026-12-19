#!/usr/bin/env node
/**
 * d-reach 集成测试（HANDOFF 门槛 5）
 *
 * 覆盖：
 *   1. 注册面：7 个工具 + 2 个命令
 *   2. A1：跳转协议逃逸（HTTP 302 → file://）不得泄漏本地文件
 *   3. A2：渲染器 SSRF 拦截（file: / 127.0.0.1 / localhost / 跳转被拦）
 *   4. A3：私网快照隔离（isPrivate 快照未传 allow_private 不得命中）
 *   5. A4：special.problem 不得当成功、不得落快照
 *   6. quota 聚合：未来挂起 / 过期挂起 / 连败 / 退休渠道 / 未验证
 *   7. withFileLock：并发串行 + 死 PID 回收
 *   8. runCommand：超时 / 中止时连带杀掉孙进程
 *   9. 7 个工具在已中止的 AbortSignal 下不发起网络请求
 *
 * 隔离：HOME 与全部 D_REACH_* 指向 mkdtemp 出来的临时目录，绝不读写 ~/.agent-reach。
 * 用法：node test/integration.mjs [--filter=子串] [--keep]
 */

import { spawn } from "node:child_process";
import { createHash, randomBytes } from "node:crypto";
import { chmodSync, existsSync } from "node:fs";
import { mkdir, mkdtemp, readdir, readFile, rm, unlink, writeFile } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const REPO = resolve(dirname(fileURLToPath(import.meta.url)), "..");
const argv = process.argv.slice(2);
const FILTER = (argv.find((a) => a.startsWith("--filter=")) ?? "").slice(9);
const KEEP = argv.includes("--keep");

// ---------------------------------------------------------------- 隔离环境
// 必须在加载任何插件模块之前设置：plugin/index.ts 的 DATA_DIR 在导入时求值。
const ROOT = await mkdtemp(join(tmpdir(), "dreach-it-"));
const P = {
  home: join(ROOT, "home"),
  store: join(ROOT, "store"),
  cache: join(ROOT, "cache"),
  checks: join(ROOT, "checks"),
  pwa: join(ROOT, "pwa-stub"),
  quota: join(ROOT, "quota.json"),
  health: join(ROOT, "channels.json"),
  dead: join(ROOT, "fetch-dead.json"),
  defaults: join(ROOT, "fanout-defaults.json"),
};
for (const d of [P.home, P.store, P.cache, P.checks, P.pwa]) {
  await mkdir(d, { recursive: true });
}

// 真实 HOME 下的 playwright：隔离 HOME 后 render.mjs 找不到它，先记下来。
const REAL_HOME = process.env.HOME ?? "";
const PW_ENTRY = join(REAL_HOME, ".npm-global", "lib", "node_modules", "playwright", "index.mjs");
const PW_BROWSERS = join(REAL_HOME, ".cache", "ms-playwright");
const HAS_PLAYWRIGHT = existsSync(PW_ENTRY) && existsSync(PW_BROWSERS);

process.env.HOME = P.home;
process.env.USERPROFILE = P.home;
delete process.env.PI_WEB_ACCESS_DIR;
process.env.D_REACH_STORE_DIR = P.store;
process.env.D_REACH_CACHE_DIR = P.cache;
process.env.D_REACH_CHECK_DIR = P.checks;
process.env.D_REACH_QUOTA_FILE = P.quota;
process.env.D_REACH_HEALTH = P.health;
process.env.D_REACH_DEAD_FILE = P.dead;
const LP_SKIP = join(ROOT, "lp-skip.json");
process.env.D_REACH_LP_SKIP_FILE = LP_SKIP;
process.env.D_REACH_DEFAULTS_FILE = P.defaults;
process.env.D_REACH_PWA_DIR = P.pwa;
process.env.D_REACH_SKILL_DIR = REPO;
process.env.D_REACH_ROUTE_CACHE_MS = "0";
if (HAS_PLAYWRIGHT) {
  process.env.DREACH_PLAYWRIGHT = PW_ENTRY;
  process.env.PLAYWRIGHT_BROWSERS_PATH = PW_BROWSERS;
}

// pi-web-access 桩：pwaDir() 只要求 github-extract.ts 存在；
// extract.ts 第一行就抛，稳定制造 routeSpecialUrl 的 problem 路径。
const STUBS = {
  "extract.ts": 'throw new Error("stub: extract 不可用（集成测试桩）");\n',
  "github-extract.ts": "export const stub = true;\n",
  "github-issue-pr.ts": "export const stub = true;\n",
  "youtube-extract.ts": "export const stub = true;\n",
  "video-extract.ts": "export const stub = true;\n",
  "gemini-api.ts": "export const stub = true;\n",
  "gemini-web.ts": "export const stub = true;\n",
  "perplexity.ts": "export const stub = true;\n",
};
for (const [name, body] of Object.entries(STUBS)) {
  await writeFile(join(P.pwa, name), body);
}

// Lightpanda 测试桩：按 LP_TEST_MODE 返回固定 JSON，并可选地记调用次数。
// 用 .cjs 后缀（插件直接 exec 这个文件，走 shebang）。
const LP_STUB = join(ROOT, "lp-stub.cjs");
await writeFile(
  LP_STUB,
  `#!/usr/bin/env node
const fs = require("node:fs");
const args = process.argv.slice(2);
const url = args[args.length - 1];
const mode = process.env.LP_TEST_MODE || "empty";
const NL = String.fromCharCode(10);
if (process.env.LP_TEST_COUNTER) fs.appendFileSync(process.env.LP_TEST_COUNTER, "1" + NL);
const tree = (content, extra) => Object.assign({ url, http_status: 200, title: "stub", content, error: null, bot_challenge: null }, extra || {});
const body = "这是一段足够长的正文段落，用来验证 Lightpanda 档抓到的内容能通过 judge 判定。".repeat(12);
let out;
if (mode === "empty") out = tree("");
else if (mode === "bot") out = tree(["1 RootWebArea '百度安全验证'", ""].join(NL), { http_status: 403, title: "百度安全验证" });
else if (mode === "ok") out = tree(["1 RootWebArea 'stub page'", " 2 paragraph", "  3 '" + body + "'", ""].join(NL));
else if (mode === "redirect") out = tree(["1 RootWebArea 'x'", ""].join(NL), { url: process.env.LP_TEST_REDIRECT });
else out = tree("");
process.stdout.write(JSON.stringify(out));
`,
);
chmodSync(LP_STUB, 0o755);

// ---------------------------------------------------------------- 断言小工具
const results = [];
let current = null;

function fail(msg) {
  const err = new Error(msg);
  err.assertion = true;
  throw err;
}
const A = {
  ok(cond, msg) {
    if (!cond) fail(msg);
  },
  eq(actual, expected, msg) {
    if (actual !== expected) fail(`${msg}：期望 ${JSON.stringify(expected)}，实际 ${JSON.stringify(actual)}`);
  },
  has(haystack, needle, msg) {
    if (!String(haystack).includes(needle)) fail(`${msg}：输出里找不到 ${JSON.stringify(needle)}`);
  },
  hasNot(haystack, needle, msg) {
    if (String(haystack).includes(needle)) fail(`${msg}：输出里不该出现 ${JSON.stringify(needle)}`);
  },
  async rejects(promise, re, msg) {
    try {
      await promise;
    } catch (err) {
      const text = String(err?.message ?? err);
      if (re && !re.test(text)) fail(`${msg}：错误信息不匹配 ${re}，实际 ${text}`);
      return err;
    }
    fail(`${msg}：期望抛错，实际成功返回`);
  },
};

async function test(name, fn) {
  if (FILTER && !name.includes(FILTER)) return;
  current = { name, ok: false, note: "" };
  const t0 = Date.now();
  try {
    const note = await fn();
    current.ok = true;
    current.note = note ?? "";
  } catch (err) {
    current.note = err?.message ?? String(err);
    current.stack = err?.stack;
  }
  current.ms = Date.now() - t0;
  results.push(current);
  const mark = current.ok ? "PASS" : "NG";
  console.log(`  ${mark}  ${name}  (${current.ms}ms)${current.note ? `  — ${current.note}` : ""}`);
  if (!current.ok) console.log(String(current.stack ?? "").split("\n").slice(0, 6).join("\n"));
}

const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const textOf = (res) => (res?.content ?? []).map((c) => c.text ?? "").join("\n");

// ---------------------------------------------------------------- 加载插件
const loaderUrl = join(
  REPO,
  "node_modules/@earendil-works/pi-coding-agent/dist/core/extensions/loader.js",
);
const { loadExtensions } = await import(loaderUrl);
const loaded = await loadExtensions([join(REPO, "plugin/index.ts")], REPO);
const ext = loaded.extensions?.[0];

// 内部函数（A3 单测）走 jiti，和 loader 用同一套 alias。
const EXT_DIR = dirname(loaderUrl);
const { createJiti } = await import(join(EXT_DIR, "jiti-loader.js"));
const jiti = createJiti(import.meta.url, {
  moduleCache: false,
  alias: {
    "@earendil-works/pi-coding-agent": resolve(EXT_DIR, "..", "..", "index.js"),
    "@earendil-works/pi-ai": resolve(EXT_DIR, "pi-ai-extension-view.js"),
    "@earendil-works/pi-ai/compat": resolve(EXT_DIR, "pi-ai-extension-view.js"),
  },
});

async function callTool(name, params, signal) {
  const def = ext.tools.get(name)?.definition;
  if (!def) fail(`工具 ${name} 未注册`);
  return await def.execute(`it-${name}`, params, signal, undefined, undefined);
}

// ---------------------------------------------------------------- 本地 HTTP 桩
const MARKER = `A1_SECRET_${randomBytes(6).toString("hex")}`;
const secretPath = join(ROOT, "secret.txt");
await writeFile(secretPath, `root:x:0:0:root:/root:/bin/bash\n${MARKER}\n`);

// 服务端 HTML 里没有正文，只有一段 JS 往 DOM 里写：模拟 SPA / JS 渲染页。
const JS_PARA = "JS 渲染出来的正文段落，用来证明服务端 HTML 里没有正文、只有浏览器跑完脚本才有内容。";
const JS_SHELL = (() => {
  const paras = Array.from({ length: 20 }, (_, i) => `<p>${i + 1}. ${JS_PARA}</p>`).join("");
  return `<html><head><title>js shell</title></head><body><div id="app"></div>` +
    `<script>document.getElementById("app").innerHTML = ${JSON.stringify(paras)};</script>` +
    `</body></html>`;
})();

const server = createServer((req, res) => {
  if ((req.url ?? "").startsWith("/js-shell")) {
    res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
    res.end(JS_SHELL);
    return;
  }
  if ((req.url ?? "").startsWith("/redir")) {
    res.writeHead(302, { Location: `file://${secretPath}` });
    res.end();
    return;
  }
  res.writeHead(200, { "content-type": "text/html; charset=utf-8" });
  const para =
    `${MARKER} 这是本地桩页面的正文段落，用来验证抓取链路能正常返回内容。` +
    "这一段会被重复多次，让正文长度超过插件判定「空壳页面」的阈值。";
  const body = Array.from({ length: 24 }, (_, i) => `<p>${i + 1}. ${para}</p>`).join("\n");
  res.end(
    `<html><head><title>stub page</title></head><body><article>${body}</article></body></html>`,
  );
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const PORT = server.address().port;
const base = `http://127.0.0.1:${PORT}`;

function runRender(args) {
  return new Promise((resolveRun) => {
    const p = spawn("node", [join(REPO, "plugin/scripts/render.mjs"), ...args], {
      env: process.env,
    });
    let out = "";
    let err = "";
    p.stdout.on("data", (d) => (out += d));
    p.stderr.on("data", (d) => (err += d));
    p.on("close", () => resolveRun({ out: out.trim(), err: err.trim() }));
  });
}

// ---------------------------------------------------------------- 用例
console.log(`\nd-reach 集成测试（临时目录 ${ROOT}）\n`);

await test("1. 注册面：7 工具 + 2 命令", async () => {
  A.eq(loaded.errors?.length ?? 0, 0, "loader 报错");
  A.ok(ext, "没有加载到扩展");
  const tools = [...ext.tools.keys()].sort();
  const want = [
    "d_reach",
    "d_reach_check",
    "d_reach_decide",
    "d_reach_fetch",
    "d_reach_quota",
    "d_reach_social",
    "d_reach_video",
  ];
  A.eq(tools.join(","), want.join(","), "工具注册面");
  const cmds = [...ext.commands.keys()].sort();
  A.eq(cmds.join(","), "reach,reach-deep", "命令注册面");
  return `${tools.length} 工具 / ${cmds.length} 命令`;
});

await test("2. A1：302 → file:// 不得泄漏本地文件", async () => {
  const res = await callTool("d_reach_fetch", {
    url: `${base}/redir`,
    allow_private: true,
    max_chars: 4000,
  });
  const text = textOf(res);
  A.eq(res.isError, true, "跳转到 file:// 必须判失败");
  A.hasNot(text, MARKER, "不得回传本地文件内容");
  A.hasNot(text, "root:x:", "不得回传 /etc/passwd 形态内容");
  const fails = (res.details?.failures ?? [])
    .map((f) => `${f.stage ?? "?"}/${f.cls ?? "?"}`)
    .join(" · ");
  return `失败档：${fails || "(无)"}`.slice(0, 200);
});

await test("3. A1 正向对照：本地正常页可抓 + 二次命中缓存", async () => {
  const first = await callTool("d_reach_fetch", {
    url: `${base}/page`,
    allow_private: true,
    max_chars: 4000,
  });
  A.ok(!first.isError, `正常页应成功，实际：${textOf(first).slice(0, 200)}`);
  A.has(textOf(first), MARKER, "正常页正文");
  A.eq(first.details?.cached, false, "首次不应命中缓存");

  const second = await callTool("d_reach_fetch", {
    url: `${base}/page`,
    allow_private: true,
    max_chars: 4000,
  });
  A.ok(!second.isError, "二次抓取应成功");
  A.eq(second.details?.cached, true, "15 分钟内应命中缓存");
  return `via=${first.details?.via}`;
});

await test("4. A3：私网快照未传 allow_private 不得命中（工具层）", async () => {
  const res = await callTool("d_reach_fetch", { url: `${base}/page`, max_chars: 4000 });
  A.eq(res.isError, true, "私网目标未传 allow_private 必须拒绝");
  A.hasNot(textOf(res), MARKER, "拒绝时不得回传缓存正文");
  return String(res.details?.blocked ?? "").slice(0, 80);
});

await test("5. A3：isPrivate 快照过滤（单元层）", async () => {
  const mod = await jiti.import(join(REPO, "plugin/index.ts"));
  A.ok(typeof mod.saveSnapshot === "function", "saveSnapshot 未导出");
  A.ok(typeof mod.findFreshSnapshot === "function", "findFreshSnapshot 未导出");
  const url = "http://cache-probe.invalid/x";
  const meta = await mod.saveSnapshot(url, "integration-test", `PRIVATE_${MARKER}`, true);
  A.ok(meta, "快照应写入成功");
  A.eq(meta.isPrivate, true, "快照应标记 isPrivate");

  // 文件确实在盘上：否则下面的 null 可能是「没写进去」而不是「被过滤」
  const files = await readdir(P.store);
  A.ok(files.includes(`${meta.id}.md`), "快照正文文件应存在");
  A.has(await readFile(join(P.store, `${meta.id}.md`), "utf8"), MARKER, "快照正文内容");

  const hidden = await mod.findFreshSnapshot(url);
  A.eq(hidden, null, "未传 allowPrivate 不得命中私网快照");
  const shown = await mod.findFreshSnapshot(url, true);
  A.ok(shown && shown.id === meta.id, "传 allowPrivate 应命中同一份快照");
  return `id=${meta.id.slice(0, 17)}…`;
});

await test("6. A2：渲染器 SSRF 拦截（file / 127.0.0.1 / localhost）", async () => {
  const cases = [
    [`file://${secretPath}`, "协议不被允许"],
    [`http://127.0.0.1:${PORT}/page`, "内网/保留 IP"],
    [`http://localhost:${PORT}/page`, "本机主机名"],
  ];
  const seen = [];
  for (const [url, expect] of cases) {
    const { out } = await runRender([url]);
    const parsed = JSON.parse(out.split("\n").pop());
    A.eq(parsed.ok, false, `${url} 应被拦截`);
    A.has(parsed.err, "SSRF_BLOCKED", `${url} 应报 SSRF_BLOCKED`);
    A.has(parsed.err, expect, `${url} 拦截原因`);
    A.hasNot(out, MARKER, `${url} 不得泄漏本地文件`);
    seen.push(parsed.err.replace(/^SSRF_BLOCKED: /, "").slice(0, 24));
  }
  return seen.join(" | ");
});

await test("7. A2：跳转被拦（302 → file:// 不得渲染出内容）", async () => {
  if (!HAS_PLAYWRIGHT) return "跳过：本机没有 playwright（隔离 HOME 后不可见）";
  const { out } = await runRender([`${base}/redir`, "--allow-private"]);
  const parsed = JSON.parse(out.split("\n").pop());
  A.eq(parsed.ok, false, "跳转到 file:// 必须失败");
  A.hasNot(out, MARKER, "不得泄漏本地文件");
  A.hasNot(parsed.text ?? "", "root:x:", "不得泄漏 /etc/passwd 形态内容");
  return String(parsed.err ?? "").split("\n")[0].slice(0, 90);
});

await test("8. A4：special.problem 不得当成功、不得落快照", async () => {
  const pwa = await jiti.import(join(REPO, "plugin/pwa.ts"));
  const gh = await pwa.routeSpecialUrl("https://github.com/dreach-probe/nonexistent", {});
  A.ok(gh, "GitHub URL 应走特殊分流");
  A.eq(gh.problem, true, "桩目录下 GitHub 分流应标 problem");
  A.ok(!/成功/.test(gh.via), "problem 不得伪装成成功档");

  const img = await pwa.routeSpecialUrl("https://cache-probe.invalid/x.png", {});
  A.ok(img, "图片 URL 应走特殊分流");
  A.eq(img.problem, true, "桩目录下图片分流应标 problem");

  // 端到端：problem 之后继续降级；无论如何不得把这次结果当成功写进快照
  const target = "https://cache-probe.invalid/x.png";
  const ac = new AbortController();
  const timer = setTimeout(() => ac.abort(), 6000);
  let res;
  try {
    res = await callTool("d_reach_fetch", { url: target, max_chars: 2000 }, ac.signal);
  } finally {
    clearTimeout(timer);
  }
  const text = textOf(res);
  A.ok(
    res.isError === true || text.includes("已中止"),
    `problem 不得当成功返回，实际：${text.slice(0, 160)}`,
  );
  const metas = (await readdir(P.store)).filter((n) => n.endsWith(".json"));
  for (const n of metas) {
    const meta = JSON.parse(await readFile(join(P.store, n), "utf8"));
    A.ok(meta.url !== target, `不得为 problem 目标落快照：${n}`);
  }
  return `via=${gh.via} / ${img.via}`;
});

await test("9. quota 聚合：挂起分类 + 退休渠道 + 未验证", async () => {
  const rt = await import(join(REPO, "plugin/runtime.ts"));
  const now = new Date("2026-12-06T00:00:00Z");
  const future = new Date(now.getTime() + 90 * 60_000).toISOString();
  const past = new Date(now.getTime() - 90 * 60_000).toISOString();
  const lastOk = new Date(now.getTime() - 3600_000).toISOString();
  const rawHealth = {
    xhs: { last_ok: lastOk, streak_fail: 5, suspend_until: future },
    bili: { last_ok: lastOk, code: "login", suspend_until: future },
    zhihu: { last_ok: lastOk, code: "ratelimit", suspend_until: past },
    bd: { last_ok: lastOk, streak_fail: 9, suspend_until: future },
    yuanbao: { code: "login", suspend_until: future },
    fresh: {},
  };
  const rawQuota = { youcom: { monthly: 3, daily: 1, month: "2026-12" } };
  const sum = rt.summarizeQuotaAndHealth(rawQuota, rawHealth, { now, reserve: 0.3 });
  A.eq(sum.bad.length, 1, "连败挂起应只有 1 路");
  A.has(sum.bad[0], "xhs", "连败挂起渠道");
  A.eq(sum.need.length, 1, "需出手应只有 1 路");
  A.has(sum.need[0], "bili", "需出手渠道");
  A.has(sum.need[0], "要登录", "需出手原因");
  A.eq(sum.expiredSuspensions.join(","), "zhihu", "过期挂起渠道");
  A.eq(sum.unverifiedCount, 1, "未验证计数（bd/yuanbao 退休不计）");
  A.ok(
    sum.lines.some((l) => l.includes("挂起已到期")),
    "输出应提示挂起已到期",
  );
  return `bad=${sum.bad.length} need=${sum.need.length} expired=${sum.expiredSuspensions.length}`;
});

await test("10. withFileLock：并发串行 + 死 PID 回收", async () => {
  const rt = await import(join(REPO, "plugin/runtime.ts"));
  const target = join(ROOT, "lock-target.json");
  let inside = 0;
  let maxInside = 0;
  const order = [];
  const job = (tag) =>
    rt.withFileLock(
      target,
      async () => {
        inside += 1;
        maxInside = Math.max(maxInside, inside);
        order.push(`+${tag}`);
        await sleep(60);
        order.push(`-${tag}`);
        inside -= 1;
        return tag;
      },
      { timeoutMs: 5000 },
    );
  const got = await Promise.all([job("a"), job("b"), job("c")]);
  A.eq(maxInside, 1, "同一路径的锁必须串行");
  A.eq(got.join(""), "abc", "返回值");
  A.eq(order.length, 6, "进出次数");

  // 死 PID 的锁文件应被回收，而不是等满 staleMs
  const deadTarget = join(ROOT, "lock-dead.json");
  const dead = spawn("true", [], { stdio: "ignore" });
  const deadPid = dead.pid;
  await new Promise((r) => dead.on("close", r));
  await writeFile(`${deadTarget}.lock`, `${deadPid}\n${Date.now()}\n`);
  const t0 = Date.now();
  const val = await rt.withFileLock(deadTarget, async () => "recovered", { timeoutMs: 3000 });
  const ms = Date.now() - t0;
  A.eq(val, "recovered", "死锁应被回收");
  A.ok(ms < 1500, `回收应快速，实际 ${ms}ms`);
  return `串行 ok；死锁回收 ${ms}ms`;
});

await test("11. runCommand：超时/中止连带杀掉孙进程", async () => {
  const rt = await import(join(REPO, "plugin/runtime.ts"));
  const pidFile = join(ROOT, "grandchild.pid");
  const script = `sleep 30 & echo $! > ${pidFile}; wait`;

  await A.rejects(
    rt.runCommand("bash", ["-c", script], { timeoutMs: 500, killGraceMs: 200 }),
    /timed out/i,
    "超时",
  );
  await sleep(400);
  const pid1 = Number((await readFile(pidFile, "utf8")).trim());
  A.ok(pid1 > 0, "孙进程 pid 应写入");
  let alive = true;
  try {
    process.kill(pid1, 0);
  } catch {
    alive = false;
  }
  A.ok(!alive, `超时后孙进程 ${pid1} 应已被杀`);

  const pidFile2 = join(ROOT, "grandchild2.pid");
  const script2 = `sleep 30 & echo $! > ${pidFile2}; wait`;
  const ac = new AbortController();
  setTimeout(() => ac.abort(), 300);
  await A.rejects(
    rt.runCommand("bash", ["-c", script2], { signal: ac.signal, killGraceMs: 200 }),
    /abort|已中止/i,
    "中止",
  );
  await sleep(400);
  const pid2 = Number((await readFile(pidFile2, "utf8")).trim());
  let alive2 = true;
  try {
    process.kill(pid2, 0);
  } catch {
    alive2 = false;
  }
  A.ok(!alive2, `中止后孙进程 ${pid2} 应已被杀`);
  return `pid ${pid1} / ${pid2} 均已清理`;
});

await test("12. 7 个工具在已中止的 signal 下不发起网络请求", async () => {
  const ac = new AbortController();
  ac.abort();
  const cases = [
    ["d_reach", { query: "integration test" }],
    ["d_reach_fetch", { url: `${base}/page`, allow_private: true }],
    ["d_reach_quota", {}],
    ["d_reach_social", { platform: "bili" }],
    ["d_reach_decide", {}],
    ["d_reach_check", { queries: ["integration test"] }],
    ["d_reach_video", { url: "https://www.youtube.com/watch?v=dQw4w9WgXcQ" }],
  ];
  const seen = [];
  for (const [name, params] of cases) {
    let res;
    let threw = null;
    try {
      res = await callTool(name, params, ac.signal);
    } catch (err) {
      threw = err;
    }
    if (threw) {
      A.ok(/abort/i.test(String(threw.message ?? threw)), `${name} 只允许抛中止错误，实际：${threw.message}`);
      seen.push(`${name}:throw`);
      continue;
    }
    const text = textOf(res);
    const aborted = res.details?.aborted === true || text.includes("已中止");
    A.ok(aborted, `${name} 应立刻返回中止，实际：${text.slice(0, 120)}`);
    seen.push(`${name}:aborted`);
  }
  return seen.join(" ");
});

await test("13. find 模式只回命中片段，不塞整段正文", async () => {
  const mod = await jiti.import(join(REPO, "plugin/index.ts"));
  const para =
    "这是一段用来撑长正文的填充文字，反复出现，保证全文明显超过一次返回的上限，"
    + "这样「有没有把 12000 字整段塞回去」才测得出差别。";
  const body = Array.from({ length: 40 }, (_, i) => `${i + 1}. ${para}`).join("\n");
  const tail = Array.from({ length: 40 }, (_, i) => `${i + 1}. 后段填充 ${para}`).join("\n");
  const text = `${body}\nNEEDLE_${MARKER}\n${tail}`;
  const meta = await mod.saveSnapshot("http://find-probe.invalid/doc", "integration-test", text, false);

  const slim = await callTool("d_reach_fetch", { id: meta.id, find: `NEEDLE_${MARKER}` });
  const slimText = textOf(slim);
  A.has(slimText, `NEEDLE_${MARKER}`, "命中片段必须回传");
  A.eq(slim.details?.returned, 0, "details.returned 应为 0（没展开正文）");
  A.ok(
    Buffer.byteLength(slimText, "utf8") <= 3600,
    `find 模式返回必须压在 3600B 内，实际 ${Buffer.byteLength(slimText, "utf8")}B`,
  );
  // 命中片段带 ±600 字上下文，但正文开头（第一段）不该被整段塞回来
  A.hasNot(slimText, "1. 这是一段用来撑长正文", "find 模式不应回传正文开头");

  const full = await callTool("d_reach_fetch", { id: meta.id });
  const fullText = textOf(full);
  A.ok(
    Buffer.byteLength(fullText, "utf8") <= 3600,
    `单次返回必须压在 3600B 内（否则会被 context-mode 截掉头部），实际 ${Buffer.byteLength(fullText, "utf8")}B`,
  );
  A.has(fullText, `id=${meta.id}`, "头部元信息必须完整");
  A.has(fullText, "1. 这是一段用来撑长正文", "第一页应包含正文开头");
  A.ok(full.details?.nextOffset > 0, "全文超预算时应给 nextOffset 续读");
  // 按 nextOffset 翻页，拼回来应覆盖中间的 NEEDLE 和全文结尾
  let cursor = full.details.nextOffset;
  let pages = 1;
  let sawTail = false;
  let sawNeedle = fullText.includes(`NEEDLE_${MARKER}`);
  while (cursor !== null && cursor !== undefined && pages < 50) {
    const next = await callTool("d_reach_fetch", { id: meta.id, offset: cursor });
    const t = textOf(next);
    A.ok(
      Buffer.byteLength(t, "utf8") <= 3600,
      `续读页也必须 <= 3600B，实际 ${Buffer.byteLength(t, "utf8")}B`,
    );
    if (t.includes("后段填充")) sawTail = true;
    if (t.includes(`NEEDLE_${MARKER}`)) sawNeedle = true;
    cursor = next.details?.nextOffset;
    pages++;
  }
  A.ok(sawNeedle, "按 nextOffset 翻页应能读到中间的 NEEDLE");
  A.ok(sawTail, "按 nextOffset 翻页应能读到全文结尾");
  return `find=${slimText.length} 字 / 第一页=${fullText.length} 字 / 共 ${pages} 页`;
});

// ------------------------------------------------- Lightpanda 档（新档）
const withLp = async (mode, counter, fn, opts = {}) => {
  // 备忘录是跨请求的：默认每个用例先清空，免得用例 15 的「127.0.0.1 反爬」串到 16/19
  if (!opts.keepMemo) await unlink(LP_SKIP).catch(() => {});
  process.env.D_REACH_LIGHTPANDA = LP_STUB;
  process.env.LP_TEST_MODE = mode;
  process.env.LP_TEST_COUNTER = counter;
  try {
    return await fn();
  } finally {
    delete process.env.D_REACH_LIGHTPANDA;
    delete process.env.LP_TEST_MODE;
    delete process.env.LP_TEST_COUNTER;
    delete process.env.LP_TEST_REDIRECT;
  }
};
const countCalls = async (file) =>
  existsSync(file) ? (await readFile(file, "utf8")).split("\n").filter(Boolean).length : 0;

await test("14. Lightpanda 空输出 → 必须继续落到 Playwright", async () => {
  if (!HAS_PLAYWRIGHT) return "跳过：本机没有 playwright（隔离 HOME 后不可见）";
  const counter = join(ROOT, "lp-count-14");
  const res = await withLp("empty", counter, () =>
    callTool("d_reach_fetch", { url: `${base}/js-shell?case=14`, allow_private: true, max_chars: 4000 }),
  );
  A.ok(!res.isError, `应由后档拿到正文，实际：${textOf(res).slice(0, 200)}`);
  A.eq(res.details?.via, "Playwright 本地渲染", "空输出后必须由 Playwright 接管");
  A.has(textOf(res), JS_PARA.slice(0, 20), "正文由浏览器渲染得到");
  A.has(textOf(res), "Lightpanda 渲染", "失败档里应写明先试过 Lightpanda");
  const n = await countCalls(counter);
  A.eq(n, 2, "空输出只允许重试一次（共 2 次调用）");
  return `调用 ${n} 次 → via=${res.details?.via}`;
});

await test("15. Lightpanda 风控页 → 不重试，继续落到 Playwright", async () => {
  if (!HAS_PLAYWRIGHT) return "跳过：本机没有 playwright（隔离 HOME 后不可见）";
  const counter = join(ROOT, "lp-count-15");
  const res = await withLp("bot", counter, () =>
    callTool("d_reach_fetch", { url: `${base}/js-shell?case=15`, allow_private: true, max_chars: 4000 }),
  );
  A.ok(!res.isError, `风控页后应由后档拿到正文，实际：${textOf(res).slice(0, 200)}`);
  A.eq(res.details?.via, "Playwright 本地渲染", "风控页后必须由 Playwright 接管");
  const n = await countCalls(counter);
  A.eq(n, 1, "风控页不得重试（只调用 1 次）");
  A.has(textOf(res), "Lightpanda 渲染（反爬/验证码）", "风控页应被记成反爬档");
  return `调用 ${n} 次 → via=${res.details?.via}`;
});

await test("16. Lightpanda 达标 → 直接采用，且正文不含结构标记", async () => {
  const counter = join(ROOT, "lp-count-16");
  const res = await withLp("ok", counter, () =>
    callTool("d_reach_fetch", { url: `${base}/js-shell?case=16`, allow_private: true, max_chars: 4000 }),
  );
  A.ok(!res.isError, `应成功，实际：${textOf(res).slice(0, 200)}`);
  A.eq(res.details?.via, "Lightpanda 本地渲染", "达标时应采用 Lightpanda");
  const text = textOf(res);
  A.hasNot(text, "RootWebArea", "清洗必须去掉结构角色");
  A.hasNot(text, "[i]", "清洗必须去掉 [i] 标记");
  A.has(text, "这是一段足够长的正文段落", "正文必须保留");
  A.ok((await countCalls(counter)) === 1, "正文够长时不得重试");
  return `via=${res.details?.via} chars=${res.details?.chars}`;
});

await test("17. 私网 URL 未传 allow_private → Lightpanda 一次都不调用", async () => {
  const counter = join(ROOT, "lp-count-17");
  const res = await withLp("ok", counter, () =>
    callTool("d_reach_fetch", { url: `${base}/page`, max_chars: 4000 }),
  );
  A.eq(res.isError, true, "私网目标必须拒绝");
  A.eq(await countCalls(counter), 0, "拒绝时不得调用本机渲染档");
  return String(res.details?.blocked ?? "").slice(0, 60);
});

await test("18. Lightpanda 跳转进内网 → 必须拦下（单元层）", async () => {
  const mod = await jiti.import(join(REPO, "plugin/index.ts"));
  A.ok(typeof mod.viaLightpanda === "function", "viaLightpanda 未导出");
  process.env.D_REACH_LIGHTPANDA = LP_STUB;
  process.env.LP_TEST_MODE = "redirect";
  process.env.LP_TEST_REDIRECT = `http://127.0.0.1:${PORT}/page`;
  try {
    const err = await A.rejects(
      mod.viaLightpanda("https://example.com/"),
      /跳转被拦下/,
      "最终 URL 落在内网必须拒绝",
    );
    A.eq(err.cls, "network", "应归网络类失败");
    var errMsg = String(err.message).split("\n")[0].slice(0, 70);
  } finally {
    delete process.env.D_REACH_LIGHTPANDA;
    delete process.env.LP_TEST_MODE;
    delete process.env.LP_TEST_REDIRECT;
  }
  const cleaned = mod.cleanSemanticTree(
    "1 RootWebArea 'Title'\n 2 [i] link 'Learn more'\n 3 paragraph\n  4 'body text'\n 5 image",
  );
  A.eq(cleaned, "Title\nLearn more\nbody text", "清洗结果");
  return `跳转被拦：${errMsg} | 清洗=${cleaned.split("\n").join("/")}`;
});

await test("19. 风控结论进备忘录 → 同站第二次不再调 Lightpanda", async () => {
  if (!HAS_PLAYWRIGHT) return "跳过：本机没有 playwright（隔离 HOME 后不可见）";
  const counter = join(ROOT, "lp-count-19");
  const first = await withLp("bot", counter, () =>
    callTool("d_reach_fetch", { url: `${base}/js-shell?case=19a`, allow_private: true, max_chars: 4000 }),
  );
  A.eq(await countCalls(counter), 1, "第一次要真试一次");
  A.has(textOf(first), "Lightpanda 渲染（反爬/验证码）", "第一次应记成反爬档");

  const second = await withLp(
    "bot",
    counter,
    () =>
      callTool("d_reach_fetch", { url: `${base}/js-shell?case=19b`, allow_private: true, max_chars: 4000 }),
    { keepMemo: true },
  );
  A.ok(!second.isError, `第二次也要拿到正文，实际：${textOf(second).slice(0, 160)}`);
  A.eq(second.details?.via, "Playwright 本地渲染", "第二次由 Playwright 接管");
  A.eq(await countCalls(counter), 1, "6 小时内同站不应再捶 Lightpanda");
  A.hasNot(textOf(second), "Lightpanda 渲染（反爬/验证码）", "跳过时不该再记一次失败档");
  return `第一次 1 次调用，第二次 0 次 → via=${second.details?.via}`;
});

// ---------------------------------------------------------------- 收尾
server.close();
const failed = results.filter((r) => !r.ok);
console.log(
  `\n${failed.length === 0 ? "全部通过" : "有失败"}：${results.length - failed.length}/${results.length}\n`,
);
if (failed.length === 0 && !KEEP) {
  await rm(ROOT, { recursive: true, force: true });
} else {
  console.log(`临时目录保留：${ROOT}\n`);
}
process.exit(failed.length === 0 ? 0 : 1);
