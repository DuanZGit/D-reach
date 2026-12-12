#!/usr/bin/env node
/**
 * d_reach_fetch 抓取链路测速台（huashu-flash 口径的 CLI 版）。
 *
 * 核心操作：一次 d_reach_fetch(url) → 返回合格正文（judge 通过，details.via 有档位）。
 * 起点 = tool.execute 调用；终点 = execute 返回且 details.via 存在。
 *
 * 用法：
 *   node perf/2026-12-12-fetch/bench/fetch-bench.mjs \
 *     --plugin /tmp/dreach-base/plugin/index.ts \
 *     --runs 5 --out perf/2026-12-12-fetch/raw/base-1.json [--only=substr] [--gap 2000]
 *
 * 隔离：HOME 与全部 D_REACH_* 指向 mkdtemp，绝不读写 ~/.agent-reach。
 * 礼貌：同一 host 两次请求间隔 ≥ --gap（默认 2000ms）。
 */
import { mkdir, mkdtemp, unlink, writeFile } from "node:fs/promises";
import { existsSync } from "node:fs";
import { dirname, join, resolve } from "node:path";
import { tmpdir } from "node:os";
import { fileURLToPath } from "node:url";

const HERE = dirname(fileURLToPath(import.meta.url));
const REPO = resolve(HERE, "..", "..", "..");
const argv = process.argv.slice(2);
const arg = (name, dflt) => {
  const hit = argv.find((a) => a.startsWith(`--${name}=`));
  if (hit) return hit.slice(name.length + 3);
  const i = argv.indexOf(`--${name}`);
  return i >= 0 ? argv[i + 1] : dflt;
};
const PLUGIN = resolve(arg("plugin", join(REPO, "plugin/index.ts")));
const RUNS = Number(arg("runs", 5));
const GAP = Number(arg("gap", 2000));
const ONLY = arg("only", "");
const KEEP_DEAD = argv.includes("--keep-dead");
const OUT = arg("out", join(HERE, "..", "raw", "run.json"));
const URLS_FILE = resolve(arg("urls", join(HERE, "urls.json")));

// ---------------------------------------------------------------- 隔离环境
const ROOT = await mkdtemp(join(tmpdir(), "dreach-bench-"));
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
for (const d of [P.home, P.store, P.cache, P.checks, P.pwa]) await mkdir(d, { recursive: true });

const REAL_HOME = process.env.HOME ?? "";
const PW_ENTRY = join(REAL_HOME, ".npm-global", "lib", "node_modules", "playwright", "index.mjs");
const PW_BROWSERS = join(REAL_HOME, ".cache", "ms-playwright");
if (existsSync(PW_ENTRY) && existsSync(PW_BROWSERS)) {
  process.env.DREACH_PLAYWRIGHT = PW_ENTRY;
  process.env.PLAYWRIGHT_BROWSERS_PATH = PW_BROWSERS;
}
// 隔离 HOME 后 homedir() 变临时目录，Lightpanda 会找不到：先把真实路径钉住
process.env.D_REACH_LIGHTPANDA =
  process.env.D_REACH_LIGHTPANDA || join(REAL_HOME, ".local", "bin", "lightpanda");
process.env.HOME = P.home;
process.env.USERPROFILE = P.home;
delete process.env.PI_WEB_ACCESS_DIR;
process.env.D_REACH_STORE_DIR = P.store;
process.env.D_REACH_CACHE_DIR = P.cache;
process.env.D_REACH_CHECK_DIR = P.checks;
process.env.D_REACH_QUOTA_FILE = P.quota;
process.env.D_REACH_HEALTH = P.health;
process.env.D_REACH_DEAD_FILE = P.dead;
process.env.D_REACH_DEFAULTS_FILE = P.defaults;
process.env.D_REACH_PWA_DIR = P.pwa;
process.env.D_REACH_SKILL_DIR = REPO;
// 死档记录会跳过已确认失败的档，这会让测量失真（第二次起不再试那一档）
process.env.D_REACH_DEAD_TTL_MS = "0";
// pwa 桩：让 routeSpecialUrl 稳定失败并把原因记进 skipped，不影响常规通道
await writeFile(join(P.pwa, "github-extract.ts"), "export const stub = true;\n");
await writeFile(join(P.pwa, "extract.ts"), 'throw new Error("bench: stub");\n');

// ---------------------------------------------------------------- 加载插件
const loaderUrl = join(
  REPO,
  "node_modules/@earendil-works/pi-coding-agent/dist/core/extensions/loader.js",
);
const { loadExtensions } = await import(loaderUrl);
const loaded = await loadExtensions([PLUGIN], REPO);
const ext = loaded.extensions?.[0];
if (!ext) throw new Error("插件未加载");
const def = ext.tools.get("d_reach_fetch")?.definition;
if (!def) throw new Error("d_reach_fetch 未注册");

const urls = JSON.parse(await (await import("node:fs/promises")).readFile(URLS_FILE, "utf8"));
const list = urls.filter((u) => !ONLY || u.id.includes(ONLY) || u.url.includes(ONLY));

const lastHit = new Map();
async function polite(url) {
  const host = new URL(url).host;
  const prev = lastHit.get(host) ?? 0;
  const wait = prev + GAP - Date.now();
  if (wait > 0) await new Promise((r) => setTimeout(r, wait));
  lastHit.set(host, Date.now());
}

const textOf = (res) => (res?.content ?? []).map((c) => c.text ?? "").join("\n");
const out = { plugin: PLUGIN, runs: RUNS, gap: GAP, started: new Date().toISOString(), results: [] };

for (const item of list) {
  const rec = { id: item.id, url: item.url, runs: [] };
  for (let i = 0; i < RUNS; i++) {
    await polite(item.url);
    // 每轮都当冷启动：清掉死档记录，避免前一轮判过的「登录/反爬」让后一轮少跑几档
    if (!KEEP_DEAD) await unlink(P.dead).catch(() => {});
    const t0 = Date.now();
    let res = null;
    let err = null;
    try {
      res = await def.execute(`bench-${i}`, { url: item.url, fresh: true }, undefined, undefined, undefined);
    } catch (e) {
      err = e?.message ?? String(e);
    }
    const ms = Date.now() - t0;
    const d = res?.details ?? {};
    rec.runs.push({
      ms,
      ok: !!res && !res.isError,
      via: d.via ?? null,
      rssMb: Math.round(process.memoryUsage().rss / 1048576),
      chars: d.chars ?? null,
      secs: d.secs ?? null,
      failures: d.failures ? d.failures.map((f) => `${f.stage}:${f.cls}`) : null,
      err,
      textHead: err ? null : textOf(res).slice(0, 400),
    });
    console.log(
      `${item.id} #${i + 1} ${ms}ms ${rec.runs.at(-1).ok ? "ok" : "FAIL"} via=${d.via ?? "-"} chars=${d.chars ?? "-"}${err ? ` err=${err}` : ""}`,
    );
  }
  out.results.push(rec);
  await writeFile(OUT, JSON.stringify(out, null, 1));
}

// ---------------------------------------------------------------- 分位数
function pct(arr, p) {
  if (!arr.length) return null;
  const s = [...arr].sort((a, b) => a - b);
  const idx = Math.min(s.length - 1, Math.ceil((p / 100) * s.length) - 1);
  return s[Math.max(0, idx)];
}
out.summary = out.results.map((r) => {
  const okRuns = r.runs.filter((x) => x.ok);
  const runsRss = r.runs.map((x) => x.rssMb ?? 0);
  const times = r.runs.map((x) => x.ms);
  return {
    id: r.id,
    url: r.url,
    n: r.runs.length,
    ok: okRuns.length,
    via: [...new Set(okRuns.map((x) => x.via))],
    rssMaxMb: Math.max(...runsRss),
    p50: pct(times, 50),
    p75: pct(times, 75),
    p95: pct(times, 95),
  };
});
await mkdir(dirname(OUT), { recursive: true });
await writeFile(OUT, JSON.stringify(out, null, 1));
console.log(JSON.stringify(out.summary, null, 1));