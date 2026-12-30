#!/usr/bin/env bash
# fanout.sh —— d-reach 并行铺开器（「全加全扩」落地件）
#
# 一条命令并发运行启用清单里的通道；--deep 追加 enabledForDeep 清单里的 deep 通道。
# 轮 1 发现一律走它，别一条一条串行试：
#   实测 3 路串行 2.95s vs 并行 1.30s —— 铺开耗时 ≈ 最慢一路，与路数基本无关。
#
# 用法:
#   fanout.sh "<query>"              # 运行 enabledByDefault 正向清单
#   fanout.sh "<query>" --deep       # 追加 enabledForDeep 清单
#   fanout.sh "<query>" --n 8        # 每路最多列几条（默认 5）
#   fanout.sh "<query>" --on hn,oalex # 本轮白名单
#   fanout.sh "<query>" --on monid --paid   # 显式启用 monid 的 search1api 付费搜索（默认走 sft 免费端点）
#   fanout.sh "<query>" --on monid --monid-tool youtube_search   # 指定 monid 免费 sft 端点（29 个之一）
#   fanout.sh "<query>" --on monid --monid-tool li_search --monid-args '{"company":"OpenAI"}'  # 覆盖端点请求字段
#   fanout.sh "<query>" --recency week        # 只要最近一周（day|week|month|year）
#   fanout.sh "<query>" --domains "a.com,-b.a.com"  # 站内/排除（无前缀=只要这些站，- 前缀=排除）
#   fanout.sh --list                 # 列出通道与默认启用状态
#   fanout.sh --list --json          # 插件和网关共用的机器可读路由信息
# 默认清单：~/.agent-reach/fanout-defaults.json；D_REACH_DEFAULTS_FILE 可覆盖路径。
#
# 记账: 免费免 Key 通道不记账；deep 下 LangSearch/Exa 调用前自动
#       `quota.py use`，退出码 1（越免费线）→ 自动跳过该路并在输出里标注，
#       不拖死其他路。百度千帆由它自己的计数器记账，这里不双扣。
#       tf（TinyFish）需 TINYFISH_API_KEY 但 search $0.00/次 → 只 gate key 不记账。
#
# 通道命名（--on 用）:
#   se hn jj zhihu zhihuall oalex crossref segfault fcdev qianfan tf xhs bili weibo douyin kuaishou wechat wchannels youtube reddit x tiktok linkedin instagram facebook threads
#   | deep: langsearch exa fcres zhihuhot zhida weibohot douyinhot kuaishouhot
#
# 已退役通道（别往回加）：
#   · 博客园 zzk.cnblogs.com —— 302→zzkx 后返回 5.7KB 壳页、0 结果
#   · V2EX search —— /search?q= 302→/go/search，返回节点帖子列表、与 query 无关（假结果）
#   中文社区长尾现在靠 掘金 + SegmentFault + 知乎。

set -u

# ---------- 分段计时（D_REACH_TIMING=1 时开，默认零开销） ----------
# 一次检索的时间拆解要能落到文件里：插件侧看 rewrite/allowlist/fanout/render，
# fanout 侧看 startup/每路通道/wait/merge。默认关 = 不写文件、不打印。
_TIMING_FILE="${D_REACH_TIMING_FILE:-/tmp/dreach-timing.log}"
_TIMING_ON="${D_REACH_TIMING:-0}"
_now_ms() {
  if [ -n "${EPOCHREALTIME:-}" ]; then _NOW=${EPOCHREALTIME/[.,]/}; _NOW=${_NOW:0:13}
  else _NOW=$(date +%s%3N); fi
}
if [ "$_TIMING_ON" = "1" ]; then _now_ms; _T_START="$_NOW"; else _T_START=""; fi
_timing() {  # $1=label $2=耗时ms；只在计时开启时写，默认零开销
  [ -n "$_T_START" ] || return 0
  printf 'fanout\t%s\t%s\n' "$1" "$2" >>"$_TIMING_FILE" 2>/dev/null
}
_run_chan() {  # $1=label $2=函数名；计时关闭时直接跑，不做任何算术
  if [ -n "$_T_START" ]; then
    local _cs _rc; _now_ms; _cs=$_NOW
    "$2"; _rc=$?
    _now_ms; _timing "chan:$1" $((_NOW - _cs))
    return $_rc
  fi
  "$2"
}

# 解析自身软链再取目录：plugin/scripts 里是逐文件软链（指向本技能真目录），
# 直接取 dirname($0) 会停在 plugin/scripts，那里没有 route_config.py 这类新加脚本。
_SELF=$(readlink -f -- "$0" 2>/dev/null) || _SELF="$0"
case "$_SELF" in */*) _SDIR="${_SELF%/*}" ;; *) _SDIR="." ;; esac
DIR="$(CDPATH= cd -- "$_SDIR" && pwd -P)"
QUOTA="$DIR/quota.py"
# Rust 等价实现优先（原生二进制，单次调用 ~5ms；缺失时回退 python3）
QUOTA_BIN="$DIR/quota-rs"
[ -x "$QUOTA_BIN" ] || QUOTA_BIN=""
quota_run() {
  if [ -n "$QUOTA_BIN" ]; then "$QUOTA_BIN" "$@"; else python3 "$QUOTA" "$@"; fi
}
# 启动期 route_config / prelude 同理：原生二进制优先，缺失时回退 python3
DREACH_BIN="$DIR/dreach-rs"
[ -x "$DREACH_BIN" ] || DREACH_BIN=""
DEFAULTS_FILE="${D_REACH_DEFAULTS_FILE:-$HOME/.agent-reach/fanout-defaults.json}"
QIANFAN="$DIR/qianfan_search.py"
UA="Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 Chrome/131.0 Safari/537.36"
# 纯 bash 的 JSON 字符串转义 / CJK 检测：替换每路通道起一次 python3 的固定开销（~25ms/次）
json_esc() {
  local s="$1"
  s=${s//\\/\\\\}; s=${s//\"/\\\"}; s=${s//$'\n'/\\n}; s=${s//$'\r'/\\r}; s=${s//$'\t'/\\t}
  printf '%s' "$s"
}
has_cjk() {
  local LC_ALL=C
  case "$1" in *[$'\xe4'-$'\xe9']*) return 0 ;; esac
  return 1
}
BASE_CHANNELS="qianfan gh fcdev se hn jj zhihu zhihuall brave segfault oalex crossref tf serper tavily parallel youcom anysearch keenable fcs wiki xhs bili"
DEEP_CHANNELS="zhihuhot zhida langsearch exa fcres weibo douyin kuaishou wechat wchannels youtube reddit x tiktok linkedin instagram facebook threads weibohot douyinhot kuaishouhot monid"
KNOWN="$BASE_CHANNELS $DEEP_CHANNELS"

# ---------- 参数 ----------
Q=""; ENQ=""; ZHQ=""; DEEP=0; N=5; N_SET=0; ON=""; DEFAULT_DISABLED=""; ON_SET=0; FORCE=0
RECENCY=""; DOMAINS=""; PAID="${D_REACH_MONID_PAID:-0}"
MONID_TOOL="${D_REACH_MONID_TOOL:-}"; MONID_ARGS="${D_REACH_MONID_ARGS:-}"
LIST=0; LIST_FORMAT=table
while [ $# -gt 0 ]; do
  case "$1" in
    --deep) DEEP=1 ;;
    --n) shift; N="${1:-5}"; N_SET=1 ;;
    --on) shift; ON="${1:-}"; ON_SET=1 ;;
    --paid) PAID=1 ;;   # 仅 monid：显式走 search1api 付费搜索（$0.001/次），默认免费 sft
    --monid-tool) shift; MONID_TOOL="${1:-}" ;;   # monid 免费 sft 端点选择器（29 个之一），见 f_monid
    --monid-args) shift; MONID_ARGS="${1:-}" ;;   # JSON 对象，覆盖 monid 端点请求 body 字段
    --en) shift; ENQ="${1:-}" ;;   # 英文检索词：LLM 把 query 译好后传进来，英文通道用它
    --zh) shift; ZHQ="${1:-}" ;;   # 中文检索词：同上，中文通道用它；--zh 与 --en 不同时，通用网页通道中英各查一遍
    --force) FORCE=1 ;;   # 忽略健康状态，强制跑（调试/复检用）
    --recency) shift; RECENCY="${1:-}" ;;   # 时间过滤：day|week|month|year（能原生传的通道传原生参数）
    --domains) shift; DOMAINS="${1:-}" ;;   # 网站过滤：a.com 只要这些站；-c.com 排除（- 优先）
    --list) LIST=1 ;;
    --json) LIST_FORMAT=json ;;   # 配合 --list；与它前后顺序无关
    -h|--help) sed -n '2,30p' "$0" | grep '^#' | sed 's/^# \{0,1\}//'; exit 0 ;;
    --*) echo "[fanout] 未知参数：$1" >&2; exit 2 ;;
    *) [ -z "$Q" ] && Q="$1" ;;
  esac
  shift
done
export D_REACH_MONID_PAID="$PAID" D_REACH_MONID_TOOL="$MONID_TOOL" D_REACH_MONID_ARGS="$MONID_ARGS"
if [ "$LIST" = "1" ]; then
  # 永远走 python route_config.py：类别表（CATEGORIES）只在那一份维护，
  # Rust 侧 route-config 没有类别输出。插件对 --list --json 有 30s 缓存，这点耗时无感。
  python3 "$DIR/route_config.py" --script "$0" --defaults "$DEFAULTS_FILE" \
    --base "$BASE_CHANNELS" --deep "$DEEP_CHANNELS" --format "$LIST_FORMAT"
  exit $?
fi
ENQ="${ENQ:-$Q}"   # 没给 --en 时英文通道退回原 query，行为与改动前一致
ZHQ="${ZHQ:-$Q}"   # 没给 --zh 时中文通道退回原 query
if [ -z "$Q" ]; then echo "usage: fanout.sh \"<query>\" [--deep] [--n N] [--on chans] [--zh \"<中文>\"] [--en \"<english>\"] [--recency day|week|month|year] [--domains \"a.com,-b.com\"] [--monid-tool <端点>] [--monid-args '<json>'] [--paid]"; exit 2; fi
case "$RECENCY" in
  ""|day|week|month|year) ;;
  *) echo "[fanout] --recency 只能是 day|week|month|year" >&2; exit 2 ;;
esac
case "$MONID_TOOL" in
  ""|ig_profile|ig_posts|ig_reels|ig_comments|li_search|li_enrich|people_enrich|people_search|reddit_search|reddit_subreddit|reddit_post|reddit_comments|reddit_user|tiktok_search|tiktok_videos|tiktok_video|tiktok_comments|tiktok_profile|tiktok_transcript|x_search|x_profile|x_replies|x_followers|youtube_search|youtube_video|youtube_comments|youtube_channel|youtube_channel_videos|youtube_transcript) ;;
  *) echo "[fanout] 未知 --monid-tool：$MONID_TOOL" >&2; exit 2 ;;
esac
if [ -n "$MONID_ARGS" ]; then
  python3 -c 'import json,sys; d=json.loads(sys.argv[1]); assert isinstance(d,dict)' "$MONID_ARGS" 2>/dev/null || { echo "[fanout] --monid-args 必须是 JSON 对象（如 {\"sort\":\"new\"}）" >&2; exit 2; }
fi

# 时间/网站过滤：原生支持的通道走各家 API 参数，其余在 python 合并阶段按 URL 主机名本地过滤。
# Serper 用 tbs=qdr:d/w/m/y；Brave 用 freshness=pd/pw/pm/py；Tavily/Exa/LangSearch 在各自 JSON body 里传。
_TBS=""
case "$RECENCY" in
  day) _TBS=qdr:d ;; week) _TBS=qdr:w ;; month) _TBS=qdr:m ;; year) _TBS=qdr:y ;;
esac
export D_REACH_RECENCY="$RECENCY" D_REACH_DOMAINS="$DOMAINS" D_REACH_TBS="$_TBS"

# 启动期一次性算完 5 件小事（原来各起一个 python3，每个 ~20–40ms）：
#   ① include/exclude 域名 JSON ② CJK 检测 ③ 路由默认清单（route_config.load_data）
#   ④ 健康挂起清单 ⑤ 导出给子进程的域名过滤环境变量
# 合并成一个 python3 后 eval 回 bash；路由配置错误仍按原样 exit 2。
HEALTH="${D_REACH_HEALTH:-$HOME/.agent-reach/channels.json}"
if [ -n "$DREACH_BIN" ]; then
  _PRELUDE=$("$DREACH_BIN" prelude "$DIR" "$0" "$DEFAULTS_FILE" "$BASE_CHANNELS" "$DEEP_CHANNELS" "$DOMAINS" "$ENQ" "$HEALTH") ||
    { echo "[fanout] 路由配置加载失败（原因见上一条）；配置文件：$DEFAULTS_FILE" >&2; exit 2; }
else
_PRELUDE=$(python3 - "$DIR" "$0" "$DEFAULTS_FILE" "$BASE_CHANNELS" "$DEEP_CHANNELS" "$DOMAINS" "$ENQ" "$HEALTH" <<'PYPRELUDE'
import json, re, shlex, sys
from datetime import datetime, timezone
from pathlib import Path

DIR, SCRIPT, DEFAULTS, BASE, DEEP, DOMAINS, ENQ, HEALTH = sys.argv[1:9]
sys.path.insert(0, DIR)
import route_config

inc, exc = [], []
for raw in (DOMAINS or "").split(","):
    d = raw.strip().lower()
    if not d:
        continue
    neg = d.startswith("-")
    if neg:
        d = d[1:]
    d = d.split("://", 1)[-1].split("/", 1)[0].strip(".")
    if not d:
        continue
    (exc if neg else inc).append(d)

cjk = "1" if re.search(r"[\u4e00-\u9fff\u3400-\u4dbf]", ENQ or "") else "0"

bad = []
try:
    health_data = json.load(open(HEALTH, encoding="utf-8"))
except Exception:
    health_data = {}
now = datetime.now(timezone.utc)
for key, val in (health_data or {}).items():
    if not isinstance(val, dict):
        continue
    until = val.get("suspend_until")
    if not until:
        continue                      # 没有到期时间 = 该放行一次，让 mark 补上退避
    try:
        if datetime.fromisoformat(until) > now:
            bad.append(key)           # 还在挂起期内
    except Exception:
        continue                      # 时间戳坏了也放行，别把通道永久判死

try:
    data = route_config.load_data(Path(SCRIPT), Path(DEFAULTS), BASE, DEEP)
except Exception as err:
    prefix = "route-registry: " if isinstance(err, route_config.RegistryError) else "defaults: "
    print(prefix + str(err), file=sys.stderr)
    raise SystemExit(2)
if data["defaults_error"]:
    print(data["defaults_error"], file=sys.stderr)
    raise SystemExit(2)

print("D_REACH_INC_JSON=" + shlex.quote(json.dumps(inc)))
print("D_REACH_EXC_JSON=" + shlex.quote(json.dumps(exc)))
print("ENCJK=" + shlex.quote(cjk))
print("HEALTH_BAD=" + shlex.quote(" ".join(bad)))
print("DEFAULT_LISTS_BASE=" + shlex.quote(",".join(data["enabledByDefault"])))
print("DEFAULT_LISTS_DEEP=" + shlex.quote(",".join(data["enabledForDeep"])))
PYPRELUDE
) || { echo "[fanout] 路由配置加载失败（原因见上一条）；配置文件：$DEFAULTS_FILE" >&2; exit 2; }
fi
eval "$_PRELUDE"
export D_REACH_INC_JSON D_REACH_EXC_JSON

# --on 是本轮白名单；未知项剔除，若没有有效项则报错，避免意外跑全量。
if [ "$ON_SET" = "1" ]; then
  [ -n "$ON" ] || { echo "[fanout] --on 需要通道名" >&2; exit 2; }
  _bad=""; _good=""
  for _c in ${ON//,/ }; do
    case " $KNOWN " in *" $_c "*) _good="$_good,$_c" ;; *) _bad="$_bad $_c" ;; esac
  done
  if [ -n "$_bad" ]; then
    echo "[fanout] 忽略未知 --on 通道:$_bad（可用: $KNOWN）" >&2
  fi
  ON="${_good#,}"
  [ -n "$ON" ] || { echo "[fanout] --on 没有匹配到可用通道" >&2; exit 2; }
fi
case "$N" in ''|*[!0-9]*) echo "[fanout] --n 必须是正整数" >&2; exit 2 ;; esac

# --on 里点名了 deep 专属通道 → 自动按 deep 跑（省得再写一遍 --deep）
case ",$ON," in
  *,langsearch,*|*,exa,*|*,fcres,*|*,zhihuhot,*|*,zhida,*) DEEP=1 ;;
esac

# Default runs use the positive allowlist; --on supplies a one-call override.
if [ "$ON_SET" != "1" ]; then
  _default_scope="$BASE_CHANNELS"
  _default_active="$DEFAULT_LISTS_BASE"
  if [ "$DEEP" = "1" ]; then
    _default_scope="$BASE_CHANNELS $DEEP_CHANNELS"
    _default_active="${DEFAULT_LISTS_BASE:+$DEFAULT_LISTS_BASE,}$DEFAULT_LISTS_DEEP"
  fi
  _defaults_disabled=""
  for _c in $(echo "$_default_scope" | tr ' ' '\n'); do
    case ",$_default_active," in
      *,"$_c",*) ;;
      *) _defaults_disabled="$_defaults_disabled,$_c" ;;
    esac
  done
  _defaults_disabled="${_defaults_disabled#,}"
  DEFAULT_DISABLED="$_defaults_disabled"
fi

# CJK 检测：Crossref / OpenAlex 对中文 query 相关性差（c2 实测：中文 query 返回「水质监测站 /
# 变电站 / 暖通」这类匹配到"配置/安装"字样的噪声）→ 中文 query 时自动跳过 Crossref
# 英文通道真正吃的是 ENQ：只有拿不到英文版（ENQ 仍含中文）时才跳过只认英文的站
# ENCJK 在启动期的 python prelude 里已算好，这里不再另起进程。
# 双语：中英两版检索词不同 → 通用网页通道各查一遍（结果合并时标「中/英」）
DUAL=0; [ "$ZHQ" != "$ENQ" ] && DUAL=1
BILINGUAL=" tf serper tavily parallel youcom anysearch keenable fcs brave exa langsearch "
# You.com 配了付费 key 时按次计费（$5/1K）→ 只打一版，不做中英双查，避免一轮扣两次。
# 只有本轮真的会跑到 youcom 时才探 key，不给其他检索白加一次 load_key。
if [ "$DUAL" = "1" ]; then
  _youcom_active=0
  if [ "$ON_SET" = "1" ]; then
    case ",$ON," in *",youcom,"*) _youcom_active=1 ;; esac
  else
    case ",$DEFAULT_LISTS_BASE," in *",youcom,"*) _youcom_active=1 ;; esac
  fi
  if [ "$_youcom_active" = "1" ] && sh "$DIR/load_key.sh" YOU_API_KEY https://you.com/platform >/dev/null 2>&1; then
    BILINGUAL="${BILINGUAL/ youcom / }"
  fi
fi

TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT
# 被插件中止时：GNU timeout 默认另起进程组，已统一加 --foreground 留在本组，插件杀整组即可带走
trap 'pids=$(jobs -p); [ -n "$pids" ] && kill $pids 2>/dev/null || true; exit 143' TERM INT
mkdir -p "$TMP/zh" "$TMP/en"
# HEALTH / HEALTH_BAD 已由上面的启动期 python prelude 统一算好（挂起只看未到期项）。

# ---------- 记账闸门（两段式）----------
# gate 只 check 不扣；请求成功后才 charge 真扣（失败由调用方 refund 或干脆不扣）。
# 返回 0=可跑；1=越免费线/key 缺失（写好 skip 原因）
gate() {
  svc="$1"
  quota_n="${2:-1}"
  if [ "$svc" = "fcres" ]; then
    # Firecrawl Research Index 论文端点官方免费 → 只验 key，不记账（2026-10-26 定价页核实）
    FC_KEY=$(sh "$DIR/load_key.sh" FIRECRAWL_API_KEY https://firecrawl.dev 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
    return 0
  elif [ "$svc" = "exa" ]; then
    EXA_KEY=$(sh "$DIR/load_key.sh" EXA_API_KEY https://dashboard.exa.ai 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
  elif [ "$svc" = "langsearch" ]; then
    LS_KEY=$(sh "$DIR/load_key.sh" LANGSEARCH_API_KEY https://langsearch.com 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
  elif [ "$svc" = "tinyfish" ]; then
    TF_KEY=$(sh "$DIR/load_key.sh" TINYFISH_API_KEY https://agent.tinyfish.ai/api-keys 2>/dev/null) || { echo "key" > "$TMP/skip.tinyfish"; return 1; }
    return 0   # TinyFish search $0.00/次 → 不走 quota 记账
  elif [ "$svc" = "monid" ]; then
    MONID_KEY=$(sh "$DIR/load_key.sh" MONID_API_KEY https://monid.ai 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
    if [ "${D_REACH_MONID_PAID:-0}" != "1" ] || [ -n "${D_REACH_MONID_TOOL:-}" ]; then
      # 默认免费 sft 端点：共享 50/时、200/天（这里按 200/天记账，00:00 UTC 重置）
      quota_run check monid_free "$quota_n" >/dev/null 2>&1; _mqrc=$?
      if [ "$_mqrc" = "1" ]; then echo "quota" > "$TMP/skip.monid"; return 1; fi
      return 0
    fi
  elif [ "$svc" = "serper" ]; then
    # Serper = Google 结果，2,500 次一次性赠送（不是每月重置），之后 $1/1000
    # 实测 1.85s 回 5 条，比 BrightData 快 5 倍、便宜得多 → 本地生活/电商首选
    SP_KEY=$(sh "$DIR/load_key.sh" SERPER_API_KEY https://serper.dev 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
  elif [ "$svc" = "firecrawl" ]; then
    # f_fcdev 已在同一 shell 里取过 key（_fck）时直接复用，不重复 fork load_key
    if [ -z "${_fck:-}" ]; then
      _fck=$(sh "$DIR/load_key.sh" FIRECRAWL_API_KEY https://firecrawl.dev 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
    fi
  elif [ "$svc" = "firecrawl_search" ]; then
    # Firecrawl v2 Search uses the same key; f_fcs passes an estimated credit cost to this gate.
    FC_KEY=$(sh "$DIR/load_key.sh" FIRECRAWL_API_KEY https://firecrawl.dev 2>/dev/null) || { echo "key" > "$TMP/skip.$svc"; return 1; }
    svc="firecrawl"
  elif [ "$svc" = "wiki" ]; then
    return 0   # Wikipedia REST API 完全免费无限量，不验 key 不记账
  fi
  quota_run check "$svc" "$quota_n" >/dev/null 2>&1; _qrc=$?
  # 0=正常，2=已过裕度线（仍可跑）；1=越免费线 → 跳过
  if [ "$_qrc" = "1" ]; then
    echo "quota" > "$TMP/skip.$svc"; return 1
  fi
  return 0
}

# 成功后真扣额度（失败不扣：宁少记不多记）
charge() {
  quota_run use "$1" "${2:-1}" >/dev/null 2>&1 || true
}
want() {
  local channel="$1"
  if [ "$ON_SET" = "1" ]; then
    case ",$ON," in *",$channel,"*) ;; *) return 1 ;; esac
  fi
  case " $DEEP_CHANNELS " in *" $channel "*) { [ "$DEEP" = "1" ] || [ "$ON_SET" = "1" ]; } || return 1 ;; esac
  case ",$DEFAULT_DISABLED," in *",$channel,"*) return 1 ;; esac
  return 0
}

# ---------- 免费免 Key 通道 ----------
f_gh() {     # GitHub 仓库搜索（免 key 10 次/分钟；有 GITHUB_TOKEN 30 次/分钟）
  # GitHub 只认英文且整句是 AND 匹配：「Home Assistant 3D floorplan dashboard card github」
  # 整句传过去 total_count=0。所以抽 ASCII 词、剔掉 github/the/for 这类噪声、取前 4 个。
  GQ=$(echo "$ENQ" | grep -oE '[A-Za-z0-9][A-Za-z0-9._+-]*' \
       | grep -viE '^(github|repo|repository|the|a|an|of|for|and|to|in|on|with|how|what|best|ui|ux|api|app|web|ai|ml|ios|os)$' \
       | head -4 | tr '\n' ' ')
  # 抽不出英文词不是失败（中文 query 很正常）——写 skip 而不是空结果，
  # 否则每轮都会显示「GitHub：0 命中」并计入「1 路 0 命中」，看着像通道坏了。
  [ -z "$GQ" ] && { echo "no-english" > "$TMP/skip.gh"; return; }
  _ght=$(sh "$DIR/load_key.sh" GITHUB_TOKEN https://github.com/settings/tokens 2>/dev/null) || _ght=""
  local _gh_auth=()
  [ -n "$_ght" ] && _gh_auth=(-H "Authorization: Bearer $_ght")
  curl -s --max-time 12 -G "https://api.github.com/search/repositories" \
    -H "Accept: application/vnd.github+json" ${_gh_auth[@]+"${_gh_auth[@]}"} \
    --data-urlencode "q=$GQ" --data-urlencode "sort=stars" \
    --data-urlencode "order=desc" --data-urlencode "per_page=5" \
    -o "$TMP/gh.json" -w '%{http_code}' > "$TMP/gh.http" 2>/dev/null
  if [ "$(cat "$TMP/gh.http" 2>/dev/null)" = "403" ]; then
    if [ -z "$_ght" ] || grep -qiE "rate limit|secondary rate|abuse" "$TMP/gh.json" 2>/dev/null; then
      echo "ratelimit" > "$TMP/gh.cls"
    fi
  fi
}

# 登录态社交通道按平台使用独立冷却；冷却期内跳过，减少连续请求触发风控。
social_gate() {   # $1=平台 $2=冷却秒数；0=放行，1=冷却中（stdout 给剩余分钟）
  python3 - "${D_REACH_SOCIAL_LAST:-$HOME/.agent-reach/social-last.json}" "$1" "$2" <<'PY'
import fcntl, json, os, pathlib, sys, time
f = pathlib.Path(sys.argv[1])
p, cd = sys.argv[2], int(sys.argv[3])
f.parent.mkdir(parents=True, exist_ok=True)
lock_path = f.with_name(f.name + ".lock")
with open(lock_path, "a+") as lh:
    fcntl.flock(lh, fcntl.LOCK_EX)
    try:
        try:
            d = json.loads(f.read_text(encoding="utf-8"))
            if not isinstance(d, dict):
                d = {}
        except Exception:
            d = {}
        left = cd - (time.time() - d.get(p, 0))
        if left > 0:
            print(int(left // 60) + 1)
            sys.exit(1)
        d[p] = int(time.time())
        tmp = f.with_name(f"{f.name}.tmp.{os.getpid()}")
        tmp.write_text(json.dumps(d), encoding="utf-8")
        tmp.replace(f)
    finally:
        fcntl.flock(lh, fcntl.LOCK_UN)
PY
}


f_xhs() {    # 国内版小红书（需 xhs CLI 登录态；冷却 2 分钟）
  local left rc
  command -v xhs >/dev/null 2>&1 || {
    echo "not-configured" > "$TMP/skip.xhs"
    echo "未安装可选依赖 xhs CLI，国内版 XHS 路线已跳过。" > "$TMP/xhs.txt"
    return 0
  }
  left=$(social_gate xhs 120) || { echo "cooldown:$left" > "$TMP/skip.xhs"; return 0; }
  if timeout --foreground 22 xhs search "$ZHQ" --json > "$TMP/xhs.json" 2> "$TMP/xhs.err"; then
    rc=0
  else
    rc=$?
  fi
  if grep -qi 'verification_required\|captcha' "$TMP/xhs.json" "$TMP/xhs.err" 2>/dev/null; then
    echo captcha > "$TMP/skip.xhs"
    rm -f "$TMP/xhs.json" "$TMP/xhs.err"
    return 0
  fi
  if [ "$rc" != "0" ]; then
    echo err > "$TMP/skip.xhs"
    if [ "$rc" = "124" ]; then
      echo "国内版 XHS 搜索超时（22 秒）。" > "$TMP/xhs.txt"
    else
      echo "国内版 XHS 搜索失败（退出码 $rc）。" > "$TMP/xhs.txt"
    fi
  fi
  [ -s "$TMP/xhs.json" ] || rm -f "$TMP/xhs.json"
}

f_bili() {   # B 站视频搜索（需登录态；冷却 90 秒）
  local left
  left=$(social_gate bili 90) || { echo "cooldown:$left" > "$TMP/skip.bili"; return; }
  # B 站搜索是多词 AND：「智能家居 值得买 评测」0 条、「智能家居」3 条。
  # 中文 query 没空格，`set -- $Q` 会切出「研究下」这种动词当首词，搜出来全是
  # 无关视频（实测「研究下 家庭平面图 有什么好方案」→ 捞出「研究下政策力度」）。
  # 所以先把口语前缀剥掉再截断。截断必须按字符不能用 cut -c（那是按字节，
  # 中文会被切出半个字变成乱码）。
  BQ=$(printf '%s' "$ZHQ" | python3 -c "import sys,re; s=re.sub(r'^(研究下|研究一下|研究|看看|看一下|看下|帮我|帮忙|帮忙看|查一下|查下|搜一下|搜下|找一下|找下|请问|想知道|有没有|有什么|什么|怎么|如何|能不能)\\s*','',sys.stdin.read().strip()); print(s[:20] or s)")
  timeout --foreground 22 bilibili video search --keyword "$BQ" --num 6 --json > "$TMP/bili.json" 2>/dev/null \
    || { rm -f "$TMP/bili.json"; return; }
  case "$(python3 -c "import json;print(json.load(open('$TMP/bili.json')).get('result',{}).get('count',0))" 2>/dev/null)" in
    0) BQ2=$(printf '%s' "$BQ" | python3 -c "import sys; print(sys.stdin.read().strip()[:8])")
       timeout --foreground 15 bilibili video search --keyword "$BQ2" --num 6 --json > "$TMP/bili.json" 2>/dev/null \
         || rm -f "$TMP/bili.json" ;;
  esac
}

# ---------- 自研免费社媒通道（scripts/socialfree.py，公开端点，无账号无 key） ----------
# 13 个平台搜索 + 3 个热榜：能直连的走平台公开接口（youtube、reddit），
# 其余用 anysearch 匿名索引做 site: 查询；纯免费，不含任何付费路径。
SOCIALFREE="$DIR/socialfree.py"
socialfree_classify() {   # $1=key；把解析出的失败码映射成 fanout 的挂起码，其余留给解析器
  local key="$1" code
  [ -s "$TMP/$key.json" ] || {
    echo "err" > "$TMP/skip.$key"
    echo "socialfree 没有输出（超时或退出码非 0）。" > "$TMP/$key.txt"
    rm -f "$TMP/$key.json"
    return 0
  }
  code=$(python3 - "$TMP/$key.json" <<'PYSF' 2>/dev/null
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception:
    print("parse"); raise SystemExit
if d.get("status") == "ok":
    print("ok"); raise SystemExit
codes = {str(e.get("code")) for e in (d.get("errors") or []) if isinstance(e, dict) and e.get("code")}
if codes & {"public_login_required", "public_access_required"}:
    print("login")
elif codes & {"public_search_limited", "public_read_limited", "public_quota_exhausted", "cooldown"}:
    print("ratelimit")
else:
    print("fail")
PYSF
)
  case "$code" in
    login|ratelimit) echo "$code" > "$TMP/skip.$key"; rm -f "$TMP/$key.json" ;;
    parse) echo "err" > "$TMP/skip.$key"; echo "socialfree 输出无法解析。" > "$TMP/$key.txt"; rm -f "$TMP/$key.json" ;;
    *) : ;;
  esac
}

socialfree_search() {   # $1=key $2=平台名 $3=检索词
  local key="$1" plat="$2" q="$3"
  if [ ! -f "$SOCIALFREE" ]; then
    echo "not-configured" > "$TMP/skip.$key"
    echo "scripts/socialfree.py 缺失，本路已跳过。" > "$TMP/$key.txt"
    return 0
  fi
  timeout --foreground 30 python3 "$SOCIALFREE" search "$plat" "$q" --limit 6 > "$TMP/$key.json" 2> "$TMP/$key.err"
  socialfree_classify "$key"
}

socialfree_hot() {   # $1=key $2=平台名（热榜与查询词无关）
  local key="$1" plat="$2"
  if [ ! -f "$SOCIALFREE" ]; then
    echo "not-configured" > "$TMP/skip.$key"
    echo "scripts/socialfree.py 缺失，本路已跳过。" > "$TMP/$key.txt"
    return 0
  fi
  timeout --foreground 30 python3 "$SOCIALFREE" hot "$plat" --limit 8 > "$TMP/$key.json" 2> "$TMP/$key.err"
  socialfree_classify "$key"
}

f_weibo() { socialfree_search weibo weibo "$ZHQ"; }
f_douyin() { socialfree_search douyin douyin "$ZHQ"; }
f_kuaishou() { socialfree_search kuaishou kuaishou "$ZHQ"; }
f_wechat() { socialfree_search wechat wechat "$ZHQ"; }
f_wchannels() { socialfree_search wchannels wechat_channels "$ZHQ"; }
f_youtube() { socialfree_search youtube youtube "$ENQ"; }
f_reddit() { socialfree_search reddit reddit "$ENQ"; }
f_x() { socialfree_search x x "$ENQ"; }
f_tiktok() { socialfree_search tiktok tiktok "$ENQ"; }
f_linkedin() { socialfree_search linkedin linkedin "$ENQ"; }
f_instagram() { socialfree_search instagram instagram "$ENQ"; }
f_facebook() { socialfree_search facebook facebook "$ENQ"; }
f_threads() { socialfree_search threads threads "$ENQ"; }
f_weibohot() { socialfree_hot weibohot weibo; }
f_douyinhot() { socialfree_hot douyinhot douyin; }
f_kuaishouhot() { socialfree_hot kuaishouhot kuaishou; }

f_se() {     # StackExchange 排障
  # 中文 query（调用方没给 --en）打 SO 恒 0 命中：q 是全词 AND，中文词组在 SO 上
  # 几乎无索引。实测 8 天里 23 轮中文 query 送去 se，全部 0 命中 → 直接跳过省 15s。
  if [ "$ENCJK" = "1" ]; then
    echo "cjk" > "$TMP/skip.se"
    return 0
  fi
  # q 是全词 AND 匹配：长句/长中文会 0 命中 → 只取前 5 个词
  # shellcheck disable=SC2086
  set -- $ENQ
  SEQ="${1:-} ${2:-} ${3:-} ${4:-} ${5:-}"
  curl -s --compressed --max-time 15 -G "https://api.stackexchange.com/2.3/search/advanced" \
    --data-urlencode "order=desc" --data-urlencode "sort=relevance" \
    --data-urlencode "q=$SEQ" --data-urlencode "site=stackoverflow" \
    --data-urlencode "pagesize=5" -o "$TMP/se.json" -w '%{http_code}' > "$TMP/se.http" 2>/dev/null
}
f_hn() {     # HN 深技术讨论
  # 同 f_se：HN 只认英文，中文 query 恒 0 命中（实测 8 天 6 次空转）
  if [ "$ENCJK" = "1" ]; then
    echo "cjk" > "$TMP/skip.hn"
    return 0
  fi
  curl -s --max-time 12 -G "https://hn.algolia.com/api/v1/search" \
    --data-urlencode "query=$ENQ" --data-urlencode "hitsPerPage=5" -o "$TMP/hn.json" -w '%{http_code}' > "$TMP/hn.http" 2>/dev/null
}
f_jj() {     # 掘金 中文技术长尾
  curl -s --max-time 12 -H 'Content-Type: application/json' -X POST \
    "https://api.juejin.cn/search_api/v1/search" \
    -d "{\"key_word\":\"$(json_esc "$ZHQ")\",\"id_type\":0,\"cursor\":\"0\",\"limit\":5,\"search_type\":0}" \
    -o "$TMP/jj.json" -w '%{http_code}' > "$TMP/jj.http" 2>/dev/null
}
f_oalex() {  # OpenAlex 学术
  curl -s --max-time 12 -G "https://api.openalex.org/works" \
    --data-urlencode "search=$ENQ" --data-urlencode "per-page=5" \
    --data-urlencode 'mailto=d-reach@local' -o "$TMP/oalex.json" -w '%{http_code}' > "$TMP/oalex.http" 2>/dev/null
}
f_crossref() { # DOI 权威元数据（⚠️ 中文 query 会跑偏 → CJK 时跳过）
  if [ "$ENCJK" = "1" ]; then
    echo "cjk" > "$TMP/skip.crossref"
    return 0
  fi
  curl -s --max-time 12 -G "https://api.crossref.org/works" \
    --data-urlencode "query=$ENQ" --data-urlencode "rows=5" \
    --data-urlencode 'select=title,DOI,URL,published' -o "$TMP/crossref.json" -w '%{http_code}' > "$TMP/crossref.http" 2>/dev/null
}
f_segfault() { # SegmentFault 中文技术长尾（-L 跟跳转；博客园已废弃）
  # 实测同站响应 2.3–11.4s 波动（q=rust 2.8s，q="rust tokio" 11.4s），
  # 14s 上限在并发时会被掐掉，放宽到 20s 让它跑完。
  curl -sL --compressed --max-time 20 -A "$UA" -G "https://segmentfault.com/search" \
    --data-urlencode "q=$ZHQ" -o "$TMP/segfault.html" -w '%{http_code}' > "$TMP/segfault.http" 2>/dev/null
}
f_fcdev() {  # Firecrawl Developer Index（70M+ 一手源）
  # 有 key 走 key：keyless 是 IP 级免费额度，耗尽后 429 要等十几小时（实测 retry_after 40699s）
  # 没 key 才落 keyless 免费档，仍能跑但随时可能被限
  _fck=$(sh "$DIR/load_key.sh" FIRECRAWL_API_KEY https://firecrawl.dev 2>/dev/null) || _fck=""
  if [ -n "$_fck" ]; then
    gate firecrawl || return 0
    curl -s --max-time 18 -G "https://api.firecrawl.dev/v2/search/developer" -H "Authorization: Bearer $_fck" \
      --data-urlencode "query=$ENQ" --data-urlencode "k=5" -o "$TMP/fcdev.json" -w '%{http_code}' > "$TMP/fcdev.http" 2>/dev/null
    [ "$(cat "$TMP/fcdev.http" 2>/dev/null)" = "200" ] && charge firecrawl
  else
    curl -s --max-time 18 -G "https://api.firecrawl.dev/v2/search/developer" \
      --data-urlencode "query=$ENQ" --data-urlencode "k=5" -o "$TMP/fcdev.json" -w '%{http_code}' > "$TMP/fcdev.http" 2>/dev/null
  fi
}
f_qianfan() { # 百度千帆：生成式综合答案（非来源链接！）
  [ -f "$QIANFAN" ] || { echo "not-configured" > "$TMP/skip.qianfan"; echo "千帆搜索脚本缺失；本轮按未配置跳过，不计为渠道故障。" > "$TMP/qianfan.txt"; return 0; }
  timeout --foreground 30 python3 "$QIANFAN" search "$ZHQ" > "$TMP/qianfan.raw" 2> "$TMP/qianfan.err"
  _qrc=$?
  sed -e '/^--- 配额状态 ---/,$d' -e '/^\[调度\]/d' "$TMP/qianfan.raw" > "$TMP/qianfan.txt" 2>/dev/null
  # 千帆报错时绝不能把错误文本当「AI 答案」渲染：报错、空输出、或 stderr 有内容 → 标 err
  if [ "$_qrc" != "0" ] || [ ! -s "$TMP/qianfan.txt" ] || [ -s "$TMP/qianfan.err" ]; then
    echo "err" > "$TMP/skip.qianfan"
    head -c 300 "$TMP/qianfan.err" >> "$TMP/qianfan.txt" 2>/dev/null
  fi
  # 免费额度降到 ≤20% 时 smart_search.py 会自动切备用 API，此时它吐的是裸 JSON
  # （[⚠️ 自动跳过] ... 加一个 JSON 数组）。直接渲染就是把 JSON 当答案塞给用户。
  # 识别出来转成正常条目，并标明这是降档结果而不是 AI 摘要。
  if grep -qE '^\[\s*$' "$TMP/qianfan.txt" 2>/dev/null; then
    python3 - "$TMP/qianfan.txt" > "$TMP/qianfan.md" <<'PYQ'
import json, re, sys
raw = open(sys.argv[1], encoding="utf-8", errors="replace").read()
m = re.search(r"\[\s*\{.*\}\s*\]", raw, re.S)
rows = []
if m:
    try:
        rows = json.loads(m.group(0))
    except Exception:
        rows = []
if not rows:
    print(raw.strip()[:600])
else:
    out = []
    for r in rows[:8]:
        t = (r.get("title") or "").strip()
        u = (r.get("url") or "").strip()
        d = (r.get("date") or "").strip()[:10]
        if not t:
            continue
        meta = " · ".join(x for x in (d, "百度降档结果") if x)
        out.append(f"- [{t}]({u}) — {meta}" if u else f"- {t} — {meta}")
    print("\n".join(out))
PYQ
    mv "$TMP/qianfan.md" "$TMP/qianfan.txt"
  fi
}

f_tf() {   # TinyFish Search（官方 hosted MCP，$0/次；JSON-RPC tools/call search）
  gate tinyfish || return 0
  TF_KEY="$TF_KEY" timeout --foreground 25 python3 - "$ENQ" > "$TMP/tf.json" 2>"$TMP/tf.err" <<'PYEOF'
import json, os, sys, threading, time, urllib.request

q = sys.argv[1]
key = os.environ["TF_KEY"]
URL = "https://agent.tinyfish.ai/mcp"
deadline = time.monotonic() + 22.0

def rpc(payload, session=None):
    rem = deadline - time.monotonic()
    if rem <= 0:
        raise TimeoutError("TinyFish MCP 总超时（22s）")
    h = {"Content-Type": "application/json", "Accept": "application/json, text/event-stream",
         "X-API-Key": key}
    if session:
        h["Mcp-Session-Id"] = session
    req = urllib.request.Request(URL, data=json.dumps(payload).encode(), headers=h)
    with urllib.request.urlopen(req, timeout=max(1.0, min(15.0, rem))) as r:
        # hosted 强制：initialize 响应头下发 mcp-session-id，后续请求必须回带
        return r.headers.get("mcp-session-id"), r.read().decode("utf-8", "replace")

sid, _ = rpc({"jsonrpc": "2.0", "id": 1, "method": "initialize",
     "params": {"protocolVersion": "2025-03-26", "capabilities": {},
                "clientInfo": {"name": "d-reach-fanout", "version": "1.0"}}})
# notifications/initialized 是单向通知，tools/call 不依赖它被确认；后台发，省掉一次完整 RTT（本机 ~0.5s）。
threading.Thread(target=rpc, args=({"jsonrpc": "2.0", "method": "notifications/initialized"}, sid), daemon=True).start()
sys.stdout.write(rpc({"jsonrpc": "2.0", "id": 2, "method": "tools/call",
     "params": {"name": "search",
                "arguments": {"query": q,
                              "purpose": "d-reach parallel multi-channel web fanout"}}}, sid)[1])
PYEOF
}

# ---------- deep 追加通道 ----------
f_langsearch() {
  gate langsearch || return 0
  curl -s --max-time 30 -X POST "https://api.langsearch.com/v1/web-search" \
    -H "Authorization: Bearer $LS_KEY" -H 'Content-Type: application/json' \
    -d "$( _f=""; case "$RECENCY" in day) _f=oneDay;; week) _f=oneWeek;; month) _f=oneMonth;; year) _f=oneYear;; esac
      if [ -n "$_f" ]; then printf '{"query":"%s","count":20,"freshness":"%s"}' "$(json_esc "$ENQ")" "$_f"; else printf '{"query":"%s","count":20}' "$(json_esc "$ENQ")"; fi )" \
    -o "$TMP/langsearch.json" -w '%{http_code}' > "$TMP/langsearch.http" 2>/dev/null
  [ "$(cat "$TMP/langsearch.http" 2>/dev/null)" = "200" ] && charge langsearch
}
f_exa() {
  gate exa || return 0
  curl -s --max-time 20 -X POST "https://api.exa.ai/search" \
    -H "x-api-key: $EXA_KEY" -H 'Content-Type: application/json' \
    -d "$(python3 -c 'import json,os,sys
from datetime import datetime,timedelta,timezone
b={"query":sys.argv[1],"numResults":10}
days={"day":1,"week":7,"month":30,"year":365}.get(os.environ.get("D_REACH_RECENCY",""))
if days: b["startPublishedDate"]=(datetime.now(timezone.utc)-timedelta(days=days)).strftime("%Y-%m-%dT%H:%M:%S.000Z")
inc=json.loads(os.environ.get("D_REACH_INC_JSON") or "[]"); exc=json.loads(os.environ.get("D_REACH_EXC_JSON") or "[]")
if inc: b["includeDomains"]=inc
if exc: b["excludeDomains"]=exc
print(json.dumps(b))' "$ENQ")" \
    -o "$TMP/exa.json" -w '%{http_code}' > "$TMP/exa.http" 2>/dev/null
  [ "$(cat "$TMP/exa.http" 2>/dev/null)" = "200" ] && charge exa
}
f_fcres() {
  gate fcres || return 0
  curl -s --max-time 20 -H "Authorization: Bearer $FC_KEY" -G \
    "https://api.firecrawl.dev/v2/search/research/papers" \
    --data-urlencode "query=$ENQ" --data-urlencode "k=5" \
    -o "$TMP/fcres.json" -w '%{http_code}' > "$TMP/fcres.http" 2>/dev/null
}
f_serper() {
  gate serper || return 0
  curl -s --max-time 20 -X POST "https://google.serper.dev/search" \
    -H "X-API-KEY: $SP_KEY" -H 'Content-Type: application/json' \
    -d "$( _gl=us _hl=en; has_cjk "$Q" && { _gl=cn; _hl=zh-cn; }
      if [ -n "$_TBS" ]; then printf '{"q":"%s","num":10,"gl":"%s","hl":"%s","tbs":"%s"}' "$(json_esc "$Q")" "$_gl" "$_hl" "$_TBS"; else printf '{"q":"%s","num":10,"gl":"%s","hl":"%s"}' "$(json_esc "$Q")" "$_gl" "$_hl"; fi )" \
    -o "$TMP/serper.json" -w '%{http_code}' > "$TMP/serper.http" 2>/dev/null
  [ "$(cat "$TMP/serper.http" 2>/dev/null)" = "200" ] && charge serper
}
f_tavily() {   # Tavily keyless：无账号无 key，结果带 1400 字级正文摘录
  # 免费档按 IP 限速（官方称约 30 次/IP 后 429 hourly_cap_reached），不记账。
  # 与 serper 的区别：serper 只给标题+两行 snippet，它给整段正文，中文 query 实测 5/5 命中。
  curl -s --max-time 20 -X POST "https://api.tavily.com/search" \
    -H 'Content-Type: application/json' -H 'X-Tavily-Access-Mode: keyless' \
    -d "$( _b="{\"query\":\"$(json_esc "$ENQ")\",\"max_results\":8"
      case "$RECENCY" in day|week|month|year) _b="$_b,\"time_range\":\"$RECENCY\"" ;; esac
      [ -n "$D_REACH_INC_JSON" ] && [ "$D_REACH_INC_JSON" != "[]" ] && _b="$_b,\"include_domains\":$D_REACH_INC_JSON"
      [ -n "$D_REACH_EXC_JSON" ] && [ "$D_REACH_EXC_JSON" != "[]" ] && _b="$_b,\"exclude_domains\":$D_REACH_EXC_JSON"
      printf '%s}' "$_b" )" \
    -o "$TMP/tavily.json" -w '%{http_code}' > "$TMP/tavily.http" 2>/dev/null
}
f_parallel() {   # Parallel 免费 MCP（web_search）：无 key 无账号，结果带 excerpts + 发布日期
  # 握手 3 步、每步 40s 上限，卡住时会把整轮拖到 2 分钟（2026-12-04 实测 126s）→ 外层统一 25s 封顶
  # 走 MCP 握手（initialize → notifications/initialized → tools/call），交给 mcp_call.py。
  D_REACH_MCP_BUDGET=22 timeout --foreground 25 python3 "$DIR/mcp_call.py" https://mcp.parallel.ai/mcp web_search \
    "$( _q=$(json_esc "$ENQ"); printf '{"objective":"%s","search_queries":["%s"]}' "$_q" "$_q" )" \
    > "$TMP/parallel.json" 2>/dev/null
  # 失败时脚本打 MCP_ERROR 行（不是 JSON），标 skip 而不是让解析器报「无响应」
  if [ "$(head -c 11 "$TMP/parallel.json" 2>/dev/null)" = "MCP_ERROR: " ]; then
    head -c 300 "$TMP/parallel.json" > "$TMP/skip.parallel"
    : > "$TMP/parallel.json"
  fi
}
f_youcom() {   # You.com 官方 Search API（X-API-Key），免费档 100 次/天
  # 2026-12-04 改：免 Key MCP（?profile=free）实测握手每次都要 40 秒以上、英文查询 100% 超时，
  # 官方 REST 端点 2 秒就回，所以换成带 key 的 REST。没配 key 时退回旧的 MCP 档。
  _yck=$(sh "$DIR/load_key.sh" YOU_API_KEY https://you.com/platform 2>/dev/null) || _yck=""
  if [ -n "$_yck" ]; then
    gate youcom || return 0
    curl -s --max-time 15 -G "https://api.you.com/v1/search" -H "X-API-Key: $_yck" \
      --data-urlencode "query=$ENQ" --data-urlencode "count=6" \
      -o "$TMP/youcom.json" -w '%{http_code}' > "$TMP/youcom.http" 2>/dev/null
    [ "$(cat "$TMP/youcom.http" 2>/dev/null)" = "200" ] && charge youcom
    return
  fi
  # 免 Key MCP 兜底：网关会 403 掉 Python-urllib 默认 UA，mcp_call.py 里已固定 d-reach/1.0。
  D_REACH_MCP_BUDGET=22 timeout --foreground 25 python3 "$DIR/mcp_call.py" "https://api.you.com/mcp?profile=free" you-search \
    "$(printf '{"query":"%s","count":6}' "$(json_esc "$ENQ")")" \
    > "$TMP/youcom.json" 2>/dev/null
  if [ "$(head -c 11 "$TMP/youcom.json" 2>/dev/null)" = "MCP_ERROR: " ]; then
    head -c 300 "$TMP/youcom.json" > "$TMP/skip.youcom"
    : > "$TMP/youcom.json"
  fi
}
f_anysearch() {   # AnySearch：1000 次/天免费，20+ 垂直领域（法律/医疗/金融专库）
  # 带 key 与匿名共享同一个 daily free quota，但带 key 不按 IP 算 —— 共享出口 IP 更稳。
  # zone 按 query 语言自动切 cn / intl。
  _ask=$(sh "$DIR/load_key.sh" ANYSEARCH_API_KEY https://anysearch.com 2>/dev/null) || _ask=""
  _az=cn; has_cjk "$Q" || _az=intl
  _abody=$(printf '{"query":"%s","max_results":6,"zone":"%s"}' "$(json_esc "$Q")" "$_az")
  if [ -n "$_ask" ]; then
    curl -s --max-time 22 -X POST "https://api.anysearch.com/v1/search" \
      -H "Authorization: Bearer $_ask" -H 'Content-Type: application/json' \
      -d "$_abody" -o "$TMP/anysearch.json" -w '%{http_code}' > "$TMP/anysearch.http" 2>/dev/null
  else
    curl -s --max-time 22 -X POST "https://api.anysearch.com/v1/search" \
      -H 'Content-Type: application/json' \
      -d "$_abody" -o "$TMP/anysearch.json" -w '%{http_code}' > "$TMP/anysearch.http" 2>/dev/null
  fi
}
f_keenable() {   # Keenable：自有语义索引；有 key 走 /v1/search（每月 10 万次免费），无 key 走 /v1/search/public
  _kk=$(sh "$DIR/load_key.sh" KEENABLE_API_KEY https://keenable.ai 2>/dev/null) || _kk=""
  _klim=8; [ "$N_SET" = "1" ] && _klim="$N"
  [ "$_klim" -lt 1 ] && _klim=1; [ "$_klim" -gt 10 ] && _klim=10
  _kpa=""
  case "$RECENCY" in
    day) _kpa="1d" ;; week) _kpa="7d" ;; month) _kpa="30d" ;; year) _kpa="1y" ;;
  esac
  _kbody=$( _b="{\"query\":\"$(json_esc "$ENQ")\",\"mode\":\"pro\",\"max_results\":$_klim,\"snippet_max_length\":300"
    [ -n "$_kpa" ] && _b="$_b,\"published_after\":\"$_kpa\""
    [ -n "$D_REACH_EXC_JSON" ] && [ "$D_REACH_EXC_JSON" != "[]" ] && _b="$_b,\"exclude_domains\":$D_REACH_EXC_JSON"
    printf '%s}' "$_b" )
  if [ -n "$_kk" ]; then
    curl -s --max-time 20 -X POST "https://api.keenable.ai/v1/search" \
      -H "X-API-Key: $_kk" -H 'Content-Type: application/json' -d "$_kbody" \
      -o "$TMP/keenable.json" -w '%{http_code}' > "$TMP/keenable.http" 2>/dev/null
  else
    curl -s --max-time 20 -X POST "https://api.keenable.ai/v1/search/public" \
      -H 'X-Keenable-Title: d-reach' -H 'Content-Type: application/json' -d "$_kbody" \
      -o "$TMP/keenable.json" -w '%{http_code}' > "$TMP/keenable.http" 2>/dev/null
  fi
  # 402 insufficient_credits = 余额不足，不重试，按凭据类挂起
  [ "$(cat "$TMP/keenable.http" 2>/dev/null)" = "402" ] && echo "auth" > "$TMP/keenable.cls"
  return 0
}
f_zhihu() {   # 知乎开放平台站内搜索：需 ZHIHU_SEARCH_API_KEY（官方 API，非爬虫）
  # 返回标题/摘要/赞同数/评论数；免费额度按开放平台控制台发放规则。
  _zk=$(sh "$DIR/load_key.sh" ZHIHU_SEARCH_API_KEY https://developer.zhihu.com 2>/dev/null) || { echo "key" > "$TMP/skip.zhihu"; return 1; }
  curl -s --max-time 20 -G 'https://developer.zhihu.com/api/v1/content/zhihu_search' \
    --data-urlencode "Query=$ZHQ" -d "Count=8" \
    -H "Authorization: Bearer $_zk" \
    -H "X-Request-Timestamp: ${EPOCHSECONDS:-$(date +%s)}" \
    -o "$TMP/zhihu.json" -w '%{http_code}' > "$TMP/zhihu.http" 2>/dev/null
}
f_zhihuall() {   # 知乎开放平台全网搜索：5000 次/日限免，中文全网（权威分级），需 ZHIHU_SEARCH_API_KEY
  _zk=$(sh "$DIR/load_key.sh" ZHIHU_SEARCH_API_KEY https://developer.zhihu.com 2>/dev/null) || { echo "key" > "$TMP/skip.zhihuall"; return 1; }
  curl -s --max-time 20 -G 'https://developer.zhihu.com/api/v1/content/global_search' \
    --data-urlencode "Query=$ZHQ" -d 'Count=8' \
    -H "Authorization: Bearer $_zk" \
    -H "X-Request-Timestamp: ${EPOCHSECONDS:-$(date +%s)}" \
    -o "$TMP/zhihuall.json" -w '%{http_code}' > "$TMP/zhihuall.http" 2>/dev/null
}
f_zhihuhot() {   # 知乎热榜：全站热点，与查询词无关（100 次/日限免），deep 档或 --on 时跑
  _zk=$(sh "$DIR/load_key.sh" ZHIHU_SEARCH_API_KEY https://developer.zhihu.com 2>/dev/null) || { echo "key" > "$TMP/skip.zhihuhot"; return 1; }
  curl -s --max-time 15 -G 'https://developer.zhihu.com/api/v1/content/hot_list' \
    -d 'Limit=15' \
    -H "Authorization: Bearer $_zk" \
    -H "X-Request-Timestamp: ${EPOCHSECONDS:-$(date +%s)}" \
    -o "$TMP/zhihuhot.json" -w '%{http_code}' > "$TMP/zhihuhot.http" 2>/dev/null
}
f_zhida() {   # 知乎直答（OpenAI 兼容 /v1/chat/completions）：AI 摘要，非来源（100 次/日）
  _zk=$(sh "$DIR/load_key.sh" ZHIHU_SEARCH_API_KEY https://developer.zhihu.com 2>/dev/null) || { echo "key" > "$TMP/skip.zhida"; return 1; }
  _zbody=$(printf '{"model":"zhida-fast-1p5","messages":[{"role":"user","content":"%s"}],"stream":false}' "$(json_esc "$ZHQ")")
  curl -s --max-time 45 -X POST 'https://developer.zhihu.com/v1/chat/completions' \
    -H "Authorization: Bearer $_zk" \
    -H "X-Request-Timestamp: ${EPOCHSECONDS:-$(date +%s)}" \
    -H 'Content-Type: application/json' -d "$_zbody" \
    -o "$TMP/zhida.json" -w '%{http_code}' > "$TMP/zhida.http" 2>/dev/null
}
f_monid() {   # Monid 网关：默认 sft 免费社媒工具（$0，共享 200/天，29 个端点按 --monid-tool 选择）；显式 --paid/D_REACH_MONID_PAID=1 且未指定工具才走 search1api 付费（$0.001/次）
  gate monid || return 0
  _mlim=8; [ "$N_SET" = "1" ] && _mlim="$N"
  [ "$_mlim" -lt 1 ] && _mlim=1; [ "$_mlim" -gt 10 ] && _mlim=10
  if [ "${D_REACH_MONID_PAID:-0}" = "1" ] && [ -z "$MONID_TOOL" ]; then
    if has_cjk "$Q"; then _mlang="zh-CN"; else _mlang="en"; fi
    _mbody=$( _b="{\"provider\":\"search1api\",\"endpoint\":\"/search\",\"input\":{\"body\":{\"query\":\"$(json_esc "$Q")\",\"max_results\":$_mlim,\"language\":\"$_mlang\""
      case "$RECENCY" in day|week|month|year) _b="$_b,\"time_range\":\"$RECENCY\"" ;; esac
      [ -n "$D_REACH_INC_JSON" ] && [ "$D_REACH_INC_JSON" != "[]" ] && _b="$_b,\"include_sites\":$D_REACH_INC_JSON"
      [ -n "$D_REACH_EXC_JSON" ] && [ "$D_REACH_EXC_JSON" != "[]" ] && _b="$_b,\"exclude_sites\":$D_REACH_EXC_JSON"
      printf '%s}}}' "$_b" )
    printf 'paid' > "$TMP/monid.tool"
    _mcharge="monid"
  else
    # 免费 sft 端点：未指定 --monid-tool 时按 query/域名里的平台关键词选搜索端点（默认 reddit）；
    # 指定工具时由下面的映射决定目标字段，--monid-args JSON 覆盖/补充任意可选字段。
    _mbody=$(MONID_TOOL="$MONID_TOOL" MONID_Q="$Q" MONID_ENQ="$ENQ" MONID_RECENCY="$RECENCY" \
      MONID_DOMAINS="$DOMAINS" MONID_N="$N" MONID_N_SET="$N_SET" MONID_ARGS="$MONID_ARGS" \
      MONID_TOOLFILE="$TMP/monid.tool" python3 - <<'PYMON'
import json, os, re, sys

tool = os.environ.get("MONID_TOOL", "").strip()
q = os.environ.get("MONID_Q", "")
enq = os.environ.get("MONID_ENQ", "") or q
rec = os.environ.get("MONID_RECENCY", "")
doms = os.environ.get("MONID_DOMAINS", "")

if not tool:
    hint = (q + " " + doms).lower()
    if "tiktok" in hint:
        tool = "tiktok_search"
    elif "youtube" in hint or "youtu.be" in hint:
        tool = "youtube_search"
    elif "twitter" in hint or "x.com" in hint or " x " in hint:
        tool = "x_search"
    elif "linkedin" in hint:
        tool = "li_search"
    elif "reddit" in hint or "redd.it" in hint:
        tool = "reddit_search"
    else:
        tool = "reddit_search"

MAP = {
    "ig_profile": ("/free/instagram/profile", "handle", "target"),
    "ig_posts": ("/free/instagram/posts", "handle", "target"),
    "ig_reels": ("/free/instagram/reels", "handle", "target"),
    "ig_comments": ("/free/instagram/comments", "post", "target"),
    "li_search": ("/free/linkedin/search", "keywords", "search"),
    "li_enrich": ("/free/linkedin/enrich", "url", "target"),
    "people_enrich": ("/free/people/enrich", None, "target"),
    "people_search": ("/free/people/search-by-description", "description", "search"),
    "reddit_search": ("/free/reddit/search", "query", "search"),
    "reddit_subreddit": ("/free/reddit/subreddit-posts", "subreddit", "target"),
    "reddit_post": ("/free/reddit/post", "post", "target"),
    "reddit_comments": ("/free/reddit/comments", "post", "target"),
    "reddit_user": ("/free/reddit/user", "handle", "target"),
    "tiktok_search": ("/free/tiktok/search", "query", "search"),
    "tiktok_videos": ("/free/tiktok/videos", "handle", "target"),
    "tiktok_video": ("/free/tiktok/video", "video", "target"),
    "tiktok_comments": ("/free/tiktok/comments", "video", "target"),
    "tiktok_profile": ("/free/tiktok/profile", "handle", "target"),
    "tiktok_transcript": ("/free/tiktok/transcript", "video", "target"),
    "x_search": ("/free/x/search", "query", "search"),
    "x_profile": ("/free/x/profile", "handle", "target"),
    "x_replies": ("/free/x/replies", "post", "target"),
    "x_followers": ("/free/x/followers", "handle", "target"),
    "youtube_search": ("/free/youtube/search", "query", "search"),
    "youtube_video": ("/free/youtube/video", "video", "target"),
    "youtube_comments": ("/free/youtube/comments", "video", "target"),
    "youtube_channel": ("/free/youtube/channel", "channel", "target"),
    "youtube_channel_videos": ("/free/youtube/channel-videos", "channel", "target"),
    "youtube_transcript": ("/free/youtube/transcript", "video", "target"),
}
MAXLIM = {
    "ig_posts": 36, "ig_reels": 12, "ig_comments": 50,
    "li_search": 10, "people_search": 10,
    "reddit_search": 25, "reddit_subreddit": 25, "reddit_comments": 25,
    "tiktok_search": 20, "tiktok_videos": 10, "tiktok_comments": 20,
    "x_search": 10, "x_replies": 50, "x_followers": 50,
    "youtube_search": 10, "youtube_comments": 20, "youtube_channel_videos": 10,
}
if tool not in MAP:
    sys.stderr.write(f"unknown monid tool: {tool}\n")
    sys.exit(2)
ep, field, qkind = MAP[tool]
body = {}
if tool == "people_enrich":
    if re.match(r"https?://", q) or "linkedin.com/" in q:
        body["url"] = q
    else:
        parts = q.split()
        if len(parts) >= 3 and "." in parts[-1]:
            body["companyDomain"] = parts[-1]
            body["firstName"] = parts[0]
            body["lastName"] = " ".join(parts[1:-1])
        elif len(parts) >= 2 and "." in parts[-1]:
            body["companyDomain"] = parts[-1]
            body["firstName"] = parts[0]
        else:
            body["url"] = q
elif field:
    body[field] = enq if qkind == "search" else q

if tool in MAXLIM:
    try:
        n = int(os.environ.get("MONID_N") or "8")
    except ValueError:
        n = 8
    if os.environ.get("MONID_N_SET") != "1":
        n = 8
    n = max(1, min(n, MAXLIM[tool]))
    body["limit"] = n

if rec and tool in ("reddit_search", "reddit_subreddit", "tiktok_search"):
    if tool.startswith("reddit"):
        m = {"day": "yesterday", "week": "this-week", "month": "this-month", "year": "this-year"}
        if tool == "reddit_subreddit":
            body["sort"] = "top"
    else:
        m = {"day": "yesterday", "week": "this-week", "month": "this-month", "year": "last-6-months"}
    if rec in m:
        body["postedWithin"] = m[rec]

raw = os.environ.get("MONID_ARGS", "").strip()
if raw:
    try:
        extra = json.loads(raw)
    except Exception:
        sys.stderr.write("bad --monid-args json\n")
        sys.exit(2)
    if not isinstance(extra, dict):
        sys.stderr.write("--monid-args must be object\n")
        sys.exit(2)
    if tool == "people_enrich" and any(k in extra for k in ("url", "firstName", "lastName", "companyDomain")):
        body.pop("url", None)
    body.update(extra)

with open(os.environ["MONID_TOOLFILE"], "w") as f:
    f.write(tool)
sys.stdout.write(json.dumps({"provider": "sft", "endpoint": ep, "input": {"body": body}}, ensure_ascii=False, separators=(",", ":")))
PYMON
) || { echo "0" > "$TMP/monid.http"; return 0; }
    _mcharge="monid_free"
  fi
  _mcode=$(curl -s --max-time 30 -X POST "https://api.monid.ai/v1/run" \
    -H "Authorization: Bearer $MONID_KEY" -H 'Content-Type: application/json' -d "$_mbody" \
    -o "$TMP/monid.json" -w '%{http_code}' 2>/dev/null)
  # 慢端点（instagram posts/reels、people_search 等）会先返回 status=RUNNING + runId，
  # 轮询 GET /v1/runs/:runId 直到终态（最长约 110s，仍在 fanout 200s 超时内）。
  if [ "$_mcode" = "200" ] || [ "$_mcode" = "202" ]; then
    _ms=""; _mrid=""
    IFS='|' read -r _ms _mrid <<EOF || true
$(python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[1]))
 print(str(d.get("status") or "").upper()+"|"+str(d.get("runId") or ""))
except Exception:
 print("|")' "$TMP/monid.json" 2>/dev/null)
EOF
    if [ -n "$_mrid" ] && [ "$_ms" != "COMPLETED" ]; then
      _mpoll=0
      while [ "$_mpoll" -lt 55 ]; do
        case "$_ms" in COMPLETED|FAILED|BLOCKED|STOPPED|TIMED_OUT|CANCELLED) break ;; esac
        sleep 2
        _mcode=$(curl -s --max-time 20 -H "Authorization: Bearer $MONID_KEY" \
          "https://api.monid.ai/v1/runs/$_mrid" -o "$TMP/monid.json" -w '%{http_code}' 2>/dev/null)
        [ "$_mcode" != "200" ] && break
        _ms2=""; _mrid2=""
        IFS='|' read -r _ms2 _mrid2 <<EOF || true
$(python3 -c 'import json,sys
try:
 d=json.load(open(sys.argv[1]))
 print(str(d.get("status") or "").upper()+"|"+str(d.get("runId") or ""))
except Exception:
 print("|")' "$TMP/monid.json" 2>/dev/null)
EOF
        _ms="$_ms2"; [ -n "$_mrid2" ] && _mrid="$_mrid2"
        _mpoll=$((_mpoll+1))
      done
    fi
  fi
  echo "$_mcode" > "$TMP/monid.http"
  # 401/402/403 = 凭据或余额问题，不重试，按凭据类挂起
  case "$_mcode" in 401|402|403) echo "auth" > "$TMP/monid.cls" ;; esac
  [ "$_mcode" = "200" ] && charge "$_mcharge"
  return 0
}
f_brave() {   # Brave Search API：自有索引（不经 Google/Bing），每月 $5 免费 credits ≈ 1000 次
  gate brave || return 0
  _bk=$(sh "$DIR/load_key.sh" BRAVE_API_KEY https://api-dashboard.search.brave.com/app/keys 2>/dev/null) || { echo "key" > "$TMP/skip.brave"; return 1; }
  local _bfresh=()
  case "$RECENCY" in
    day) _bfresh=(-d "freshness=pd") ;; week) _bfresh=(-d "freshness=pw") ;;
    month) _bfresh=(-d "freshness=pm") ;; year) _bfresh=(-d "freshness=py") ;;
  esac
  curl -s --max-time 20 -G 'https://api.search.brave.com/res/v1/web/search' \
    --data-urlencode "q=$Q" -d 'count=8' -d 'safesearch=moderate' ${_bfresh[@]+"${_bfresh[@]}"} \
    -H "X-Subscription-Token: $_bk" -H 'Accept: application/json' \
    -o "$TMP/brave.json" -w '%{http_code}' > "$TMP/brave.http" 2>/dev/null
  [ "$(cat "$TMP/brave.http" 2>/dev/null)" = "200" ] && charge brave
}
f_fcs() {   # Firecrawl v2 Search：全站搜索，结果质量高（GitHub issue/官方文档/论文都能中）
  local fcs_limit=8 fcs_estimate actual_credits curl_rc=0
  [ "$N_SET" = "1" ] && fcs_limit="$N"
  [ "$fcs_limit" -lt 1 ] && fcs_limit=1
  [ "$fcs_limit" -gt 100 ] && fcs_limit=100
  # Search costs 2 credits per 10 requested results (rounded up); charge actual creditsUsed below.
  fcs_estimate=$((2 * ((fcs_limit + 9) / 10)))
  gate firecrawl_search "$fcs_estimate" || return 0
  curl -sS --max-time 25 -X POST "https://api.firecrawl.dev/v2/search" \
    -H "Authorization: Bearer $FC_KEY" -H 'Content-Type: application/json' \
    -d "$(printf '{"query":"%s","limit":%d}' "$(json_esc "$ENQ")" "$fcs_limit")" \
    -o "$TMP/fcs.json" -w '%{http_code}' > "$TMP/fcs.http" 2> "$TMP/fcs.err" || curl_rc=$?
  printf '%s' "$curl_rc" > "$TMP/fcs.rc"
  if [ "$(cat "$TMP/fcs.http" 2>/dev/null)" = "200" ]; then
    actual_credits=$(python3 - "$TMP/fcs.json" "$fcs_estimate" <<'PY'
import json, sys
credits = int(sys.argv[2])
try:
    response = json.load(open(sys.argv[1], encoding="utf-8"))
    value = response.get("creditsUsed") if isinstance(response, dict) else None
    if type(value) is int and value > 0:
        credits = value
except Exception:
    pass
print(credits)
PY
)
    charge firecrawl "$actual_credits"
  fi
}
f_wiki() {   # Wikipedia REST summary：概念/人物/术语/地名，0.7s、完全免费、无限量
  gate wiki || return 0
  local _wt0=$SECONDS
  # 「紫砂壶是什么」这种疑问句直接搜 opensearch 会返回空数组（没有条目叫这个名字），
  # 要先剥掉疑问词再搜，否则回退成整个 query 去取 summary 必然 404
  STRIP='import re,sys
q=sys.argv[1]
q=re.sub(r"(是什么|是谁|什么是|的定义是什么|的定义|的原理是什么|的原理|的历史|的由来|怎么用|如何使用|有什么用|介绍一下|是什么意思)[？?。，,]*$","",q.strip())
q=re.sub(r"^(什么是|介绍一下|讲讲)", "", q)
print(q.strip() or sys.argv[1])'
  BASEQ=$(python3 -c "$STRIP" "$ZHQ" 2>/dev/null || echo "$ZHQ")
  os_search() {
    curl -s --max-time 8 -A "d-reach/1.0 (+https://github.com/DuanZGit/D-reach)" -G \
      "https://zh.wikipedia.org/w/api.php" \
      --data-urlencode "action=opensearch" --data-urlencode "search=$1" \
      --data-urlencode "limit=1" --data-urlencode "format=json" \
      | python3 -c 'import json,sys
try:
    d=json.load(sys.stdin); print(d[1][0] if d[1] else "")
except Exception: print("")' 2>/dev/null
  }
  # 多词 query（「杭州 西湖 门票」）opensearch 常返空；再用 list=search 兜底取首条标题。
  # 两轮都空说明维基确实没有对应条目 —— 此时记 0 命中，不能留 404（会被误判成通道故障）。
  ls_search() {
    curl -s --max-time 8 -A "d-reach/1.0 (+https://github.com/DuanZGit/D-reach)" -G \
      "https://zh.wikipedia.org/w/api.php" \
      --data-urlencode "action=query" --data-urlencode "list=search" \
      --data-urlencode "srsearch=$1" --data-urlencode "srlimit=1" \
      --data-urlencode "format=json" \
      | python3 -c 'import json,sys
try:
    d=json.load(sys.stdin); s=(d.get("query") or {}).get("search") or []; print(s[0]["title"] if s else "")
except Exception: print("")' 2>/dev/null
  }
  TITLE=$(os_search "$ZHQ")
  [ -z "$TITLE" ] && [ $((SECONDS - _wt0)) -lt 20 ] && TITLE=$(os_search "$BASEQ")
  [ -z "$TITLE" ] && [ $((SECONDS - _wt0)) -lt 20 ] && TITLE=$(ls_search "$BASEQ")
  [ -z "$TITLE" ] && [ $((SECONDS - _wt0)) -lt 20 ] && TITLE=$(ls_search "$ZHQ")
  if [ -z "$TITLE" ]; then
    printf '{"type":"none"}' > "$TMP/wiki.json"
    printf '200' > "$TMP/wiki.http"
    return 0
  fi
  # REST summary 端点自己会跟随繁简重定向（/w/api.php?redirects=1 对中文维基的繁简重定向不生效，
  # 「紫砂壶」会拿到「簡繁重定向」那段说明文字而不是正文）
  ENC=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1].replace(" ","_")))' "$TITLE" 2>/dev/null)
  curl -s --max-time 8 -A "d-reach/1.0 (+https://github.com/DuanZGit/D-reach)" "https://zh.wikipedia.org/api/rest_v1/page/summary/$ENC" \
    -o "$TMP/wiki.json" -w '%{http_code}' > "$TMP/wiki.http" 2>/dev/null

  # 中文条目常常只有一句话（实测「小米手环」64 字符、「RAG」174 字符，
  # 而英文同条目 689 字符）。内容太短就用英文 query 再查一遍英文维基，取长的那个。
  ZH_LEN=$(python3 -c 'import json,sys
try: print(len(json.load(open(sys.argv[1])).get("extract") or ""))
except Exception: print(0)' "$TMP/wiki.json" 2>/dev/null || echo 0)
  if [ "${ZH_LEN:-0}" -lt 300 ] && [ -n "$ENQ" ] && [ "$ENQ" != "$ZHQ" ] && [ $((SECONDS - _wt0)) -lt 20 ]; then
    EN_TITLE=$(curl -s --max-time 8 -A "d-reach/1.0 (+https://github.com/DuanZGit/D-reach)" -G \
      "https://en.wikipedia.org/w/api.php" \
      --data-urlencode "action=query" --data-urlencode "list=search" \
      --data-urlencode "srsearch=$ENQ" --data-urlencode "srlimit=1" \
      --data-urlencode "format=json" \
      | python3 -c 'import json,sys
try:
    d=json.load(sys.stdin); s=(d.get("query") or {}).get("search") or []; print(s[0]["title"] if s else "")
except Exception: print("")' 2>/dev/null)
    if [ -n "$EN_TITLE" ] && [ $((SECONDS - _wt0)) -lt 20 ]; then
      EN_ENC=$(python3 -c 'import sys,urllib.parse;print(urllib.parse.quote(sys.argv[1].replace(" ","_")))' "$EN_TITLE" 2>/dev/null)
      curl -s --max-time 8 -A "d-reach/1.0 (+https://github.com/DuanZGit/D-reach)" \
        "https://en.wikipedia.org/api/rest_v1/page/summary/$EN_ENC" -o "$TMP/wiki_en.json" 2>/dev/null
      python3 - "$TMP/wiki.json" "$TMP/wiki_en.json" <<'PYPICK'
import json, sys
zh_f, en_f = sys.argv[1], sys.argv[2]
def load(f):
    try: return json.load(open(f))
    except Exception: return {}
zh, en = load(zh_f), load(en_f)
if len(en.get("extract") or "") > len(zh.get("extract") or ""):
    json.dump(en, open(zh_f, "w"))
    print("en", file=sys.stderr)
else:
    print("zh", file=sys.stderr)
PYPICK
    fi
  fi
}
# 已退役通道（2026-09-25 实测，别往回加）：
#   · V2EX /search?q= —— 302 → /go/search，返回「搜索引擎技术研究」节点帖子，与 query 无关
#     （会给假结果；假结果比无响应更毒，故整路移除）
#   · 博客园 zzk.cnblogs.com —— 302→zzkx 后返回 5.7KB 壳页、0 结果
#   中文社区长尾现在靠 掘金 + SegmentFault + 知乎开放平台 API；cn.bing 已投毒。

# ---------- 并发发射 ----------
launch() {   # $1 = 函数名；失败不拖垮整体
  fn="$1"; key="${fn#f_}"
  want "$key" || return 0
  if [ "$key" = "qianfan" ] && [ ! -f "$QIANFAN" ]; then
    echo "not-configured" > "$TMP/skip.qianfan"
    echo "千帆搜索脚本缺失；本轮按未配置跳过，不计为渠道故障。" > "$TMP/qianfan.txt"
    return 0
  fi
  if [ "$key" = "bili" ] && ! command -v bilibili >/dev/null 2>&1; then
    echo "not-configured" > "$TMP/skip.bili"
    echo "bilibili CLI 未安装；本轮按未配置跳过，不计为渠道故障。" > "$TMP/bili.txt"
    return 0
  fi
  # 健康状态：连续失败 ≥3 次的路默认不再发请求（除非 --force 或 --on 显式点名）
  if [ "$FORCE" != "1" ] && [ -z "$ON" ]; then
    case " $HEALTH_BAD " in
      *" $key "*) echo "health" > "$TMP/skip.$key"; return 0 ;;
    esac
  fi
  case "$BILINGUAL" in
    *" $key "*)
      if [ "$DUAL" = "1" ]; then
        # 通用网页通道：中文版、英文版各打一次，各写各的子目录，渲染时合并
        ( TMP="$TMP/zh"; Q="$ZHQ"; ENQ="$ZHQ"; _run_chan "$key:zh" "$fn" ) &
        if [ "$key" = "brave" ]; then
          # Brave 免费套餐限制 1 QPS：英文子进程错峰 1.1s 避免并发撞 429
          ( sleep 1.1; TMP="$TMP/en"; Q="$ENQ"; _run_chan "$key:en" "$fn" ) &
        else
          ( TMP="$TMP/en"; Q="$ENQ"; _run_chan "$key:en" "$fn" ) &
        fi
        return 0
      fi ;;
  esac
  ( _run_chan "$key" "$fn" ) &
}
# 本轮起始时间必须在 launch 之前确定（调用方已给就沿用，比如插件那边能算得更准）
[ -n "${D_REACH_T0:-}" ] || D_REACH_T0=${EPOCHSECONDS:-$(date +%s)}
export D_REACH_T0
if [ -n "$_T_START" ]; then _now_ms; _timing startup $((_NOW - _T_START)); fi
for fn in f_se f_hn f_jj f_zhihu f_zhihuall f_zhihuhot f_zhida f_oalex f_crossref f_segfault f_fcdev f_gh f_qianfan f_tf f_serper f_fcs f_wiki f_tavily f_parallel f_youcom f_anysearch f_keenable f_brave f_xhs f_bili; do launch "$fn"; done
# --on 显式点名时也要跑 deep 档通道，否则 deep 通道的结果会丢掉
if [ "$DEEP" = 1 ] || [ -n "$ON" ]; then
  for fn in f_langsearch f_exa f_fcres f_weibo f_douyin f_kuaishou f_wechat f_wchannels f_youtube f_reddit f_x f_tiktok f_linkedin f_instagram f_facebook f_threads f_weibohot f_douyinhot f_kuaishouhot f_monid; do launch "$fn"; done
fi
wait_stragglers() {
  # 慢尾巴软超时：等第一路返回后，其余还在跑的路再给 D_REACH_STRAGGLER_GRACE 秒（默认 15）。
  # 还超时的那几路就放弃（本轮记为超时，下轮照常重跑，不会长期判死）。
  # 正常路径几乎零开销：先 wait -n 拿第一路，再普通 wait 收尾；只有一个守护进程。
  local grace="${D_REACH_STRAGGLER_GRACE:-15}"
  case "$grace" in ''|*[!0-9]*) grace=15 ;; esac
  if [ "$grace" = "0" ]; then wait; return 0; fi
  wait -n 2>/dev/null || true      # 第一路返回（同时也 reap 了它）
  local -a rest=()
  mapfile -t rest < <(jobs -rp 2>/dev/null)
  if [ "${#rest[@]}" -eq 0 ]; then wait; return 0; fi
  # 守护进程不能继承 stdout/stderr：否则调用方读管道要等它退出，等于白等满 grace
  ( sleep "$grace"; for p in "${rest[@]}"; do kill "$p" 2>/dev/null; done ) >/dev/null 2>&1 &
  local wd=$!
  # 只等剩下的通道，不能裸 wait（会连守护进程一起等满 grace）
  wait "${rest[@]}" 2>/dev/null || true
  kill "$wd" 2>/dev/null || true
  wait "$wd" 2>/dev/null || true
}

_wait_t0=""; if [ -n "$_T_START" ]; then _now_ms; _wait_t0=$_NOW; fi
wait_stragglers
if [ -n "$_T_START" ]; then _now_ms; _timing wait $((_NOW - _wait_t0)); fi

# ---------- 渲染 ----------
# 脚本指纹：通道的「这路坏了/要登录」结论绑定它。改了脚本旧结论自动作废，
# 不用手删 channels.json（照 Agent-Reach 的 fingerprint 失效机制）。
_fp=$(md5sum "$DIR/fanout.sh" "$DIR/route_config.py" 2>/dev/null | md5sum 2>/dev/null)
D_REACH_FP="${_fp:0:8}"
export D_REACH_FP

_merge_t0=""; if [ -n "$_T_START" ]; then _now_ms; _merge_t0=$_NOW; fi
if [ -n "$DREACH_BIN" ]; then
  D_REACH_ZHQ="$ZHQ" D_REACH_ENQ="$ENQ" D_REACH_DUAL="$DUAL" D_REACH_BILINGUAL="$BILINGUAL" \
  "$DREACH_BIN" merge "$TMP" "$Q" "$N" "$DEEP" "$ON" "$DEFAULT_DISABLED"
else
D_REACH_ZHQ="$ZHQ" D_REACH_ENQ="$ENQ" D_REACH_DUAL="$DUAL" D_REACH_BILINGUAL="$BILINGUAL" \
python3 - "$TMP" "$Q" "$N" "$DEEP" "$ON" "$DEFAULT_DISABLED" <<'PY'
import contextlib, fcntl, json, os, re, sys, html, pathlib, time
from datetime import datetime, timezone, timedelta
from urllib.parse import urlsplit

# 收集本轮全部输出，历史详情（网关点一条看全文）要用 —— 覆盖 print 而不是到处插 buf.append
_REAL_PRINT = print
_OUT = []
def print(*a, **k):
    import io as _io
    _b = _io.StringIO()
    k2 = dict(k); k2["file"] = _b
    _REAL_PRINT(*a, **k2)
    _OUT.append(_b.getvalue())
    if k.get("file") is sys.stdout or "file" not in k:
        _REAL_PRINT(*a)

tmp, Q, N, DEEP, ON, DEFAULT_DISABLED = sys.argv[1], sys.argv[2], int(sys.argv[3]), sys.argv[4], sys.argv[5], sys.argv[6]
N = max(1, min(N, 20))
ONLY = {c for c in ON.split(",") if c} if ON else None   # None = 按默认启用清单
DISABLED = {c for c in DEFAULT_DISABLED.split(",") if c}

def load_text(name):
    p = os.path.join(tmp, name)
    if not os.path.exists(p) or os.path.getsize(p) == 0:
        return None
    raw = pathlib.Path(p).read_bytes()
    if not raw.strip():
        return None
    for enc in ("utf-8", "gb18030"):
        try:
            return raw.decode(enc)
        except Exception:
            pass
    return raw.decode("utf-8", "replace")

def load_json(name):
    t = load_text(name)
    if t is None:
        return None
    try:
        return json.loads(t)
    except Exception:
        return None

def clean(s):
    out = str(s if s is not None else "")
    out = re.sub(r"<[^>]+>", " ", out)
    for _ in range(3):          # Crossref 有双重转义记录（&amp;amp;），解到底
        new = html.unescape(out)
        if new == out:
            break
        out = new
    return re.sub(r"\s+", " ", out).strip()

def trunc(s, n=110):
    s = clean(s)
    return s[:n] + ("…" if len(s) > n else "")

# ---------- 网站过滤（本地兜底）----------
# 原生支持 include/exclude domains 的通道（Tavily/Exa）已在请求里传了；其余通道在这里按
# URL 主机名过滤。无前缀=只要这些站，`-` 前缀=排除且优先；子域算命中（a.com 命中 www.a.com）。
# recency 本地无法判断发布日期的结果不做二次过滤（保留，避免误杀）。
DOMAIN_DROPPED = 0
def _dom_tags(raw):
    try:
        return {str(x).lower().strip(".") for x in json.loads(raw or "[]") if str(x).strip()}
    except Exception:
        return set()
_DOM_INC = _dom_tags(os.environ.get("D_REACH_INC_JSON"))
_DOM_EXC = _dom_tags(os.environ.get("D_REACH_EXC_JSON"))

def _host_match(host, d):
    return bool(host) and (host == d or host.endswith("." + d))

def _domain_ok(u):
    global DOMAIN_DROPPED
    if not _DOM_INC and not _DOM_EXC:
        return True
    try:
        host = (urlsplit(u).hostname or "").lower().rstrip(".")
    except Exception:
        host = ""
    keep = (not _DOM_INC or any(_host_match(host, d) for d in _DOM_INC)) \
        and not any(_host_match(host, d) for d in _DOM_EXC)
    if not keep:
        DOMAIN_DROPPED += 1
    return keep

def rowify(pairs, snip_len=120):
    """去重 + 截断；URL 必须是 http(s) 才算来源。"""
    out, seen = [], set()
    for t, u, x in pairs:
        t, u, x = clean(t), str(u or "").strip(), clean(x)
        if not t or not u.startswith("http") or u in seen:
            continue
        if not _domain_ok(u):
            continue
        seen.add(u)
        out.append((t[:170], u, x[:snip_len]))
        if len(out) >= N:
            break
    return out

def walk_generic(d):
    """兜底：递归抓 {title/name, url/link} 对（结构未知的通道用它）。"""
    out = []
    def walk(o):
        if isinstance(o, dict):
            u = o.get("url") or o.get("link") or o.get("html_url") or o.get("landing_page_url")
            t = o.get("title") or o.get("name")
            if isinstance(u, str) and u.startswith("http") and t:
                out.append((t, u, trunc(o.get("snippet") or o.get("description")
                                        or o.get("summary") or o.get("text"), 100)))
            for v in o.values():
                walk(v)
        elif isinstance(o, list):
            for v in o:
                walk(v)
    walk(d)
    return out

# ---------- 每路专用解析（字段名各通道不同，别合并） ----------
def _query_tokens(q):
    """把 query 切成可比对的 token：西文 ≥4 字母词 + 中文二字片段。"""
    q = clean(q).lower()
    toks = set(re.findall(r"[a-z]{4,}", q))
    cjk = re.sub(r"[^\u4e00-\u9fff]", "", q)
    toks.update(cjk[i:i + 2] for i in range(len(cjk) - 1))
    return toks

def r_bing():
    t = load_text("bing.html")
    if not t:
        return None
    out = []
    for m in re.finditer(r'<h2[^>]*>\s*<a[^>]+href="([^"]+)"[^>]*>(.*?)</a>', t, re.S | re.I):
        u, ti = m.group(1), clean(m.group(2))
        if ti and u.startswith("http"):
            out.append((ti, u, ""))
    rows = rowify(out)
    # 🕳️ 投毒闸门（2026-10-05 实测）：cn.bing 对本机 HTTP 200 + 页面结构正常，但返回与 query
    # 完全无关的填充页（「意式咖啡豆 中深烘 拿铁」→ 法语「巴西米饭做法」；同 query 稳定复现；
    # 随机参数 / no-cache 头 / 换 UA / 换 mkt 全部无效）→ 服务端反爬投毒，非缓存串号也非解析 bug。
    # 假结果比无响应更毒（同 V2EX 教训）：标题与 query 无 ≥2 个 token 重合的条目一律剔除，
    # 全被剔除则报 ⚠️ 而不是 ✅。
    if rows:
        toks = _query_tokens(Q)
        if toks:
            need = 2 if len(toks) >= 3 else 1
            keep = [r for r in rows if sum(k in r[0].lower() for k in toks) >= need]
            if not keep:
                return ("ERR", f"返回 {len(rows)} 条但与查询完全无关（疑似反爬投毒：本机实测 "
                               f"cn.bing 返回法语食谱/乌尔都语诗歌等填充页，同 query 稳定复现；"
                               f"加随机参数 / no-cache / 换 UA 均无效）")
            rows = keep
    return rows

def r_se():
    d = load_json("se.json")
    if d is None:
        return None
    out = []
    for i in d.get("items") or []:
        x = f"score {i.get('score', '-')} · {i.get('answer_count', 0)} 答"
        if i.get("is_answered"):
            x += " · ✅已采纳"
        out.append((i.get("title", ""), i.get("link", ""), x))
    return rowify(out)

def r_hn():
    d = load_json("hn.json")
    if d is None:
        return None
    out = []
    for h in d.get("hits") or []:
        u = h.get("url") or (f"https://news.ycombinator.com/item?id={h['objectID']}"
                             if h.get("objectID") else "")
        out.append((h.get("title", ""), u,
                    f"{h.get('points', 0)} 分 · {h.get('num_comments', 0)} 评论"))
    return rowify(out)

def r_jj():
    d = load_json("jj.json")
    if d is None:
        return None
    out = []
    def walk(o):   # 标题埋在 article_info 里，article_id 要拼 URL
        if isinstance(o, dict):
            ai = o.get("article_info")
            if isinstance(ai, dict) and ai.get("title"):
                aid = ai.get("article_id") or o.get("article_id")
                out.append((ai.get("title", ""),
                            f"https://juejin.cn/post/{aid}" if aid else "",
                            trunc(ai.get("brief_content", ""), 90)))
            for v in o.values():
                walk(v)
        elif isinstance(o, list):
            for v in o:
                walk(v)
    walk(d)
    return rowify(out)

def r_oalex():
    d = load_json("oalex.json")
    if d is None:
        return None
    return rowify([(w.get("display_name") or w.get("title") or "",
                    w.get("id") or w.get("doi") or "",
                    f"被引 {w.get('cited_by_count', 0)}")
                   for w in d.get("results") or []])

def r_crossref():
    d = load_json("crossref.json")
    if d is None:
        return None
    out = []
    for it in (d.get("message") or {}).get("items") or []:
        ti = it.get("title") or []
        ti = ti[0] if isinstance(ti, list) and ti else (ti if isinstance(ti, str) else "")
        yr = ""
        try:
            yr = str(it["published"]["date-parts"][0][0])
        except Exception:
            pass
        out.append((ti, it.get("URL") or it.get("DOI") or "", yr))
    return rowify(out)

def r_segfault():
    t = load_text("segfault.html")
    if not t:
        return None
    return rowify([(clean(m.group(2)), "https://segmentfault.com" + m.group(1), "")
                   for m in re.finditer(
                       r'<a[^>]+href="(/a/[0-9A-Za-z_-]+)"[^>]*>(.*?)</a>', t, re.S | re.I)
                   if len(clean(m.group(2))) > 4])

def r_gh():
    d = load_json("gh.json")
    if d is None:
        return None
    items = d.get("items")
    if not isinstance(items, list):
        return None
    return rowify([("%s ★%s" % (it.get("full_name", ""), it.get("stargazers_count", 0)),
                    it.get("html_url", ""),
                    trunc(it.get("description") or "", 100))
                   for it in items])

def r_xhs():
    d = load_json("xhs.json")
    if not isinstance(d, dict):
        return None
    items = (d.get("data") or {}).get("items")
    if not isinstance(items, list):
        return None
    rows = []
    for it in items[:6]:
        nc = it.get("note_card") or {}
        title = nc.get("display_title") or nc.get("desc") or ""
        note_id = it.get("id") or ""
        if not title or not note_id:
            continue
        author = ((nc.get("user") or {}).get("nickname") or "").strip()
        likes = ((nc.get("interact_info") or {}).get("liked_count") or "").strip()
        meta = " · ".join(value for value in (author, (likes + " 赞") if likes else "") if value) or "小红书笔记"
        rows.append((trunc(title, 80), "https://www.xiaohongshu.com/explore/" + note_id, meta))
    return rowify(rows)

def r_bili():
    d = load_json("bili.json")
    if not isinstance(d, dict):
        return None
    vs = (d.get("result") or {}).get("videos")
    if not isinstance(vs, list):
        return None
    return rowify([(trunc(v.get("title", ""), 80),
                    "https://www.bilibili.com/video/" + v.get("bvid", ""),
                    "%s · %s 播放 · %s" % (v.get("author", ""), v.get("play", ""), v.get("duration", "")))
                   for v in vs[:6] if v.get("bvid")])

def r_socialfree(key):
    """scripts/socialfree.py 输出的 items 列表。"""
    d = load_json(key + ".json")
    if not isinstance(d, dict):
        return None
    items = d.get("items")
    if not isinstance(items, list):
        return None
    if d.get("status") == "failed" and not items:
        errs = [str(e.get("code")) for e in (d.get("errors") or [])
                if isinstance(e, dict) and e.get("code")]
        if not errs:
            return rowify([])                     # 本轮未匹配 ≠ 通道故障
        return ("ERR", "免费社媒通道未取到结果：" + "、".join(dict.fromkeys(errs))[:160])
    rows = []
    for it in items[:6]:
        if not isinstance(it, dict):
            continue
        title = (it.get("title") or "").strip() or trunc((it.get("text") or "").strip(), 60)
        url = it.get("canonical_url") or ""
        if not title or not url:
            continue
        m = it.get("metrics") or {}
        meta = []
        for label, mk in (("热度", "heat"), ("播放", "views"), ("赞", "likes"),
                          ("分", "score"), ("评论", "comments")):
            v = m.get(mk)
            if v not in (None, "", 0):
                meta.append(f"{label} {v}")
        rows.append((trunc(title, 80), url, " · ".join(meta)))
    return rowify(rows)

def make_r(key):
    return lambda: r_socialfree(key)

def r_fcdev():
    d = load_json("fcdev.json")
    if d is None:
        return None
    items = d.get("data") if isinstance(d.get("data"), list) else None
    if items is None:
        return rowify(walk_generic(d))
    return rowify([(it.get("title", ""), it.get("url", ""),
                    trunc(it.get("description") or it.get("snippet") or "", 100))
                   for it in items])

def r_tf():
    """TinyFish search：hosted MCP tools/call 的 JSON-RPC 响应。
    hosted 返回可能是裸 JSON 或 SSE data: 行；results 可能在 structuredContent
    或 content[0].text 内嵌 JSON 里，逐个兼容，最后 walk_generic 兜底。"""
    t = load_text("tf.json")
    if not t:
        return None
    r = None
    if t.lstrip().startswith("{"):
        r = json.loads(t)
    else:
        for line in t.splitlines():
            if line.startswith("data:"):
                d = line[5:].strip()
                if d.startswith("{"):
                    r = json.loads(d)
                    break
    if not isinstance(r, dict):
        return None
    if r.get("error"):
        return ("ERR", "TinyFish API 错误：" + str(r["error"].get("message", r["error"]))[:120])
    res = r.get("result") or {}
    results = None
    sc = res.get("structuredContent")
    if isinstance(sc, dict):
        results = sc.get("results") or sc.get("data")
    if results is None:
        for block in (res.get("content") or []):
            txt = block.get("text") if isinstance(block, dict) else None
            if not txt:
                continue
            try:
                inner = json.loads(txt)
            except Exception:
                continue
            results = inner.get("results") or inner.get("data")
            if results is not None:
                break
    if results is None:
        rows = rowify(walk_generic(res))
    else:
        rows = rowify([(it.get("title", ""), it.get("url", ""),
                        trunc(it.get("snippet") or it.get("description") or "", 100))
                       for it in results])
    if not rows:
        return ("ERR", "TinyFish 返回 0 条（凭据无效或限流时也会 0 条；看 tf.err）")
    return rows

def r_langsearch():
    d = load_json("langsearch.json")
    if d is None:
        return None
    if d.get("code") not in (None, 200):
        return ("ERR", f"body code={d.get('code')} {trunc(d.get('msg', ''), 160)}")
    vals = ((d.get("data") or {}).get("webPages") or {}).get("value") or []
    out = []
    for v in vals:
        x = trunc(v.get("snippet") or v.get("text") or "", 100)
        if v.get("datePublished"):
            x = (x + " · " + v["datePublished"][:10])
        out.append((v.get("name", ""), v.get("url", ""), x))
    return rowify(out)

def r_exa():
    d = load_json("exa.json")
    if d is None:
        return None
    if d.get("error"):
        return ("ERR", trunc(d.get("error"), 200))
    return rowify([(x.get("title", ""), x.get("url", ""),
                    trunc(x.get("snippet") or x.get("text") or "", 100))
                   for x in d.get("results") or []])

def r_tavily():
    d = load_json("tavily.json")
    if d is None:
        return None
    if d.get("error") or d.get("detail"):
        return ("ERR", trunc(str(d.get("error") or d.get("detail")), 200))
    items = d.get("results") if isinstance(d.get("results"), list) else None
    if items is None:
        return rowify(walk_generic(d))
    # content 是整段正文（实测 1300–1500 字），截到 120 字作摘要
    return rowify([(it.get("title", ""), it.get("url", ""), trunc(it.get("content") or "", 120))
                   for it in items])

def r_parallel():
    d = load_json("parallel.json")
    if d is None:
        return None
    items = d.get("results") if isinstance(d.get("results"), list) else None
    if items is None:
        return rowify(walk_generic(d))
    rows = []
    for it in items:
        ex = it.get("excerpts") or []
        snip = trunc(" ".join(str(e) for e in ex), 120) if ex else ""
        # 发布日期对「最新/时效」类问题有用，拼进摘要最前面
        if it.get("publish_date"):
            snip = f"[{it['publish_date']}] {snip}"
        rows.append((it.get("title", ""), it.get("url", ""), snip))
    return rowify(rows)

def r_serper():
    d = load_json("serper.json")
    if d is None:
        return None
    if d.get("message") or d.get("error"):
        return ("ERR", trunc(str(d.get("message") or d.get("error")), 200))
    rows = list(d.get("organic") or [])
    # knowledgeGraph（实体卡：门店/品牌/景点）常常是本地生活最准的那条，排在最前
    kg = d.get("knowledgeGraph") or {}
    if kg.get("title") and kg.get("descriptionLink"):
        rows.insert(0, {"title": kg.get("title"), "link": kg.get("descriptionLink"),
                        "snippet": kg.get("description", "")})
    return rowify([(x.get("title", ""), x.get("link", ""),
                    trunc(x.get("snippet") or "", 100)) for x in rows])

def r_youcom():
    d = load_json("youcom.json")
    if d is None:
        return None
    web = (d.get("results") or {}).get("web") if isinstance(d.get("results"), dict) else None
    if not isinstance(web, list):
        return rowify(walk_generic(d))
    rows = []
    for it in web:
        hl = ((it.get("contents") or {}).get("highlights") or [])
        snip = trunc(str(hl[0]), 120) if hl else trunc(it.get("description") or "", 120)
        # page_age 对「最新/时效」类问题有用
        if it.get("page_age"):
            snip = f"[{str(it['page_age'])[:10]}] {snip}"
        rows.append((it.get("title", ""), it.get("url", ""), snip))
    return rowify(rows)

def r_anysearch():
    d = load_json("anysearch.json")
    if d is None:
        return None
    # 成功是 code==0；402 是额度耗尽，403 是 key 过期
    if d.get("code") not in (0, None):
        return ("ERR", trunc(str(d.get("message") or "code != 0"), 200))
    items = (d.get("data") or {}).get("results") if isinstance(d.get("data"), dict) else None
    if not isinstance(items, list):
        return rowify(walk_generic(d))
    # 实测 snippet 常是站点侧栏推荐语（与 query 无关），content 才是正文 —— 优先 content。
    rows = []
    for it in items:
        body = it.get("content") or ""
        # content 是一整行压平的 markdown（"# 标题 # 站点名 > 栏目 ..."），
        # 按 # 切开取第一段够长的实义文字，否则摘要会全是标题和面包屑
        if body:
            parts = [x.strip() for x in re.split(r"#+", body) if len(x.strip()) > 20]
            body = parts[0] if parts else body.strip()
        rows.append((it.get("title", ""), it.get("url", ""),
                     trunc(body or it.get("snippet") or "", 120)))
    return rowify(rows)

def r_keenable():
    d = load_json("keenable.json")
    if d is None:
        return None
    if isinstance(d, dict) and d.get("error"):
        err = d.get("error")
        msg = err.get("code") if isinstance(err, dict) else str(err)
        return ("ERR", trunc(str(msg or "keenable error"), 160))
    items = d.get("results") if isinstance(d, dict) else None
    if not isinstance(items, list):
        return rowify(walk_generic(d))
    rows = []
    for it in items:
        if not isinstance(it, dict):
            continue
        pub = str(it.get("published_at") or "")[:10]
        snip = re.sub(r"\s+", " ", str(it.get("snippet") or "")).strip()
        snip = re.sub(r"[|\-]{2,}", " ", snip)
        snip = re.sub(r"\s+", " ", snip).strip()
        if pub:
            snip = f"[{pub}] {snip}"
        rows.append((it.get("title") or "", it.get("url") or "", trunc(snip, 140)))
    return rowify(rows)

def r_monid():
    d = load_json("monid.json")
    if d is None:
        return None
    tool = (load_text("monid.tool") or "").strip()
    if isinstance(d, dict):
        code = d.get("code")
        st = str(d.get("status") or "").upper()
        if code and not st:
            return ("ERR", trunc(str(d.get("message") or code), 160))
        if st in ("FAILED", "BLOCKED", "STOPPED", "TIMED_OUT"):
            return ("ERR", trunc(str(d.get("reason") or d.get("message") or st), 160))
        if st and st != "COMPLETED":
            return ("ERR", trunc(f"monid run 未完成（{st}）", 160))
        if not st and d.get("runId"):
            return ("ERR", trunc(f"monid 异步 run 未完成（{d.get('runId')}）", 160))
        pr = d.get("providerResponse") if isinstance(d.get("providerResponse"), dict) else {}
        http = pr.get("httpStatus")
        if isinstance(http, int) and http >= 400:
            err = pr.get("error")
            msg = err.get("message") if isinstance(err, dict) else err
            return ("ERR", trunc(f"provider HTTP {http}: {msg or ''}".strip(), 160))
        out = d.get("output")
        items = None
        if isinstance(out, dict):
            for k in ("results", "posts", "videos", "people", "comments", "followers", "items"):
                if isinstance(out.get(k), list):
                    items = out[k]
                    break
        is_tr = tool.endswith("_transcript")

        def meta_of(it):
            meta = []
            au = it.get("author")
            if isinstance(au, dict):
                h = au.get("handle") or au.get("displayName") or au.get("name") or ""
                if h:
                    meta.append(f"@{h}")
            elif isinstance(au, str) and au.strip():
                meta.append("@" + au.strip().lstrip("@"))
            if it.get("subreddit"):
                meta.append("r/" + str(it.get("subreddit")))
            for k in ("company", "headline", "location"):
                if it.get(k):
                    meta.append(str(it.get(k)))
            for k, label in (("likes", "赞"), ("comments", "评"), ("replies", "回"), ("shares", "转"), ("views", "看")):
                v = it.get(k)
                if v is not None:
                    meta.append(f"{label} {v}")
            return meta

        if not isinstance(items, list) and isinstance(out, dict) and out:
            # 单对象端点（profile / video / post / user / enrich / transcript）
            it = out
            text = re.sub(r"\s+", " ", str(it.get("text") or it.get("snippet") or it.get("content") or it.get("description") or it.get("bio") or "")).strip()
            if is_tr and not text:
                segs = it.get("segments")
                if isinstance(segs, list):
                    text = re.sub(r"\s+", " ", " ".join(str(s.get("text") or s.get("snippet") or "") for s in segs if isinstance(s, dict))).strip()
            title = str(it.get("title") or it.get("displayName") or it.get("name") or it.get("handle") or "").strip()
            vid = str(it.get("videoId") or it.get("id") or "").strip()
            if is_tr:
                if not title:
                    title = f"transcript · {vid}" if vid else "transcript"
            elif not title:
                title = vid or str(it.get("url") or "").strip()
            if not title and text:
                title = trunc(text, 80)
                text = ""
            url = str(it.get("url") or it.get("link") or it.get("linkedinUrl") or it.get("profileUrl") or it.get("permalink") or "").strip()
            if not url and is_tr and vid:
                if tool.startswith("youtube"):
                    url = "https://www.youtube.com/watch?v=" + vid
                elif tool.startswith("tiktok"):
                    url = "https://www.tiktok.com/video/" + vid
            if not url:
                h = str(it.get("handle") or it.get("username") or "").strip().lstrip("@")
                if tool.startswith("x_") and h:
                    url = "https://x.com/" + h
                elif tool.startswith("ig_") and h:
                    url = "https://www.instagram.com/" + h + "/"
                elif tool.startswith("tiktok_") and h:
                    url = "https://www.tiktok.com/@" + h
                elif tool.startswith("youtube_") and h:
                    url = "https://www.youtube.com/@" + h
                elif tool.startswith("reddit_") and h:
                    url = "https://www.reddit.com/user/" + h
            pub = str(it.get("postedAt") or it.get("published_date") or it.get("publishedDate") or it.get("date") or "")[:10]
            snip = text
            meta = meta_of(it)
            if meta:
                snip = (snip + " · " + " ".join(meta)).strip(" ·")
            if pub:
                snip = f"[{pub}] {snip}".strip()
            return rowify([(title, url, trunc(snip, 1200 if is_tr else 600))], 1200 if is_tr else 600)

        if not isinstance(items, list):
            return rowify(walk_generic(d))
        parent = out if isinstance(out, dict) else {}
        rows = []
        for it in items:
            if not isinstance(it, dict):
                continue
            text = re.sub(r"\s+", " ", str(it.get("text") or it.get("snippet") or it.get("content") or it.get("description") or it.get("bio") or "")).strip()
            title = str(it.get("title") or "").strip()
            name = str(it.get("name") or it.get("displayName") or "").strip()
            if name and title and name != title:
                title = f"{name} · {title}"
            elif not title:
                title = name
            if not title and text:
                title = trunc(text, 80)
            url = str(it.get("url") or it.get("link") or it.get("linkedinUrl") or it.get("profileUrl") or it.get("permalink") or "").strip()
            if not url:
                cid = str(it.get("id") or it.get("shortcode") or "").strip()
                pvid = str(parent.get("videoId") or parent.get("postId") or "").strip()
                purl = str(parent.get("url") or "").strip()
                h = str(it.get("handle") or it.get("username") or parent.get("handle") or "").strip().lstrip("@")
                if tool.startswith("youtube") and pvid:
                    url = f"https://www.youtube.com/watch?v={pvid}" + (f"&lc={cid}" if cid else "")
                elif tool.startswith("tiktok") and pvid:
                    url = f"https://www.tiktok.com/video/{pvid}" + (f"?comment={cid}" if cid else "")
                elif tool.startswith("reddit_") and pvid and cid:
                    url = f"https://www.reddit.com/comments/{pvid}/comment/{cid}/"
                elif tool.startswith("reddit_") and pvid:
                    url = f"https://www.reddit.com/comments/{pvid}/"
                elif tool.startswith("ig_"):
                    if "comments" in tool:
                        if pvid:
                            url = f"https://www.instagram.com/p/{pvid}/" + (f"?comment={cid}" if cid else "")
                        elif cid:
                            url = f"https://www.instagram.com/p/{cid}/"
                    elif h:
                        url = f"https://www.instagram.com/{h}/"
                elif tool.startswith("x_") and h:
                    url = f"https://x.com/{h}" + (f"/status/{cid}" if cid else "")
                elif purl:
                    url = purl + (f"?comment={cid}" if cid else "")
                elif h and tool.startswith("reddit_"):
                    url = f"https://www.reddit.com/user/{h}"
            pub = str(it.get("postedAt") or it.get("published_date") or it.get("publishedDate") or it.get("date") or "")[:10]
            snip = text
            meta = meta_of(it)
            if meta:
                snip = (snip + " · " + " ".join(meta)).strip(" ·")
            if pub:
                snip = f"[{pub}] {snip}".strip()
            rows.append((title, url, trunc(snip, 1200 if is_tr else 220)))
        return rowify(rows, 1200 if is_tr else 220)
    return rowify(walk_generic(d))

def _zhihu_rows(fname):
    """知乎开放平台 zhihu_search / global_search 共用：Data.Items[] 同构。"""
    d = load_json(fname)
    if d is None:
        return None
    code = d.get("Code")
    if code not in (0, None):
        return ("ERR", trunc(f'{code}: {d.get("Message") or "zhihu error"}', 160))
    data = d.get("Data") or {}
    items = data.get("Items") if isinstance(data, dict) else None
    if not isinstance(items, list):
        return rowify(walk_generic(d))
    rows = []
    for it in items:
        meta = f'[赞{it.get("VoteUpCount", 0)}·评{it.get("CommentCount", 0)}] '
        ts = it.get("EditTime") or it.get("CreateTime")
        if isinstance(ts, (int, float)) and ts > 0:
            meta += time.strftime("%Y-%m-%d", time.localtime(ts)) + " "
        rows.append((it.get("Title", ""), it.get("Url", ""),
                     meta + trunc(it.get("ContentText") or "", 100)))
    return rowify(rows)

def r_zhihu():
    return _zhihu_rows("zhihu.json")

def r_zhihuall():
    return _zhihu_rows("zhihuall.json")

def r_zhihuhot():
    d = load_json("zhihuhot.json")
    if d is None:
        return None
    code = d.get("Code")
    if code not in (0, None):
        return ("ERR", trunc(f'{code}: {d.get("Message") or "hot_list error"}', 160))
    items = (d.get("Data") or {}).get("Items") or []
    return rowify([(it.get("Title", ""), it.get("Url", ""),
                    trunc(it.get("Summary") or "", 100)) for it in items])

def r_zhida():
    """直答是 OpenAI 兼容对话：没有来源链接，返回纯文本（走 txt_only 分支）。"""
    d = load_json("zhida.json")
    if d is None:
        return None
    err = d.get("error")
    if isinstance(err, dict):
        return ("ERR", trunc(str(err.get("message") or err.get("code") or "zhida error"), 160))
    ch = (d.get("choices") or [{}])[0]
    txt = ((ch.get("message") or {}).get("content") or "").strip()
    return txt or None

def r_brave():
    """Brave Web Search：web.results[] 里 title/url/description，description 是 1-2 句摘要。"""
    d = load_json("brave.json")
    if d is None:
        return None
    if d.get("error") or d.get("type") == "ErrorResponse":
        msg = d.get("message") or (d.get("error") or {}).get("detail") or "brave error"
        return ("ERR", trunc(str(msg), 160))
    rows = []
    for it in ((d.get("web") or {}).get("results") or []):
        if not isinstance(it, dict):
            continue
        rows.append((it.get("title") or "", it.get("url") or "",
                     it.get("description") or it.get("snippet") or ""))
    return rowify(rows)

def r_fcs():
    raw = load_text("fcs.json")
    status = http_code("fcs")
    if raw is None:
        if status == "200":
            return ("ERR", "Firecrawl v2 returned HTTP 200 with an empty response body")
        curl_rc = load_text("fcs.rc") or "unknown"
        curl_error = load_text("fcs.err") or "no curl diagnostic"
        return ("ERR", f"Firecrawl v2 request produced HTTP {status or 'unknown'}, curl exit {curl_rc}: {trunc(curl_error, 120)}")
    try:
        d = json.loads(raw)
    except Exception:
        if status == "200":
            return ("ERR", f"Firecrawl v2 returned HTTP 200 with non-JSON body: {trunc(raw, 120)}")
        curl_rc = load_text("fcs.rc") or "unknown"
        curl_error = load_text("fcs.err") or "no curl diagnostic"
        return ("ERR", f"Firecrawl v2 request produced HTTP {status or 'unknown'}, curl exit {curl_rc}: {trunc(curl_error, 120)}")
    if not isinstance(d, dict):
        return ("ERR", "Firecrawl v2 returned a non-object JSON response")
    if d.get("success") is False:
        return ("ERR", trunc(str(d.get("error") or "firecrawl search failed"), 200))
    payload = d.get("data")
    if isinstance(payload, dict):
        items = payload.get("web") or []
    elif isinstance(payload, list):  # tolerate a legacy-shaped cached response
        items = payload
    else:
        items = []
    rows = []
    for item in items:
        if not isinstance(item, dict):
            continue
        rows.append((item.get("title") or "", item.get("url") or "",
                     trunc(item.get("description") or item.get("markdown") or "", 100)))
    return rowify(rows)

def r_wiki():
    d = load_json("wiki.json")
    if d is None:
        return None
    if d.get("type") == "none":
        return []                                  # 无对应条目 = 0 命中，不是通道故障
    if d.get("type") == "disambiguation" or d.get("title") is None:
        return ("ERR", "维基百科没有这个条目（或只有消歧义页）")
    title = d.get("title") or ""
    ex = (d.get("extract") or "").strip()
    if not title or not ex:
        return ("ERR", "维基百科条目没有正文")
    url = ((d.get("content_urls") or {}).get("desktop") or {}).get("page") \
        or "https://zh.wikipedia.org/wiki/" + title.replace(" ", "_")
    return rowify([(title, url, trunc(ex, 100))])

def r_fcres():
    d = load_json("fcres.json")
    if d is None:
        return None
    for k in ("results", "data", "papers"):     # 顶层是 results（不是 data）
        rows = d.get(k)
        if not isinstance(rows, list):
            continue
        out = []
        for x in rows:
            u = x.get("url") or x.get("pdf_url") or ""
            pid = str(x.get("primaryId") or "")
            if not u and pid.startswith("arxiv:"):
                u = "https://arxiv.org/abs/" + pid[6:]
            elif not u and pid.startswith("DOI:"):
                u = "https://doi.org/" + pid[4:]
            out.append((x.get("title", ""), u, trunc(x.get("abstract") or "", 110)))
        return rowify(out)
    return rowify(walk_generic(d))

# (key, 通道名, 说明, 解析函数, 仅 deep)
SECTIONS = [
    ("qianfan",  "百度千帆（生成式综合答案）",
     "⚠️ AI 浓缩回答、非来源链接 —— 关键结论必须另找一手源验证",
     lambda: load_text("qianfan.txt"), False),
    ("gh",       "GitHub 仓库搜索（★ 排序，免 Key）", "免 Key 10 次/分钟；只认英文关键词", r_gh, False),
    ("fcdev",    "Firecrawl Developer Index（编程一手源 70M+）", "免 Key 不限量；有 key 走 key（1 credit/次，受 firecrawl 月度闸门）", r_fcdev, False),
    ("se",       "StackExchange（报错排障）", "免 Key 不限量", r_se, False),
    ("hn",       "Hacker News（深技术讨论）", "免 Key 不限量", r_hn, False),
    ("jj",       "掘金（中文技术长尾）", "免 Key 不限量", r_jj, False),
    ("zhihu",    "知乎站内搜索（开放平台官方 API）", "需 ZHIHU_SEARCH_API_KEY；结果带赞同/评论数", r_zhihu, False),
    ("zhihuall", "知乎全网搜索（开放平台官方 API）", "需 ZHIHU_SEARCH_API_KEY；5000 次/日，中文全网带权威分级", r_zhihuall, False),
    ("zhihuhot", "知乎热榜（全站热点，与查询词无关）", "需 ZHIHU_SEARCH_API_KEY；100 次/日，deep 档才跑", r_zhihuhot, True),
    ("zhida",    "知乎直答（AI 摘要，非来源链接）", "需 ZHIHU_SEARCH_API_KEY；100 次/日，deep 档才跑", r_zhida, True),
    ("brave",   "Brave Search（自有索引，不经 Google/Bing）", "需 BRAVE_API_KEY；每月 $5 免费 credits≈1000 次，用完自动停", r_brave, False),
    ("segfault", "SegmentFault（中文技术长尾）", "免 Key 不限量", r_segfault, False),
    ("oalex",    "OpenAlex（学术 2.5 亿篇）", "免 Key 不限量", r_oalex, False),
    ("crossref", "Crossref（DOI 权威元数据）", "免 Key 不限量", r_crossref, False),
    ("tf",      "TinyFish Search（官方 hosted MCP，$0/次）", "需 TINYFISH_API_KEY", r_tf, False),
    ("serper",  "Serper Google（本地生活/电商最强）", "2,500 次一次性赠送，已 quota.py use", r_serper, False),
    ("tavily",  "Tavily keyless（无账号，正文摘录）", "免费无 key；约 30 次/IP 后 429，不记账", r_tavily, False),
    ("parallel", "Parallel MCP（无 key，excerpts + 日期）", "免费无 key；匿名限流，不记账", r_parallel, False),
    ("youcom",   "You.com 免 key MCP（100 次/天，0.4s）", "免 key 无账号；每天 100 次", r_youcom, False),
    ("anysearch","AnySearch（1000 次/天，20+ 垂直域）", "带 key 额度不按 IP；每天 1000 次", r_anysearch, False),
    ("keenable", "Keenable（语义索引，每月 10 万次免费）", "配 KEENABLE_API_KEY 走官方端点；无 key 走公共端点，不记账", r_keenable, False),
    ("monid", "Monid 网关（免费 sft 社媒 29 端点，$0；付费 search1api 需 --paid）", "需 MONID_API_KEY；免费 sft 共享 200/天（已 quota.py 记账）；--monid-tool 选 29 个端点之一，--monid-args JSON 覆盖请求字段；--paid 显式启用 $0.001/次 search1api；deep 档", r_monid, True),
    ("fcs",     "Firecrawl v2 Search（全文搜索，质量高）", "消耗 firecrawl credits，已 quota.py use", r_fcs, False),
    ("wiki",    "Wikipedia（概念/人物/地名）", "完全免费无限量", r_wiki, False),
    ("xhs",      "国内版小红书（真实体验/种草/避坑）", "可选 xhs CLI；缺少时按未配置跳过；需登录态；冷却 2 分钟", r_xhs, False),
    ("bili",     "B 站视频（实测/教程/评测）", "可选 bilibili CLI；缺少时按未配置跳过；需登录态；冷却 90 秒", r_bili, False),
    ("weibo",    "微博（公开搜索/热榜）", "自研免费层；搜索走匿名索引，热榜直连微博 hot_band；deep 档", make_r("weibo"), True),
    ("douyin",   "抖音（热榜/公开页）", "自研免费层；搜索走匿名索引；deep 档", make_r("douyin"), True),
    ("kuaishou", "快手（热榜/公开页）", "自研免费层；搜索走匿名索引；deep 档", make_r("kuaishou"), True),
    ("wechat",   "微信公众号（公开文章索引）", "自研免费层；匿名索引 site:mp.weixin.qq.com；deep 档", make_r("wechat"), True),
    ("wchannels", "微信视频号（公开页索引）", "自研免费层；匿名索引 site:weixin.qq.com/sph；deep 档", make_r("wchannels"), True),
    ("youtube",  "YouTube（网页搜索）", "自研免费层；直连 youtube.com 搜索结果页，失败回退匿名索引；deep 档", make_r("youtube"), True),
    ("reddit",   "Reddit（pullpush 公开检索）", "自研免费层；直连 api.pullpush.io，失败回退匿名索引；deep 档", make_r("reddit"), True),
    ("x",       "X / Twitter（公开索引）", "自研免费层；匿名索引 site:x.com；deep 档", make_r("x"), True),
    ("tiktok",   "TikTok（公开索引）", "自研免费层；匿名索引 site:tiktok.com；deep 档", make_r("tiktok"), True),
    ("linkedin", "LinkedIn（公开索引）", "自研免费层；匿名索引 site:linkedin.com；deep 档", make_r("linkedin"), True),
    ("instagram", "Instagram（公开索引）", "自研免费层；匿名索引 site:instagram.com；deep 档", make_r("instagram"), True),
    ("facebook", "Facebook（公开索引）", "自研免费层；匿名索引 site:facebook.com；deep 档", make_r("facebook"), True),
    ("threads",  "Threads（公开索引）", "自研免费层；匿名索引 site:threads.com；deep 档", make_r("threads"), True),
    ("weibohot", "微博热搜（直连 hot_band，与查询词无关）", "自研免费层；deep 档才跑", make_r("weibohot"), True),
    ("douyinhot", "抖音热榜（直连 iesdouyin，与查询词无关）", "自研免费层；deep 档才跑", make_r("douyinhot"), True),
    ("kuaishouhot", "快手热榜（直连 graphql visionHotRank，与查询词无关）", "自研免费层；deep 档才跑", make_r("kuaishouhot"), True),
    ("langsearch", "LangSearch count=20（时效/限域）", "每日 token 额度；本技能自设 50/日保守线，已 quota.py use", r_langsearch, True),
    ("exa",      "Exa（语义/英文）", "已 quota.py use", r_exa, True),
    ("fcres",    "Firecrawl Research Index（学术论文全文）", "需 key、不记账（官方论文端点免费）", r_fcres, True),
    # V2EX 已退役（会返回与 query 无关的假结果），见文件头「已退役通道」
]
SKIPMAP = {"langsearch": "langsearch", "exa": "exa", "fcres": "fcres", "tf": "tinyfish", "serper": "serper", "fcs": ("firecrawl", "firecrawl_search"), "wiki": "wiki", "tavily": "tavily", "parallel": "parallel"}

def read_skip(key):
    aliases = SKIPMAP.get(key, ())
    if isinstance(aliases, str):
        aliases = (aliases,)
    for c in (key, *aliases):
        p = os.path.join(tmp, f"skip.{c}")
        if os.path.exists(p):
            return pathlib.Path(p).read_text().strip()
    return None

def http_code(key):
    """付费通道的 HTTP 状态码；没有记录返回 None。"""
    t = load_text(key + ".http")
    return t.strip() if t else None

_default_n = sum(1 for _s in SECTIONS if not _s[4] and _s[0] not in DISABLED)
if ON:
    _selected = (ONLY or set()) - DISABLED
    _label = f"指定通道（{len(_selected)} 路）"
elif DEEP == "1":
    _deep_n = sum(1 for _s in SECTIONS if _s[0] not in DISABLED)
    _label = f"deep 深调研档（{_deep_n} 路）"
else:
    _label = f"默认档（{_default_n} 路）"
if DISABLED:
    _label += f"；未运行 {', '.join(sorted(DISABLED))}"
print(f"## fanout「{Q}」— {_label}\n")
ZHQ = os.environ.get("D_REACH_ZHQ") or Q
ENQ = os.environ.get("D_REACH_ENQ") or Q
DUAL = os.environ.get("D_REACH_DUAL") == "1"
BILINGUAL = set((os.environ.get("D_REACH_BILINGUAL") or "").split())
_cjk = lambda q: bool(re.search(r"[\u4e00-\u9fff\u3400-\u4dbf]", q or ""))
if DUAL:
    print(f"> 双语检索：中文「{ZHQ}」｜英文「{ENQ}」；通用网页通道中英各查一遍，社区站只用本站语言\n")
# 每路实际吃的是哪种语言：英文站吃 ENQ，中文站吃 ZHQ，其余单查时看原 query
NATIVE_EN = {"se", "hn", "gh", "oalex", "crossref", "fcdev", "fcres", "youtube", "reddit", "x", "tiktok", "linkedin", "instagram", "facebook", "threads"}
NATIVE_ZH = {"qianfan", "jj", "segfault", "zhihu", "zhihuall", "zhihuhot", "zhida", "xhs", "bili", "wiki", "weibo", "douyin", "kuaishou", "wechat", "wchannels", "weibohot", "douyinhot", "kuaishouhot"}
def native_lang(key):
    if key in NATIVE_EN:
        return "中" if _cjk(ENQ) else "英"
    if key in NATIVE_ZH:
        return "中" if _cjk(ZHQ) else "英"
    return "中" if _cjk(Q) else "英"
# ---------- 通道健康状态（跨轮记忆）----------
HEALTH = pathlib.Path(os.environ.get("D_REACH_HEALTH") or os.path.expanduser("~/.agent-reach/channels.json"))

def load_health():
    try:
        return json.loads(HEALTH.read_text(encoding="utf-8"))
    except Exception:
        return {}

@contextlib.contextmanager
def _file_lock(path):
    """跨进程互斥（照 quota.py 的 fcntl.flock 写法）；锁文件与数据文件同目录。"""
    path.parent.mkdir(parents=True, exist_ok=True)
    lock_path = path.with_name(path.name + ".lock")
    fh = open(lock_path, "a+")
    fcntl.flock(fh, fcntl.LOCK_EX)
    try:
        yield
    finally:
        fcntl.flock(fh, fcntl.LOCK_UN)
        fh.close()

def _atomic_write(path, text):
    """tmp + replace：读者永远看到完整文件，不会读到写一半的 JSON。"""
    tmpf = path.with_name(f"{path.name}.tmp.{os.getpid()}")
    tmpf.write_text(text, encoding="utf-8")
    tmpf.replace(path)

TOUCHED = set()       # 本轮真正改过的通道键：保存时只合并这些，别整份覆盖别的进程的更新
ROUND_OUTCOMES = {} # key -> (status, code)，在文件锁内按磁盘最新状态重放，防止并发丢增量

def _apply_mark(store, key, status, code, stamp_iso, now_dt):
    if status == "not-configured":
        v = store.get(key)
        if isinstance(v, dict):
            v["streak_fail"] = 0
            for f in ("suspend_until", "suspend_secs", "code"):
                v.pop(f, None)
            if FP:
                v["fp"] = FP
        return
    v = store.setdefault(key, {"streak_fail": 0})
    if FP:
        v["fp"] = FP
    if status == "ok":
        v["streak_fail"] = 0
        v["last_ok"] = stamp_iso
        for f in ("suspend_until", "suspend_secs", "code"):   # 成功即解除挂起
            v.pop(f, None)
    elif status == "fail":
        v["last_fail"] = stamp_iso
        code = code or "upstream"
        v["code"] = code
        if code in NEEDS:
            secs = CODE_TTL.get(code, NEEDS_TTL)
        else:
            v["streak_fail"] = v.get("streak_fail", 0) + 1
            n = v["streak_fail"]
            secs = BACKOFF[min(n - 3, len(BACKOFF) - 1)] if n >= 3 else 0
        if secs:
            v["suspend_until"] = (
                now_dt + timedelta(seconds=secs)
            ).isoformat(timespec="seconds")
            v["suspend_secs"] = secs

def save_health(h):
    try:
        with _file_lock(HEALTH):
            try:
                disk = json.loads(HEALTH.read_text(encoding="utf-8"))
            except Exception:
                disk = {}
            if not isinstance(disk, dict):
                disk = {}
            # 脚本指纹变了 → 磁盘上的旧结论也一并作废（与内存里启动时的处理保持一致）
            for _k, _v in disk.items():
                if isinstance(_v, dict) and _v.get("fp") and FP and _v["fp"] != FP:
                    for _f in ("suspend_until", "suspend_secs", "code", "streak_fail"):
                        _v.pop(_f, None)
            now_dt = datetime.now(timezone.utc)
            for _k in TOUCHED:
                if _k in ROUND_OUTCOMES:
                    _st, _cd = ROUND_OUTCOMES[_k]
                    _apply_mark(disk, _k, _st, _cd, now_iso, now_dt)
                    if _k in disk:
                        h[_k] = disk[_k]
                    else:
                        h.pop(_k, None)
                elif _k in h:
                    disk[_k] = h[_k]
            _atomic_write(HEALTH, json.dumps(disk, indent=2, ensure_ascii=False))
    except Exception:
        pass

health = load_health()
now_iso = datetime.now(timezone.utc).isoformat(timespec="seconds")

# 挂起退避阶梯（秒）：第 3 次连败挂 10 分钟，第 4 次 30 分钟，第 5 次起 2 小时封顶。
# 取小值是为了「坏通道别永久静默」——挂起到期会自动重试一次，通了就清零。
BACKOFF = [600, 1800, 7200]

# 失败的「性质」决定要不要等它自己好。照 Agent-Reach 的错误码分层：
#   自愈类（timeout/upstream/empty）—— 连败 3 次才进退避阶梯；
#   确定性结论（登录墙/风控/凭据/限流/端点没了）—— 重试只会撞同一堵墙，
#   首次就挂起，并且文案要说清「谁该出手」，而不是干巴巴一句「连败 N 次」。
NEEDS = {
    "login": "站点要登录：浏览器里登录过一次，或换公开来源",
    "antibot": "撞了风控验证码：等几小时或换检索词",
    "auth": "key 失效或被拒：换 key 后自动恢复",
    "ratelimit": "平台限流：冷却窗口内不再打",
    "notfound": "端点 404：脚本里的地址要更新",
    "setup": "本机依赖不可用：先修依赖",
}
NEEDS_TITLE = {
    "login": "要登录", "antibot": "要过验证码", "auth": "凭据失效",
    "ratelimit": "限流中", "notfound": "端点失效", "setup": "依赖缺失",
}
NEEDS_TTL = 6 * 3600        # 确定性结论挂 6 小时，到期给一次自愈机会，不永久静默
CODE_TTL = {"ratelimit": 120}   # 限流窗口短退避 2 分钟（GitHub 免 Key 10次/分、Brave 1 QPS）
FP = os.environ.get("D_REACH_FP") or ""

# 脚本改过 → 旧的「这路坏了」结论可能已不成立，作废重测
for _k, _v in health.items():
    if isinstance(_v, dict) and _v.get("fp") and FP and _v["fp"] != FP:
        for _f in ("suspend_until", "suspend_secs", "code", "streak_fail"):
            _v.pop(_f, None)

ROUND = []          # 本轮每路的结果，最后写进 history.jsonl
def mark(key, status, code=None):
    """记「失败性质 + 连败次数 + 成败时间 + 挂起到期」。skip 不计失败，避免本轮没请求把通道判死。

    自愈类连败 ≥3 进退避：10 分钟 → 30 分钟 → 2 小时封顶；
    确定性类（NEEDS）首次失败就挂 6 小时，并在输出里点名该做什么。
    到期自动重试一次：成功清零、失败继续升级。通道不会「跳过→不跑→永不成功」死锁。
    """
    TOUCHED.add(key)
    ROUND.append({"key": key, "status": "skip" if status == "not-configured" else status})
    ROUND_OUTCOMES[key] = (status, code)
    _apply_mark(health, key, status, code, now_iso, datetime.now(timezone.utc))

total, okc, zero = 0, 0, 0
txt_only = 0        # 只给 AI 摘要、没有来源链接的路数（千帆），不能算「有结果」

# ---------- 跨源合并：先把每路输出缓冲住，最后统一排序 ----------
# 同一 URL 在 3 个源都出现就重复 3 遍，读者得自己判可信度。SearXNG 的做法是全局合并：
# 同 URL 只留一条，按「被几个源同时排到前面」打分（score = 命中源数 × Σ 权重/名次）。
# 多个独立源都排前面的才是真信号。分节视图保留在合并段之后，不缺信息。
CHAN_OUT = []       # 各通道的 markdown 块（缓冲区）
MERGE_ROWS = []     # (key, name, title, url, snippet, rank)
CH_W = {            # 通道权重：直接给正文的源比只给标题的高
    "serper": 1.0, "tavily": 1.0, "fcs": 1.0, "fcdev": 1.0, "tf": 1.0,
    "exa": 1.0, "qianfan": 1.0, "fcres": 1.0,
    "langsearch": 0.9, "parallel": 0.9, "youcom": 0.9, "anysearch": 1.0, "keenable": 1.0, "monid": 1.0,
    "oalex": 0.8, "crossref": 0.8, "se": 0.8,
    "hn": 0.7,
    "jj": 0.6, "wiki": 0.6, "segfault": 0.6, "zhihu": 0.8, "zhihuall": 0.9, "zhihuhot": 0.4,
    "brave": 1.0,
}
DW = 0.7

_orig_print = print

def cprint(*a, **k):
    """循环内的 print：写进缓冲区，不立即上屏（等合并段算完再统一输出）。"""
    if k.get("file") not in (None, sys.stdout):
        _orig_print(*a, **k)          # stderr 等旁路，不缓冲
        return
    import io as _io
    _b = _io.StringIO()
    k2 = dict(k); k2["file"] = _b
    _REAL_PRINT(*a, **k2)
    CHAN_OUT.append(_b.getvalue())
    _OUT.append(_b.getvalue())        # 历史详情仍要完整

print = cprint
skipped, failed = [], []
TMP0 = tmp
_orig_mark = mark
_DUALMARK = {}      # 双查通道：中英两次的结论先攒着，最后合成一次（任一成功即成功）
CUR_DUAL = False
def mark(key, status, code=None):
    if CUR_DUAL:
        _DUALMARK.setdefault(key, []).append((status, code))
        return
    _orig_mark(key, status, code)

def _iter_sections():
    global tmp
    for key, name, note, fn, deep_only in SECTIONS:
        tmp = TMP0
        # 健康挂起写在根目录（发射前就判掉了，没真打）→ 按单路渲染一次
        if DUAL and key in BILINGUAL and read_skip(key) is None:
            for sub, lang in (("zh", "中"), ("en", "英")):
                tmp = os.path.join(TMP0, sub)
                yield key, f"{name} · {lang}文检索", note, fn, deep_only, lang, True
            tmp = TMP0
        else:
            yield key, name, note, fn, deep_only, native_lang(key), False

for key, name, note, fn, deep_only, LANG, CUR_DUAL in _iter_sections():
    KL = f"{key}·{LANG}" if CUR_DUAL else key
    if ONLY and key not in ONLY:
        continue                      # 本轮没请求这条路 → 不渲染（≠无响应）
    if key in DISABLED:
        continue                      # 不在本轮启用清单
    # --on 显式点名时，deep 档通道也要渲染，否则点名结果会被丢掉
    if deep_only and DEEP != "1" and key not in [c for c in (ON or "").split(",") if c] \
            and not os.path.exists(os.path.join(tmp, "skip." + key)):
        continue
    skip = read_skip(key)
    if skip == "health":
        v = health.get(key) or {}
        bad = v.get("streak_fail", 0)
        _code = v.get("code") or ""
        until = v.get("suspend_until")
        left = ""
        if until:
            try:
                delta = (datetime.fromisoformat(until) - datetime.now(timezone.utc)).total_seconds()
                if delta > 0:
                    left = f"，{int(delta // 60) + 1} 分钟后自动重试"
            except Exception:
                pass
        if _code in NEEDS:
            print(f"### 🔇 {name} —— {NEEDS_TITLE.get(_code, '通道异常')}，先不打了{left}"
                  f"（{NEEDS[_code]}；`--force` 可强跑）\n")
        else:
            print(f"### 🔇 {name} —— 连续失败 {bad} 次，挂起中{left}（`--force` 可强跑）\n")
        skipped.append(KL); mark(key, "skip")
        continue
    if skip == "key":
        print(f"### 🔇 {name} —— 未配置 API key（写入 `~/.config/agents/env` 即解锁）\n")
        skipped.append(KL); mark(key, "skip")
        continue
    if skip == "quota":
        print(f"### 🔇 {name} —— 已越免费线，本轮自动跳过\n")
        skipped.append(KL); mark(key, "skip")
        continue
    if skip == "cjk":
        print(f"### 🔇 {name} —— 检测到中文 query，本轮自动跳过（这个通道只认英文词："
              f"中文打过去恒 0 命中，或只匹配上\"配置/安装\"这类字面词返回噪声；"
              f"调用方给出英文检索词就会自动放行）\n")
        skipped.append(KL); mark(key, "skip")
        continue
    if skip and skip.startswith("cooldown:"):
        print(f"### 🔇 {name} —— {skip.split(':', 1)[1]} 分钟内刚搜过"
              f"（这类通道连打会触发风控验证码，所以设了最小间隔）\n")
        skipped.append(KL); mark(key, "skip")
        continue
    if skip == "no-english":
        # 插件侧会包一层「跳过（note）」，这里不要再写「本轮跳过」否则双重嵌套
        print(f"### 🔇 {name} —— query 里没有英文关键词（GitHub 只认英文，中文搜不到）\n")
        skipped.append(KL); mark(key, "skip")
        continue
    if skip == "captcha":
        print(f"### 🔇 {name} —— 平台风控要验证码，已挂起 6 小时不再打"
              f"（{NEEDS['antibot']}；`--force` 可强跑；不影响其余通道）\n")
        failed.append(KL); mark(key, "fail", "antibot")
        continue
    if skip == "not-configured":
        detail = load_text(key + ".txt") or "本机未配置此渠道。"
        print(f"### 🔇 {name} —— 未配置，已跳过且不计失败：{detail.strip()[:180]}\n")
        skipped.append(KL); mark(key, "not-configured")
        continue
    if skip in NEEDS:
        print(f"### 🔇 {name} —— {NEEDS_TITLE[skip]}，先不打了"
              f"（{NEEDS[skip]}；`--force` 可强跑）\n")
        failed.append(KL); mark(key, "fail", skip)
        continue
    if skip == "err":
        detail = load_text(key + ".txt") or ""
        if key == "xhs":
            print(f"### ⚠️ {name} —— xhs CLI 搜索失败：{detail.strip()[:200]}\n")
            failed.append(KL); mark(key, "fail")
        else:
            print(f"### ⚠️ {name} —— 本机依赖不可用：{detail.strip()[:200]}\n")
            failed.append(KL); mark(key, "fail", "setup")
        continue
    try:
        rows = fn()
    except Exception as e:
        rows = None
        print(f"<!-- {key} 解析异常: {type(e).__name__}: {str(e)[:120]} -->", file=sys.stderr)
    code = http_code(key)
    if code and code not in ("200", "000") and (rows is None or rows == [] or isinstance(rows, tuple)):
        # 状态码本身就是结论：429 是限流（再打更糟）、401/403 是凭据、404 是端点没了，
        # 这三类都算确定性失败；5xx 才当上游抖动、靠退避自愈。
        _cls_hint = (load_text(key + ".cls") or "").strip()
        _cls = (_cls_hint if _cls_hint in NEEDS else
                "ratelimit" if code == "429" else
                "auth" if code in ("401", "403") else
                "notfound" if code == "404" else "upstream")
        print(f"### ⚠️ {name} —— HTTP {code}（{NEEDS_TITLE.get(_cls, '上游异常')}，不是「没搜到」）\n")
        failed.append(KL); mark(key, "fail", _cls)
        continue
    if isinstance(rows, str):                      # 千帆文本
        body = rows.strip()
        if body:
            okc += 1; txt_only += 1; mark(key, "ok")
            print(f"### 💬 {name}\n_{note}_\n\n{body[:1800]}\n")
        else:
            print(f"### ❌ {name} —— 无返回\n"); failed.append(KL); mark(key, "fail", "empty")
    elif isinstance(rows, tuple):                  # ("ERR", msg)
        _msg = str(rows[1])
        _low = _msg.lower()
        _cls = "timeout" if ("超时" in _msg or "timed out" in _low or "timeout" in _low) else "upstream"
        print(f"### ⚠️ {name} —— {_msg}\n"); failed.append(KL); mark(key, "fail", _cls)
    elif rows is None:
        print(f"### ❌ {name} —— 通道无响应 / 超时\n"); failed.append(KL); mark(key, "fail", "timeout")
    elif not rows:
        zero += 1; mark(key, "ok")
        print(f"### ⚪ {name} —— 通道正常，0 命中\n")
    else:
        okc += 1; mark(key, "ok")
        total += len(rows)
        print(f"### ✅ {name}\n_{note}_\n")
        for rank, (t, u, x) in enumerate(rows):
            print(f"- [{t}]({u})" + (f" — {x}" if x else ""))
            MERGE_ROWS.append((key, name, t, u, x, rank, LANG))
        print()

# ---------- 恢复直输出：先出合并段，再放分节 ----------
print = _orig_print
tmp = TMP0
CUR_DUAL = False
dual_partial = []
for _k, _lst in _DUALMARK.items():
    _st = [x[0] for x in _lst]
    _fail_codes = [c for st, c in _lst if st == "fail"]
    if "ok" in _st:
        if "ratelimit" in _fail_codes:
            _orig_mark(_k, "fail", "ratelimit")
            dual_partial.append(f"{_k}（单侧 429 限流，另一侧成功）")
        else:
            _orig_mark(_k, "ok")
            if _fail_codes:
                # 单边持续失败不能永远被「另一边成功」掩盖：再记一次 degraded 连败，
                # 连续 3 轮才进退避阶梯（成功轮的半边结果照常保留）。
                _orig_mark(_k, "fail", "degraded")
                dual_partial.append(f"{_k}（单侧失败：{','.join(c or 'upstream' for c in _fail_codes)}）")
    elif "fail" in _st:
        _orig_mark(_k, "fail", next(c for st, c in _lst if st == "fail"))
    else:
        _orig_mark(_k, "skip")
def norm_url(u):
    """URL 归一化：只作跨源判重键（去 fragment / utm 类参数 / www 前缀 / 尾斜杠），不用于展示。"""
    try:
        from urllib.parse import urlsplit, urlunsplit, parse_qsl, urlencode
        s = urlsplit(str(u).strip())
        host = (s.hostname or "").lower()
        if host.startswith("www."):
            host = host[4:]
        q = [(k, v) for k, v in parse_qsl(s.query)
             if not k.lower().startswith(("utm_", "ref", "fbclid", "gclid", "spm"))
             and k.lower() not in ("rankingid", "ranking_id")]
        path = s.path.rstrip("/") or "/"
        return urlunsplit(((s.scheme or "https").lower(), host, path, urlencode(q), ""))
    except Exception:
        return str(u).strip().lower()


def display_url(u):
    """展示用 URL：保留原样，只剥跟踪参数（不动 www / 业务 ref 参数）。"""
    try:
        from urllib.parse import urlsplit, urlunsplit, parse_qsl, urlencode
        s = urlsplit(str(u).strip())
        q = [(k, v) for k, v in parse_qsl(s.query)
             if k.lower() not in ("utm_source", "utm_medium", "utm_campaign", "utm_term",
                                  "utm_content", "fbclid", "gclid")]
        return urlunsplit((s.scheme, s.netloc, s.path, urlencode(q), ""))
    except Exception:
        return str(u).strip()

agg = {}
for key, name, t, u, x, rank, lang in MERGE_ROWS:
    nu = norm_url(u)
    d = agg.get(nu)
    if d is None:
        # 判重靠 norm_url；展示保留原始 URL（只剥跟踪参数）
        d = agg[nu] = {"title": t, "url": display_url(u), "snippet": x or "", "hits": [], "langs": set()}
    d["hits"].append((key, rank, lang))
    d["langs"].add(lang)
    if not d["snippet"] and x:
        d["snippet"] = x

for d in agg.values():
    # 按去重后的独立通道数计票：同一网页中英双查各命中一次，只算 1 个来源通道
    uniq = {k for k, _r, _l in d["hits"]}
    d["sources"] = len(uniq)
    d["score"] = d["sources"] * sum(CH_W.get(k, DW) / (r + 1) for k, r, _l in d["hits"])
    # 中英都命中：内容在两套检索词下都相关，作为次级加分，不能当成多一个来源
    if len(d["langs"]) > 1:
        d["score"] *= 1.15

def _ltag(d):
    return "中英" if len(d["langs"]) > 1 else next(iter(d["langs"]))

LANG_N = {"中": 0, "英": 0, "中英": 0}
for d in agg.values():
    LANG_N[_ltag(d)] += 1
ranked = sorted(agg.values(), key=lambda d: (-d["score"], -d["sources"], -len(d["hits"])))
MERGE_TOP = max(15, N * 3)

# 多样性配额（照 SearXNG 的分组配额）：单一来源通道最多占 3 席，防一个源刷屏；
# 整轮只有一个通道出结果时不限（用户就是点名看这个源）。
SRC_CAP = 3
all_src = {row[0] for row in MERGE_ROWS}
picked = []
per_src = {}
for d in ranked:
    if len(picked) >= MERGE_TOP:
        break
    uniq = {k for k, _r, _l in d["hits"]}
    grp = next(iter(uniq)) if len(uniq) == 1 else ""
    if len(all_src) > 1 and grp and per_src.get(grp, 0) >= SRC_CAP:
        continue
    if grp:
        per_src[grp] = per_src.get(grp, 0) + 1
    picked.append(d)

if picked:
    print(f"### 🔀 合并排序（去重后 {len(ranked)} 条：中文 {LANG_N['中']} · 英文 {LANG_N['英']}"
          f" · 中英都命中 {LANG_N['中英']}；前 {len(picked)} 条）\n")
    for d in picked:
        srcs = " · ".join(f"{k}#{r + 1}{'' if not DUAL else '·' + l}"
                          for k, r, l in sorted(d["hits"], key=lambda h: h[1]))
        print(f"- 〔{_ltag(d)}〕**[{d['title']}]({d['url']})** — {d['sources']} 源（{srcs}）"
              + (f" — {d['snippet']}" if d["snippet"] else ""))
    print()

# 分节视图（保留「哪路出的」这个维度，合并段看不到的细节靠它）
for _blk in CHAN_OUT:
    _REAL_PRINT(_blk, end="")

save_health(health)
def _left(v):
    """挂起还剩几秒；None = 没挂起（含已到期）。"""
    u = v.get("suspend_until")
    if not u:
        return None
    try:
        d = (datetime.fromisoformat(u) - datetime.now(timezone.utc)).total_seconds()
        return int(d) if d > 0 else None
    except Exception:
        return None

weak, need = [], []
_active_keys = {_s[0] for _s in SECTIONS}
for k, v in health.items():
    if k not in _active_keys:      # 已从档位移除的通道（如 bd）不再报
        continue
    if not isinstance(v, dict):
        continue
    left = _left(v)
    _code = v.get("code") or ""
    if _code in NEEDS:
        if left:
            # 确定性结论：只报还在挂起窗口内的；已到期的留待下次重试，不再刷屏警告
            need.append(f"{k}（{NEEDS_TITLE.get(_code, '异常')}，{left // 60 + 1} 分钟后重试）")
    elif v.get("streak_fail", 0) >= 3 and left:
        weak.append(f"{k}({v['streak_fail']} 连败，挂起 {left // 60 + 1} 分钟)")
_head = (
    f"{okc - txt_only} 路有结果，共 {total} 条来源"
    if total
    else "0 条来源" + (f"（{txt_only} 路只给了 AI 摘要，没有来源链接）" if txt_only else "")
)
if agg:
    _head += f"，去重后 {len(agg)} 条（中文 {LANG_N['中']} · 英文 {LANG_N['英']} · 中英都命中 {LANG_N['中英']}）"
print(f"---\n**汇总**：{_head}"
      + (f"；{zero} 路 0 命中" if zero else "")
      + (f"；{len(failed)} 路失败（{ '、'.join(failed) }）" if failed else "")
      + (f"；双语部分异常（{'、'.join(dual_partial)}）" if dual_partial else "")
      + (f"；{len(skipped)} 路跳过（{ '、'.join(skipped) }）" if skipped else "")
      + (f"；网站过滤去掉 {DOMAIN_DROPPED} 条" if DOMAIN_DROPPED else "") + "。\n")
if weak:
    print(f"**通道健康**：{'、'.join(weak)}。\n")
if need:
    print(f"**要你出手**：{'、'.join(need)}。\n")
print("**下一步**：把上面冒出的人名/机构/版本号/术语回灌成第二轮（追深），"
      "再单独跑一轮反证（`<主题> 缺点/失败/不推荐/争议/vs 替代`）。"
      "要更全就 `fanout.sh \"<query>\" --deep`（追加 LangSearch / Exa / Firecrawl-Research）。")

# ---------- 历史记录 ----------
# 网关和插件都靠它显示「最近查了什么、谁发起的、哪几路给了结果」。
# 写失败不影响本轮输出：历史只是附加物。
try:
    hist = pathlib.Path(os.path.expanduser(
        os.environ.get("D_REACH_HISTORY") or "~/.agent-reach/history.jsonl"))
    hist.parent.mkdir(parents=True, exist_ok=True)
    try:
        secs = round(time.time() - float(os.environ.get("D_REACH_T0") or 0), 1)
    except Exception:
        secs = 0.0
    rec = {
        "ts": datetime.now().astimezone().isoformat(timespec="seconds"),
        "query": Q,
        "zh": ZHQ if DUAL else "",
        "en": ENQ if DUAL else "",
        "on": ON or "",
        "deep": DEEP == "1",
        "source": os.environ.get("D_REACH_SOURCE") or "cli",
        "secs": secs,
        "ok": okc, "zero": zero, "fail": len(failed), "skip": len(skipped),
        "results": ROUND,
    }
    # 追加 + 裁剪必须在同一把锁里：并发轮次各读各的旧文件再整写会互相吞记录。
    with _file_lock(hist):
        try:
            keep = hist.read_text(encoding="utf-8").splitlines()
        except Exception:
            keep = []
        keep.append(json.dumps(rec, ensure_ascii=False))
        _atomic_write(hist, "\n".join(keep[-200:]) + "\n")
    # 每轮的完整 markdown 落一份，网关「点历史看详情」用
    # 文件名用 ts 前缀（精度到秒，与 rec.ts 对得上）；同秒并发用 -2/-3 后缀，别覆盖
    rdir = hist.parent / "rounds"
    rdir.mkdir(parents=True, exist_ok=True)
    stamp = rec["ts"].replace("-", "").replace(":", "").replace("T", "-").split("+")[0]
    for _i in range(1, 1000):
        cand = rdir / (f"{stamp}.md" if _i == 1 else f"{stamp}-{_i}.md")
        try:
            with cand.open("x", encoding="utf-8") as _fh:
                _fh.write("".join(_OUT))
            break
        except FileExistsError:
            continue
    olds = sorted(rdir.glob("*.md"))
    for o in olds[:-30]:
        o.unlink(missing_ok=True)
except Exception:
    pass
PY
fi

if [ -n "$_T_START" ]; then
  _now_ms; _timing merge $((_NOW - _merge_t0)); _timing total $((_NOW - _T_START))
fi

# 跑完自动校准官方额度（本地计数 ≠ 厂商剩余；校准结果写入 quota.json 的 _official 段）
# 改为后台跑：它只是校准，不该让本轮检索多等一次网络往返。
# 输出重定向到日志文件（不能留给本轮 stdout/stderr：调用方要读到 EOF 才认为本轮结束）。
# D_REACH_SKIP_PROBE=1 可关；失败只进日志，不影响本轮结果。
if [ "${D_REACH_SKIP_PROBE:-0}" != "1" ]; then
  _probe_log="${D_REACH_PROBE_LOG:-$HOME/.agent-reach/quota-probe.log}"
  _probe_dir="${_probe_log%/*}"; [ "$_probe_dir" = "$_probe_log" ] && _probe_dir="."
  mkdir -p "$_probe_dir" 2>/dev/null
  python3 "$DIR/quota_probe.py" --quiet >>"$_probe_log" 2>&1 &
  # 脱离 job 表：否则上面的软超时/收尾会把这次校准当成本轮通道一起等
  disown 2>/dev/null || true
fi
