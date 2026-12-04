#!/usr/bin/env bash
# d-reach 一条命令发版：打包 → 发 npm → 推 GitHub → 回灌安装副本 → 对账。
#
# 为什么要有它：仓库在 GitHub，但真正被 pi 加载的常常是从 npm 装的那份，
# 而且装机器上还有 magpie 的安装副本。以前只 push 不 publish，别人（和另一个账号）
# 从 npm 拉到的还是旧版，问题查半天。所以「同步」的标准是四步都走完，不是「命令没报错」。
#
# 用法：
#   scripts/release.sh             # patch +1 后发布
#   scripts/release.sh --no-bump   # 版本号不动（重发同版本会被 npm 拒）
#   scripts/release.sh --dry-run   # 只打包预览，不发布不推送

set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname "$DIR")"
INSTALLED="$HOME/.config/magpie/library/skills/d-reach"
PKG="@duanz/pi-d-reach"
REGISTRY="${NPM_PUBLISH_REGISTRY:-https://registry.npmjs.org}"

cd "$ROOT"
case "${1:-}" in
  --dry-run) node scripts/publish-npm.mjs --bump --dry-run; exit 0 ;;
  --no-bump) BUMP="" ;;
  *) BUMP="--bump" ;;
esac

echo "== 1/5 打包并发布到 npm"
node scripts/publish-npm.mjs $BUMP

VER=$(python3 -c "import json;print(json.load(open('.npm-build/package.json'))['version'])")
echo "== 2/5 提交并推送 GitHub（版本 $VER）"
git add -A
git commit -m "release: $PKG@$VER" || echo "（没有文件变化，跳过提交）"
git push origin master

echo "== 3/5 回灌安装副本 $INSTALLED"
if [ -d "$INSTALLED/.git" ]; then
  git -C "$INSTALLED" pull --ff-only -q && echo "  已更新到 $(git -C "$INSTALLED" rev-parse --short HEAD)"
else
  echo "  ⚠️ 安装副本不是 git 仓库，跳过（需手动同步）"
fi

echo "== 4/5 核对 npm 上的版本"
for i in 1 2 3 4 5 6; do
  LIVE=$(curl -s --max-time 10 "https://registry.npmjs.org/@duanz%2Fpi-d-reach/$VER" -o /dev/null -w '%{http_code}')
  [ "$LIVE" = "200" ] && { echo "  npm 已可查：$PKG@$VER"; break; }
  [ "$i" = "6" ] && echo "  ⚠️ 官方 registry 还没刷新出 $VER（tarball 通常已可用），稍后重查"
  sleep 10
done

echo "== 5/5 完成"
echo "  下一步：d_restart 让 pi 重新加载插件；别人装用 pi update npm:$PKG"
