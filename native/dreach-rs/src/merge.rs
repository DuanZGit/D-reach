// merge 子命令：fanout.sh 合并块的 Rust 等价实现（契约与 scripts/fanout.sh 内嵌 PY 块一致）。
// 输出顺序遵循原实现：stdout = 头 → 合并段 → 分节块 → 汇总；rounds md 按打印时序（分节在合并段前）。
use chrono::{DateTime, Local, TimeZone, Utc};
use regex::Regex;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;

// ---------- Python 语义小工具 ----------

pub fn py_truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub fn py_str(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True" } else { "False" }.into(),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                i.to_string()
            } else if let Some(u) = n.as_u64() {
                u.to_string()
            } else if let Some(f) = n.as_f64() {
                let s = format!("{}", f);
                if !s.contains('.') && !s.contains('e') && !s.contains('E') {
                    format!("{}.0", s)
                } else {
                    s
                }
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            let parts: Vec<String> = a.iter().map(py_repr).collect();
            format!("[{}]", parts.join(", "))
        }
        Value::Object(o) => {
            let parts: Vec<String> = o
                .iter()
                .map(|(k, val)| format!("{}: {}", py_repr(&Value::String(k.clone())), py_repr(val)))
                .collect();
            format!("{{{}}}", parts.join(", "))
        }
    }
}

fn py_repr(v: &Value) -> String {
    match v {
        Value::String(s) => {
            let mut out = String::from("'");
            for c in s.chars() {
                match c {
                    '\\' => out.push_str("\\\\"),
                    '\'' => out.push_str("\\'"),
                    '\n' => out.push_str("\\n"),
                    '\r' => out.push_str("\\r"),
                    '\t' => out.push_str("\\t"),
                    _ => out.push(c),
                }
            }
            out.push('\'');
            out
        }
        _ => py_str(v),
    }
}

/// `d.get(k)` 语义：非对象 → None。
fn jget<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(o) => o.get(key),
        _ => None,
    }
}

fn jget_or<'a>(v: &'a Value, key: &str, default: &'a Value) -> &'a Value {
    jget(v, key).unwrap_or(default)
}

/// `d.get(k) or default` 语义（None / 空 / 假值都回落）。
fn truthy_or<'a>(v: Option<&'a Value>, default: &'a Value) -> &'a Value {
    match v {
        Some(x) if py_truthy(x) => x,
        _ => default,
    }
}

static WS_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"\s+").unwrap());
static TAG_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"<[^>]+>").unwrap());
static CJK_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\u{4e00}-\u{9fff}]").unwrap());
static CJK_LOOSE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\u{4e00}-\u{9fff}\u{3400}-\u{4dbf}]").unwrap());
static WORD_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[a-z]{4,}").unwrap());
static NON_CJK_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[^\u{4e00}-\u{9fff}]").unwrap());
static HASH_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"#+").unwrap());
static BING_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?si)<h2[^>]*>\s*<a[^>]+href="([^"]+)"[^>]*>(.*?)</a>"#).unwrap()
});
static SEGFAULT_RE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?si)<a[^>]+href="(/a/[0-9A-Za-z_-]+)"[^>]*>(.*?)</a>"#).unwrap()
});

pub fn cjk(q: &str) -> bool {
    CJK_LOOSE_RE.is_match(q)
}

pub fn clean_val(v: &Value) -> String {
    match v {
        Value::Null => clean_str(""),
        Value::String(s) => clean_str(s),
        _ => clean_str(&py_str(v)),
    }
}

pub fn clean_str(s: &str) -> String {
    let mut out = TAG_RE.replace_all(s, " ").to_string();
    for _ in 0..3 {
        let new = html_escape::decode_html_entities(&out).to_string();
        if new == out {
            break;
        }
        out = new;
    }
    WS_RE.replace_all(&out, " ").trim().to_string()
}

fn chars_take(s: &str, n: usize) -> String {
    s.chars().take(n).collect()
}

fn trunc_str(s: &str, n: usize) -> String {
    let c = clean_str(s);
    let len = c.chars().count();
    let mut out = chars_take(&c, n);
    if len > n {
        out.push('…');
    }
    out
}

pub fn trunc_val(v: &Value, n: usize) -> String {
    match v {
        Value::Null => trunc_str("", n),
        Value::String(s) => trunc_str(s, n),
        _ => trunc_str(&py_str(v), n),
    }
}

// ---------- 网络 / 文件小工具 ----------

/// Python urlsplit 的最小等价：取 hostname（小写、去 userinfo、去端口）。
fn url_hostname(u: &str) -> String {
    let s = u.trim();
    let rest = match s.find("://") {
        Some(i) => &s[i + 3..],
        None => s,
    };
    let end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let authority = &rest[..end];
    let hostport = match authority.rfind('@') {
        Some(i) => &authority[i + 1..],
        None => authority,
    };
    let host = if hostport.starts_with('[') {
        match hostport.find(']') {
            Some(i) => &hostport[..=i],
            None => hostport,
        }
    } else {
        match hostport.rfind(':') {
            Some(i) => &hostport[..i],
            None => hostport,
        }
    };
    host.to_lowercase()
}

struct UrlParts {
    scheme: String,
    netloc: String,
    path: String,
    query: String,
}

/// Python urlsplit 拆分（与 urlsplit 的 tuple 顺序一致）。
fn urlsplit_py(u: &str) -> Option<UrlParts> {
    let s = u.trim();
    if s.is_empty() {
        return Some(UrlParts {
            scheme: String::new(),
            netloc: String::new(),
            path: String::new(),
            query: String::new(),
        });
    }
    // scheme: 第一个 ':' 前是字母开头且只含 [A-Za-z0-9+.-]
    let mut scheme = String::new();
    let mut rest = s;
    if let Some(i) = s.find(':') {
        let cand = &s[..i];
        if !cand.is_empty()
            && cand.chars().next().unwrap().is_ascii_alphabetic()
            && cand
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '-' || c == '.')
        {
            scheme = cand.to_lowercase();
            rest = &s[i + 1..];
        }
    }
    // netloc: '//' 开头
    let mut netloc = String::new();
    if rest.starts_with("//") {
        let after = &rest[2..];
        let end = after
            .find(|c| c == '/' || c == '?' || c == '#')
            .unwrap_or(after.len());
        netloc = after[..end].to_string();
        rest = &after[end..];
    }
    // query
    let (before_q, query) = match rest.find('?') {
        Some(i) => (&rest[..i], &rest[i + 1..]),
        None => (rest, ""),
    };
    // fragment 丢弃
    let path = match before_q.find('#') {
        Some(i) => &before_q[..i],
        None => before_q,
    };
    let query = match query.find('#') {
        Some(i) => &query[..i],
        None => query,
    };
    Some(UrlParts {
        scheme,
        netloc,
        path: path.to_string(),
        query: query.to_string(),
    })
}

fn quote_plus_py(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        let c = *b as char;
        if c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-' | '~') {
            out.push(c);
        } else if c == ' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

fn unquote_plus_py(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::new();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'+' {
            out.push(b' ');
            i += 1;
        } else if b == b'%' && i + 2 < bytes.len() {
            let h = (bytes[i + 1] as char).to_digit(16);
            let l = (bytes[i + 2] as char).to_digit(16);
            match (h, l) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                }
                _ => {
                    out.push(b);
                    i += 1;
                }
            }
        } else {
            out.push(b);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Python parse_qsl：去空值，保持顺序。
fn parse_qsl_py(q: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    if q.is_empty() {
        return out;
    }
    for pair in q.split('&') {
        if pair.is_empty() {
            continue;
        }
        let (k, v) = match pair.find('=') {
            Some(i) => (&pair[..i], &pair[i + 1..]),
            None => (pair, ""),
        };
        let kq = unquote_plus_py(k);
        let vq = unquote_plus_py(v);
        if vq.is_empty() {
            continue;
        }
        out.push((kq, vq));
    }
    out
}

fn urlencode_py(q: &[(String, String)]) -> String {
    let parts: Vec<String> = q
        .iter()
        .map(|(k, v)| format!("{}={}", quote_plus_py(k), quote_plus_py(v)))
        .collect();
    parts.join("&")
}

fn urlunsplit_py(scheme: &str, netloc: &str, path: &str, query: &str, fragment: &str) -> String {
    let mut url = String::new();
    if !scheme.is_empty() {
        url.push_str(scheme);
        url.push(':');
    }
    if !netloc.is_empty() {
        url.push_str("//");
        url.push_str(netloc);
    }
    let mut p = path.to_string();
    if !netloc.is_empty() && !p.is_empty() && !p.starts_with('/') {
        p.insert(0, '/');
    }
    url.push_str(&p);
    if !query.is_empty() {
        url.push('?');
        url.push_str(query);
    }
    if !fragment.is_empty() {
        url.push('#');
        url.push_str(fragment);
    }
    url
}

/// 跨源判重键（去 fragment / utm 类参数 / www 前缀 / 尾斜杠）。
fn norm_url(u: &str) -> String {
    norm_url_str(u.trim())
}

fn norm_url_str(s: &str) -> String {
    match urlsplit_py(s) {
        None => s.trim().to_lowercase(),
        Some(parts) => {
            let mut host = url_hostname(s);
            if host.starts_with("www.") {
                host = host[4..].to_string();
            }
            let q: Vec<(String, String)> = parse_qsl_py(&parts.query)
                .into_iter()
                .filter(|(k, _)| {
                    let kl = k.to_lowercase();
                    !(kl.starts_with("utm_")
                        || kl.starts_with("ref")
                        || kl.starts_with("fbclid")
                        || kl.starts_with("gclid")
                        || kl.starts_with("spm"))
                        && kl != "rankingid"
                        && kl != "ranking_id"
                })
                .collect();
            let mut path = parts.path.trim_end_matches('/').to_string();
            if path.is_empty() {
                path = "/".into();
            }
            let scheme = if parts.scheme.is_empty() {
                "https".to_string()
            } else {
                parts.scheme.to_lowercase()
            };
            urlunsplit_py(&scheme, &host, &path, &urlencode_py(&q), "")
        }
    }
}

fn display_url(u: &str) -> String {
    match urlsplit_py(u) {
        None => u.trim().to_string(),
        Some(parts) => {
            let q: Vec<(String, String)> = parse_qsl_py(&parts.query)
                .into_iter()
                .filter(|(k, _)| {
                    let kl = k.to_lowercase();
                    !matches!(
                        kl.as_str(),
                        "utm_source"
                            | "utm_medium"
                            | "utm_campaign"
                            | "utm_term"
                            | "utm_content"
                            | "fbclid"
                            | "gclid"
                    )
                })
                .collect();
            urlunsplit_py(&parts.scheme, &parts.netloc, &parts.path, &urlencode_py(&q), "")
        }
    }
}

// ---------- 合并上下文 ----------

pub struct Mctx {
    pub tmp: PathBuf,
    pub q: String,
    pub n: usize,
    inc: HashSet<String>,
    exc: HashSet<String>,
    dropped: usize,
}

impl Mctx {
    fn default_val(&self) -> &'static Value {
        static NULL: Value = Value::Null;
        &NULL
    }

    fn load_text(&self, name: &str) -> Option<String> {
        let p = self.tmp.join(name);
        let meta = fs::metadata(&p).ok()?;
        if meta.len() == 0 {
            return None;
        }
        let raw = fs::read(&p).ok()?;
        if raw.iter().all(|b| b.is_ascii_whitespace()) {
            return None;
        }
        match std::str::from_utf8(&raw) {
            Ok(s) => Some(s.to_string()),
            Err(_) => {
                let (decoded, _, had_err) =
                    encoding_rs::GB18030.decode(&raw);
                if !had_err {
                    Some(decoded.into_owned())
                } else {
                    Some(String::from_utf8_lossy(&raw).into_owned())
                }
            }
        }
    }

    fn load_json(&self, name: &str) -> Option<Value> {
        let t = self.load_text(name)?;
        serde_json::from_str::<Value>(&t).ok()
    }

    fn domain_ok(&mut self, u: &str) -> bool {
        if self.inc.is_empty() && self.exc.is_empty() {
            return true;
        }
        let host = url_hostname(u);
        let matches = |host: &str, d: &str| {
            !host.is_empty() && (host == d || host.ends_with(&format!(".{}", d)))
        };
        let keep = (self.inc.is_empty() || self.inc.iter().any(|d| matches(&host, d)))
            && !self.exc.iter().any(|d| matches(&host, d));
        if !keep {
            self.dropped += 1;
        }
        keep
    }

    fn rowify(&mut self, pairs: Vec<(Value, Value, Value)>) -> Vec<(String, String, String)> {
        self.rowify_len(pairs, 120)
    }

    fn rowify_len(
        &mut self,
        pairs: Vec<(Value, Value, Value)>,
        snip_len: usize,
    ) -> Vec<(String, String, String)> {
        let n = self.n;
        let mut out: Vec<(String, String, String)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (t, u, x) in pairs {
            let t = clean_val(&t);
            let u = match &u {
                Value::Null => String::new(),
                Value::Bool(b) if !*b => String::new(),
                Value::String(s) if s.is_empty() => String::new(),
                Value::Number(n) if n.as_f64() == Some(0.0) => String::new(),
                Value::Array(a) if a.is_empty() => String::new(),
                Value::Object(o) if o.is_empty() => String::new(),
                other => py_str(other),
            }
            .trim()
            .to_string();
            let x = clean_val(&x);
            if t.is_empty() || !u.starts_with("http") || seen.contains(&u) {
                continue;
            }
            if !self.domain_ok(&u) {
                continue;
            }
            seen.insert(u.clone());
            out.push((
                t.chars().take(170).collect(),
                u,
                x.chars().take(snip_len).collect(),
            ));
            if out.len() >= n {
                break;
            }
        }
        out
    }
}

pub enum Res {
    None,
    Str(String),
    Err(String),
    Rows(Vec<(String, String, String)>),
}

fn walk_generic(ctx: &mut Mctx, d: &Value) -> Vec<(Value, Value, Value)> {
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    fn walk(o: &Value, out: &mut Vec<(Value, Value, Value)>) {
        match o {
            Value::Object(map) => {
                let mut u: Option<&Value> = None;
                for k in ["url", "link", "html_url", "landing_page_url"] {
                    if let Some(v) = map.get(k) {
                        if py_truthy(v) {
                            u = Some(v);
                            break;
                        }
                    }
                }
                let mut t: Option<&Value> = None;
                for k in ["title", "name"] {
                    if let Some(v) = map.get(k) {
                        if py_truthy(v) {
                            t = Some(v);
                            break;
                        }
                    }
                }
                if let (Some(uv), Some(_tv)) = (u, t) {
                    if let Value::String(us) = uv {
                        if us.starts_with("http") {
                            let mut x: Option<&Value> = None;
                            for k in ["snippet", "description", "summary", "text"] {
                                if let Some(v) = map.get(k) {
                                    if py_truthy(v) {
                                        x = Some(v);
                                        break;
                                    }
                                }
                            }
                            let xv = x.cloned().unwrap_or(Value::Null);
                            let xd = Value::String(trunc_val(&xv, 100));
                            out.push((t.unwrap().clone(), uv.clone(), xd));
                        }
                    }
                }
                for v in map.values() {
                    walk(v, out);
                }
            }
            Value::Array(a) => {
                for v in a {
                    walk(v, out);
                }
            }
            _ => {}
        }
    }
    walk(d, &mut out);
    let _ = ctx;
    out
}

fn query_tokens(q: &str) -> HashSet<String> {
    let cq = clean_str(q).to_lowercase();
    let mut toks: HashSet<String> = HashSet::new();
    for m in WORD_RE.find_iter(&cq) {
        toks.insert(m.as_str().to_string());
    }
    let cjk_only: String = NON_CJK_RE.replace_all(&cq, "").to_string();
    let chars: Vec<char> = cjk_only.chars().collect();
    for i in 0..chars.len().saturating_sub(1) {
        let pair: String = chars[i..i + 2].iter().collect();
        toks.insert(pair);
    }
    toks
}

fn s_val(s: &str) -> Value {
    Value::String(s.to_string())
}

fn first_str_or<'a>(v: &'a Value, keys: &[&str], default: &'a Value) -> &'a Value {
    for k in keys {
        if let Some(x) = jget(v, k) {
            if py_truthy(x) {
                return x;
            }
        }
    }
    default
}

/// Python `(x or "")` 语义：假值 → 空串，真值 → str(x)。
fn str_truthy(v: &Value) -> String {
    if py_truthy(v) {
        py_str(v)
    } else {
        String::new()
    }
}

// ---------- 每路解析器 ----------

fn r_bing(ctx: &mut Mctx) -> Res {
    let t = match ctx.load_text("bing.html") {
        Some(t) => t,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    for cap in BING_RE.captures_iter(&t) {
        let u = cap.get(1).map(|m| m.as_str()).unwrap_or("").to_string();
        let ti = clean_str(cap.get(2).map(|m| m.as_str()).unwrap_or(""));
        if !ti.is_empty() && u.starts_with("http") {
            out.push((s_val(&ti), s_val(&u), s_val("")));
        }
    }
    let mut rows = ctx.rowify(out);
    if !rows.is_empty() {
        let toks = query_tokens(&ctx.q);
        if !toks.is_empty() {
            let need = if toks.len() >= 3 { 2 } else { 1 };
            let keep: Vec<(String, String, String)> = rows
                .iter()
                .filter(|r| {
                    let low = r.0.to_lowercase();
                    toks.iter().filter(|k| low.contains(k.as_str())).count() >= need
                })
                .cloned()
                .collect();
            if keep.is_empty() {
                return Res::Err(format!(
                    "返回 {} 条但与查询完全无关（疑似反爬投毒：本机实测 cn.bing 返回法语食谱/乌尔都语诗歌等填充页，同 query 稳定复现；加随机参数 / no-cache / 换 UA 均无效）",
                    rows.len()
                ));
            }
            rows = keep;
        }
    }
    Res::Rows(rows)
}

fn r_se(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("se.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(items)) = jget(&d, "items") {
        for i in items {
            let score = jget(i, "score").cloned().unwrap_or_else(|| s_val("-"));
            let ac = jget(i, "answer_count").cloned().unwrap_or_else(|| json!(0));
            let mut x = format!("score {} · {} 答", py_str(&score), py_str(&ac));
            if jget(i, "is_answered").map(py_truthy).unwrap_or(false) {
                x.push_str(" · ✅已采纳");
            }
            out.push((
                jget(i, "title").cloned().unwrap_or_else(|| s_val("")),
                jget(i, "link").cloned().unwrap_or_else(|| s_val("")),
                s_val(&x),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_hn(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("hn.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(hits)) = jget(&d, "hits") {
        for h in hits {
            let mut u = jget(h, "url").cloned().unwrap_or(Value::Null);
            if !py_truthy(&u) {
                if let Some(oid) = jget(h, "objectID") {
                    if py_truthy(oid) {
                        u = s_val(&format!(
                            "https://news.ycombinator.com/item?id={}",
                            py_str(oid)
                        ));
                    } else {
                        u = s_val("");
                    }
                } else {
                    u = s_val("");
                }
            }
            let pts = jget(h, "points").cloned().unwrap_or_else(|| json!(0));
            let nc = jget(h, "num_comments").cloned().unwrap_or_else(|| json!(0));
            out.push((
                jget(h, "title").cloned().unwrap_or_else(|| s_val("")),
                u,
                s_val(&format!("{} 分 · {} 评论", py_str(&pts), py_str(&nc))),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_jj(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("jj.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    fn walk(o: &Value, out: &mut Vec<(Value, Value, Value)>) {
        match o {
            Value::Object(map) => {
                if let Some(ai) = map.get("article_info") {
                    if ai.is_object() {
                        if let Some(t) = jget(ai, "title") {
                            if py_truthy(t) {
                                let mut aid = jget(ai, "article_id").cloned().unwrap_or(Value::Null);
                                if !py_truthy(&aid) {
                                    aid = jget(o, "article_id").cloned().unwrap_or(Value::Null);
                                }
                                let url = if py_truthy(&aid) {
                                    format!("https://juejin.cn/post/{}", py_str(&aid))
                                } else {
                                    String::new()
                                };
                                let brief = jget(ai, "brief_content").cloned().unwrap_or_else(|| s_val(""));
                                out.push((
                                    t.clone(),
                                    s_val(&url),
                                    s_val(&trunc_val(&brief, 90)),
                                ));
                            }
                        }
                    }
                }
                for v in map.values() {
                    walk(v, out);
                }
            }
            Value::Array(a) => {
                for v in a {
                    walk(v, out);
                }
            }
            _ => {}
        }
    }
    walk(&d, &mut out);
    Res::Rows(ctx.rowify(out))
}

fn r_oalex(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("oalex.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(ws)) = jget(&d, "results") {
        for w in ws {
            let t = first_str_or(w, &["display_name", "title"], ctx.default_val());
            let id = first_str_or(w, &["id", "doi"], ctx.default_val());
            let cite = jget(w, "cited_by_count").cloned().unwrap_or_else(|| json!(0));
            out.push((
                t.clone(),
                id.clone(),
                s_val(&format!("被引 {}", py_str(&cite))),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_crossref(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("crossref.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(items)) = jget(jget(&d, "message").unwrap_or(&Value::Null), "items") {
        for it in items {
            let mut ti_v = Value::String(String::new());
            if let Some(t) = jget(it, "title") {
                if py_truthy(t) {
                    match t {
                        Value::Array(a) if !a.is_empty() => ti_v = a[0].clone(),
                        Value::String(_) => ti_v = t.clone(),
                        _ => {}
                    }
                }
            }
            let mut yr = String::new();
            if let Some(pubv) = jget(it, "published") {
                if let Some(dp) = jget(pubv, "date-parts") {
                    let v = dp
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(|a| a.as_array())
                        .and_then(|a| a.first());
                    if let Some(v) = v {
                        yr = py_str(v);
                    }
                }
            }
            let u = first_str_or(it, &["URL", "DOI"], ctx.default_val()).clone();
            out.push((ti_v, u, s_val(&yr)));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_segfault(ctx: &mut Mctx) -> Res {
    let t = match ctx.load_text("segfault.html") {
        Some(t) => t,
        None => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    for cap in SEGFAULT_RE.captures_iter(&t) {
        let path = cap.get(1).map(|m| m.as_str()).unwrap_or("");
        let txt = clean_str(cap.get(2).map(|m| m.as_str()).unwrap_or(""));
        if txt.chars().count() > 4 {
            out.push((
                s_val(&txt),
                s_val(&format!("https://segmentfault.com{}", path)),
                s_val(""),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_gh(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("gh.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let items = match jget(&d, "items") {
        Some(Value::Array(a)) => a,
        _ => return Res::None,
    };
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    for it in items {
        let fnm = jget(it, "full_name").cloned().unwrap_or_else(|| s_val(""));
        let stars = jget(it, "stargazers_count").cloned().unwrap_or_else(|| json!(0));
        let desc = jget(it, "description").cloned().unwrap_or_else(|| s_val(""));
        out.push((
            s_val(&format!("{} ★{}", py_str(&fnm), py_str(&stars))),
            jget(it, "html_url").cloned().unwrap_or_else(|| s_val("")),
            s_val(&trunc_val(&desc, 100)),
        ));
    }
    Res::Rows(ctx.rowify(out))
}

fn r_xhs(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("xhs.json") {
        Some(d) if d.is_object() => d,
        _ => return Res::None,
    };
    let data = truthy_or(jget(&d, "data"), &Value::Null);
    let items = match jget(data, "items") {
        Some(Value::Array(a)) => a,
        _ => return Res::None,
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for it in items.iter().take(6) {
        let nc = truthy_or(jget(it, "note_card"), &Value::Null);
        let title_v = first_str_or(nc, &["display_title", "desc"], ctx.default_val());
        let note_v = jget(it, "id").cloned().unwrap_or_else(|| s_val(""));
        if !py_truthy(title_v) || !py_truthy(&note_v) {
            continue;
        }
        let user = truthy_or(jget(nc, "user"), &Value::Null);
        let author = str_truthy(first_str_or(user, &["nickname"], &Value::Null))
            .trim()
            .to_string();
        let inter = truthy_or(jget(nc, "interact_info"), &Value::Null);
        let likes = str_truthy(first_str_or(inter, &["liked_count"], &Value::Null))
            .trim()
            .to_string();
        let mut parts: Vec<String> = Vec::new();
        if !author.is_empty() {
            parts.push(author);
        }
        if !likes.is_empty() {
            parts.push(format!("{} 赞", likes));
        }
        let meta = if parts.is_empty() {
            "小红书笔记".to_string()
        } else {
            parts.join(" · ")
        };
        rows.push((
            s_val(&trunc_val(title_v, 80)),
            s_val(&format!("https://www.xiaohongshu.com/explore/{}", py_str(&note_v))),
            s_val(&meta),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_bili(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("bili.json") {
        Some(d) if d.is_object() => d,
        _ => return Res::None,
    };
    let result = truthy_or(jget(&d, "result"), &Value::Null);
    let vs = match jget(result, "videos") {
        Some(Value::Array(a)) => a,
        _ => return Res::None,
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for v in vs.iter().take(6) {
        let bvid = jget(v, "bvid").cloned().unwrap_or_else(|| s_val(""));
        if !py_truthy(&bvid) {
            continue;
        }
        let t = jget(v, "title").cloned().unwrap_or_else(|| s_val(""));
        let meta = format!(
            "{} · {} 播放 · {}",
            jget(v, "author").map(py_str).unwrap_or_default(),
            jget(v, "play").map(py_str).unwrap_or_default(),
            jget(v, "duration").map(py_str).unwrap_or_default()
        );
        rows.push((
            s_val(&trunc_val(&t, 80)),
            s_val(&format!(
                "https://www.bilibili.com/video/{}",
                py_str(&bvid)
            )),
            s_val(&meta),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_socialfree(ctx: &mut Mctx, key: &str) -> Res {
    let d = match ctx.load_json(&format!("{}.json", key)) {
        Some(d) if d.is_object() => d,
        _ => return Res::None,
    };
    let items = match jget(&d, "items") {
        Some(Value::Array(a)) => a,
        _ => return Res::None,
    };
    let status = jget(&d, "status").map(py_str).unwrap_or_default();
    if status == "failed" && items.is_empty() {
        let mut errs: Vec<String> = Vec::new();
        if let Some(Value::Array(ea)) = jget(&d, "errors") {
            for e in ea {
                if e.is_object() {
                    if let Some(c) = jget(e, "code") {
                        if py_truthy(c) {
                            errs.push(py_str(c));
                        }
                    }
                }
            }
        }
        if errs.is_empty() {
            return Res::Rows(ctx.rowify(Vec::new()));
        }
        let mut uniq: Vec<String> = Vec::new();
        for e in errs {
            if !uniq.contains(&e) {
                uniq.push(e);
            }
        }
        let joined = uniq.join("、");
        let msg = chars_take(&joined, 160);
        return Res::Err(format!("免费社媒通道未取到结果：{}", msg));
    }
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for it in items.iter().take(6) {
        if !it.is_object() {
            continue;
        }
        let title_raw = jget(it, "title")
            .filter(|x| py_truthy(x))
            .map(py_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        let title = if !title_raw.is_empty() {
            title_raw
        } else {
            let txt = jget(it, "text")
                .filter(|x| py_truthy(x))
                .map(py_str)
                .unwrap_or_default()
                .trim()
                .to_string();
            trunc_str(&txt, 60)
        };
        let url = first_str_or(it, &["canonical_url"], ctx.default_val()).clone();
        if title.is_empty() || !py_truthy(&url) {
            continue;
        }
        let m = truthy_or(jget(it, "metrics"), &Value::Null);
        let mut meta: Vec<String> = Vec::new();
        for (label, mk) in [
            ("热度", "heat"),
            ("播放", "views"),
            ("赞", "likes"),
            ("分", "score"),
            ("评论", "comments"),
        ] {
            if let Some(v) = jget(m, mk) {
                let excluded = match v {
                    Value::Null => true,
                    Value::Bool(b) => !*b,
                    Value::String(s) => s.is_empty(),
                    Value::Number(n) => n.as_f64() == Some(0.0),
                    _ => false,
                };
                if !excluded {
                    meta.push(format!("{} {}", label, py_str(v)));
                }
            }
        }
        rows.push((
            s_val(&trunc_str(&title, 80)),
            url,
            s_val(&meta.join(" · ")),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_fcdev(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("fcdev.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(Value::Array(items)) = jget(&d, "data") {
        let mut rows: Vec<(Value, Value, Value)> = Vec::new();
        for it in items {
            let xv = first_str_or(it, &["description", "snippet"], ctx.default_val()).clone();
            rows.push((
                jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
                jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
                s_val(&trunc_val(&xv, 100)),
            ));
        }
        return Res::Rows(ctx.rowify(rows));
    }
    let pairs = walk_generic(ctx, &d);
    Res::Rows(ctx.rowify(pairs))
}

fn r_tf(ctx: &mut Mctx) -> Res {
    let t = match ctx.load_text("tf.json") {
        Some(t) => t,
        None => return Res::None,
    };
    let mut r: Option<Value> = None;
    if t.trim_start().starts_with('{') {
        r = serde_json::from_str::<Value>(&t).ok();
    } else {
        for line in t.lines() {
            if let Some(rest) = line.strip_prefix("data:") {
                let d = rest.trim();
                if d.starts_with('{') {
                    r = serde_json::from_str::<Value>(d).ok();
                    break;
                }
            }
        }
    }
    let r = match r {
        Some(v) if v.is_object() => v,
        _ => return Res::None,
    };
    if let Some(err) = jget(&r, "error") {
        if py_truthy(err) {
            let msg = match err {
                Value::Object(_) => {
                    let m = jget(err, "message").cloned().unwrap_or_else(|| err.clone());
                    py_str(&m)
                }
                _ => py_str(err),
            };
            return Res::Err(format!("TinyFish API 错误：{}", chars_take(&msg, 120)));
        }
    }
    let res = truthy_or(jget(&r, "result"), &Value::Null);
    let mut results: Option<Value> = None;
    if let Some(sc) = jget(res, "structuredContent") {
        if sc.is_object() {
            let a = jget(sc, "results");
            let b = jget(sc, "data");
            let combined = if a.map(py_truthy).unwrap_or(false) {
                a.cloned()
            } else if b.map(py_truthy).unwrap_or(false) {
                b.cloned()
            } else {
                None
            };
            results = combined;
        }
    }
    if results.is_none() {
        if let Some(Value::Array(blocks)) = jget(res, "content") {
            for block in blocks {
                if !block.is_object() {
                    continue;
                }
                let txt = match jget(block, "text") {
                    Some(Value::String(s)) if !s.is_empty() => s.clone(),
                    _ => continue,
                };
                if let Ok(inner) = serde_json::from_str::<Value>(&txt) {
                    let cand = jget(&inner, "results")
                        .filter(|x| py_truthy(x))
                        .cloned()
                        .or_else(|| jget(&inner, "data").cloned());
                    if let Some(c) = cand {
                        results = Some(c);
                        break;
                    }
                }
            }
        }
    }
    let rows = match results {
        None => {
            let pairs = walk_generic(ctx, res);
            ctx.rowify(pairs)
        }
        Some(Value::Array(items)) => {
            let mut rows: Vec<(Value, Value, Value)> = Vec::new();
            for it in &items {
                let xv = first_str_or(it, &["snippet", "description"], ctx.default_val()).clone();
                rows.push((
                    jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
                    jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
                    s_val(&trunc_val(&xv, 100)),
                ));
            }
            ctx.rowify(rows)
        }
        Some(_) => {
            let pairs = walk_generic(ctx, res);
            ctx.rowify(pairs)
        }
    };
    if rows.is_empty() {
        return Res::Err(
            "TinyFish 返回 0 条（凭据无效或限流时也会 0 条；看 tf.err）".into(),
        );
    }
    Res::Rows(rows)
}

fn r_langsearch(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("langsearch.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(code) = jget(&d, "code") {
        let ok = code.is_null() || code.as_i64() == Some(200);
        if !ok {
            let msg = trunc_val(jget(&d, "msg").unwrap_or(&Value::Null), 160);
            return Res::Err(format!("body code={} {}", py_str(code), msg));
        }
    }
    let data = truthy_or(jget(&d, "data"), &Value::Null);
    let wp = truthy_or(jget(data, "webPages"), &Value::Null);
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(vals)) = jget(wp, "value") {
        for v in vals {
            let mut x = trunc_val(
                first_str_or(v, &["snippet", "text"], ctx.default_val()),
                100,
            );
            if let Some(dp) = jget(v, "datePublished") {
                if py_truthy(dp) {
                    let s = py_str(dp);
                    let head: String = s.chars().take(10).collect();
                    x = format!("{} · {}", x, head);
                }
            }
            out.push((
                jget(v, "name").cloned().unwrap_or_else(|| s_val("")),
                jget(v, "url").cloned().unwrap_or_else(|| s_val("")),
                s_val(&x),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_exa(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("exa.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(err) = jget(&d, "error") {
        if py_truthy(err) {
            return Res::Err(trunc_val(err, 200));
        }
    }
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(items)) = jget(&d, "results") {
        for x in items {
            let xv = first_str_or(x, &["snippet", "text"], ctx.default_val()).clone();
            out.push((
                jget(x, "title").cloned().unwrap_or_else(|| s_val("")),
                jget(x, "url").cloned().unwrap_or_else(|| s_val("")),
                s_val(&trunc_val(&xv, 100)),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_tavily(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("tavily.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let err = jget(&d, "error");
    let detail = jget(&d, "detail");
    if err.map(py_truthy).unwrap_or(false) || detail.map(py_truthy).unwrap_or(false) {
        let chosen = err.filter(|x| py_truthy(x)).or_else(|| detail.filter(|x| py_truthy(x)));
        let msg = py_str(chosen.unwrap_or(&Value::Null));
        return Res::Err(trunc_str(&msg, 200));
    }
    match jget(&d, "results") {
        Some(Value::Array(items)) => {
            let mut out: Vec<(Value, Value, Value)> = Vec::new();
            for it in items {
                let c = first_str_or(it, &["content"], ctx.default_val()).clone();
                out.push((
                    jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
                    jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
                    s_val(&trunc_val(&c, 120)),
                ));
            }
            Res::Rows(ctx.rowify(out))
        }
        _ => {
            let pairs = walk_generic(ctx, &d);
            Res::Rows(ctx.rowify(pairs))
        }
    }
}

fn r_parallel(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("parallel.json") {
        Some(d) => d,
        None => return Res::None,
    };
    match jget(&d, "results") {
        Some(Value::Array(items)) => {
            let mut rows: Vec<(Value, Value, Value)> = Vec::new();
            for it in items {
                let mut snip = String::new();
                if let Some(ex) = jget(it, "excerpts") {
                    if let Value::Array(ea) = ex {
                        if !ea.is_empty() {
                            let joined: String = ea
                                .iter()
                                .map(|e| py_str(e))
                                .collect::<Vec<String>>()
                                .join(" ");
                            snip = trunc_str(&joined, 120);
                        }
                    }
                }
                if let Some(pd) = jget(it, "publish_date") {
                    if py_truthy(pd) {
                        snip = format!("[{}] {}", py_str(pd), snip);
                    }
                }
                rows.push((
                    jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
                    jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
                    s_val(&snip),
                ));
            }
            Res::Rows(ctx.rowify(rows))
        }
        _ => {
            let pairs = walk_generic(ctx, &d);
            Res::Rows(ctx.rowify(pairs))
        }
    }
}

fn r_serper(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("serper.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let msg_v = jget(&d, "message");
    let err_v = jget(&d, "error");
    if msg_v.map(py_truthy).unwrap_or(false) || err_v.map(py_truthy).unwrap_or(false) {
        let chosen = msg_v.filter(|x| py_truthy(x)).or_else(|| err_v.filter(|x| py_truthy(x)));
        return Res::Err(trunc_str(&py_str(chosen.unwrap_or(&Value::Null)), 200));
    }
    let mut rows_v: Vec<Value> = Vec::new();
    if let Some(Value::Array(org)) = jget(&d, "organic") {
        rows_v.extend(org.iter().cloned());
    }
    let kg = truthy_or(jget(&d, "knowledgeGraph"), &Value::Null);
    let kg_t = jget(kg, "title");
    let kg_l = jget(kg, "descriptionLink");
    if kg_t.map(py_truthy).unwrap_or(false) && kg_l.map(py_truthy).unwrap_or(false) {
        rows_v.insert(
            0,
            json!({
                "title": kg_t.cloned().unwrap_or(Value::Null),
                "link": kg_l.cloned().unwrap_or(Value::Null),
                "snippet": jget(kg, "description").cloned().unwrap_or_else(|| s_val("")),
            }),
        );
    }
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    for x in rows_v {
        let sn = jget(&x, "snippet").cloned().unwrap_or_else(|| s_val(""));
        out.push((
            jget(&x, "title").cloned().unwrap_or_else(|| s_val("")),
            jget(&x, "link").cloned().unwrap_or_else(|| s_val("")),
            s_val(&trunc_val(&sn, 100)),
        ));
    }
    Res::Rows(ctx.rowify(out))
}

fn r_youcom(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("youcom.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let results_v = jget(&d, "results");
    let web = match results_v {
        Some(Value::Object(_)) => jget(results_v.unwrap(), "web"),
        _ => None,
    };
    let web = match web {
        Some(Value::Array(a)) => a,
        _ => {
            let pairs = walk_generic(ctx, &d);
            return Res::Rows(ctx.rowify(pairs));
        }
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for it in web {
        let contents = truthy_or(jget(it, "contents"), &Value::Null);
        let hl = jget(contents, "highlights");
        let mut snip = String::new();
        if let Some(Value::Array(ha)) = hl {
            if !ha.is_empty() {
                snip = trunc_str(&py_str(&ha[0]), 120);
            }
        }
        if snip.is_empty() {
            snip = trunc_val(jget(it, "description").unwrap_or(&Value::Null), 120);
        }
        if let Some(pa) = jget(it, "page_age") {
            if py_truthy(pa) {
                let s = py_str(pa);
                let head: String = s.chars().take(10).collect();
                snip = format!("[{}] {}", head, snip);
            }
        }
        rows.push((
            jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
            jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
            s_val(&snip),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_anysearch(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("anysearch.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(code) = jget(&d, "code") {
        let ok = code.is_null() || code.as_i64() == Some(0);
        if !ok {
            let mv = jget(&d, "message");
            let m: String = match mv {
                Some(x) if py_truthy(x) => py_str(x),
                _ => "code != 0".to_string(),
            };
            return Res::Err(chars_take(&m, 200));
        }
    }
    let data = jget(&d, "data");
    let items = match data {
        Some(Value::Object(_)) => jget(data.unwrap(), "results"),
        _ => None,
    };
    let items = match items {
        Some(Value::Array(a)) => a,
        _ => {
            let pairs = walk_generic(ctx, &d);
            return Res::Rows(ctx.rowify(pairs));
        }
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for it in items {
        let mut body = py_str(jget(it, "content").unwrap_or(&s_val("")));
        if !body.is_empty() {
            let parts: Vec<String> = HASH_RE
                .split(&body)
                .map(|x| x.trim().to_string())
                .filter(|x| x.chars().count() > 20)
                .collect();
            body = if !parts.is_empty() {
                parts[0].clone()
            } else {
                body.trim().to_string()
            };
        }
        let snip_src = if body.is_empty() {
            py_str(jget(it, "snippet").unwrap_or(&s_val("")))
        } else {
            body
        };
        rows.push((
            jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
            jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
            s_val(&trunc_str(&snip_src, 120)),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn jfirst<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a Value> {
    for k in keys {
        if let Some(x) = jget(v, k) {
            if py_truthy(x) {
                return Some(x);
            }
        }
    }
    None
}

fn monid_meta(it: &Value) -> Vec<String> {
    let mut meta: Vec<String> = Vec::new();
    if let Some(au) = jget(it, "author") {
        if au.is_object() {
            if let Some(h) = jfirst(au, &["handle", "displayName", "name"]) {
                let s = py_str(h);
                let s = s.trim();
                if !s.is_empty() {
                    meta.push(format!("@{}", s));
                }
            }
        } else if let Some(s) = au.as_str() {
            let t = s.trim().trim_start_matches('@');
            if !t.is_empty() {
                meta.push(format!("@{}", t));
            }
        }
    }
    if let Some(v) = jget(it, "subreddit").filter(|x| py_truthy(x)) {
        meta.push(format!("r/{}", py_str(v)));
    }
    for k in ["company", "headline", "location"] {
        if let Some(v) = jget(it, k).filter(|x| py_truthy(x)) {
            meta.push(py_str(v));
        }
    }
    for (k, label) in [
        ("likes", "赞"),
        ("comments", "评"),
        ("replies", "回"),
        ("shares", "转"),
        ("views", "看"),
    ] {
        if let Some(v) = jget(it, k).filter(|x| !x.is_null()) {
            meta.push(format!("{} {}", label, py_str(v)));
        }
    }
    meta
}

fn r_monid(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("monid.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let tool = ctx.load_text("monid.tool").unwrap_or_default().trim().to_string();
    let st = jget(&d, "status").map(py_str).unwrap_or_default().to_uppercase();
    if let Some(code) = jget(&d, "code") {
        if py_truthy(code) && st.is_empty() {
            let m = jget(&d, "message")
                .filter(|x| py_truthy(x))
                .cloned()
                .unwrap_or_else(|| code.clone());
            return Res::Err(chars_take(&py_str(&m), 160));
        }
    }
    if matches!(st.as_str(), "FAILED" | "BLOCKED" | "STOPPED" | "TIMED_OUT") {
        let m = jget(&d, "reason")
            .filter(|x| py_truthy(x))
            .or_else(|| jget(&d, "message").filter(|x| py_truthy(x)))
            .cloned()
            .unwrap_or_else(|| s_val(&st));
        return Res::Err(chars_take(&py_str(&m), 160));
    }
    if !st.is_empty() && st != "COMPLETED" {
        return Res::Err(chars_take(&format!("monid run 未完成（{}）", st), 160));
    }
    if st.is_empty() {
        if let Some(rid) = jget(&d, "runId").filter(|x| py_truthy(x)) {
            return Res::Err(chars_take(
                &format!("monid 异步 run 未完成（{}）", py_str(rid)),
                160,
            ));
        }
    }
    if let Some(pr) = jget(&d, "providerResponse").filter(|x| x.is_object()) {
        if let Some(h) = jget(pr, "httpStatus").and_then(|x| x.as_i64()) {
            if h >= 400 {
                let msg = jget(pr, "error")
                    .map(|e| {
                        if e.is_object() {
                            jget(e, "message").map(py_str).unwrap_or_default()
                        } else {
                            py_str(e)
                        }
                    })
                    .unwrap_or_default();
                let s = format!("provider HTTP {}: {}", h, msg).trim().to_string();
                return Res::Err(chars_take(&s, 160));
            }
        }
    }
    let is_tr = tool.ends_with("_transcript");
    let out = jget(&d, "output");
    let mut items: Option<&Vec<Value>> = None;
    if let Some(o) = out {
        if o.is_object() {
            for k in ["results", "posts", "videos", "people", "comments", "followers", "items"] {
                if let Some(Value::Array(a)) = jget(o, k) {
                    items = Some(a);
                    break;
                }
            }
        }
    }
    let items = match items {
        Some(a) => a,
        None => {
            if let Some(o) = out.filter(|x| x.is_object()) {
                if o.as_object().map(|m| !m.is_empty()).unwrap_or(false) {
                    let mut text = jfirst(o, &["text", "snippet", "content", "description", "bio"])
                        .map(py_str)
                        .unwrap_or_default();
                    text = text.split_whitespace().collect::<Vec<_>>().join(" ");
                    if is_tr && text.is_empty() {
                        if let Some(Value::Array(segs)) = jget(o, "segments") {
                            let joined: Vec<String> = segs
                                .iter()
                                .filter(|s| s.is_object())
                                .map(|s| {
                                    jfirst(s, &["text", "snippet"])
                                        .map(py_str)
                                        .unwrap_or_default()
                                })
                                .collect();
                            text = joined.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
                        }
                    }
                    let vid = jfirst(o, &["videoId", "id"]).map(py_str).unwrap_or_default();
                    let mut title = jfirst(o, &["title", "displayName", "name", "handle"])
                        .map(py_str)
                        .unwrap_or_default()
                        .trim()
                        .to_string();
                    if is_tr {
                        if title.is_empty() {
                            title = if !vid.is_empty() {
                                format!("transcript · {}", vid)
                            } else {
                                "transcript".to_string()
                            };
                        }
                    } else if title.is_empty() {
                        title = if !vid.is_empty() {
                            vid.clone()
                        } else {
                            jfirst(o, &["url"]).map(py_str).unwrap_or_default()
                        };
                    }
                    if title.is_empty() && !text.is_empty() {
                        title = trunc_str(&text, 80);
                        text.clear();
                    }
                    let mut url = jfirst(o, &["url", "link", "linkedinUrl", "profileUrl", "permalink"])
                        .map(py_str)
                        .unwrap_or_default();
                    if url.is_empty() && is_tr && !vid.is_empty() {
                        if tool.starts_with("youtube") {
                            url = format!("https://www.youtube.com/watch?v={}", vid);
                        } else if tool.starts_with("tiktok") {
                            url = format!("https://www.tiktok.com/video/{}", vid);
                        }
                    }
                    if url.is_empty() {
                        let h = jfirst(o, &["handle", "username"])
                            .map(py_str)
                            .unwrap_or_default()
                            .trim()
                            .trim_start_matches('@')
                            .to_string();
                        if tool.starts_with("x_") && !h.is_empty() {
                            url = format!("https://x.com/{}", h);
                        } else if tool.starts_with("ig_") && !h.is_empty() {
                            url = format!("https://www.instagram.com/{}/", h);
                        } else if tool.starts_with("tiktok_") && !h.is_empty() {
                            url = format!("https://www.tiktok.com/@{}", h);
                        } else if tool.starts_with("youtube_") && !h.is_empty() {
                            url = format!("https://www.youtube.com/@{}", h);
                        } else if tool.starts_with("reddit_") && !h.is_empty() {
                            url = format!("https://www.reddit.com/user/{}", h);
                        }
                    }
                    let pubd: String = jfirst(o, &["postedAt", "published_date", "publishedDate", "date"])
                        .map(py_str)
                        .unwrap_or_default()
                        .chars()
                        .take(10)
                        .collect();
                    let mut snip = text.trim().to_string();
                    let meta = monid_meta(o);
                    if !meta.is_empty() {
                        if !snip.is_empty() {
                            snip.push_str(" · ");
                        }
                        snip.push_str(&meta.join(" "));
                    }
                    if !pubd.is_empty() {
                        snip = format!("[{}] {}", pubd, snip).trim().to_string();
                    }
                    let lim = if is_tr { 1200 } else { 600 };
                    let rows = vec![(
                        s_val(&title),
                        s_val(&url),
                        s_val(&trunc_str(&snip, lim)),
                    )];
                    return Res::Rows(ctx.rowify_len(rows, lim));
                }
            }
            let pairs = walk_generic(ctx, &d);
            return Res::Rows(ctx.rowify(pairs));
        }
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    let parent = out.unwrap_or(&Value::Null);
    for it in items {
        if !it.is_object() {
            continue;
        }
        let mut text = jfirst(it, &["text", "snippet", "content", "description", "bio"])
            .map(py_str)
            .unwrap_or_default();
        text = text.split_whitespace().collect::<Vec<_>>().join(" ");
        let mut title = jget(it, "title").map(py_str).unwrap_or_default().trim().to_string();
        let name = jfirst(it, &["name", "displayName"])
            .map(py_str)
            .unwrap_or_default()
            .trim()
            .to_string();
        if !name.is_empty() && !title.is_empty() && name != title {
            title = format!("{} · {}", name, title);
        } else if title.is_empty() {
            title = name;
        }
        if title.is_empty() && !text.is_empty() {
            title = trunc_str(&text, 80);
        }
        let mut url = jfirst(it, &["url", "link", "linkedinUrl", "profileUrl", "permalink"])
            .map(py_str)
            .unwrap_or_default();
        if url.is_empty() {
            let cid = jfirst(it, &["id", "shortcode"])
                .map(py_str)
                .unwrap_or_default();
            let pvid = jfirst(parent, &["videoId", "postId"])
                .map(py_str)
                .unwrap_or_default();
            let purl = jget(parent, "url")
                .filter(|x| py_truthy(x))
                .map(py_str)
                .unwrap_or_default();
            let h = jfirst(it, &["handle", "username"])
                .or_else(|| jget(parent, "handle").filter(|x| py_truthy(x)))
                .map(py_str)
                .unwrap_or_default()
                .trim()
                .trim_start_matches('@')
                .to_string();
            let hash = if cid.is_empty() {
                String::new()
            } else {
                format!("?comment={}", cid)
            };
            if tool.starts_with("youtube") && !pvid.is_empty() {
                let lc = if cid.is_empty() {
                    String::new()
                } else {
                    format!("&lc={}", cid)
                };
                url = format!("https://www.youtube.com/watch?v={}{}", pvid, lc);
            } else if tool.starts_with("tiktok") && !pvid.is_empty() {
                url = format!("https://www.tiktok.com/video/{}{}", pvid, hash);
            } else if tool.starts_with("reddit_") && !pvid.is_empty() && !cid.is_empty() {
                url = format!("https://www.reddit.com/comments/{}/comment/{}/", pvid, cid);
            } else if tool.starts_with("reddit_") && !pvid.is_empty() {
                url = format!("https://www.reddit.com/comments/{}/", pvid);
            } else if tool.starts_with("ig_") {
                if tool.contains("comments") {
                    if !pvid.is_empty() {
                        url = format!("https://www.instagram.com/p/{}/{}", pvid, hash);
                    } else if !cid.is_empty() {
                        url = format!("https://www.instagram.com/p/{}/", cid);
                    }
                } else if !h.is_empty() {
                    url = format!("https://www.instagram.com/{}/", h);
                }
            } else if tool.starts_with("x_") && !h.is_empty() {
                url = format!(
                    "https://x.com/{}{}",
                    h,
                    if cid.is_empty() {
                        String::new()
                    } else {
                        format!("/status/{}", cid)
                    }
                );
            } else if !purl.is_empty() {
                url = format!("{}{}", purl, hash);
            } else if tool.starts_with("reddit_") && !h.is_empty() {
                url = format!("https://www.reddit.com/user/{}", h);
            }
        }
        let pubd: String = jfirst(it, &["postedAt", "published_date", "publishedDate", "date"])
            .map(py_str)
            .unwrap_or_default()
            .chars()
            .take(10)
            .collect();
        let mut snip = text.trim().to_string();
        let meta = monid_meta(it);
        if !meta.is_empty() {
            if !snip.is_empty() {
                snip.push_str(" · ");
            }
            snip.push_str(&meta.join(" "));
        }
        if !pubd.is_empty() {
            snip = format!("[{}] {}", pubd, snip).trim().to_string();
        }
        let lim = if is_tr { 1200 } else { 220 };
        rows.push((s_val(&title), s_val(&url), s_val(&trunc_str(&snip, lim))));
    }
    Res::Rows(ctx.rowify_len(rows, if is_tr { 1200 } else { 220 }))
}

fn r_keenable(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("keenable.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(err) = jget(&d, "error") {
        if py_truthy(err) {
            let msg = match err {
                Value::Object(_) => jget(err, "code").map(py_str).unwrap_or_default(),
                _ => py_str(err),
            };
            let msg = if msg.is_empty() { "keenable error".to_string() } else { msg };
            return Res::Err(chars_take(&msg, 160));
        }
    }
    let items = match jget(&d, "results") {
        Some(Value::Array(a)) => a.clone(),
        _ => {
            let pairs = walk_generic(ctx, &d);
            return Res::Rows(ctx.rowify(pairs));
        }
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for it in &items {
        if !matches!(it, Value::Object(_)) {
            continue;
        }
        let snip_raw = jget(it, "snippet").map(py_str).unwrap_or_default();
        let mut snip = snip_raw.split_whitespace().collect::<Vec<_>>().join(" ");
        snip = snip.replace("|", " ");
        snip = snip
            .split_whitespace()
            .map(|w| if w.chars().all(|c| c == '-') && w.len() > 1 { "" } else { w })
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
            .join(" ");
        if let Some(pa) = jget(it, "published_at") {
            if py_truthy(pa) {
                let head: String = py_str(pa).chars().take(10).collect();
                snip = format!("[{}] {}", head, snip);
            }
        }
        rows.push((
            jget(it, "title").cloned().unwrap_or_else(|| s_val("")),
            jget(it, "url").cloned().unwrap_or_else(|| s_val("")),
            s_val(&trunc_str(&snip, 140)),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn zhihu_rows(ctx: &mut Mctx, fname: &str) -> Res {
    let d = match ctx.load_json(fname) {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(code) = jget(&d, "Code") {
        let ok = code.is_null() || code.as_i64() == Some(0);
        if !ok {
            let m = jget(&d, "Message")
                .filter(|x| py_truthy(x))
                .cloned()
                .unwrap_or_else(|| s_val("zhihu error"));
            let msg = format!("{}: {}", py_str(code), py_str(&m));
            return Res::Err(chars_take(&msg, 160));
        }
    }
    let data = truthy_or(jget(&d, "Data"), &Value::Null);
    let items = jget(data, "Items");
    let items = match items {
        Some(Value::Array(a)) => a,
        _ => {
            let pairs = walk_generic(ctx, &d);
            return Res::Rows(ctx.rowify(pairs));
        }
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for it in items {
        let votes = jget(it, "VoteUpCount").cloned().unwrap_or_else(|| json!(0));
        let cmts = jget(it, "CommentCount").cloned().unwrap_or_else(|| json!(0));
        let mut meta = format!("[赞{}·评{}] ", py_str(&votes), py_str(&cmts));
        let ts_v = jget(it, "EditTime")
            .filter(|x| py_truthy(x))
            .or_else(|| jget(it, "CreateTime"));
        if let Some(ts) = ts_v {
            if let Some(f) = ts.as_f64() {
                if f > 0.0 {
                    let dt = Local.timestamp_opt(f as i64, 0).single();
                    if let Some(dt) = dt {
                        meta.push_str(&dt.format("%Y-%m-%d").to_string());
                        meta.push(' ');
                    }
                }
            }
        }
        let ct = jget(it, "ContentText").cloned().unwrap_or_else(|| s_val(""));
        rows.push((
            jget(it, "Title").cloned().unwrap_or_else(|| s_val("")),
            jget(it, "Url").cloned().unwrap_or_else(|| s_val("")),
            s_val(&format!("{}{}", meta, trunc_val(&ct, 100))),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_zhihuhot(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("zhihuhot.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(code) = jget(&d, "Code") {
        let ok = code.is_null() || code.as_i64() == Some(0);
        if !ok {
            let m = jget(&d, "Message")
                .filter(|x| py_truthy(x))
                .cloned()
                .unwrap_or_else(|| s_val("hot_list error"));
            let msg = format!("{}: {}", py_str(code), py_str(&m));
            return Res::Err(chars_take(&msg, 160));
        }
    }
    let data = truthy_or(jget(&d, "Data"), &Value::Null);
    let mut out: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(items)) = jget(data, "Items") {
        for it in items {
            let s = jget(it, "Summary").cloned().unwrap_or_else(|| s_val(""));
            out.push((
                jget(it, "Title").cloned().unwrap_or_else(|| s_val("")),
                jget(it, "Url").cloned().unwrap_or_else(|| s_val("")),
                s_val(&trunc_val(&s, 100)),
            ));
        }
    }
    Res::Rows(ctx.rowify(out))
}

fn r_zhida(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("zhida.json") {
        Some(d) => d,
        None => return Res::None,
    };
    if let Some(err) = jget(&d, "error") {
        if err.is_object() {
            let m: String = match jget(err, "message").filter(|x| py_truthy(x)) {
                Some(Value::String(s)) => s.clone(),
                Some(other) => py_str(other),
                None => match jget(err, "code").filter(|x| py_truthy(x)) {
                    Some(Value::String(s)) => s.clone(),
                    Some(other) => py_str(other),
                    None => "zhida error".into(),
                },
            };
            return Res::Err(chars_take(&m, 160));
        }
    }
    let choices = truthy_or(jget(&d, "choices"), &Value::Null);
    let ch = match choices {
        Value::Array(a) if !a.is_empty() => a[0].clone(),
        _ => Value::Object(Map::new()),
    };
    let message = truthy_or(jget(&ch, "message"), &Value::Null);
    let txt = match jget(message, "content") {
        Some(Value::String(s)) => s.trim().to_string(),
        _ => String::new(),
    };
    if txt.is_empty() {
        Res::None
    } else {
        Res::Str(txt)
    }
}

fn r_brave(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("brave.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let errv = jget(&d, "error");
    let typ = jget(&d, "type").map(py_str).unwrap_or_default();
    if errv.map(py_truthy).unwrap_or(false) || typ == "ErrorResponse" {
        let msg_v = jget(&d, "message")
            .filter(|x| py_truthy(x))
            .or_else(|| {
                if let Some(Value::Object(_)) = errv {
                    jget(errv.unwrap(), "detail").filter(|x| py_truthy(x))
                } else {
                    None
                }
            })
            .cloned()
            .unwrap_or_else(|| s_val("brave error"));
        return Res::Err(chars_take(&py_str(&msg_v), 160));
    }
    let web = truthy_or(jget(&d, "web"), &Value::Null);
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    if let Some(Value::Array(items)) = jget(web, "results") {
        for it in items {
            if !it.is_object() {
                continue;
            }
            let t = first_str_or(it, &["title"], ctx.default_val()).clone();
            let u = first_str_or(it, &["url"], ctx.default_val()).clone();
            let x = first_str_or(it, &["description", "snippet"], ctx.default_val()).clone();
            rows.push((t, u, x));
        }
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_fcs(ctx: &mut Mctx) -> Res {
    let raw = ctx.load_text("fcs.json");
    let status = ctx
        .load_text("fcs.http")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let curl_failure = |ctx: &Mctx| -> String {
        let rc = ctx
            .load_text("fcs.rc")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "unknown".into());
        let errt = ctx
            .load_text("fcs.err")
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "no curl diagnostic".into());
        let st = status.clone().unwrap_or_else(|| "unknown".into());
        format!(
            "Firecrawl v2 request produced HTTP {}, curl exit {}: {}",
            st, rc, trunc_str(&errt, 120)
        )
    };
    let raw = match raw {
        Some(r) => r,
        None => {
            if status.as_deref() == Some("200") {
                return Res::Err("Firecrawl v2 returned HTTP 200 with an empty response body".into());
            }
            return Res::Err(curl_failure(ctx));
        }
    };
    let d: Value = match serde_json::from_str(&raw) {
        Ok(v) => v,
        Err(_) => {
            if status.as_deref() == Some("200") {
                return Res::Err(format!(
                    "Firecrawl v2 returned HTTP 200 with non-JSON body: {}",
                    trunc_str(&raw, 120)
                ));
            }
            return Res::Err(curl_failure(ctx));
        }
    };
    if !d.is_object() {
        return Res::Err("Firecrawl v2 returned a non-object JSON response".into());
    }
    if let Some(success) = jget(&d, "success") {
        if matches!(success, Value::Bool(false)) {
            let ev = jget(&d, "error")
                .filter(|x| py_truthy(x))
                .cloned()
                .unwrap_or_else(|| s_val("firecrawl search failed"));
            return Res::Err(chars_take(&py_str(&ev), 200));
        }
    }
    let payload = jget(&d, "data");
    let items: Vec<Value> = match payload {
        Some(Value::Object(o)) => match o.get("web") {
            Some(Value::Array(a)) => a.clone(),
            _ => vec![],
        },
        Some(Value::Array(a)) => a.clone(),
        _ => vec![],
    };
    let mut rows: Vec<(Value, Value, Value)> = Vec::new();
    for item in &items {
        if !item.is_object() {
            continue;
        }
        let xv = first_str_or(item, &["description", "markdown"], ctx.default_val()).clone();
        rows.push((
            jget(item, "title")
                .filter(|x| py_truthy(x))
                .cloned()
                .unwrap_or_else(|| s_val("")),
            jget(item, "url")
                .filter(|x| py_truthy(x))
                .cloned()
                .unwrap_or_else(|| s_val("")),
            s_val(&trunc_val(&xv, 100)),
        ));
    }
    Res::Rows(ctx.rowify(rows))
}

fn r_wiki(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("wiki.json") {
        Some(d) => d,
        None => return Res::None,
    };
    let typ = jget(&d, "type").map(py_str).unwrap_or_default();
    if typ == "none" {
        return Res::Rows(Vec::new());
    }
    let title_v = jget(&d, "title");
    if typ == "disambiguation" || title_v.is_none() || title_v.map(|t| t.is_null()).unwrap_or(false) {
        return Res::Err("维基百科没有这个条目（或只有消歧义页）".into());
    }
    let title = title_v.map(py_str).unwrap_or_default();
    let ex = jget(&d, "extract")
        .filter(|x| py_truthy(x))
        .map(py_str)
        .unwrap_or_default()
        .trim()
        .to_string();
    if title.is_empty() || ex.is_empty() {
        return Res::Err("维基百科条目没有正文".into());
    }
    let cu = truthy_or(jget(&d, "content_urls"), &Value::Null);
    let desk = truthy_or(jget(cu, "desktop"), &Value::Null);
    let page = jget(desk, "page").filter(|x| py_truthy(x)).map(py_str);
    let url = page.unwrap_or_else(|| {
        format!("https://zh.wikipedia.org/wiki/{}", title.replace(' ', "_"))
    });
    let rows = vec![(s_val(&title), s_val(&url), s_val(&trunc_str(&ex, 100)))];
    Res::Rows(ctx.rowify(rows))
}

fn r_fcres(ctx: &mut Mctx) -> Res {
    let d = match ctx.load_json("fcres.json") {
        Some(d) => d,
        None => return Res::None,
    };
    for k in ["results", "data", "papers"] {
        if let Some(Value::Array(rows)) = jget(&d, k) {
            let mut out: Vec<(Value, Value, Value)> = Vec::new();
            for x in rows {
                let mut u = jget(x, "url")
                    .filter(|v| py_truthy(v))
                    .or_else(|| jget(x, "pdf_url").filter(|v| py_truthy(v)))
                    .map(py_str)
                    .unwrap_or_default();
                let pid = jget(x, "primaryId")
                    .filter(|v| py_truthy(v))
                    .map(py_str)
                    .unwrap_or_default();
                let pid = pid.trim().to_string();
                if u.is_empty() && pid.starts_with("arxiv:") {
                    u = format!("https://arxiv.org/abs/{}", &pid[6..]);
                } else if u.is_empty() && pid.starts_with("DOI:") {
                    u = format!("https://doi.org/{}", &pid[4..]);
                }
                let ab = jget(x, "abstract").cloned().unwrap_or_else(|| s_val(""));
                out.push((
                    jget(x, "title").cloned().unwrap_or_else(|| s_val("")),
                    s_val(&u),
                    s_val(&trunc_val(&ab, 110)),
                ));
            }
            return Res::Rows(ctx.rowify(out));
        }
    }
    let pairs = walk_generic(ctx, &d);
    Res::Rows(ctx.rowify(pairs))
}

fn parse_channel(ctx: &mut Mctx, key: &str) -> Res {
    match key {
        "qianfan" => match ctx.load_text("qianfan.txt") {
            Some(t) => Res::Str(t),
            None => Res::None,
        },
        "gh" => r_gh(ctx),
        "fcdev" => r_fcdev(ctx),
        "se" => r_se(ctx),
        "hn" => r_hn(ctx),
        "jj" => r_jj(ctx),
        "zhihu" => zhihu_rows(ctx, "zhihu.json"),
        "zhihuall" => zhihu_rows(ctx, "zhihuall.json"),
        "zhihuhot" => r_zhihuhot(ctx),
        "zhida" => r_zhida(ctx),
        "brave" => r_brave(ctx),
        "segfault" => r_segfault(ctx),
        "oalex" => r_oalex(ctx),
        "crossref" => r_crossref(ctx),
        "tf" => r_tf(ctx),
        "serper" => r_serper(ctx),
        "tavily" => r_tavily(ctx),
        "parallel" => r_parallel(ctx),
        "youcom" => r_youcom(ctx),
        "anysearch" => r_anysearch(ctx),
        "keenable" => r_keenable(ctx),
        "monid" => r_monid(ctx),
        "fcs" => r_fcs(ctx),
        "wiki" => r_wiki(ctx),
        "xhs" => r_xhs(ctx),
        "bili" => r_bili(ctx),
        "weibo" | "douyin" | "kuaishou" | "wechat" | "wchannels" | "youtube" | "reddit"
        | "x" | "tiktok" | "linkedin" | "instagram" | "facebook" | "threads" | "weibohot"
        | "douyinhot" | "kuaishouhot" => r_socialfree(ctx, key),
        "langsearch" => r_langsearch(ctx),
        "exa" => r_exa(ctx),
        "fcres" => r_fcres(ctx),
        "bing" => r_bing(ctx),
        _ => Res::None,
    }
}

// SECTIONS 表：(key, 通道名, 说明, 仅 deep)
pub struct Section {
    pub key: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    pub deep_only: bool,
}

pub static SECTIONS: &[Section] = &[
    Section { key: "qianfan", name: "百度千帆（生成式综合答案）", note: "⚠️ AI 浓缩回答、非来源链接 —— 关键结论必须另找一手源验证", deep_only: false },
    Section { key: "gh", name: "GitHub 仓库搜索（★ 排序，免 Key）", note: "免 Key 10 次/分钟；只认英文关键词", deep_only: false },
    Section { key: "fcdev", name: "Firecrawl Developer Index（编程一手源 70M+）", note: "免 Key 不限量；有 key 走 key（1 credit/次，受 firecrawl 月度闸门）", deep_only: false },
    Section { key: "se", name: "StackExchange（报错排障）", note: "免 Key 不限量", deep_only: false },
    Section { key: "hn", name: "Hacker News（深技术讨论）", note: "免 Key 不限量", deep_only: false },
    Section { key: "jj", name: "掘金（中文技术长尾）", note: "免 Key 不限量", deep_only: false },
    Section { key: "zhihu", name: "知乎站内搜索（开放平台官方 API）", note: "需 ZHIHU_SEARCH_API_KEY；结果带赞同/评论数", deep_only: false },
    Section { key: "zhihuall", name: "知乎全网搜索（开放平台官方 API）", note: "需 ZHIHU_SEARCH_API_KEY；5000 次/日，中文全网带权威分级", deep_only: false },
    Section { key: "zhihuhot", name: "知乎热榜（全站热点，与查询词无关）", note: "需 ZHIHU_SEARCH_API_KEY；100 次/日，deep 档才跑", deep_only: true },
    Section { key: "zhida", name: "知乎直答（AI 摘要，非来源链接）", note: "需 ZHIHU_SEARCH_API_KEY；100 次/日，deep 档才跑", deep_only: true },
    Section { key: "brave", name: "Brave Search（自有索引，不经 Google/Bing）", note: "需 BRAVE_API_KEY；每月 $5 免费 credits≈1000 次，用完自动停", deep_only: false },
    Section { key: "segfault", name: "SegmentFault（中文技术长尾）", note: "免 Key 不限量", deep_only: false },
    Section { key: "oalex", name: "OpenAlex（学术 2.5 亿篇）", note: "免 Key 不限量", deep_only: false },
    Section { key: "crossref", name: "Crossref（DOI 权威元数据）", note: "免 Key 不限量", deep_only: false },
    Section { key: "tf", name: "TinyFish Search（官方 hosted MCP，$0/次）", note: "需 TINYFISH_API_KEY", deep_only: false },
    Section { key: "serper", name: "Serper Google（本地生活/电商最强）", note: "2,500 次一次性赠送，已 quota.py use", deep_only: false },
    Section { key: "tavily", name: "Tavily keyless（无账号，正文摘录）", note: "免费无 key；约 30 次/IP 后 429，不记账", deep_only: false },
    Section { key: "parallel", name: "Parallel MCP（无 key，excerpts + 日期）", note: "免费无 key；匿名限流，不记账", deep_only: false },
    Section { key: "youcom", name: "You.com 免 key MCP（100 次/天，0.4s）", note: "免 key 无账号；每天 100 次", deep_only: false },
    Section { key: "anysearch", name: "AnySearch（1000 次/天，20+ 垂直域）", note: "带 key 额度不按 IP；每天 1000 次", deep_only: false },
    Section { key: "keenable", name: "Keenable（语义索引，每月 10 万次免费）", note: "配 KEENABLE_API_KEY 走官方端点；无 key 走公共端点，不记账", deep_only: false },
    Section { key: "monid", name: "Monid 网关（免费 sft 社媒 29 端点，$0；付费 search1api 需 --paid）", note: "需 MONID_API_KEY；免费 sft 共享 200/天；--monid-tool 选 29 个端点之一，--monid-args JSON 覆盖请求字段；--paid 显式启用 $0.001/次 search1api，deep 档", deep_only: true },
    Section { key: "fcs", name: "Firecrawl v2 Search（全文搜索，质量高）", note: "消耗 firecrawl credits，已 quota.py use", deep_only: false },
    Section { key: "wiki", name: "Wikipedia（概念/人物/地名）", note: "完全免费无限量", deep_only: false },
    Section { key: "xhs", name: "国内版小红书（真实体验/种草/避坑）", note: "可选 xhs CLI；缺少时按未配置跳过；需登录态；冷却 2 分钟", deep_only: false },
    Section { key: "bili", name: "B 站视频（实测/教程/评测）", note: "可选 bilibili CLI；缺少时按未配置跳过；需登录态；冷却 90 秒", deep_only: false },
    Section { key: "weibo", name: "微博（公开搜索/热榜）", note: "自研免费层；搜索走匿名索引，热榜直连微博 hot_band；deep 档", deep_only: true },
    Section { key: "douyin", name: "抖音（热榜/公开页）", note: "自研免费层；搜索走匿名索引；deep 档", deep_only: true },
    Section { key: "kuaishou", name: "快手（热榜/公开页）", note: "自研免费层；搜索走匿名索引；deep 档", deep_only: true },
    Section { key: "wechat", name: "微信公众号（公开文章索引）", note: "自研免费层；匿名索引 site:mp.weixin.qq.com；deep 档", deep_only: true },
    Section { key: "wchannels", name: "微信视频号（公开页索引）", note: "自研免费层；匿名索引 site:weixin.qq.com/sph；deep 档", deep_only: true },
    Section { key: "youtube", name: "YouTube（网页搜索）", note: "自研免费层；直连 youtube.com 搜索结果页，失败回退匿名索引；deep 档", deep_only: true },
    Section { key: "reddit", name: "Reddit（pullpush 公开检索）", note: "自研免费层；直连 api.pullpush.io，失败回退匿名索引；deep 档", deep_only: true },
    Section { key: "x", name: "X / Twitter（公开索引）", note: "自研免费层；匿名索引 site:x.com；deep 档", deep_only: true },
    Section { key: "tiktok", name: "TikTok（公开索引）", note: "自研免费层；匿名索引 site:tiktok.com；deep 档", deep_only: true },
    Section { key: "linkedin", name: "LinkedIn（公开索引）", note: "自研免费层；匿名索引 site:linkedin.com；deep 档", deep_only: true },
    Section { key: "instagram", name: "Instagram（公开索引）", note: "自研免费层；匿名索引 site:instagram.com；deep 档", deep_only: true },
    Section { key: "facebook", name: "Facebook（公开索引）", note: "自研免费层；匿名索引 site:facebook.com；deep 档", deep_only: true },
    Section { key: "threads", name: "Threads（公开索引）", note: "自研免费层；匿名索引 site:threads.com；deep 档", deep_only: true },
    Section { key: "weibohot", name: "微博热搜（直连 hot_band，与查询词无关）", note: "自研免费层；deep 档才跑", deep_only: true },
    Section { key: "douyinhot", name: "抖音热榜（直连 iesdouyin，与查询词无关）", note: "自研免费层；deep 档才跑", deep_only: true },
    Section { key: "kuaishouhot", name: "快手热榜（直连 graphql visionHotRank，与查询词无关）", note: "自研免费层；deep 档才跑", deep_only: true },
    Section { key: "langsearch", name: "LangSearch count=20（时效/限域）", note: "每日 token 额度；本技能自设 50/日保守线，已 quota.py use", deep_only: true },
    Section { key: "exa", name: "Exa（语义/英文）", note: "已 quota.py use", deep_only: true },
    Section { key: "fcres", name: "Firecrawl Research Index（学术论文全文）", note: "需 key、不记账（官方论文端点免费）", deep_only: true },
];

fn skip_aliases(key: &str) -> Vec<&'static str> {
    match key {
        "langsearch" => vec!["langsearch"],
        "exa" => vec!["exa"],
        "fcres" => vec!["fcres"],
        "tf" => vec!["tinyfish"],
        "serper" => vec!["serper"],
        "fcs" => vec!["firecrawl", "firecrawl_search"],
        "wiki" => vec!["wiki"],
        "tavily" => vec!["tavily"],
        "parallel" => vec!["parallel"],
        _ => vec![],
    }
}

fn read_skip_at(tmp: &Path, key: &str) -> Option<String> {
    let mut cands = vec![key.to_string()];
    for a in skip_aliases(key) {
        cands.push(a.to_string());
    }
    for c in cands {
        let p = tmp.join(format!("skip.{}", c));
        if p.exists() {
            return Some(fs::read_to_string(&p).unwrap_or_default().trim().to_string());
        }
    }
    None
}

// ---------- 时间 / 健康状态 ----------

pub fn now_iso_utc() -> String {
    Utc::now().format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

fn parse_iso_utc(s: &str) -> Option<DateTime<Utc>> {
    if let Ok(dt) = DateTime::parse_from_rfc3339(s) {
        return Some(dt.with_timezone(&Utc));
    }
    // Python fromisoformat 也吃无时区的串（按本地时区？实际 naive 与 aware 比较会抛错 → 调用方里当异常跳过）
    None
}

fn dt_iso_utc(dt: DateTime<Utc>) -> String {
    dt.format("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

fn lp_exclusive(p: &Path) -> bool {
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(p)
        .is_ok()
}

extern "C" {
    fn flock(fd: i32, operation: i32) -> i32;
}
const LOCK_EX: i32 = 2;
const LOCK_UN: i32 = 8;

struct FileLock {
    f: fs::File,
}

impl FileLock {
    fn acquire(path: &Path) -> Option<FileLock> {
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(path)
            .ok()?;
        use std::os::unix::io::AsRawFd;
        unsafe {
            flock(f.as_raw_fd(), LOCK_EX);
        }
        Some(FileLock { f })
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        use std::os::unix::io::AsRawFd;
        unsafe {
            flock(self.f.as_raw_fd(), LOCK_UN);
        }
    }
}

fn atomic_write(path: &Path, text: &str) {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("f");
    let tmp = path.with_file_name(format!("{}.tmp.{}", name, std::process::id()));
    if fs::write(&tmp, text).is_ok() {
        let _ = fs::rename(&tmp, path);
    }
}

struct Health {
    store: Value,
    touched: Vec<String>,
    round_outcomes: HashMap<String, (String, Option<String>)>,
    round: Vec<(String, String)>,
    fp: String,
    now_iso: String,
    needs: &'static [(&'static str, &'static str)],
    needs_title: &'static [(&'static str, &'static str)],
}

const BACKOFF: [i64; 3] = [600, 1800, 7200];
const NEEDS_TTL: i64 = 6 * 3600;

static NEEDS_LIST: &[(&str, &str)] = &[
    ("login", "站点要登录：浏览器里登录过一次，或换公开来源"),
    ("antibot", "撞了风控验证码：等几小时或换检索词"),
    ("auth", "key 失效或被拒：换 key 后自动恢复"),
    ("ratelimit", "平台限流：冷却窗口内不再打"),
    ("notfound", "端点 404：脚本里的地址要更新"),
    ("setup", "本机依赖不可用：先修依赖"),
];

static NEEDS_TITLE_LIST: &[(&str, &str)] = &[
    ("login", "要登录"),
    ("antibot", "要过验证码"),
    ("auth", "凭据失效"),
    ("ratelimit", "限流中"),
    ("notfound", "端点失效"),
    ("setup", "依赖缺失"),
];

fn needs_get(code: &str) -> Option<&'static str> {
    NEEDS_LIST
        .iter()
        .find(|(k, _)| *k == code)
        .map(|(_, v)| *v)
}

fn needs_title(code: &str) -> Option<&'static str> {
    NEEDS_TITLE_LIST
        .iter()
        .find(|(k, _)| *k == code)
        .map(|(_, v)| *v)
}

fn code_ttl(code: &str) -> Option<i64> {
    if code == "ratelimit" {
        Some(120)
    } else {
        None
    }
}

impl Health {
    fn new(now_iso: String, fp: String) -> Self {
        Health {
            store: Value::Object(Map::new()),
            touched: Vec::new(),
            round_outcomes: HashMap::new(),
            round: Vec::new(),
            fp,
            now_iso,
            needs: NEEDS_LIST,
            needs_title: NEEDS_TITLE_LIST,
        }
    }

    fn obj_mut(v: &mut Value) -> Option<&mut Map<String, Value>> {
        v.as_object_mut()
    }

    fn apply_mark(
        store: &mut Value,
        key: &str,
        status: &str,
        code: Option<&str>,
        stamp_iso: &str,
        now_dt: DateTime<Utc>,
        fp: &str,
    ) {
        if store.as_object().is_none() {
            return;
        }
        if status == "not-configured" {
            if let Some(o) = store.as_object_mut() {
                if let Some(v) = o.get_mut(key) {
                    if v.is_object() {
                        if let Some(vo) = v.as_object_mut() {
                            vo.insert("streak_fail".into(), json!(0));
                            for f in ["suspend_until", "suspend_secs", "code"] {
                                vo.remove(f);
                            }
                            if !fp.is_empty() {
                                vo.insert("fp".into(), s_val(fp));
                            }
                        }
                    }
                }
            }
            return;
        }
        let o = store.as_object_mut().unwrap();
        if !o.contains_key(key) {
            o.insert(key.to_string(), json!({"streak_fail": 0}));
        }
        let v = o.get_mut(key).unwrap();
        let vo = match v.as_object_mut() {
            Some(x) => x,
            None => return,
        };
        if !fp.is_empty() {
            vo.insert("fp".into(), s_val(fp));
        }
        match status {
            "ok" => {
                vo.insert("streak_fail".into(), json!(0));
                vo.insert("last_ok".into(), s_val(stamp_iso));
                for f in ["suspend_until", "suspend_secs", "code"] {
                    vo.remove(f);
                }
            }
            "fail" => {
                vo.insert("last_fail".into(), s_val(stamp_iso));
                let code = code.filter(|c| !c.is_empty()).unwrap_or("upstream");
                vo.insert("code".into(), s_val(code));
                let secs: i64;
                if needs_get(code).is_some() {
                    secs = code_ttl(code).unwrap_or(NEEDS_TTL);
                } else {
                    let cur = vo
                        .get("streak_fail")
                        .and_then(|x| x.as_i64())
                        .unwrap_or(0);
                    let n = cur + 1;
                    vo.insert("streak_fail".into(), json!(n));
                    secs = if n >= 3 {
                        let idx = ((n - 3) as usize).min(BACKOFF.len() - 1);
                        BACKOFF[idx]
                    } else {
                        0
                    };
                }
                if secs > 0 {
                    let until = now_dt + chrono::Duration::seconds(secs);
                    vo.insert("suspend_until".into(), s_val(&dt_iso_utc(until)));
                    vo.insert("suspend_secs".into(), json!(secs));
                }
            }
            _ => {}
        }
    }

    fn mark(&mut self, key: &str, status: &str, code: Option<&str>) {
        if !self.touched.iter().any(|k| k == key) {
            self.touched.push(key.to_string());
        }
        let round_status = if status == "not-configured" {
            "skip"
        } else {
            status
        };
        self.round.push((key.to_string(), round_status.to_string()));
        self.round_outcomes.insert(
            key.to_string(),
            (status.to_string(), code.map(|c| c.to_string())),
        );
        Health::apply_mark(
            &mut self.store,
            key,
            status,
            code,
            &self.now_iso,
            Utc::now(),
            &self.fp,
        );
    }

    fn save(&mut self, health_path: &Path, now_iso: &str) {
        let lock_path = health_path.with_file_name(format!(
            "{}.lock",
            health_path.file_name().and_then(|n| n.to_str()).unwrap_or("channels.json")
        ));
        let _lock = match FileLock::acquire(&lock_path) {
            Some(l) => l,
            None => return,
        };
        let mut disk: Value = fs::read_to_string(health_path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .filter(|v| v.is_object())
            .unwrap_or_else(|| Value::Object(Map::new()));
        if let Some(o) = disk.as_object_mut() {
            for (_k, v) in o.iter_mut() {
                if let Some(vo) = v.as_object_mut() {
                    let vfp = vo.get("fp").map(|x| py_str(x)).unwrap_or_default();
                    if !vfp.is_empty() && !self.fp.is_empty() && vfp != self.fp {
                        for f in ["suspend_until", "suspend_secs", "code", "streak_fail"] {
                            vo.remove(f);
                        }
                    }
                }
            }
        }
        let now_dt = Utc::now();
        let touched = self.touched.clone();
        for k in &touched {
            if let Some((st, cd)) = self.round_outcomes.get(k).cloned() {
                Health::apply_mark(
                    &mut disk,
                    k,
                    &st,
                    cd.as_deref(),
                    now_iso,
                    now_dt,
                    &self.fp,
                );
                let newv = disk.get(k).cloned();
                match newv {
                    Some(v) => {
                        if let Some(ho) = self.store.as_object_mut() {
                            ho.insert(k.clone(), v);
                        }
                    }
                    None => {
                        if let Some(ho) = self.store.as_object_mut() {
                            ho.remove(k);
                        }
                    }
                }
            } else if let Some(hv) = self.store.get(k).cloned() {
                if let Some(do_) = disk.as_object_mut() {
                    do_.insert(k.clone(), hv);
                }
            }
        }
        let text = py_dumps_pretty(&disk);
        atomic_write(health_path, &text);
    }
}

// ---------- Python json.dumps 等价编码 ----------

fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn py_num(n: &serde_json::Number) -> String {
    if let Some(i) = n.as_i64() {
        i.to_string()
    } else if let Some(u) = n.as_u64() {
        u.to_string()
    } else if let Some(f) = n.as_f64() {
        let s = format!("{}", f);
        if !s.contains('.') && !s.contains('e') && !s.contains('E') {
            format!("{}.0", s)
        } else {
            s
        }
    } else {
        n.to_string()
    }
}

fn py_json_encode(v: &Value, indent: Option<usize>, level: usize, out: &mut String) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => out.push_str(&py_num(n)),
        Value::String(s) => out.push_str(&json_escape(s)),
        Value::Array(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            match indent {
                None => {
                    out.push('[');
                    for (i, item) in a.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        py_json_encode(item, None, 0, out);
                    }
                    out.push(']');
                }
                Some(ind) => {
                    out.push_str("[\n");
                    let pad = " ".repeat(ind * (level + 1));
                    for (i, item) in a.iter().enumerate() {
                        if i > 0 {
                            out.push_str(",\n");
                        }
                        out.push_str(&pad);
                        py_json_encode(item, indent, level + 1, out);
                    }
                    out.push('\n');
                    out.push_str(&" ".repeat(ind * level));
                    out.push(']');
                }
            }
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            match indent {
                None => {
                    out.push('{');
                    for (i, (k, val)) in o.iter().enumerate() {
                        if i > 0 {
                            out.push_str(", ");
                        }
                        out.push_str(&json_escape(k));
                        out.push_str(": ");
                        py_json_encode(val, None, 0, out);
                    }
                    out.push('}');
                }
                Some(ind) => {
                    out.push_str("{\n");
                    let pad = " ".repeat(ind * (level + 1));
                    for (i, (k, val)) in o.iter().enumerate() {
                        if i > 0 {
                            out.push_str(",\n");
                        }
                        out.push_str(&pad);
                        out.push_str(&json_escape(k));
                        out.push_str(": ");
                        py_json_encode(val, indent, level + 1, out);
                    }
                    out.push('\n');
                    out.push_str(&" ".repeat(ind * level));
                    out.push('}');
                }
            }
        }
    }
}

fn py_dumps_compact(v: &Value) -> String {
    let mut out = String::new();
    py_json_encode(v, None, 0, &mut out);
    out
}

fn py_dumps_pretty(v: &Value) -> String {
    let mut out = String::new();
    py_json_encode(v, Some(2), 0, &mut out);
    out
}

// ---------- 主流程 ----------

fn expanduser(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") {
        let home = std::env::var("HOME").unwrap_or_else(|_| "~".into());
        return PathBuf::from(home).join(rest);
    }
    if p == "~" {
        return PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "~".into()));
    }
    PathBuf::from(p)
}

fn native_lang(key: &str, enq: &str, zhq: &str, q: &str) -> String {
    const NATIVE_EN: &[&str] = &[
        "se", "hn", "gh", "oalex", "crossref", "fcdev", "fcres", "youtube", "reddit", "x",
        "tiktok", "linkedin", "instagram", "facebook", "threads",
    ];
    const NATIVE_ZH: &[&str] = &[
        "qianfan", "jj", "segfault", "zhihu", "zhihuall", "zhihuhot", "zhida", "xhs", "bili",
        "wiki", "weibo", "douyin", "kuaishou", "wechat", "wchannels", "weibohot", "douyinhot",
        "kuaishouhot",
    ];
    if NATIVE_EN.contains(&key) {
        if cjk(enq) { "中" } else { "英" }.to_string()
    } else if NATIVE_ZH.contains(&key) {
        if cjk(zhq) { "中" } else { "英" }.to_string()
    } else if cjk(q) {
        "中".to_string()
    } else {
        "英".to_string()
    }
}

fn ch_w(key: &str) -> f64 {
    match key {
        "serper" | "tavily" | "fcs" | "fcdev" | "tf" | "exa" | "qianfan" | "fcres"
        | "anysearch" | "keenable" | "brave" | "monid" => 1.0,
        "langsearch" | "parallel" | "youcom" | "zhihuall" => 0.9,
        "oalex" | "crossref" | "se" | "zhihu" => 0.8,
        "hn" => 0.7,
        "jj" | "wiki" | "segfault" => 0.6,
        "zhihuhot" => 0.4,
        _ => 0.7,
    }
}

struct MergeRow {
    key: String,
    _name: String,
    title: String,
    url: String,
    snippet: String,
    rank: usize,
    lang: String,
}

struct Agg {
    title: String,
    url: String,
    snippet: String,
    hits: Vec<(String, usize, String)>,
    langs: HashSet<String>,
    sources: usize,
    score: f64,
}

struct Inst {
    key: &'static str,
    name: String,
    note: &'static str,
    deep_only: bool,
    tmp: PathBuf,
    lang: String,
    cur_dual: bool,
}

fn push_line(buf: &mut String, s: &str) {
    buf.push_str(s);
    buf.push('\n');
}

fn mark_maybe(
    h: &mut Health,
    dm: &mut Vec<(String, Vec<(String, Option<String>)>)>,
    cur_dual: bool,
    key: &str,
    status: &str,
    code: Option<&str>,
) {
    if cur_dual {
        if let Some(pos) = dm.iter().position(|(k, _)| k == key) {
            dm[pos]
                .1
                .push((status.to_string(), code.map(|c| c.to_string())));
        } else {
            dm.push((
                key.to_string(),
                vec![(status.to_string(), code.map(|c| c.to_string()))],
            ));
        }
        return;
    }
    h.mark(key, status, code);
}

pub fn run(args: &[String]) -> i32 {
    if args.len() < 6 {
        eprintln!("dreach-rs merge: need 6 args: TMP Q N DEEP ON DEFAULT_DISABLED");
        return 2;
    }
    let tmp0 = PathBuf::from(&args[0]);
    let q = args[1].clone();
    let n: usize = args[2].parse::<i64>().unwrap_or(1).clamp(1, 20) as usize;
    let deep = args[3].clone();
    let on = args[4].clone();
    let default_disabled = args[5].clone();

    let envv = |k: &str| std::env::var(k).ok();
    let zhq = envv("D_REACH_ZHQ")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| q.clone());
    let enq = envv("D_REACH_ENQ")
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| q.clone());
    let dual = envv("D_REACH_DUAL").as_deref() == Some("1");
    let bilingual: HashSet<String> = envv("D_REACH_BILINGUAL")
        .unwrap_or_default()
        .split_whitespace()
        .map(|s| s.to_string())
        .collect();

    let parse_dom = |raw: Option<String>| -> HashSet<String> {
        let mut out = HashSet::new();
        let raw = match raw {
            Some(r) if !r.trim().is_empty() => r,
            _ => "[]".to_string(),
        };
        if let Ok(Value::Array(a)) = serde_json::from_str::<Value>(&raw) {
            for x in a {
                let s = py_str(&x);
                if !s.trim().is_empty() {
                    out.insert(s.to_lowercase().trim_matches('.').to_string());
                }
            }
        }
        out
    };
    let inc = parse_dom(envv("D_REACH_INC_JSON"));
    let exc = parse_dom(envv("D_REACH_EXC_JSON"));

    let only: Option<HashSet<String>> = if on.is_empty() {
        None
    } else {
        Some(
            on.split(',')
                .filter(|c| !c.is_empty())
                .map(|c| c.to_string())
                .collect(),
        )
    };
    let on_keys: HashSet<String> = on
        .split(',')
        .filter(|c| !c.is_empty())
        .map(|c| c.to_string())
        .collect();
    let disabled: HashSet<String> = default_disabled
        .split(',')
        .filter(|c| !c.is_empty())
        .map(|c| c.to_string())
        .collect();

    // ---------- 头 ----------
    let default_n = SECTIONS
        .iter()
        .filter(|s| !s.deep_only && !disabled.contains(s.key))
        .count();
    let mut label: String;
    if !on.is_empty() {
        let sel_n = only
            .as_ref()
            .map(|o| o.iter().filter(|k| !disabled.contains(*k)).count())
            .unwrap_or(0);
        label = format!("指定通道（{} 路）", sel_n);
    } else if deep == "1" {
        let deep_n = SECTIONS.iter().filter(|s| !disabled.contains(s.key)).count();
        label = format!("deep 深调研档（{} 路）", deep_n);
    } else {
        label = format!("默认档（{} 路）", default_n);
    }
    if !disabled.is_empty() {
        let mut sd: Vec<&String> = disabled.iter().collect();
        sd.sort();
        let s: Vec<&str> = sd.iter().map(|x| x.as_str()).collect();
        label.push_str(&format!("；未运行 {}", s.join(", ")));
    }
    let mut out_all = String::new();
    let mut stdout = String::new();
    let header = format!("## fanout「{}」— {}\n\n", q, label);
    out_all.push_str(&header);
    stdout.push_str(&header);
    if dual {
        let l = format!(
            "> 双语检索：中文「{}」｜英文「{}」；通用网页通道中英各查一遍，社区站只用本站语言\n\n",
            zhq, enq
        );
        out_all.push_str(&l);
        stdout.push_str(&l);
    }

    // ---------- 健康状态 ----------
    let health_path = expanduser(
        &envv("D_REACH_HEALTH").unwrap_or_else(|| "~/.agent-reach/channels.json".into()),
    );
    let fp = envv("D_REACH_FP").unwrap_or_default();
    let now_iso = now_iso_utc();
    let mut h = Health::new(now_iso.clone(), fp.clone());
    if let Ok(t) = fs::read_to_string(&health_path) {
        if let Ok(v) = serde_json::from_str::<Value>(&t) {
            if v.is_object() {
                h.store = v;
            }
        }
    }
    if let Some(o) = h.store.as_object_mut() {
        for (_k, v) in o.iter_mut() {
            if let Some(vo) = v.as_object_mut() {
                let vfp = vo.get("fp").map(|x| py_str(x)).unwrap_or_default();
                if !vfp.is_empty() && !fp.is_empty() && vfp != fp {
                    for f in ["suspend_until", "suspend_secs", "code", "streak_fail"] {
                        vo.remove(f);
                    }
                }
            }
        }
    }

    // ---------- 通道循环 ----------
    let mut mctx = Mctx {
        tmp: tmp0.clone(),
        q: q.clone(),
        n,
        inc,
        exc,
        dropped: 0,
    };
    let mut chan_out: Vec<String> = Vec::new();
    let mut merge_rows: Vec<MergeRow> = Vec::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut failed: Vec<String> = Vec::new();
    let mut dualmark: Vec<(String, Vec<(String, Option<String>)>)> = Vec::new();
    let mut total = 0usize;
    let mut okc = 0usize;
    let mut zero = 0usize;
    let mut txt_only = 0usize;

    let mut instances: Vec<Inst> = Vec::new();
    for s in SECTIONS {
        let is_dual_section =
            dual && bilingual.contains(s.key) && read_skip_at(&tmp0, s.key).is_none();
        if is_dual_section {
            for (sub, lang) in [("zh", "中"), ("en", "英")] {
                instances.push(Inst {
                    key: s.key,
                    name: format!("{} · {}文检索", s.name, lang),
                    note: s.note,
                    deep_only: s.deep_only,
                    tmp: tmp0.join(sub),
                    lang: lang.to_string(),
                    cur_dual: true,
                });
            }
        } else {
            instances.push(Inst {
                key: s.key,
                name: s.name.to_string(),
                note: s.note,
                deep_only: s.deep_only,
                tmp: tmp0.clone(),
                lang: native_lang(s.key, &enq, &zhq, &q),
                cur_dual: false,
            });
        }
    }

    for inst in instances {
        let key = inst.key;
        let name = inst.name.clone();
        let note = inst.note;
        let lang = inst.lang.clone();
        let cur_dual = inst.cur_dual;
        let tmp = inst.tmp.clone();
        let kl = if cur_dual {
            format!("{}·{}", key, lang)
        } else {
            key.to_string()
        };
        if let Some(o) = &only {
            if !o.contains(key) {
                continue;
            }
        }
        if disabled.contains(key) {
            continue;
        }
        if inst.deep_only
            && deep != "1"
            && !on_keys.contains(key)
            && !tmp.join(format!("skip.{}", key)).exists()
        {
            continue;
        }
        mctx.tmp = tmp.clone();
        let skip = read_skip_at(&tmp, key);
        let mut block = String::new();
        let mut wrote_skip = false;

        if let Some(sk0) = &skip {
            let sk = sk0.as_str();
            if sk == "health" {
                let v = h
                    .store
                    .get(key)
                    .filter(|x| x.is_object())
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let bad = jget(&v, "streak_fail")
                    .map(py_str)
                    .unwrap_or_else(|| "0".into());
                let code = jget(&v, "code").map(py_str).unwrap_or_default();
                let until = jget(&v, "suspend_until").map(py_str).unwrap_or_default();
                let mut left = String::new();
                if !until.is_empty() {
                    if let Some(dt) = parse_iso_utc(&until) {
                        let delta = (dt - Utc::now()).num_seconds();
                        if delta > 0 {
                            left = format!("，{} 分钟后自动重试", delta / 60 + 1);
                        }
                    }
                }
                if let Some(nv) = needs_get(&code) {
                    let title = needs_title(&code).unwrap_or("通道异常");
                    let s = format!(
                        "### 🔇 {} —— {}，先不打了{}（{}；`--force` 可强跑）",
                        name, title, left, nv
                    );
                    push_line(&mut block, &s);
                } else {
                    let s = format!(
                        "### 🔇 {} —— 连续失败 {} 次，挂起中{}（`--force` 可强跑）",
                        name, bad, left
                    );
                    push_line(&mut block, &s);
                }
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "skip", None);
                wrote_skip = true;
            } else if sk == "key" {
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— 未配置 API key（写入 `~/.config/agents/env` 即解锁）",
                        name
                    ),
                );
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "skip", None);
                wrote_skip = true;
            } else if sk == "quota" {
                push_line(
                    &mut block,
                    &format!("### 🔇 {} —— 已越免费线，本轮自动跳过", name),
                );
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "skip", None);
                wrote_skip = true;
            } else if sk == "cjk" {
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— 检测到中文 query，本轮自动跳过（这个通道只认英文词：中文打过去恒 0 命中，或只匹配上\"配置/安装\"这类字面词返回噪声；调用方给出英文检索词就会自动放行）",
                        name
                    ),
                );
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "skip", None);
                wrote_skip = true;
            } else if sk.starts_with("cooldown:") {
                let mins = sk.split_once(':').map(|x| x.1).unwrap_or("");
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— {} 分钟内刚搜过（这类通道连打会触发风控验证码，所以设了最小间隔）",
                        name, mins
                    ),
                );
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "skip", None);
                wrote_skip = true;
            } else if sk == "no-english" {
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— query 里没有英文关键词（GitHub 只认英文，中文搜不到）",
                        name
                    ),
                );
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "skip", None);
                wrote_skip = true;
            } else if sk == "captcha" {
                let nb = needs_get("antibot").unwrap_or("");
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— 平台风控要验证码，已挂起 6 小时不再打（{}；`--force` 可强跑；不影响其余通道）",
                        name, nb
                    ),
                );
                failed.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some("antibot"));
                wrote_skip = true;
            } else if sk == "not-configured" {
                let detail = mctx
                    .load_text(&format!("{}.txt", key))
                    .unwrap_or_else(|| "本机未配置此渠道。".into());
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— 未配置，已跳过且不计失败：{}",
                        name,
                        chars_take(detail.trim(), 180)
                    ),
                );
                skipped.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "not-configured", None);
                wrote_skip = true;
            } else if needs_get(sk).is_some() {
                let title = needs_title(sk).unwrap_or("");
                let nv = needs_get(sk).unwrap_or("");
                push_line(
                    &mut block,
                    &format!(
                        "### 🔇 {} —— {}，先不打了（{}；`--force` 可强跑）",
                        name, title, nv
                    ),
                );
                failed.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some(sk));
                wrote_skip = true;
            } else if sk == "err" {
                let detail = mctx
                    .load_text(&format!("{}.txt", key))
                    .unwrap_or_default();
                if key == "xhs" {
                    push_line(
                        &mut block,
                        &format!(
                            "### ⚠️ {} —— xhs CLI 搜索失败：{}",
                            name,
                            chars_take(detail.trim(), 200)
                        ),
                    );
                    failed.push(kl.clone());
                    mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", None);
                } else {
                    push_line(
                        &mut block,
                        &format!(
                            "### ⚠️ {} —— 本机依赖不可用：{}",
                            name,
                            chars_take(detail.trim(), 200)
                        ),
                    );
                    failed.push(kl.clone());
                    mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some("setup"));
                }
                wrote_skip = true;
            }
        }
        if wrote_skip {
            push_line(&mut block, "");
            out_all.push_str(&block);
            chan_out.push(block);
            continue;
        }

        // 解析
        let rows = parse_channel(&mut mctx, key);
        let code = mctx
            .load_text(&format!("{}.http", key))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());
        let is_none = matches!(rows, Res::None);
        let is_empty_rows = match &rows {
            Res::Rows(v) => v.is_empty(),
            _ => false,
        };
        let is_err = matches!(rows, Res::Err(_));
        if let Some(cd) = &code {
            if cd != "200" && cd != "000" && (is_none || is_empty_rows || is_err) {
                let hint = mctx
                    .load_text(&format!("{}.cls", key))
                    .map(|s| s.trim().to_string())
                    .unwrap_or_default();
                let cls = if needs_get(&hint).is_some() {
                    hint
                } else if cd == "429" {
                    "ratelimit".into()
                } else if cd == "401" || cd == "403" {
                    "auth".into()
                } else if cd == "404" {
                    "notfound".into()
                } else {
                    "upstream".into()
                };
                let t = needs_title(&cls).unwrap_or("上游异常");
                push_line(
                    &mut block,
                    &format!("### ⚠️ {} —— HTTP {}（{}，不是「没搜到」）", name, cd, t),
                );
                push_line(&mut block, "");
                failed.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some(&cls));
                out_all.push_str(&block);
                chan_out.push(block);
                continue;
            }
        }
        match rows {
            Res::Str(rows) => {
                let body = rows.trim().to_string();
                if !body.is_empty() {
                    okc += 1;
                    txt_only += 1;
                    mark_maybe(&mut h, &mut dualmark, cur_dual, key, "ok", None);
                    let s = format!(
                        "### 💬 {}\n_{}_\n\n{}\n",
                        name,
                        note,
                        chars_take(&body, 1800)
                    );
                    push_line(&mut block, &s);
                } else {
                    push_line(&mut block, &format!("### ❌ {} —— 无返回", name));
                    push_line(&mut block, "");
                    failed.push(kl.clone());
                    mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some("empty"));
                }
            }
            Res::Err(msg) => {
                let low = msg.to_lowercase();
                let cls = if msg.contains("超时") || low.contains("timed out") || low.contains("timeout")
                {
                    "timeout"
                } else {
                    "upstream"
                };
                push_line(&mut block, &format!("### ⚠️ {} —— {}", name, msg));
                push_line(&mut block, "");
                failed.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some(cls));
            }
            Res::None => {
                push_line(
                    &mut block,
                    &format!("### ❌ {} —— 通道无响应 / 超时", name),
                );
                push_line(&mut block, "");
                failed.push(kl.clone());
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "fail", Some("timeout"));
            }
            Res::Rows(rows) if rows.is_empty() => {
                zero += 1;
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "ok", None);
                push_line(
                    &mut block,
                    &format!("### ⚪ {} —— 通道正常，0 命中", name),
                );
                push_line(&mut block, "");
            }
            Res::Rows(rows) => {
                okc += 1;
                mark_maybe(&mut h, &mut dualmark, cur_dual, key, "ok", None);
                total += rows.len();
                push_line(&mut block, &format!("### ✅ {}\n_{}_\n", name, note));
                for (rank, (t, u, x)) in rows.into_iter().enumerate() {
                    let mut line = format!("- [{}]({})", t, u);
                    if !x.is_empty() {
                        line.push_str(&format!(" — {}", x));
                    }
                    push_line(&mut block, &line);
                    merge_rows.push(MergeRow {
                        key: key.to_string(),
                        _name: name.clone(),
                        title: t,
                        url: u,
                        snippet: x,
                        rank,
                        lang: lang.clone(),
                    });
                }
                push_line(&mut block, "");
            }
        }
        out_all.push_str(&block);
        chan_out.push(block);
    }

    // ---------- 双语双查结论合并 ----------
    let mut dual_partial: Vec<String> = Vec::new();
    let dm = std::mem::take(&mut dualmark);
    for (k, lst) in dm {
        let st: Vec<String> = lst.iter().map(|(s, _)| s.clone()).collect();
        let fail_codes: Vec<Option<String>> = lst
            .iter()
            .filter(|(s, _)| s == "fail")
            .map(|(_, c)| c.clone())
            .collect();
        if st.iter().any(|s| s == "ok") {
            if fail_codes.iter().any(|c| c.as_deref() == Some("ratelimit")) {
                h.mark(&k, "fail", Some("ratelimit"));
                dual_partial.push(format!("{}（单侧 429 限流，另一侧成功）", k));
            } else {
                h.mark(&k, "ok", None);
                if !fail_codes.is_empty() {
                    h.mark(&k, "fail", Some("degraded"));
                    let codes: Vec<String> = fail_codes
                        .iter()
                        .map(|c| c.clone().unwrap_or_else(|| "upstream".into()))
                        .collect();
                    dual_partial.push(format!("{}（单侧失败：{}）", k, codes.join(",")));
                }
            }
        } else if st.iter().any(|s| s == "fail") {
            let first = lst
                .iter()
                .find(|(s, _)| s == "fail")
                .map(|(_, c)| c.clone())
                .unwrap_or(None);
            h.mark(&k, "fail", first.as_deref());
        } else {
            h.mark(&k, "skip", None);
        }
    }

    // ---------- 跨源合并 ----------
    let mut agg: Vec<Agg> = Vec::new();
    let mut agg_idx: HashMap<String, usize> = HashMap::new();
    for r in &merge_rows {
        let nu = norm_url(&r.url);
        let idx = match agg_idx.get(&nu) {
            Some(&i) => i,
            None => {
                agg_idx.insert(nu, agg.len());
                agg.push(Agg {
                    title: r.title.clone(),
                    url: display_url(&r.url),
                    snippet: if r.snippet.is_empty() {
                        String::new()
                    } else {
                        r.snippet.clone()
                    },
                    hits: Vec::new(),
                    langs: HashSet::new(),
                    sources: 0,
                    score: 0.0,
                });
                agg.len() - 1
            }
        };
        let d = &mut agg[idx];
        d.hits.push((r.key.clone(), r.rank, r.lang.clone()));
        d.langs.insert(r.lang.clone());
        if d.snippet.is_empty() && !r.snippet.is_empty() {
            d.snippet = r.snippet.clone();
        }
    }
    for d in agg.iter_mut() {
        let uniq: HashSet<&String> = d.hits.iter().map(|(k, _, _)| k).collect();
        d.sources = uniq.len();
        let mut sum = 0.0f64;
        for (k, r, _) in &d.hits {
            sum += ch_w(k) / (*r as f64 + 1.0);
        }
        d.score = d.sources as f64 * sum;
        if d.langs.len() > 1 {
            d.score *= 1.15;
        }
    }
    let ltag = |d: &Agg| -> String {
        if d.langs.len() > 1 {
            "中英".to_string()
        } else {
            d.langs.iter().next().cloned().unwrap_or_default()
        }
    };
    let mut ln_zh = 0usize;
    let mut ln_en = 0usize;
    let mut ln_both = 0usize;
    for d in &agg {
        match ltag(d).as_str() {
            "中" => ln_zh += 1,
            "英" => ln_en += 1,
            "中英" => ln_both += 1,
            _ => {}
        }
    }
    let mut order: Vec<usize> = (0..agg.len()).collect();
    order.sort_by(|&a, &b| {
        let da = &agg[a];
        let db = &agg[b];
        let s = (-da.score)
            .partial_cmp(&(-db.score))
            .unwrap_or(std::cmp::Ordering::Equal);
        s.then(db.sources.cmp(&da.sources))
            .then((db.hits.len()).cmp(&da.hits.len()))
    });
    let merge_top = std::cmp::max(15, n * 3);
    // 多样性配额（照 SearXNG 的分组配额）：单一来源通道最多占 3 席，防一个源刷屏；
    // 整轮只有一个通道出结果时不限（用户就是点名看这个源）。
    let src_cap = 3usize;
    let all_src: HashSet<&String> = agg.iter().flat_map(|d| d.hits.iter().map(|(k, _, _)| k)).collect();
    let multi_src = all_src.len() > 1;
    let mut picked: Vec<usize> = Vec::new();
    let mut per_src: HashMap<String, usize> = HashMap::new();
    for &i in &order {
        if picked.len() >= merge_top {
            break;
        }
        let d = &agg[i];
        let uniq: HashSet<&String> = d.hits.iter().map(|(k, _, _)| k).collect();
        let grp = if uniq.len() == 1 {
            uniq.into_iter().next().cloned().unwrap_or_default()
        } else {
            String::new()
        };
        if multi_src && !grp.is_empty() && per_src.get(&grp).copied().unwrap_or(0) >= src_cap {
            continue;
        }
        if !grp.is_empty() {
            *per_src.entry(grp).or_insert(0) += 1;
        }
        picked.push(i);
    }
    if !picked.is_empty() {
        let head = format!(
            "### 🔀 合并排序（去重后 {} 条：中文 {} · 英文 {} · 中英都命中 {}；前 {} 条）\n",
            agg.len(),
            ln_zh,
            ln_en,
            ln_both,
            picked.len()
        );
        push_line(&mut stdout, &head);
        push_line(&mut out_all, &head);
        for &i in &picked {
            let d = &agg[i];
            let mut hits_sorted: Vec<&(String, usize, String)> = d.hits.iter().collect();
            hits_sorted.sort_by(|a, b| a.1.cmp(&b.1));
            let srcs: Vec<String> = hits_sorted
                .iter()
                .map(|(k, r, l)| {
                    if dual {
                        format!("{}#{}{}", k, r + 1, format!("·{}", l))
                    } else {
                        format!("{}#{}", k, r + 1)
                    }
                })
                .collect();
            let mut line = format!(
                "- 〔{}〕**[{}]({})** — {} 源（{}）",
                ltag(d),
                d.title,
                d.url,
                d.sources,
                srcs.join(" · ")
            );
            if !d.snippet.is_empty() {
                line.push_str(&format!(" — {}", d.snippet));
            }
            push_line(&mut stdout, &line);
            push_line(&mut out_all, &line);
        }
        push_line(&mut stdout, "");
        push_line(&mut out_all, "");
    }

    // ---------- 分节块 ----------
    for blk in &chan_out {
        stdout.push_str(blk);
    }

    // ---------- 保存健康状态 ----------
    h.save(&health_path, &now_iso);

    // ---------- 汇总 ----------
    let active_keys: HashSet<&str> = SECTIONS.iter().map(|s| s.key).collect();
    let mut weak: Vec<String> = Vec::new();
    let mut need: Vec<String> = Vec::new();
    let hv_entries: Vec<(String, Value)> = match h.store.as_object() {
        Some(o) => o.iter().map(|(k, v)| (k.clone(), v.clone())).collect(),
        None => vec![],
    };
    for (k, v) in hv_entries {
        if !active_keys.contains(k.as_str()) {
            continue;
        }
        if !v.is_object() {
            continue;
        }
        let left: Option<i64> = jget(&v, "suspend_until")
            .map(py_str)
            .filter(|s| !s.is_empty())
            .and_then(|u| parse_iso_utc(&u))
            .and_then(|dt| {
                let d = (dt - Utc::now()).num_seconds();
                if d > 0 {
                    Some(d)
                } else {
                    None
                }
            });
        let code = jget(&v, "code").map(py_str).unwrap_or_default();
        if needs_get(&code).is_some() {
            if let Some(l) = left {
                let t = needs_title(&code).unwrap_or("异常");
                need.push(format!("{}（{}，{} 分钟后重试）", k, t, l / 60 + 1));
            }
        } else {
            let sf = jget(&v, "streak_fail").and_then(|x| x.as_i64()).unwrap_or(0);
            if sf >= 3 {
                if let Some(l) = left {
                    weak.push(format!("{}({} 连败，挂起 {} 分钟)", k, sf, l / 60 + 1));
                }
            }
        }
    }
    let mut head_str = if total > 0 {
        format!(
            "{} 路有结果，共 {} 条来源",
            okc as i64 - txt_only as i64,
            total
        )
    } else {
        let mut s = "0 条来源".to_string();
        if txt_only > 0 {
            s.push_str(&format!("（{} 路只给了 AI 摘要，没有来源链接）", txt_only));
        }
        s
    };
    if !agg.is_empty() {
        head_str.push_str(&format!(
            "，去重后 {} 条（中文 {} · 英文 {} · 中英都命中 {}）",
            agg.len(),
            ln_zh,
            ln_en,
            ln_both
        ));
    }
    let mut summary = format!("---\n**汇总**：{}", head_str);
    if zero > 0 {
        summary.push_str(&format!("；{} 路 0 命中", zero));
    }
    if !failed.is_empty() {
        summary.push_str(&format!(
            "；{} 路失败（{}）",
            failed.len(),
            failed.join("、")
        ));
    }
    if !dual_partial.is_empty() {
        summary.push_str(&format!(
            "；双语部分异常（{}）",
            dual_partial.join("、")
        ));
    }
    if !skipped.is_empty() {
        summary.push_str(&format!(
            "；{} 路跳过（{}）",
            skipped.len(),
            skipped.join("、")
        ));
    }
    if mctx.dropped > 0 {
        summary.push_str(&format!("；网站过滤去掉 {} 条", mctx.dropped));
    }
    summary.push('。');
    let s1 = format!("{}\n", summary);
    push_line(&mut stdout, &s1);
    push_line(&mut out_all, &s1);
    if !weak.is_empty() {
        let s = format!("**通道健康**：{}。\n", weak.join("、"));
        push_line(&mut stdout, &s);
        push_line(&mut out_all, &s);
    }
    if !need.is_empty() {
        let s = format!("**要你出手**：{}。\n", need.join("、"));
        push_line(&mut stdout, &s);
        push_line(&mut out_all, &s);
    }
    let next_step = "**下一步**：把上面冒出的人名/机构/版本号/术语回灌成第二轮（追深），再单独跑一轮反证（`<主题> 缺点/失败/不推荐/争议/vs 替代`）。要更全就 `fanout.sh \"<query>\" --deep`（追加 LangSearch / Exa / Firecrawl-Research）。";
    push_line(&mut stdout, next_step);
    push_line(&mut out_all, next_step);

    print!("{}", stdout);

    // ---------- 历史记录 ----------
    let hist_path = expanduser(
        &envv("D_REACH_HISTORY").unwrap_or_else(|| "~/.agent-reach/history.jsonl".into()),
    );
    let _ = fs::create_dir_all(hist_path.parent().unwrap_or(Path::new(".")));
    let secs: f64 = {
        let t0raw = envv("D_REACH_T0").unwrap_or_default();
        let t0: Option<f64> = if t0raw.is_empty() {
            Some(0.0)
        } else {
            t0raw.parse::<f64>().ok()
        };
        match t0 {
            None => 0.0,
            Some(t0) => {
                let now = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_secs_f64())
                    .unwrap_or(0.0);
                let v = (now - t0) * 10.0;
                v.round_ties_even() / 10.0
            }
        }
    };
    let ts = Local::now().format("%Y-%m-%dT%H:%M:%S%:z").to_string();
    let round_json: Vec<Value> = h
        .round
        .iter()
        .map(|(k, st)| json!({"key": k, "status": st}))
        .collect();
    let mut rec = Map::new();
    rec.insert("ts".into(), Value::String(ts.clone()));
    rec.insert("query".into(), Value::String(q.clone()));
    rec.insert(
        "zh".into(),
        Value::String(if dual { zhq.clone() } else { String::new() }),
    );
    rec.insert(
        "en".into(),
        Value::String(if dual { enq.clone() } else { String::new() }),
    );
    rec.insert("on".into(), Value::String(on.clone()));
    rec.insert("deep".into(), Value::Bool(deep == "1"));
    rec.insert(
        "source".into(),
        Value::String(
            envv("D_REACH_SOURCE")
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "cli".into()),
        ),
    );
    rec.insert(
        "secs".into(),
        serde_json::Number::from_f64(secs)
            .map(Value::Number)
            .unwrap_or(Value::Null),
    );
    rec.insert("ok".into(), json!(okc as i64));
    rec.insert("zero".into(), json!(zero as i64));
    rec.insert("fail".into(), json!(failed.len() as i64));
    rec.insert("skip".into(), json!(skipped.len() as i64));
    rec.insert("results".into(), Value::Array(round_json));
    let rec_v = Value::Object(rec);
    let lock_path = hist_path.with_file_name(format!(
        "{}.lock",
        hist_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("history.jsonl")
    ));
    if let Some(_lock) = FileLock::acquire(&lock_path) {
        let mut keep: Vec<String> = fs::read_to_string(&hist_path)
            .map(|t| t.lines().map(|l| l.to_string()).collect())
            .unwrap_or_default();
        keep.push(py_dumps_compact(&rec_v));
        let start = if keep.len() > 200 { keep.len() - 200 } else { 0 };
        let text = format!("{}\n", keep[start..].join("\n"));
        atomic_write(&hist_path, &text);
    }
    let rdir = hist_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("rounds");
    let _ = fs::create_dir_all(&rdir);
    let stamp = ts
        .replace('-', "")
        .replace(':', "")
        .replace('T', "-")
        .split('+')
        .next()
        .unwrap_or("")
        .to_string();
    let mut wrote = false;
    for i in 1..1000 {
        let cand = rdir.join(if i == 1 {
            format!("{}.md", stamp)
        } else {
            format!("{}-{}.md", stamp, i)
        });
        if lp_exclusive(&cand) {
            let _ = fs::write(&cand, &out_all);
            wrote = true;
            break;
        }
    }
    if wrote || rdir.exists() {
        let mut olds: Vec<PathBuf> = Vec::new();
        if let Ok(it) = fs::read_dir(&rdir) {
            for e in it.flatten() {
                let p = e.path();
                if p.extension().and_then(|s| s.to_str()) == Some("md") {
                    olds.push(p);
                }
            }
        }
        olds.sort();
        if olds.len() > 30 {
            for p in olds.iter().take(olds.len() - 30) {
                let _ = fs::remove_file(p);
            }
        }
    }
    0
}

// 给 Health struct 加 ROUND 字段另写（上面 mark 用到 self.round）
