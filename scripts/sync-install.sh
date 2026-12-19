#!/usr/bin/env bash
# 把仓库里 git 跟踪的文件镜像到安装副本（magpie 技能目录，不是 git 仓库）。
# 只复制跟踪文件（软链取真实内容），并删除副本里仓库已不存在的陈旧文件，最后逐字节校验。
#
# 用法：scripts/sync-install.sh [目标目录]
#   默认目标 ~/.config/magpie/library/skills/d-reach；校验失败退出码 1。
set -euo pipefail

DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
ROOT="$(dirname "$DIR")"
DST="${1:-$HOME/.config/magpie/library/skills/d-reach}"

[ -d "$DST" ] || { echo "安装副本不存在：$DST" >&2; exit 1; }

python3 - "$ROOT" "$DST" <<'PY'
import os, shutil, subprocess, sys
from pathlib import Path

root, dst = Path(sys.argv[1]), Path(sys.argv[2])
raw = subprocess.run(["git", "ls-files", "-z"], capture_output=True, cwd=root, check=True).stdout
tracked = [x.decode() for x in raw.split(b"\0") if x]

for rel in tracked:
    src = root / rel
    if not src.exists():
        continue
    out = dst / rel
    out.parent.mkdir(parents=True, exist_ok=True)
    if out.is_symlink():
        out.unlink()
    shutil.copyfile(src, out)
    shutil.copymode(src, out)

tracked_set = set(tracked)
pruned = []
for r, _d, files in os.walk(dst, topdown=False):
    for name in files:
        p = Path(r) / name
        rel = str(p.relative_to(dst))
        if "__pycache__" in rel:
            continue
        if rel not in tracked_set:
            p.unlink()
            pruned.append(rel)
    if Path(r) != dst and not os.listdir(r):
        os.rmdir(r)

mismatch = []
for rel in tracked:
    src, out = root / rel, dst / rel
    if not src.exists():
        continue
    if out.is_symlink() or not out.exists() or src.read_bytes() != out.read_bytes():
        mismatch.append(rel)

if mismatch:
    print(f"同步后仍有差异：{mismatch[:5]}", file=sys.stderr)
    sys.exit(1)
print(f"已同步 {len(tracked)} 个文件，清理 {len(pruned)} 个陈旧文件 → {dst}")
PY
