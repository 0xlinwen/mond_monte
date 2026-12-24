# 通用命令地图（base/commands）

> **AI 速查入口**：不要凭记忆猜命令、参数或文件路径。需要执行操作或查找规则时，先在本页定位准确命令、MCP 工具或文件路径。

---

## 一、仓库文件与规则定位地图（去哪找信息）

| 你要找什么 | 准确路径 | 是否只读 |
| --- | --- | --- |
| 当前仓库绑定的模板与版本 | `rules-kit/.kit.json` | 模板托管（只读） |
| 通用底座硬约束（`B-001~B-008`、`S-1~S-4`） | `rules-kit/base/constraints.md` | 模板托管（只读） |
| 通用底座偏好 | `rules-kit/base/preferences.md` | 模板托管（只读） |
| 通用命令地图（本文件） | `rules-kit/base/commands.md` | 模板托管（只读） |
| 全链路统一标准流程地图 | `rules-kit/base/workflow.md` | 模板托管（只读） |
| 场景约束（`coding` 为 `C-003~C-021`，`general` 为场景说明） | `rules-kit/constraints.md` | 模板托管（只读） |
| 跨项目通用踩坑（`K-*`，`coding` 套件） | `rules-kit/pitfalls.md` | 模板托管（只读） |
| 场景偏好与协作协议（`coding` 套件） | `rules-kit/preferences.md`、`rules-kit/PROTOCOL.md` | 模板托管（只读） |
| 通用技能、操作手册与规则检查点地图（`coding` 套件） | `rules-kit/skills/<name>/SKILL.md`、`rules-kit/docs/runbooks/`、`rules-kit/docs/规则地图.md` | 模板托管（只读） |
| **本项目方向、模块目录与调用链地图** | `ARCHITECTURE.md`（`general` 为 `CONTEXT.md`）+ `architecture.json`（用 `devstack arch map/flow` 检索） | 项目私有（升级不覆盖） |
| **本项目私有约束（`PC-*`）与主分支审查红线** | `CONSTRAINTS.md`、`REVIEW.md`（改 `REVIEW.md` 强制高审） | 项目私有（升级不覆盖） |
| **本项目私有踩坑 / 决策 / 偏好** | `knowledge/PITFALLS.md`、`knowledge/DECISIONS.md`、`knowledge/PREFERENCES.md` | 项目私有（升级不覆盖） |
| 执行端任务简报 / 收尾摘要 | `.devstack-brief.md` / `.devstack-summary.json` | 运行期产物（不提交） |

---

## 二、`devstack` CLI 命令地图（本机 / 服务端通用）

### 1. 规则与模板管理（`devstack rules`）
| 意图 | 准确命令 |
| --- | --- |
| 查看模板库可用模板 | `devstack rules list --kit-repo 0xlinwen/devstack-kits` |
| 首次安装或切换套件（不覆盖私有文档） | `devstack rules sync --kit <coding\|general\|自定义> --kit-repo 0xlinwen/devstack-kits <仓库路径>` |
| 按已绑定 `.kit.json` 升级（可选幂等装钩子或安全分支建 PR，支持多仓） | `devstack rules sync [--install-hooks] [--pr] <仓库路径>...` |
| 规则体检（必填文件、密钥扫描、重复/重叠、引用真伪、硬预算与防私有泄漏） | `devstack rules check <仓库路径>` |
| 规则事件、24h 阈值、`outcome` 分布、7 天僵尸/高噪音与淘汰候选表 | `devstack rules report [--workspace /acme/xxx] [--since 7d] [--rule PF-rework-tags] [--json]` |
| 把仓库私有规则/踩坑查重脱敏回流到模板库并提 PR | `devstack rules promote <仓库路径> <规则ID> --to coding --kit-repo 0xlinwen/devstack-kits` |
| 新建自定义场景模板骨架 | `devstack rules new-kit <模板名> --out <kits目录> --extends base` |

### 2. 本地开发流、监视、审查、批量合并与运维
| 意图 | 准确命令 |
| --- | --- |
| 查看本机在途分支 / worktree、未提交改动与审计差距 | `devstack wip [--fetch] [--json]` |
| 单条 WS 长连接实时监听事件（自动复用本机 `watchd`；`--wait-all` 并发多任务汇聚退出） | `devstack watch [--workspace /acme/xxx] [--alerts] [--once] [--wait-all --task A,B] [--consumer <名>] [--timeout 600]` |
| 常驻 WS 通讯守护进程 | `devstack watchd [--workspace /acme/xxx] [--on-event <脚本>]` / `devstack watchd status [--json]` |
| 一条命令看任务完整时间线（任务/进度/审计/留言/git/桥日志） | `devstack trace <任务ID> [--workspace /acme/xxx] [--dir .] [--log <文件>] [--json]` |
| 生成标准化审查简报（自动拼主分支 `REVIEW.md` 红线） | `devstack audit-brief <任务ID> [--base main] [--since <sha>] [--ref HEAD] [--json]` |
| 列出已过审且无审计差距的可合并任务 | `devstack ship --ready [--limit N]` |
| 单任务合并关闭（豁免审计须带原因留痕） | `devstack ship <任务ID> [--pr <号>] [--dry-run] [--method merge] [--skip-audit --reason "<豁免原因>"]` |
| 批量叠合合并（临时 worktree 叠合检冲突、一次全量测试） | `devstack ship --batch A,B,C [--test-cmd "<全量测试命令>"] [--dry-run]` |
| 批量合后关单（逐个校验已过审后登记 `merge_commit` 关闭） | `devstack ship --merged A=<sha>,B=<sha> [--dry-run]` |
| 一键巡检全工作区（含规则老化轻提示，退出码 0/1/2） | `devstack patrol [--workspace /acme/xxx] [--stale-min 60] [--json]` |
| 查看或阻塞等待待处理项（超时退出码 3） | `devstack pending [--workspace /acme/xxx] [--wait] [--timeout 60] [--json]` |
| 巡检未派发规划步骤与到期等待项 | `devstack plan-watch [--workspace /acme/xxx] [--dir .] [--json]` |
| 巡检长时间无进展的运行中任务 | `devstack progress-check [--workspace /acme/xxx] [--quiet-min 30] [--json]` |
| 派发方会话 Stop 钩子护栏 | `devstack track-check [--workspace /acme/xxx] [--dir .] [--json]` |
| 输出角色隔离的项目记忆包（`--hook` 输出 SessionStart JSON） | `devstack memory-context [--workspace /acme/xxx] [--hook] [--json]` |
| `knowledge/PITFALLS.md` 自定义三方 Git 合并驱动 | `devstack merge-driver <base> <ours> <theirs>` |
| 端到端返工续会话活体自检探针（超时退出码 4） | `devstack selftest rework [--workspace /acme/xxx] [--assignee dev-1] [--timeout 180]` |
| 生成时间窗口进度摘要（可选 `--send` 推飞书/Lark） | `devstack report [--workspace /acme/xxx] [--since 1h] [--send]` |
| 查看/配置/测试飞书或 Lark 通知通道 | `devstack notify <get\|set\|send> [--workspace /acme/xxx]` |
| 管理受信任派发方与网页设备公钥（`~/.config/devstack/trusted`） | `devstack trust <add\|list\|remove\|device> ...` |
| 查看或 `p1` 签名上传全局所有者偏好 | `devstack prefs show [--json]` / `devstack prefs set --design <ID> [--workspace /acme/xxx] --file prefs.md` |
| 追加派发方交接记录到账号随记 | `devstack handoff append --workspace /acme/xxx --file handoff.md` |
| 管理签名定时任务 | `devstack schedule <list\|create\|pause\|resume\|cancel> ...` |

### 3. 本地规划、踩坑、架构与巡检门禁
| 意图 | 准确命令 |
| --- | --- |
| 列出/勾选规划步骤（末步归档可选 `--audit-summary` 写入结项复盘）/ 空闲门禁 | `devstack plan list` / `devstack plan tick <规划名>#<序号> [--audit-summary "<复盘结论>"]` / `devstack plan idle` |
| 踩坑库查/增/改/退役 与到期复核门禁 | `devstack pitfall <list\|show\|add\|update\|retire\|due> [repo\|external]` |
| 校验 `architecture.json`、统计、过期门禁与快速检索模块/调用链 | `devstack arch <check\|stats\|due\|map\|flow> [关键词] [--strict]` |
| 本地知识库到期门禁、摘要与 `memory:` 版本管理 | `devstack memory <due\|digest\|commit\|log\|diff\|rollback> [--days N] [--message <说明>]` |
| 仓库文档/架构/踩坑综合健康巡检门禁 | `devstack health due [--json]` |
| 识别仓库语言并检查静态检查是否已在 `ENVIRONMENTS.md` 登记 | `devstack env check [--dir .] [--json]` |
| 配置本仓专属检查点与受保护路径 | 仓库根 `.devstack.json`（`policy.extra_checks`、`protected_paths`、`forbidden_patterns`、`run_staticcheck`） |

### 4. 直接调用 MCP 工具或服务端 RPC（`devstack call`）
```bash
devstack call --list [--json]
devstack call tasks '{"action":"pending","workspace":"/acme/<repo>"}'
devstack call dispatch_task --file task.json
devstack call task.board '{"workspace": "/acme/<repo>", "recent": 20}'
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
| 统一 MCP 服务 | `devstack mcp --http 127.0.0.1:8770 --url http://127.0.0.1:8866`（省略 `--http` 走 stdio） |
| 本机设备桥 | `devstack bridge --config ~/.config/devstack/bridge.json --env ~/.config/devstack/device.env --trusted ~/.config/devstack/trusted` |
| 签发/列出/吊销令牌 | `devstack token <issue\|list\|revoke> --data <data目录> ...` |
| 生成 RSA-2048 密钥对 | `devstack keygen --out <目录> --name <名字>` |
| 导出静态 Web 面板 | `devstack export-panel --out ./dist/panel --api-origin https://ws.lin-wen.com` |
| 配对码接入新设备 | `devstack pair --url https://ws.lin-wen.com [--code <配对码>]` |
| 管理 macOS `launchd` 服务与绑定仓库 | `devstack service <install\|uninstall\|restart\|status\|logs\|add\|remove> ...` |
| 查看当前二进制构建版本 | `devstack version [--json]` |

---

## 三、MCP 工具按意图速查表（共 16 个工具：14 派发 / 10 只读 / 4 执行端）

> 标 `[只读]` 的工具或 action 对 `view`/`audit` 令牌与 `batch` 开放；远程 HTTP 写操作未带签名时返回 `need_signature` + `ts` + `sign_payload`。

### 1. 查待办、任务管理与项目记忆
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 同轮并发执行多个只读查询（最多 8 项） | `batch` `[只读]` | `calls` |
| 查待办含进展摘要（`pending` `[只读]`）/列表（`list` `[只读]`）/详情（`get` `[只读]`）/改规格重签（`amend`）/取消（`cancel`）/限定本机工作区（`scope`） | `tasks` | `action`（`get`/`amend`/`cancel` 另需 `id`） |
| 读取项目记忆、套件、静态检查与模块/调用链双地图（含规则老化轻提示） | `memory_context` `[只读]` | `workspace` |
| 搜关键词或批量读多个文件/行段/函数/目录 | `peek` `[只读]` | `items` 或 `grep`（+ `workspace`） |
| 派发签名命令任务（`run`）或分页读命令输出（`output` `[只读]`） | `command` | `action`（`run` 需 `assignee`, `title`, `verify`；`output` 需 `id`） |

### 2. 打包派单、自记与持续脚本任务
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 派发签名开发/调研任务（支持 `items` 批量 1..10 单含组内 `#1`/`#<ref>` 依赖；不改代码设 `auto_close: true`） | `dispatch_task` | 单单需 `title`, `plan`, `acceptance`, `scope`, `verify`；批量传 `items` |
| 派发方自记任务（`kind="self"`，默认）或登记持续脚本（`kind="script"`）到面板（`upsert`，缺省）或收尾关闭（`done`） | `track` | `upsert` 需 `title` 或 `id`（持续脚本可选 `host`、`expected_minutes`）；`done` 需 `id` |

### 3. 审查与安全合并
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 生成标准审查简报（`brief` `[只读]`，支持 `ids` 批量）/记审计结论（`record`，支持 `records` 批量与 `approved` 一步 `ship: true`）/发起独立审查（`spawn`） | `review` | `action`（按动作填 `id`/`ids`/`records`） |
| 查可合任务（`ready: true`）/单或批量签发合并（`batch`）/合后关单（`merged`，可附 `docs`/`pitfalls`/`rules`） | `ship` | `id`、`batch`、`merged` 或 `ready: true` |

### 4. 沟通、决策、讨论与随记
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 发签名留言（`post`）/读线程历史（`read` `[只读]`） | `message` | `action`（`post` 需 `text` + `task`/`thread`；`read` 需 `task`/`thread`） |
| 建「待你定」（`ask`）/列待定（`decisions` `[只读]`）/发通知（`notify`） | `owner` | `action`（`ask` 需 `question`, `recommend`, `deadline`, `category`） |
| 讨论记录新建（`create`）/更新（`update`）/查详情（`get` `[只读]`）/列表（`list` `[只读]`）/归档（`archive`）/删除（`delete`） | `discussion` | `action` |
| 账号级随记新建（`create`）/更新（`update`）/查详情（`get` `[只读]`）/看板（`board` `[只读]`）/列表（`list` `[只读]`）/本子列表（`books` `[只读]`）/建本子（`book_create`）/追加交接（`handoff_append`） | `note` | `action` |

### 5. 远程热更新执行桥
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 远程签名热更新全局执行端桥（源码缓存 `ref` / 预编译 `download_url`+`sha256` / `restart_only`；设备信任与定时走 CLI） | `upgrade_bridge` | 无（可选 `executor`, `ref`, `download_url`, `sha256`, `restart_only`, `wait`） |

### 6. 执行端专用 MCP 工具（`exec` 角色）
| 工具名 | 用途 |
| --- | --- |
| `report` | 上报当前任务已完成到第 `step` 步 |
| `peek` | 搜关键词（`grep`）或批量只读文件/行段/函数/目录（`items`） |
| `ask_advisor` | 卡住时向顾问求助并静默留痕 |
| `memory_context` | 获取当前项目记忆包与双地图 |
