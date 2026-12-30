#!/usr/bin/env node
// 本地 Playwright 渲染（browser-worker /render 复用；d_reach_fetch 已不再内置该档）。用法：node render.mjs <url> [--allow-private] → 单行 JSON
// {ok,text,html,chars,lines,avgLine,linkDen,finalUrl,httpStatus,ms,err}；html 截前 200KB。
import { lookup } from "node:dns/promises";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { BlockList, isIP } from "node:net";
import { homedir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { enableCompileCache } from "node:module";

enableCompileCache?.();
const isMain = !!process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url;
const CAP = process.env.DREACH_BROWSER_CAP || join(homedir(), ".local", "bin", "browser-cap");
// 自己套 browser-cap（MemoryMax=2G）：chromium 能吃光整机内存
if (isMain && !process.env.DREACH_CAPPED && process.env.DREACH_BROWSER_CAP !== "off" && existsSync(CAP)) {
  const r = spawnSync(CAP, [process.execPath, ...process.argv.slice(1)], { stdio: "inherit", env: { ...process.env, DREACH_CAPPED: "1" } });
  if (!r.error) process.exit(r.status ?? 1);
}
const argv = process.argv.slice(2), allowPrivate = argv.includes("--allow-private"), cliUrl = argv.find((a) => !a.startsWith("--"));
if (isMain && !cliUrl) { console.log('{"ok":false,"err":"no_url"}'); process.exit(0); }

// ── SSRF：禁非 http(s)；未放行私网时拦内网主机名、保留 IP 与 DNS 解析结果 ──
const V4 = new BlockList(), V6 = new BlockList();
for (const [n, b] of "0.0.0.0/8 10.0.0.0/8 100.64.0.0/10 127.0.0.0/8 169.254.0.0/16 172.16.0.0/12 192.0.0.0/24 192.0.2.0/24 192.88.99.0/24 192.168.0.0/16 198.18.0.0/15 198.51.100.0/24 203.0.113.0/24 224.0.0.0/4".split(" ").map((s) => s.split("/"))) V4.addSubnet(n, +b, "ipv4");
// 100::/64、2001::/32（Teredo）、2001:db8::/32、2002::/16（6to4）、fc00::/7、fe80::/10、ff00::/8
for (const [n, b] of "100::/64 2001::/32 2001:db8::/32 2002::/16 fc00::/7 fe80::/10 ff00::/8".split(" ").map((s) => s.split("/"))) V6.addSubnet(n, +b, "ipv6");
// 内嵌 IPv4 取低 32 位按 IPv4 判：::/96（含 :: 和 ::1）、::ffff:0:0/96、64:ff9b::/96（NAT64）
function v6Big(ip) {
  let s = ip.toLowerCase().replace(/%.*$/, "");
  if (s.includes(".")) {
    const i = s.lastIndexOf(":"), p = s.slice(i + 1).split("."), n = p.reduce((a, x) => ((a << 8) | +x) >>> 0, 0);
    if (p.length !== 4 || p.some((x) => !/^\d{1,3}$/.test(x) || +x > 255)) return null;
    s = `${s.slice(0, i + 1)}${(n >>> 16).toString(16)}:${(n & 0xffff).toString(16)}`;
  }
  const dbl = s.includes("::"), [head, tail] = s.split("::");
  const h = head ? head.split(":") : [], t = tail ? tail.split(":") : [], missing = 8 - h.length - t.length;
  if (dbl ? missing < 0 : missing !== 0) return null;
  const g = [...h, ...Array(dbl ? missing : 0).fill("0"), ...t];
  return g.length === 8 && !g.some((x) => !/^[0-9a-f]{1,4}$/.test(x)) ? g.reduce((acc, x) => (acc << 16n) | BigInt(parseInt(x, 16)), 0n) : null;
}
const NAT64_HI = v6Big("64:ff9b::") >> 32n;
export function isPrivateIp(ip) {
  const fam = isIP(ip);
  if (fam === 4) return V4.check(ip, "ipv4");
  if (fam !== 6) return false;
  const v = v6Big(ip), hi = v >> 32n;
  if (hi === 0n || hi === 0xffffn || hi === NAT64_HI) {
    const lo = Number(v & 0xffffffffn);
    return V4.check(`${lo >>> 24}.${(lo >>> 16) & 255}.${(lo >>> 8) & 255}.${lo & 255}`, "ipv4");
  }
  return V6.check(ip.toLowerCase().replace(/%.*$/, ""), "ipv6");
}
const normHost = (h) => h.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
const isBlockedHostname = (h) => !h || h === "localhost" || [".localhost", ".local", ".internal", ".home.arpa"].some((s) => h.endsWith(s));

/** 返回拦截原因，null 表示放行。 */
export async function checkRequestTarget(rawUrl, allowPrivate = false) {
  let u;
  try { u = new URL(rawUrl); } catch { return "目标 URL 非法"; }
  if (u.protocol !== "http:" && u.protocol !== "https:") return `协议不被允许（${u.protocol}）`;
  if (allowPrivate) return null;
  const host = normHost(u.hostname);
  if (isBlockedHostname(host)) return `内网/本机主机名被拦截（${host || "empty"}）`;
  if (isIP(host)) return isPrivateIp(host) ? `内网/保留 IP 被拦截（${host}）` : null;
  try {
    const priv = (await lookup(host, { all: true, verbatim: true })).find((a) => isPrivateIp(a.address));
    if (priv) return `域名 ${host} 解析到内网地址（${priv.address}），已拦截`;
  } catch { /* DNS 失败交给浏览器自然报错，不伪造 SSRF */ }
  return null;
}

const UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";
const SETTLE_MS = 1200, TIMEOUT_MS = 25_000;

/** 自适应静默窗口：正文 ≥200 字且连续两次不变就停（静态页 ~100ms），到 settleMs 硬截止。 */
export async function settle(page, settleMs = SETTLE_MS, interval = 40) {
  const deadline = Date.now() + settleMs;
  let prev = -1, stable = 0;
  for (;;) {
    const n = await page.evaluate(() => (document.body ? document.body.innerText || "" : "").length).catch(() => -1);
    if (n >= 200 && n === prev) { if (++stable >= 2) return; } else if (n >= 200) stable = 0;
    prev = n;
    if (Date.now() >= deadline) return;
    await page.waitForTimeout(interval);
  }
}

// ESM 的 package 解析不认 NODE_PATH，得自己找全局安装位置
async function loadChromium() {
  const cs = ["playwright", ...(process.env.DREACH_PLAYWRIGHT ? [process.env.DREACH_PLAYWRIGHT] : []),
    `${process.env.HOME}/.npm-global/lib/node_modules/playwright/index.mjs`, "/usr/lib/node_modules/playwright/index.mjs", "/usr/local/lib/node_modules/playwright/index.mjs"];
  let last;
  for (const c of cs) { try { return (await import(c.startsWith("/") ? pathToFileURL(c).href : c)).chromium; } catch (e) { last = e; } }
  throw new Error(`找不到 playwright（设 DREACH_PLAYWRIGHT=<...>/playwright/index.mjs）：${last?.message ?? ""}`);
}

/** 快照。evaluate 途中页面跳转会抛 Execution context was destroyed，等跳转落地重取（豆瓣那类站必崩）。 */
export async function snapshot(page) {
  let lastErr;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      return await page.evaluate(() => {
        // 脚本启用时 <noscript> 是原始文本，innerText 会吐出整段 JS（淘宝 4 万字）
        document.querySelectorAll("noscript").forEach((e) => e.remove());
        const pick = document.querySelector("article, main, #js_content");
        const node = pick && pick.innerText.trim().length > 200 ? pick : document.body;
        const bodyText = document.body.innerText || "", lines = bodyText.split("\n").map((s) => s.trim()).filter(Boolean);
        let linkChars = 0;
        for (const a of document.querySelectorAll("a[href]")) linkChars += (a.innerText || "").trim().length;
        const totalChars = lines.reduce((s, l) => s + l.length, 0);
        return {
          text: node.innerText, html: document.documentElement.outerHTML.slice(0, 200_000), lines: lines.length,
          avgLine: lines.length ? totalChars / lines.length : 0, linkDen: bodyText.length ? linkChars / bodyText.length : 0,
        };
      });
    } catch (e) {
      lastErr = e;
      if (!/Execution context was destroyed|navigat|Target closed/i.test(String(e?.message ?? e))) throw e;
      await page.waitForTimeout(700);
    }
  }
  throw lastErr;
}

// 子框架/影子树里的文本不一定可信：淘宝把 JS bundle 塞进子框架冒充正文，符号密度是便宜的区分方式
export function codey(t) { return t.length > 0 && (t.match(/[;{}()\[\]=<>|&$]/g) || []).length / t.length > 0.04; }

async function shadowText(page) {
  try {
    return await page.evaluate(() => {
      const SKIP = new Set(["STYLE", "SCRIPT", "TEMPLATE", "NOSCRIPT", "LINK", "META"]), out = [];
      const collect = (r) => [...r.childNodes].map((n) => (n.nodeType === 3 ? n.nodeValue || "" : n.nodeType === 1 && !SKIP.has(n.tagName) ? collect(n) : "")).join("");
      const walk = (root) => {
        for (const el of root.querySelectorAll("*")) {
          if (!el.shadowRoot) continue;
          const t = collect(el.shadowRoot).replace(/\s+/g, " ").trim();
          if (t.length > 40) out.push(t);
          walk(el.shadowRoot);
        }
      };
      walk(document);
      return out.join("\n\n");
    });
  } catch { return ""; }
}

async function iframeText(page) {
  const parts = [];
  for (const frame of page.frames()) {
    if (frame === page.mainFrame()) continue;
    try {
      const t = await frame.evaluate(() => document.body?.innerText ?? "");
      if (t.trim().length > 200 && !codey(t)) parts.push(t.trim());
    } catch { /* 跨域/已卸载：正常，跳过 */ }
  }
  return parts.join("\n\n");
}

/** 渲染页面（浏览器由调用方传进来，不打印）。 */
export async function renderPage(browser, url, { allowPrivate = false, settleMs = SETTLE_MS } = {}) {
  const t0 = Date.now();
  let blockedReason = "";
  try {
    const initialBlock = await checkRequestTarget(url, allowPrivate);
    if (initialBlock) { blockedReason = initialBlock; throw new Error(`SSRF_BLOCKED: ${initialBlock}`); }
    const ctx = await browser.newContext({
      userAgent: UA, locale: "zh-CN", viewport: { width: 1440, height: 900 }, extraHTTPHeaders: { "Accept-Language": "zh-CN,zh;q=0.9,en;q=0.8" },
    });
    const page = await ctx.newPage();
    // 逐跳校验：重定向/子资源每跳都过一遍 checkRequestTarget
    await page.route("**/*", async (route) => {
      const req = route.request(), reason = await checkRequestTarget(req.url(), allowPrivate);
      if (reason) {
        if (req.isNavigationRequest() && req.frame() === page.mainFrame()) blockedReason = reason;
        return route.abort();
      }
      return route.continue();
    });
    const resp = await page.goto(url, { waitUntil: "domcontentloaded", timeout: TIMEOUT_MS });
    const httpStatus = resp ? resp.status() : 0; // 404 页也会渲染出正文，不带状态码会被当文章
    await settle(page, settleMs);
    const out = await snapshot(page);
    let text = out.text;
    // 正文被塞进 iframe（老政府站、招聘站、文档预览）时把子框架正文接上
    if (text.trim().length < 300) {
      const inner = await iframeText(page);
      if (inner) text = `${text.trim()}\n\n${inner}`;
    }
    if (text.trim().length < 400) {
      const sh = await shadowText(page);
      if (!codey(sh) && sh.trim().length > text.trim().length) text = sh;
    }
    // 行长指标按最终 text 重算，否则 iframe 正文会被判成骨架页
    const finalLines = text.split("\n").map((s) => s.trim()).filter(Boolean);
    const finalChars = finalLines.reduce((s, l) => s + l.length, 0);
    return {
      ok: true, text, html: out.html, chars: text.trim().length, lines: finalLines.length,
      avgLine: Math.round((finalLines.length ? finalChars / finalLines.length : 0) * 10) / 10,
      linkDen: Math.round(out.linkDen * 100) / 100, finalUrl: page.url(), httpStatus, ms: Date.now() - t0,
    };
  } catch (e) {
    const msg = e instanceof Error ? e.message.slice(0, 200) : String(e);
    // PDF/图片直链：chromium 不渲染，直接开始下载
    const err = blockedReason ? `SSRF_BLOCKED: ${blockedReason}` : /Download is starting/i.test(msg) ? "NOT_A_PAGE: 直接下载，不是网页" : msg;
    return { ok: false, err, ms: Date.now() - t0 };
  }
}

if (isMain) {
  const t0 = Date.now();
  let browser;
  try {
    browser = await (await loadChromium()).launch({ headless: true });
    console.log(JSON.stringify(await renderPage(browser, cliUrl, { allowPrivate })));
  } catch (e) { console.log(JSON.stringify({ ok: false, err: String(e?.message ?? e).slice(0, 200), ms: Date.now() - t0 })); }
  finally { if (browser) await browser.close().catch(() => {}); }
}
