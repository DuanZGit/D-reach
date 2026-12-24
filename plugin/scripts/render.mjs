#!/usr/bin/env node
/**
 * 本地 Playwright 渲染档（d_reach_fetch 的免费真渲染兜底）。
 *
 * 为什么单独一个进程：扩展由 pi 用 TS 加载，直接 import playwright 会撞模块解析；
 * 起子进程最省事，也让「没装 playwright」变成可判定的 fail class 而不是崩溃。
 *
 * 用法：node render.mjs <url> [--allow-private]
 * 输出：单行 JSON { ok, text, html, chars, lines, avgLine, linkDen, finalUrl, ms, err }
 *   - text 是正文（优先 article/main/#js_content，退回 body.innerText），保留换行
 *   - html 只截前 200KB，够做站点标记判定
 *   - lines / avgLine / linkDen 是「骨架页」判据，调用方据此拒绝假装成功
 *   - finalUrl 是跳转后的真实地址，登录墙（passport./login./sso.）靠它识别
 */
import { lookup } from "node:dns/promises";
import { spawnSync } from "node:child_process";
import { existsSync } from "node:fs";
import { isIP } from "node:net";
import { homedir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { enableCompileCache } from "node:module";

// 冷启动每次都要 import playwright（~500ms），compile cache 能省掉一部分
enableCompileCache?.();

// 被别的进程 import（browser-worker）时只提供 renderPage，不跑 CLI 分支
const isMain = !!process.argv[1] && pathToFileURL(process.argv[1]).href === import.meta.url;

// chromium 起起来能吃掉整机内存，套上 browser-cap（systemd-run --scope MemoryMax=2G）。
// 在 render.mjs 里自己重跑一遍，调用方（viaPlaywright）不用改。
// 机器上没有 browser-cap（非 UG）或设了 DREACH_BROWSER_CAP=off 就不套。
const CAP = process.env.DREACH_BROWSER_CAP || join(homedir(), ".local", "bin", "browser-cap");
if (isMain && !process.env.DREACH_CAPPED && process.env.DREACH_BROWSER_CAP !== "off" && existsSync(CAP)) {
  const r = spawnSync(CAP, [process.execPath, ...process.argv.slice(1)], {
    stdio: "inherit",
    env: { ...process.env, DREACH_CAPPED: "1" },
  });
  if (!r.error) process.exit(r.status ?? 1);
}

const argv = process.argv.slice(2);
const allowPrivate = argv.includes("--allow-private");
const cliUrl = argv.find((a) => !a.startsWith("--"));
if (isMain && !cliUrl) {
  console.log(JSON.stringify({ ok: false, err: "no_url" }));
  process.exit(0);
}

function normalizeHost(hostname) {
  return hostname.toLowerCase().replace(/^\[|\]$/g, "").replace(/\.$/, "");
}

function parseIPv4(ip) {
  const parts = ip.split(".");
  if (parts.length !== 4) return null;
  const nums = parts.map((p) => (/^\d+$/.test(p) ? Number(p) : NaN));
  if (nums.some((n) => !Number.isInteger(n) || n < 0 || n > 255)) return null;
  return nums;
}

function ipv4IsPrivate(n) {
  const [a, b, c] = n;
  if (a === 0 || a === 10 || a === 127) return true;
  if (a === 100 && b >= 64 && b <= 127) return true;
  if (a === 169 && b === 254) return true;
  if (a === 172 && b >= 16 && b <= 31) return true;
  if (a === 192 && b === 168) return true;
  if (a === 192 && b === 0 && (c === 0 || c === 2)) return true;
  if (a === 192 && b === 88 && c === 99) return true;
  if (a === 198 && (b === 18 || b === 19)) return true;
  if (a === 198 && b === 51 && c === 100) return true;
  if (a === 203 && b === 0 && c === 113) return true;
  if (a >= 224) return true;
  return false;
}

function ipv6Bytes(ip) {
  let s = ip.toLowerCase().replace(/%.*$/, "");
  if (s.includes(".")) {
    const idx = s.lastIndexOf(":");
    const v4 = parseIPv4(s.slice(idx + 1));
    if (!v4) return null;
    s =
      s.slice(0, idx + 1) +
      ((v4[0] << 8) | v4[1]).toString(16) +
      ":" +
      ((v4[2] << 8) | v4[3]).toString(16);
  }
  const halves = s.split("::");
  if (halves.length > 2) return null;
  const head = halves[0] ? halves[0].split(":") : [];
  const tail = halves.length === 2 && halves[1] ? halves[1].split(":") : [];
  const missing = 8 - head.length - tail.length;
  if (halves.length === 1 && head.length !== 8) return null;
  if (missing < 0) return null;
  const groups = [
    ...head,
    ...Array(halves.length === 2 ? missing : 0).fill("0"),
    ...tail,
  ];
  if (groups.length !== 8) return null;
  const out = [];
  for (const g of groups) {
    if (!/^[0-9a-f]{1,4}$/.test(g)) return null;
    const v = parseInt(g, 16);
    out.push(v >> 8, v & 0xff);
  }
  return out;
}

function ipv6IsPrivate(b) {
  if (b.every((x) => x === 0)) return true;
  if (b.slice(0, 15).every((x) => x === 0) && b[15] === 1) return true;
  if (b.slice(0, 10).every((x) => x === 0) && b[10] === 0xff && b[11] === 0xff)
    return ipv4IsPrivate(b.slice(12));
  if (b.slice(0, 12).every((x) => x === 0)) return ipv4IsPrivate(b.slice(12));
  if (
    b[0] === 0x00 && b[1] === 0x64 && b[2] === 0xff && b[3] === 0x9b &&
    b.slice(4, 12).every((x) => x === 0)
  )
    return ipv4IsPrivate(b.slice(12));
  if ((b[0] & 0xfe) === 0xfc) return true;
  if (b[0] === 0xfe && (b[1] & 0xc0) === 0x80) return true;
  if (b[0] === 0xff) return true;
  if (b[0] === 0x20 && b[1] === 0x01 && b[2] === 0x0d && b[3] === 0xb8) return true;
  if (b.slice(0, 8).every((x) => x === 0) && b[8] === 1 && b.slice(9).every((x) => x === 0))
    return true;
  return false;
}

function isPrivateIp(ip) {
  const v4 = parseIPv4(ip);
  if (v4) return ipv4IsPrivate(v4);
  if (ip.includes(":")) {
    const bytes = ipv6Bytes(ip);
    return bytes ? ipv6IsPrivate(bytes) : false;
  }
  return false;
}

function isBlockedHostname(host) {
  const h = normalizeHost(host);
  return (
    !h ||
    h === "localhost" ||
    h.endsWith(".localhost") ||
    h.endsWith(".local") ||
    h.endsWith(".internal") ||
    h.endsWith(".home.arpa")
  );
}

/** 校验请求 URL 是否允许发起：禁非 http(s)，未放行私网时拦截内网主机与 DNS 解析到的内网 IP。 */
async function checkRequestTarget(rawUrl, allowPrivate = false) {
  let u;
  try {
    u = new URL(rawUrl);
  } catch {
    return "目标 URL 非法";
  }
  if (u.protocol !== "http:" && u.protocol !== "https:") {
    return `协议不被允许（${u.protocol}）`;
  }
  if (allowPrivate) return null;
  const host = normalizeHost(u.hostname);
  if (isBlockedHostname(host)) {
    return `内网/本机主机名被拦截（${host || "empty"}）`;
  }
  if (isIP(host)) {
    return isPrivateIp(host) ? `内网/保留 IP 被拦截（${host}）` : null;
  }
  try {
    const addrs = await lookup(host, { all: true, verbatim: true });
    const priv = addrs.find((a) => isPrivateIp(a.address));
    if (priv) {
      return `域名 ${host} 解析到内网地址（${priv.address}），已拦截`;
    }
  } catch {
    // DNS 失败交给浏览器自然报错，不伪造 SSRF
  }
  return null;
}

const UA =
  "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0 Safari/537.36";

// 静默窗口：不再固定等 1200ms，改成轮询正文长度——够长且连续两次不变就停（静态页 ~100ms），
// 到 settleMs 硬截止（XHR 慢慢回填的站点最多也就等这么久）
const SETTLE_MS = 1200;
const TIMEOUT_MS = 25_000;

async function settle(page, settleMs = SETTLE_MS, interval = 40) {
  const deadline = Date.now() + settleMs;
  let prev = -1;
  let stable = 0;
  while (true) {
    const n = await page
      .evaluate(() => (document.body ? document.body.innerText || "" : "").length)
      .catch(() => -1);
    if (n >= 200) {
      if (n === prev) {
        if (++stable >= 2) return;
      } else {
        stable = 0;
      }
    }
    prev = n;
    if (Date.now() >= deadline) return;
    await page.waitForTimeout(interval);
  }
}

// ESM 的 package 解析不认 NODE_PATH，得自己找全局安装位置
async function loadChromium() {
  const candidates = [
    "playwright",
    ...(process.env.DREACH_PLAYWRIGHT ? [process.env.DREACH_PLAYWRIGHT] : []),
    `${process.env.HOME}/.npm-global/lib/node_modules/playwright/index.mjs`,
    "/usr/lib/node_modules/playwright/index.mjs",
    "/usr/local/lib/node_modules/playwright/index.mjs",
  ];
  let last;
  for (const c of candidates) {
    try {
      const spec = c.startsWith("/") ? pathToFileURL(c).href : c;
      return (await import(spec)).chromium;
    } catch (e) {
      last = e;
    }
  }
  throw new Error(
    `找不到 playwright（设 DREACH_PLAYWRIGHT=<...>/playwright/index.mjs）：${last?.message ?? ""}`,
  );
}

/**
 * 取页面快照。
 *
 * 页面在 evaluate 途中跳转（风控页重定向到首页/验证页）时，chromium 会抛
 * `Execution context was destroyed`。这不是抓取失败，是「取样时页面换了」，
 * 等跳转落地后重取一次通常就正常 —— 之前直接把这个异常往上抛，豆瓣那类站必崩。
 */
async function snapshot(page) {
  let lastErr;
  for (let attempt = 0; attempt < 3; attempt++) {
    try {
      return await page.evaluate(() => {
        // 真浏览器里 <noscript> 里的东西本来就该忽略。但脚本启用时浏览器把它当**原始文本**解析，
        // innerText 会把里面的整段 JS 吐出来（实测淘宝搜索页吐了 4 万字 JS 冒充正文）。
        document.querySelectorAll("noscript").forEach((e) => e.remove());
        const pick = document.querySelector("article, main, #js_content");
        const node =
          pick && pick.innerText.trim().length > 200 ? pick : document.body;
        const bodyText = document.body.innerText || "";
        const links = [...document.querySelectorAll("a[href]")];
        let linkChars = 0;
        for (const a of links) linkChars += (a.innerText || "").trim().length;
        const lines = bodyText
          .split("\n")
          .map((s) => s.trim())
          .filter((s) => s.length > 0);
        const totalChars = lines.reduce((s, l) => s + l.length, 0);
        return {
          text: node.innerText,
          html: document.documentElement.outerHTML.slice(0, 200_000),
          lines: lines.length,
          avgLine: lines.length ? totalChars / lines.length : 0,
          // 嵌套 <a> 会让比率略微超过 1，取 min 无所谓，只要远大于 0 就是导航页
          linkDen: bodyText.length ? linkChars / bodyText.length : 0,
        };
      });
    } catch (e) {
      lastErr = e;
      if (
        !/Execution context was destroyed|navigat|Target closed/i.test(
          String(e?.message ?? e),
        )
      )
        throw e;
      await page.waitForTimeout(700);
    }
  }
  throw lastErr;
}

/**
 * 把子框架（iframe）的正文拼起来。
 *
 * 主文档只有导航、正文在 iframe 里时，单看 body.innerText 会得到一个「骨架页」，
 * 而页面本身并不反爬 —— 之前直接判失败。子框架读不到（跨域限制、已销毁）就跳过。
 */
// 子框架/影子树里的文本不一定可信：实测淘宝把一个 JS bundle 塞进子框架，
// innerText 拿到 15 万字源码冒充正文。符号密度是最便宜的区分方式（源码里 ;{}()=> 满地都是）。
function codey(t) {
	const sym = (t.match(/[;{}()\[\]=<>|&$]/g) || []).length;
	return t.length > 0 && sym / t.length > 0.04;
}

async function shadowText(page) {
  // innerText 不穿透 shadow root，用 Web Components 写的站点正文会整段拿不到。
  // 递归下去把每层 shadowRoot 的文本捞出来。
  try {
    return await page.evaluate(() => {
      const SKIP = new Set([
        "STYLE",
        "SCRIPT",
        "TEMPLATE",
        "NOSCRIPT",
        "LINK",
        "META",
      ]);
      const out = [];
      const collect = (root) => {
        let s = "";
        for (const n of root.childNodes) {
          if (n.nodeType === 3) s += n.nodeValue || "";
          else if (n.nodeType === 1 && !SKIP.has(n.tagName)) s += collect(n);
        }
        return s;
      };
      const walk = (root) => {
        for (const el of root.querySelectorAll("*")) {
          const sr = el.shadowRoot;
          if (!sr) continue;
          const t = collect(sr).replace(/\s+/g, " ").trim();
          if (t.length > 40) out.push(t);
          walk(sr);
        }
      };
      walk(document);
      return out.join("\n\n");
    });
  } catch {
    return "";
  }
}

async function iframeText(page) {
  const parts = [];
  for (const frame of page.frames()) {
    if (frame === page.mainFrame()) continue;
    try {
      const t = await frame.evaluate(() => document.body?.innerText ?? "");
      if (t.trim().length > 200 && !codey(t)) parts.push(t.trim());
    } catch {
      /* 跨域/已卸载：正常，跳过 */
    }
  }
  return parts.join("\n\n");
}

/**
 * 渲染一个页面，返回结果对象（不打印、不启浏览器 —— 浏览器由调用方传进来）。
 * CLI 自己 launch 再调它；browser-worker 复用它，省掉每次 import playwright 的 500ms。
 */
export async function renderPage(browser, url, { allowPrivate = false, settleMs = SETTLE_MS } = {}) {
  const t0 = Date.now();
  let blockedReason = "";
  try {
    const initialBlock = await checkRequestTarget(url, allowPrivate);
    if (initialBlock) {
      blockedReason = initialBlock;
      throw new Error(`SSRF_BLOCKED: ${initialBlock}`);
    }
    const ctx = await browser.newContext({
      userAgent: UA,
      locale: "zh-CN",
      viewport: { width: 1440, height: 900 },
      extraHTTPHeaders: { "Accept-Language": "zh-CN,zh;q=0.9,en;q=0.8" },
    });
    const page = await ctx.newPage();
    await page.route("**/*", async (route) => {
      const req = route.request();
      const reason = await checkRequestTarget(req.url(), allowPrivate);
      if (reason) {
        if (req.isNavigationRequest() && req.frame() === page.mainFrame()) {
          blockedReason = reason;
        }
        await route.abort();
        return;
      }
      await route.continue();
    });
    const resp = await page.goto(url, {
      waitUntil: "domcontentloaded",
      timeout: TIMEOUT_MS,
    });
    // 目标站状态码：chromium 会把 404 页照常渲染出正文，不带上这个值，
    // 调用方只能看到「抓到了 900 字」，把错误页当文章交付。
    const httpStatus = resp ? resp.status() : 0;
    await settle(page, settleMs);
    const out = await snapshot(page);
    let text = out.text;
    // 正文被塞进 iframe：老政府站、招聘站、文档预览都这么干。
    // 主文档只有导航时，把子框架的 innerText 接上。
    if (text.trim().length < 300) {
      const inner = await iframeText(page);
      if (inner) text = `${text.trim()}\n\n${inner}`;
    }
    if (text.trim().length < 400) {
      const sh = await shadowText(page);
      if (!codey(sh) && sh.trim().length > text.trim().length) text = sh;
    }
    // 行长指标必须跟着最终的 text 走：主文档是一片导航（avgLine=2），
    // 但把 iframe 正文接上后它就该按真实正文算，否则还会被判成「骨架页」。
    const finalLines = text
      .split("\n")
      .map((s) => s.trim())
      .filter((s) => s.length > 0);
    const finalChars = finalLines.reduce((s, l) => s + l.length, 0);
    return {
      ok: true,
      text,
      html: out.html,
      chars: text.trim().length,
      lines: finalLines.length,
      avgLine:
        Math.round(
          (finalLines.length ? finalChars / finalLines.length : 0) * 10,
        ) / 10,
      linkDen: Math.round(out.linkDen * 100) / 100,
      finalUrl: page.url(),
      httpStatus,
      ms: Date.now() - t0,
    };
  } catch (e) {
    const msg = e instanceof Error ? e.message.slice(0, 200) : String(e);
    // PDF/图片直链：chromium 不渲染，它直接开始下载
    const err = blockedReason
      ? `SSRF_BLOCKED: ${blockedReason}`
      : /Download is starting/i.test(msg)
        ? "NOT_A_PAGE: 直接下载，不是网页"
        : msg;
    return { ok: false, err, ms: Date.now() - t0 };
  }
}

if (isMain) {
  const t0 = Date.now();
  let browser;
  try {
    const chromium = await loadChromium();
    browser = await chromium.launch({ headless: true });
    console.log(JSON.stringify(await renderPage(browser, cliUrl, { allowPrivate })));
  } catch (e) {
    console.log(
      JSON.stringify({ ok: false, err: String(e?.message ?? e).slice(0, 200), ms: Date.now() - t0 }),
    );
  } finally {
    if (browser) await browser.close().catch(() => {});
  }
}
