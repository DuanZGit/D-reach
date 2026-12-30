#!/usr/bin/env node
// 把 d-reach 打包成可安装的 pi 包并发到 npm。
//
// 为什么要单独打包：仓库里 d-reach 是「技能 + 插件」两份东西共用一套脚本，
// plugin/scripts/ 下多数是指向 ../../scripts/ 的软链（一处真源，避免两份实现打架）。
// npm 会把软链原样打进去，装到别人机器上就是一堆断链。所以发布前先摊平成真实文件。
//
// 用法：
//   node scripts/publish-npm.mjs            # 打包 + 发布
//   node scripts/publish-npm.mjs --dry-run  # 只打包，不发布
//   node scripts/publish-npm.mjs --bump     # 先把 patch 号 +1 再打包发布

import { execFileSync } from "node:child_process";
import { cpSync, existsSync, lstatSync, mkdirSync, readFileSync, readdirSync, rmSync, writeFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..");
const STAGE = join(ROOT, ".npm-build");
const NAME = "@duanz/pi-d-reach";
const args = process.argv.slice(2);
const dryRun = args.includes("--dry-run");
const bump = args.includes("--bump");

const bumpPatch = (v) => {
  const m = /^(\d+)\.(\d+)\.(\d+)$/.exec(v);
  return m ? `${m[1]}.${m[2]}.${Number(m[3]) + 1}` : v;
};

// 1. 先把版本号定下来并写回 package.json —— sync-readme 读的是 package.json，
//    顺序反了就会把上一版的版本号写进 README，打进包里的也是旧号。
const pkgPath = join(ROOT, "package.json");
const current = existsSync(pkgPath)
  ? JSON.parse(readFileSync(pkgPath, "utf8"))
  : { version: "1.0.0" };
const version = bump ? bumpPatch(current.version) : current.version;
// --dry-run 不写回版本号：只预览会打成什么，仓库里的 package.json 保持干净
if (!dryRun && current.version !== version) {
  writeFileSync(pkgPath, JSON.stringify({ ...current, version }, null, 2) + "\n");
  console.log(`版本号已写回 package.json：${current.version} → ${version}`);
}

// 2. 让 README / CHANGELOG 跟上代码（版本号、通道数、工具数、更新日志）
//    放在打包之前：打进包里的 README 必须是这一版的，不能是上一版留下的。
execFileSync("node", [join(ROOT, "scripts/sync-readme.mjs")], { stdio: "inherit" });

// 3. 清空暂存区
rmSync(STAGE, { recursive: true, force: true });
mkdirSync(STAGE, { recursive: true });

// 3. 插件源码（pwa.ts 是融合 pi-web-access 的那部分，必须一起打）
for (const f of ["index.ts", "pwa.ts", "runtime.ts"]) {
  const src = join(ROOT, "plugin", f);
  if (!existsSync(src)) throw new Error(`缺少 ${src}`);
  cpSync(src, join(STAGE, "plugin", f));
}

// 3. 脚本：软链全部摊平成真实文件。两处都要放 ——
//    插件里的 SKILL_DIR 优先用 <包>/plugin/scripts，技能侧用 <包>/scripts。
const SCRIPT_DIRS = [
  ["scripts", ["fanout.sh", "route_config.py", "quota.py", "quota_probe.py", "load_key.sh", "mcp_call.py", "doctor.py", "socialfree.py", "qianfan_search.py"]],
  ["plugin/scripts", ["render.mjs", "pdf2text.py"]],
];
for (const [rel, files] of SCRIPT_DIRS) {
  for (const f of files) {
    const src = join(ROOT, rel, f);
    if (!existsSync(src)) throw new Error(`缺少 ${src}`);
    const dst = join(STAGE, "plugin", "scripts", f);
    mkdirSync(dirname(dst), { recursive: true });
    cpSync(src, dst, { dereference: true });     // dereference：软链取真实内容
    if (rel === "scripts") {
      // 技能侧副本（fanout.sh 自己会按 $0 定位 route_config.py，同一目录必须有）
      const dst2 = join(STAGE, "scripts", f);
      mkdirSync(dirname(dst2), { recursive: true });
      cpSync(src, dst2, { dereference: true });
    }
  }
}

// 4. 技能文档与参考（插件里的提示词要引用 skill 路径，别人装包也要能读）
for (const f of ["SKILL.md", "README.md", "README.zh-CN.md", "CHANGELOG.md", "install-readme.md", "LICENSE", "fanout-defaults.example.json"]) {
  const src = join(ROOT, f);
  if (existsSync(src)) cpSync(src, join(STAGE, f));
}
if (existsSync(join(ROOT, "references"))) {
  cpSync(join(ROOT, "references"), join(STAGE, "references"), { recursive: true });
}

// 4.5 --dry-run + --bump：仓库里的 package.json 不改，但预览包里应该看到下一版号。
// 只改暂存区的副本（它本来就是一次性的），不碰仓库文件。
if (dryRun && version !== current.version) {
  for (const f of ["README.md", "README.zh-CN.md"]) {
    const p = join(STAGE, f);
    if (!existsSync(p)) continue;
    writeFileSync(
      p,
      readFileSync(p, "utf8").replace(/(<!-- AUTO:version -->)[\s\S]*?(<!-- \/AUTO:version -->)/g, `$1${version}$2`),
    );
  }
  const cl = join(STAGE, "CHANGELOG.md");
  if (existsSync(cl)) {
    writeFileSync(
      cl,
      readFileSync(cl, "utf8")
        .replace(/当前版本：`[^`]*`/, `当前版本：\`${version}\``)
        // sync 时仓库 package.json 还是旧版号，未发布段会写成「未发布」；预览包里改成真版号
        .replace(/^## 未发布$/m, `## ${version} — ${new Date().toLocaleDateString("sv-SE")}`),
    );
  }
}

// 6. package.json（版本号已在第 1 步定下）
const pkg = {
  name: NAME,
  version,
  description:
    `Bilingual multi-channel search (${(readFileSync(join(ROOT, "README.md"), "utf8").match(/<!-- AUTO:channels -->(\d+)<!-- \/AUTO:channels -->/) || [0, "45"])[1]} channels) + 9-tier web fetching + video understanding — the search front door for pi, with quota accounting, SSRF guards, and a 15-minute cache`,
  type: "module",
  keywords: ["pi-package", "pi-extension", "pi-web", "search", "web-search", "scrape", "bilingual"],
  license: "MIT",
  author: "DuanZ",
  homepage: "https://github.com/DuanZGit/D-reach",
  repository: { type: "git", url: "git+https://github.com/DuanZGit/D-reach.git" },
  bugs: { url: "https://github.com/DuanZGit/D-reach/issues" },
  files: ["plugin", "scripts", "references", "SKILL.md", "README.md", "README.zh-CN.md", "CHANGELOG.md", "install-readme.md", "LICENSE", "fanout-defaults.example.json"],
  pi: { extensions: ["./plugin/index.ts"] },
  peerDependencies: { "@earendil-works/pi-coding-agent": "*", typebox: "*" },
  peerDependenciesMeta: {
    "@earendil-works/pi-coding-agent": { optional: true },
    typebox: { optional: true },
  },
  engines: { node: ">=20" },
};
writeFileSync(join(STAGE, "package.json"), JSON.stringify(pkg, null, 2) + "\n");

// 7. 发布前自检：暂存区里不能有软链、不能有密钥
const walk = (dir) => readdirSync(dir, { withFileTypes: true }).flatMap((e) => {
  const p = join(dir, e.name);
  return e.isDirectory() ? walk(p) : [p];
});
const files = walk(STAGE);
const links = files.filter((p) => {
  try { return lstatSync(p).isSymbolicLink(); } catch { return false; }
});
if (links.length) throw new Error(`暂存区仍有软链：${links.slice(0, 3).join(", ")}`);

const SECRET = /(sk-[A-Za-z0-9]{16,}|ghp_[A-Za-z0-9]{20,}|AIza[0-9A-Za-z_-]{30,}|AKIA[0-9A-Z]{16}|LTAI[0-9A-Za-z]{12,}|eyJ[A-Za-z0-9_-]{20,}\.[A-Za-z0-9_-]{10,})/;
for (const p of files) {
  if (!/\.(ts|js|mjs|sh|py|md|json|yaml)$/.test(p)) continue;
  const t = readFileSync(p, "utf8");
  const hit = t.match(SECRET);
  if (hit) throw new Error(`疑似密钥进了包：${p} → ${hit[0].slice(0, 12)}…`);
}

const total = files.reduce((n, p) => n + readFileSync(p).length, 0);
console.log(`${NAME}@${version} 打包完成：${files.length} 个文件，${(total / 1024).toFixed(0)} KB → ${STAGE}`);

if (dryRun) {
  console.log("--dry-run：跳过发布。检查用：npm pack --dry-run 或 ls .npm-build");
  process.exit(0);
}
// 本机 ~/.npmrc 的默认 registry 是 npmmirror（只读镜像，不能发），必须显式指定官方源
const REGISTRY = process.env.NPM_PUBLISH_REGISTRY || "https://registry.npmjs.org";
execFileSync("npm", ["publish", STAGE, "--access", "public", "--registry", REGISTRY], { stdio: "inherit" });
console.log(`已发布 ${NAME}@${version}`);
