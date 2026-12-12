#!/usr/bin/env node
/**
 * d_reach 检索端到端测速台（2026-12-12 冲刺）
 *
 * 口径：从调用 d_reach 工具开始，到「全部通道合并完、返回结果」为止（= 工具 execute 墙钟）。
 * 一次真实检索会打外网通道，默认用 4 路免费底座（tf/parallel/anysearch/tavily）。
 *
 * 用法：
 *   node perf/2026-12-12-search/bench.mjs --label A --tree . --runs 5 \
 *        --queries "q1|q2|..." --channels tf,parallel,anysearch,tavily --out runs/A.json
 *
 * 隔离：HOME 保持真实（load_key.sh 要从 ~/.config/agents/env 取 key），
 *       但所有 D_REACH_* 状态路径都改到临时目录 —— 不写 ~/.agent-reach。
 * 计时：D_REACH_TIMING=1，插件与 fanout.sh 把分段耗时追加到临时 timing.jsonl。
 */

import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, mkdirSync, mkdtempSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join, resolve } from "node:path";

const argv = process.argv.slice(2);
const arg = (name, dflt) => {
  const i = argv.indexOf(`--${name}`);
  return i >= 0 && argv[i + 1] !== undefined ? argv[i + 1] : dflt;
};
const TREE = resolve(arg("tree", process.cwd()));
const LABEL = arg("label", "A");
const RUNS = Number(arg("runs", "5"));
const QUERIES = arg(
  "queries",
  "Bambu Studio 导入自定义预设 JSON 格式|react server components streaming performance|2026 家用 NAS 选购 推荐|Claude Code hooks 怎么用|best mechanical keyboard for programming 2026",
).split("|");
const CHANNELS = arg("channels", "tf,parallel,anysearch,tavily");
const PROFILE = arg("profile", "auto");
const GAP_MS = Number(arg("gap", "3000"));
const OUT = arg("out", join(TREE, "perf/2026-12-12-search/runs", `${LABEL}.json`));
const SKIP_FIRST = arg("skip-first", "1") === "1";

// ------------------------------------------------------------ 隔离环境
const ROOT = mkdtempSync(join(tmpdir(), "dreach-bench-"));
const P = {
  home: process.env.HOME,
  store: join(ROOT, "store"),
  cache: join(ROOT, "cache"),
  checks: join(ROOT, "checks"),
  quota: join(ROOT, "quota.json"),
  health: join(ROOT, "channels.json"),
  dead: join(ROOT, "fetch-dead.json"),
  social: join(ROOT, "social-last.json"),
  lastRun: join(ROOT, "last-run.md"),
  history: join(ROOT, "history.jsonl"),
  probe: join(ROOT, "quota-probe.log"),
  timing: join(ROOT, "timing.jsonl"),
};
for (const d of [P.store, P.cache, P.checks]) mkdirSync(d, { recursive: true });

process.env.D_REACH_STORE_DIR = P.store;
process.env.D_REACH_CACHE_DIR = P.cache;
process.env.D_REACH_CHECK_DIR = P.checks;
process.env.D_REACH_QUOTA_FILE = P.quota;
process.env.D_REACH_HEALTH = P.health;
process.env.D_REACH_DEAD_FILE = P.dead;
process.env.D_REACH_SOCIAL_LAST = P.social;
process.env.D_REACH_LAST_RUN = P.lastRun;
process.env.D_REACH_HISTORY = P.history;
process.env.D_REACH_PROBE_LOG = P.probe;
process.env.D_REACH_SKIP_PROBE = "1";
process.env.D_REACH_TIMING = "1";
process.env.D_REACH_TIMING_FILE = P.timing;
process.env.D_REACH_SKILL_DIR = TREE;
process.env.D_REACH_SOURCE = `bench:${LABEL}`;
delete process.env.D_REACH_ROUTE_CACHE_MS; // 保持生产默认（30s 缓存）
writeFileSync(P.timing, "");

// ------------------------------------------------------------ 加载插件
const loaderUrl = join(
  TREE,
  "node_modules/@earendil-works/pi-coding-agent/dist/core/extensions/loader.js",
);
const { loadExtensions } = await import(loaderUrl);
const loaded = await loadExtensions([join(TREE, "plugin/index.ts")], TREE);
const ext = loaded.extensions?.[0];
if (!ext) {
  console.error("插件未注册");
  process.exit(1);
}
const def = ext.tools.get("d_reach")?.definition;
if (!def) {
  console.error("d_reach 工具未注册");
  process.exit(1);
}

// ------------------------------------------------------------ 真实模型（改写用）
const { ModelRuntime } = await import(
  join(TREE, "node_modules/@earendil-works/pi-coding-agent/dist/index.js")
);
const runtime = await ModelRuntime.create();
const provider = process.env.PI_PROVIDER || "";
const modelId = process.env.PI_MODEL || "";
let model = provider && modelId ? runtime.getModel(provider, modelId) : undefined;
if (!model) {
  const avail = await runtime.getAvailable();
  model = avail[0];
}
if (!model) {
  console.error("找不到可用模型，无法测 rewriteQuery");
  process.exit(1);
}
const ctx = { modelRegistry: runtime, model };

// ------------------------------------------------------------ 工具函数
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const percentile = (vals, p) => {
  const v = [...vals].sort((a, b) => a - b);
  if (!v.length) return null;
  const k = (v.length - 1) * p;
  const lo = Math.floor(k);
  const hi = Math.min(lo + 1, v.length - 1);
  return +(v[lo] + (v[hi] - v[lo]) * (k - lo)).toFixed(1);
};
const summary = (docs, key) => {
  const v = docs.map((d) => d[key]).filter((x) => typeof x === "number");
  return { n: v.length, p50: percentile(v, 0.5), p75: percentile(v, 0.75), p95: percentile(v, 0.95) };
};
const readTiming = (offset) => {
  const raw = readFileSync(P.timing, "utf8");
  const lines = raw.slice(offset).split("\n").filter(Boolean);
  return { offset: raw.length, rows: lines.map((l) => {
    if (l.startsWith("{")) {
      const j = JSON.parse(l);
      return { kind: "plugin", label: j.label, ms: Number(j.ms), extra: j };
    }
    const [kind, label, ms] = l.split("\t");
    return { kind, label, ms: Number(ms) };
  }) };
};

// ------------------------------------------------------------ 预热一次模型（不计入样本）
console.log(`[bench] tree=${TREE} label=${LABEL} model=${model.provider}/${model.id}`);
console.log(`[bench] 隔离目录 ${ROOT}`);
try {
  await runtime.complete(
    model,
    { messages: [{ role: "user", content: "回复 ok" }] },
    { maxTokens: 4, temperature: 0 },
  );
} catch (e) {
  console.error(`[bench] 预热模型失败：${e?.message ?? e}`);
}

// ------------------------------------------------------------ 跑样本
const runs = [];
for (let i = 0; i < RUNS; i++) {
  const query = QUERIES[i % QUERIES.length];
  const offset = readFileSync(P.timing, "utf8").length;
  const t0 = Date.now();
  const res = await def.execute(
    `bench-${i}`,
    { query, profile: PROFILE, fresh: true, ...(CHANNELS ? { channels: CHANNELS } : {}) },
    undefined,
    undefined,
    ctx,
  );
  const wallMs = Date.now() - t0;
  const timing = readTiming(offset);
  const text = (res?.content ?? []).map((c) => c.text ?? "").join("\n");
  const d = res?.details ?? {};
  const phases = {};
  for (const row of timing.rows) {
    if (row.kind === "plugin") phases[row.label] = row.ms;
    else phases[row.label] = row.ms;
  }
  const doc = {
    i,
    query,
    label: LABEL,
    wallMs,
    toolSecs: d.secs ?? null,
    cached: Boolean(d.cached),
    ok: !res?.isError,
    textBytes: Buffer.byteLength(text),
    channels: (d.channels ?? []).map((c) => `${c.name}:${c.status}:${c.count}`),
    phases,
  };
  runs.push(doc);
  const ph = Object.entries(phases)
    .filter(([k]) => !k.startsWith("chan:") || true)
    .map(([k, v]) => `${k}=${v}`)
    .join(" ");
  console.log(
    `  [${LABEL}] #${i} ${doc.ok ? "ok" : "NG"} wall=${wallMs}ms tool=${d.secs ?? "-"}s ` +
      `${d.cached ? "(CACHED!)" : ""} ${ph}`,
  );
  if (i < RUNS - 1) await sleep(GAP_MS);
}

const doc = {
  label: LABEL,
  tree: TREE,
  model: `${model.provider}/${model.id}`,
  profile: PROFILE,
  channels: CHANNELS,
  isolation: { home: P.home, root: ROOT },
  startedAt: new Date().toISOString(),
  runs,
  summary: {
    wallMs: summary(runs, "wallMs"),
    toolSecs: summary(runs, "toolSecs"),
    textBytes: summary(runs, "textBytes"),
  },
};
mkdirSync(dirname(OUT), { recursive: true });
writeFileSync(OUT, JSON.stringify(doc, null, 1));
console.log(`[bench] ${OUT}`);
console.log(
  `[bench] wall p50=${doc.summary.wallMs.p50} p75=${doc.summary.wallMs.p75} p95=${doc.summary.wallMs.p95} n=${doc.summary.wallMs.n}`,
);
if (SKIP_FIRST && runs.length > 1 && process.env.BENCH_KEEP_FIRST !== "1") {
  // 第一轮含路由清单冷启动，单独标出来（不参与配对时由分析脚本剔除）
  console.log("[bench] 首轮含 allowlist 冷启动（分析时剔除）");
}
