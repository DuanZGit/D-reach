# AGENTS.md

## Git

- 远端 `origin`：GitHub `DuanZGit/d-reach`（公开），默认分支 `master`
- 改通道 / 路由 / 抓取档 / 工具参数 / 口径后，同步更新 README.md、README.zh-CN.md、SKILL.md、references/；数字优先用 `<!-- AUTO:xxx -->`，发布前跑 `node scripts/sync-readme.mjs --check`
- 提交信息：`type(scope): 中文描述`（feat/fix/chore/docs/refactor/perf/test/revert），一个提交一件事，只 `git add <具体路径>`
- 推送：`git push origin <分支>`；回滚一律 `git revert <sha>`，不改写历史、不 force push 主干（pre-push hook 拦截）
