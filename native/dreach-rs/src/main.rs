// dreach-rs —— d-reach 启动期热路径的原生实现（route_config / prelude）。
// 与 scripts/route_config.py 和 scripts/fanout.sh 的 PYPRELUDE 块保持同契约：
// 同样的参数、同样的输出文案、同样的退出码。缺失时 fanout.sh 回退 python3。

use serde::de::{MapAccess, Visitor};
use serde::Deserializer;
use serde_json::Value;
use std::collections::HashSet;
use std::fmt;

mod merge;

// ---------- Python 兼容的字符串转义 / 引号 ----------

fn json_escape(s: &str, ensure_ascii: bool) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c if ensure_ascii && (c as u32) >= 0x7f => {
                let cp = c as u32;
                if cp <= 0xffff {
                    out.push_str(&format!("\\u{:04x}", cp));
                } else {
                    let v = cp - 0x10000;
                    out.push_str(&format!(
                        "\\u{:04x}\\u{:04x}",
                        0xd800 + (v >> 10),
                        0xdc00 + (v & 0x3ff)
                    ));
                }
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn json_str_list(items: &[String], ensure_ascii: bool) -> String {
    let mut s = String::from("[");
    for (i, it) in items.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str(&json_escape(it, ensure_ascii));
    }
    s.push(']');
    s
}

fn shlex_quote(s: &str) -> String {
    if s.is_empty() {
        return "''".to_string();
    }
    let safe = s.chars().all(|c| {
        c.is_ascii_alphanumeric()
            || matches!(c, '_' | '@' | '%' | '+' | '=' | ':' | ',' | '.' | '/' | '-')
    });
    if safe {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\"'\"'"))
    }
}

fn io_err_msg(e: &std::io::Error, path: &str) -> String {
    match e.kind() {
        std::io::ErrorKind::NotFound => {
            format!("[Errno 2] No such file or directory: '{}'", path)
        }
        std::io::ErrorKind::PermissionDenied => format!("[Errno 13] Permission denied: '{}'", path),
        std::io::ErrorKind::IsADirectory => format!("[Errno 21] Is a directory: '{}'", path),
        _ => format!("{}", e),
    }
}

// ---------- route_config 解析 ----------

#[derive(Clone)]
struct Entry {
    key: String,
    name: String,
    tier: String,
}

enum RErr {
    Registry(String),
    Other(String),
}

impl RErr {
    fn msg(&self) -> &str {
        match self {
            RErr::Registry(s) | RErr::Other(s) => s,
        }
    }
    fn prefix(&self) -> &'static str {
        match self {
            RErr::Registry(_) => "route-registry: ",
            RErr::Other(_) => "defaults: ",
        }
    }
}

fn extract_sections(src: &str) -> Option<&str> {
    let needle = "SECTIONS = [\n";
    let mut pos = 0usize;
    let mut start = None;
    loop {
        if src[pos..].starts_with(needle) {
            start = Some(pos + needle.len());
            break;
        }
        match src[pos..].find('\n') {
            Some(i) => {
                pos += i + 1;
                if pos >= src.len() {
                    break;
                }
            }
            None => break,
        }
    }
    let s = start?;
    let mut p = s;
    loop {
        if src[p..].starts_with(']') {
            return Some(&src[s..p]);
        }
        match src[p..].find('\n') {
            Some(i) => {
                p += i + 1;
                if p >= src.len() {
                    return None;
                }
            }
            None => return None,
        }
    }
}

fn split_entries(cap: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let b = cap.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i + 6 <= b.len() {
        if &b[i..i + 6] == b"\n    (" {
            parts.push(&cap[start..i]);
            start = i + 1;
            i = start + 5;
        } else {
            i += 1;
        }
    }
    parts.push(&cap[start..]);
    parts
}

fn parse_label(entry: &str) -> Option<(String, String)> {
    let s = entry.trim_start();
    let s = s.strip_prefix('(')?;
    let s = s.strip_prefix('"')?;
    let end = s.find('"')?;
    let key = &s[..end];
    if key.is_empty() || !key.bytes().all(|c| c.is_ascii_lowercase()) {
        return None;
    }
    let rest = &s[end + 1..];
    let rest = rest.strip_prefix(',')?;
    let rest = rest.trim_start();
    let rest = rest.strip_prefix('"')?;
    let end2 = rest.find('"')?;
    let name = &rest[..end2];
    if name.is_empty() {
        return None;
    }
    Some((key.to_string(), name.to_string()))
}

fn parse_deep(entry: &str) -> Option<bool> {
    for (i, c) in entry.char_indices() {
        if c != ',' {
            continue;
        }
        let rest = entry[i + 1..].trim_start();
        for (lit, val) in [("True", true), ("False", false)] {
            if let Some(after) = rest.strip_prefix(lit) {
                if after.trim_start().starts_with(')') {
                    return Some(val);
                }
            }
        }
    }
    None
}

fn parse_routes(
    script_path: &str,
    base_arg: &str,
    deep_arg: &str,
) -> Result<(Vec<Entry>, Vec<String>, Vec<String>), RErr> {
    let source = std::fs::read_to_string(script_path)
        .map_err(|e| RErr::Other(io_err_msg(&e, script_path)))?;
    let cap = extract_sections(&source)
        .ok_or_else(|| RErr::Registry("Could not parse SECTIONS route registry".to_string()))?;
    let mut entries = Vec::new();
    for part in split_entries(cap) {
        if let Some((key, name)) = parse_label(part) {
            let tier = if parse_deep(part) == Some(true) { "deep" } else { "base" };
            entries.push(Entry {
                key,
                name,
                tier: tier.to_string(),
            });
        }
    }
    let base_keys: Vec<String> = base_arg.split_whitespace().map(|s| s.to_string()).collect();
    let deep_keys: Vec<String> = deep_arg.split_whitespace().map(|s| s.to_string()).collect();
    if entries.is_empty() {
        return Err(RErr::Registry("No route entries found in SECTIONS".to_string()));
    }
    let bset: HashSet<String> = base_keys.iter().cloned().collect();
    let dset: HashSet<String> = deep_keys.iter().cloned().collect();
    if bset.len() != base_keys.len() || dset.len() != deep_keys.len() {
        return Err(RErr::Registry(
            "Duplicate route key in BASE_CHANNELS or DEEP_CHANNELS".to_string(),
        ));
    }
    if !bset.is_disjoint(&dset) {
        return Err(RErr::Registry(
            "Route key appears in both BASE_CHANNELS and DEEP_CHANNELS".to_string(),
        ));
    }
    let route_keys: HashSet<String> = entries.iter().map(|e| e.key.clone()).collect();
    let union: HashSet<String> = bset.union(&dset).cloned().collect();
    if route_keys != union {
        return Err(RErr::Registry(
            "SECTIONS does not match BASE_CHANNELS and DEEP_CHANNELS".to_string(),
        ));
    }
    for e in &entries {
        let expected = if dset.contains(&e.key) { "deep" } else { "base" };
        if e.tier != expected {
            return Err(RErr::Registry(format!("Route tier mismatch for {}", e.key)));
        }
    }
    Ok((entries, base_keys, deep_keys))
}

fn read_list(config: &Value, name: &str, allowed: &[String]) -> Result<Vec<String>, String> {
    let values = match config.get(name) {
        Some(Value::Array(a)) => a,
        _ => return Err(format!("{} 必须是字符串数组", name)),
    };
    let mut raw_items: Vec<&str> = Vec::new();
    for v in values {
        match v {
            Value::String(s) => raw_items.push(s.as_str()),
            _ => return Err(format!("{} 必须是字符串数组", name)),
        }
    }
    let mut result: Vec<String> = Vec::new();
    for raw in raw_items {
        let value = raw.trim().to_string();
        if value.is_empty() || value.contains(',') {
            return Err(format!("{} 每项必须是一个通道名", name));
        }
        if !allowed.iter().any(|a| a == &value) {
            return Err(format!("{} 含不适用的通道：{}", name, value));
        }
        if !result.contains(&value) {
            result.push(value);
        }
    }
    Ok(result)
}

struct Channel {
    key: String,
    name: String,
    tier: String,
    default_on: bool,
    deep_on: bool,
}

struct RouteData {
    enabled_by_default: Vec<String>,
    enabled_for_deep: Vec<String>,
    defaults_error: String,
    channels: Vec<Channel>,
}

fn py_json_err(e: &serde_json::Error, raw: &str) -> String {
    let line = e.line();
    let col = e.column().max(1);
    let mut idx = 0usize;
    for (li, l) in raw.split('\n').enumerate() {
        if li + 1 == line {
            idx += col.saturating_sub(1);
            break;
        }
        idx += l.chars().count() + 1;
    }
    let msg = e.to_string();
    let m = msg.to_lowercase();
    if m.contains("expected value") || m.contains("eof while parsing a value") {
        return format!(
            "Expecting value: line {} column {} (char {})",
            line, col, idx
        );
    }
    if m.contains("trailing characters") {
        return format!("Extra data: line {} column {} (char {})", line, col, idx);
    }
    if m.contains("key must be a string") || m.contains("expected `:`") {
        return format!(
            "Expecting property name enclosed in double quotes: line {} column {} (char {})",
            line, col, idx
        );
    }
    msg
}

fn load_data(
    script: &str,
    defaults: &str,
    base_arg: &str,
    deep_arg: &str,
) -> Result<RouteData, RErr> {
    let (entries, base_keys, deep_keys) = parse_routes(script, base_arg, deep_arg)?;
    let mut enabled_base: Vec<String> = Vec::new();
    let mut enabled_deep: Vec<String> = Vec::new();
    let mut error = String::new();
    let mut fallback = false;
    let raw_opt: Option<String> = match std::fs::read_to_string(defaults) {
        Ok(r) => Some(r),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            fallback = true;
            None
        }
        Err(e) => {
            error = format!("defaults: {}", io_err_msg(&e, defaults));
            None
        }
    };
    if error.is_empty() {
        if fallback {
            enabled_base = base_keys.clone();
            enabled_deep = deep_keys.clone();
        } else if let Some(raw) = raw_opt {
            match serde_json::from_str::<Value>(&raw) {
                Err(e) => error = format!("defaults: {}", py_json_err(&e, &raw)),
                Ok(Value::Object(map)) => {
                    let val = Value::Object(map);
                    match read_list(&val, "enabledByDefault", &base_keys) {
                        Err(msg) => error = format!("defaults: {}", msg),
                        Ok(b) => match read_list(&val, "enabledForDeep", &deep_keys) {
                            Err(msg) => error = format!("defaults: {}", msg),
                            Ok(d) => {
                                enabled_base = b;
                                enabled_deep = d;
                            }
                        },
                    }
                }
                Ok(_) => error = "defaults: 配置顶层必须是对象".to_string(),
            }
        }
    }
    if !error.is_empty() {
        enabled_base.clear();
        enabled_deep.clear();
    }
    let bset: HashSet<&String> = enabled_base.iter().collect();
    let dset: HashSet<&String> = enabled_deep.iter().collect();
    let channels = entries
        .iter()
        .map(|e| {
            let is_deep = e.tier == "deep";
            Channel {
                key: e.key.clone(),
                name: e.name.clone(),
                tier: e.tier.clone(),
                default_on: !is_deep && bset.contains(&e.key),
                deep_on: is_deep && dset.contains(&e.key),
            }
        })
        .collect();
    Ok(RouteData {
        enabled_by_default: enabled_base,
        enabled_for_deep: enabled_deep,
        defaults_error: error,
        channels,
    })
}

fn dump_route_json(d: &RouteData) -> String {
    let mut s = String::from("{");
    s.push_str("\"enabledByDefault\": ");
    s.push_str(&json_str_list(&d.enabled_by_default, false));
    s.push_str(", \"enabledForDeep\": ");
    s.push_str(&json_str_list(&d.enabled_for_deep, false));
    s.push_str(", \"defaults_error\": ");
    s.push_str(&json_escape(&d.defaults_error, false));
    s.push_str(", \"channels\": [");
    for (i, c) in d.channels.iter().enumerate() {
        if i > 0 {
            s.push_str(", ");
        }
        s.push_str("{\"key\": ");
        s.push_str(&json_escape(&c.key, false));
        s.push_str(", \"name\": ");
        s.push_str(&json_escape(&c.name, false));
        s.push_str(", \"tier\": ");
        s.push_str(&json_escape(&c.tier, false));
        s.push_str(", \"default_on\": ");
        s.push_str(if c.default_on { "true" } else { "false" });
        s.push_str(", \"deep_on\": ");
        s.push_str(if c.deep_on { "true" } else { "false" });
        s.push('}');
    }
    s.push_str("]}");
    s
}

fn pad(s: &str, width: usize) -> String {
    let n = s.chars().count();
    if n >= width {
        s.to_string()
    } else {
        format!("{}{}", s, " ".repeat(width - n))
    }
}

fn cmd_route_config(args: &[String]) -> i32 {
    let mut script = String::new();
    let mut defaults = String::new();
    let mut base = String::new();
    let mut deep = String::new();
    let mut format = String::new();
    let mut i = 0usize;
    while i < args.len() {
        let a = &args[i];
        let (key, val) = match a.split_once('=') {
            Some((k, v)) => (k.to_string(), Some(v.to_string())),
            None => (a.clone(), None),
        };
        let need = |i: usize, args: &[String]| -> Option<String> {
            if i + 1 < args.len() {
                Some(args[i + 1].clone())
            } else {
                None
            }
        };
        match key.as_str() {
            "--script" | "--defaults" | "--base" | "--deep" | "--format" => {
                let v = match val {
                    Some(v) => v,
                    None => match need(i, args) {
                        Some(v) => {
                            i += 1;
                            v
                        }
                        None => {
                            eprintln!("dreach-rs route-config: error: argument {}: expected one argument", key);
                            return 2;
                        }
                    },
                };
                match key.as_str() {
                    "--script" => script = v,
                    "--defaults" => defaults = v,
                    "--base" => base = v,
                    "--deep" => deep = v,
                    "--format" => format = v,
                    _ => {}
                }
            }
            "-h" | "--help" => {
                println!("usage: route_config.py --script SCRIPT --defaults DEFAULTS --base BASE --deep DEEP --format {{json,table,lists}}");
                return 0;
            }
            _ => {
                eprintln!("dreach-rs route-config: error: unrecognized arguments: {}", a);
                return 2;
            }
        }
        i += 1;
    }
    if script.is_empty() || defaults.is_empty() || base.is_empty() || deep.is_empty() || format.is_empty() {
        eprintln!("dreach-rs route-config: error: missing required argument (need --script --defaults --base --deep --format)");
        return 2;
    }
    if !matches!(format.as_str(), "json" | "table" | "lists") {
        eprintln!(
            "dreach-rs route-config: error: argument --format: invalid choice: '{}' (choose from 'json', 'table', 'lists')",
            format
        );
        return 2;
    }
    let data = match load_data(&script, &defaults, &base, &deep) {
        Ok(d) => d,
        Err(e) => RouteData {
            enabled_by_default: Vec::new(),
            enabled_for_deep: Vec::new(),
            defaults_error: format!("{}{}", e.prefix(), e.msg()),
            channels: Vec::new(),
        },
    };
    if format == "json" {
        println!("{}", dump_route_json(&data));
        return 0;
    }
    if format == "lists" {
        if !data.defaults_error.is_empty() {
            eprintln!("{}", data.defaults_error);
            return 2;
        }
        println!(
            "{}|{}",
            data.enabled_by_default.join(","),
            data.enabled_for_deep.join(",")
        );
        return 0;
    }
    for c in &data.channels {
        let state = if c.tier == "deep" {
            if c.deep_on {
                " [deep-on]"
            } else {
                " [not-deep]"
            }
        } else if c.default_on {
            " [default-on]"
        } else {
            " [not-default]"
        };
        println!("  {} {}  {}{}", pad(&c.key, 10), pad(&c.tier, 4), c.name, state);
    }
    if !data.defaults_error.is_empty() {
        let err = &data.defaults_error;
        if let Some(rest) = err.strip_prefix("route-registry: ") {
            println!("\n  路由注册表不一致（改代码，不是改配置）：{}", rest);
        } else if let Some(rest) = err.strip_prefix("defaults: ") {
            println!("\n  默认启用配置有误：{}", rest);
        }
    }
    println!("\n  用法: fanout.sh \"<query>\" [--deep] [--n N] [--on key1,key2] [--en \"<english>\"]");
    if data.defaults_error.is_empty() {
        0
    } else {
        2
    }
}

// ---------- prelude（fanout.sh 启动期一次性计算） ----------

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe - 719468
}

fn parse_offset(body: &str) -> Option<(i64, i64, i64)> {
    let parts: Vec<&str> = if body.contains(':') {
        body.split(':').collect()
    } else if body.len() == 4 {
        vec![&body[0..2], &body[2..4]]
    } else if body.len() == 6 {
        vec![&body[0..2], &body[2..4], &body[4..6]]
    } else {
        return None;
    };
    let h: i64 = parts.first()?.parse().ok()?;
    let m: i64 = parts.get(1).map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    let s: i64 = parts.get(2).map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    Some((h, m, s))
}

fn parse_time_part(tpart: &str) -> Option<(i64, i64, i64, f64)> {
    let (main, frac) = match tpart.split_once('.') {
        Some((a, b)) => (a, b),
        None => (tpart, ""),
    };
    let parts: Vec<&str> = if main.contains(':') {
        main.split(':').collect()
    } else if main.len() == 6 {
        vec![&main[0..2], &main[2..4], &main[4..6]]
    } else if main.len() == 4 {
        vec![&main[0..2], &main[2..4]]
    } else {
        return None;
    };
    let h: i64 = parts[0].parse().ok()?;
    let mi: i64 = parts.get(1).map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    let sec: i64 = parts.get(2).map(|s| s.parse().ok()).unwrap_or(Some(0))?;
    let f: f64 = if frac.is_empty() {
        0.0
    } else {
        format!("0.{}", frac).parse().ok()?
    };
    Some((h, mi, sec, f))
}

/// ISO 8601 → epoch 秒；naive（无时区）或无法解析 → None。
fn parse_iso_aware(s: &str) -> Option<f64> {
    let s = s.trim();
    let sep = s.find(|c| c == 'T' || c == 't' || c == ' ')?;
    let date_s = &s[..sep];
    let time_s = &s[sep + 1..];
    let (y, mo, d) = if date_s.len() == 10
        && date_s.as_bytes()[4] == b'-'
        && date_s.as_bytes()[7] == b'-'
    {
        (
            date_s[0..4].parse::<i64>().ok()?,
            date_s[5..7].parse::<i64>().ok()?,
            date_s[8..10].parse::<i64>().ok()?,
        )
    } else if date_s.len() == 8 {
        (
            date_s[0..4].parse::<i64>().ok()?,
            date_s[4..6].parse::<i64>().ok()?,
            date_s[6..8].parse::<i64>().ok()?,
        )
    } else {
        return None;
    };
    let tb = time_s.as_bytes();
    let mut tz: Option<i64> = None;
    let mut tz_start = time_s.len();
    if let Some(&last) = tb.last() {
        if last == b'Z' || last == b'z' {
            tz = Some(0);
            tz_start = time_s.len() - 1;
        }
    }
    if tz.is_none() {
        for (idx, &c) in tb.iter().enumerate() {
            if idx > 0 && (c == b'+' || c == b'-') {
                let sign = if c == b'+' { 1i64 } else { -1i64 };
                let (h, m, sec) = parse_offset(&time_s[idx + 1..])?;
                tz = Some(sign * (h * 3600 + m * 60 + sec));
                tz_start = idx;
                break;
            }
        }
    }
    let tz = tz?;
    let (h, mi, sec, frac) = parse_time_part(&time_s[..tz_start])?;
    let days = days_from_civil(y, mo, d);
    Some(days as f64 * 86400.0 + (h * 3600 + mi * 60 + sec) as f64 + frac - tz as f64)
}

// 顶层对象按文件键序保留（health 检查依赖挂起清单的顺序，只要与 python 一致）；
// 非对象 / 解析失败 → None（跳过挂起检查）。
fn parse_top_object(raw: &str) -> Option<Vec<(String, Value)>> {
    struct OrderVisitor(Vec<(String, Value)>);
    impl<'de> Visitor<'de> for OrderVisitor {
        type Value = Vec<(String, Value)>;
        fn expecting(&self, f: &mut fmt::Formatter) -> fmt::Result {
            write!(f, "a JSON object")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
            let mut out = self.0;
            while let Some(k) = map.next_key::<String>()? {
                let v: Value = map.next_value()?;
                out.push((k, v));
            }
            Ok(out)
        }
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    de.deserialize_map(OrderVisitor(Vec::new())).ok()
}

fn now_epoch() -> f64 {
    match std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => d.as_secs_f64(),
        Err(_) => 0.0,
    }
}

fn cmd_prelude(args: &[String]) -> i32 {
    if args.len() < 8 {
        eprintln!("dreach-rs prelude: need 8 args: DIR SCRIPT DEFAULTS BASE DEEP DOMAINS ENQ HEALTH");
        return 2;
    }
    let dir = &args[0];
    let script = &args[1];
    let defaults = &args[2];
    let base = &args[3];
    let deep = &args[4];
    let domains = &args[5];
    let enq = &args[6];
    let health = &args[7];
    let _ = dir;

    let mut inc: Vec<String> = Vec::new();
    let mut exc: Vec<String> = Vec::new();
    for raw in domains.split(',') {
        let mut d = raw.trim().to_lowercase();
        if d.is_empty() {
            continue;
        }
        let neg = d.starts_with('-');
        if neg {
            d = d[1..].to_string();
        }
        let d = match d.split_once("://") {
            Some((_, rest)) => rest,
            None => d.as_str(),
        };
        let d = match d.split_once('/') {
            Some((host, _)) => host,
            None => d,
        };
        let d = d.trim_matches('.').to_string();
        if d.is_empty() {
            continue;
        }
        if neg {
            exc.push(d);
        } else {
            inc.push(d);
        }
    }

    let cjk = enq
        .chars()
        .any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c) || ('\u{3400}'..='\u{4dbf}').contains(&c));
    let cjk_s = if cjk { "1" } else { "0" };

    let mut bad: Vec<String> = Vec::new();
    if let Ok(raw) = std::fs::read_to_string(health) {
        if let Some(pairs) = parse_top_object(&raw) {
            let now = now_epoch();
            for (key, val) in pairs.iter() {
                let obj = match val {
                    Value::Object(o) => o,
                    _ => continue,
                };
                let until = match obj.get("suspend_until") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    _ => continue,
                };
                if let Some(ts) = parse_iso_aware(&until) {
                    if ts > now {
                        bad.push(key.clone());
                    }
                }
            }
        }
    }

    let data = match load_data(script, defaults, base, deep) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{}{}", e.prefix(), e.msg());
            return 2;
        }
    };
    if !data.defaults_error.is_empty() {
        eprintln!("{}", data.defaults_error);
        return 2;
    }

    let inc_json = json_str_list(&inc, true);
    let exc_json = json_str_list(&exc, true);
    println!("D_REACH_INC_JSON={}", shlex_quote(&inc_json));
    println!("D_REACH_EXC_JSON={}", shlex_quote(&exc_json));
    println!("ENCJK={}", shlex_quote(cjk_s));
    println!("HEALTH_BAD={}", shlex_quote(&bad.join(" ")));
    println!(
        "DEFAULT_LISTS_BASE={}",
        shlex_quote(&data.enabled_by_default.join(","))
    );
    println!(
        "DEFAULT_LISTS_DEEP={}",
        shlex_quote(&data.enabled_for_deep.join(","))
    );
    0
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() {
        eprintln!("usage: dreach-rs <route-config|prelude|merge> [args]");
        std::process::exit(2);
    }
    let rc = match args[0].as_str() {
        "route-config" => cmd_route_config(&args[1..]),
        "prelude" => cmd_prelude(&args[1..]),
        "merge" => merge::run(&args[1..]),
        other => {
            eprintln!("dreach-rs: unknown command: {}", other);
            2
        }
    };
    std::process::exit(rc);
}
