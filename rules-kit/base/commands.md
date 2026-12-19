# 通用命令地图（base/commands）

> **AI 速查入口**：不要凭记忆猜命令、参数或文件路径。需要执行操作或查找规则时，先在本页定位准确命令、MCP 工具或文件路径。

---

## 一、仓库文件与规则定位地图（去哪找信息）

| 你要找什么 | 准确路径 | 是否只读 |
| --- | --- | --- |
| 当前仓库绑定了哪个模板与版本 | `rules-kit/.kit.json` | 模板托管（只读） |
| 通用底座硬约束（`B-001~B-005`，含地图先查与同更闭环） | `rules-kit/base/constraints.md` | 模板托管（只读） |
| 地图维护与检查点闭环技能（`B-005`） | `rules-kit/skills/map-and-checkpoints/SKILL.md` | 模板托管（只读） |
| 通用命令地图（本文件） | `rules-kit/base/commands.md` | 模板托管（只读） |
| **全链路统一标准流程地图** | `rules-kit/base/workflow.md` | 模板托管（只读） |
| 场景约束（如 `coding` 的 `C-001~C-019`） | `rules-kit/constraints.md` | 模板托管（只读） |
| 跨项目通用踩坑（`K-*`） | `rules-kit/pitfalls.md` | 模板托管（只读） |
| 通用偏好与协作协议 | `rules-kit/preferences.md`、`rules-kit/PROTOCOL.md` | 模板托管（只读） |
| 通用技能与操作手册 | `rules-kit/skills/<name>/SKILL.md`、`rules-kit/docs/runbooks/` | 模板托管（只读） |
| 规则与检查点全景图 | `rules-kit/docs/规则地图.md` | 模板托管（只读） |
| **本项目方向、模块与代码目录地图** | `ARCHITECTURE.md`（`general` 套件为 `CONTEXT.md`）+ `devloop/architecture.json` | 项目私有（升级不覆盖） |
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
| 用仓库已绑定的 `.kit.json` 一键升级 | `devstack rules sync <仓库路径>` |
| 规则体检（必填文件、密钥扫描、重复编号） | `devstack rules check <仓库路径>` |
| 把仓库私有规则/踩坑回流到模板库并提 PR | `devstack rules promote <仓库路径> <规则ID> --to coding --kit-repo 0xlinwen/devstack-kits` |
| 新建一个自定义场景模板骨架 | `devstack rules new-kit <模板名> --out <kits目录> --extends base` |

### 2. 本地开发流、监视、审查、批量合并与运维（`wip` / `watch` / `audit-brief` / `ship` / `patrol` / `report`）
| 意图 | 准确命令 |
| --- | --- |
| 查看本机在途分支 / worktree、未提交改动与审计差距 | `devstack wip [--fetch] [--json]` |
| 单条 WS 长连接实时监听任务/审核/留言事件 | `devstack watch [--workspace /acme/xxx] [--alerts] [--once] [--timeout 600]` |
| 生成标准化审查简报（自动拼主分支 `REVIEW.md` 红线） | `devstack audit-brief <任务ID> [--base main] [--ref HEAD] [--json]` |
| 列出已过审且无审计差距的可合并任务 | `devstack ship --ready [--limit N]` |
| 单任务合并门禁检查并以 merge commit 合并关闭 | `devstack ship <任务ID> [--pr <号>] [--dry-run] [--method merge]` |
| **批量叠合合并**（临时 worktree 叠合检冲突、一次全量测试、依次合并关单） | `devstack ship --batch A,B,C [--test-cmd "go test ./..."] [--dry-run]` |
| **批量合后关单**（逐个校验已过审后登记 `merge_commit` 关闭） | `devstack ship --merged A=<sha>,B=<sha> [--dry-run]` |
| 一键巡检全工作区（待审/卡住/未认领/超时/未勾规划，退出码 0/1/2） | `devstack patrol [--workspace /acme/xxx] [--stale-min 60] [--json]` |
| 生成时间窗口进度摘要（可选 `--send` 推送飞书/Lark） | `devstack report [--workspace /acme/xxx] [--since 24h] [--send]` |
| 管理受信任派发方与网页设备公钥（`~/.config/devloop/trusted`） | `devstack trust <add\|list\|remove\|device> ...` |
| 查看或 `p1` 签名上传全局所有者偏好 | `devstack prefs <show\|set> [--file prefs.md]` |
| 追加派发方交接记录到账号随记 | `devstack handoff append --workspace /acme/xxx --file handoff.md` |
| 管理签名定时任务（创建/列表/暂停/恢复/取消） | `devstack schedule <list\|create\|pause\|resume\|cancel> ...` |

### 3. 本地规划、踩坑、架构与定时门禁（`plan` / `pitfall` / `arch` / `memory` / `health`）
| 意图 | 准确命令 |
| --- | --- |
| 列出/勾选规划步骤（全勾自动归档到 `archive/`）/ 空闲门禁 | `devstack plan <list\|tick\|idle> ...` |
| 踩坑库查/增/改/退役 与到期复核门禁（供定时任务使用） | `devstack pitfall <list\|show\|add\|update\|retire\|due> [repo\|external]` |
| 校验 `devloop/architecture.json`、统计、过期门禁与**快速检索模块目录地图** | `devstack arch <check\|stats\|due\|map> [关键词]` |
| 本地知识库到期门禁与摘要 | `devstack memory <due\|digest> [--days 30]` |
| 仓库文档/架构/踩坑综合健康巡检门禁 | `devstack health due [--json]` |
| 识别仓库语言并检查静态检查是否已在 `ENVIRONMENTS.md` 登记 | `devstack env check [--dir .] [--json]` |
| 配置本仓专属检查点（收尾时由桥自动执行） | 在仓库根建 `.devstack.json`（声明 `policy.extra_checks`、`protected_paths`、`run_staticcheck`） |

### 4. 直接调用 MCP 工具或服务端 RPC（`devstack call`：支持 `--file` / `--batch` / `--parallel`）
```bash
# 查看当前身份可用 MCP 工具清单
devstack call --list [--json]

# 单次调用（非点号走内嵌 MCP 同一套检查与自动签名；带点号直调服务端 RPC）
devstack call pending '{"workspace": "/acme/devstack"}'
devstack call dispatch_task --file task.json
devstack call task.board '{"workspace": "/acme/devstack", "recent": 20}'

# 批量调用（先整份校验 JSON 数组 [["工具", {...}], ...]，任一失败退出码 1）
devstack call --batch tasks.json [--parallel] [--concurrency 6] [--json]
```
常用服务端 RPC `action`：
- 工作区与模板：`workspace.list`、`workspace.create`、`kit.list`、`presence.list`
- 任务与审计：`task.board`、`task.list`、`task.get`、`task.changes`、`audit.record`、`task.update`
- 文档与记忆：`knowledge.get`、`plan.list`、`plan.set`、`arch.get`、`discussion.list`、`note.board`
- 文件与定时：`files.tree`、`files.get`、`schedule.list`、`schedule.update`、`rule.list`

### 5. 服务与运行管理
| 组件 | 启动命令 |
| --- | --- |
| 云端任务中枢 | `devstack server --listen 127.0.0.1:8866 --data /opt/devstack/data --repos /opt/devhub-repos` |
| 镜像与验签合并端 | `devstack repohost --url http://127.0.0.1:8866 --config ~/.config/devloop/bridge.json --trusted ~/.config/devloop/trusted --repos /opt/devhub-repos` |
| 统一 MCP 服务 | `devstack mcp --http 127.0.0.1:8770 --url http://127.0.0.1:8866`（或无 `--http` 走 stdio） |
| Mac 本地设备桥 | `devstack bridge --config ~/.config/devloop/bridge.json --env ~/.config/devloop/device.env --trusted ~/.config/devloop/trusted` |
| 签发/列出/吊销令牌 | `devstack token <issue\|list\|revoke> --data <data目录> ...` |
| 生成 RSA-2048 密钥对 | `devstack keygen --out <目录> --name <名字>` |
| 导出静态 Web 面板 | `devstack export-panel --out ./dist/panel --api-origin https://ws.lin-wen.com` |
| 用面板一次性配对码接入新设备 | `devstack pair --url https://ws.lin-wen.com [--code <配对码>]` |

---

## 三、MCP 工具按意图速查表（31 个派发工具 / 12 只读 / 4 执行端）

> 标 `[只读]` 的工具对 `view` / `audit` 令牌开放；远程 HTTP 写操作第一步若未带签名，自动返回 `need_signature` + `ts` + `sign_payload`。

### 1. 查待办、任务与项目记忆
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 查看待处理项（送审/卡住/待回复） | `pending` `[只读]` | 无（可选 `workspace`） |
| 短等新事件（远程 ≤30 秒） | `wait_event` `[只读]` | 无（可选 `workspace`, `seconds`, `skip`） |
| 读取项目记忆、套件、静态检查状态与**结构化模块目录地图** | `memory_context` `[只读]` | `workspace` |
| **顺着地图直接搜关键词或批量读多个文件/行段/函数/目录** | `peek` `[只读]` | `items` 或 `grep`（+ `workspace`） |
| 按状态查任务列表 | `list_tasks` `[只读]` | `workspace`（可选 `status`, `limit`） |
| 查单个任务全文/进度/交接/审计 | `get_task` `[只读]` | `id`（+ `workspace`） |
| 读取命令任务的完整分段输出 | `command_output` `[只读]` | `id`（可选 `index`, `offset`, `limit`） |
| 限定本机默认工作区范围 | `set_scope` | 无（可选 `workspaces`） |

### 2. 派发、修改、取消与自记任务
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 派发签名开发/调研任务（不改代码设 `auto_close: true`） | `dispatch_task` | `title`, `plan`, `acceptance`, `scope`, `verify` |
| 派发签名命令任务（执行端直跑命令自动关单） | `run_command` | `assignee`, `title`, `verify` |
| 派发签名只读令牌配置任务 | `install_secret` | `assignee`, `name` |
| 修改已派任务规格/范围/指派并重签 | `amend_task` | `id` |
| 取消任务并记录原因 | `cancel_task` | `id`, `reason` |
| 派发方自记任务到面板（`review=self`） | `track` | 新建需 `title`；更新需 `id` |
| 自记任务收尾关闭 | `track_done` | `id` |

### 3. 审查、合并与分支重置
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 生成标准审查简报（自动含主分支 `REVIEW.md` 红线） | `audit_brief` `[只读]` | `id` |
| 拉取/发起独立审查上下文 | `run_review` | `id` |
| 写入正式审计结论（`approved` / `changes_requested`） | `audit` | `id`, `verdict`, `head_sha` |
| 查可合任务（`ready: true`）、单/批量签发 `【合并任务】`（`batch: [...]`）或批量合后关单（`batch: ["ID=SHA"]`） | `ship` | `id`、`batch` 或 `ready: true` |
| 登记已合并提交并关闭任务 | `close_task` | `id`, `merge_commit` |
| 先打 `backup/` 备份标签再删远端 `dev/<任务>` 分支 | `reset_branch` | `id` |

### 4. 沟通、决策、讨论与随记
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 在任务或话题线程发签名留言 | `post_message` | `text`（+ `task` 或 `thread`） |
| 读线程历史留言 | `read_messages` `[只读]` | `task` 或 `thread` |
| 向所有者发飞书/Lark 通知 | `notify_owner` | `text` |
| 创建「待你定」决策阻塞项 | `ask_owner` | `question`, `recommend`, `deadline`, `category` |
| 列出或推送提醒「待你定」 | `decisions` (`list` `[只读]`) | `action` (`list` \| `notify`) |
| 讨论记录增删改查归档 | `discussion` (`get`/`list` `[只读]`) | `action` |
| 账号级随记/待办/笔记本/交接追加 | `note` (`get`/`board`/`list`/`books` `[只读]`) | `action` |

### 5. 定时任务与远程安全配置
| 意图 | MCP 工具名 | 必填参数 |
| --- | --- | --- |
| 创建签名定时任务（`every` 或 `cron`+`tz`） | `schedule_create` | `assignee`, `title`, `plan`, `acceptance`, `scope`, `verify` |
| 列出或启停/取消定时任务 | `schedule` | `action` (`list` \| `set`) |
| 远程签名登记/移除设备、派发方或配置 Lark | `remote_config` | `action` (`trust_device` \| `untrust_device` \| `trust_dispatcher` \| `lark_webhook`) |

### 6. 执行端专用 MCP 工具（`exec` 角色）
| 工具名 | 用途 |
| --- | --- |
| `report` | 上报当前任务已完成到第 `step` 步 |
| `peek` | 一次搜索关键词（`grep`）或只读多个文件/行段/函数/目录（`items: ["path", "path:10-40", "path:Func"]`） |
| `ask_advisor` | 卡住时向顾问求助并静默留痕 |
| `memory_context` | 获取当前项目记忆包 |
