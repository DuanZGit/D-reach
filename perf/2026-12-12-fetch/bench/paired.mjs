#!/usr/bin/env node
/**
 * 配对测速：基线插件 vs 改动插件，同一 URL 交替 A/B。
 *
 * 为什么要两个子进程：插件在模块级算出 store/cache 路径，同一进程里两次 import
 * 无法彻底隔离缓存；每个子进程自带 mkdtemp HOME，缓存互不可见。
 *
 * 用法：
 *   node perf/2026-12-12-fetch/bench/paired.mjs \
 *     --base /tmp/dreach-base/plugin/index.ts \
 *     --opt plugin/index.ts --rounds 10 --gap 2000 \
 *     --out perf/2026-12-12-fetch/raw/paired.json
 *
 * 顺序：偶数轮 A→B，奇数轮 B→A，抵消机器状态漂移。
 */
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { spawn } from "node:child_process";
import { dirname, join, resolve } from "node:path";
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

const BASE = resolve(arg("base", "/tmp/dreach-base/plugin/index.ts"));
const OPT = resolve(arg("opt", join(REPO, "plugin/index.ts")));
const ROUNDS = Number(arg("rounds", 10));
const START = Number(arg("start", 1));
// 共享 Lightpanda 备忘录 = 模拟生产（同一台机器上第 2 次起不再白等这一档）
const LP_SKIP = arg("lp-skip-file", "");
if (LP_SKIP) process.env.D_REACH_LP_SKIP_FILE = resolve(LP_SKIP);
const RAWDIR = resolve(arg("rawdir", join(HERE, "..", "raw", "paired-raw")));
const GAP = Number(arg("gap", 2000));
const ONLY = arg("only", "");
const URLS = resolve(arg("urls", join(HERE, "urls.json")));
const OUT = resolve(arg("out", join(HERE, "..", "raw", "paired.json")));

function runOnce(plugin, outFile) {
  return new Promise((res) => {
    const args = [
      join(HERE, "fetch-bench.mjs"),
      "--plugin", plugin,
      "--runs", "1",
      "--gap", String(GAP),
      "--urls", URLS,
      "--out", outFile,
    ];
    if (ONLY) args.push(`--only=${ONLY}`);
    const p = spawn(process.execPath, args, { cwd: REPO, stdio: ["ignore", "pipe", "pipe"] });
    let err = "";
    p.stdout.on("data", () => {});
    p.stderr.on("data", (d) => (err += d));
    p.on("close", (code) => res({ code, err }));
  });
}

const pct = (arr, p) => {
  if (!arr.length) return null;
  const s = [...arr].sort((a, b) => a - b);
  const idx = Math.min(s.length - 1, Math.ceil((p / 100) * s.length) - 1);
  return s[Math.max(0, idx)];
};

const meta = JSON.parse(await readFile(URLS, "utf8"));
const rounds = [];
await mkdir(RAWDIR, { recursive: true });

for (let n = 0; n < ROUNDS; n++) {
  const r = START + n;
  const order = r % 2 === 1 ? ["base", "opt"] : ["opt", "base"];
  const row = { round: r, sides: {} };
  for (const side of order) {
    const file = join(RAWDIR, `${side}-r${r}.json`);
    const { code, err } = await runOnce(side === "base" ? BASE : OPT, file);
    if (code !== 0) throw new Error(`${side} r${r} 退出码 ${code}: ${err.slice(-800)}`);
    const doc = JSON.parse(await readFile(file, "utf8"));
    row.sides[side] = doc.results.map((x) => ({
      id: x.id,
      ms: x.runs[0].ms,
      ok: x.runs[0].ok,
      via: x.runs[0].via,
      chars: x.runs[0].chars,
      rssMb: x.runs[0].rssMb,
      failures: x.runs[0].failures,
    }));
    console.log(
      `r${r} ${side.padEnd(4)} ` +
        row.sides[side].map((x) => `${x.id}:${x.ms}${x.ok ? "" : "!"}`).join(" "),
    );
  }
  rounds.push(row);
  await writeFile(OUT, JSON.stringify({ base: BASE, opt: OPT, rounds, started: new Date().toISOString() }, null, 1));
}

// ---------------------------------------------------------------- 汇总
const ids = meta.map((m) => m.id);
const summary = ids.map((id) => {
  const pick = (side, key) =>
    rounds.map((r) => r.sides[side].find((x) => x.id === id)).filter(Boolean).map((x) => x[key]);
  const out = { id };
  for (const side of ["base", "opt"]) {
    const ms = pick(side, "ms");
    const ok = pick(side, "ok");
    out[side] = {
      n: ms.length,
      ok: ok.filter(Boolean).length,
      p50: pct(ms, 50),
      p75: pct(ms, 75),
      p95: pct(ms, 95),
      rssMaxMb: Math.max(...pick(side, "rssMb")),
      via: [...new Set(pick(side, "via").filter(Boolean))],
    };
  }
  out.deltaP75 = out.base.p75 && out.opt.p75 ? +(out.opt.p75 / out.base.p75).toFixed(2) : null;
  return out;
});
const sum = (side, key) => summary.reduce((a, b) => a + (b[side][key] ?? 0), 0);
const agg = {
  baseP75Sum: sum("base", "p75"),
  optP75Sum: sum("opt", "p75"),
  baseP95Sum: sum("base", "p95"),
  optP95Sum: sum("opt", "p95"),
  baseRssMax: Math.max(...summary.map((s) => s.base.rssMaxMb ?? 0)),
  optRssMax: Math.max(...summary.map((s) => s.opt.rssMaxMb ?? 0)),
  okRatioBase: `${sum("base", "ok")}/${summary.length * rounds.length}`,
  okRatioOpt: `${sum("opt", "ok")}/${summary.length * rounds.length}`,
};
await writeFile(OUT, JSON.stringify({ base: BASE, opt: OPT, rounds, summary, agg }, null, 1));
console.log(JSON.stringify({ summary, agg }, null, 1));
