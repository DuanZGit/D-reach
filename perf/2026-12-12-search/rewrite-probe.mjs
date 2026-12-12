#!/usr/bin/env node
/** 只测「模型改写」那一次调用本身：短提示 vs 接近真实的 900 token 提示（不跑检索、不花检索额度）。 */
import { join, resolve } from "node:path";
const TREE = resolve(process.argv[2] ?? ".");
const { ModelRuntime } = await import(join(TREE, "node_modules/@earendil-works/pi-coding-agent/dist/index.js"));
const runtime = await ModelRuntime.create();
const prov = process.env.PI_PROVIDER || "", mid = process.env.PI_MODEL || "";
let model = prov && mid ? runtime.getModel(prov, mid) : undefined;
if (!model) model = (await runtime.getAvailable())[0];
const menu = Array.from({ length: 24 }, (_, i) => `- ch${i} 这是一个检索通道的中文说明，用来占位模拟真实通道菜单长度`).join("\n");
const longPrompt = `你是检索路由。先看通道菜单，再输出三行。\n${menu}\n只输出三行：中文：…\\n英文：…\\n专项：…`;
const cases = [
  ["trivial", "回复 ok", 4],
  ["long-token", longPrompt, 160],
];
const warm = async (content, maxTokens) =>
  runtime.complete(model, { messages: [{ role: "user", content }] }, { maxTokens, temperature: 0 });
try { await warm("回复 ok", 4); } catch {}
const res = {};
for (let round = 0; round < 5; round++) {
  for (const [name, content, mt] of cases) {
    const t = Date.now();
    let ok = true, chars = 0;
    try { const r = await warm(content, mt); chars = JSON.stringify(r?.content ?? "").length; } catch { ok = false; }
    const ms = Date.now() - t;
    (res[name] ??= []).push(ms);
    console.log(`${name} #${round} ${ms}ms ok=${ok} chars=${chars}`);
  }
}
const pct = (v, p) => { const s = [...v].sort((a, b) => a - b); return s[Math.min(s.length - 1, Math.round((s.length - 1) * p))]; };
for (const [k, v] of Object.entries(res)) console.log(`${k}: p50=${pct(v, .5)} p75=${pct(v, .75)} max=${Math.max(...v)}`);
