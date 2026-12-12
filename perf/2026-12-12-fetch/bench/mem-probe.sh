#!/usr/bin/env bash
# 渲染档峰值内存对比：基线 Playwright（render.mjs）vs 改动 Lightpanda。
# 用法：bash perf/2026-12-12-fetch/bench/mem-probe.sh [次数]
# 输出 TSV：stage url rep peak_rss_kb wall_ms
set -u
REPS="${1:-2}"
REPO="$(cd "$(dirname "$0")/../../.." && pwd)"
LP="$HOME/.local/bin/lightpanda"
render="$REPO/plugin/scripts/render.mjs"
URIS=(
  "https://sspai.com/"
  "https://www.ruanyifeng.com/blog/"
)
for url in "${URIS[@]}"; do
  for i in $(seq 1 "$REPS"); do
    t0=$(date +%s%N)
    rss=$(/usr/bin/time -f %M node "$render" "$url" >/dev/null 2>/tmp/mem-render.err; tail -1 /tmp/mem-render.err)
    ms=$(( ($(date +%s%N) - t0) / 1000000 ))
    printf 'playwright\t%s\t%s\t%s\t%s\n' "$url" "$i" "$rss" "$ms"
    sleep 2
    t0=$(date +%s%N)
    rss=$(/usr/bin/time -f %M "$LP" fetch --dump semantic_tree_text --wait-ms 2000 --json "$url" >/dev/null 2>/tmp/mem-lp.err; tail -1 /tmp/mem-lp.err)
    ms=$(( ($(date +%s%N) - t0) / 1000000 ))
    printf 'lightpanda\t%s\t%s\t%s\t%s\n' "$url" "$i" "$rss" "$ms"
    sleep 2
  done
done
