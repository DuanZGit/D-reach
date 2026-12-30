#!/usr/bin/env node
// 让 README 的版本信息跟着代码走，不靠人记。
//
// 两件事：
//   1. 把 README.md / README.zh-CN.md 里 <!-- AUTO:xxx --> ... <!-- /AUTO:xxx --> 之间的值重算一遍
//      （版本号、通道数、工具数、最后更新日期）
//   2. 从 git 历史重新生成 CHANGELOG.md（按 release 提交分组）
//
// 由 scripts/publish-npm.mjs 在打包前自动调用；也可以单独跑：
//   node scripts/sync-readme.mjs          # 写入
//   node scripts/sync-readme.mjs --check  # 只检查，不一致就退出码 1（给 CI / pre-commit 用）

import { execFileSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const CHECK = process.argv.includes("--check");
const read = (p) => readFileSync(join(ROOT, p), "utf8");
const git = (...a) => execFileSync("git", a, { cwd: ROOT, encoding: "utf8" }).trim();

// ---- 从代码里算出真实值，不手写 ----
const version = JSON.parse(read("package.json")).version;

// 通道数：直接问 fanout.sh，避免 README 写死的数字和路由表脱节
let channels = "0";
let base = "0";
let deep = "0";
try {
  const list = execFileSync("bash", [join(ROOT, "scripts/fanout.sh"), "--list"], {
    cwd: ROOT,
    encoding: "utf8",
    timeout: 30000,
  });
  const rows = list.split("\n").filter((l) => /^\s{2}[a-z]+\s+(base|deep)\s/.test(l));
  channels = String(rows.length);
  base = String(rows.filter((l) => /^\s{2}[a-z]+\s+base\s/.test(l)).length);
  deep = String(rows.length);
} catch (e) {
  console.warn(`  ⚠️ fanout.sh --list 失败，通道数沿用旧值：${String(e.message).split("\n")[0]}`);
}

// 工具数：数 plugin/index.ts 里注册的 name: "d_reach*"
const tools = new Set([...read("plugin/index.ts").matchAll(/name:\s*"(d_reach[a-z_]*)"/g)].map((m) => m[1])).size;

// 用本地日期，不用 toISOString()：那会转成 UTC，凌晨提交会显示前一天
const today = new Date().toLocaleDateString("sv-SE"); // sv-SE 输出 YYYY-MM-DD

const VALUES = {
  version,
  channels,
  base,
  deep,
  tools: String(tools),
  updated: today,
};

// ---- 1. 替换 README 里的 AUTO 段 ----
const FILES = ["README.md", "README.zh-CN.md"];
const results = [];
for (const file of FILES) {
  if (!existsSync(join(ROOT, file))) continue;
  const before = read(file);
  let after = before;
  for (const [key, val] of Object.entries(VALUES)) {
    const re = new RegExp(`(<!-- AUTO:${key} -->)[\\s\\S]*?(<!-- /AUTO:${key} -->)`, "g");
    after = after.replace(re, `$1${val}$2`);
  }
  results.push({ file, changed: after !== before, after });
}

// ---- 2. 重新生成 CHANGELOG.md ----
// 按 release 提交切段：每个 release 版本收下它之前（不含）到上一个 release 之间的所有提交。
const log = git("log", "--format=%h%x1f%ad%x1f%s", "--date=short").split("\n").filter(Boolean).map((l) => {
  const [hash, date, subject] = l.split("\x1f");
  return { hash, date, subject };
});

const sections = [];
let cur = null;
for (const c of log) {
  const m = /^release: @duanz\/pi-d-reach@(.+)$/.exec(c.subject);
  if (m) {
    cur = { version: m[1], date: c.date, items: [] };
    sections.push(cur);
  } else if (cur) {
    cur.items.push(c);
  }
}
// 还没发版的提交挂在最上面，标题写「未发布」
if (sections.length && cur && sections[0] === cur) {
  const released = sections.findIndex((s) => s.items.length > 0);
  if (released === -1 && sections[0].items.length === 0) {
    // 最新一条就是 release，无需额外段
  }
}
const unreleased = [];
{
  const firstRelease = log.findIndex((c) => /^release: /.test(c.subject));
  if (firstRelease > 0) unreleased.push(...log.slice(0, firstRelease));
}
// 发版流程是「先 bump package.json → 打包发布 → 才提交 release 提交」，所以打包那一刻
// 还没 release 提交。这时 package.json 的版本号就是这一版，未发布的提交应该直接挂它名下，
// 而不是显示成「未发布」。只有当版本号已经和最新 release 一致时，那些提交才算真的未发布。
const latestReleased = sections[0]?.version;
const unreleasedIsCurrent = unreleased.length > 0 && version !== latestReleased;
const unreleasedTitle = unreleasedIsCurrent ? `## ${version} — ${today}` : "## 未发布";

const esc = (s) => s.replace(/\|/g, "\\|");
const lines = [
  "# 更新日志",
  "",
  "由 `scripts/sync-readme.mjs` 从 git 历史自动生成，不要手改。",
  "",
  `当前版本：\`${version}\``,
  "",
];
if (unreleased.length) {
  lines.push(unreleasedTitle, "");
  for (const c of unreleased) lines.push(`- ${esc(c.subject)} (${c.hash})`);
  lines.push("");
}
for (const s of sections) {
  if (unreleasedIsCurrent && s.version === version) continue; // 同上：别和未发布段重复
  lines.push(`## ${s.version} — ${s.date}`, "");
  if (!s.items.length) lines.push("- 版本发布");
  for (const c of s.items) lines.push(`- ${esc(c.subject)} (${c.hash})`);
  lines.push("");
}
const changelog = lines.join("\n");

// ---- 3. 落盘或检查 ----
let drift = false;
for (const r of results) {
  if (!r.changed) continue;
  drift = true;
  if (!CHECK) {
    writeFileSync(join(ROOT, r.file), r.after);
    console.log(`  ✏️  ${r.file} 已同步（version=${version} channels=${channels} tools=${tools}）`);
  } else {
    console.log(`  ✗  ${r.file} 的 AUTO 段与代码不一致`);
  }
}
const oldChangelog = existsSync(join(ROOT, "CHANGELOG.md")) ? read("CHANGELOG.md") : "";
if (oldChangelog !== changelog) {
  drift = true;
  if (!CHECK) {
    writeFileSync(join(ROOT, "CHANGELOG.md"), changelog);
    console.log(`  ✏️  CHANGELOG.md 已重新生成（${sections.length} 个版本）`);
  } else {
    console.log("  ✗  CHANGELOG.md 需要重新生成");
  }
}

if (CHECK && drift) {
  console.error("README/CHANGELOG 与代码不一致：跑 `node scripts/sync-readme.mjs` 修好再提交。");
  process.exit(1);
}
if (!drift) console.log("  ✓ README 与 CHANGELOG 已是最新");
