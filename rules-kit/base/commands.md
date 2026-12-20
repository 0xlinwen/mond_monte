# 通用命令地图（base/commands）

> **AI 速查入口**：不要凭记忆猜命令、参数或文件路径。需要执行操作或查找规则时，先在本页定位准确命令、MCP 工具或文件路径。

---

## 一、仓库文件与规则定位地图（去哪找信息）

| 你要找什么 | 准确路径 | 是否只读 |
| --- | --- | --- |
| 当前仓库绑定了哪个模板与版本 | `rules-kit/.kit.json` | 模板托管（只读） |
| 通用底座硬约束（`B-001~B-010`，含地图闭环、引用校验、阈值预警、并行查询、重构基线与规则实效验证） | `rules-kit/base/constraints.md` | 模板托管（只读） |
| 地图维护与检查点闭环技能（`B-005`） | `rules-kit/skills/map-and-checkpoints/SKILL.md` | 模板托管（只读） |
| 重大重写、迁移与冷启动验收技能（`B-009` / `C-020`） | `rules-kit/skills/rewrite-and-parity/SKILL.md` | 模板托管（只读） |
| 通用命令地图（本文件） | `rules-kit/base/commands.md` | 模板托管（只读） |
| **全链路统一标准流程地图** | `rules-kit/base/workflow.md` | 模板托管（只读） |
| 场景约束（如 `coding` 的 `C-001~C-020`） | `rules-kit/constraints.md` | 模板托管（只读） |
| 跨项目通用踩坑（`K-*`） | `rules-kit/pitfalls.md` | 模板托管（只读） |
| 通用偏好与协作协议 | `rules-kit/preferences.md`、`rules-kit/PROTOCOL.md` | 模板托管（只读） |
| 通用技能与操作手册 | `rules-kit/skills/<name>/SKILL.md`、`rules-kit/docs/runbooks/` | 模板托管（只读） |
| 规则与检查点全景图 | `rules-kit/docs/规则地图.md` | 模板托管（只读） |
| **本项目方向、模块目录与调用链地图** | `ARCHITECTURE.md`（`general` 套件为 `CONTEXT.md`）+ `architecture.json`（用 `devstack arch map/flow` 检索） | 项目私有（升级不覆盖） |
| **本项目私有约束（`PC-*`）** | `CONSTRAINTS.md` | 项目私有（升级不覆盖） |
| **本项目审查致命红线** | `REVIEW.md`（主分支版本，改它走高审） | 项目私有（升级不覆盖） |
| **本项目私有踩坑/决策/偏好** | `knowledge/PITFALLS.md`、`knowledge/DECISIONS.md`、`knowledge/PREFERENCES.md` | 项目私有（升级不覆盖） |
| 执行端当前任务简报 / 收尾摘要 | `.devstack-brief.md` / `.devstack-summary.json` | 运行期产物（不提交） |

---

## 二、`devstack` CLI 命令地图（本机 / 服务端通用）

### 1. 规则与模板管理（`devstack rules`）
| 意图 | 准确命令 |
| --- | --- |
| 查看模板库有哪些可用模板 | `devstack rules list --kit-repo 0xlinwen/devstack-kits` |
| 首次安装或切换套件（不覆盖私有文档） | `devstack rules sync --kit <coding\|general\|自定义> --kit-repo 0xlinwen/devstack-kits <仓库路径>` |
| 用仓库已绑定的 `.kit.json` 一键升级（可选幂等装 Claude 钩子） | `devstack rules sync [--install-hooks] <仓库路径>` |
| 规则体检（必填文件、密钥扫描、重复编号、可执行引用真伪） | `devstack rules check <仓库路径>` |
| 规则触发事件与 24h 阈值体检报告（查高频返工/门禁拦截） | `devstack rules report [--workspace /acme/xxx] [--since 7d] [--rule PF-rework-tags] [--json]` |
| 把仓库私有规则/踩坑回流到模板库并提 PR | `devstack rules promote <仓库路径> <规则ID> --to coding --kit-repo 0xlinwen/devstack-kits` |
| 新建一个自定义场景模板骨架 | `devstack rules new-kit <模板名> --out <kits目录> --extends base` |

### 2. 本地开发流、监视、审查、批量合并与运维（`wip` / `watch` / `audit-brief` / `ship` / `patrol` / `report`）
| 意图 | 准确命令 |
| --- | --- |
| 查看本机在途分支 / worktree、未提交改动与审计差距 | `devstack wip [--fetch] [--json]` |
| 单条 WS 长连接实时监听任务/审核/留言事件（自动复用本机 `watchd`） | `devstack watch [--workspace /acme/xxx] [--alerts] [--once] [--consumer <名>] [--timeout 600]` |
| 常驻 WS 通讯守护进程（单条长连 + 本地持久队列/游标 + Unix Socket 唤醒） | `devstack watchd [--workspace /acme/xxx] [--on-event <脚本>]` / `devstack watchd status [--json]` |
| 一条命令看任务完整时间线（任务/进度/审计/留言/git/桥日志） | `devstack trace <任务ID> [--workspace /acme/xxx] [--dir .] [--log <文件>] [--json]` |
| 生成标准化审查简报（自动拼主分支 `REVIEW.md` 红线与高危升级） | `devstack audit-brief <任务ID> [--base main] [--since <sha>] [--ref HEAD] [--json]` |
| 列出已过审且无审计差距的可合并任务 | `devstack ship --ready [--limit N]` |
| 单任务合并门禁检查并以 merge commit 合并关闭（豁免审计须带原因留痕） | `devstack ship <任务ID> [--pr <号>] [--dry-run] [--method merge] [--skip-audit --reason "<豁免原因>"]` |
| **批量叠合合并**（临时 worktree 叠合检冲突、一次全量测试、依次合并关单） | `devstack ship --batch A,B,C [--test-cmd "go test ./..."] [--dry-run]` |
| **批量合后关单**（逐个校验已过审后登记 `merge_commit` 关闭） | `devstack ship --merged A=<sha>,B=<sha> [--dry-run]` |
| 一键巡检全工作区（待审/卡住/未认领/超时/未勾规划，退出码 0/1/2） | `devstack patrol [--workspace /acme/xxx] [--stale-min 60] [--json]` |
| 查看或阻塞等待待处理项（超时退出码 3） | `devstack pending [--workspace /acme/xxx] [--wait] [--timeout 60] [--json]` |
| 巡检未派发规划步骤与到期等待项 | `devstack plan-watch [--workspace /acme/xxx] [--dir .] [--json]` |
| 巡检长时间无进展的运行中任务 | `devstack progress-check [--workspace /acme/xxx] [--quiet-min 30] [--json]` |
| 派发方会话 Stop 钩子护栏（防晾晒送审/口头承诺/无出处声称） | `devstack track-check [--workspace /acme/xxx] [--dir .] [--json]` |
| 输出角色隔离的项目记忆包（`--hook` 输出 SessionStart JSON） | `devstack memory-context [--workspace /acme/xxx] [--hook] [--json]` |
| `knowledge/PITFALLS.md` 自定义三方 Git 合并驱动 | `devstack merge-driver <base> <ours> <theirs>` |
| 端到端返工续会话活体自检探针（超时退出码 4） | `devstack selftest rework [--workspace /acme/xxx] [--assignee dev-1] [--timeout 180]` |
| 生成时间窗口进度摘要（可选 `--send` 推送飞书/Lark） | `devstack report [--workspace /acme/xxx] [--since 1h] [--send]` |
| 查看/配置/测试飞书或 Lark 通知通道 | `devstack notify <get\|set\|send> [--workspace /acme/xxx]` |
| 管理受信任派发方与网页设备公钥（`~/.config/devstack/trusted`） | `devstack trust <add\|list\|remove\|device> ...` |
| 查看或 `p1` 签名上传全局所有者偏好（须附已答设计单） | `devstack prefs show [--json]` / `devstack prefs set --design <ID> [--workspace /acme/xxx] --file prefs.md` |
| 追加派发方交接记录到账号随记 | `devstack handoff append --workspace /acme/xxx --file handoff.md` |
| 管理签名定时任务（创建/列表/暂停/恢复/取消） | `devstack schedule <list\|create\|pause\|resume\|cancel> ...` |

### 3. 本地规划、踩坑、架构与定时门禁（`plan` / `pitfall` / `arch` / `memory` / `health`）
| 意图 | 准确命令 |
| --- | --- |
| 列出/勾选规划步骤（全勾自动连同 `.svg` 归档到 `archive/`）/ 空闲门禁 | `devstack plan list` / `devstack plan tick <规划名>#<序号>` / `devstack plan idle` |
| 踩坑库查/增/改/退役 与到期复核门禁（供定时任务使用） | `devstack pitfall <list\|show\|add\|update\|retire\|due> [repo\|external]` |
| 校验 `architecture.json`、统计、过期门禁与**快速检索模块目录/调用链地图** | `devstack arch <check\|stats\|due\|map\|flow> [关键词] [--strict]` |
| 本地知识库到期门禁、摘要与 `memory:` 版本提交/日志/差异/回滚 | `devstack memory <due\|digest\|commit\|log\|diff\|rollback> [--days 30] [--message <说明>]` |
| 仓库文档/架构/踩坑综合健康巡检门禁 | `devstack health due [--json]` |
| 识别仓库语言并检查静态检查是否已在 `ENVIRONMENTS.md` 登记 | `devstack env check [--dir .] [--json]` |
| 配置本仓专属检查点（收尾时由桥自动执行） | 在仓库根建 `.devstack.json`（声明 `policy.extra_checks`、`protected_paths`、`run_staticcheck`） |

### 4. 直接调用 MCP 工具或服务端 RPC（`devstack call`：支持 `--file` / `--batch` / `--parallel`）
```bash
# 查看当前身份可用 MCP 工具清单
devstack call --list [--json]

# 单次调用（非点号走内嵌 MCP 同一套检查与自动签名；带点号直调服务端 RPC）
devstack call tasks '{"action":"pending","workspace":"/acme/devstack"}'
devstack call dispatch_task --file task.json
devstack call task.board '{"workspace": "/acme/devstack", "recent": 20}'

# 批量调用（先整份校验 JSON 数组 [["工具", {...}], ...]，任一失败退出码 1）
devstack call --batch tasks.json [--parallel] [--concurrency 6] [--json]
```
常用服务端 RPC `action`：
- 工作区与模板：`workspace.list`、`workspace.create`、`kit.list`、`presence.list`
- 任务与审计：`task.board`、`task.list`、`task.get`、`task.changes`、`audit.record`、`task.update`
- 文档与记忆：`knowledge.get`、`plan.list`、`plan.set`、`arch.get`、`discussion.list`、`note.board`
- 文件、定时与规则事件：`files.tree`、`files.get`、`schedule.list`、`schedule.update`、`rule.emit`、`rule.list`

### 5. 服务与运行管理
| 组件 | 启动命令 |
| --- | --- |
| 云端任务中枢 | `devstack server --listen 127.0.0.1:8866 --data /opt/devstack/data --repos /opt/devstack/repos` |
| 镜像与验签合并端 | `devstack repohost --url http://127.0.0.1:8866 --config ~/.config/devstack/bridge.json --trusted ~/.config/devstack/trusted --repos /opt/devstack/repos` |
| 统一 MCP 服务 | `devstack mcp --http 127.0.0.1:8770 --url http://127.0.0.1:8866`（或无 `--http` 走 stdio） |
| Mac 本地设备桥 | `devstack bridge --config ~/.config/devstack/bridge.json --env ~/.config/devstack/device.env --trusted ~/.config/devstack/trusted` |
| 签发/列出/吊销令牌 | `devstack token <issue\|list\|revoke> --data <data目录> ...` |
| 生成 RSA-2048 密钥对 | `devstack keygen --out <目录> --name <名字>` |
| 导出静态 Web 面板 | `devstack export-panel --out ./dist/panel --api-origin https://ws.lin-wen.com` |
| 用面板一次性配对码接入新设备 | `devstack pair --url https://ws.lin-wen.com [--code <配对码>]` |
| 管理 macOS `launchd` 设备桥服务与绑定仓库 | `devstack service <install\|uninstall\|restart\|status\|logs\|add\|remove> ...` |
| 查看当前二进制构建版本（git commit / 构建时间 / 平台） | `devstack version [--json]` |

---

## 三、MCP 工具按意图速查表（共 19 个工具：17 派发 / 12 只读 / 4 执行端）

> 标 `[只读]` 的工具或 action 对 `view` / `audit` 令牌与 `batch` 开放；远程 HTTP 写操作第一步若未带签名，自动返回 `need_signature` + `ts` + `sign_payload`。

### 1. 查待办、任务与项目记忆
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| **同轮并发执行多个只读查询（最多 8 项，降延迟与上下文成本）** | `batch` `[只读]` | `calls`（每项含 `tool` 与可选 `args`） |
| 查待处理项（`action=pending` `[只读]`）、任务列表（`action=list` `[只读]`）、单任务详情（`action=get` `[只读]`）或限定本机默认工作区范围（`action=scope`，远程返回提示） | `tasks` | `action`（`get` 另需 `id`） |
| 复用常驻 WS 事件流短等新事件（远程 ≤30 秒，传 `cursor`+`skip` 防漏） | `wait_event` `[只读]` | 无（可选 `workspace`, `seconds`, `cursor`, `skip`） |
| 读取项目记忆、套件、静态检查状态与**模块目录 + 核心调用链双地图**（支持 `section`+`query` 按需检索） | `memory_context` `[只读]` | `workspace` |
| **顺着地图直接搜关键词或批量读多个文件/行段/函数/目录** | `peek` `[只读]` | `items` 或 `grep`（+ `workspace`） |
| 派发签名命令任务（`action=run`）或读取命令输出（`action=output` `[只读]`） | `command` | `action`（`run` 需 `assignee`, `title`, `verify`；`output` 需 `id`） |

### 2. 派发、修改、取消与自记任务
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 派发签名开发/调研任务（不改代码设 `auto_close: true`） | `dispatch_task` | `title`, `plan`, `acceptance`, `scope`, `verify` |
| 修改已派任务规格/范围/指派并重签（`amend`）/取消任务（`cancel`）/关闭已合并任务（`close`）/重置分支（`reset_branch`） | `task_manage` | `action`（`amend`/`reset_branch` 需 `id`；`cancel` 需 `id`, `reason`；`close` 需 `id`, `merge_commit`） |
| 派发方自记任务到面板（`action=upsert`，缺省）或收尾关闭（`action=done`） | `track` | `upsert` 新建需 `title`/更新需 `id`；`done` 需 `id` |

### 3. 审查与安全合并
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 生成标准审查简报（`action=brief` `[只读]`）、写入正式审计结论（`action=record`）、发起独立审查（`action=spawn`） | `review` | `action`, `id`（`record` 另需 `verdict`, `head_sha`） |
| 查可合任务（`ready: true`）、单/批量签发 `【合并任务】`（`batch: [...]`）或批量合后关单（`batch: ["ID=SHA"]`） | `ship` | `id`、`batch` 或 `ready: true` |

### 4. 沟通、决策、讨论与随记
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 在任务或话题线程发签名留言（`action=post`）/读线程历史留言（`action=read` `[只读]`） | `message` | `action`（`post` 需 `text` + `task`/`thread`；`read` 需 `task`/`thread`） |
| 创建「待你定」决策阻塞项（`action=ask`）、列出待定项（`action=decisions` `[只读]`）、发送飞书/Lark 通知或省略 `text` 汇总推送待定项（`action=notify`） | `owner` | `action`（`ask` 需 `question`, `recommend`, `deadline`, `category`；`notify` 可选 `text`） |
| 讨论记录增删改查归档 | `discussion`（`get`/`list` `[只读]`） | `action` |
| 账号级随记/待办/笔记本/交接追加 | `note`（`get`/`board`/`list`/`books` `[只读]`） | `action` |

### 5. 定时任务与远程安全配置
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 新建签名定时任务（`action=create`，`every` 或 `cron`+`tz`）、列出（`action=list` `[只读]`）或启停/取消（`action=set`） | `schedule` | `action`（`create` 需 `assignee`, `title`, `plan`, `acceptance`, `scope`, `verify`；`set` 需 `id`, `status`） |
| 远程签名登记/移除设备、派发方、配置 Lark、热更新重启桥或配置只读令牌 | `remote_config` | `action`（`trust_device` \| `untrust_device` \| `trust_dispatcher` \| `lark_webhook` \| `upgrade_bridge` \| `install_secret`） |

### 6. 执行端专用 MCP 工具（`exec` 角色）
| 工具名 | 用途 |
| --- | --- |
| `report` | 上报当前任务已完成到第 `step` 步 |
| `peek` | 一次搜索关键词（`grep`）或只读多个文件/行段/函数/目录（`items: ["path", "path:10-40", "path:Func"]`） |
| `ask_advisor` | 卡住时向顾问求助并静默留痕 |
| `memory_context` | 获取当前项目记忆包（含模块目录地图与核心调用链地图） |
