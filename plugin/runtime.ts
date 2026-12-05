/**
 * Shared runtime primitives for d-reach plugin tools:
 *   - AbortSignal propagation & timeout-bounded fetch
 *   - Unified detached process-group subprocess runner
 *   - In-process + cross-process file locking and atomic writes
 *   - Normalized quota ledger & channel health aggregation
 */

import { spawn } from "node:child_process";
import { randomBytes } from "node:crypto";
import { mkdir, open, readFile, rename, stat, unlink } from "node:fs/promises";
import { dirname } from "node:path";

// ---------------------------------------------------------------- Abort & Timeout

export function abortedError(msg = "已中止"): Error {
  const err = new Error(msg);
  err.name = "AbortError";
  return err;
}

export function isAborted(err: unknown, signal?: AbortSignal): boolean {
  return (
    signal?.aborted === true ||
    (err instanceof Error && err.name === "AbortError")
  );
}

export async function fetchWithTimeout(
  url: string,
  init: RequestInit,
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<Response> {
  if (signal?.aborted) throw abortedError();

  const ctrl = new AbortController();
  let timedOut = false;

  const onAbort = () => ctrl.abort(abortedError());
  signal?.addEventListener("abort", onAbort, { once: true });

  const timer = setTimeout(() => {
    timedOut = true;
    const err = new Error(`Request timed out (${Math.round(timeoutMs / 1000)}s): ${url}`) as Error & {
      code?: string;
    };
    err.code = "ETIMEDOUT";
    ctrl.abort(err);
  }, timeoutMs);
  timer.unref?.();

  try {
    return await fetch(url, { ...init, signal: ctrl.signal });
  } catch (err) {
    if (signal?.aborted) throw abortedError();
    if (timedOut) {
      const timeoutErr = new Error(
        `Request timed out (${Math.round(timeoutMs / 1000)}s): ${url}`,
      ) as Error & { code?: string };
      timeoutErr.code = "ETIMEDOUT";
      throw timeoutErr;
    }
    throw err;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", onAbort);
  }
}

export async function fetchTextWithTimeout(
  url: string,
  init: RequestInit,
  timeoutMs: number,
  signal?: AbortSignal,
): Promise<{ status: number; headers: Headers; text: string }> {
  if (signal?.aborted) throw abortedError();

  const ctrl = new AbortController();
  let timedOut = false;

  const onAbort = () => ctrl.abort(abortedError());
  signal?.addEventListener("abort", onAbort, { once: true });

  const timer = setTimeout(() => {
    timedOut = true;
    const err = new Error(`Request timed out (${Math.round(timeoutMs / 1000)}s): ${url}`) as Error & {
      code?: string;
    };
    err.code = "ETIMEDOUT";
    ctrl.abort(err);
  }, timeoutMs);
  timer.unref?.();

  try {
    const res = await fetch(url, { ...init, signal: ctrl.signal });
    const text = await res.text();
    return { status: res.status, headers: res.headers, text };
  } catch (err) {
    if (signal?.aborted) throw abortedError();
    if (timedOut) {
      const timeoutErr = new Error(
        `Request timed out (${Math.round(timeoutMs / 1000)}s): ${url}`,
      ) as Error & { code?: string };
      timeoutErr.code = "ETIMEDOUT";
      throw timeoutErr;
    }
    throw err;
  } finally {
    clearTimeout(timer);
    signal?.removeEventListener("abort", onAbort);
  }
}

// ---------------------------------------------------------------- Subprocess Runner

export interface RunCommandOptions {
  timeoutMs?: number;
  timeoutMessage?: string;
  maxBuffer?: number;
  env?: NodeJS.ProcessEnv;
  signal?: AbortSignal;
  killGraceMs?: number;
}

export interface RunCommandError extends Error {
  code?: number | string;
  stdout?: string;
  stderr?: string;
  killed?: "abort" | "timeout" | "maxBuffer";
}

export function runCommand(
  cmd: string,
  args: string[],
  opts: RunCommandOptions = {},
): Promise<{ stdout: string; stderr: string }> {
  const {
    timeoutMs,
    timeoutMessage,
    maxBuffer = 8 << 20,
    env,
    signal,
    killGraceMs = 2000,
  } = opts;

  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(abortedError());
      return;
    }

    const child = spawn(cmd, args, {
      detached: true,
      stdio: ["ignore", "pipe", "pipe"],
      env,
    });

    const outChunks: Buffer[] = [];
    const errChunks: Buffer[] = [];
    let outBytes = 0;
    let errBytes = 0;
    let killed: "abort" | "timeout" | "maxBuffer" | "" = "";
    let settled = false;
    let killTimer: NodeJS.Timeout | undefined;
    let timeTimer: NodeJS.Timeout | undefined;

    const killGroup = (sig: NodeJS.Signals) => {
      if (!child.pid) return;
      try {
        process.kill(-child.pid, sig);
      } catch {
        /* process group already gone */
      }
    };

    const groupAlive = (): boolean => {
      if (!child.pid) return false;
      try {
        process.kill(-child.pid, 0);
        return true;
      } catch (e) {
        return (e as NodeJS.ErrnoException)?.code === "EPERM";
      }
    };

    const terminate = (why: "abort" | "timeout" | "maxBuffer") => {
      if (killed || settled) return;
      killed = why;
      killGroup("SIGTERM");
      killTimer = setTimeout(() => {
        killGroup("SIGKILL");
      }, killGraceMs);
    };

    const onAbort = () => terminate("abort");
    signal?.addEventListener("abort", onAbort, { once: true });

    if (timeoutMs !== undefined && timeoutMs > 0) {
      timeTimer = setTimeout(() => terminate("timeout"), timeoutMs);
      timeTimer.unref?.();
    }

    child.stdout?.on("data", (chunk: Buffer) => {
      outBytes += chunk.length;
      if (outBytes > maxBuffer) {
        terminate("maxBuffer");
        return;
      }
      outChunks.push(chunk);
    });

    child.stderr?.on("data", (chunk: Buffer) => {
      if (errBytes >= maxBuffer) return;
      errBytes += chunk.length;
      errChunks.push(chunk);
    });

    const cleanup = () => {
      if (timeTimer) clearTimeout(timeTimer);
      signal?.removeEventListener("abort", onAbort);
      if (killTimer) {
        if (!killed || !groupAlive()) {
          clearTimeout(killTimer);
          killTimer = undefined;
        }
      }
    };

    child.on("error", (err) => {
      if (settled) return;
      settled = true;
      cleanup();
      if (killed === "abort" || signal?.aborted) {
        reject(abortedError());
        return;
      }
      reject(err);
    });

    child.on("close", (code, sig) => {
      if (settled) return;
      settled = true;
      cleanup();

      const stdout = Buffer.concat(outChunks).toString("utf8");
      const stderr = Buffer.concat(errChunks).toString("utf8");

      if (killed === "abort") {
        reject(abortedError());
        return;
      }
      if (killed === "timeout") {
        const msg =
          timeoutMessage ??
          `Command timed out (${Math.round((timeoutMs ?? 0) / 1000)}s): ${cmd}`;
        const err = new Error(msg) as RunCommandError;
        err.code = "ETIMEDOUT";
        err.killed = "timeout";
        err.stdout = stdout;
        err.stderr = stderr;
        reject(err);
        return;
      }
      if (killed === "maxBuffer") {
        const err = new Error("stdout maxBuffer length exceeded") as RunCommandError;
        err.killed = "maxBuffer";
        err.stdout = stdout;
        err.stderr = stderr;
        reject(err);
        return;
      }
      if (code !== 0) {
        const err = new Error(
          `Command failed: ${cmd} ${args.join(" ")}\n${stderr}`.trimEnd(),
        ) as RunCommandError;
        err.code = code ?? sig ?? 1;
        err.stdout = stdout;
        err.stderr = stderr;
        reject(err);
        return;
      }
      resolve({ stdout, stderr });
    });
  });
}

// ---------------------------------------------------------------- File Locking & Atomic Writes

export async function atomicWriteFile(filePath: string, content: string): Promise<void> {
  await mkdir(dirname(filePath), { recursive: true });
  const tmpPath = `${filePath}.tmp.${process.pid}.${randomBytes(4).toString("hex")}`;
  try {
    const fh = await open(tmpPath, "w", 0o600);
    try {
      await fh.writeFile(content, "utf8");
    } finally {
      await fh.close();
    }
    await rename(tmpPath, filePath);
  } catch (err) {
    await unlink(tmpPath).catch(() => {});
    throw err;
  }
}

const inProcessQueues = new Map<string, Promise<void>>();

async function withInProcessMutex<T>(key: string, fn: () => Promise<T>): Promise<T> {
  const prev = inProcessQueues.get(key) ?? Promise.resolve();
  let release!: () => void;
  const current = new Promise<void>((resolve) => {
    release = resolve;
  });
  const tail = prev.then(() => current, () => current);
  inProcessQueues.set(key, tail);

  await prev;
  try {
    return await fn();
  } finally {
    release();
    if (inProcessQueues.get(key) === tail) {
      inProcessQueues.delete(key);
    }
  }
}

function isPidDead(pid: number): boolean {
  if (!Number.isInteger(pid) || pid <= 0) return false;
  try {
    process.kill(pid, 0);
    return false;
  } catch (err) {
    return (err as NodeJS.ErrnoException)?.code === "ESRCH";
  }
}

function sleep(ms: number): Promise<void> {
  return new Promise((resolve) => setTimeout(resolve, ms));
}

export async function withFileLock<T>(
  targetPath: string,
  fn: () => Promise<T>,
  opts: { timeoutMs?: number; staleMs?: number } = {},
): Promise<T> {
  const lockPath = `${targetPath}.lock`;
  const timeoutMs = opts.timeoutMs ?? 5000;
  const staleMs = opts.staleMs ?? 15_000;

  return withInProcessMutex(lockPath, async () => {
    const deadline = Date.now() + timeoutMs;
    await mkdir(dirname(lockPath), { recursive: true });

    while (true) {
      try {
        const fh = await open(lockPath, "wx", 0o600);
        try {
          await fh.writeFile(`${process.pid}\n${Date.now()}\n`, "utf8");
        } finally {
          await fh.close();
        }
        try {
          return await fn();
        } finally {
          await unlink(lockPath).catch(() => {});
        }
      } catch (err) {
        if ((err as NodeJS.ErrnoException)?.code !== "EEXIST") {
          throw err;
        }
        let stale = false;
        try {
          const [raw, st] = await Promise.all([
            readFile(lockPath, "utf8").catch(() => ""),
            stat(lockPath),
          ]);
          const firstLine = raw.split("\n")[0]?.trim() ?? "";
          const pid = /^\d+$/.test(firstLine) ? Number(firstLine) : 0;
          if (Date.now() - st.mtimeMs > staleMs || (pid > 0 && isPidDead(pid))) {
            stale = true;
          }
        } catch (statErr) {
          if ((statErr as NodeJS.ErrnoException)?.code === "ENOENT") {
            continue;
          }
        }
        if (stale) {
          await unlink(lockPath).catch(() => {});
          continue;
        }
        if (Date.now() >= deadline) {
          throw new Error(`Timed out waiting for lock: ${lockPath}`);
        }
        await sleep(15 + Math.floor(Math.random() * 25));
      }
    }
  });
}

// ---------------------------------------------------------------- Ledger & Health Aggregation

export const QUOTA_LIMITS: Record<string, readonly [number | null, number | null]> = {
  brightdata: [5000, null],
  exa: [2500, 50],
  firecrawl: [1000, 200],
  serper: [2500, null],
  brave: [1000, null],
  langsearch: [null, 50],
  jina_reader: [null, 300],
  xhs: [null, 200],
  bili: [null, 200],
  youcom: [null, 100],
  twitter: [null, 100],
};

export const UNIT_PRICE_USD: Record<string, number> = {
  youcom: 0.005,
};

export const SPEND_WARN_USD = 20.0;

export const RETIRED_CHANNELS = new Set(["bd", "yuanbao"]);

export const NEED_TITLE: Record<string, string> = {
  login: "要登录",
  antibot: "要过验证码",
  auth: "凭据失效",
  ratelimit: "限流中",
  notfound: "端点失效",
  setup: "依赖缺失",
};

export function parseReserve(raw?: string): number {
  const src = raw ?? process.env.D_REACH_RESERVE ?? "0.30";
  const parsed = Number.parseFloat(src);
  if (!Number.isFinite(parsed)) return 0.3;
  return Math.min(Math.max(parsed, 0.0), 0.9);
}

export function softLimit(limit: number | null, reserve: number): number | null {
  if (limit === null) return null;
  return Math.floor(limit * (1 - reserve));
}

function nonNegInt(v: unknown): number {
  const n = typeof v === "number" ? v : Number(v);
  if (!Number.isFinite(n) || n < 0) return 0;
  return Math.floor(n);
}

export function normalizeQuotaBucket(
  raw: unknown,
  now: Date = new Date(),
): {
  month: string;
  day: string;
  monthly: number;
  daily: number;
  staleMonth: boolean;
  staleDay: boolean;
} {
  const curMonth = now.toISOString().slice(0, 7);
  const curDay = now.toISOString().slice(0, 10);
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    return {
      month: curMonth,
      day: curDay,
      monthly: 0,
      daily: 0,
      staleMonth: false,
      staleDay: false,
    };
  }
  const rec = raw as Record<string, unknown>;
  const staleMonth = rec.month !== curMonth;
  const staleDay = rec.day !== curDay;
  return {
    month: curMonth,
    day: curDay,
    monthly: staleMonth ? 0 : nonNegInt(rec.monthly),
    daily: staleDay ? 0 : nonNegInt(rec.daily),
    staleMonth,
    staleDay,
  };
}

export function suspendRemainingMs(
  rec: { suspend_until?: string } | null | undefined,
  nowMs: number = Date.now(),
): number {
  const until = rec?.suspend_until;
  if (!until || typeof until !== "string") return 0;
  const ts = Date.parse(until);
  if (!Number.isFinite(ts) || ts <= nowMs) return 0;
  return ts - nowMs;
}

export type QuotaStatus = "充裕" | "已过裕度线" | "越免费线";

export interface QuotaRow {
  svc: string;
  monthly: number;
  daily: number;
  monthlyLimit: number | null;
  dailyLimit: number | null;
  monthlySoft: number | null;
  dailySoft: number | null;
  status: QuotaStatus;
  spendUsd: number | null;
  spendWarn: boolean;
  staleMonth: boolean;
  staleDay: boolean;
}

export interface OfficialRecord {
  state?: string;
  remaining?: number;
  total?: number;
  balance?: string;
  currency?: string;
  probed_at?: string;
  period_end?: string;
  items?: Array<{
    id?: string;
    name?: string;
    remaining?: number;
    total?: number;
    used?: number;
  }>;
  [key: string]: unknown;
}

export interface QuotaHealthSummary {
  lines: string[];
  rows: QuotaRow[];
  normalizedQuota: Record<string, unknown>;
  bad: string[];
  need: string[];
  expiredSuspensions: string[];
  unverifiedCount: number;
  reserve: number;
}

export function summarizeQuotaAndHealth(
  rawQuota: Record<string, unknown>,
  rawHealth: Record<string, unknown>,
  opts: { now?: Date; reserve?: number } = {},
): QuotaHealthSummary {
  const now = opts.now ?? new Date();
  const nowMs = now.getTime();
  const reserve = opts.reserve ?? parseReserve();

  type HealthRec = {
    streak_fail?: number;
    code?: string;
    last_ok?: string;
    suspend_until?: string;
  };

  const bad: string[] = [];
  const need: string[] = [];
  const expiredSuspensions: string[] = [];
  let unverifiedCount = 0;

  for (const [key, val] of Object.entries(rawHealth)) {
    if (RETIRED_CHANNELS.has(key) || !val || typeof val !== "object" || Array.isArray(val)) {
      continue;
    }
    const rec = val as HealthRec;
    if (!rec.last_ok) unverifiedCount += 1;

    const remMs = suspendRemainingMs(rec, nowMs);
    const hasNeedCode = Boolean(rec.code && NEED_TITLE[rec.code]);
    const hasStreak = (rec.streak_fail ?? 0) >= 3 && Boolean(rec.last_ok);

    if (hasNeedCode) {
      if (remMs > 0) {
        const mins = Math.ceil(remMs / 60_000);
        need.push(`${key}（${NEED_TITLE[rec.code!]}，${mins} 分钟后重试）`);
      } else if (rec.suspend_until) {
        expiredSuspensions.push(key);
      }
    } else if (hasStreak) {
      if (remMs > 0) {
        const mins = Math.ceil(remMs / 60_000);
        bad.push(`${key}（${mins} 分钟后重试）`);
      } else if (rec.suspend_until) {
        expiredSuspensions.push(key);
      }
    }
  }

  const lines: string[] = [
    "通道健康：",
    bad.length
      ? `  已验证后连败 ≥3（下轮自动跳过）：${bad.join("、")}`
      : "  没有已验证渠道处于连败挂起中（未验证不等于正常）",
  ];
  if (unverifiedCount) lines.push(`  无成功记录/未验证：${unverifiedCount} 路`);
  if (need.length) lines.push(`  要你出手：${need.join("、")}`);
  if (expiredSuspensions.length) {
    lines.push(`  挂起已到期（下次将自动重试）：${expiredSuspensions.join("、")}`);
  }

  const official = ((rawQuota._official && typeof rawQuota._official === "object")
    ? rawQuota._official
    : {}) as Record<string, OfficialRecord>;

  const normalizedQuota: Record<string, unknown> = {};
  for (const [k, v] of Object.entries(rawQuota)) {
    if (k.startsWith("_")) normalizedQuota[k] = v;
  }

  const serviceKeys = [...Object.keys(QUOTA_LIMITS)];
  for (const k of Object.keys(rawQuota)) {
    if (
      !k.startsWith("_") &&
      !serviceKeys.includes(k) &&
      rawQuota[k] &&
      typeof rawQuota[k] === "object" &&
      !Array.isArray(rawQuota[k])
    ) {
      serviceKeys.push(k);
    }
  }

  const rows: QuotaRow[] = [];
  const spendRows: Array<{ svc: string; monthly: number; price: number; usd: number; warn: boolean }> = [];

  for (const svc of serviceKeys) {
    const rawBucket = rawQuota[svc];
    const norm = normalizeQuotaBucket(rawBucket, now);
    const prevObj =
      rawBucket && typeof rawBucket === "object" && !Array.isArray(rawBucket)
        ? (rawBucket as Record<string, unknown>)
        : {};
    if (svc in rawQuota || norm.monthly > 0 || norm.daily > 0) {
      normalizedQuota[svc] = {
        ...prevObj,
        month: norm.month,
        day: norm.day,
        monthly: norm.monthly,
        daily: norm.daily,
      };
    }

    const [monthlyLimit, dailyLimit] = QUOTA_LIMITS[svc] ?? [null, null];
    const monthlySoft = softLimit(monthlyLimit, reserve);
    const dailySoft = softLimit(dailyLimit, reserve);

    let status: QuotaStatus = "充裕";
    if (
      (monthlySoft !== null && norm.monthly >= monthlySoft) ||
      (dailySoft !== null && norm.daily >= dailySoft)
    ) {
      status = "已过裕度线";
    }
    if (
      (monthlyLimit !== null && norm.monthly >= monthlyLimit) ||
      (dailyLimit !== null && norm.daily >= dailyLimit)
    ) {
      status = "越免费线";
    }

    const price = UNIT_PRICE_USD[svc];
    const spendUsd = price !== undefined ? norm.monthly * price : null;
    const spendWarn = spendUsd !== null && spendUsd >= SPEND_WARN_USD;
    if (price !== undefined && spendUsd !== null) {
      spendRows.push({ svc, monthly: norm.monthly, price, usd: spendUsd, warn: spendWarn });
    }

    rows.push({
      svc,
      monthly: norm.monthly,
      daily: norm.daily,
      monthlyLimit,
      dailyLimit,
      monthlySoft,
      dailySoft,
      status,
      spendUsd,
      spendWarn,
      staleMonth: norm.staleMonth,
      staleDay: norm.staleDay,
    });
  }

  lines.push(
    "",
    `限额通道（保留 ${Math.round(reserve * 100)}% 裕度，裕度线 = 上限 ${Math.round((1 - reserve) * 100)}%）：`,
  );

  for (const r of rows) {
    const parts: string[] = [];
    if (r.monthlyLimit !== null) {
      parts.push(`本月 ${r.monthly}/${r.monthlyLimit}（裕度线 ${r.monthlySoft}）`);
    } else if (r.monthly > 0) {
      parts.push(`本月 ${r.monthly}`);
    }
    if (r.dailyLimit !== null) {
      parts.push(`今日 ${r.daily}/${r.dailyLimit}（裕度线 ${r.dailySoft}）`);
    } else if (r.daily > 0) {
      parts.push(`今日 ${r.daily}`);
    }
    if (!parts.length) {
      parts.push(`本月 ${r.monthly}，今日 ${r.daily}`);
    }

    const statusTag =
      r.status === "越免费线"
        ? " 🚫 越免费线"
        : r.status === "已过裕度线"
          ? " ⚠️ 已过裕度线"
          : "";

    const off = official[r.svc];
    const tail =
      off?.state === "ok" && r.svc === "firecrawl"
        ? ` | 官方剩余 ${off.remaining}/${off.total}`
        : off?.state === "ok" && r.svc === "tinyfish"
          ? ` | 钱包 ${off.balance} ${off.currency}`
          : off?.state === "unavailable" || off?.state === "no_permission"
            ? " | 官方查不到"
            : "";

    lines.push(`  ${r.svc}: ${parts.join("，")}${statusTag}${tail}`);
  }

  if (official.tinyfish?.state === "ok" && !rows.some((r) => r.svc === "tinyfish")) {
    lines.push(
      `  tinyfish: 钱包 ${official.tinyfish.balance} ${official.tinyfish.currency}（search/fetch $0/次）`,
    );
  }

  if (spendRows.length) {
    lines.push("", "按次计费估算（$/次 × 本月次数）：");
    for (const s of spendRows) {
      const cents = Number((s.price * 100).toFixed(4));
      const warnTag = s.warn ? " ⚠️ 已过月度警戒线" : "";
      lines.push(
        `  ${s.svc}: ${s.monthly} 次 × ${cents} 美分 = $${s.usd.toFixed(2)}（警戒线 $${SPEND_WARN_USD.toFixed(0)}/月）${warnTag}`,
      );
    }
  }

  const zh = official.zhihu;
  if (zh?.state === "ok" && zh.items?.length) {
    lines.push("", "知乎开放平台（当日限免）：");
    for (const it of zh.items) {
      lines.push(`  ${it.name}: ${it.remaining}/${it.total}`);
    }
  }

  const stamp = Object.values(official).find((v) => v?.probed_at)?.probed_at;
  if (stamp) {
    lines.push("", `官方数据时间：${stamp.slice(0, 16).replace("T", " ")}`);
  }

  return {
    lines,
    rows,
    normalizedQuota,
    bad,
    need,
    expiredSuspensions,
    unverifiedCount,
    reserve,
  };
}
