//! D-Reach 免费额度计数器 + 裕度线（quota.py 的 Rust 等价实现）。
//!
//! 契约与 `scripts/quota.py` 一致：同一 JSON 文件、同一 flock 锁文件、同一退出码与文案。
//! 子命令：status / budget / use <svc> [n] / check <svc> [n] / reset [svc]
//! 环境变量：D_REACH_RESERVE、D_REACH_QUOTA_FILE。
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::io::AsRawFd;
use std::path::{Path, PathBuf};
use std::process::exit;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value};

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}

const LOCK_EX: i32 = 2;
const LOCK_UN: i32 = 8;

const LIMITS: [(&str, Option<i64>, Option<i64>); 13] = [
    ("brightdata", Some(5000), None),
    ("exa", Some(2500), Some(50)),
    ("firecrawl", Some(1000), Some(200)),
    ("serper", Some(2500), None),
    ("brave", Some(1000), None),
    ("langsearch", None, Some(50)),
    ("jina_reader", None, Some(300)),
    ("xhs", None, Some(200)),
    ("bili", None, Some(200)),
    ("youcom", None, Some(100)),
    ("twitter", None, Some(100)),
    ("monid", Some(300), None),
    ("monid_free", None, Some(200)),
];

const FREE_CHANNELS: [&str; 13] = [
    "Firecrawl Developer Index",
    "TinyFish search/fetch",
    "Keenable 搜索",
    "StackExchange",
    "HN Algolia",
    "OpenAlex",
    "Crossref",
    "掘金",
    "SegmentFault",
    "36氪/InfoQ/澎湃/界面",
    "豆瓣",
    "gh CLI",
    "DeepWiki",
];

const UNIT_PRICE_USD: [(&str, f64); 2] = [("youcom", 0.005), ("monid", 0.001)];
const SPEND_WARN_USD: f64 = 20.0;

fn soft(limit: Option<i64>, reserve: f64) -> Option<i64> {
    limit.map(|l| ((l as f64) * (1.0 - reserve)).trunc() as i64)
}

fn limit_of(svc: &str) -> Option<(Option<i64>, Option<i64>)> {
    LIMITS
        .iter()
        .find(|(s, _, _)| *s == svc)
        .map(|(_, mo, day)| (*mo, *day))
}

fn quota_file() -> PathBuf {
    if let Ok(p) = env::var("D_REACH_QUOTA_FILE") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    let home = env::var("HOME").unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".agent-reach/quota.json")
}

fn reserve_val() -> f64 {
    match env::var("D_REACH_RESERVE") {
        Ok(s) => match s.parse::<f64>() {
            Ok(v) => v.clamp(0.0, 0.9),
            Err(_) => 0.30,
        },
        Err(_) => 0.30,
    }
}

// ---------- UTC 日历（civil_from_days，Hinnant 算法） ----------

fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as i64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = if m <= 2 { y + 1 } else { y };
    (y, m, d)
}

fn utc_today() -> (i64, u32, u32) {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    civil_from_days(secs.div_euclid(86400))
}

fn cur_month_str(y: i64, m: u32) -> String {
    format!("{:04}-{:02}", y, m)
}

fn cur_day_str(y: i64, m: u32, d: u32) -> String {
    format!("{:04}-{:02}-{:02}", y, m, d)
}

fn days_in_month(y: i64, m: u32) -> i64 {
    let leap = (y % 4 == 0 && y % 100 != 0) || y % 400 == 0;
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            if leap {
                29
            } else {
                28
            }
        }
        _ => 30,
    }
}

// ---------- 账本读写 ----------

fn load(path: &Path) -> Map<String, Value> {
    let txt = fs::read_to_string(path).unwrap_or_default();
    match serde_json::from_str::<Value>(&txt) {
        Ok(Value::Object(mut m)) => {
            m.remove("buckets");
            m
        }
        _ => Map::new(),
    }
}

fn nonneg_int(v: Option<&Value>) -> i64 {
    let n = match v {
        Some(Value::Number(n)) => {
            if let Some(i) = n.as_i64() {
                i
            } else if let Some(f) = n.as_f64() {
                f.trunc() as i64
            } else {
                0
            }
        }
        Some(Value::String(s)) => {
            let t = s.trim();
            t.parse::<i64>().unwrap_or(0)
        }
        Some(Value::Bool(b)) => {
            if *b {
                1
            } else {
                0
            }
        }
        _ => 0,
    };
    if n >= 0 {
        n
    } else {
        0
    }
}

fn bucket<'a>(
    d: &'a mut Map<String, Value>,
    svc: &str,
    cm: &str,
    cd: &str,
) -> &'a mut Map<String, Value> {
    let entry = d
        .entry(svc.to_string())
        .or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    let b = entry.as_object_mut().unwrap();
    let monthly = nonneg_int(b.get("monthly"));
    b.insert("monthly".to_string(), Value::from(monthly));
    let daily = nonneg_int(b.get("daily"));
    b.insert("daily".to_string(), Value::from(daily));
    if b.get("month").and_then(|v| v.as_str()) != Some(cm) {
        b.insert("monthly".to_string(), Value::from(0));
        b.insert("month".to_string(), Value::from(cm));
    }
    if b.get("day").and_then(|v| v.as_str()) != Some(cd) {
        b.insert("daily".to_string(), Value::from(0));
        b.insert("day".to_string(), Value::from(cd));
    }
    b
}

fn bucket_vals(d: &mut Map<String, Value>, svc: &str, cm: &str, cd: &str) -> (i64, i64) {
    let b = bucket(d, svc, cm, cd);
    let m = b.get("monthly").and_then(|v| v.as_i64()).unwrap_or(0);
    let dd = b.get("daily").and_then(|v| v.as_i64()).unwrap_or(0);
    (m, dd)
}

fn reset_stale_buckets(d: &mut Map<String, Value>, cm: &str, cd: &str) {
    let keys: Vec<String> = d.keys().cloned().collect();
    for svc in keys {
        if svc.starts_with('_') {
            continue;
        }
        let is_obj = matches!(d.get(&svc), Some(Value::Object(_)));
        if !is_obj {
            continue;
        }
        let stale = {
            let b = d.get(&svc).unwrap().as_object().unwrap();
            b.get("month").and_then(|v| v.as_str()) != Some(cm)
                || b.get("day").and_then(|v| v.as_str()) != Some(cd)
        };
        if stale {
            bucket(d, &svc, cm, cd);
        }
    }
}

fn save(path: &Path, d: &mut Map<String, Value>, cm: &str, cd: &str) {
    reset_stale_buckets(d, cm, cd);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let text = serde_json::to_string_pretty(&Value::Object(d.clone())).unwrap();
    let name = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!("{}.tmp.{}.{:?}", name, std::process::id(), 0));
    let write_res = (|| -> std::io::Result<()> {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        fs::rename(&tmp, path)?;
        Ok(())
    })();
    if write_res.is_err() {
        let _ = fs::remove_file(&tmp);
        panic!("save failed");
    }
}

fn with_lock<F: FnOnce() -> i32>(path: &Path, f: F) -> i32 {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let lock_path = path.with_file_name(format!(
        "{}.lock",
        path.file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_default()
    ));
    let fh = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&lock_path)
        .ok();
    if let Some(fh) = fh {
        unsafe {
            flock(fh.as_raw_fd(), LOCK_EX);
        }
        let code = f();
        unsafe {
            flock(fh.as_raw_fd(), LOCK_UN);
        }
        code
    } else {
        f()
    }
}

// ---------- 子命令 ----------

fn cmd_status(d: &mut Map<String, Value>, cm: &str, cd: &str) -> i32 {
    let mut s = String::from("{\n");
    for (i, (svc, mo, day)) in LIMITS.iter().enumerate() {
        let (m, dd) = bucket_vals(d, svc, cm, cd);
        let mo_s = mo.map(|v| v.to_string()).unwrap_or_else(|| "不限".to_string());
        let day_s = day
            .map(|v| v.to_string())
            .unwrap_or_else(|| "不限".to_string());
        s.push_str(&format!(
            "  \"{}\": {{\n    \"monthly\": \"{}/{}\",\n    \"daily\": \"{}/{}\"\n  }}",
            svc, m, mo_s, dd, day_s
        ));
        if i + 1 < LIMITS.len() {
            s.push(',');
        }
        s.push('\n');
    }
    s.push('}');
    println!("{}", s);
    0
}

fn fmt_g(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{:.0}", v)
    } else {
        // %g 对 0.5 这类简单值就是十进制短表示
        let s = format!("{:.6}", v);
        let s = s.trim_end_matches('0').trim_end_matches('.').to_string();
        s
    }
}

fn price_str(price: f64) -> String {
    format!("{} 美分", fmt_g(price * 100.0))
}

fn try_cmd(
    d: &mut Map<String, Value>,
    svc: &str,
    n: i64,
    consume: bool,
    cm: &str,
    cd: &str,
    path: &Path,
    reserve: f64,
) -> (i32, String) {
    let (mo, day) = match limit_of(svc) {
        Some(x) => x,
        None => {
            return (
                0,
                format!("{}: 无限额（免 Key/本地 CLI），不记账", svc),
            )
        }
    };
    let (monthly, daily) = bucket_vals(d, svc, cm, cd);
    let mo_eff = mo.filter(|m| *m > 0);
    let day_eff = day.filter(|m| *m > 0);

    let mut over: Vec<String> = Vec::new();
    if let Some(m) = mo_eff {
        if monthly + n > m {
            over.push(format!("月 {}+{}/{}", monthly, n, m));
        }
    }
    if let Some(dm) = day_eff {
        if daily + n > dm {
            over.push(format!("日 {}+{}/{}", daily, n, dm));
        }
    }
    if !over.is_empty() {
        return (
            1,
            format!(
                "{} 越免费线（{}）→ 不记账，立刻换备选/免费通道",
                svc,
                over.join("；")
            ),
        );
    }

    let sm = soft(mo_eff, reserve);
    let sd = soft(day_eff, reserve);
    let mut near: Vec<String> = Vec::new();
    if let (Some(m), Some(s)) = (mo_eff, sm) {
        if monthly + n > s {
            near.push(format!("月 {}+{}>{}/{}", monthly, n, s, m));
        }
    }
    if let (Some(dm), Some(s)) = (day_eff, sd) {
        if daily + n > s {
            near.push(format!("日 {}+{}>{}/{}", daily, n, s, dm));
        }
    }
    let code = if near.is_empty() { 0 } else { 2 };
    let mut m_after = monthly;
    let mut d_after = daily;
    if consume {
        m_after = monthly + n;
        d_after = daily + n;
        {
            let b = bucket(d, svc, cm, cd);
            b.insert("monthly".to_string(), Value::from(m_after));
            b.insert("daily".to_string(), Value::from(d_after));
        }
        save(path, d, cm, cd);
    }
    let state = if code == 2 { "已过裕度线" } else { "ok" };
    let hint = if code == 2 {
        "（仍记账；此后只用在免费通道拿不到的内容上）"
    } else {
        ""
    };
    let mut detail = format!(
        "{} {}{} [月 {}/{}",
        svc,
        state,
        hint,
        m_after,
        mo.map(|v| v.to_string())
            .unwrap_or_else(|| "不限".to_string())
    );
    if let (Some(m), Some(s)) = (mo_eff, sm) {
        detail.push_str(&format!("（裕度线 {}）", s));
        let _ = m;
    }
    detail.push_str(&format!(
        ", 日 {}/{}",
        d_after,
        day.map(|v| v.to_string())
            .unwrap_or_else(|| "不限".to_string())
    ));
    if let (Some(dm), Some(s)) = (day_eff, sd) {
        detail.push_str(&format!("（裕度线 {}）", s));
        let _ = dm;
    }
    detail.push(']');
    if !near.is_empty() {
        detail.push_str(&format!(" 触发：{}", near.join("；")));
    }
    (code, detail)
}

fn fmt_pct0(v: f64) -> String {
    format!("{:.0}%", v * 100.0)
}

fn cmd_budget(d: &mut Map<String, Value>, cm: &str, cd: &str, reserve: f64) -> i32 {
    let (y, m, day_now) = utc_today();
    let dim = days_in_month(y, m);
    let days_left = (dim - day_now as i64 + 1).max(1);
    let mut lines: Vec<String> = Vec::new();
    let mut advice: Vec<String> = Vec::new();
    lines.push(format!(
        "裕度：保留 {}（裕度线 = 上限的 {}）；本月剩 {} 天",
        fmt_pct0(reserve),
        fmt_pct0(1.0 - reserve),
        days_left
    ));
    lines.push(format!(
        "{:<13}{:>26}{:>18}  状态",
        "通道", "月 已用/裕度线/上限", "日 已用/裕度线"
    ));
    for (svc, mo, day) in LIMITS.iter() {
        let (monthly, daily) = bucket_vals(d, svc, cm, cd);
        let sm = soft(*mo, reserve);
        let sd = soft(*day, reserve);
        let mut sta = "充裕";
        if (mo.is_some() && sm.map(|s| monthly >= s).unwrap_or(false))
            || (day.is_some() && sd.map(|s| daily >= s).unwrap_or(false))
        {
            sta = "已过裕度线";
        }
        if (mo.is_some() && mo.map(|v| monthly >= v).unwrap_or(false))
            || (day.is_some() && day.map(|v| daily >= v).unwrap_or(false))
        {
            sta = "越免费线";
        }
        let m_col = if let Some(m) = mo {
            let s_part = sm.map(|s| s.to_string()).unwrap_or_else(|| "-".to_string());
            format!("{}/{}/{}", monthly, if sm.is_some() { s_part.as_str() } else { "-" }, m)
        } else {
            "—".to_string()
        };
        let d_col = if let Some(dm) = day {
            let s_part = sd.map(|s| s.to_string()).unwrap_or_else(|| "-".to_string());
            let _ = dm;
            format!("{}/{}", daily, if sd.is_some() { s_part.as_str() } else { "-" })
        } else if daily != 0 {
            format!("{}/—", daily)
        } else {
            "—".to_string()
        };
        lines.push(format!(
            "{:<13}{:>26}{:>18}  {}",
            svc, m_col, d_col, sta
        ));
        if mo.is_some() {
            let room_m = (sm.unwrap_or(0) - monthly).max(0);
            advice.push(format!(
                "{} 月余量到裕度线 {} 次（≈{}/日）",
                svc,
                room_m,
                room_m / days_left
            ));
        } else if let Some(_dm) = day {
            let room_d = (sd.unwrap_or(0) - daily).max(0);
            advice.push(format!("{} 日余量到裕度线 {} 次", svc, room_d));
        }
    }
    let mut out = lines.join("\n");
    let mut spend: Vec<(&str, i64, f64)> = Vec::new();
    for (svc, price) in UNIT_PRICE_USD.iter() {
        let n = bucket_vals(d, svc, cm, cd).0;
        let usd = n as f64 * price;
        spend.push((svc, n, usd));
    }
    if !spend.is_empty() {
        let mut lines2: Vec<String> = vec!["\n按次计费的通道（$/次 × 本月次数）：".to_string()];
        for (svc, n, usd) in spend.iter() {
            let warn = if *usd >= SPEND_WARN_USD {
                "  ⚠️ 已过月度警戒线"
            } else {
                ""
            };
            let price = UNIT_PRICE_USD
                .iter()
                .find(|(s, _)| s == svc)
                .map(|(_, p)| *p)
                .unwrap_or(0.0);
            lines2.push(format!(
                "  {}: {} 次 × {} = ${:.2}（警戒线 ${:.0}/月）{}",
                svc,
                n,
                price_str(price),
                usd,
                SPEND_WARN_USD,
                warn
            ));
        }
        out = out + "\n" + &lines2.join("\n");
    }
    out.push_str(&format!("\n\n今日可用（到裕度线）：{}", advice.join("；")));
    out.push_str(&format!(
        "\n免 Key 不限量通道（不记账，深挖优先铺满）：{}",
        FREE_CHANNELS.join(" / ")
    ));
    let off = d
        .get("_official")
        .and_then(|v| v.as_object())
        .cloned()
        .unwrap_or_default();
    if !off.is_empty() {
        out.push_str("\n官方额度校准（最近一次 quota_probe）：");
        // quota_probe.PROBES 的插入顺序；未知键按字母序接在后面（BTreeMap 默认顺序）
        const OFFICIAL_ORDER: [&str; 6] = [
            "firecrawl",
            "tinyfish",
            "zhihu",
            "exa",
            "jina_reader",
            "langsearch",
        ];
        let mut names: Vec<&String> = off.keys().collect();
        names.sort_by_key(|k| {
            OFFICIAL_ORDER
                .iter()
                .position(|o| o == k)
                .unwrap_or(usize::MAX)
        });
        for name in names {
            let v = off.get(name).unwrap();
            let st = v.get("state").and_then(|s| s.as_str()).unwrap_or("");
            let num = |k: &str| -> String {
                match v.get(k) {
                    Some(Value::String(s)) => s.clone(),
                    Some(Value::Number(n)) => n.to_string(),
                    Some(Value::Bool(b)) => {
                        if *b {
                            "True".to_string()
                        } else {
                            "False".to_string()
                        }
                    }
                    Some(Value::Null) | None => "None".to_string(),
                    Some(other) => other.to_string(),
                }
            };
            let period = |k: &str| -> String {
                let s = num(k);
                s.chars().take(10).collect()
            };
            if st == "ok" && name == "firecrawl" {
                out.push_str(&format!(
                    "\n  {}: 剩余 {}/{} credits，账期至 {}",
                    name,
                    num("remaining"),
                    num("total"),
                    period("period_end")
                ));
            } else if st == "ok" && name == "brightdata" {
                let note = v
                    .get("unit_note")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                let first = note.split('；').next().unwrap_or("");
                out.push_str(&format!(
                    "\n  {}: 剩余 {}/{} credits，账期至 {}",
                    name,
                    num("remaining"),
                    num("total"),
                    period("period_end")
                ));
                if !note.is_empty() {
                    out.push_str(&format!("（{}）", first));
                }
            } else if st == "ok" && name == "tinyfish" {
                out.push_str(&format!(
                    "\n  {}: 钱包 {} {}",
                    name,
                    num("balance"),
                    num("currency")
                ));
            } else if st == "ok" {
                out.push_str(&format!("\n  {}: ok", name));
            } else if st == "no_permission" {
                out.push_str(&format!("\n  {}: 权限不足", name));
            } else if st == "unavailable" {
                out.push_str(&format!("\n  {}: 无公开接口", name));
            } else if st == "no_key" {
                continue;
            } else {
                out.push_str(&format!("\n  {}: {}", name, num("error")));
            }
        }
        out.push_str("\n  （本地计数 = 我们发过几次；官方数字 = 厂商真实剩余，差异大说明漏记）");
    } else {
        out.push_str(
            "\n官方额度：尚未校准，跑 `python3 scripts/quota_probe.py`（fanout 结束会自动跑一次）",
        );
    }
    println!("{}", out);
    0
}

fn py_repr(s: &str) -> String {
    if !s.contains('\'') {
        format!("'{}'", s)
    } else if !s.contains('"') {
        format!("\"{}\"", s)
    } else {
        let esc = s.replace('\'', "\\'");
        format!("'{}'", esc)
    }
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let cmd = args.get(1).map(|s| s.as_str()).unwrap_or("status");
    let path = quota_file();
    let reserve = reserve_val();
    let (y, m, day_now) = utc_today();
    let cm = cur_month_str(y, m);
    let cd = cur_day_str(y, m, day_now);

    let code = with_lock(&path, || {
        let mut d = load(&path);
        match cmd {
            "status" => cmd_status(&mut d, &cm, &cd),
            "budget" => cmd_budget(&mut d, &cm, &cd, reserve),
            "use" | "check" => {
                let svc = args.get(2).cloned().unwrap_or_default();
                if svc.is_empty() {
                    println!("usage: quota.py use|check <service> [count]");
                    return 2;
                }
                let n = if let Some(a) = args.get(3) {
                    match a.parse::<i64>() {
                        Ok(v) => v,
                        Err(_) => {
                            println!("count 必须是整数：{}", py_repr(a));
                            return 2;
                        }
                    }
                } else {
                    1
                };
                let (code, msg) = try_cmd(&mut d, &svc, n, cmd == "use", &cm, &cd, &path, reserve);
                println!("{}", msg);
                code
            }
            "reset" => {
                let svc = args.get(2).cloned().unwrap_or_default();
                if !svc.is_empty() {
                    d.remove(&svc);
                } else {
                    for (k, _, _) in LIMITS.iter() {
                        d.remove(*k);
                    }
                }
                save(&path, &mut d, &cm, &cd);
                println!("reset {}", if svc.is_empty() { "all" } else { &svc });
                0
            }
            _ => {
                println!("unknown command: {}", cmd);
                2
            }
        }
    });
    exit(code);
}
