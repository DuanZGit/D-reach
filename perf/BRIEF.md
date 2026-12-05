# 性能冲刺简报：d-reach

## 你的职责

负责 d-reach 本地网关面板（`scripts/gateway.py`）与检索主链路（`plugin` + `scripts/fanout.sh`）的启动/渲染/调度速度：先测基线并建棘轮锁住上限，再做安全/正确性/费用/性能改进，每一步用测量与确定性计数验证不退化、只许变好；不改用户未批准的视觉与公开接口契约。

## 核心操作与「能用」的定义

| 操作 | 页面 / 入口 | 起点 | 终点（真的能用） | 判定表达式 / 度量口径 |
|---|---|---|---|---|
| (A) 打开本地网关面板 | `GET /` (`scripts/gateway.py`) | 导航开始 | 搜索框 `#q` 可见可输入，且通道列表 `#accts`（即通道列表容器）已渲染出通道行 | `document.querySelector('#q')?.offsetParent !== null && document.querySelectorAll('#accts li').length > 0`（配合 `--type-check '#q'`） |
| (B) 检索主链路本地调度开销 | `defaultChannelAllowlist()` (`bash fanout.sh --list --json`) + `fanout.sh` 检索执行（含启动/解析/合并） | `d_reach` 触发检索准备与进程调用开始 | 路由清单返回且 `fanout.sh` 在隔离 mock 下完成抓取、解析、合并输出 | 墙钟总耗时 p50/p75/p95（ms）+ 确定性代理计数：`execve` 子进程次数、`route_config.py` 调用次数、`python3` 进程启动次数 |

> 说明：在 `scripts/gateway.py` 当前 HTML 中，通道列表容器元素为 `<ul class="rt-accts" id="accts"></ul>`（对应需求中的通道列表 `#channels`/`#accts`）。

## 不能动的东西

- **视觉**：`gateway.py` 既有路由面板布局、配色、字体、动画与抽屉交互。
- **功能**：`d_reach` / `d_reach_fetch` 工具入参、返回结构、十档降级语义、健康/配额/历史状态持久化格式；测试过程严格通过环境变量隔离临时目录，严禁读写 `~/.agent-reach/`。
- **兼容性与安全**：SSRF 防护、内网隔离、`allow_private` 语义与计费口径只修漏洞不降级。

## 目标

- **(A) 网关面板**：按 `measurement-protocol.md` 主口径（`fast4g`：20ms RTT、4Mbps 下行 / 3Mbps 上行、`--cpu 1`、冷缓存、`--runs 10`）测得基线 `ready` p75、`bytes_total` p75、`requests` p75，并用 `ratchet.py` 锁定上限（后续只许降不许升）。后续优化目标为 `ready` p75 较基线降低 ≥ 50%。
- **(B) 检索主链路**：在隔离临时目录 + 本地 mock HTTP / mock `curl` 下测 10 次 `defaultChannelAllowlist()`（`fanout.sh --list --json`）与 `fanout.sh` 端到端检索，记录墙钟 p50/p75/p95 与确定性代理计数（`execve` 次数、`route_config.py` 调用次数、`python3` 进程数），建立基线并确保 Wave 1 改动不引入额外开销退化。

## 测量口径

- `gateway.py`：`python3 /home/duanz/.pi/agent/skills/magpie-skills/.skills/huashu-flash/scripts/bench.py --profile fast4g --cpu 1 --runs 10 --type-check '#q'`
- 检索主链路：临时隔离目录（`D_REACH_QUOTA_FILE`、`D_REACH_HEALTH`、`D_REACH_DEFAULTS_FILE`、`D_REACH_HISTORY`、`HOME` 全隔离）+ 本地 mock `curl` / mock HTTP，10 次重复测量 p50/p75/p95，并用 `strace -f -e trace=execve` 统计确定性子进程/脚本调用次数。

## 上线与回滚

- **谁批准上线**：用户确认（本任务仅在本地工作区完成修改与验证，严禁执行 `git commit` / `git push` / `scripts/release.sh`）。
- **部署方式**：本地 `scripts/` 与 `plugin/` 改动通过隔离测试与配对测量验收。
- **回滚办法**：`git diff` / `git checkout -- <file>` 恢复单个文件，或按 `perf/实验日志.md` 回退单次实验改动。
